use crate::action::ClusterAction;
use crate::cluster::Cluster;
use crate::cluster_log::CLUSTER_LOG_FILE;
use crate::config::Config;
use crate::db_pool;
use crate::db_pool::DbName;
use crate::raft::Log;
use crate::server_db::SERVER_DB_FILE;
use crate::server_db::ServerDb;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::user_id::ClusterId;
use crate::wire;
use agdb_api::DbKind;
use agplatform::Platform;
use axum::body::Body;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header;
use crc::CRC_64_XZ;
use crc::Crc;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
const SNAPSHOT_STAGING_TTL_SECS: u64 = 600;

struct SnapshotInFlightGuard {
    counter: Arc<AtomicUsize>,
    /// Optional staging dir to remove when the stream completes.
    staging_cleanup: Option<PathBuf>,
    /// Reusable staging dir to remove once no snapshot used it for the TTL.
    staging_expiry: Option<PathBuf>,
}

/// Bumped whenever a full snapshot stream ends, so that only the expiry
/// scheduled by the last one removes the reusable staging dir.
static STAGING_GENERATION: AtomicU64 = AtomicU64::new(0);

impl Drop for SnapshotInFlightGuard {
    fn drop(&mut self) {
        let remaining = self
            .counter
            .fetch_sub(1, Ordering::AcqRel)
            .saturating_sub(1);
        if let Some(dir) = self.staging_cleanup.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        if let Some(dir) = self.staging_expiry.take()
            && let generation = STAGING_GENERATION.fetch_add(1, Ordering::AcqRel) + 1
            && remaining == 0
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let counter = self.counter.clone();
            runtime.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(SNAPSHOT_STAGING_TTL_SECS)).await;
                if counter.load(Ordering::Acquire) == 0
                    && STAGING_GENERATION.load(Ordering::Acquire) == generation
                {
                    let _ = std::fs::remove_dir_all(dir);
                }
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Full-cluster snapshot endpoint
// ---------------------------------------------------------------------------

pub(crate) async fn snapshot(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster>,
    State(config): State<Config>,
    headers: axum::http::HeaderMap,
) -> ServerResult<axum::response::Response> {
    if cluster.resync.load(Ordering::Acquire) {
        return axum::response::Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Body::from("resyncing"))
            .map_err(|e| ServerError::from(e.to_string()));
    }

    let data_dir = std::path::Path::new(&config.data_dir);

    let (_, log_term_curr, log_commit_curr) = {
        let raft = cluster.raft.read().await;
        (raft.storage.index, raft.storage.term, raft.storage.commit)
    };

    if cluster.snapshot_in_flight.load(Ordering::Acquire) == 0 {
        cleanup_stale_snapshot_stagings(data_dir, log_commit_curr, log_term_curr);
    }

    cluster.snapshot_in_flight.fetch_add(1, Ordering::Release);

    let staging_dir = match ensure_snapshot_staged(&cluster, &config).await {
        Ok(d) => d,
        Err(e) => {
            cluster.snapshot_in_flight.fetch_sub(1, Ordering::Release);
            return Err(e);
        }
    };

    let snapshot_meta = std::fs::read_to_string(staging_dir.join(".id")).unwrap_or_default();
    let snapshot_meta = snapshot_meta.trim().to_string();
    let (log_index, log_term, log_commit) = match parse_snapshot_meta(&snapshot_meta) {
        Ok(v) => v,
        Err(e) => {
            cluster.snapshot_in_flight.fetch_sub(1, Ordering::Release);
            return Err(e);
        }
    };

    let resume_id = headers
        .get("x-snapshot-resume-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let start_offset = if resume_id == snapshot_meta && !resume_id.is_empty() {
        headers
            .get("range")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("bytes="))
            .and_then(|s| s.trim_end_matches('-').parse::<u64>().ok())
            .unwrap_or(0)
    } else {
        0
    };

    let is_resume = start_offset > 0;
    let status = if is_resume {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };

    let staging_expiry = Some(staging_dir.clone());
    let body = match snapshot_body_stream(
        staging_dir,
        SnapshotStreamParams {
            start_offset,
            log_index,
            log_term,
            log_commit,
            in_flight: cluster.snapshot_in_flight.clone(),
            chunk_size: config.cluster_max_chunk_size as usize,
            staging_cleanup: None, // full-cluster staging dir is reusable
            staging_expiry,
        },
    ) {
        Ok(b) => b,
        Err(e) => {
            cluster.snapshot_in_flight.fetch_sub(1, Ordering::Release);
            return Err(e);
        }
    };

    axum::response::Response::builder()
        .status(status)
        .header("content-type", "application/octet-stream")
        .header("x-snapshot-id", &snapshot_meta)
        .body(body)
        .map_err(|e| ServerError::from(e.to_string()))
}

fn parse_snapshot_meta(meta: &str) -> ServerResult<(u64, u64, u64)> {
    let parts: Vec<u64> = meta.split('_').filter_map(|s| s.parse().ok()).collect();
    match parts.as_slice() {
        [log_index, log_term, log_commit] => Ok((*log_index, *log_term, *log_commit)),
        _ => Err(ServerError::from(format!(
            "malformed snapshot .id: {meta:?}"
        ))),
    }
}

async fn ensure_snapshot_staged(cluster: &Cluster, config: &Config) -> ServerResult<PathBuf> {
    let data_dir = std::path::Path::new(&config.data_dir);
    let (log_index, log_term, log_commit) = {
        let raft = cluster.raft.read().await;
        (raft.storage.index, raft.storage.term, raft.storage.commit)
    };

    let staging_dir = data_dir.with_file_name(format!(".snapshot_staging_{log_commit}_{log_term}"));

    if staging_dir.join(SERVER_DB_FILE).exists() {
        return Ok(staging_dir);
    }

    if staging_dir.exists() {
        let _ = std::fs::remove_dir_all(&staging_dir);
    }
    std::fs::create_dir_all(&staging_dir)?;

    if let Err(e) = stage_snapshot_files(
        cluster,
        config,
        &staging_dir,
        log_index,
        log_term,
        log_commit,
    )
    .await
    {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(e);
    }

    Ok(staging_dir)
}

async fn stage_snapshot_files(
    cluster: &Cluster,
    config: &Config,
    staging_dir: &std::path::Path,
    log_index: u64,
    log_term: u64,
    log_commit: u64,
) -> ServerResult<()> {
    let data_dir = std::path::Path::new(&config.data_dir);

    let (snapshot_lock_arc, server_db, cluster_log_ref, db_pool_ref) = {
        let raft = cluster.raft.read().await;
        (
            raft.storage.snapshot_lock.clone(),
            raft.storage.db.clone(),
            raft.storage.cluster_log.clone(),
            raft.storage.db_pool.clone(),
        )
    };
    let _snapshot_lock = snapshot_lock_arc.write_owned().await;

    let dbs = server_db.dbs().await?;

    let db_ref = server_db.db.clone();
    tokio::task::spawn_blocking(move || db_ref.sync()).await??;

    let log_ref = cluster_log_ref.0.clone();
    tokio::task::spawn_blocking(move || log_ref.sync()).await??;

    let db_entries: Vec<_> = {
        let pool = db_pool_ref.pool.read().await;
        dbs.iter()
            .filter_map(|db_info| {
                let db_key = DbName {
                    owner: db_info.owner.clone(),
                    db: db_info.db.clone(),
                };
                pool.get(&db_key).map(|user_db| {
                    (
                        db_info.owner.clone(),
                        db_info.db.clone(),
                        db_info.db_type,
                        user_db.clone(),
                    )
                })
            })
            .collect()
    };

    for (owner, db_name, db_type, user_db) in &db_entries {
        let db_src = db_pool::db_file(owner, db_name, config);
        let db_rel = db_src
            .strip_prefix(data_dir)
            .map_err(|e| ServerError::from(e.to_string()))?;
        let db_staging = staging_dir.join(db_rel);

        if let Some(parent) = db_staging.parent() {
            std::fs::create_dir_all(parent)?;
        }

        {
            let db_arc = user_db.0.clone();
            let staging_path = db_staging
                .to_str()
                .ok_or_else(|| ServerError::from("invalid staging path"))?
                .to_string();
            if *db_type != DbKind::Memory {
                tokio::task::spawn_blocking(move || {
                    db_arc.sync()?;
                    db_arc.backup(&staging_path)
                })
                .await??;
            } else {
                tokio::task::spawn_blocking(move || db_arc.backup(&staging_path)).await??;
            }
        }

        stage_db_files(config, data_dir, staging_dir, owner, db_name).await?;
    }

    let cluster_log_staging_str = staging_dir
        .join(CLUSTER_LOG_FILE)
        .to_str()
        .ok_or_else(|| ServerError::from("invalid staging path"))?
        .to_string();
    let log_ref = cluster_log_ref.0.clone();
    tokio::task::spawn_blocking(move || log_ref.backup(&cluster_log_staging_str)).await??;

    let server_db_tmp = staging_dir.join(".server_db_tmp");
    let server_db_tmp_str = server_db_tmp
        .to_str()
        .ok_or_else(|| ServerError::from("invalid staging path"))?
        .to_string();
    let db_ref = server_db.db.clone();
    tokio::task::spawn_blocking(move || db_ref.backup(&server_db_tmp_str)).await??;
    std::fs::rename(&server_db_tmp, staging_dir.join(SERVER_DB_FILE))?;

    std::fs::write(
        staging_dir.join(".id"),
        format!("{log_index}_{log_term}_{log_commit}"),
    )?;

    Ok(())
}

struct SnapshotStreamParams {
    start_offset: u64,
    log_index: u64,
    log_term: u64,
    log_commit: u64,
    in_flight: Arc<AtomicUsize>,
    chunk_size: usize,
    staging_cleanup: Option<PathBuf>,
    staging_expiry: Option<PathBuf>,
}

fn snapshot_body_stream(staging_dir: PathBuf, params: SnapshotStreamParams) -> ServerResult<Body> {
    let files = list_snapshot_files(&staging_dir)?;
    Ok(Body::from_stream(snapshot_file_stream(files, params)))
}

fn snapshot_file_stream(
    files: Vec<(String, PathBuf)>,
    params: SnapshotStreamParams,
) -> impl futures::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send + 'static {
    let file_count = files.len() as u64;
    let guard = SnapshotInFlightGuard {
        counter: params.in_flight.clone(),
        staging_cleanup: params.staging_cleanup,
        staging_expiry: params.staging_expiry,
    };
    let SnapshotStreamParams {
        start_offset,
        log_index,
        log_term,
        log_commit,
        chunk_size,
        ..
    } = params;
    async_stream::try_stream! {
        let _guard = guard;

        let crc64 = Crc::<u64>::new(&CRC_64_XZ);
        let mut digest = crc64.digest();
        let mut pos = 0u64;

        let mut header = [0u8; 32];
        header[..8].copy_from_slice(&log_index.to_le_bytes());
        header[8..16].copy_from_slice(&log_term.to_le_bytes());
        header[16..24].copy_from_slice(&log_commit.to_le_bytes());
        header[24..].copy_from_slice(&file_count.to_le_bytes());

        digest.update(&header);
        if let Some(chunk) = unsent(&header, &mut pos, start_offset) {
            yield chunk;
        }

        let mut buf = vec![0u8; chunk_size.max(1)];

        for (rel_path, abs_path) in files {
            use tokio::io::AsyncReadExt;

            let path_bytes = rel_path.as_bytes();
            let file_len = tokio::fs::metadata(&abs_path).await?.len();

            let mut meta = Vec::with_capacity(4 + path_bytes.len() + 8);
            meta.extend_from_slice(&(path_bytes.len() as u32).to_le_bytes());
            meta.extend_from_slice(path_bytes);
            meta.extend_from_slice(&file_len.to_le_bytes());

            digest.update(&meta);
            if let Some(chunk) = unsent(&meta, &mut pos, start_offset) {
                yield chunk;
            }

            // WHY: the CRC covers the whole snapshot so a resumed download is verified too, the skipped bytes are read but not sent.
            let mut f = tokio::fs::File::open(&abs_path).await?.take(file_len);
            loop {
                let n = f.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                digest.update(&buf[..n]);
                if let Some(chunk) = unsent(&buf[..n], &mut pos, start_offset) {
                    yield chunk;
                }
            }
        }

        let checksum = digest.finalize().to_le_bytes();
        if let Some(chunk) = unsent(&checksum, &mut pos, start_offset) {
            yield chunk;
        }
    }
}

fn unsent(chunk: &[u8], pos: &mut u64, start_offset: u64) -> Option<bytes::Bytes> {
    let skip = start_offset.saturating_sub(*pos).min(chunk.len() as u64) as usize;
    *pos += chunk.len() as u64;
    (skip < chunk.len()).then(|| bytes::Bytes::copy_from_slice(&chunk[skip..]))
}

fn list_snapshot_files(staging_dir: &std::path::Path) -> ServerResult<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    collect_staging_files(staging_dir, staging_dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn collect_staging_files(
    dir: &std::path::Path,
    base: &std::path::Path,
    files: &mut Vec<(String, PathBuf)>,
) -> ServerResult<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();

        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }

        if path.is_dir() {
            collect_staging_files(&path, base, files)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(base)
                .map_err(|e| ServerError::from(e.to_string()))?
                .to_string_lossy()
                .replace('\\', "/");
            files.push((rel, path));
        }
    }
    Ok(())
}

fn cleanup_stale_snapshot_stagings(
    data_dir: &std::path::Path,
    current_commit: u64,
    current_term: u64,
) {
    remove_snapshot_stagings(
        data_dir,
        Some(&format!("{current_commit}_{current_term}")),
        SNAPSHOT_STAGING_TTL_SECS,
    );
}

/// Removes the full-snapshot staging dirs next to `data_dir` that are at least
/// `min_age_secs` old, except the one of the current raft state (`keep`) that
/// may be serving or about to be built.
pub(crate) fn remove_snapshot_stagings(
    data_dir: &std::path::Path,
    keep: Option<&str>,
    min_age_secs: u64,
) {
    let parent = match data_dir.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => std::path::Path::new("."),
    };

    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };

    let now = std::time::SystemTime::now();

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(suffix) = name
            .to_string_lossy()
            .strip_prefix(".snapshot_staging_")
            .map(str::to_string)
        else {
            continue;
        };
        if keep == Some(suffix.as_str()) || !entry.path().is_dir() {
            continue;
        }
        if let Ok(metadata) = entry.metadata()
            && let Ok(modified) = metadata.modified()
            && let Ok(age) = now.duration_since(modified)
            && age.as_secs() >= min_age_secs
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

// ---------------------------------------------------------------------------
// Log catch-up endpoint
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
pub(crate) struct LogsQuery {
    from_index: u64,
}

pub(crate) async fn logs(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster>,
    State(config): State<Config>,
    Query(params): Query<LogsQuery>,
    headers: HeaderMap,
) -> ServerResult<axum::response::Response> {
    // Older followers do not ask for the binary protocol and get JSON entries.
    let binary = headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| accept.contains(wire::CONTENT_TYPE));

    if cluster.resync.load(Ordering::Acquire) {
        return axum::response::Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Body::from("resyncing"))
            .map_err(|e| ServerError::from(e.to_string()));
    }

    let (cluster_log, commit_index) = {
        let raft = cluster.raft.read().await;
        (raft.storage.cluster_log.clone(), raft.storage.commit)
    };
    let entries = cluster_log.logs_since(params.from_index).await?;

    if entries.is_empty() {
        return axum::response::Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("no entries available"))
            .map_err(|e| ServerError::from(e.to_string()));
    }

    let chunk_size = config.cluster_max_chunk_size as usize;
    let body = Body::from_stream(log_entries_byte_stream(
        entries,
        commit_index,
        chunk_size,
        binary,
    ));

    axum::response::Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            if binary {
                wire::CONTENT_TYPE
            } else {
                "application/octet-stream"
            },
        )
        .body(body)
        .map_err(|e| ServerError::from(e.to_string()))
}

fn log_entries_byte_stream(
    logs: Vec<Log<ClusterAction>>,
    commit_index: u64,
    chunk_size: usize,
    binary: bool,
) -> impl futures::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send + 'static {
    async_stream::try_stream! {
        let entry_count = logs.len() as u64;

        let mut header = [0u8; 16];
        header[0..8].copy_from_slice(&entry_count.to_le_bytes());
        header[8..16].copy_from_slice(&commit_index.to_le_bytes());
        yield bytes::Bytes::copy_from_slice(&header);

        let mut buf = Vec::with_capacity(chunk_size);

        for log in &logs {
            let entry = if binary {
                wire::encode(log)
            } else {
                serde_json::to_vec(log).map_err(std::io::Error::other)?
            };
            let len_bytes = (entry.len() as u64).to_le_bytes();

            if !buf.is_empty() && buf.len() + 8 + entry.len() > chunk_size {
                yield bytes::Bytes::from(std::mem::take(&mut buf));
            }

            buf.extend_from_slice(&len_bytes);
            buf.extend_from_slice(&entry);

            if buf.len() >= chunk_size {
                yield bytes::Bytes::from(std::mem::take(&mut buf));
            }
        }
        if !buf.is_empty() {
            yield bytes::Bytes::from(buf);
        }
    }
}

// ---------------------------------------------------------------------------
// Single-DB snapshot endpoints
// ---------------------------------------------------------------------------

pub(crate) async fn snapshot_db(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster>,
    State(config): State<Config>,
    State(server_db): State<ServerDb>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResult<axum::response::Response> {
    if cluster.resync.load(Ordering::Acquire) {
        return axum::response::Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Body::from("resyncing"))
            .map_err(|e| ServerError::from(e.to_string()));
    }

    let snapshot_lock_arc = cluster.raft.read().await.storage.snapshot_lock.clone();
    let _snapshot_lock = snapshot_lock_arc.read().await;

    let data_dir = std::path::Path::new(&config.data_dir);
    let unique_id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging_dir = std::env::temp_dir().join(format!(
        "agdb_snapshot_db_{}_{}_{}_{}",
        owner,
        db,
        std::process::id(),
        unique_id
    ));
    if staging_dir.exists() {
        let _ = std::fs::remove_dir_all(&staging_dir);
    }
    std::fs::create_dir_all(&staging_dir)?;

    let result = stage_single_db(
        &cluster,
        &config,
        &server_db,
        &staging_dir,
        data_dir,
        &owner,
        &db,
    )
    .await;
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(e);
    }

    let db_type_str = match server_db
        .dbs()
        .await?
        .into_iter()
        .find(|d| d.owner == owner && d.db == db)
        .map(|d| d.db_type)
    {
        Some(DbKind::Memory) => "memory",
        Some(DbKind::File) => "file",
        _ => "mapped",
    };

    cluster.snapshot_in_flight.fetch_add(1, Ordering::Release);

    let staging_cleanup = staging_dir.clone();
    let body = match snapshot_body_stream(
        staging_dir,
        SnapshotStreamParams {
            start_offset: 0,
            log_index: 0,
            log_term: 0,
            log_commit: 0,
            in_flight: cluster.snapshot_in_flight.clone(),
            chunk_size: config.cluster_max_chunk_size as usize,
            staging_cleanup: Some(staging_cleanup),
            staging_expiry: None,
        },
    ) {
        Ok(b) => b,
        Err(e) => {
            cluster.snapshot_in_flight.fetch_sub(1, Ordering::Release);
            return Err(e);
        }
    };

    axum::response::Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/octet-stream")
        .header("x-db-type", db_type_str)
        .body(body)
        .map_err(|e| ServerError::from(e.to_string()))
}

async fn stage_single_db(
    cluster: &Cluster,
    config: &Config,
    server_db: &ServerDb,
    staging_dir: &std::path::Path,
    data_dir: &std::path::Path,
    owner: &str,
    db: &str,
) -> ServerResult<()> {
    let db_pool_ref = cluster.raft.read().await.storage.db_pool.clone();
    let db_key = DbName {
        owner: owner.to_string(),
        db: db.to_string(),
    };

    let user_db = {
        let pool = db_pool_ref.pool.read().await;
        match pool.get(&db_key) {
            Some(db) => db.clone(),
            None => {
                return Err(ServerError {
                    description: "db not found".to_string(),
                    status: StatusCode::NOT_FOUND,
                });
            }
        }
    };

    let db_src = db_pool::db_file(owner, db, config);
    let db_rel = db_src
        .strip_prefix(data_dir)
        .map_err(|e| ServerError::from(e.to_string()))?;
    let db_staging = staging_dir.join(db_rel);

    if let Some(parent) = db_staging.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let db_type = server_db
        .dbs()
        .await?
        .into_iter()
        .find(|d| d.owner == owner && d.db == db)
        .map(|d| d.db_type)
        .unwrap_or(DbKind::Mapped);

    let staging_path = db_staging
        .to_str()
        .ok_or_else(|| ServerError::from("invalid staging path"))?
        .to_string();

    {
        let db_arc = user_db.0.clone();
        if db_type != DbKind::Memory {
            tokio::task::spawn_blocking(move || {
                db_arc.sync()?;
                db_arc.backup(&staging_path)
            })
            .await??;
        } else {
            tokio::task::spawn_blocking(move || db_arc.backup(&staging_path)).await??;
        }
    }

    stage_db_files(config, data_dir, staging_dir, owner, db).await
}

async fn stage_db_files(
    config: &Config,
    data_dir: &std::path::Path,
    staging_dir: &std::path::Path,
    owner: &str,
    db: &str,
) -> ServerResult<()> {
    let staged = |path: &std::path::Path| -> ServerResult<PathBuf> {
        Ok(staging_dir.join(
            path.strip_prefix(data_dir)
                .map_err(|e| ServerError::from(e.to_string()))?,
        ))
    };

    let backup = db_pool::db_backup_file(owner, db, config);
    if backup.exists() {
        let dst = staged(&backup)?;
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        tokio::fs::copy(&backup, &dst).await?;
    }

    let dirs = [
        db_pool::db_audit_dir(owner, db, config),
        db_pool::db_backup_audit_dir(owner, db, config),
    ]
    .map(|dir| staged(&dir).map(|target| (dir, target)))
    .into_iter()
    .collect::<ServerResult<Vec<_>>>()?;

    // WHY: the resync routes are not on the platform yet.
    tokio::task::spawn_blocking(move || {
        let platform = agplatform::platform();
        dirs.iter()
            .try_for_each(|(dir, target)| db_pool::audit::sync(platform.fs(), dir, target))
    })
    .await?
}

pub(crate) async fn snapshot_server_db(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster>,
    State(config): State<Config>,
    State(server_db): State<ServerDb>,
) -> ServerResult<axum::response::Response> {
    if cluster.resync.load(Ordering::Acquire) {
        return axum::response::Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Body::from("resyncing"))
            .map_err(|e| ServerError::from(e.to_string()));
    }

    let snapshot_lock_arc = cluster.raft.read().await.storage.snapshot_lock.clone();
    let _snapshot_lock = snapshot_lock_arc.read().await;

    let unique_id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging_dir = std::env::temp_dir().join(format!(
        "agdb_snapshot_server_db_{}_{}",
        std::process::id(),
        unique_id
    ));
    if staging_dir.exists() {
        let _ = std::fs::remove_dir_all(&staging_dir);
    }
    std::fs::create_dir_all(&staging_dir)?;

    let server_db_staging = staging_dir.join(SERVER_DB_FILE);
    let staging_path = server_db_staging
        .to_str()
        .ok_or_else(|| ServerError::from("invalid staging path"))?
        .to_string();

    let db_ref = server_db.db.clone();
    tokio::task::spawn_blocking(move || db_ref.backup(&staging_path)).await??;

    cluster.snapshot_in_flight.fetch_add(1, Ordering::Release);

    let staging_cleanup = staging_dir.clone();
    let body = match snapshot_body_stream(
        staging_dir,
        SnapshotStreamParams {
            start_offset: 0,
            log_index: 0,
            log_term: 0,
            log_commit: 0,
            in_flight: cluster.snapshot_in_flight.clone(),
            chunk_size: config.cluster_max_chunk_size as usize,
            staging_cleanup: Some(staging_cleanup),
            staging_expiry: None,
        },
    ) {
        Ok(b) => b,
        Err(e) => {
            cluster.snapshot_in_flight.fetch_sub(1, Ordering::Release);
            return Err(e);
        }
    };

    axum::response::Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/octet-stream")
        .body(body)
        .map_err(|e| ServerError::from(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::TestDir;
    use futures::TryStreamExt;

    const FILES: [(&str, &[u8]); 3] = [
        ("server_db", b"server"),
        ("alice/db", b"alice data"),
        ("alice/empty", b""),
    ];

    #[track_caller]
    fn staging() -> TestDir {
        let dir = TestDir::temp();
        for (path, data) in FILES {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
        std::fs::write(dir.path().join(".id"), "3_2_1").unwrap();
        dir
    }

    async fn stream(dir: &TestDir, start_offset: u64) -> Vec<u8> {
        let params = SnapshotStreamParams {
            start_offset,
            log_index: 3,
            log_term: 2,
            log_commit: 1,
            in_flight: Arc::new(AtomicUsize::new(1)),
            chunk_size: 4,
            staging_cleanup: None,
            staging_expiry: None,
        };
        snapshot_file_stream(list_snapshot_files(dir.path()).unwrap(), params)
            .try_fold(Vec::new(), |mut bytes, chunk| async move {
                bytes.extend_from_slice(&chunk);
                Ok(bytes)
            })
            .await
            .unwrap()
    }

    mod snapshot_file_stream {
        use super::*;
        use agplatform::Fs;
        use agplatform::test_platform::test_platform;
        use std::path::Path;

        #[tokio::test]
        async fn snapshot_file_stream_should_end_with_the_crc_of_the_whole_snapshot() {
            // GIVEN
            let dir = staging();

            // WHEN
            let bytes = stream(&dir, 0).await;

            // THEN
            let (body, trailer) = bytes.split_at(bytes.len() - 8);
            assert_eq!(
                u64::from_le_bytes(trailer.try_into().unwrap()),
                Crc::<u64>::new(&CRC_64_XZ).checksum(body)
            );
            let platform = test_platform();
            platform.fs.write("/data.bin", &bytes).unwrap();
            crate::resync::extract_snapshot_binary(
                platform.fs(),
                Path::new("/data.bin"),
                Path::new("/install"),
                3,
            )
            .unwrap();
            for (path, data) in FILES {
                assert_eq!(platform.fs.read(format!("/install/{path}")).unwrap(), data);
            }
            assert!(!platform.fs.exists("/install/.id").unwrap());
        }

        #[tokio::test]
        async fn snapshot_file_stream_resumed_at_every_offset_should_send_the_rest_of_the_snapshot()
        {
            // GIVEN
            let dir = staging();
            let full = stream(&dir, 0).await;

            for start_offset in 0..=full.len() + 1 {
                // WHEN
                let rest = stream(&dir, start_offset as u64).await;

                // THEN
                assert_eq!(rest, full[start_offset.min(full.len())..], "{start_offset}");
            }
        }
    }
}
