use crate::action::ClusterAction;
use crate::action::ResyncTarget;
use crate::cluster::Cluster;
use crate::cluster::Held;
use crate::cluster_log::CLUSTER_LOG_FILE;
use crate::config::Config;
use crate::db_pool;
use crate::db_pool::DbName;
use crate::raft::Log;
use crate::server_db::SERVER_DB_FILE;
use crate::server_db::ServerDb;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::server_error::storage_error;
use crate::server_state::ServerPlatform;
use crate::user_id::ClusterId;
use crate::utilities::unique_temp_dir;
use crate::wire;
use agdb_api::DbKind;
use agplatform::Clock;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::ReadFile;
use axum::body::Body;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header;
use crc::CRC_64_XZ;
use crc::Crc;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::SystemTime;

const SNAPSHOT_STAGING_TTL_SECS: u64 = 600;
/// The log index up to which a per-db snapshot holds every log of its db.
pub(crate) const SNAPSHOT_LOG_INDEX: &str = "x-agdb-log-index";

#[derive(Default, serde::Deserialize)]
pub(crate) struct DbSnapshotQuery {
    log_index: Option<u64>,
}

// WHY: the receiver holds the db at `from`, a snapshot that misses a log up to it would lose that log.
async fn hold_from<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
    target: ResyncTarget<'_>,
    from: u64,
) -> ServerResult<Held> {
    let clock = cluster.platform.clock();
    let timeout = std::time::Duration::from_millis(config.cluster_term_timeout_ms * 2);
    let unavailable = |message: &str| ServerError::new(StatusCode::SERVICE_UNAVAILABLE, message);

    if !cluster.storage.wait_admitted(from, timeout).await {
        return Err(unavailable(&format!("log {from} was not reached")));
    }

    let hold = tokio::select! {
        hold = cluster.storage.hold(target.access()) => hold?,
        () = clock.sleep(timeout) => return Err(unavailable("the db is held by another resync")),
    };

    if hold.admitted < from {
        return Err(unavailable(&format!("log {from} was not reached")));
    }

    Ok(hold)
}
const SNAPSHOT_ID_FILE: &str = ".id";

struct SnapshotInFlightGuard<P: ServerPlatform> {
    platform: Arc<P>,
    counter: Arc<AtomicUsize>,
    /// Optional staging dir to remove when the stream completes.
    staging_cleanup: Option<PathBuf>,
    /// Reusable staging dir to remove once no snapshot used it for the TTL.
    staging_expiry: Option<PathBuf>,
}

/// Bumped whenever a full snapshot stream ends, so that only the expiry
/// scheduled by the last one removes the reusable staging dir.
static STAGING_GENERATION: AtomicU64 = AtomicU64::new(0);

impl<P: ServerPlatform> Drop for SnapshotInFlightGuard<P> {
    fn drop(&mut self) {
        let remaining = self
            .counter
            .fetch_sub(1, Ordering::AcqRel)
            .saturating_sub(1);
        if let Some(dir) = self.staging_cleanup.take() {
            let _ = self.platform.fs().remove_dir_all(dir);
        }
        if let Some(dir) = self.staging_expiry.take()
            && let generation = STAGING_GENERATION.fetch_add(1, Ordering::AcqRel) + 1
            && remaining == 0
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let counter = self.counter.clone();
            let platform = self.platform.clone();
            runtime.spawn(async move {
                platform
                    .clock()
                    .sleep(std::time::Duration::from_secs(SNAPSHOT_STAGING_TTL_SECS))
                    .await;
                if counter.load(Ordering::Acquire) == 0
                    && STAGING_GENERATION.load(Ordering::Acquire) == generation
                {
                    let _ = platform.fs().remove_dir_all(dir);
                }
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Full-cluster snapshot endpoint
// ---------------------------------------------------------------------------

pub(crate) async fn snapshot<P: ServerPlatform>(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster<P>>,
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

    let position = cluster.storage.journal.position();
    let (log_term_curr, log_commit_curr) = (position.term, position.commit);

    if cluster.snapshot_in_flight.load(Ordering::Acquire) == 0 {
        cleanup_stale_snapshot_stagings(
            cluster.platform.fs(),
            data_dir,
            log_commit_curr,
            log_term_curr,
            cluster.platform.clock().now(),
        );
    }

    cluster.snapshot_in_flight.fetch_add(1, Ordering::Release);

    let staging_dir = match ensure_snapshot_staged(&cluster, &config).await {
        Ok(d) => d,
        Err(e) => {
            cluster.snapshot_in_flight.fetch_sub(1, Ordering::Release);
            return Err(e);
        }
    };

    let (snapshot_meta, log_index, log_term, log_commit) =
        match read_snapshot_meta(cluster.platform.fs(), &staging_dir) {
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
        cluster.platform.clone(),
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

fn read_snapshot_meta(
    fs: &impl Fs,
    staging_dir: &std::path::Path,
) -> ServerResult<(String, u64, u64, u64)> {
    let meta = fs
        .read_to_string(staging_dir.join(SNAPSHOT_ID_FILE))?
        .trim()
        .to_string();
    let parts: Vec<u64> = meta.split('_').filter_map(|s| s.parse().ok()).collect();
    match parts.as_slice() {
        [log_index, log_term, log_commit] => {
            let (log_index, log_term, log_commit) = (*log_index, *log_term, *log_commit);
            Ok((meta, log_index, log_term, log_commit))
        }
        _ => Err(storage_error(&format!("malformed snapshot .id: {meta:?}"))),
    }
}

async fn ensure_snapshot_staged<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
) -> ServerResult<PathBuf> {
    let data_dir = std::path::Path::new(&config.data_dir);
    let position = cluster.storage.journal.position();
    let (log_index, log_term, log_commit) = (position.index, position.term, position.commit);

    let staging_dir = data_dir.with_file_name(format!(".snapshot_staging_{log_commit}_{log_term}"));
    let fs = cluster.platform.fs();

    // WHY: the id is written last, a staging without it is incomplete and is rebuilt.
    if fs.exists(staging_dir.join(SNAPSHOT_ID_FILE))? {
        return Ok(staging_dir);
    }

    if fs.exists(&staging_dir)? {
        let _ = fs.remove_dir_all(&staging_dir);
    }
    fs.create_dir_all(&staging_dir)?;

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
        let _ = fs.remove_dir_all(&staging_dir);
        return Err(e);
    }

    Ok(staging_dir)
}

async fn stage_snapshot_files<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
    staging_dir: &std::path::Path,
    log_index: u64,
    log_term: u64,
    log_commit: u64,
) -> ServerResult<()> {
    let data_dir = std::path::Path::new(&config.data_dir);

    let (snapshot_lock_arc, server_db, cluster_log_ref, db_pool_ref) = (
        cluster.storage.snapshot_lock.clone(),
        cluster.storage.db.clone(),
        cluster.storage.cluster_log.clone(),
        cluster.storage.db_pool.clone(),
    );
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
            cluster.platform.fs().create_dir_all(parent)?;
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

        stage_db_files(
            cluster.platform.clone(),
            config,
            data_dir,
            staging_dir,
            owner,
            db_name,
        )
        .await?;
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
    let fs = cluster.platform.fs();
    fs.rename(&server_db_tmp, staging_dir.join(SERVER_DB_FILE))?;
    fs.write(
        staging_dir.join(SNAPSHOT_ID_FILE),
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

fn snapshot_body_stream<P: ServerPlatform>(
    platform: Arc<P>,
    staging_dir: PathBuf,
    params: SnapshotStreamParams,
) -> ServerResult<Body> {
    let files = list_snapshot_files(platform.fs(), &staging_dir)?;
    Ok(Body::from_stream(snapshot_file_stream(
        platform, files, params,
    )))
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> agplatform::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(std::io::Error::other)?
        .map_err(std::io::Error::other)
}

fn snapshot_file_stream<P: ServerPlatform>(
    platform: Arc<P>,
    files: Vec<(String, PathBuf)>,
    params: SnapshotStreamParams,
) -> impl futures::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send + 'static {
    let file_count = files.len() as u64;
    let guard = SnapshotInFlightGuard {
        platform: platform.clone(),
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
            let path_bytes = rel_path.as_bytes();
            let platform = platform.clone();
            let (mut file, file_len) = blocking(move || {
                let file = platform.fs().open_read(&abs_path)?;
                let len = file.metadata()?.len;
                Ok((file, len))
            })
            .await?;

            let mut meta = Vec::with_capacity(4 + path_bytes.len() + 8);
            meta.extend_from_slice(&(path_bytes.len() as u32).to_le_bytes());
            meta.extend_from_slice(path_bytes);
            meta.extend_from_slice(&file_len.to_le_bytes());

            digest.update(&meta);
            if let Some(chunk) = unsent(&meta, &mut pos, start_offset) {
                yield chunk;
            }

            // WHY: the CRC covers the whole snapshot so a resumed download is verified too, the skipped bytes are read but not sent.
            let mut remaining = file_len;
            while remaining > 0 {
                let want = buf.len().min(usize::try_from(remaining).unwrap_or(usize::MAX));
                let read;
                (file, buf, read) = tokio::task::spawn_blocking(move || {
                    let read = file.read(&mut buf[..want]);
                    (file, buf, read)
                })
                .await
                .map_err(std::io::Error::other)?;
                let n = read?;
                if n == 0 {
                    break;
                }
                remaining -= n as u64;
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

fn list_snapshot_files(
    fs: &impl Fs,
    staging_dir: &std::path::Path,
) -> ServerResult<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    collect_staging_files(fs, staging_dir, "", &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

// WHY: entry paths are absolute on the real fs while the staging dir may be relative.
fn collect_staging_files(
    fs: &impl Fs,
    dir: &std::path::Path,
    prefix: &str,
    files: &mut Vec<(String, PathBuf)>,
) -> ServerResult<()> {
    for entry in fs.read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();

        if name.starts_with('.') {
            continue;
        }

        let rel = format!("{prefix}{name}");

        if entry.file_type().is_dir() {
            collect_staging_files(fs, entry.path(), &format!("{rel}/"), files)?;
        } else if entry.file_type().is_file() {
            files.push((rel, entry.path().to_path_buf()));
        }
    }
    Ok(())
}

fn cleanup_stale_snapshot_stagings(
    fs: &impl Fs,
    data_dir: &std::path::Path,
    current_commit: u64,
    current_term: u64,
    now: SystemTime,
) {
    remove_snapshot_stagings(
        fs,
        data_dir,
        Some(&format!("{current_commit}_{current_term}")),
        SNAPSHOT_STAGING_TTL_SECS,
        now,
    );
}

/// Removes the full-snapshot staging dirs next to `data_dir` that are at least
/// `min_age_secs` old, except the one of the current raft state (`keep`) that
/// may be serving or about to be built.
pub(crate) fn remove_snapshot_stagings(
    fs: &impl Fs,
    data_dir: &std::path::Path,
    keep: Option<&str>,
    min_age_secs: u64,
    now: SystemTime,
) {
    let parent = match data_dir.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => std::path::Path::new("."),
    };

    let Ok(entries) = fs.read_dir(parent) else {
        return;
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(suffix) = name
            .to_string_lossy()
            .strip_prefix(".snapshot_staging_")
            .map(str::to_string)
        else {
            continue;
        };
        if keep == Some(suffix.as_str()) || !entry.file_type().is_dir() {
            continue;
        }
        if let Ok(metadata) = fs.metadata(entry.path())
            && let Ok(age) = now.duration_since(metadata.modified)
            && age.as_secs() >= min_age_secs
        {
            let _ = fs.remove_dir_all(entry.path());
        }
    }
}

// ---------------------------------------------------------------------------
// Log catch-up endpoint
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
pub(crate) struct LogsQuery {
    pub(crate) from_index: u64,
}

pub(crate) async fn logs<P: ServerPlatform>(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster<P>>,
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

    let cluster_log = cluster.storage.cluster_log.clone();
    let commit_index = cluster.storage.journal.position().commit;
    let entries = cluster_log.logs_since(params.from_index)?;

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

pub(crate) async fn snapshot_db<P: ServerPlatform>(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster<P>>,
    State(config): State<Config>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    Query(query): Query<DbSnapshotQuery>,
) -> ServerResult<axum::response::Response> {
    if cluster.resync.load(Ordering::Acquire) {
        return axum::response::Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Body::from("resyncing"))
            .map_err(|e| ServerError::from(e.to_string()));
    }

    let target = ResyncTarget::UserDb(&owner, &db);
    let hold = hold_from(&cluster, &config, target, query.log_index.unwrap_or(0)).await?;
    let snapshot_log_index = hold.admitted;
    let snapshot_lock_arc = cluster.storage.snapshot_lock.clone();
    let _snapshot_lock = snapshot_lock_arc.read().await;

    let data_dir = std::path::Path::new(&config.data_dir);
    let fs = cluster.platform.fs();
    let staging_dir = unique_temp_dir(
        cluster.platform.env(),
        &format!("agdb_snapshot_db_{owner}_{db}"),
    );
    if fs.exists(&staging_dir)? {
        let _ = fs.remove_dir_all(&staging_dir);
    }
    fs.create_dir_all(&staging_dir)?;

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
    drop(hold);
    if let Err(e) = result {
        let _ = fs.remove_dir_all(&staging_dir);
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
        cluster.platform.clone(),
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
        .header(SNAPSHOT_LOG_INDEX, snapshot_log_index)
        .body(body)
        .map_err(|e| ServerError::from(e.to_string()))
}

async fn stage_single_db<P: ServerPlatform>(
    cluster: &Cluster<P>,
    config: &Config,
    server_db: &ServerDb<P>,
    staging_dir: &std::path::Path,
    data_dir: &std::path::Path,
    owner: &str,
    db: &str,
) -> ServerResult<()> {
    let db_pool_ref = cluster.storage.db_pool.clone();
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
        cluster.platform.fs().create_dir_all(parent)?;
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

    stage_db_files(
        cluster.platform.clone(),
        config,
        data_dir,
        staging_dir,
        owner,
        db,
    )
    .await
}

async fn stage_db_files<P: ServerPlatform>(
    platform: Arc<P>,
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
    let backup_target = staged(&backup)?;
    let dirs = [
        db_pool::db_audit_dir(owner, db, config),
        db_pool::db_backup_audit_dir(owner, db, config),
    ]
    .map(|dir| staged(&dir).map(|target| (dir, target)))
    .into_iter()
    .collect::<ServerResult<Vec<_>>>()?;

    tokio::task::spawn_blocking(move || {
        let fs = platform.fs();
        if fs.exists(&backup)? {
            if let Some(parent) = backup_target.parent() {
                fs.create_dir_all(parent)?;
            }
            fs.copy(&backup, &backup_target)?;
        }
        dirs.iter()
            .try_for_each(|(dir, target)| db_pool::audit::sync(fs, dir, target))
    })
    .await?
}

pub(crate) async fn snapshot_server_db<P: ServerPlatform>(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster<P>>,
    State(config): State<Config>,
    State(server_db): State<ServerDb<P>>,
    Query(query): Query<DbSnapshotQuery>,
) -> ServerResult<axum::response::Response> {
    if cluster.resync.load(Ordering::Acquire) {
        return axum::response::Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Body::from("resyncing"))
            .map_err(|e| ServerError::from(e.to_string()));
    }

    let target = ResyncTarget::ServerDb;
    let hold = hold_from(&cluster, &config, target, query.log_index.unwrap_or(0)).await?;
    let snapshot_log_index = hold.admitted;
    let snapshot_lock_arc = cluster.storage.snapshot_lock.clone();
    let _snapshot_lock = snapshot_lock_arc.read().await;

    let fs = cluster.platform.fs();
    let staging_dir = unique_temp_dir(cluster.platform.env(), "agdb_snapshot_server_db");
    if fs.exists(&staging_dir)? {
        let _ = fs.remove_dir_all(&staging_dir);
    }
    fs.create_dir_all(&staging_dir)?;

    let server_db_staging = staging_dir.join(SERVER_DB_FILE);
    let staging_path = server_db_staging
        .to_str()
        .ok_or_else(|| ServerError::from("invalid staging path"))?
        .to_string();

    let db_ref = server_db.db.clone();
    let backup = tokio::task::spawn_blocking(move || db_ref.backup(&staging_path)).await;
    drop(hold);
    backup??;

    cluster.snapshot_in_flight.fetch_add(1, Ordering::Release);

    let staging_cleanup = staging_dir.clone();
    let body = match snapshot_body_stream(
        cluster.platform.clone(),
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
        .header(SNAPSHOT_LOG_INDEX, snapshot_log_index)
        .body(body)
        .map_err(|e| ServerError::from(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raft::Storage;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_platform;
    use futures::TryStreamExt;
    use std::path::Path;

    const STAGING: &str = "/staging";

    const FILES: [(&str, &[u8]); 3] = [
        ("server_db", b"server"),
        ("alice/db", b"alice data"),
        ("alice/empty", b""),
    ];

    #[track_caller]
    fn staging() -> Arc<TestPlatform> {
        let platform = Arc::new(test_platform());
        for (path, data) in FILES {
            let path = Path::new(STAGING).join(path);
            platform.fs.create_dir_all(path.parent().unwrap()).unwrap();
            platform.fs.write(path, data).unwrap();
        }
        platform
            .fs
            .write(Path::new(STAGING).join(".id"), "3_2_1")
            .unwrap();
        platform
    }

    async fn stream(platform: &Arc<TestPlatform>, start_offset: u64) -> Vec<u8> {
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
        let files = list_snapshot_files(platform.fs(), Path::new(STAGING)).unwrap();
        snapshot_file_stream(platform.clone(), files, params)
            .try_fold(Vec::new(), |mut bytes, chunk| async move {
                bytes.extend_from_slice(&chunk);
                Ok(bytes)
            })
            .await
            .unwrap()
    }

    mod snapshot_file_stream {
        use super::*;

        #[tokio::test]
        async fn snapshot_file_stream_should_end_with_the_crc_of_the_whole_snapshot() {
            // GIVEN
            let platform = staging();

            // WHEN
            let bytes = stream(&platform, 0).await;

            // THEN
            let (body, trailer) = bytes.split_at(bytes.len() - 8);
            assert_eq!(
                u64::from_le_bytes(trailer.try_into().unwrap()),
                Crc::<u64>::new(&CRC_64_XZ).checksum(body)
            );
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
            let platform = staging();
            let full = stream(&platform, 0).await;

            for start_offset in 0..=full.len() + 1 {
                // WHEN
                let rest = stream(&platform, start_offset as u64).await;

                // THEN
                assert_eq!(rest, full[start_offset.min(full.len())..], "{start_offset}");
            }
        }
    }

    mod list_snapshot_files {
        use super::*;
        use agplatform::Env;

        #[test]
        fn list_snapshot_files_relative_staging_dir_should_list_paths_relative_to_it() {
            // GIVEN
            let platform = staging();
            let relative = Path::new(STAGING).strip_prefix("/").unwrap();

            // WHEN
            let files = list_snapshot_files(platform.fs(), relative).unwrap();

            // THEN
            let mut expected = FILES.map(|(path, _)| path.to_string());
            expected.sort();
            assert_eq!(
                files.iter().map(|(rel, _)| rel.clone()).collect::<Vec<_>>(),
                expected
            );
            for (rel, path) in &files {
                assert_eq!(*path, platform.env.current_dir().join(STAGING).join(rel));
            }
        }
    }

    mod read_snapshot_meta {
        use super::*;

        #[test]
        fn read_snapshot_meta_should_parse_the_id() {
            // GIVEN
            let platform = staging();

            // WHEN
            let meta = read_snapshot_meta(platform.fs(), Path::new(STAGING)).unwrap();

            // THEN
            assert_eq!(meta, ("3_2_1".to_string(), 3, 2, 1));
        }

        #[test]
        fn read_snapshot_meta_malformed_id_should_report_storage_error() {
            // GIVEN
            let platform = staging();
            platform
                .fs
                .write(Path::new(STAGING).join(SNAPSHOT_ID_FILE), "3_2")
                .unwrap();

            // WHEN
            let error = read_snapshot_meta(platform.fs(), Path::new(STAGING)).unwrap_err();

            // THEN
            assert_eq!(
                error.status,
                StatusCode::from(crate::error_code::ErrorCode::StorageError)
            );
        }

        #[test]
        fn read_snapshot_meta_missing_id_should_report_storage_error() {
            // GIVEN
            let platform = staging();
            platform
                .fs
                .remove_file(Path::new(STAGING).join(SNAPSHOT_ID_FILE))
                .unwrap();

            // WHEN
            let error = read_snapshot_meta(platform.fs(), Path::new(STAGING)).unwrap_err();

            // THEN
            assert_eq!(
                error.status,
                StatusCode::from(crate::error_code::ErrorCode::StorageError)
            );
        }
    }

    mod remove_snapshot_stagings {
        use super::*;
        use std::time::Duration;

        const NOW: Duration = Duration::from_secs(1_000_000);

        fn entry(platform: &TestPlatform, name: &str, dir: bool, age_secs: u64) {
            let path = Path::new("/").join(name);
            if dir {
                platform.fs.create_dir_all(path.join("sub")).unwrap();
            } else {
                platform.fs.write(&path, "x").unwrap();
            }
            platform
                .fs
                .set_modified(
                    &path,
                    SystemTime::UNIX_EPOCH + NOW - Duration::from_secs(age_secs),
                )
                .unwrap();
        }

        #[test]
        fn remove_snapshot_stagings_should_remove_only_old_stagings_except_the_kept_one() {
            // GIVEN
            let platform = test_platform();
            entry(&platform, "data", true, 1000);
            entry(&platform, ".snapshot_staging_1_1", true, 1000);
            entry(&platform, ".snapshot_staging_2_1", true, 1000);
            entry(&platform, ".snapshot_staging_3_1", true, 10);
            entry(&platform, ".snapshot_staging_4_1", false, 1000);
            entry(&platform, "other", true, 1000);

            // WHEN
            remove_snapshot_stagings(
                platform.fs(),
                Path::new("/data"),
                Some("2_1"),
                600,
                SystemTime::UNIX_EPOCH + NOW,
            );

            // THEN
            let mut names = platform
                .fs
                .read_dir("/")
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
                .collect::<Vec<_>>();
            names.sort();
            assert_eq!(
                names,
                [
                    ".snapshot_staging_2_1",
                    ".snapshot_staging_3_1",
                    ".snapshot_staging_4_1",
                    "data",
                    "other"
                ]
            );
        }

        #[test]
        fn remove_snapshot_stagings_staging_from_the_future_should_keep_it() {
            // GIVEN
            let platform = test_platform();
            entry(&platform, "data", true, 0);
            entry(&platform, ".snapshot_staging_1_1", true, 0);

            // WHEN
            remove_snapshot_stagings(
                platform.fs(),
                Path::new("/data"),
                None,
                0,
                SystemTime::UNIX_EPOCH + NOW - Duration::from_secs(1),
            );

            // THEN
            assert!(platform.fs.exists("/.snapshot_staging_1_1").unwrap());
        }

        #[test]
        fn remove_snapshot_stagings_unreadable_parent_should_do_nothing() {
            // GIVEN
            let platform = test_platform();
            entry(&platform, "data", true, 1000);
            entry(&platform, ".snapshot_staging_1_1", true, 1000);
            platform.fs.set_io_error(
                agplatform::test_platform::test_fs::FsOp::ReadDir,
                "/",
                std::io::ErrorKind::Other,
            );

            // WHEN
            remove_snapshot_stagings(
                platform.fs(),
                Path::new("/data"),
                None,
                0,
                SystemTime::UNIX_EPOCH + NOW,
            );

            // THEN
            platform.fs.clear_faults();
            assert!(platform.fs.exists("/.snapshot_staging_1_1").unwrap());
        }
    }

    mod ensure_snapshot_staged {
        use super::*;
        use crate::server_db::Database;
        use crate::server_state::ServerState;
        use crate::server_state::test_state;
        use agdb::QueryBuilder;
        use agplatform::test_platform::test_fs::FsOp;

        const OPS: [FsOp; 12] = [
            FsOp::Open,
            FsOp::Read,
            FsOp::Write,
            FsOp::Flush,
            FsOp::SetLen,
            FsOp::SyncAll,
            FsOp::SyncData,
            FsOp::Metadata,
            FsOp::CreateDir,
            FsOp::Remove,
            FsOp::Rename,
            FsOp::SyncDir,
        ];

        async fn seeded() -> ServerState<TestPlatform> {
            let state = test_state().await;
            state
                .db_pool
                .add_db("admin", "db", DbKind::Mapped)
                .await
                .unwrap();
            let owner = state
                .server_db
                .find_user_id("admin")
                .await
                .unwrap()
                .unwrap();
            state
                .server_db
                .insert_db(
                    owner,
                    Database {
                        db_id: None,
                        db: "db".to_string(),
                        owner: "admin".to_string(),
                        db_type: DbKind::Mapped,
                        backup: 0,
                        created: 0,
                    },
                )
                .await
                .unwrap();
            state
                .db_pool
                .exec_mut(
                    "admin",
                    "db",
                    "admin",
                    agdb_api::Queries(vec![QueryBuilder::insert().nodes().count(1).query().into()]),
                )
                .await
                .unwrap();
            state
        }

        async fn staging_dir(state: &ServerState<TestPlatform>) -> PathBuf {
            let raft = state.cluster.raft();
            Path::new(&state.config.data_dir).with_file_name(format!(
                ".snapshot_staging_{}_{}",
                raft.storage.log_commit(),
                raft.storage.log_term()
            ))
        }

        fn staged_files(state: &ServerState<TestPlatform>, dir: &Path) -> Vec<String> {
            list_snapshot_files(state.platform.fs(), dir)
                .unwrap()
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        }

        #[track_caller]
        fn assert_staged(state: &ServerState<TestPlatform>, dir: &Path) {
            let (audit, files): (Vec<_>, Vec<_>) = staged_files(state, dir)
                .into_iter()
                .partition(|name| name.starts_with("admin/audit/db/"));
            assert_eq!(audit.len(), 1);
            assert_eq!(files, ["admin/db", SERVER_DB_FILE, CLUSTER_LOG_FILE]);
            assert!(read_snapshot_meta(state.platform.fs(), dir).is_ok());
        }

        #[tokio::test]
        async fn ensure_snapshot_staged_should_stage_every_database_and_the_id() {
            // GIVEN
            let state = seeded().await;

            // WHEN
            let dir = ensure_snapshot_staged(&state.cluster, &state.config)
                .await
                .unwrap();

            // THEN
            assert_eq!(dir, staging_dir(&state).await);
            assert_staged(&state, &dir);
            let raft = state.cluster.raft();
            let (_, index, term, commit) = read_snapshot_meta(state.platform.fs(), &dir).unwrap();
            assert_eq!(
                (index, term, commit),
                (
                    raft.storage.log_index(),
                    raft.storage.log_term(),
                    raft.storage.log_commit()
                )
            );
        }

        #[tokio::test]
        async fn ensure_snapshot_staged_staging_without_id_should_be_rebuilt() {
            // GIVEN
            let state = seeded().await;
            let dir = staging_dir(&state).await;
            state.platform.fs.create_dir_all(&dir).unwrap();
            state
                .platform
                .fs
                .write(dir.join(SERVER_DB_FILE), "")
                .unwrap();
            state.platform.fs.write(dir.join("stale"), "").unwrap();

            // WHEN
            ensure_snapshot_staged(&state.cluster, &state.config)
                .await
                .unwrap();

            // THEN
            assert_staged(&state, &dir);
        }

        #[tokio::test]
        async fn ensure_snapshot_staged_failing_fs_should_fail_and_recover_at_every_call() {
            let mut failed = 0;

            for op in OPS {
                for before in 0.. {
                    // GIVEN
                    let state = seeded().await;
                    let dir = staging_dir(&state).await;
                    state.platform.fs.set_io_errors(
                        op,
                        &dir,
                        (0..before)
                            .map(|_| None)
                            .chain([Some(std::io::ErrorKind::Other)]),
                    );

                    // WHEN
                    let result = ensure_snapshot_staged(&state.cluster, &state.config).await;

                    // THEN
                    state.platform.fs.clear_faults();
                    let passed = result.is_ok();
                    failed += usize::from(!passed);
                    let dir = ensure_snapshot_staged(&state.cluster, &state.config)
                        .await
                        .unwrap();
                    assert_staged(&state, &dir);
                    // WHY: the success path ignores no error, so the fault was never reached and later calls are not either.
                    if passed {
                        break;
                    }
                }
            }

            assert!(failed > 0);
        }
    }
}
