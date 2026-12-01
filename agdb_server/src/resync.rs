use crate::action::ClusterAction;
use crate::action::ResyncTarget;
use crate::action::Share;
use crate::cluster::Cluster;
use crate::config::Config;
use crate::raft;
use crate::raft::Log;
use crate::raft::Storage;
use crate::server_db::SERVER_DB_FILE;
use crate::server_db::ServerDb;
use crate::server_db::ServerStorage;
use crate::server_error::ServerError;
use crate::server_state::ServerPlatform;
use crate::utilities::finish_swap_entries;
use crate::utilities::remove_any;
use crate::utilities::remove_file_if_exists;
use crate::utilities::rename_durable;
use crate::utilities::swap_entries;
use crate::wire;
use agdb_api::DbKind;
use agplatform::BoxFuture;
use agplatform::Clock;
use agplatform::Fs;
use agplatform::HttpRequest;
use agplatform::OpenWriteOptions;
use agplatform::Platform;
use agplatform::Request;
use agplatform::RequestOutput;
use agplatform::WriteFile;
use agplatform::interceptor::Sink;
use axum::http::StatusCode;
use crc::CRC_64_XZ;
use crc::Crc;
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
    let leader = cluster.raft().leader();
    let leader_index = match leader {
        Some(l) if l as usize != cluster.index => l as usize,
        _ => {
            return Err(ResyncError::from(
                "Cannot resync: no leader available or this node is the leader",
            ));
        }
    };

    cluster.resync.store(true, Ordering::Relaxed);

    // WHY: a write queued before the resync must not land in the log the resync replaces.
    if let Err(e) = cluster.flush().await {
        cluster.resync.store(false, Ordering::Relaxed);
        return Err(ResyncError::from(e.description));
    }

    if !force_snapshot {
        let from_index = cluster.storage.log_commit();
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

    let request = cluster.nodes[leader_index]
        .http_client()
        .get(&logs_url)
        .bearer_auth(&config.cluster_token)
        .header(axum::http::header::ACCEPT, wire::CONTENT_TYPE)
        .timeout(Duration::from_secs(600));
    let mut sink = CatchupSink::new(from_index);
    cluster
        .platform
        .request()
        .send_async_with_sink(request, &mut sink)
        .await
        .map_err(|e| request_error("log catch-up", e))?;
    let (entries, commit_index) = sink.finish()?;
    let entry_count = entries.len();
    let last_index = entries.last().map(|log| log.index);

    if let Some(last_index) = last_index {
        if commit_index > last_index {
            return Err(ResyncError::from(format!(
                "log catch-up commit_index {commit_index} exceeds last applied index {last_index}",
            )));
        }

        let mut writes: Vec<raft::Write<ClusterAction>> =
            entries.into_iter().map(raft::Write::Append).collect();
        writes.push(raft::Write::Commit(commit_index));
        // WHY: one job, the writer runs it whole, so no other write lands between the entries and their commit.
        cluster.write(writes).await?;

        let position = cluster.storage.journal.position();

        if position.index < last_index || position.commit < commit_index {
            return Err(ResyncError::from(format!(
                "log catch-up stored the log to {} committed at {}, expected {last_index} committed at {commit_index}",
                position.index, position.commit
            )));
        }
    }

    cluster.raft().refresh_local_from_storage();

    crate::info!(
        "[{}] Log catch-up complete: {} entries applied, commit_index={}",
        cluster.index,
        entry_count,
        commit_index
    );

    Ok(())
}

const MAX_CATCHUP_ENTRIES: u64 = 100_000;

/// Decodes the entries of a log catch-up response as its body arrives.
struct CatchupSink {
    from_index: u64,
    binary: bool,
    buf: Vec<u8>,
    header: Option<(u64, u64)>,
    entries: Vec<Log<ClusterAction>>,
}

impl CatchupSink {
    fn new(from_index: u64) -> Self {
        Self {
            from_index,
            binary: false,
            buf: Vec::new(),
            header: None,
            entries: Vec::new(),
        }
    }

    fn push(&mut self, data: &[u8]) -> ResyncResult<()> {
        self.buf.extend_from_slice(data);
        let mut pos = 0;

        let (entry_count, _) = match self.header {
            Some(header) => header,
            None if self.buf.len() < 16 => return Ok(()),
            None => {
                let entry_count = u64::from_le_bytes(self.buf[0..8].try_into().unwrap());
                let commit_index = u64::from_le_bytes(self.buf[8..16].try_into().unwrap());
                if entry_count > MAX_CATCHUP_ENTRIES {
                    return Err(ResyncError::from(format!(
                        "log catch-up entry count {entry_count} exceeds limit {MAX_CATCHUP_ENTRIES}",
                    )));
                }
                pos = 16;
                *self.header.insert((entry_count, commit_index))
            }
        };

        while (self.entries.len() as u64) < entry_count {
            let Some(len) = self.buf.get(pos..pos + 8) else {
                break;
            };
            let start = pos + 8;
            let end = start.saturating_add(u64::from_le_bytes(len.try_into().unwrap()) as usize);
            let Some(bytes) = self.buf.get(start..end) else {
                break;
            };
            let log = self.decode(bytes)?;
            let expected = self.entries.last().map_or(self.from_index, |log| log.index) + 1;

            if log.index != expected {
                return Err(ResyncError::from(format!(
                    "log catch-up non-contiguous: expected index {expected}, got {}",
                    log.index
                )));
            }

            self.entries.push(log);
            pos = end;
        }

        self.buf.drain(..pos);
        Ok(())
    }

    fn decode(&self, bytes: &[u8]) -> ResyncResult<Log<ClusterAction>> {
        // WHY: older leaders ignore the Accept header and send JSON entries.
        if self.binary {
            wire::decode(bytes).map_err(|e| {
                ResyncError::from(format!(
                    "log catch-up deserialization error: {}",
                    e.description
                ))
            })
        } else {
            serde_json::from_slice(bytes)
                .map_err(|e| ResyncError::from(format!("log catch-up deserialization error: {e}")))
        }
    }

    fn finish(self) -> ResyncResult<(Vec<Log<ClusterAction>>, u64)> {
        let Some((entry_count, commit_index)) = self.header else {
            return Err(ResyncError::from(
                "log catch-up response too small (missing header)",
            ));
        };

        if (self.entries.len() as u64) < entry_count {
            return Err(ResyncError::from(format!(
                "log catch-up truncated: {} of {entry_count} entries",
                self.entries.len()
            )));
        }

        Ok((self.entries, commit_index))
    }
}

impl Sink<HttpRequest> for CatchupSink {
    fn head<'a>(&'a mut self, head: &'a RequestOutput) -> BoxFuture<'a, agplatform::Result> {
        self.binary = head
            .headers
            .get(axum::http::header::CONTENT_TYPE)
            .is_some_and(|value| value == wire::CONTENT_TYPE);
        Box::pin(std::future::ready(Ok(())))
    }

    fn write<'a>(&'a mut self, (): (), data: &'a [u8]) -> BoxFuture<'a, agplatform::Result> {
        Box::pin(std::future::ready(self.push(data).map_err(sink_error)))
    }
}

/// Writes the body of a download to the file that `open` returns for its head.
struct FileSink<W, O> {
    open: O,
    file: Option<W>,
    written: u64,
}

impl<W, O> FileSink<W, O> {
    fn new(open: O) -> Self {
        Self {
            open,
            file: None,
            written: 0,
        }
    }
}

impl<W, O> Sink<HttpRequest> for FileSink<W, O>
where
    W: Write + Send + 'static,
    O: FnMut(&RequestOutput) -> ResyncResult<W> + Send,
{
    fn head<'a>(&'a mut self, head: &'a RequestOutput) -> BoxFuture<'a, agplatform::Result> {
        let opened = (self.open)(head).map(|file| self.file = Some(file));
        Box::pin(std::future::ready(opened.map_err(sink_error)))
    }

    fn write<'a>(&'a mut self, (): (), data: &'a [u8]) -> BoxFuture<'a, agplatform::Result> {
        Box::pin(async move {
            let mut file = self
                .file
                .take()
                .ok_or_else(|| agplatform::Error::other("download body before its head"))?;
            let data = data.to_vec();
            let len = data.len() as u64;
            let file = tokio::task::spawn_blocking(move || file.write_all(&data).map(|()| file))
                .await
                .map_err(agplatform::Error::other)
                .and_then(|written| written.map_err(agplatform::Error::other))?;
            self.file = Some(file);
            self.written += len;
            Ok(())
        })
    }
}

fn sink_error(error: ResyncError) -> agplatform::Error {
    agplatform::Error::other(error.description)
}

/// The error of a request for `what`: its status and body when the response
/// is not a success, the failure to send or receive it otherwise.
fn request_error(what: &str, error: agplatform::Error) -> ResyncError {
    match error.request_output() {
        Some(output) if !output.success => ResyncError::from(format!(
            "{what} returned {}: {}",
            output.status,
            output.text_lossy()
        )),
        _ => ResyncError::from(format!("{what} failed: {}", error.description())),
    }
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
    (
        sibling(data_dir, "snapshot_partial"),
        sibling(data_dir, "snapshot_install"),
        sibling(data_dir, "snapshot_bak"),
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

/// The temp dir of a per-DB resync: `{data_dir}.resync/{owner}/{db}`, or
/// `{data_dir}.resync_server_db` for the server_db, as a username may be
/// `server_db` too.
fn resync_temp_dir(data_dir: &Path, owner: &str, db: &str, is_server_db: bool) -> PathBuf {
    let (users, server_db) = resync_dirs(data_dir);
    if is_server_db {
        server_db
    } else {
        users.join(owner).join(db)
    }
}

fn resync_dirs(data_dir: &Path) -> (PathBuf, PathBuf) {
    (
        sibling(data_dir, "resync"),
        sibling(data_dir, "resync_server_db"),
    )
}

fn sibling(data_dir: &Path, suffix: &str) -> PathBuf {
    let dir_name = data_dir.file_name().unwrap_or_default().to_string_lossy();
    data_dir.with_file_name(format!("{dir_name}.{suffix}"))
}

/// Removes the temp dirs that per-DB resyncs left behind, e.g. by a crash.
/// Only at startup, when no resync runs.
pub(crate) fn remove_resync_temp_dirs(fs: &impl Fs, data_dir: &Path) -> ResyncResult<()> {
    let (users, server_db) = resync_dirs(data_dir);
    for dir in [users, server_db] {
        if fs.exists(&dir)? {
            remove_any(fs, &dir)?;
        }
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

    cleanup_stale_partial(fs, &partial_dir, cluster.platform.clock().now())?;
    download_snapshot_to_partial(fs, cluster, config, node_index, &partial_dir).await?;

    let partial_file = partial_dir.join(SNAPSHOT_PARTIAL_FILE);
    let current_commit = cluster.storage.log_commit();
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

    // WHY: nothing may write the cluster log while it is replaced, and the raft lock stays free for the ceremonies.
    let writer = cluster.hold_writer().await?;
    let installed =
        install_snapshot(cluster, config, &partial_dir, &install_dir, &backup_dir).await;

    // WHY: the handles point to the placeholders since close_handles, the node serves its own data until the next attempt.
    if installed.is_err()
        && let Err(e) = reopen_data(cluster, config).await
    {
        crate::error!(
            "[{}] Failed to reopen the data after a failed snapshot install: {}",
            cluster.index,
            e.description
        );
    }

    cluster.raft().refresh_local_from_storage();
    drop(writer);
    installed?;

    let _ = remove_any(fs, &install_dir);
    let _ = remove_any(fs, &partial_dir);

    Ok(())
}

async fn install_snapshot<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
    partial_dir: &Path,
    install_dir: &Path,
    backup_dir: &Path,
) -> ResyncResult<()> {
    let fs = cluster.platform.fs();
    let data_dir = Path::new(&config.data_dir);
    cluster.storage.close_handles(partial_dir).await?;

    // WHY: the marker swap lets recover_snapshot_install finish or undo it after a crash at any step.
    swap_entries(fs, data_dir, install_dir, backup_dir)?;

    if let Err(e) = cluster.storage.reinit(config).await {
        let _ = swap_entries(fs, data_dir, install_dir, backup_dir);
        let _ = remove_any(fs, install_dir);
        let _ = remove_any(fs, partial_dir);
        return Err(e.into());
    }

    Ok(())
}

async fn reopen_data<P: ServerPlatform>(cluster: &Cluster<P>, config: &Config) -> ResyncResult<()> {
    recover_snapshot_install(cluster.platform.fs(), Path::new(&config.data_dir))?;
    Ok(cluster.storage.reinit(config).await?)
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

    let mut request = cluster.nodes[node_index]
        .http_client()
        .get(&snapshot_url)
        .bearer_auth(&config.cluster_token)
        .timeout(Duration::from_secs(600));

    if resume_offset > 0 && !resume_id.is_empty() {
        request = request
            .header("range", format!("bytes={resume_offset}-"))
            .header("x-snapshot-resume-id", &resume_id);
    }

    let mut sink = FileSink::new(|head: &RequestOutput| {
        let server_id = head
            .headers
            .get("x-snapshot-id")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        open_partial(fs, partial_dir, head.status, &resume_id, server_id)
    });
    cluster
        .platform
        .request()
        .send_async_with_sink(request, &mut sink)
        .await
        .map_err(|e| request_error("snapshot request", e))?;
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

/// The logs after `from` up to `to` the snapshot of the target holds, they are
/// skipped. Fails on a log the snapshot holds only in part.
fn skipped_logs<P: ServerPlatform>(
    cluster: &Cluster<P>,
    target: &ResyncTarget,
    from: u64,
    to: u64,
) -> ResyncResult<Vec<Log<ClusterAction>>> {
    let mut skipped = Vec::new();

    for log in cluster.storage.cluster_log.logs_since(from)? {
        if log.index > to {
            break;
        }

        match log.data.snapshot_share(target) {
            Share::All => skipped.push(log),
            Share::None => {}
            Share::Part => {
                return Err(ResyncError::from(format!(
                    "per-DB resync: log {} ({}) changed the db and the server db",
                    log.index,
                    log.data.name()
                )));
            }
        }
    }

    Ok(skipped)
}

/// Replaces the db with the one of the source node and returns the log index
/// up to which the downloaded db holds every log of it.
pub(crate) async fn resync_single_db<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
    owner: &str,
    db: &str,
    source: usize,
) -> ResyncResult<u64> {
    let fs = cluster.platform.fs();
    let is_server_db = owner == RESYNC_SERVER_DB_OWNER && db == RESYNC_SERVER_DB_NAME;

    if !is_server_db {
        validate_resync_name(owner, "owner")?;
        validate_resync_name(db, "db")?;
    }

    if source == cluster.index {
        return Err(ResyncError::from("per-DB resync: the source is this node"));
    }

    let target = if is_server_db {
        ResyncTarget::ServerDb
    } else {
        ResyncTarget::UserDb(owner, db)
    };
    let snapshot_lock = cluster.storage.snapshot_lock.clone();
    let db_pool = cluster.storage.db_pool.clone();
    let server_db = cluster.storage.db.clone();

    // WHY: the logs of the db wait from here, the snapshot must hold every log of it up to this point.
    let hold = cluster.storage.hold(target.access()).await?;
    let source_base_url = cluster.nodes[source].base_url();

    let url = if is_server_db {
        format!(
            "{source_base_url}/api/v1/cluster/snapshot/server_db?log_index={}",
            hold.admitted
        )
    } else {
        format!(
            "{source_base_url}/api/v1/cluster/snapshot/{owner}/{db}?log_index={}",
            hold.admitted
        )
    };

    let temp_dir = resync_temp_dir(Path::new(&config.data_dir), owner, db, is_server_db);
    if fs.exists(&temp_dir)? {
        remove_any(fs, &temp_dir)?;
    }
    fs.create_dir_all(&temp_dir)?;
    let _temp_guard = TempDirGuard {
        fs,
        dir: temp_dir.clone(),
    };
    let data_bin = temp_dir.join(SNAPSHOT_PARTIAL_FILE);

    let request = cluster.nodes[source]
        .http_client()
        .get(&url)
        .bearer_auth(&config.cluster_token)
        .timeout(Duration::from_secs(600));
    let mut sink = FileSink::new(|_: &RequestOutput| {
        fs.open_write_options(
            &data_bin,
            OpenWriteOptions::new().create().truncate().write_only(),
        )
        .map_err(ResyncError::from)
    });
    let response = match cluster
        .platform
        .request()
        .send_async_with_sink(request, &mut sink)
        .await
    {
        Ok(response) => response,
        Err(e)
            if !is_server_db
                && e.request_output()
                    .is_some_and(|output| output.status == StatusCode::NOT_FOUND.as_u16()) =>
        {
            crate::info!(
                "[{}] per-DB resync: {}/{} not found on node {}, removing locally",
                cluster.index,
                owner,
                db,
                source,
            );
            let _snapshot_guard = snapshot_lock.write().await;

            match db_pool.delete_db(owner, db).await {
                Ok(()) => {}
                Err(e) if e.status == StatusCode::NOT_FOUND => {}
                Err(e) => return Err(e.into()),
            }
            return Ok(hold.admitted);
        }
        Err(e) => return Err(request_error("per-DB resync download", e)),
    };

    let db_type = match response
        .headers
        .get("x-db-type")
        .and_then(|v| v.to_str().ok())
    {
        Some("memory") => DbKind::Memory,
        Some("file") => DbKind::File,
        _ => DbKind::Mapped,
    };
    let snapshot_log_index = response
        .headers
        .get(crate::routes::resync::SNAPSHOT_LOG_INDEX)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| ResyncError::from("per-DB resync: the snapshot has no log index"))?;

    let written = sink.written;
    // WHY: closes the download, the extraction reads it.
    drop(sink);

    crate::info!(
        "[{}] per-DB resync downloaded: {}/{} ({} bytes)",
        cluster.index,
        owner,
        db,
        written
    );

    let install_dir = temp_dir.join("install");
    extract_snapshot(
        cluster.platform.clone(),
        &data_bin,
        &install_dir,
        config.cluster_max_chunk_size as usize,
    )
    .await?;

    if snapshot_log_index < hold.admitted {
        return Err(ResyncError::from(format!(
            "per-DB resync: the snapshot at log {snapshot_log_index} misses logs up to {}",
            hold.admitted
        )));
    }

    let timeout = Duration::from_millis(config.cluster_term_timeout_ms * 2);

    if !cluster
        .storage
        .wait_admitted(snapshot_log_index, timeout)
        .await
    {
        return Err(ResyncError::from(format!(
            "per-DB resync: log {snapshot_log_index} of the snapshot was not reached"
        )));
    }

    let skipped = skipped_logs(cluster, &target, hold.admitted, snapshot_log_index)?;
    // WHY: a restart before the release must not run them on the installed db, nor drop them on the old one.
    cluster
        .storage
        .cluster_log
        .logs_started(skipped.iter().filter_map(|log| log.db_id).collect())?;

    let _snapshot_guard = snapshot_lock.write().await;

    if !hold.is_active() {
        return Err(ResyncError::from(
            "per-DB resync: the execution of the logs restarted",
        ));
    }

    if is_server_db {
        install_server_db(
            &cluster.platform,
            &install_dir,
            &config.data_dir,
            &server_db,
        )?;
    } else {
        db_pool
            .resync_db(owner, db, db_type, &install_dir, config)
            .await?;
    }

    hold.release(skipped.iter().map(|log| log.index).collect());

    crate::info!(
        "[{}] per-DB resync complete: {}/{} at log {} from node {}",
        cluster.index,
        owner,
        db,
        snapshot_log_index,
        source,
    );

    Ok(snapshot_log_index)
}

struct ResyncInProgressGuard {
    set: Arc<std::sync::Mutex<std::collections::HashSet<(String, String)>>>,
    key: (String, String),
}

impl Drop for ResyncInProgressGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.set.lock() {
            guard.remove(&self.key);
        }
    }
}

/// Resyncs the dbs from the source node one after another in the background,
/// skipping those already being resynced.
pub(crate) fn spawn_db_resyncs<P: ServerPlatform>(
    cluster: Cluster<P>,
    config: Config,
    dbs: Vec<(String, String)>,
    source: usize,
) {
    tokio::spawn(async move {
        for (owner, db) in dbs {
            let key = (owner.clone(), db.clone());

            if !cluster
                .resync_in_progress
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key.clone())
            {
                crate::info!(
                    "[{}] Skipping per-DB resync for {}/{}: already in progress",
                    cluster.index,
                    owner,
                    db,
                );
                continue;
            }

            let _guard = ResyncInProgressGuard {
                set: cluster.resync_in_progress.clone(),
                key,
            };

            crate::info!(
                "[{}] Per-DB resync of {}/{} from node {}",
                cluster.index,
                owner,
                db,
                source
            );

            match resync_single_db(&cluster, &config, &owner, &db, source).await {
                Ok(through) => {
                    cluster
                        .storage
                        .clear_resolved_indices(&owner, &db, through)
                        .await;
                }
                Err(e) => {
                    crate::error!(
                        "[{}] Per-DB resync failed for {}/{}: {}",
                        cluster.index,
                        owner,
                        db,
                        e.description
                    );
                    // WHY: the failures stay reported so the leader asks again.
                    let storage = &cluster.storage;
                    if let Ok(indices) = storage.cluster_log.failed_indices() {
                        *storage
                            .failed_indices
                            .write()
                            .unwrap_or_else(|e| e.into_inner()) = indices;
                    }
                }
            }
        }
    });
}

/// Replaces the server_db in `data_dir` with the validated one of an
/// extracted snapshot and switches the live `server_db` to it.
fn install_server_db<P: ServerPlatform>(
    platform: &Arc<P>,
    install_dir: &Path,
    data_dir: &str,
    server_db: &ServerDb<P>,
) -> ResyncResult<()> {
    let fs = platform.fs();
    let server_db_src = install_dir.join(SERVER_DB_FILE);
    if !fs.exists(&server_db_src)? {
        return Err(ResyncError::from(
            "per-DB resync: server_db not found in snapshot",
        ));
    }
    let server_db_dst = format!("{data_dir}/{SERVER_DB_FILE}");
    let server_db_tmp = format!("{data_dir}/.server_db_resync_tmp");
    let server_db_live = format!("{data_dir}/.server_db_resync_live");

    // WHY: validating a synced copy keeps the original intact when the download is unusable.
    fs.copy(&server_db_src, &server_db_tmp)?;
    fs.open_write_options(&server_db_tmp, OpenWriteOptions::new().write_only())?
        .sync_all()?;

    // WHY: the handle is dropped before the rename so no two live Db instances share the file.
    match ServerStorage::with_platform(platform.clone(), &server_db_tmp)
        .and_then(agdb::DbImpl::with_data)
    {
        Ok(db) => crate::utilities::log_migration(&server_db_tmp, &db),
        Err(e) => {
            let _ = fs.remove_file(&server_db_tmp);
            return Err(ResyncError::from(format!(
                "per-DB resync: downloaded server_db is invalid: {e}"
            )));
        }
    }

    // WHY: an open file cannot be replaced on every platform, the live db moves to a copy meanwhile and is never empty.
    let replaced = fs
        .copy(&server_db_tmp, &server_db_live)
        .map_err(ResyncError::from)
        .and_then(|_| Ok(server_db.db.restore(&server_db_live)?))
        .and_then(|()| {
            rename_durable(fs, Path::new(&server_db_tmp), Path::new(&server_db_dst))
                .map_err(ResyncError::from)
        });
    let restored = server_db.db.restore(&server_db_dst);
    let _ = remove_file_if_exists(fs, Path::new(&server_db_tmp));
    let _ = remove_file_if_exists(fs, Path::new(&server_db_live));
    replaced?;
    Ok(restored?)
}

/// Two nodes on their own test platforms: a follower of the node at
/// [`LEADER`](test_cluster::LEADER), whose requests the tests answer with
/// the responses of the handlers of a single node, the leader.
#[cfg(test)]
pub(crate) mod test_cluster {
    use crate::raft::RequestType;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use crate::server_state::test_state_with;
    use crate::user_id::ClusterId;
    use crate::user_id::UserId;
    use agdb::QueryBuilder;
    use agdb_api::DbKind;
    use agdb_api::Queries;
    use agdb_api::config_impl::ConfigImpl;
    use agplatform::RequestOutput;
    use agplatform::test_platform::TestPlatform;
    use axum::extract::Path;
    use axum::extract::Query;
    use axum::extract::State;

    pub(crate) const LEADER: &str = "http://leader:3000";
    pub(crate) const DB_SNAPSHOT: &str = "GET http://leader:3000/api/v1/cluster/snapshot/admin/db";
    pub(crate) const SERVER_DB_SNAPSHOT: &str =
        "GET http://leader:3000/api/v1/cluster/snapshot/server_db";
    pub(crate) const SNAPSHOT: &str = "GET http://leader:3000/api/v1/cluster/snapshot";
    pub(crate) const LOGS: &str = "GET http://leader:3000/api/v1/cluster/logs";

    pub(crate) type Node = ServerState<TestPlatform>;

    pub(crate) async fn follower() -> Node {
        let config = crate::config::default_config();
        let node = test_state_with(ConfigImpl {
            data_dir: "/data".to_string(),
            cluster: vec![config.server_url(), LEADER.to_string()],
            ..config
        })
        .await;
        let request = node
            .cluster
            .raft()
            .request_from(1, RequestType::ResyncDbs(Vec::new()));
        node.cluster.request(&request).await;
        node
    }

    /// A leader with `admin/db` of `nodes` nodes, added by its log.
    pub(crate) async fn leader(nodes: u64) -> Node {
        let leader = test_state().await;
        let admin = leader
            .server_db
            .find_user_id("admin")
            .await
            .unwrap()
            .unwrap();
        crate::routes::db::add(
            UserId(admin),
            State(leader.cluster.clone()),
            State(leader.server_db.clone()),
            Path(("admin".to_string(), "db".to_string())),
            Query(crate::routes::db::DbTypeParam {
                db_type: DbKind::Mapped,
            }),
        )
        .await
        .unwrap();
        insert_nodes(&leader, nodes).await;
        leader
    }

    pub(crate) async fn add_db(node: &Node, nodes: u64) {
        node.db_pool
            .add_db("admin", "db", DbKind::Mapped)
            .await
            .unwrap();
        insert_nodes(node, nodes).await;
    }

    async fn insert_nodes(node: &Node, nodes: u64) {
        node.db_pool
            .exec_mut(
                "admin",
                "db",
                "admin",
                Queries(vec![
                    QueryBuilder::insert().nodes().count(nodes).query().into(),
                ]),
            )
            .await
            .unwrap();
    }

    pub(crate) async fn node_count(node: &Node) -> u64 {
        node.db_pool
            .exec(
                "admin",
                "db",
                Queries(vec![QueryBuilder::select().node_count().query().into()]),
            )
            .await
            .unwrap()[0]
            .result
    }

    pub(crate) async fn output(response: axum::response::Response) -> RequestOutput {
        let (parts, body) = response.into_parts();
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        RequestOutput {
            headers: parts.headers,
            ..RequestOutput::status(parts.status.as_u16()).body(body.to_vec())
        }
    }

    /// Every log up to this index of the node was given to its execution.
    pub(crate) fn admitted(node: &Node) -> u64 {
        node.cluster.storage.executed.borrow().admitted()
    }

    // WHY: the leader of these tests runs its own log, its snapshot is stamped as one taken at the log of the follower.
    fn at(mut output: RequestOutput, log_index: u64) -> RequestOutput {
        output
            .headers
            .insert(crate::routes::resync::SNAPSHOT_LOG_INDEX, log_index.into());
        output
    }

    pub(crate) async fn db_snapshot(leader: &Node, log_index: u64) -> RequestOutput {
        let output = output(
            crate::routes::resync::snapshot_db(
                ClusterId(),
                State(leader.cluster.clone()),
                State(leader.config.clone()),
                State(leader.server_db.clone()),
                Path(("admin".to_string(), "db".to_string())),
                Query(crate::routes::resync::DbSnapshotQuery::default()),
            )
            .await
            .unwrap(),
        )
        .await;
        at(output, log_index)
    }

    pub(crate) async fn server_db_snapshot(leader: &Node, log_index: u64) -> RequestOutput {
        let output = output(
            crate::routes::resync::snapshot_server_db(
                ClusterId(),
                State(leader.cluster.clone()),
                State(leader.config.clone()),
                State(leader.server_db.clone()),
                Query(crate::routes::resync::DbSnapshotQuery::default()),
            )
            .await
            .unwrap(),
        )
        .await;
        at(output, log_index)
    }

    pub(crate) async fn snapshot(leader: &Node) -> RequestOutput {
        output(
            crate::routes::resync::snapshot(
                ClusterId(),
                State(leader.cluster.clone()),
                State(leader.config.clone()),
                axum::http::HeaderMap::new(),
            )
            .await
            .unwrap(),
        )
        .await
    }

    pub(crate) async fn logs(leader: &Node, from_index: u64) -> RequestOutput {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::ACCEPT,
            crate::wire::CONTENT_TYPE.parse().unwrap(),
        );
        output(
            crate::routes::resync::logs(
                ClusterId(),
                State(leader.cluster.clone()),
                State(leader.config.clone()),
                Query(crate::routes::resync::LogsQuery { from_index }),
                headers,
            )
            .await
            .unwrap(),
        )
        .await
    }

    pub(crate) fn hold_cluster_log(
        platform: &TestPlatform,
        data_dir: &str,
    ) -> Vec<agplatform::TestFsGate> {
        [
            crate::cluster_log::CLUSTER_LOG_FILE.to_string(),
            format!(".{}", crate::cluster_log::CLUSTER_LOG_FILE),
        ]
        .into_iter()
        .map(|file| {
            platform.fs.set_pending(
                agplatform::test_platform::test_fs::FsOp::Write,
                format!("{data_dir}/{file}"),
            )
        })
        .collect()
    }

    pub(crate) async fn advance(node: &Node, duration: std::time::Duration) {
        let step = std::time::Duration::from_millis(10);

        for _ in 0..duration.as_millis() / step.as_millis() {
            node.platform.clock.advance(step);
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    }

    /// Waits until `done`, failing after about 10 seconds.
    #[track_caller]
    pub(crate) fn until(mut done: impl AsyncFnMut() -> bool) -> impl Future<Output = ()> {
        let caller = std::panic::Location::caller();

        async move {
            for _ in 0..10_000 {
                if done().await {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            panic!("timed out waiting at {caller}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::TestFs;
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

    mod install_server_db {
        use super::*;
        use agdb::DbImpl;
        use agdb::QueryBuilder;

        const DATA: &str = "/data";
        const INSTALL: &str = "/install";

        fn insert_alias(db: &DbImpl<ServerStorage<TestPlatform>>, alias: &str) {
            db.exec_mut(QueryBuilder::insert().nodes().aliases(alias).query())
                .unwrap();
        }

        fn aliases(db: &DbImpl<ServerStorage<TestPlatform>>) -> Vec<String> {
            let mut aliases: Vec<String> = db
                .exec(QueryBuilder::select().aliases().query())
                .unwrap()
                .elements
                .iter()
                .map(|e| e.values[0].value.to_string())
                .filter(|alias| ["old", "new", "after"].contains(&alias.as_str()))
                .collect();
            aliases.sort();
            aliases
        }

        fn stored_aliases(platform: &Arc<TestPlatform>) -> Vec<String> {
            aliases(
                &DbImpl::with_data(
                    ServerStorage::with_platform(
                        platform.clone(),
                        &format!("{DATA}/{SERVER_DB_FILE}"),
                    )
                    .unwrap(),
                )
                .unwrap(),
            )
        }

        /// The live server_db with "old" and an extracted snapshot with "new".
        fn staged() -> (Arc<TestPlatform>, ServerDb<TestPlatform>) {
            let platform = Arc::new(test_platform());
            platform.fs.create_dir_all(DATA).unwrap();
            platform.fs.create_dir_all(INSTALL).unwrap();
            let server_db =
                ServerDb::new(platform.clone(), &format!("{DATA}/{SERVER_DB_FILE}"), 0).unwrap();
            insert_alias(&server_db.db, "old");
            insert_alias(
                &DbImpl::with_data(
                    ServerStorage::with_platform(
                        platform.clone(),
                        &format!("{INSTALL}/{SERVER_DB_FILE}"),
                    )
                    .unwrap(),
                )
                .unwrap(),
                "new",
            );
            platform.fs.sync();
            (platform, server_db)
        }

        fn install(
            platform: &Arc<TestPlatform>,
            server_db: &ServerDb<TestPlatform>,
        ) -> ResyncResult {
            install_server_db(platform, Path::new(INSTALL), DATA, server_db)
        }

        fn temp_files_left(platform: &Arc<TestPlatform>) -> bool {
            platform.fs.exists("/data/.server_db_resync_tmp").unwrap()
                || platform.fs.exists("/data/.server_db_resync_live").unwrap()
        }

        #[test]
        fn install_server_db_should_replace_the_live_server_db() {
            // GIVEN
            let (platform, server_db) = staged();

            // WHEN
            install(&platform, &server_db).unwrap();

            // THEN
            assert_eq!(aliases(&server_db.db), ["new"]);
            insert_alias(&server_db.db, "after");
            drop(server_db);
            assert_eq!(stored_aliases(&platform), ["after", "new"]);
            assert!(!temp_files_left(&platform));
        }

        #[test]
        fn install_server_db_without_a_server_db_should_fail_and_keep_the_original() {
            // GIVEN
            let (platform, server_db) = staged();
            platform
                .fs
                .remove_file(format!("{INSTALL}/{SERVER_DB_FILE}"))
                .unwrap();

            // WHEN
            let result = install(&platform, &server_db);

            // THEN
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("server_db not found in snapshot")
            );
            assert_eq!(aliases(&server_db.db), ["old"]);
        }

        #[test]
        fn install_server_db_invalid_should_fail_and_keep_the_original() {
            // GIVEN
            let (platform, server_db) = staged();
            platform
                .fs
                .write(format!("{INSTALL}/{SERVER_DB_FILE}"), b"not a database")
                .unwrap();

            // WHEN
            let result = install(&platform, &server_db);

            // THEN
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("downloaded server_db is invalid")
            );
            assert_eq!(aliases(&server_db.db), ["old"]);
            assert!(!temp_files_left(&platform));
        }

        #[test]
        fn install_server_db_failing_rename_should_fail_and_keep_the_live_original() {
            // GIVEN
            let (platform, server_db) = staged();
            platform.fs.set_io_error(FsOp::Rename, "", ErrorKind::Other);

            // WHEN
            let result = install(&platform, &server_db);

            // THEN
            assert!(result.is_err());
            assert_eq!(aliases(&server_db.db), ["old"]);
            insert_alias(&server_db.db, "after");
            drop(server_db);
            assert_eq!(stored_aliases(&platform), ["after", "old"]);
            assert!(!temp_files_left(&platform));
        }

        #[test]
        fn install_server_db_should_leave_the_old_or_new_server_db_after_a_failure_or_crash_at_every_call()
         {
            for op in [
                FsOp::Open,
                FsOp::Read,
                FsOp::Write,
                FsOp::Flush,
                FsOp::Seek,
                FsOp::SetLen,
                FsOp::SyncAll,
                FsOp::SyncData,
                FsOp::Lock,
                FsOp::Metadata,
                FsOp::Rename,
                FsOp::SyncDir,
                FsOp::Remove,
            ] {
                let mut before = 0;
                loop {
                    // GIVEN: directory entries survive a crash only once synced
                    let (platform, server_db) = staged();
                    platform.fs.set_entries_durable(false);
                    platform.fs.set_io_errors(
                        op,
                        "",
                        (0..before).map(|_| None).chain([Some(ErrorKind::Other)]),
                    );

                    // WHEN: the install fails there and the system crashes
                    let result = install(&platform, &server_db);
                    let live = aliases(&server_db.db);
                    drop(server_db);
                    platform.fs.crash();
                    platform.fs.clear_faults();

                    // THEN: the server_db opens with exactly the old or the new content
                    let name = format!("{op:?} {before}");
                    let stored = stored_aliases(&platform);
                    assert!(stored == ["old"] || stored == ["new"], "{name}: {stored:?}");

                    if result.is_ok() {
                        assert_eq!(live, ["new"], "{name}");
                        assert_eq!(stored, ["new"], "{name}");
                        break;
                    }

                    before += 1;
                    assert!(before < 1000, "{name}: never succeeded");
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
                cleanup_stale_partial(platform.fs(), Path::new(PARTIAL_DIR), platform.clock.now());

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
                cleanup_stale_partial(platform.fs(), Path::new(PARTIAL_DIR), platform.clock.now());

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

    mod file_sink {
        use super::*;

        const FILE: &str = "/f";

        fn sink(
            platform: &TestPlatform,
        ) -> FileSink<
            <TestFs as Fs>::WriteHandle,
            impl FnMut(&RequestOutput) -> ResyncResult<<TestFs as Fs>::WriteHandle> + Send + '_,
        > {
            FileSink::new(|_: &RequestOutput| Ok(platform.fs.open_write(FILE)?))
        }

        mod sink {
            use super::*;

            mod head {
                use super::*;

                #[tokio::test]
                async fn head_failing_open_should_fail() {
                    // GIVEN
                    let mut sink = FileSink::new(|head: &RequestOutput| {
                        Err::<<TestFs as Fs>::WriteHandle, _>(ResyncError::from(format!(
                            "refused {}",
                            head.status
                        )))
                    });

                    // WHEN
                    let error = sink.head(&RequestOutput::status(200)).await.unwrap_err();

                    // THEN
                    assert_eq!(error.description(), "refused 200");
                }
            }

            mod write {
                use super::*;

                #[tokio::test]
                async fn write_should_write_every_chunk_in_order() {
                    // GIVEN
                    let platform = test_platform();
                    let mut sink = sink(&platform);
                    sink.head(&RequestOutput::status(200)).await.unwrap();

                    // WHEN
                    for chunk in [&b"ab"[..], b"", b"cde"] {
                        sink.write((), chunk).await.unwrap();
                    }

                    // THEN
                    assert_eq!(sink.written, 5);
                    drop(sink);
                    assert_eq!(platform.fs.read_to_string(FILE).unwrap(), "abcde");
                }

                #[tokio::test]
                async fn write_before_head_should_fail() {
                    // GIVEN
                    let platform = test_platform();
                    let mut sink = sink(&platform);

                    // WHEN
                    let error = sink.write((), b"ab").await.unwrap_err();

                    // THEN
                    assert_eq!(error.description(), "download body before its head");
                    assert!(!platform.fs.exists(FILE).unwrap());
                }

                #[tokio::test]
                async fn write_failing_file_should_fail() {
                    // GIVEN
                    let platform = test_platform();
                    let mut sink = sink(&platform);
                    sink.head(&RequestOutput::status(200)).await.unwrap();
                    platform
                        .fs
                        .set_io_error(FsOp::Write, FILE, ErrorKind::Other);

                    // WHEN
                    let result = sink.write((), b"ab").await;

                    // THEN
                    assert!(result.is_err());
                    assert_eq!(sink.written, 0);
                }
            }
        }
    }

    mod catchup_sink {
        use super::*;
        use crate::action::db_add::DbAdd;

        fn log(index: u64) -> Log<ClusterAction> {
            Log {
                db_id: None,
                index,
                term: 1,
                data: ClusterAction::DbAdd(DbAdd {
                    owner: "admin".to_string(),
                    db: format!("db{index}"),
                    db_type: DbKind::Memory,
                }),
            }
        }

        fn body(count: u64, commit: u64, logs: &[Log<ClusterAction>], binary: bool) -> Vec<u8> {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&count.to_le_bytes());
            bytes.extend_from_slice(&commit.to_le_bytes());
            for log in logs {
                let entry = if binary {
                    wire::encode(log)
                } else {
                    serde_json::to_vec(log).unwrap()
                };
                bytes.extend_from_slice(&(entry.len() as u64).to_le_bytes());
                bytes.extend_from_slice(&entry);
            }
            bytes
        }

        fn binary(sink: &mut CatchupSink) {
            sink.binary = true;
        }

        mod push {
            use super::*;

            #[test]
            fn push_split_at_every_byte_should_decode_every_entry() {
                let logs = [log(4), log(5)];
                for binary_entries in [true, false] {
                    let bytes = body(2, 5, &logs, binary_entries);
                    for split in 0..=bytes.len() {
                        // GIVEN
                        let mut sink = CatchupSink::new(3);
                        if binary_entries {
                            binary(&mut sink);
                        }

                        // WHEN
                        sink.push(&bytes[..split]).unwrap();
                        sink.push(&bytes[split..]).unwrap();

                        // THEN
                        let (entries, commit) = sink.finish().unwrap();
                        assert_eq!(
                            entries.iter().map(|log| log.index).collect::<Vec<_>>(),
                            [4, 5]
                        );
                        assert_eq!(commit, 5);
                    }
                }
            }

            #[test]
            fn push_too_many_entries_should_fail() {
                // GIVEN
                let mut sink = CatchupSink::new(0);

                // WHEN
                let error = sink
                    .push(&body(MAX_CATCHUP_ENTRIES + 1, 0, &[], true))
                    .unwrap_err();

                // THEN
                assert!(error.description.contains("exceeds limit"));
            }

            #[test]
            fn push_non_contiguous_entry_should_fail() {
                // GIVEN
                let mut sink = CatchupSink::new(3);
                binary(&mut sink);

                // WHEN
                let error = sink.push(&body(1, 5, &[log(5)], true)).unwrap_err();

                // THEN
                assert_eq!(
                    error.description,
                    "log catch-up non-contiguous: expected index 4, got 5"
                );
            }

            #[test]
            fn push_undecodable_entry_should_fail() {
                for binary_entries in [true, false] {
                    // GIVEN
                    let mut sink = CatchupSink::new(0);
                    if binary_entries {
                        binary(&mut sink);
                    }
                    let mut bytes = body(1, 1, &[], true);
                    bytes.extend_from_slice(&1u64.to_le_bytes());
                    bytes.push(0xff);

                    // WHEN
                    let error = sink.push(&bytes).unwrap_err();

                    // THEN
                    assert!(
                        error
                            .description
                            .starts_with("log catch-up deserialization error")
                    );
                }
            }
        }

        mod finish {
            use super::*;

            #[test]
            fn finish_without_a_header_should_fail() {
                // GIVEN
                let mut sink = CatchupSink::new(0);
                sink.push(&[0; 15]).unwrap();

                // WHEN
                let error = sink.finish().err().unwrap();

                // THEN
                assert_eq!(
                    error.description,
                    "log catch-up response too small (missing header)"
                );
            }

            #[test]
            fn finish_with_missing_entries_should_fail() {
                // GIVEN
                let mut sink = CatchupSink::new(3);
                binary(&mut sink);
                let bytes = body(2, 5, &[log(4), log(5)], true);
                sink.push(&bytes[..bytes.len() - 1]).unwrap();

                // WHEN
                let error = sink.finish().err().unwrap();

                // THEN
                assert_eq!(error.description, "log catch-up truncated: 1 of 2 entries");
            }
        }

        mod sink {
            use super::*;

            mod head {
                use super::*;

                #[tokio::test]
                async fn head_should_detect_the_binary_protocol() {
                    for (content_type, binary) in [
                        (wire::CONTENT_TYPE, true),
                        ("application/octet-stream", false),
                    ] {
                        // GIVEN
                        let mut sink = CatchupSink::new(0);

                        // WHEN
                        sink.head(&RequestOutput::status(200).header("content-type", content_type))
                            .await
                            .unwrap();

                        // THEN
                        assert_eq!(sink.binary, binary);
                    }
                }
            }

            mod write {
                use super::*;

                #[tokio::test]
                async fn write_invalid_entries_should_fail() {
                    // GIVEN
                    let mut sink = CatchupSink::new(0);

                    // WHEN
                    let error = sink
                        .write((), &body(MAX_CATCHUP_ENTRIES + 1, 0, &[], true))
                        .await
                        .unwrap_err();

                    // THEN
                    assert!(error.description().contains("exceeds limit"));
                }
            }
        }
    }

    mod request_error {
        use super::*;
        use agplatform::TestRequest;
        use agplatform::TransportErrorKind;

        async fn send(request: &TestRequest) -> agplatform::Error {
            let get = request.client().unwrap().get("http://leader:3000");
            request.send_async(get).await.unwrap_err()
        }

        #[tokio::test]
        async fn request_error_failed_status_should_name_the_status_and_body() {
            // GIVEN
            let request = TestRequest::new();
            request.set_response("", RequestOutput::status(503).body("resyncing"));

            // WHEN
            let error = request_error("snapshot request", send(&request).await);

            // THEN
            assert_eq!(
                error.description,
                "snapshot request returned 503: resyncing"
            );
        }

        #[tokio::test]
        async fn request_error_transport_error_should_name_it() {
            // GIVEN
            let request = TestRequest::new();
            request.set_transport_error("", TransportErrorKind::Connect);

            // WHEN
            let error = request_error("snapshot request", send(&request).await);

            // THEN
            assert!(
                error.description.starts_with("snapshot request failed: "),
                "{}",
                error.description
            );
        }
    }

    mod resync_temp_dir {
        use super::*;

        #[test]
        fn resync_temp_dir_should_be_a_sibling_of_the_data_dir() {
            // GIVEN
            let data_dir = Path::new("/var/agdb/data");

            // WHEN
            let user_db = resync_temp_dir(data_dir, "alice", "db", false);
            let server_db = resync_temp_dir(data_dir, "", "server_db", true);

            // THEN
            assert_eq!(user_db, Path::new("/var/agdb/data.resync/alice/db"));
            assert_eq!(server_db, Path::new("/var/agdb/data.resync_server_db"));
        }
    }

    mod remove_resync_temp_dirs {
        use super::*;

        #[test]
        fn remove_resync_temp_dirs_should_remove_the_leftovers_and_keep_the_data() {
            // GIVEN
            let platform = test_platform();
            for file in [
                "/data/server_db",
                "/data.resync/alice/db/data.bin",
                "/data.resync_server_db/data.bin",
            ] {
                platform
                    .fs
                    .create_dir_all(Path::new(file).parent().unwrap())
                    .unwrap();
                platform.fs.write(file, "x").unwrap();
            }

            // WHEN
            remove_resync_temp_dirs(&platform.fs, Path::new("/data")).unwrap();

            // THEN
            assert!(!platform.fs.exists("/data.resync").unwrap());
            assert!(!platform.fs.exists("/data.resync_server_db").unwrap());
            assert!(platform.fs.exists("/data/server_db").unwrap());
        }

        #[test]
        fn remove_resync_temp_dirs_without_leftovers_should_do_nothing() {
            // GIVEN
            let platform = test_platform();

            // WHEN
            let result = remove_resync_temp_dirs(&platform.fs, Path::new("/data"));

            // THEN
            assert!(result.is_ok());
        }

        #[test]
        fn remove_resync_temp_dirs_failing_fs_should_fail() {
            for op in [FsOp::Metadata, FsOp::Remove] {
                // GIVEN
                let platform = test_platform();
                platform.fs.create_dir_all("/data.resync").unwrap();
                platform.fs.set_io_error(op, "", ErrorKind::Other);

                // WHEN
                let result = remove_resync_temp_dirs(&platform.fs, Path::new("/data"));

                // THEN
                assert!(result.is_err(), "{op:?}");
            }
        }
    }

    mod resync_single_db {
        use super::*;
        use crate::resync::test_cluster::*;
        use agplatform::TransportErrorKind;

        async fn resync(node: &Node) -> ResyncResult<u64> {
            resync_single_db(&node.cluster, &node.config, "admin", "db", 1).await
        }

        #[tokio::test]
        async fn resync_single_db_should_replace_the_db_with_the_leaders() {
            // GIVEN
            let follower = follower().await;
            add_db(&follower, 1).await;
            let leader = leader(2).await;
            follower
                .platform
                .request
                .set_response(DB_SNAPSHOT, db_snapshot(&leader, admitted(&follower)).await);

            // WHEN
            resync(&follower).await.unwrap();

            // THEN
            assert_eq!(node_count(&follower).await, 2);
            assert!(
                !follower
                    .platform
                    .fs
                    .exists("/data.resync/admin/db")
                    .unwrap()
            );
        }

        #[tokio::test]
        async fn resync_single_db_with_a_leftover_temp_dir_should_start_over() {
            // GIVEN
            let follower = follower().await;
            add_db(&follower, 1).await;
            let leader = leader(2).await;
            follower
                .platform
                .request
                .set_response(DB_SNAPSHOT, db_snapshot(&leader, admitted(&follower)).await);
            let fs = &follower.platform.fs;
            fs.create_dir_all("/data.resync/admin/db/install/admin")
                .unwrap();
            fs.write("/data.resync/admin/db/data.bin", "old").unwrap();
            fs.write("/data.resync/admin/db/install/admin/stale", "old")
                .unwrap();

            // WHEN
            resync(&follower).await.unwrap();

            // THEN
            assert_eq!(node_count(&follower).await, 2);
            assert!(!fs.exists("/data.resync/admin/db").unwrap());
        }

        #[tokio::test]
        async fn resync_single_db_during_a_log_execution_should_install_after_it() {
            // GIVEN
            let follower = follower().await;
            add_db(&follower, 1).await;
            let leader = leader(2).await;
            follower
                .platform
                .request
                .set_response(DB_SNAPSHOT, db_snapshot(&leader, admitted(&follower)).await);
            let snapshot_lock = follower.cluster.raft().storage.snapshot_lock.clone();
            // WHY: a log holds the snapshot lock for reading while it executes, see ExecContext::run.
            let executing = snapshot_lock.read_owned().await;

            // WHEN
            let resync = tokio::spawn({
                let follower = follower.clone();
                async move { resync(&follower).await }
            });
            let platform = follower.platform.clone();
            until(async || {
                resync.is_finished() || platform.fs.exists("/data.resync/admin/db/install").unwrap()
            })
            .await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;

            // THEN
            assert!(!resync.is_finished());
            assert_eq!(node_count(&follower).await, 1);
            drop(executing);
            resync.await.unwrap().unwrap();
            assert_eq!(node_count(&follower).await, 2);
        }

        #[tokio::test]
        async fn resync_single_db_memory_and_file_db_should_replace_the_db() {
            for db_type in ["memory", "file"] {
                // GIVEN
                let follower = follower().await;
                add_db(&follower, 1).await;
                let leader = leader(2).await;
                let mut snapshot = db_snapshot(&leader, admitted(&follower)).await;
                snapshot
                    .headers
                    .insert("x-db-type", db_type.parse().unwrap());
                follower
                    .platform
                    .request
                    .set_response(DB_SNAPSHOT, snapshot);

                // WHEN
                resync(&follower).await.unwrap();

                // THEN
                assert_eq!(node_count(&follower).await, 2, "{db_type}");
            }
        }

        #[tokio::test]
        async fn resync_single_db_invalid_name_should_fail() {
            for (owner, db) in [("../x", "db"), ("admin", "a/b")] {
                // GIVEN
                let follower = follower().await;

                // WHEN
                let error = resync_single_db(&follower.cluster, &follower.config, owner, db, 1)
                    .await
                    .unwrap_err();

                // THEN
                assert!(error.description.starts_with("per-DB resync: invalid"));
                assert!(follower.platform.request.calls().is_empty());
            }
        }

        #[tokio::test]
        async fn resync_single_db_from_this_node_should_fail() {
            // GIVEN
            let follower = follower().await;
            add_db(&follower, 1).await;

            // WHEN
            let error = resync_single_db(
                &follower.cluster,
                &follower.config,
                "admin",
                "db",
                follower.cluster.index,
            )
            .await
            .unwrap_err();

            // THEN
            assert_eq!(error.description, "per-DB resync: the source is this node");
            assert!(follower.platform.request.calls().is_empty());
        }

        #[tokio::test]
        async fn resync_single_db_not_found_on_the_leader_should_remove_the_local_db() {
            // GIVEN
            let follower = follower().await;
            add_db(&follower, 1).await;
            follower
                .platform
                .request
                .set_response(DB_SNAPSHOT, RequestOutput::status(404));

            // WHEN
            resync(&follower).await.unwrap();

            // THEN
            assert!(follower.db_pool.db_size("admin", "db").await.is_err());
        }

        #[tokio::test]
        async fn resync_single_db_not_found_on_the_leader_or_locally_should_succeed() {
            // GIVEN
            let follower = follower().await;
            follower
                .platform
                .request
                .set_response(DB_SNAPSHOT, RequestOutput::status(404));

            // WHEN
            let result = resync(&follower).await;

            // THEN
            assert!(result.is_ok());
        }

        #[tokio::test]
        async fn resync_single_db_not_found_on_the_leader_failing_removal_should_fail() {
            // GIVEN
            let follower = follower().await;
            add_db(&follower, 1).await;
            follower
                .platform
                .request
                .set_response(DB_SNAPSHOT, RequestOutput::status(404));
            follower
                .platform
                .fs
                .set_io_error(FsOp::Remove, "", ErrorKind::Other);

            // WHEN
            let result = resync(&follower).await;

            // THEN
            assert!(result.is_err());
        }

        #[tokio::test]
        async fn resync_single_db_failing_download_should_fail_and_keep_the_db() {
            for fail in [
                |request: &agplatform::TestRequest| {
                    request.set_response(DB_SNAPSHOT, RequestOutput::status(503).body("busy"))
                },
                |request: &agplatform::TestRequest| {
                    request.set_transport_error(DB_SNAPSHOT, TransportErrorKind::Connect)
                },
            ] {
                // GIVEN
                let follower = follower().await;
                add_db(&follower, 1).await;
                fail(&follower.platform.request);

                // WHEN
                let error = resync(&follower).await.unwrap_err();

                // THEN
                assert!(
                    error.description.starts_with("per-DB resync download "),
                    "{}",
                    error.description
                );
                assert_eq!(node_count(&follower).await, 1);
                assert!(
                    !follower
                        .platform
                        .fs
                        .exists("/data.resync/admin/db")
                        .unwrap()
                );
            }
        }

        #[tokio::test]
        async fn resync_single_db_failing_temp_dir_should_fail() {
            for op in [FsOp::Metadata, FsOp::Remove, FsOp::CreateDir] {
                // GIVEN: a leftover temp dir that cannot be replaced
                let follower = follower().await;
                add_db(&follower, 1).await;
                let fs = &follower.platform.fs;
                fs.create_dir_all("/data.resync/admin/db").unwrap();
                fs.write("/data.resync/admin/db/data.bin", "old").unwrap();
                fs.set_io_error(op, "/data.resync", ErrorKind::Other);

                // WHEN
                let result = resync(&follower).await;

                // THEN
                assert!(result.is_err(), "{op:?}");
                assert!(follower.platform.request.calls().is_empty(), "{op:?}");
                assert_eq!(node_count(&follower).await, 1, "{op:?}");
            }
        }

        #[tokio::test]
        async fn resync_single_db_unusable_snapshot_should_fail_and_keep_the_db() {
            let leader = leader(2).await;
            let mut corrupt = db_snapshot(&leader, 0).await;
            *corrupt.body.last_mut().unwrap() ^= 0xff;
            let server_db = server_db_snapshot(&leader, 0).await;

            for (snapshot, error) in [
                (corrupt, "CRC64 mismatch"),
                (server_db, "snapshot missing main DB file"),
            ] {
                // GIVEN
                let follower = follower().await;
                add_db(&follower, 1).await;
                follower
                    .platform
                    .request
                    .set_response(DB_SNAPSHOT, snapshot);

                // WHEN
                let result = resync(&follower).await;

                // THEN
                let description = result.unwrap_err().description;
                assert!(description.contains(error), "{description}");
                assert_eq!(node_count(&follower).await, 1);
                assert!(
                    !follower
                        .platform
                        .fs
                        .exists("/data.resync/admin/db")
                        .unwrap()
                );
            }
        }

        #[tokio::test]
        async fn resync_single_db_failing_temp_file_should_fail() {
            // GIVEN
            let follower = follower().await;
            add_db(&follower, 1).await;
            let leader = leader(2).await;
            follower
                .platform
                .request
                .set_response(DB_SNAPSHOT, db_snapshot(&leader, admitted(&follower)).await);
            follower.platform.fs.set_io_error(
                FsOp::Open,
                "/data.resync/admin/db/data.bin",
                ErrorKind::Other,
            );

            // WHEN
            let result = resync(&follower).await;

            // THEN
            assert!(result.is_err());
            assert_eq!(node_count(&follower).await, 1);
        }

        #[tokio::test]
        async fn resync_single_db_server_db_should_replace_the_server_db() {
            // GIVEN
            let follower = follower().await;
            let leader = leader(0).await;
            follower.platform.request.set_response(
                SERVER_DB_SNAPSHOT,
                server_db_snapshot(&leader, admitted(&follower)).await,
            );

            // WHEN
            resync_single_db(
                &follower.cluster,
                &follower.config,
                RESYNC_SERVER_DB_OWNER,
                RESYNC_SERVER_DB_NAME,
                1,
            )
            .await
            .unwrap();

            // THEN
            let dbs = follower.server_db.dbs().await.unwrap();
            assert_eq!(dbs.len(), 1);
            assert_eq!(dbs[0].db, "db");
            assert!(
                !follower
                    .platform
                    .fs
                    .exists("/data.resync_server_db")
                    .unwrap()
            );
        }

        #[tokio::test]
        async fn resync_single_db_server_db_snapshot_without_a_server_db_should_fail() {
            // GIVEN
            let follower = follower().await;
            let leader = leader(0).await;
            follower.platform.request.set_response(
                SERVER_DB_SNAPSHOT,
                db_snapshot(&leader, admitted(&follower)).await,
            );

            // WHEN
            let error = resync_single_db(
                &follower.cluster,
                &follower.config,
                RESYNC_SERVER_DB_OWNER,
                RESYNC_SERVER_DB_NAME,
                1,
            )
            .await
            .unwrap_err();

            // THEN
            assert!(
                error
                    .description
                    .contains("server_db not found in snapshot")
            );
            assert!(follower.server_db.dbs().await.unwrap().is_empty());
        }

        #[tokio::test]
        async fn resync_single_db_server_db_not_found_on_the_leader_should_fail() {
            // GIVEN
            let follower = follower().await;
            follower
                .platform
                .request
                .set_response(SERVER_DB_SNAPSHOT, RequestOutput::status(404));

            // WHEN
            let error = resync_single_db(
                &follower.cluster,
                &follower.config,
                RESYNC_SERVER_DB_OWNER,
                RESYNC_SERVER_DB_NAME,
                1,
            )
            .await
            .unwrap_err();

            // THEN
            assert!(error.description.contains("returned 404"));
        }
    }

    mod resync_from_leader {
        use super::*;
        use crate::resync::test_cluster::*;

        async fn resync(node: &Node, force_snapshot: bool) -> ResyncResult {
            resync_from_leader(&node.cluster, &node.config, force_snapshot).await
        }

        async fn commit(node: &Node) -> u64 {
            node.cluster.storage.log_commit()
        }

        async fn status_answered(node: &Node) -> bool {
            tokio::time::timeout(
                Duration::from_secs(5),
                crate::routes::cluster::status(
                    axum::extract::State(node.config.clone()),
                    axum::extract::State(node.cluster.clone()),
                    axum::http::HeaderMap::new(),
                ),
            )
            .await
            .is_ok_and(|status| status.is_ok())
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn resync_from_leader_holding_its_catch_up_should_keep_answering_the_status() {
            // GIVEN: a follower whose catch-up of the logs of the leader is held writing the cluster log
            let follower = follower().await;
            let leader = leader(0).await;
            follower
                .platform
                .request
                .set_response(LOGS, logs(&leader, 0).await);
            let gates = hold_cluster_log(&follower.platform, "/data");
            let node = follower.clone();
            let resyncing = tokio::spawn(async move { resync(&node, false).await });
            until(async || follower.platform.request.calls().len() == 1).await;
            tokio::time::sleep(Duration::from_millis(100)).await;

            // WHEN
            let answered = status_answered(&follower).await;

            // THEN
            assert!(answered);
            assert!(!resyncing.is_finished());

            // AND: the catch-up completes once the write is released
            drop(gates);
            resyncing.await.unwrap().unwrap();
            assert_eq!(commit(&follower).await, commit(&leader).await);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn resync_from_leader_holding_its_snapshot_install_should_keep_answering_the_status()
        {
            // GIVEN: a follower whose install of the snapshot of the leader is held swapping its data
            let follower = follower().await;
            let leader = leader(2).await;
            follower
                .platform
                .request
                .set_response(SNAPSHOT, snapshot(&leader).await);
            let gate = follower.platform.fs.set_pending(FsOp::Rename, "/data");
            let node = follower.clone();
            let resyncing = tokio::spawn(async move { resync(&node, true).await });
            until(async || follower.platform.request.calls().len() == 1).await;
            tokio::time::sleep(Duration::from_millis(100)).await;

            // WHEN
            let answered = status_answered(&follower).await;

            // THEN
            assert!(answered);
            assert!(!resyncing.is_finished());

            // AND: the install completes once the swap is released
            drop(gate);
            resyncing.await.unwrap().unwrap();
            assert_eq!(node_count(&follower).await, 2);
        }

        #[tokio::test]
        async fn resync_from_leader_failing_install_should_keep_the_node_on_its_data() {
            // GIVEN: the swap of the data for the snapshot of the leader fails
            let follower = follower().await;
            let admin = follower
                .server_db
                .find_user_id(&follower.config.admin)
                .await
                .unwrap();
            let leader = leader(2).await;
            follower
                .platform
                .request
                .set_response(SNAPSHOT, snapshot(&leader).await);
            follower
                .platform
                .fs
                .set_io_error(FsOp::Rename, "/data", ErrorKind::Other);

            // WHEN
            let result = resync(&follower, true).await;

            // THEN
            assert!(result.is_err());
            follower.platform.fs.clear_faults();
            assert!(admin.is_some());
            assert_eq!(
                follower
                    .server_db
                    .find_user_id(&follower.config.admin)
                    .await
                    .unwrap(),
                admin
            );

            // AND: the cluster log writer runs
            tokio::time::timeout(Duration::from_secs(5), follower.cluster.flush())
                .await
                .unwrap()
                .unwrap();

            // AND: the next resync installs the snapshot
            resync(&follower, true).await.unwrap();
            assert_eq!(node_count(&follower).await, 2);
        }

        #[tokio::test]
        async fn resync_from_leader_failing_open_of_the_installed_data_should_keep_the_node_on_its_data()
         {
            // GIVEN: the server db of the installed snapshot of the leader fails to open
            let follower = follower().await;
            let admin = follower
                .server_db
                .find_user_id(&follower.config.admin)
                .await
                .unwrap();
            let leader = leader(2).await;
            follower
                .platform
                .request
                .set_response(SNAPSHOT, snapshot(&leader).await);
            follower.platform.fs.set_io_errors(
                FsOp::Open,
                format!("/data/{}", crate::server_db::SERVER_DB_FILE),
                [Some(ErrorKind::Other), None],
            );

            // WHEN
            let result = resync(&follower, true).await;

            // THEN
            assert!(result.is_err());
            assert!(admin.is_some());
            assert_eq!(
                follower
                    .server_db
                    .find_user_id(&follower.config.admin)
                    .await
                    .unwrap(),
                admin
            );

            // AND: the cluster log writer runs
            tokio::time::timeout(Duration::from_secs(5), follower.cluster.flush())
                .await
                .unwrap()
                .unwrap();

            // AND: the next resync installs the snapshot
            resync(&follower, true).await.unwrap();
            assert_eq!(node_count(&follower).await, 2);
        }

        #[tokio::test]
        async fn resync_from_leader_should_catch_up_the_logs_of_the_leader() {
            // GIVEN
            let follower = follower().await;
            let leader = leader(0).await;
            follower
                .platform
                .request
                .set_response(LOGS, logs(&leader, 0).await);

            // WHEN
            resync(&follower, false).await.unwrap();

            // THEN
            assert_eq!(commit(&follower).await, commit(&leader).await);
            assert!(!follower.cluster.resync.load(Ordering::Relaxed));
            assert_eq!(follower.platform.request.calls().len(), 1);
        }

        #[tokio::test]
        async fn resync_from_leader_uncommitted_logs_should_append_without_committing() {
            // GIVEN
            let follower = follower().await;
            let leader = leader(2).await;
            let mut uncommitted = logs(&leader, 0).await;
            uncommitted.body[8..16].copy_from_slice(&0_u64.to_le_bytes());
            follower.platform.request.set_response(LOGS, uncommitted);

            // WHEN
            resync(&follower, false).await.unwrap();

            // THEN
            let raft = follower.cluster.raft();
            assert_eq!(raft.storage.log_commit(), 0);
            assert_eq!(raft.storage.log_index(), leader.cluster.storage.log_index());
        }

        #[tokio::test]
        async fn resync_from_leader_failing_catch_up_should_fall_back_to_a_snapshot() {
            let leader = leader(2).await;
            let mut truncated = logs(&leader, 0).await;
            truncated.body.pop();
            let mut commit_ahead = logs(&leader, 0).await;
            commit_ahead.body[8..16].copy_from_slice(&u64::MAX.to_le_bytes());

            for failure in [
                RequestOutput::status(404).body("no entries available"),
                truncated,
                commit_ahead,
            ] {
                // GIVEN
                let follower = follower().await;
                follower.platform.request.set_response(LOGS, failure);
                follower
                    .platform
                    .request
                    .set_response(SNAPSHOT, snapshot(&leader).await);

                // WHEN
                resync(&follower, false).await.unwrap();

                // THEN
                let calls = follower.platform.request.calls();
                assert!(calls[0].starts_with(LOGS), "{calls:?}");
                assert_eq!(calls[1], SNAPSHOT);
                assert_eq!(calls.len(), 2);
                assert_eq!(node_count(&follower).await, 2);
                assert_eq!(commit(&follower).await, commit(&leader).await);
                assert!(!follower.cluster.resync.load(Ordering::Relaxed));
            }
        }

        #[tokio::test]
        async fn resync_from_leader_failing_catch_up_write_should_fall_back_to_a_snapshot() {
            // GIVEN: the first write of the catch-up fails
            let follower = follower().await;
            let leader = leader(2).await;
            follower
                .platform
                .request
                .set_response(LOGS, logs(&leader, 0).await);
            follower
                .platform
                .request
                .set_response(SNAPSHOT, snapshot(&leader).await);
            follower.platform.fs.set_io_errors(
                FsOp::Write,
                "/data",
                [Some(std::io::ErrorKind::Other), None],
            );

            // WHEN
            resync(&follower, false).await.unwrap();

            // THEN
            let calls = follower.platform.request.calls();
            assert!(calls[0].starts_with(LOGS), "{calls:?}");
            assert_eq!(calls[1], SNAPSHOT);
            assert_eq!(node_count(&follower).await, 2);
            assert_eq!(commit(&follower).await, commit(&leader).await);
        }

        #[tokio::test]
        async fn resync_from_leader_with_a_partial_download_should_resume_it() {
            // GIVEN: the first half of the snapshot of the leader downloaded
            let follower = follower().await;
            let leader = leader(2).await;
            let whole = snapshot(&leader).await;
            let id = whole.headers["x-snapshot-id"].to_str().unwrap().to_string();
            let half = whole.body.len() / 2;
            let fs = &follower.platform.fs;
            fs.create_dir_all("/data.snapshot_partial").unwrap();
            fs.write("/data.snapshot_partial/data.bin", &whole.body[..half])
                .unwrap();
            fs.write("/data.snapshot_partial/.id", &id).unwrap();
            follower.platform.request.set_response(
                SNAPSHOT,
                RequestOutput {
                    headers: whole.headers.clone(),
                    ..RequestOutput::status(206).body(whole.body[half..].to_vec())
                },
            );

            // WHEN
            resync(&follower, true).await.unwrap();

            // THEN: only the rest was asked for
            let call = &follower.platform.request.call_details()[0];
            assert_eq!(call.headers["range"], format!("bytes={half}-").as_str());
            assert_eq!(call.headers["x-snapshot-resume-id"], id.as_str());
            assert_eq!(node_count(&follower).await, 2);
        }

        #[tokio::test]
        async fn resync_from_leader_failed_extraction_should_drop_the_partial() {
            // GIVEN
            let follower = follower().await;
            let leader = leader(2).await;
            let good = snapshot(&leader).await;
            let mut corrupt = good.clone();
            *corrupt.body.last_mut().unwrap() ^= 0xff;
            follower.platform.request.set_response(SNAPSHOT, corrupt);

            // WHEN
            let error = resync(&follower, true).await.unwrap_err();

            // THEN
            assert!(error.description.contains("CRC64 mismatch"));
            let fs = &follower.platform.fs;
            assert!(!fs.exists("/data.snapshot_partial").unwrap());
            assert!(!fs.exists("/data.snapshot_install").unwrap());
            assert!(!follower.cluster.resync.load(Ordering::Relaxed));

            // AND
            follower.platform.request.set_response(SNAPSHOT, good);
            resync(&follower, true).await.unwrap();
            let calls = follower.platform.request.call_details();
            assert!(calls[1].headers.get("range").is_none());
            assert_eq!(node_count(&follower).await, 2);
        }

        #[tokio::test]
        async fn resync_from_leader_failing_log_storage_should_fall_back_and_retry() {
            let leader = leader(0).await;
            let entries = logs(&leader, 0).await;
            let mut before = 0;

            loop {
                // GIVEN: the cluster log fails at its write
                let follower = follower().await;
                follower
                    .platform
                    .request
                    .set_response(LOGS, entries.clone());
                follower.platform.fs.set_io_errors(
                    FsOp::Write,
                    "/data/agdb_server.log",
                    (0..before).map(|_| None).chain([Some(ErrorKind::Other)]),
                );

                // WHEN
                let result = resync(&follower, false).await;

                // THEN: a failed catch-up falls back to a snapshot, none here
                if result.is_ok() {
                    assert_eq!(commit(&follower).await, commit(&leader).await);
                    break;
                }
                assert_eq!(follower.platform.request.calls().len(), 2, "{before}");
                before += 1;
                assert!(before < 1000, "never succeeded");
            }

            assert!(before > 1);
        }

        #[tokio::test]
        async fn resync_from_leader_failing_download_should_fail() {
            // GIVEN
            let follower = follower().await;
            follower
                .platform
                .request
                .set_response(SNAPSHOT, RequestOutput::status(503).body("resyncing"));

            // WHEN
            let error = resync(&follower, true).await.unwrap_err();

            // THEN
            assert_eq!(
                error.description,
                "snapshot request returned 503: resyncing"
            );
        }

        #[tokio::test]
        async fn resync_from_leader_failing_partial_dir_should_fail() {
            // GIVEN
            let follower = follower().await;
            follower.platform.fs.set_io_error(
                FsOp::CreateDir,
                "/data.snapshot_partial",
                ErrorKind::Other,
            );

            // WHEN
            let result = resync(&follower, true).await;

            // THEN
            assert!(result.is_err());
            assert!(follower.platform.request.calls().is_empty());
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
