use crate::action::ClusterAction;
use crate::cluster::Cluster;
use crate::config::Config;
use crate::raft::Log;
use crate::raft::Storage;
use crate::server_db::SERVER_DB_FILE;
use crate::server_db::ServerStorage;
use crate::server_error::ServerError;
use crate::server_state::ServerPlatform;
use crate::utilities::finish_swap_entries;
use crate::utilities::remove_any;
use crate::utilities::rename_durable;
use crate::utilities::swap_entries;
use crate::wire;
use agdb_api::DbKind;
use agplatform::Env;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::Platform;
use agplatform::WriteFile;
use axum::http::StatusCode;
use crc::CRC_64_XZ;
use crc::Crc;
use futures::StreamExt;
use std::collections::BTreeSet;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::SystemTime;

pub(crate) const RESYNC_SERVER_DB_OWNER: &str = "";
pub(crate) const RESYNC_SERVER_DB_NAME: &str = "server_db";

const SNAPSHOT_PARTIAL_TTL_SECS: u64 = 3600;
const SNAPSHOT_PARTIAL_FILE: &str = "data.bin";
const SNAPSHOT_ID_FILE: &str = ".id";

// WHY: resync runs in background tasks only, its errors carry no HTTP status so none can become a 500.
#[derive(Debug)]
pub(crate) struct ResyncError {
    pub(crate) description: String,
}

pub(crate) type ResyncResult<T = ()> = Result<T, ResyncError>;

impl<E: ToString> From<E> for ResyncError {
    fn from(value: E) -> Self {
        Self {
            description: value.to_string(),
        }
    }
}

impl From<ServerError> for ResyncError {
    fn from(value: ServerError) -> Self {
        Self {
            description: value.description,
        }
    }
}

// ---------------------------------------------------------------------------
// Full-node resync infrastructure
// ---------------------------------------------------------------------------

pub(crate) async fn resync_from_leader<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
    force_snapshot: bool,
) -> ResyncResult<()> {
    let leader = cluster.raft.read().await.leader();
    let leader_index = match leader {
        Some(l) if l as usize != cluster.index => l as usize,
        _ => {
            return Err(ResyncError::from(
                "Cannot resync: no leader available or this node is the leader",
            ));
        }
    };

    cluster.resync.store(true, Ordering::Relaxed);

    if !force_snapshot {
        let from_index = cluster.raft.read().await.storage.log_commit();
        match catchup_logs_from_leader(cluster, config, leader_index, from_index).await {
            Ok(()) => {
                cluster.resync.store(false, Ordering::Relaxed);
                crate::info!("[{}] Resync completed via log catch-up", cluster.index);
                return Ok(());
            }
            Err(e) => {
                crate::info!(
                    "[{}] Log catch-up failed ({}), falling back to full snapshot",
                    cluster.index,
                    e.description
                );
            }
        }
    }

    let mut snapshot_sources: Vec<usize> = (0..cluster.nodes.len())
        .filter(|index| *index != cluster.index && *index != leader_index)
        .collect();
    snapshot_sources.push(leader_index);

    crate::info!(
        "[{}] Starting snapshot resync, candidates: {:?}",
        cluster.index,
        snapshot_sources
    );

    let mut result = Err(ResyncError::from("no snapshot source available"));

    for source_index in snapshot_sources {
        crate::info!(
            "[{}] Attempting snapshot download from node {}",
            cluster.index,
            source_index
        );

        match do_resync(cluster, config, source_index).await {
            Ok(()) => {
                result = Ok(());
                break;
            }
            Err(error) => {
                crate::warn!(
                    "[{}] Snapshot download from node {} failed: {}",
                    cluster.index,
                    source_index,
                    error.description
                );
                result = Err(error);
            }
        }
    }

    cluster.resync.store(false, Ordering::Relaxed);

    match &result {
        Ok(()) => crate::info!("[{}] Resync completed via snapshot", cluster.index),
        Err(e) => crate::error!("[{}] Resync failed: {}", cluster.index, e.description),
    }

    result
}

async fn catchup_logs_from_leader<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
    leader_index: usize,
    from_index: u64,
) -> ResyncResult<()> {
    let logs_url = format!(
        "{}/api/v1/cluster/logs?from_index={from_index}",
        cluster.nodes[leader_index].base_url()
    );

    let client = cluster.nodes[leader_index].http_client();
    let response = client
        .get(&logs_url)
        .bearer_auth(&config.cluster_token)
        .header(reqwest::header::ACCEPT, wire::CONTENT_TYPE)
        .timeout(Duration::from_secs(600))
        .send()
        .await
        .map_err(|e| ResyncError::from(format!("log catch-up request failed: {e:?}")))?;

    let status = response.status().as_u16();
    if status != 200 {
        let body = response.text().await.unwrap_or_default();
        return Err(ResyncError::from(format!(
            "log catch-up endpoint returned {status}: {body}",
        )));
    }

    // Older leaders ignore the Accept header and send JSON entries.
    let binary = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .is_some_and(|value| value == wire::CONTENT_TYPE);
    let mut stream = response.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();

    while buf.len() < 16 {
        match stream.next().await {
            Some(Ok(chunk)) => buf.extend_from_slice(&chunk),
            Some(Err(e)) => {
                return Err(ResyncError::from(format!(
                    "log catch-up stream error: {e:?}"
                )));
            }
            None => {
                return Err(ResyncError::from(
                    "log catch-up response too small (missing header)",
                ));
            }
        }
    }

    let entry_count = u64::from_le_bytes(buf[0..8].try_into().unwrap());
    let commit_index = u64::from_le_bytes(buf[8..16].try_into().unwrap());

    const MAX_CATCHUP_ENTRIES: u64 = 100_000;
    if entry_count > MAX_CATCHUP_ENTRIES {
        return Err(ResyncError::from(format!(
            "log catch-up entry count {entry_count} exceeds limit {MAX_CATCHUP_ENTRIES}",
        )));
    }

    buf.drain(0..16);

    let mut entries = Vec::with_capacity(entry_count as usize);
    let mut prev_index = from_index;

    for _ in 0..entry_count {
        while buf.len() < 8 {
            match stream.next().await {
                Some(Ok(chunk)) => buf.extend_from_slice(&chunk),
                Some(Err(e)) => {
                    return Err(ResyncError::from(format!(
                        "log catch-up stream error: {e:?}"
                    )));
                }
                None => return Err(ResyncError::from("log catch-up truncated (entry_len)")),
            }
        }
        let entry_len = u64::from_le_bytes(buf[0..8].try_into().unwrap()) as usize;
        buf.drain(0..8);

        while buf.len() < entry_len {
            match stream.next().await {
                Some(Ok(chunk)) => buf.extend_from_slice(&chunk),
                Some(Err(e)) => {
                    return Err(ResyncError::from(format!(
                        "log catch-up stream error: {e:?}"
                    )));
                }
                None => return Err(ResyncError::from("log catch-up truncated (entry_bytes)")),
            }
        }
        let log: Log<ClusterAction> = if binary {
            wire::decode(&buf[..entry_len]).map_err(|e| {
                ResyncError::from(format!(
                    "log catch-up deserialization error: {}",
                    e.description
                ))
            })?
        } else {
            serde_json::from_slice(&buf[..entry_len]).map_err(|e| {
                ResyncError::from(format!("log catch-up deserialization error: {e}"))
            })?
        };
        buf.drain(0..entry_len);

        if log.index != prev_index + 1 {
            return Err(ResyncError::from(format!(
                "log catch-up non-contiguous: expected index {}, got {}",
                prev_index + 1,
                log.index
            )));
        }

        prev_index = log.index;
        entries.push(log);
    }

    let mut raft = cluster.raft.write().await;
    let last_index = entries.last().map(|log| log.index);

    for log in entries {
        raft.storage.append(log, None).await?;
    }

    if let Some(last_index) = last_index {
        if commit_index > last_index {
            return Err(ResyncError::from(format!(
                "log catch-up commit_index {commit_index} exceeds last applied index {last_index}",
            )));
        }

        if commit_index > raft.storage.commit {
            raft.storage.commit(commit_index).await?;
        }
    }

    raft.refresh_local_from_storage();

    crate::info!(
        "[{}] Log catch-up complete: {} entries applied, commit_index={}",
        cluster.index,
        entry_count,
        commit_index
    );

    Ok(())
}

fn validate_snapshot_header(
    fs: &impl Fs,
    partial_file: &Path,
    current_commit: u64,
) -> ResyncResult<()> {
    let mut header = [0u8; 32];
    fs.open_read(partial_file)?
        .read_exact(&mut header)
        .map_err(|_| ResyncError::from("snapshot header missing or truncated"))?;
    let header_commit = u64::from_le_bytes(header[16..24].try_into().unwrap());
    if header_commit < current_commit {
        return Err(ResyncError::from(format!(
            "snapshot commit {header_commit} is behind current commit {current_commit}"
        )));
    }
    Ok(())
}

fn snapshot_dirs(data_dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let dir_name = data_dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    (
        data_dir.with_file_name(format!("{dir_name}.snapshot_partial")),
        data_dir.with_file_name(format!("{dir_name}.snapshot_install")),
        data_dir.with_file_name(format!("{dir_name}.snapshot_bak")),
    )
}

pub(crate) fn recover_snapshot_install(fs: &impl Fs, data_dir: &Path) -> ResyncResult<()> {
    let (_, install_dir, backup_dir) = snapshot_dirs(data_dir);
    finish_swap_entries(fs, data_dir, &install_dir, &backup_dir)?;
    if fs.exists(&install_dir)? {
        remove_any(fs, &install_dir)?;
    }
    Ok(())
}

async fn do_resync<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
    node_index: usize,
) -> ResyncResult<()> {
    let fs = cluster.platform.fs();
    let data_dir = Path::new(&config.data_dir);
    let (partial_dir, install_dir, backup_dir) = snapshot_dirs(data_dir);

    recover_snapshot_install(fs, data_dir)?;

    cleanup_stale_partial(fs, &partial_dir, SystemTime::now())?;
    download_snapshot_to_partial(fs, cluster, config, node_index, &partial_dir).await?;

    let partial_file = partial_dir.join(SNAPSHOT_PARTIAL_FILE);
    let current_commit = cluster.raft.read().await.storage.commit;
    validate_snapshot_header(fs, &partial_file, current_commit)?;

    if let Err(e) = extract_snapshot(
        cluster.platform.clone(),
        &partial_file,
        &install_dir,
        config.cluster_max_chunk_size as usize,
    )
    .await
    {
        let _ = remove_any(fs, &install_dir);
        // WHY: a resume would only append to the corrupt bytes, the next attempt must start over.
        let _ = remove_any(fs, &partial_dir);
        return Err(e);
    }

    let mut raft = cluster.raft.write().await;
    raft.storage.close_handles(&partial_dir).await?;

    // WHY: the marker swap lets recover_snapshot_install finish or undo it after a crash at any step.
    swap_entries(fs, data_dir, &install_dir, &backup_dir)?;

    if let Err(e) = raft.storage.reinit(config).await {
        let _ = swap_entries(fs, data_dir, &install_dir, &backup_dir);
        let _ = remove_any(fs, &install_dir);
        let _ = remove_any(fs, &partial_dir);
        drop(raft);
        return Err(e.into());
    }

    raft.refresh_local_from_storage();
    drop(raft);

    let _ = remove_any(fs, &install_dir);
    let _ = remove_any(fs, &partial_dir);

    Ok(())
}

async fn download_snapshot_to_partial<F: Fs, P: ServerPlatform>(
    fs: &F,
    cluster: &Cluster<P>,
    config: &Config,
    node_index: usize,
    partial_dir: &Path,
) -> ResyncResult<()>
where
    F::WriteHandle: 'static,
{
    let (resume_offset, resume_id) = partial_resume(fs, partial_dir)?;

    let snapshot_url = format!(
        "{}/api/v1/cluster/snapshot",
        cluster.nodes[node_index].base_url()
    );

    let client = cluster.nodes[node_index].http_client();
    let mut request = client
        .get(&snapshot_url)
        .bearer_auth(&config.cluster_token)
        .timeout(Duration::from_secs(600));

    if resume_offset > 0 && !resume_id.is_empty() {
        request = request
            .header("range", format!("bytes={resume_offset}-"))
            .header("x-snapshot-resume-id", &resume_id);
    }

    let response = request
        .send()
        .await
        .map_err(|e| ResyncError::from(format!("snapshot request failed: {e:?}")))?;

    let http_status = response.status().as_u16();
    let server_id = response
        .headers()
        .get("x-snapshot-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let file = open_partial(fs, partial_dir, http_status, &resume_id, &server_id)?;
    write_stream(file, response.bytes_stream(), "snapshot").await?;
    Ok(())
}

fn partial_resume(fs: &impl Fs, partial_dir: &Path) -> ResyncResult<(u64, String)> {
    fs.create_dir_all(partial_dir)?;
    let partial_file = partial_dir.join(SNAPSHOT_PARTIAL_FILE);
    let id_file = partial_dir.join(SNAPSHOT_ID_FILE);

    if !fs.exists(&partial_file)? || !fs.exists(&id_file)? {
        return Ok((0, String::new()));
    }

    // WHY: an unreadable id only costs the resume, the download starts over.
    let id = fs.read_to_string(&id_file).unwrap_or_default();
    Ok((fs.metadata(&partial_file)?.len, id.trim().to_string()))
}

fn open_partial<F: Fs>(
    fs: &F,
    partial_dir: &Path,
    http_status: u16,
    resume_id: &str,
    server_id: &str,
) -> ResyncResult<F::WriteHandle> {
    let is_resume = !server_id.is_empty() && server_id == resume_id;

    match http_status {
        206 if is_resume => {}
        206 => {
            return Err(ResyncError::from(format!(
                "snapshot resume id mismatch: requested {resume_id:?}, got {server_id:?}"
            )));
        }
        200 => {
            let partial_file = partial_dir.join(SNAPSHOT_PARTIAL_FILE);
            if fs.exists(&partial_file)? {
                fs.remove_file(&partial_file)?;
            }
            // WHY: the new id must not survive a crash next to the old data, a resume would append to it.
            fs.sync_dir(partial_dir)?;
        }
        _ => {
            return Err(ResyncError::from(format!(
                "snapshot endpoint returned {http_status}"
            )));
        }
    }

    let mut id = fs.open_write_options(
        partial_dir.join(SNAPSHOT_ID_FILE),
        OpenWriteOptions::new().create().truncate().write_only(),
    )?;
    id.write_all(server_id.as_bytes())?;
    id.sync_data()?;
    fs.sync_dir(partial_dir)?;

    Ok(fs.open_write_options(
        partial_dir.join(SNAPSHOT_PARTIAL_FILE),
        OpenWriteOptions::new().create().append().write_only(),
    )?)
}

async fn write_stream<W, S, B, E>(mut file: W, stream: S, what: &str) -> ResyncResult<u64>
where
    W: Write + Send + 'static,
    S: futures::Stream<Item = Result<B, E>>,
    B: AsRef<[u8]> + Send + 'static,
    E: std::fmt::Debug,
{
    let mut stream = std::pin::pin!(stream);
    let mut total = 0;

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ResyncError::from(format!("{what} stream error: {e:?}")))?;
        total += chunk.as_ref().len() as u64;
        file = tokio::task::spawn_blocking(move || file.write_all(chunk.as_ref()).map(|()| file))
            .await
            .map_err(ResyncError::from)
            .and_then(|written| written.map_err(ResyncError::from))?;
    }

    Ok(total)
}

async fn extract_snapshot<P: ServerPlatform>(
    platform: Arc<P>,
    partial_file: &Path,
    install_dir: &Path,
    chunk_size: usize,
) -> ResyncResult<()> {
    let partial_file = partial_file.to_path_buf();
    let install_dir = install_dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        extract_snapshot_binary(platform.fs(), &partial_file, &install_dir, chunk_size)
    })
    .await
    .map_err(ResyncError::from)
    .and_then(std::convert::identity)
}

fn read_snapshot(
    file: &mut impl Read,
    digest: &mut crc::Digest<'_, u64>,
    buf: &mut [u8],
    what: &str,
) -> ResyncResult<()> {
    file.read_exact(buf)
        .map_err(|_| ResyncError::from(format!("snapshot truncated ({what})")))?;
    digest.update(buf);
    Ok(())
}

pub(crate) fn extract_snapshot_binary(
    fs: &impl Fs,
    partial_file: &Path,
    install_dir: &Path,
    chunk_size: usize,
) -> ResyncResult<()> {
    const MAX_SNAPSHOT_FILES: u64 = 100_000;

    fs.create_dir_all(install_dir)?;
    let mut file = BufReader::new(fs.open_read(partial_file)?);
    let crc64 = Crc::<u64>::new(&CRC_64_XZ);
    let mut digest = crc64.digest();

    let mut header = [0u8; 32];
    read_snapshot(&mut file, &mut digest, &mut header, "header")?;
    let file_count = u64::from_le_bytes(header[24..32].try_into().unwrap());

    if file_count > MAX_SNAPSHOT_FILES {
        return Err(ResyncError::from(format!(
            "snapshot file_count {file_count} exceeds sanity limit {MAX_SNAPSHOT_FILES}"
        )));
    }

    let canonical_install = fs.canonicalize(install_dir)?;
    let mut buf = vec![0u8; chunk_size.max(1)];
    let mut dirs = BTreeSet::from([canonical_install.clone()]);

    for _ in 0..file_count {
        let mut len_buf = [0u8; 4];
        read_snapshot(&mut file, &mut digest, &mut len_buf, "path_len")?;
        let path_len = u32::from_le_bytes(len_buf) as usize;

        if path_len == 0 || path_len > 4096 {
            return Err(ResyncError::from(format!(
                "invalid path length in snapshot: {path_len}"
            )));
        }

        let mut path_buf = vec![0u8; path_len];
        read_snapshot(&mut file, &mut digest, &mut path_buf, "path")?;
        let rel_path = String::from_utf8(path_buf)
            .map_err(|e| ResyncError::from(format!("invalid path encoding: {e}")))?;

        let mut file_len_buf = [0u8; 8];
        read_snapshot(&mut file, &mut digest, &mut file_len_buf, "file_len")?;
        let file_len = u64::from_le_bytes(file_len_buf);

        let abs = canonical_install.join(&rel_path);
        if abs.components().any(|c| c == Component::ParentDir)
            || !abs.starts_with(&canonical_install)
            || abs == canonical_install
        {
            return Err(ResyncError::from(format!(
                "invalid path in snapshot: {rel_path}"
            )));
        }

        let parent = abs.parent().unwrap_or(&canonical_install);
        fs.create_dir_all(parent)?;
        dirs.extend(
            parent
                .ancestors()
                .take_while(|dir| dir.starts_with(&canonical_install))
                .map(Path::to_path_buf),
        );

        let mut out = fs.open_write_options(
            &abs,
            OpenWriteOptions::new().create().truncate().write_only(),
        )?;
        let mut remaining = file_len;

        while remaining > 0 {
            let to_read = std::cmp::min(remaining, buf.len() as u64) as usize;
            read_snapshot(&mut file, &mut digest, &mut buf[..to_read], "file_data")?;
            out.write_all(&buf[..to_read])?;
            remaining -= to_read as u64;
        }
        out.sync_data()?;
    }

    let computed_crc = digest.finalize();
    let mut crc_buf = [0u8; 8];
    file.read_exact(&mut crc_buf)
        .map_err(|_| ResyncError::from("snapshot truncated (crc)"))?;
    let expected_crc = u64::from_le_bytes(crc_buf);
    if computed_crc != expected_crc {
        return Err(ResyncError::from(format!(
            "snapshot CRC64 mismatch: computed {computed_crc:#018x}, expected {expected_crc:#018x}"
        )));
    }

    // WHY: synced file data is lost after a crash unless the entries naming it are durable too.
    for dir in &dirs {
        fs.sync_dir(dir)?;
    }

    Ok(())
}

fn cleanup_stale_partial(fs: &impl Fs, partial_dir: &Path, now: SystemTime) -> ResyncResult<()> {
    let partial_file = partial_dir.join(SNAPSHOT_PARTIAL_FILE);
    if !fs.exists(&partial_file)? {
        return Ok(());
    }
    let modified = fs.metadata(&partial_file)?.modified;
    // WHY: a clock that moved backwards keeps the partial, the resume id still rejects a stale one.
    if now
        .duration_since(modified)
        .is_ok_and(|age| age.as_secs() >= SNAPSHOT_PARTIAL_TTL_SECS)
    {
        remove_any(fs, partial_dir)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Per-DB resync infrastructure
// ---------------------------------------------------------------------------

struct TempDirGuard<'a, F: Fs> {
    fs: &'a F,
    dir: PathBuf,
}

impl<F: Fs> Drop for TempDirGuard<'_, F> {
    fn drop(&mut self) {
        let _ = remove_any(self.fs, &self.dir);
    }
}

fn validate_resync_name(name: &str, label: &str) -> ResyncResult<()> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name == "."
        || name == ".."
        || name.contains("..")
    {
        return Err(ResyncError::from(format!(
            "per-DB resync: invalid {label}: {name:?}"
        )));
    }
    Ok(())
}

pub(crate) async fn resync_single_db<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
    owner: &str,
    db: &str,
) -> ResyncResult<()> {
    let fs = cluster.platform.fs();
    let is_server_db = owner == RESYNC_SERVER_DB_OWNER && db == RESYNC_SERVER_DB_NAME;

    if !is_server_db {
        validate_resync_name(owner, "owner")?;
        validate_resync_name(db, "db")?;
    }

    let (leader_index, snapshot_lock, db_pool, server_db) = {
        let raft = cluster.raft.read().await;
        let leader = raft
            .leader()
            .ok_or_else(|| ResyncError::from("per-DB resync: no leader available"))?;

        if leader as usize == cluster.index {
            return Err(ResyncError::from("per-DB resync: this node is the leader"));
        }

        (
            leader as usize,
            raft.storage.snapshot_lock.clone(),
            raft.storage.db_pool.clone(),
            raft.storage.db.clone(),
        )
    };

    let leader_base_url = cluster.nodes[leader_index].base_url();

    let url = if is_server_db {
        format!("{leader_base_url}/api/v1/cluster/snapshot/server_db")
    } else {
        format!("{leader_base_url}/api/v1/cluster/snapshot/{owner}/{db}")
    };

    let client = cluster.nodes[leader_index].http_client();
    let response = client
        .get(&url)
        .bearer_auth(&config.cluster_token)
        .timeout(Duration::from_secs(600))
        .send()
        .await
        .map_err(|e| ResyncError::from(format!("per-DB resync download failed: {e:?}")))?;

    let status = response.status().as_u16();

    if status == 404 && !is_server_db {
        crate::info!(
            "[{}] per-DB resync: {}/{} not found on leader, removing locally",
            cluster.index,
            owner,
            db,
        );
        let _snapshot_guard = snapshot_lock.write().await;

        match db_pool.delete_db(owner, db).await {
            Ok(()) => {}
            Err(e) if e.status == StatusCode::NOT_FOUND => {}
            Err(e) => return Err(e.into()),
        }
        return Ok(());
    }
    if status != 200 {
        let body = response.text().await.unwrap_or_default();
        return Err(ResyncError::from(format!(
            "per-DB resync endpoint returned {status}: {body}",
        )));
    }

    let db_type_str = response
        .headers()
        .get("x-db-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("mapped")
        .to_string();

    let db_type = match db_type_str.as_str() {
        "memory" => DbKind::Memory,
        "file" => DbKind::File,
        _ => DbKind::Mapped,
    };

    let unique_id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp_dir = cluster.platform.env().tmp_dir().join(format!(
        "agdb_resync_{}_{}_{}_{}",
        owner,
        db,
        std::process::id(),
        unique_id
    ));
    fs.create_dir_all(&temp_dir)?;
    let _temp_guard = TempDirGuard {
        fs,
        dir: temp_dir.clone(),
    };
    let data_bin = temp_dir.join(SNAPSHOT_PARTIAL_FILE);
    let file = fs
        .open_write_options(
            &data_bin,
            OpenWriteOptions::new().create().truncate().write_only(),
        )
        .map_err(|e| ResyncError::from(format!("per-DB resync create temp file failed: {e:?}")))?;
    let total_bytes = write_stream(file, response.bytes_stream(), "per-DB resync").await?;

    crate::info!(
        "[{}] per-DB resync downloaded: {}/{} ({} bytes)",
        cluster.index,
        owner,
        db,
        total_bytes
    );

    let install_dir = temp_dir.join("install");
    extract_snapshot(
        cluster.platform.clone(),
        &data_bin,
        &install_dir,
        config.cluster_max_chunk_size as usize,
    )
    .await?;

    let _snapshot_guard = snapshot_lock.write().await;

    if is_server_db {
        let server_db_src = install_dir.join(SERVER_DB_FILE);
        if !fs.exists(&server_db_src)? {
            return Err(ResyncError::from(
                "per-DB resync: server_db not found in snapshot",
            ));
        }
        let data_dir = std::path::Path::new(&config.data_dir);
        let server_db_dst = data_dir.join(SERVER_DB_FILE);
        let server_db_tmp = data_dir.join(".server_db_resync_tmp");

        // Copy to temp, validate, then rename — so if Db::new fails
        // the original server_db is still intact.
        fs.copy(&server_db_src, &server_db_tmp)?;
        fs.open_write_options(&server_db_tmp, OpenWriteOptions::new().write_only())?
            .sync_all()?;
        let tmp_str = server_db_tmp
            .to_str()
            .ok_or_else(|| ResyncError::from("invalid server_db path"))?;

        // Validate by opening the copy; drop the handle before renaming
        // to avoid two live Db instances on the same underlying file.
        match ServerStorage::with_platform(cluster.platform.clone(), tmp_str)
            .and_then(agdb::DbImpl::with_data)
        {
            Ok(db) => crate::utilities::log_migration(tmp_str, &db),
            Err(e) => {
                let _ = fs.remove_file(&server_db_tmp);
                return Err(ResyncError::from(format!(
                    "per-DB resync: downloaded server_db is invalid: {e}"
                )));
            }
        }

        rename_durable(fs, &server_db_tmp, &server_db_dst)?;
        server_db.db.restore(
            server_db_dst
                .to_str()
                .ok_or_else(|| ResyncError::from("invalid server_db path"))?,
        )?;
    } else {
        db_pool
            .resync_db(owner, db, db_type, &install_dir, config)
            .await?;
    }

    crate::info!(
        "[{}] per-DB resync complete: {}/{}",
        cluster.index,
        owner,
        db,
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;
    use std::io::ErrorKind;

    mod recover_snapshot_install {
        use super::*;

        const DATA: &str = "/data";
        const INSTALL: &str = "/data.snapshot_install";
        const BACKUP: &str = "/data.snapshot_bak";

        fn staged() -> TestPlatform {
            let platform = test_platform();
            for (dir, data) in [(DATA, "old"), (INSTALL, "new")] {
                platform.fs.create_dir_all(dir).unwrap();
                platform.fs.write(format!("{dir}/f"), data).unwrap();
            }
            platform.fs.sync();
            platform.fs.set_entries_durable(false);
            platform
        }

        #[test]
        fn recover_snapshot_install_should_do_nothing_without_a_swap() {
            // GIVEN
            let platform = test_platform();

            // WHEN
            let result = recover_snapshot_install(platform.fs(), Path::new(DATA));

            // THEN
            assert!(result.is_ok());
            assert!(!platform.fs.exists(DATA).unwrap());
        }

        #[test]
        fn recover_snapshot_install_should_leave_old_or_new_data_after_a_failure_or_crash_at_every_call()
         {
            for op in [
                FsOp::Rename,
                FsOp::SyncDir,
                FsOp::Open,
                FsOp::Write,
                FsOp::SyncAll,
                FsOp::Remove,
                FsOp::Metadata,
            ] {
                for before in 0..40 {
                    // GIVEN: a staged snapshot and a call that fails
                    let platform = staged();
                    platform.fs.set_io_errors(
                        op,
                        "",
                        (0..before).map(|_| None).chain([Some(ErrorKind::Other)]),
                    );

                    // WHEN: the install swap fails there and the system crashes
                    let result = swap_entries(
                        platform.fs(),
                        Path::new(DATA),
                        Path::new(INSTALL),
                        Path::new(BACKUP),
                    );
                    platform.fs.crash();
                    platform.fs.clear_faults();

                    // THEN: the next start keeps exactly one complete data dir
                    let name = format!("{op:?} {before}");
                    recover_snapshot_install(platform.fs(), Path::new(DATA)).unwrap();
                    let data = platform.fs.read_to_string("/data/f").unwrap();
                    assert!(data == "old" || data == "new", "{name}: {data}");
                    assert!(!platform.fs.exists(INSTALL).unwrap(), "{name}");
                    assert!(!platform.fs.exists(BACKUP).unwrap(), "{name}");

                    if result.is_ok() {
                        assert_eq!(data, "new", "{name}");
                        break;
                    }
                }
            }
        }
    }

    const PARTIAL_DIR: &str = "/data.snapshot_partial";
    const ID: &str = "/data.snapshot_partial/.id";

    fn with_old_partial() -> TestPlatform {
        let platform = test_platform();
        platform.fs.create_dir_all(PARTIAL_DIR).unwrap();
        platform.fs.write(PARTIAL, "old").unwrap();
        platform.fs.write(ID, "a").unwrap();
        platform.fs.sync();
        platform
    }

    mod cleanup_stale_partial {
        use super::*;

        fn age(platform: &TestPlatform, secs: i64) -> SystemTime {
            let modified = platform.fs.metadata(PARTIAL).unwrap().modified;
            if secs < 0 {
                modified - Duration::from_secs(secs.unsigned_abs())
            } else {
                modified + Duration::from_secs(secs as u64)
            }
        }

        #[test]
        fn cleanup_stale_partial_should_keep_a_fresh_partial() {
            // GIVEN: a partial just under the TTL old
            let platform = with_old_partial();
            let now = age(&platform, SNAPSHOT_PARTIAL_TTL_SECS as i64 - 1);

            // WHEN: stale partials are cleaned up
            cleanup_stale_partial(platform.fs(), Path::new(PARTIAL_DIR), now).unwrap();

            // THEN: the partial stays for a resume
            assert_eq!(platform.fs.read_to_string(PARTIAL).unwrap(), "old");
        }

        #[test]
        fn cleanup_stale_partial_should_remove_a_stale_partial() {
            // GIVEN: a partial as old as the TTL
            let platform = with_old_partial();
            let now = age(&platform, SNAPSHOT_PARTIAL_TTL_SECS as i64);

            // WHEN: stale partials are cleaned up
            cleanup_stale_partial(platform.fs(), Path::new(PARTIAL_DIR), now).unwrap();

            // THEN: the whole partial dir is gone
            assert!(!platform.fs.exists(PARTIAL_DIR).unwrap());
        }

        #[test]
        fn cleanup_stale_partial_should_keep_a_partial_from_the_future() {
            // GIVEN: a clock that moved behind the partial's time
            let platform = with_old_partial();
            let now = age(&platform, -1);

            // WHEN: stale partials are cleaned up
            cleanup_stale_partial(platform.fs(), Path::new(PARTIAL_DIR), now).unwrap();

            // THEN: the partial stays
            assert_eq!(platform.fs.read_to_string(PARTIAL).unwrap(), "old");
        }

        #[test]
        fn cleanup_stale_partial_should_do_nothing_without_a_partial() {
            // GIVEN: no partial download
            let platform = test_platform();

            // WHEN: stale partials are cleaned up
            let result =
                cleanup_stale_partial(platform.fs(), Path::new(PARTIAL_DIR), SystemTime::now());

            // THEN: nothing fails and nothing is created
            assert!(result.is_ok());
            assert!(!platform.fs.exists(PARTIAL_DIR).unwrap());
        }

        #[test]
        fn cleanup_stale_partial_should_fail_when_the_partial_cannot_be_read() {
            // GIVEN: a partial whose metadata cannot be read
            let platform = with_old_partial();
            platform
                .fs
                .set_io_errors(FsOp::Metadata, PARTIAL, [None, Some(ErrorKind::Other)]);

            // WHEN: stale partials are cleaned up
            let result =
                cleanup_stale_partial(platform.fs(), Path::new(PARTIAL_DIR), SystemTime::now());

            // THEN: the error is reported and the partial stays
            assert!(result.is_err());
            platform.fs.clear_faults();
            assert_eq!(platform.fs.read_to_string(PARTIAL).unwrap(), "old");
        }
    }

    mod partial_resume {
        use super::*;

        #[test]
        fn partial_resume_should_start_over_without_a_partial() {
            // GIVEN: no partial download
            let platform = test_platform();

            // WHEN: the resume point is read
            let resume = partial_resume(platform.fs(), Path::new(PARTIAL_DIR)).unwrap();

            // THEN: the download starts from zero into a new partial dir
            assert_eq!(resume, (0, String::new()));
            assert!(platform.fs.exists(PARTIAL_DIR).unwrap());
        }

        #[test]
        fn partial_resume_should_return_the_length_and_id() {
            // GIVEN: a partial and its id with trailing whitespace
            let platform = with_old_partial();
            platform.fs.write(ID, "a\n").unwrap();

            // WHEN: the resume point is read
            let resume = partial_resume(platform.fs(), Path::new(PARTIAL_DIR)).unwrap();

            // THEN: the download resumes after the bytes it has
            assert_eq!(resume, (3, "a".to_string()));
        }

        #[test]
        fn partial_resume_should_start_over_without_an_id() {
            // GIVEN: a partial without its id
            let platform = with_old_partial();
            platform.fs.remove_file(ID).unwrap();

            // WHEN: the resume point is read
            let resume = partial_resume(platform.fs(), Path::new(PARTIAL_DIR)).unwrap();

            // THEN: the download starts from zero
            assert_eq!(resume, (0, String::new()));
        }

        #[test]
        fn partial_resume_should_drop_an_unreadable_id() {
            // GIVEN: a partial with an id that is not UTF-8
            let platform = with_old_partial();
            platform.fs.write(ID, [0xff, 0xfe]).unwrap();

            // WHEN: the resume point is read
            let resume = partial_resume(platform.fs(), Path::new(PARTIAL_DIR)).unwrap();

            // THEN: no id is sent, so the leader starts over
            assert_eq!(resume, (3, String::new()));
        }

        #[test]
        fn partial_resume_should_fail_when_the_dir_cannot_be_created() {
            // GIVEN: a partial dir that cannot be created
            let platform = test_platform();
            platform
                .fs
                .set_io_error(FsOp::CreateDir, PARTIAL_DIR, ErrorKind::Other);

            // WHEN: the resume point is read
            let result = partial_resume(platform.fs(), Path::new(PARTIAL_DIR));

            // THEN: the error is reported
            assert!(result.is_err());
        }
    }

    mod open_partial {
        use super::*;

        fn open(platform: &TestPlatform, status: u16, server_id: &str) -> ResyncResult<()> {
            let mut file = open_partial(
                platform.fs(),
                Path::new(PARTIAL_DIR),
                status,
                "a",
                server_id,
            )?;
            file.write_all(b"new")?;
            file.sync_data()?;
            Ok(())
        }

        #[test]
        fn open_partial_ok_should_replace_the_old_data() {
            // GIVEN: an old partial
            let platform = with_old_partial();

            // WHEN: the leader sends a whole new snapshot
            open(&platform, 200, "b").unwrap();

            // THEN: only the new snapshot and its id are kept
            assert_eq!(platform.fs.read_to_string(PARTIAL).unwrap(), "new");
            assert_eq!(platform.fs.read_to_string(ID).unwrap(), "b");
        }

        #[test]
        fn open_partial_ok_without_old_data_should_create_the_partial() {
            // GIVEN: an empty partial dir
            let platform = test_platform();
            platform.fs.create_dir_all(PARTIAL_DIR).unwrap();

            // WHEN: the leader sends a whole snapshot
            open(&platform, 200, "b").unwrap();

            // THEN: the snapshot and its id are written
            assert_eq!(platform.fs.read_to_string(PARTIAL).unwrap(), "new");
            assert_eq!(platform.fs.read_to_string(ID).unwrap(), "b");
        }

        #[test]
        fn open_partial_partial_content_should_append_to_the_old_data() {
            // GIVEN: an old partial
            let platform = with_old_partial();

            // WHEN: the leader resumes the same snapshot
            open(&platform, 206, "a").unwrap();

            // THEN: the rest is appended
            assert_eq!(platform.fs.read_to_string(PARTIAL).unwrap(), "oldnew");
            assert_eq!(platform.fs.read_to_string(ID).unwrap(), "a");
        }

        #[test]
        fn open_partial_partial_content_with_another_id_should_fail() {
            // GIVEN: an old partial
            let platform = with_old_partial();

            // WHEN: the leader resumes a different snapshot
            let result = open(&platform, 206, "b");

            // THEN: nothing is appended to the old data
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("resume id mismatch")
            );
            assert_eq!(platform.fs.read_to_string(PARTIAL).unwrap(), "old");
            assert_eq!(platform.fs.read_to_string(ID).unwrap(), "a");
        }

        #[test]
        fn open_partial_unexpected_status_should_fail() {
            // GIVEN: an old partial
            let platform = with_old_partial();

            // WHEN: the leader answers with an error status
            let result = open(&platform, 503, "b");

            // THEN: the status is reported and the partial is untouched
            assert!(result.unwrap_err().description.contains("503"));
            assert_eq!(platform.fs.read_to_string(PARTIAL).unwrap(), "old");
        }

        #[test]
        fn open_partial_ok_should_never_pair_the_new_id_with_old_data_after_a_failure_or_crash_at_every_call()
         {
            for op in [
                FsOp::Metadata,
                FsOp::Remove,
                FsOp::SyncDir,
                FsOp::Open,
                FsOp::Write,
                FsOp::SyncData,
            ] {
                for before in 0..10 {
                    // GIVEN: an old partial and a call that fails
                    let platform = with_old_partial();
                    platform.fs.set_entries_durable(false);
                    platform.fs.set_io_errors(
                        op,
                        "",
                        (0..before).map(|_| None).chain([Some(ErrorKind::Other)]),
                    );

                    // WHEN: a new snapshot starts there and the system crashes
                    let result = open(&platform, 200, "b");
                    platform.fs.crash();
                    platform.fs.clear_faults();

                    // THEN: the new id is never left next to the old data for a resume
                    let name = format!("{op:?} {before}");
                    let read = |path| platform.fs.read_to_string(path).unwrap_or_default();
                    let (id, data) = (read(ID), read(PARTIAL));
                    match id.as_str() {
                        "a" | "" => assert!(data == "old" || data.is_empty(), "{name}: {data}"),
                        _ => assert!(id == "b" && "new".starts_with(&data), "{name}: {id} {data}"),
                    }

                    if result.is_ok() {
                        break;
                    }
                }
            }
        }
    }

    mod write_stream {
        use super::*;

        const FILE: &str = "/f";

        fn chunks(
            items: Vec<Result<&'static [u8], &'static str>>,
        ) -> impl futures::Stream<Item = Result<&'static [u8], &'static str>> {
            futures::stream::iter(items)
        }

        #[tokio::test]
        async fn write_stream_should_write_every_chunk_in_order() {
            // GIVEN: an empty file
            let platform = test_platform();
            let file = platform.fs.open_write(FILE).unwrap();

            // WHEN: a stream of chunks is written to it
            let total = write_stream(file, chunks(vec![Ok(b"ab"), Ok(b""), Ok(b"cde")]), "test")
                .await
                .unwrap();

            // THEN: the file holds every chunk in order
            assert_eq!(total, 5);
            assert_eq!(platform.fs.read_to_string(FILE).unwrap(), "abcde");
        }

        #[tokio::test]
        async fn write_stream_should_fail_on_a_stream_error() {
            // GIVEN: a stream that breaks after one chunk
            let platform = test_platform();
            let file = platform.fs.open_write(FILE).unwrap();

            // WHEN: it is written to a file
            let result = write_stream(file, chunks(vec![Ok(b"ab"), Err("reset")]), "test").await;

            // THEN: the error names the stream and the first chunk is kept for a resume
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("test stream error: \"reset\"")
            );
            assert_eq!(platform.fs.read_to_string(FILE).unwrap(), "ab");
        }

        #[tokio::test]
        async fn write_stream_should_fail_on_a_write_error() {
            // GIVEN: a file that cannot be written
            let platform = test_platform();
            let file = platform.fs.open_write(FILE).unwrap();
            platform
                .fs
                .set_io_error(FsOp::Write, FILE, ErrorKind::Other);

            // WHEN: a stream is written to it
            let result = write_stream(file, chunks(vec![Ok(b"ab")]), "test").await;

            // THEN: the error is reported
            assert!(result.is_err());
        }
    }

    fn snapshot_bytes(commit: u64, files: &[(&str, &[u8])], crc: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[0u8; 16]);
        bytes.extend_from_slice(&commit.to_le_bytes());
        bytes.extend_from_slice(&(files.len() as u64).to_le_bytes());
        for (path, data) in files {
            bytes.extend_from_slice(&(path.len() as u32).to_le_bytes());
            bytes.extend_from_slice(path.as_bytes());
            bytes.extend_from_slice(&(data.len() as u64).to_le_bytes());
            bytes.extend_from_slice(data);
        }
        if crc {
            let checksum = Crc::<u64>::new(&CRC_64_XZ).checksum(&bytes);
            bytes.extend_from_slice(&checksum.to_le_bytes());
        }
        bytes
    }

    const PARTIAL: &str = "/data.snapshot_partial/data.bin";
    const EXTRACTED: &str = "/data.snapshot_install";

    fn with_partial(bytes: &[u8]) -> TestPlatform {
        let platform = test_platform();
        platform
            .fs
            .create_dir_all("/data.snapshot_partial")
            .unwrap();
        platform.fs.write(PARTIAL, bytes).unwrap();
        platform.fs.sync();
        platform
    }

    fn extract(platform: &TestPlatform, chunk_size: usize) -> ResyncResult<()> {
        extract_snapshot_binary(
            platform.fs(),
            Path::new(PARTIAL),
            Path::new(EXTRACTED),
            chunk_size,
        )
    }

    mod extract_snapshot_binary {
        use super::*;

        const PARTIALS: [(&str, &[u8]); 3] = [
            ("server_db", b"server"),
            ("alice/db", b"alice data"),
            ("alice/audit/1", b""),
        ];

        #[test]
        fn extract_snapshot_binary_should_write_every_file() {
            // GIVEN
            let platform = with_partial(&snapshot_bytes(1, &PARTIALS, true));

            // WHEN
            let result = extract(&platform, 3);

            // THEN
            assert!(result.is_ok());
            for (path, data) in PARTIALS {
                assert_eq!(
                    platform.fs.read(format!("{EXTRACTED}/{path}")).unwrap(),
                    data
                );
            }
        }

        #[test]
        fn extract_snapshot_binary_should_keep_every_file_after_the_install_swap_and_a_crash() {
            // GIVEN: directory entries survive a crash only once synced
            let platform = with_partial(&snapshot_bytes(1, &PARTIALS, true));
            platform.fs.create_dir_all("/data").unwrap();
            platform.fs.sync();
            platform.fs.set_entries_durable(false);

            // WHEN
            extract(&platform, 4).unwrap();
            swap_entries(
                platform.fs(),
                Path::new("/data"),
                Path::new(EXTRACTED),
                Path::new("/data.snapshot_bak"),
            )
            .unwrap();
            platform.fs.crash();

            // THEN
            for (path, data) in PARTIALS {
                assert_eq!(platform.fs.read(format!("/data/{path}")).unwrap(), data);
            }
        }

        #[test]
        fn extract_snapshot_binary_without_crc_trailer_should_fail() {
            // GIVEN
            let platform = with_partial(&snapshot_bytes(1, &PARTIALS, false));

            // WHEN
            let result = extract(&platform, 1024);

            // THEN
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("snapshot truncated (crc)")
            );
        }

        #[test]
        fn extract_snapshot_binary_zero_chunk_size_should_finish() {
            // GIVEN
            let platform = with_partial(&snapshot_bytes(1, &PARTIALS, true));

            // WHEN
            let result = extract(&platform, 0);

            // THEN
            assert!(result.is_ok());
            assert_eq!(
                platform.fs.read(format!("{EXTRACTED}/server_db")).unwrap(),
                b"server"
            );
        }

        #[test]
        fn extract_snapshot_binary_should_reject_a_crc_mismatch() {
            // GIVEN
            let mut bytes = snapshot_bytes(1, &PARTIALS, true);
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
            let platform = with_partial(&bytes);

            // WHEN
            let result = extract(&platform, 1024);

            // THEN
            assert!(result.unwrap_err().description.contains("CRC64 mismatch"));
        }

        #[test]
        fn extract_snapshot_binary_should_reject_a_truncated_snapshot_at_every_byte() {
            let bytes = snapshot_bytes(1, &PARTIALS, true);
            for len in 0..bytes.len() {
                // GIVEN
                let platform = with_partial(&bytes[..len]);

                // WHEN
                let result = extract(&platform, 4);

                // THEN
                let description = result.unwrap_err().description;
                assert!(
                    description.contains("snapshot truncated"),
                    "{len}: {description}"
                );
            }
        }

        #[test]
        fn extract_snapshot_binary_should_reject_an_invalid_path() {
            for path in ["../escape", "/etc/escape", "alice/../../escape", "."] {
                // GIVEN
                let platform = with_partial(&snapshot_bytes(1, &[(path, b"x")], true));

                // WHEN
                let result = extract(&platform, 1024);

                // THEN
                let description = result.unwrap_err().description;
                assert!(
                    description.contains("invalid path in snapshot"),
                    "{path}: {description}"
                );
                assert!(!platform.fs.exists("/escape").unwrap(), "{path}");
                assert!(!platform.fs.exists("/etc/escape").unwrap(), "{path}");
            }
        }

        #[test]
        fn extract_snapshot_binary_should_reject_an_invalid_path_length() {
            for (len, name) in [(0u32, "0"), (4097, "4097")] {
                // GIVEN
                let mut bytes = snapshot_bytes(1, &[], false);
                bytes[24..32].copy_from_slice(&1u64.to_le_bytes());
                bytes.extend_from_slice(&len.to_le_bytes());
                let platform = with_partial(&bytes);

                // WHEN
                let result = extract(&platform, 1024);

                // THEN
                let description = result.unwrap_err().description;
                assert!(
                    description.contains("invalid path length"),
                    "{name}: {description}"
                );
            }
        }

        #[test]
        fn extract_snapshot_binary_should_reject_a_non_utf8_path() {
            // GIVEN
            let mut bytes = snapshot_bytes(1, &[], false);
            bytes[24..32].copy_from_slice(&1u64.to_le_bytes());
            bytes.extend_from_slice(&1u32.to_le_bytes());
            bytes.push(0xff);
            let platform = with_partial(&bytes);

            // WHEN
            let result = extract(&platform, 1024);

            // THEN
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("invalid path encoding")
            );
        }

        #[test]
        fn extract_snapshot_binary_should_reject_too_many_files() {
            // GIVEN
            let mut bytes = snapshot_bytes(1, &[], false);
            bytes[24..32].copy_from_slice(&100_001u64.to_le_bytes());
            let platform = with_partial(&bytes);

            // WHEN
            let result = extract(&platform, 1024);

            // THEN
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("exceeds sanity limit")
            );
        }

        #[test]
        fn extract_snapshot_binary_should_fail_without_a_snapshot() {
            // GIVEN
            let platform = test_platform();

            // WHEN
            let result = extract(&platform, 1024);

            // THEN
            assert!(result.is_err());
        }
    }

    mod validate_snapshot_header {
        use super::*;

        #[test]
        fn validate_snapshot_header_should_accept_a_commit_at_or_ahead_of_the_current_one() {
            for commit in [5, 6] {
                // GIVEN
                let platform = with_partial(&snapshot_bytes(commit, &[], true));

                // WHEN
                let result = validate_snapshot_header(platform.fs(), Path::new(PARTIAL), 5);

                // THEN
                assert!(result.is_ok(), "{commit}");
            }
        }

        #[test]
        fn validate_snapshot_header_should_reject_a_commit_behind_the_current_one() {
            // GIVEN
            let platform = with_partial(&snapshot_bytes(4, &[], true));

            // WHEN
            let result = validate_snapshot_header(platform.fs(), Path::new(PARTIAL), 5);

            // THEN
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("is behind current commit")
            );
        }

        #[test]
        fn validate_snapshot_header_should_reject_a_truncated_header() {
            // GIVEN
            let platform = with_partial(&snapshot_bytes(5, &[], false)[..31]);

            // WHEN
            let result = validate_snapshot_header(platform.fs(), Path::new(PARTIAL), 0);

            // THEN
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("missing or truncated")
            );
        }
    }

    mod resync_error {
        use super::*;

        #[test]
        fn resync_error_should_keep_the_message() {
            // GIVEN
            let message = "log catch-up non-contiguous";

            // WHEN
            let error = ResyncError::from(message);

            // THEN
            assert_eq!(error.description, message);
        }

        #[test]
        fn resync_error_server_error_should_keep_the_description_and_drop_the_status() {
            // GIVEN
            let server_error = ServerError::new(StatusCode::NOT_FOUND, "db not found");

            // WHEN
            let error = ResyncError::from(server_error);

            // THEN
            assert_eq!(error.description, "db not found");
        }
    }
}
