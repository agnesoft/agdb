//! The cluster of the server: a Raft node replicating the `ClusterAction`s to the `ServerMachine`
//! of every node, a single server being a cluster of one. The leader orders the entries, tracks the
//! progress of every follower and repairs one that falls behind or faults, by sending it a full
//! snapshot or the state of a single resource. A leader that faults stays the leader and abandons
//! the faulted action, the followers take its copy of what it touched. The node runs on a thread
//! and runtime of its own and lives until `shutdown`, which waits for it to stop so the databases
//! may be reopened. Its log is `agdb_server.log` and its staged snapshots `.agcluster/staging` in
//! the data directory. A log of the previous cluster, in the legacy storage format, cannot be
//! replayed and is reset on start, so every node must start from the same data.
//!
//! `exec` proposes an action and answers with its index and result once this node applied it, or
//! with 520 after 50 s as it may or may not be executed. Every error of the cluster maps to a known
//! status by what the client may do: 503 for an action that was not executed as the node is not
//! the leader, has no majority, is busy or stopped, 520 for an action that may or may not be
//! executed as the node lost the leadership or stopped before it committed, 521 for a committed
//! action whose result is lost on this node, e.g. as it stopped before applying it, with its index,
//! and 413 for an action larger than an append.
//!
//! The submodules:
//! - `raft`: the protocol as a pure state machine: elections, replication, follower streams,
//!   resync.
//! - `node`: the runtime that drives it with the inbox, timers, writer, applier and transport.
//! - `writer`, `log_store`, `agdb_log`, `log_view`, `accepted_log`: the log.
//! - `applier`, `state_machine`: applying the committed entries in parallel by resource.
//! - `snapshot`: staging of snapshot files and serving them as streams of checksummed chunks,
//!   `serve` answering the fetch of a follower.
//! - `message`, `transport`: the wire.
//! - `config`: the settings.
//! - `testing`: test only, an in-memory log store, a state machine for tests and a deterministic
//!   cluster simulator.

pub(crate) mod accepted_log;
pub(crate) mod agdb_log;
pub(crate) mod applier;
pub(crate) mod config;
pub(crate) mod log_store;
pub(crate) mod log_view;
pub(crate) mod message;
pub(crate) mod node;
pub(crate) mod raft;
pub(crate) mod reconciler;
pub(crate) mod snapshot;
pub(crate) mod state_machine;
#[cfg(test)]
pub(crate) mod testing;
pub(crate) mod transport;
pub(crate) mod writer;

use crate::action::ClusterAction;
use crate::action::ClusterActionResult;
use crate::action::Resource;
use crate::cluster::agdb_log::AgdbLog;
use crate::cluster::node::Node;
use crate::cluster::node::Parts;
use crate::cluster::raft::ClusterError;
use crate::cluster::raft::Status;
use crate::cluster::snapshot::FsStaging;
use crate::cluster::snapshot::SnapshotError;
use crate::cluster::transport::HttpTransport;
use crate::cluster::transport::Transport;
use crate::config::Config;
use crate::config::cluster_config;
use crate::config::server_storage;
use crate::db_files::DbFiles;
use crate::error_code::ErrorCode;
use crate::forward::Forward;
use crate::server_db::ServerDb;
use crate::server_db::ServerStorage;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::server_machine::Output;
use crate::server_machine::ServerMachine;
use crate::server_state::ServerPlatform;
use crate::utilities::is_not_found;
use crate::utilities::remove_any;
use agdb::DbImpl;
use agplatform::Clock;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::PlatformImpl;
use agplatform::ReadFile;
use axum::http::StatusCode;
use futures::Stream;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::Duration;

pub(crate) const CLUSTER_DIR: &str = ".agcluster";
pub(crate) const LOG_FILE: &str = "agdb_server.log";
const STAGING_DIR: &str = "staging";
const VERSION_RECORD: usize = 24;
const SINGLE_NODE_ELECTION: Duration = Duration::from_secs(10);
const EXEC_TIMEOUT: Duration = Duration::from_secs(50);

pub(crate) type Cluster<P = PlatformImpl> = Arc<ClusterImpl<P>>;
pub(crate) type ClusterNode = Node<ClusterAction, Resource, Output>;

pub(crate) struct ClusterImpl<P: ServerPlatform = PlatformImpl> {
    pub(crate) index: usize,
    pub(crate) node: ClusterNode,
    pub(crate) forward: Forward<P>,
    pub(crate) log: AgdbLog<ClusterAction, Resource, ServerStorage<P>>,
    pub(crate) platform: Arc<P>,
    pub(crate) staging: Arc<FsStaging<Arc<P>>>,
    db_files: DbFiles<P>,
    chunk_size: u64,
    run: Mutex<Option<JoinHandle<()>>>,
}

impl<P: ServerPlatform> ClusterImpl<P> {
    pub(crate) async fn exec<T: Into<ClusterAction>>(
        &self,
        action: T,
    ) -> ServerResult<(u64, ClusterActionResult)> {
        self.exec_action(action.into()).await
    }

    async fn exec_action(&self, action: ClusterAction) -> ServerResult<(u64, ClusterActionResult)> {
        if let Some(needed) = action.space_needed(&self.db_files).await {
            self.db_files.preflight(needed).await?;
        }

        let proposal = self.node.propose(action);

        match self.platform.clock().timeout(EXEC_TIMEOUT, proposal).await {
            Some(Ok((index, result))) => result.map(|result| (index, result)),
            Some(Err(e)) => Err(cluster_error(e)),
            None => Err(ServerError::new(
                ErrorCode::UnknownOutcome.into(),
                "the request did not finish in time, it may or may not have been executed",
            )),
        }
    }

    pub(crate) async fn exec_status(
        &self,
        action: impl Into<ClusterAction>,
        status: StatusCode,
    ) -> ServerResult<(StatusCode, CommitIndexHeader)> {
        self.exec(action)
            .await
            .map(|(index, _)| (status, [("commit-index", index.to_string())]))
    }

    pub(crate) fn status(&self) -> Status<Resource> {
        self.node.status().borrow().clone()
    }

    pub(crate) fn route(&self) -> Route {
        Route::from(&*self.node.status().borrow())
    }

    /// The frames of the staged snapshot `id` from `offset`, fetched by a follower.
    pub(crate) async fn serve(
        &self,
        id: u64,
        offset: u64,
    ) -> Result<impl Stream<Item = Result<Vec<u8>, SnapshotError>> + Send + 'static, SnapshotError>
    {
        snapshot::serve(self.staging.clone(), id, offset, self.chunk_size).await
    }

    /// Whether this node applied `index` within `timeout`.
    pub(crate) async fn applied(&self, index: u64, timeout: Duration) -> bool {
        let mut status = self.node.status();
        matches!(
            self.platform
                .clock()
                .timeout(timeout, status.wait_for(|s| s.applied >= index))
                .await,
            Some(Ok(_))
        )
    }

    /// Stops the node and waits until it stopped.
    pub(crate) async fn shutdown(&self) {
        self.node.shutdown();
        let run = self
            .run
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();

        if let Some(run) = run {
            let _ = tokio::task::spawn_blocking(move || run.join()).await;
        }
    }
}

impl<P: ServerPlatform> Drop for ClusterImpl<P> {
    fn drop(&mut self) {
        self.node.shutdown();
    }
}

pub(crate) async fn new<P: ServerPlatform>(
    config: &Config,
    server_db: &ServerDb<P>,
    db_files: &DbFiles<P>,
) -> ServerResult<Cluster<P>> {
    let platform = db_files.platform.clone();
    set_tls_root(platform.as_ref(), config)?;
    let peers = config
        .cluster
        .iter()
        .map(|address| format!("{}/api/v1/cluster", base_url(address)))
        .collect();
    let transport = HttpTransport::new(platform.clone(), peers, Some(config.cluster_token.clone()));
    start(config, server_db, db_files, transport, runner_runtime).await
}

fn runner_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

/// Whether the log at `path` is of agdb 0.17 or older, whose files lack the
/// leading version record `[0][8][version]` of a version 2 or newer.
fn is_legacy_log(fs: &impl Fs, path: &Path) -> ServerResult<bool> {
    let len = match fs.metadata(path) {
        Ok(metadata) => metadata.len,
        Err(e) if is_not_found(&e) => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if len == 0 {
        return Ok(false);
    }
    if len < VERSION_RECORD as u64 {
        return Ok(true);
    }

    let mut record = [0_u8; VERSION_RECORD];
    fs.open_read(path)?.read_exact_at(&mut record, 0)?;
    let [index, size, version] =
        [0, 8, 16].map(|at| u64::from_le_bytes(record[at..at + 8].try_into().unwrap_or_default()));

    Ok(index != 0 || size != 8 || version < 2)
}

/// The log of the node, a log of the previous cluster is reset.
pub(crate) fn open_log<P: ServerPlatform>(
    platform: &Arc<P>,
    config: &Config,
) -> ServerResult<AgdbLog<ClusterAction, Resource, ServerStorage<P>>> {
    let fs = platform.fs();
    let data_dir = Path::new(&config.data_dir);
    let path = data_dir.join(LOG_FILE);

    if is_legacy_log(fs, &path)? {
        remove_any(fs, &path)?;
        remove_any(fs, &data_dir.join(format!(".{LOG_FILE}")))?;
    }

    let path = path.to_string_lossy();
    let db = ServerStorage::with_platform(platform.clone(), &path)
        .and_then(DbImpl::with_data)
        .map_err(|e| ServerError::from(e).opening(&path))?;
    db.set_storage_config(server_storage(config));
    AgdbLog::new(db).map_err(|e| ServerError::from(format!("cluster log: {e:?}")).opening(&path))
}

pub(crate) async fn start<P: ServerPlatform, X: Transport<ClusterAction, Resource>>(
    config: &Config,
    server_db: &ServerDb<P>,
    db_files: &DbFiles<P>,
    transport: X,
    runtime: fn() -> std::io::Result<tokio::runtime::Runtime>,
) -> ServerResult<Cluster<P>> {
    let platform = db_files.platform.clone();
    let dir = Path::new(&config.data_dir).join(CLUSTER_DIR);
    let log = open_log(&platform, config)?;
    let staging = FsStaging::new(platform.clone(), dir.join(STAGING_DIR))
        .map_err(|e| ServerError::from(format!("cluster staging: {}", e.0)))?;
    let staging = Arc::new(staging);
    let cluster_config = cluster_config(config);
    let chunk_size = cluster_config.chunk_size;
    let machine = ServerMachine::new(
        server_db.clone(),
        db_files.clone(),
        tokio::runtime::Handle::current(),
    );
    let (node, run) = Node::start(Parts {
        config: cluster_config,
        clock: platform.clock().clone(),
        log: log.clone(),
        machine: Arc::new(machine),
        staging: staging.clone(),
        transport: Arc::new(transport),
        parallelism: config.cluster_max_parallel_logs as usize,
    })
    .map_err(|e| ServerError::from(format!("cluster node: {}", e.0)))?;
    let run = runtime().and_then(|runtime| {
        std::thread::Builder::new()
            .name("agcluster".to_string())
            .spawn(move || runtime.block_on(run))
    })?;

    let cluster = Arc::new(ClusterImpl {
        index: config.cluster_node_id,
        node,
        forward: Forward::new(platform.clone(), config),
        log,
        platform,
        staging,
        db_files: db_files.clone(),
        chunk_size,
        run: Mutex::new(Some(run)),
    });

    if config.cluster.is_empty() {
        let mut status = cluster.node.status();
        let _ = cluster
            .platform
            .clock()
            .timeout(
                SINGLE_NODE_ELECTION,
                status.wait_for(|s| {
                    s.leader.is_some() && s.durable >= s.last.index && s.applied >= s.last.index
                }),
            )
            .await;
    }

    Ok(cluster)
}

/// Whether the node repairs its state from the leader: installs a snapshot, has faults or the
/// leader resyncs it. Its users and tokens are behind when it repairs or has not applied its log.
pub(crate) struct Route {
    pub(crate) leader: Option<u64>,
    pub(crate) repairing: bool,
    pub(crate) behind: bool,
}

impl From<&Status<Resource>> for Route {
    fn from(status: &Status<Resource>) -> Self {
        let repairing = repairing(status);

        Route {
            leader: status.leader,
            repairing,
            behind: repairing || status.applied < status.last.index,
        }
    }
}

pub(crate) fn repairing(status: &Status<Resource>) -> bool {
    status.installing
        || status.needs_snapshot
        || !status.faults.is_empty()
        || status
            .view
            .get(status.index as usize)
            .is_some_and(|node| node.resync)
}

pub(crate) fn base_url(address: &str) -> String {
    let base = if address.starts_with("http") {
        address.to_string()
    } else {
        format!("http://{address}")
    };

    base.trim_end_matches('/').to_string()
}

pub(crate) fn cluster_error(error: ClusterError) -> ServerError {
    let unavailable = |message: &str| ServerError::new(StatusCode::SERVICE_UNAVAILABLE, message);

    match error {
        ClusterError::NotLeader {
            leader: Some(leader),
        } => unavailable(&format!(
            "this node is not the leader, the leader is node {leader}"
        )),
        ClusterError::NotLeader { leader: None } => unavailable("the cluster has no leader"),
        ClusterError::NoMajority => {
            unavailable("the leader has not heard from a majority of the cluster")
        }
        ClusterError::LeadershipLost => ServerError::new(
            ErrorCode::UnknownOutcome.into(),
            "the leadership was lost, the request may or may not have been executed",
        ),
        ClusterError::Busy => unavailable("the cluster is busy"),
        ClusterError::Stalled => unavailable("the leader cannot write its log"),
        ClusterError::HandingOver { to } => unavailable(&format!(
            "the leader is handing its leadership over to node {to}"
        )),
        ClusterError::Shutdown => unavailable("the cluster node is shutting down"),
        ClusterError::Interrupted => ServerError::new(
            ErrorCode::UnknownOutcome.into(),
            "the cluster node is shutting down, the request may or may not have been executed",
        ),
        ClusterError::ResultUnknown { index } => ServerError::new(
            ErrorCode::ResultLost.into(),
            &format!("the request was committed at index {index}, its result is lost on this node"),
        ),
        ClusterError::TooLarge => ServerError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the request is larger than a cluster append",
        ),
    }
}

#[cfg(feature = "tls")]
fn set_tls_root(platform: &impl Platform, config: &Config) -> ServerResult {
    use agplatform::Fs;
    use agplatform::Request;

    if config.tls_root.is_empty() {
        return Ok(());
    }

    let cert = platform.fs().read(&config.tls_root).map_err(|e| {
        ServerError::from(format!(
            "root certificate '{}' could not be read: {e}",
            config.tls_root
        ))
    })?;
    let certificates = agplatform::reqwest::Certificate::from_pem_bundle(&cert)
        .map_err(|e| invalid_root(config, &e))?;
    if certificates.is_empty() {
        return Err(ServerError::from(format!(
            "root certificate '{}' contains no certificates",
            config.tls_root
        )));
    }

    let request = platform.request();
    let mut client = request.client_builder().use_rustls_tls();
    for certificate in certificates {
        client = client.add_root_certificate(certificate);
    }
    request.set_client(client);
    request.client().map_err(|e| invalid_root(config, &e))?;

    Ok(())
}

#[cfg(feature = "tls")]
fn invalid_root(config: &Config, error: &dyn std::error::Error) -> ServerError {
    let mut cause = error;
    while let Some(source) = cause.source() {
        cause = source;
    }
    ServerError::from(format!(
        "root certificate '{}' is invalid: {cause}",
        config.tls_root
    ))
}

#[cfg(not(feature = "tls"))]
fn set_tls_root(_platform: &impl Platform, _config: &Config) -> ServerResult {
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::action::db_add::DbAdd;
    use crate::action::db_exec::DbExec;
    use crate::action::db_remove::DbRemove;
    use crate::action::user_add::UserAdd;
    use crate::cluster::message::Message;
    use crate::cluster::message::Reply;
    use crate::cluster::raft::StreamError;
    use crate::error_code::ErrorCode;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use crate::server_state::test_state_on;
    use crate::utilities::until;
    use agdb::QueryBuilder;
    use agdb::QueryType;
    use agdb_api::DbKind;
    use agdb_api::Queries;
    use agdb_api::config_impl::ConfigImpl;
    use agplatform::Fs;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;
    use std::future::Future;

    pub(crate) fn user_add(user: &str) -> UserAdd {
        UserAdd {
            user: user.to_string(),
            password: vec![1],
            salt: vec![2],
        }
    }

    type Clusters = Arc<tokio::sync::watch::Sender<Option<Vec<Cluster<TestPlatform>>>>>;

    #[derive(Clone)]
    struct LocalTransport(Clusters);

    impl LocalTransport {
        async fn cluster(&self, peer: u64) -> Cluster<TestPlatform> {
            self.0
                .subscribe()
                .wait_for(Option::is_some)
                .await
                .expect("the cluster is registered")
                .as_ref()
                .expect("the cluster is registered")[peer as usize]
                .clone()
        }
    }

    impl Transport<ClusterAction, Resource> for LocalTransport {
        fn send(
            &self,
            peer: u64,
            message: Message<ClusterAction, Resource>,
        ) -> impl Future<Output = Result<Reply<Resource>, StreamError>> + Send {
            let transport = self.clone();

            async move {
                let cluster = transport.cluster(peer).await;
                let stopped = StreamError::Unreachable(format!("node {peer} is stopped"));
                cluster.node.handle(message).await.ok_or(stopped)
            }
        }

        fn fetch(
            &self,
            peer: u64,
            id: u64,
            offset: u64,
            sink: tokio::sync::mpsc::Sender<Vec<u8>>,
        ) -> impl Future<Output = Result<(), StreamError>> + Send {
            let transport = self.clone();

            async move {
                let cluster = transport.cluster(peer).await;
                let frames = cluster
                    .serve(id, offset)
                    .await
                    .map_err(|e| StreamError::Unreachable(e.0))?;
                let mut frames = std::pin::pin!(frames);

                while let Some(frame) = futures::StreamExt::next(&mut frames).await {
                    let frame = frame.map_err(|e| StreamError::Unreachable(e.0))?;

                    if sink.send(frame).await.is_err() {
                        break;
                    }
                }

                Ok(())
            }
        }
    }

    pub(crate) async fn local_cluster(size: usize) -> Vec<ServerState<TestPlatform>> {
        crate::password::init(None);
        let clock = agplatform::TestClock::new();
        let transport = LocalTransport(Arc::new(tokio::sync::watch::channel(None).0));
        let addresses: Vec<String> = (0..size).map(|i| format!("http://node{i}:3000")).collect();
        let mut states = vec![];

        for index in 0..size {
            let platform = Arc::new(TestPlatform {
                clock: clock.clone(),
                ..test_platform()
            });
            let config: Config = Arc::new(ConfigImpl {
                data_dir: "/data".to_string(),
                address: addresses[index].clone(),
                cluster: addresses.clone(),
                cluster_node_id: index,
                cluster_max_parallel_logs: 4,
                ..crate::config::default_config()
            });
            let (shutdown_sender, shutdown_receiver) = tokio::sync::broadcast::channel(1);
            let server_db = crate::server_db::new(platform.clone(), &config, shutdown_receiver)
                .await
                .unwrap();
            let db_files = crate::db_files::new(platform.clone(), config.clone(), &server_db)
                .await
                .unwrap();
            let cluster = start(
                &config,
                &server_db,
                &db_files,
                transport.clone(),
                runner_runtime,
            )
            .await
            .unwrap();
            states.push(ServerState {
                db_files,
                config,
                cluster,
                server_db,
                shutdown_sender,
                platform,
            });
        }

        transport
            .0
            .send_replace(Some(states.iter().map(|s| s.cluster.clone()).collect()));
        until(async || states.iter().all(|s| s.cluster.status().leader == Some(0))).await;
        states
    }

    mod cluster_impl {
        use super::*;

        mod serve {
            use super::*;
            use crate::cluster::snapshot::Staging;

            #[tokio::test]
            async fn serve_should_propagate_missing_and_unreadable_snapshots_to_the_transport() {
                // GIVEN
                let state = test_state().await;
                let transport = LocalTransport(Arc::new(
                    tokio::sync::watch::channel(Some(vec![state.cluster.clone()])).0,
                ));
                let (sink, _frames) = tokio::sync::mpsc::channel(1);

                // WHEN
                let missing = transport.fetch(0, 7, 0, sink.clone()).await.unwrap_err();
                let path = state.cluster.staging.create(7).unwrap();
                state.platform.fs.write(&path, b"snapshot").unwrap();
                state.platform.fs.set_io_error(
                    FsOp::Read,
                    &path,
                    std::io::ErrorKind::PermissionDenied,
                );
                let unreadable = transport.fetch(0, 7, 0, sink).await.unwrap_err();
                state.platform.fs.clear_faults();
                let (sink, frames) = tokio::sync::mpsc::channel(1);
                drop(frames);
                let closed = transport.fetch(0, 7, 0, sink).await;

                // THEN
                assert!(matches!(missing, StreamError::Unreachable(_)));
                assert!(
                    matches!(unreadable, StreamError::Unreachable(message) if message.contains("simulated Read failure"))
                );
                assert!(closed.is_ok());
            }
        }

        mod exec {
            use super::*;
            use crate::action::db_backup::DbBackup;
            use crate::action::db_copy::DbCopy;
            use crate::action::save_user_token::SaveUserToken;
            use crate::db_files::FREE_SPACE_RESERVE;
            use crate::db_files::testing::leave_free;

            #[tokio::test]
            async fn exec_below_the_free_space_reserve_should_be_insufficient_storage() {
                // GIVEN
                let state = test_state().await;
                state.cluster.exec(user_add("alice")).await.unwrap();
                leave_free(&state, FREE_SPACE_RESERVE - 1);

                // WHEN
                let refused = state
                    .cluster
                    .exec(DbAdd {
                        owner: "alice".into(),
                        db: "db".into(),
                        db_type: DbKind::Mapped,
                        files: None,
                    })
                    .await
                    .err()
                    .unwrap();
                let exempt = state
                    .cluster
                    .exec(SaveUserToken {
                        user: "alice".into(),
                        new_token: "token".into(),
                        agent: String::new(),
                        session: String::new(),
                    })
                    .await;

                // THEN
                assert_eq!(refused.status, StatusCode::INSUFFICIENT_STORAGE);
                assert!(refused.is_deterministic());
                assert!(state.db_files.db_size("alice", "db").await.is_err());
                exempt.unwrap();
            }

            #[tokio::test]
            async fn exec_of_a_copy_without_room_for_the_db_should_be_insufficient_storage() {
                // GIVEN
                let state = test_state().await;
                state.cluster.exec(user_add("alice")).await.unwrap();
                state
                    .cluster
                    .exec(DbAdd {
                        owner: "alice".into(),
                        db: "db".into(),
                        db_type: DbKind::Mapped,
                        files: None,
                    })
                    .await
                    .unwrap();
                let size = state.db_files.db_size("alice", "db").await.unwrap();
                leave_free(&state, FREE_SPACE_RESERVE + size / 2);

                // WHEN
                let copy = state
                    .cluster
                    .exec(DbCopy {
                        owner: "alice".into(),
                        db: "db".into(),
                        new_owner: "alice".into(),
                        new_db: "copy".into(),
                        db_type: DbKind::Mapped,
                    })
                    .await
                    .err()
                    .unwrap();
                let exec = state
                    .cluster
                    .exec(DbExec {
                        user: "alice".into(),
                        owner: "alice".into(),
                        db: "db".into(),
                        queries: Queries(vec![
                            QueryBuilder::insert().nodes().count(1).query().into(),
                        ]),
                    })
                    .await;

                // THEN
                assert_eq!(copy.status, StatusCode::INSUFFICIENT_STORAGE);
                exec.unwrap();
            }

            #[tokio::test]
            async fn exec_of_a_backup_without_room_for_the_audit_should_be_insufficient_storage() {
                // GIVEN
                let state = test_state().await;
                state.cluster.exec(user_add("alice")).await.unwrap();
                state
                    .cluster
                    .exec(DbAdd {
                        owner: "alice".into(),
                        db: "db".into(),
                        db_type: DbKind::Mapped,
                        files: None,
                    })
                    .await
                    .unwrap();
                let audit = Path::new(&state.config.data_dir).join("alice/audit/db");
                state.platform.fs.create_dir_all(&audit).unwrap();
                state
                    .platform
                    .fs
                    .write(audit.join("2026-12-01.log"), vec![b'a'; 1 << 20])
                    .unwrap();
                let backup = || DbBackup {
                    owner: "alice".into(),
                    db: "db".into(),
                };
                let size = state.db_files.db_size("alice", "db").await.unwrap();
                leave_free(&state, FREE_SPACE_RESERVE + size + (1 << 19));

                // WHEN
                let refused = state.cluster.exec(backup()).await.err().unwrap();
                leave_free(&state, FREE_SPACE_RESERVE + size + (1 << 20));
                state.cluster.exec(backup()).await.unwrap();
                leave_free(&state, FREE_SPACE_RESERVE + size);
                let synced = state.cluster.exec(backup()).await;

                // THEN
                assert_eq!(refused.status, StatusCode::INSUFFICIENT_STORAGE);
                synced.unwrap();
            }

            #[tokio::test]
            async fn exec_should_answer_with_the_index_and_result() {
                // GIVEN
                let state = test_state().await;

                // WHEN
                let first = state.cluster.exec(user_add("alice")).await.unwrap();
                let second = state.cluster.exec(user_add("bob")).await.unwrap();

                // THEN
                assert_eq!(second.0, first.0 + 1);
                assert!(state.server_db.user_id("alice").await.is_ok());
                assert!(state.server_db.user_id("bob").await.is_ok());
            }

            #[tokio::test]
            async fn exec_of_a_failing_action_should_answer_with_its_error() {
                // GIVEN
                let state = test_state().await;
                state.cluster.exec(user_add("alice")).await.unwrap();

                // WHEN
                let error = state
                    .cluster
                    .exec(UserAdd {
                        salt: vec![3],
                        ..user_add("alice")
                    })
                    .await
                    .err()
                    .unwrap();

                // THEN
                assert_eq!(error.status.as_u16(), 463);
            }

            #[tokio::test]
            async fn exec_on_three_nodes_should_apply_on_every_node() {
                // GIVEN
                let nodes = local_cluster(3).await;

                // WHEN
                let (index, _) = nodes[0].cluster.exec(user_add("alice")).await.unwrap();

                // THEN
                for node in &nodes {
                    assert!(node.cluster.applied(index, Duration::from_secs(10)).await);
                    assert!(node.server_db.user_id("alice").await.is_ok());
                }
                assert_eq!(nodes[1].cluster.status().leader, Some(0));
            }

            fn db_add() -> DbAdd {
                DbAdd {
                    owner: "admin".to_string(),
                    db: "db".to_string(),
                    db_type: DbKind::Mapped,
                    files: None,
                }
            }

            fn db_exec(query: impl Into<QueryType>) -> DbExec {
                DbExec {
                    user: "admin".to_string(),
                    owner: "admin".to_string(),
                    db: "db".to_string(),
                    queries: Queries(vec![query.into()]),
                }
            }

            fn insert() -> DbExec {
                db_exec(QueryBuilder::insert().nodes().count(1).query())
            }

            #[tokio::test]
            async fn exec_waiting_for_a_committed_action_should_time_out_without_cancelling_it() {
                // GIVEN
                let state = test_state().await;
                let pool_guard = state
                    .db_files
                    .acquire(crate::db_files::write_all(&[crate::db_files::DbName::new(
                        "admin", "db",
                    )]))
                    .await;
                let index = state.cluster.status().commit + 1;
                let cluster = state.cluster.clone();
                let proposal = tokio::spawn(async move { cluster.exec(db_add()).await });
                until(async || state.cluster.status().commit >= index).await;

                // WHEN
                state.platform.clock.advance(EXEC_TIMEOUT);
                let error = proposal.await.unwrap().err().unwrap();
                drop(pool_guard);

                // THEN
                assert_eq!(error.status, StatusCode::from_u16(520).unwrap());
                assert_eq!(
                    error.description,
                    "the request did not finish in time, it may or may not have been executed"
                );
                until(async || state.cluster.status().applied >= index).await;
                assert_eq!(state.server_db.db_count().await.unwrap(), 1);
            }

            async fn node_count(node: &ServerState<TestPlatform>) -> u64 {
                node.db_files
                    .exec(
                        "admin",
                        "db",
                        Queries(vec![QueryBuilder::select().node_count().query().into()]),
                    )
                    .await
                    .unwrap()[0]
                    .result
            }

            async fn settle(nodes: &[ServerState<TestPlatform>], index: u64) {
                until(async || {
                    nodes[0].platform.clock.advance(Duration::from_millis(10));
                    nodes.iter().all(|n| {
                        let status = n.cluster.status();
                        status.applied >= index && !repairing(&status)
                    })
                })
                .await;
            }

            #[tokio::test]
            async fn exec_under_load_should_resync_the_faulted_db_of_a_follower() {
                // GIVEN
                let nodes = local_cluster(3).await;
                nodes[0].cluster.exec(db_add()).await.unwrap();
                nodes[1].platform.fs.set_io_error(
                    FsOp::Write,
                    "/data/admin",
                    std::io::ErrorKind::Other,
                );

                // WHEN
                for _ in 0..10 {
                    nodes[0].cluster.exec(insert()).await.unwrap();
                }
                until(async || !nodes[1].cluster.status().faults.is_empty()).await;
                nodes[1].platform.fs.clear_faults();
                let (index, _) = nodes[0].cluster.exec(insert()).await.unwrap();
                settle(&nodes, index).await;

                // THEN
                for node in &nodes {
                    assert_eq!(node_count(node).await, 11);
                }
                assert_eq!(nodes[1].cluster.status().leader, Some(0));
            }

            #[tokio::test]
            async fn exec_of_a_db_add_over_files_unlike_the_leaders_should_resync_them() {
                // GIVEN
                let nodes = local_cluster(3).await;
                nodes[0].cluster.exec(db_add()).await.unwrap();
                nodes[0].cluster.exec(insert()).await.unwrap();
                let other = DbAdd {
                    db: "other".to_string(),
                    ..db_add()
                };
                nodes[0].cluster.exec(other).await.unwrap();
                let three = DbExec {
                    db: "other".to_string(),
                    ..db_exec(QueryBuilder::insert().nodes().count(3).query())
                };
                nodes[0].cluster.exec(three).await.unwrap();
                let mut removed = 0;
                for db in ["db", "other"] {
                    let remove = DbRemove {
                        owner: "admin".to_string(),
                        db: db.to_string(),
                    };
                    removed = nodes[0].cluster.exec(remove).await.unwrap().0;
                }
                settle(&nodes, removed).await;
                let fs = &nodes[1].platform.fs;
                fs.copy("/data/admin/other", "/data/admin/db").unwrap();
                fs.copy("/data/admin/.other", "/data/admin/.db").unwrap();
                let add = DbAdd::new(
                    "admin".to_string(),
                    "db".to_string(),
                    DbKind::Mapped,
                    &nodes[0].db_files,
                )
                .await
                .unwrap();

                // WHEN
                let (index, _) = nodes[0].cluster.exec(add).await.unwrap();
                settle(&nodes, index).await;

                // THEN
                for node in &nodes {
                    assert_eq!(node_count(node).await, 1);
                }
                assert_eq!(nodes[1].cluster.status().leader, Some(0));
            }

            #[tokio::test]
            async fn exec_after_a_restart_should_not_apply_the_replayed_entries_again() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let config: Config = Arc::new(ConfigImpl {
                    data_dir: "/data".to_string(),
                    ..crate::config::default_config()
                });
                let state = test_state_on(platform.clone(), config.clone()).await;
                state.cluster.exec(db_add()).await.unwrap();
                for _ in 0..3 {
                    state.cluster.exec(insert()).await.unwrap();
                }
                state.cluster.shutdown().await;
                state.shutdown_sender.send(()).unwrap();
                drop(state);
                until(async || platform.clock.sleepers() == 0).await;
                tokio::task::yield_now().await;

                // WHEN
                let reopened = test_state_on(platform, config).await;
                let replayed = node_count(&reopened).await;
                reopened.cluster.exec(insert()).await.unwrap();

                // THEN
                assert_eq!(replayed, 3);
                assert_eq!(node_count(&reopened).await, 4);
            }

            #[tokio::test]
            async fn exec_on_a_faulted_leader_should_abandon_it_and_resync_the_followers() {
                // GIVEN
                let nodes = local_cluster(3).await;
                nodes[0].cluster.exec(db_add()).await.unwrap();
                nodes[0].platform.fs.set_io_error(
                    FsOp::Write,
                    "/data/admin",
                    std::io::ErrorKind::Other,
                );

                // WHEN
                let error = nodes[0].cluster.exec(insert()).await.err().unwrap();
                nodes[0].platform.fs.clear_faults();
                let (index, _) = nodes[0].cluster.exec(insert()).await.unwrap();
                settle(&nodes, index).await;

                // THEN
                assert_eq!(error.status, StatusCode::from_u16(520).unwrap());
                assert!(
                    error
                        .description
                        .ends_with("it may still take effect when replayed")
                );
                assert_eq!(nodes[1].cluster.status().leader, Some(0));
                for node in &nodes {
                    assert_eq!(node_count(node).await, 1);
                }
            }

            #[tokio::test]
            async fn exec_on_a_leader_whose_disk_stays_dead_should_fail_every_write_at_once() {
                // GIVEN
                let nodes = local_cluster(3).await;
                nodes[0].cluster.exec(db_add()).await.unwrap();
                nodes[0].platform.fs.set_io_error(
                    FsOp::Write,
                    "/data/admin",
                    std::io::ErrorKind::Other,
                );

                // WHEN
                let first = nodes[0].cluster.exec(insert()).await.err().unwrap();
                let second = nodes[0].cluster.exec(insert()).await.err().unwrap();

                // THEN
                nodes[0].platform.fs.clear_faults();
                assert_eq!(first.status, StatusCode::from_u16(520).unwrap());
                assert_eq!(second.status, StatusCode::from_u16(520).unwrap());
                assert_eq!(nodes[1].cluster.status().leader, Some(0));
            }

            #[tokio::test]
            async fn exec_of_a_failing_query_should_fail_alike_on_every_node() {
                // GIVEN
                let nodes = local_cluster(3).await;
                nodes[0].cluster.exec(db_add()).await.unwrap();

                // WHEN
                let error = nodes[0]
                    .cluster
                    .exec(db_exec(QueryBuilder::select().ids("missing").query()))
                    .await
                    .err()
                    .unwrap();
                let (index, _) = nodes[0].cluster.exec(insert()).await.unwrap();
                settle(&nodes, index).await;

                // THEN
                assert_eq!(error.status.as_u16(), 470);
                for node in &nodes {
                    assert!(node.cluster.status().faults.is_empty());
                    assert_eq!(node_count(node).await, 1);
                }
                assert!(
                    nodes[0]
                        .cluster
                        .status()
                        .peers
                        .iter()
                        .all(|p| p.faults.is_empty() && p.resync.is_none())
                );
            }

            #[tokio::test]
            async fn exec_on_a_follower_should_fail_as_not_the_leader() {
                // GIVEN
                let nodes = local_cluster(3).await;
                nodes[0].cluster.exec(user_add("alice")).await.unwrap();

                // WHEN
                let error = nodes[1].cluster.exec(user_add("bob")).await.err().unwrap();

                // THEN
                assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(
                    error.description,
                    "this node is not the leader, the leader is node 0"
                );
            }
        }

        mod shutdown {
            use super::*;

            #[tokio::test]
            async fn shutdown_should_fail_the_proposals_and_allow_a_reopen() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let config: Config = Arc::new(ConfigImpl {
                    data_dir: "/data".to_string(),
                    ..crate::config::default_config()
                });
                let state = test_state_on(platform.clone(), config.clone()).await;
                let (index, _) = state.cluster.exec(user_add("alice")).await.unwrap();

                // WHEN
                state.cluster.shutdown().await;
                let stopped = state.cluster.exec(user_add("bob")).await.err().unwrap();
                state.shutdown_sender.send(()).unwrap();
                drop(state);
                until(async || platform.clock.sleepers() == 0).await;
                tokio::task::yield_now().await;
                let reopened = test_state_on(platform, config).await;
                let (next, _) = reopened.cluster.exec(user_add("bob")).await.unwrap();

                // THEN
                assert_eq!(stopped.status, StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(stopped.description, "the cluster node is shutting down");
                assert!(next > index);
                assert!(reopened.server_db.user_id("alice").await.is_ok());
                assert!(reopened.server_db.user_id("bob").await.is_ok());
            }

            #[tokio::test]
            async fn shutdown_twice_should_return_at_once() {
                // GIVEN
                let state = test_state().await;
                state.cluster.shutdown().await;

                // WHEN
                state.cluster.shutdown().await;

                // THEN
                assert!(state.cluster.exec(user_add("bob")).await.is_err());
            }
        }
    }

    mod start {
        use super::*;

        #[tokio::test]
        async fn start_without_a_runner_runtime_should_fail_and_allow_a_retry() {
            // GIVEN
            crate::password::init(None);
            let platform = Arc::new(test_platform());
            let config = Arc::new(ConfigImpl {
                data_dir: "/data".into(),
                ..crate::config::default_config()
            });
            let (_shutdown, receiver) = tokio::sync::broadcast::channel(1);
            let server_db = crate::server_db::new(platform.clone(), &config, receiver)
                .await
                .unwrap();
            let db_files = crate::db_files::new(platform.clone(), config.clone(), &server_db)
                .await
                .unwrap();

            // WHEN
            let transport = HttpTransport::new(platform, vec![], None);
            let result = start(&config, &server_db, &db_files, transport, || {
                Err(std::io::Error::other("runner runtime unavailable"))
            })
            .await;

            // THEN
            let error = result.err().unwrap();
            assert!(error.description.contains("runner runtime unavailable"));
            let cluster = new(&config, &server_db, &db_files).await.unwrap();
            cluster.shutdown().await;
        }
    }

    mod new {
        use super::*;

        async fn started(platform: Arc<TestPlatform>, config: ConfigImpl) -> ServerResult {
            crate::password::init(None);
            let config: Config = Arc::new(ConfigImpl {
                data_dir: "/data".to_string(),
                ..config
            });
            let (_sender, receiver) = tokio::sync::broadcast::channel(1);
            let server_db = crate::server_db::new(platform.clone(), &config, receiver)
                .await
                .unwrap();
            let db_files = crate::db_files::new(platform, config.clone(), &server_db)
                .await
                .unwrap();
            new(&config, &server_db, &db_files).await.map(|_| ())
        }

        #[cfg(feature = "tls")]
        #[tokio::test]
        async fn new_with_an_unreadable_tls_root_should_fail() {
            // GIVEN
            let config = ConfigImpl {
                tls_root: "/missing.pem".to_string(),
                ..crate::config::default_config()
            };

            // WHEN
            let error = started(Arc::new(test_platform()), config)
                .await
                .err()
                .unwrap();

            // THEN
            assert!(
                error
                    .description
                    .starts_with("root certificate '/missing.pem' could not be read"),
                "{}",
                error.description
            );
        }

        #[tokio::test]
        async fn new_with_a_failing_staging_dir_should_fail() {
            // GIVEN
            let platform = Arc::new(test_platform());
            platform.fs.set_io_errors(
                FsOp::ReadDir,
                "/data/.agcluster/staging",
                [Some(std::io::ErrorKind::Other)],
            );

            // WHEN
            let error = started(platform, crate::config::default_config())
                .await
                .err()
                .unwrap();

            // THEN
            assert!(
                error.description.starts_with("cluster staging: "),
                "{}",
                error.description
            );
        }

        #[tokio::test]
        async fn new_with_a_failed_log_path_operation_should_report_the_storage_error() {
            for (operation, path) in [
                (FsOp::Remove, "/data/agdb_server.log"),
                (FsOp::Remove, "/data/.agdb_server.log"),
                (FsOp::Open, "/data/agdb_server.log"),
                (FsOp::Read, "/data/agdb_server.log"),
            ] {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.fs.create_dir_all("/data").unwrap();
                platform
                    .fs
                    .write("/data/agdb_server.log", words(&[0, 8, 1]))
                    .unwrap();
                platform
                    .fs
                    .write("/data/.agdb_server.log", b"old log journal")
                    .unwrap();
                platform
                    .fs
                    .set_io_error(operation, path, std::io::ErrorKind::PermissionDenied);

                // WHEN
                let error = started(platform.clone(), crate::config::default_config())
                    .await
                    .unwrap_err();

                // THEN
                assert!(!error.is_deterministic(), "{error:?}");
                assert!(
                    error.description.contains(path.rsplit('/').next().unwrap()),
                    "{error:?}"
                );
            }
        }

        #[tokio::test]
        async fn new_with_a_current_log_that_cannot_be_opened_should_report_the_storage_error() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let file = format!("/data/{LOG_FILE}");
            platform.fs.create_dir_all("/data").unwrap();
            platform.fs.write(&file, words(&[0, 8, 2])).unwrap();
            platform.fs.set_io_errors(
                FsOp::Open,
                &file,
                [None, Some(std::io::ErrorKind::PermissionDenied)],
            );

            // WHEN
            let error = started(platform.clone(), crate::config::default_config())
                .await
                .unwrap_err();

            // THEN
            assert!(
                error.description.contains("simulated Open failure"),
                "{error:?}"
            );
            platform.fs.clear_faults();
            assert_eq!(platform.fs.read(&file).unwrap(), words(&[0, 8, 2]));
        }

        #[tokio::test]
        async fn new_with_a_pre_release_log_should_report_the_storage_error() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let file = format!("/data/{LOG_FILE}");
            platform.fs.create_dir_all("/data").unwrap();
            platform.fs.write(&file, words(&[0, 8, 2])).unwrap();

            // WHEN
            let error = started(platform.clone(), crate::config::default_config())
                .await
                .unwrap_err();

            // THEN
            assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
            assert!(error.description.contains("pre-release"), "{error:?}");
            assert_eq!(platform.fs.read(&file).unwrap(), words(&[0, 8, 2]));
        }

        #[tokio::test]
        async fn new_with_an_unwritable_log_should_report_the_log_error() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let file = format!("/data/{LOG_FILE}");
            platform.fs.create_dir_all("/data").unwrap();
            {
                let db = DbImpl::with_data(
                    ServerStorage::with_platform(platform.clone(), &file).unwrap(),
                )
                .unwrap();
                assert_eq!(
                    db.exec(QueryBuilder::select().node_count().query())
                        .unwrap()
                        .result,
                    0
                );
            }
            platform.fs.set_io_error(
                FsOp::Write,
                format!("/data/.{LOG_FILE}"),
                std::io::ErrorKind::StorageFull,
            );

            // WHEN
            let error = started(platform.clone(), crate::config::default_config())
                .await
                .unwrap_err();
            platform.fs.clear_faults();

            // THEN
            assert!(
                error
                    .description
                    .replace('\\', "/")
                    .starts_with(&format!("/data/{LOG_FILE} cannot be opened: cluster log: ")),
                "{error:?}"
            );
            assert!(!error.is_deterministic());
        }

        #[tokio::test]
        async fn new_with_an_invalid_cluster_config_should_fail() {
            // GIVEN
            let config = ConfigImpl {
                cluster_rpc_timeout_ms: 0,
                ..crate::config::default_config()
            };

            // WHEN
            let error = started(Arc::new(test_platform()), config)
                .await
                .err()
                .unwrap();

            // THEN
            assert_eq!(
                error.description,
                "cluster node: rpc_timeout must be greater than 0"
            );
        }

        #[tokio::test]
        async fn new_should_reset_a_legacy_log() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let config: Config = Arc::new(ConfigImpl {
                data_dir: "/data".to_string(),
                ..crate::config::default_config()
            });
            platform.fs.create_dir_all("/data").unwrap();
            platform
                .fs
                .write("/data/agdb_server.log", words(&[0, 8, 1, 1, 8, 0]))
                .unwrap();
            platform.fs.write("/data/.agdb_server.log", b"old").unwrap();

            // WHEN
            let state = test_state_on(platform.clone(), config).await;
            let added = state.cluster.exec(user_add("alice")).await;
            state.cluster.shutdown().await;
            state.shutdown_sender.send(()).unwrap();
            drop(state);
            until(async || platform.clock.sleepers() == 0).await;
            tokio::task::yield_now().await;

            // THEN
            assert!(added.is_ok());
            assert!(platform.fs.exists("/data/agdb_server.log").unwrap());
            assert!(!is_legacy_log(platform.fs(), Path::new("/data/agdb_server.log")).unwrap());
        }

        #[tokio::test]
        async fn new_should_keep_the_log_of_the_cluster() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let config: Config = Arc::new(ConfigImpl {
                data_dir: "/data".to_string(),
                ..crate::config::default_config()
            });
            let state = test_state_on(platform.clone(), config.clone()).await;
            let (index, _) = state.cluster.exec(user_add("alice")).await.unwrap();
            state.cluster.shutdown().await;
            state.shutdown_sender.send(()).unwrap();
            drop(state);
            until(async || platform.clock.sleepers() == 0).await;
            tokio::task::yield_now().await;

            // WHEN
            let reopened = test_state_on(platform.clone(), config).await;

            // THEN
            assert!(reopened.cluster.status().last.index > index);
            assert!(platform.fs.exists("/data/agdb_server.log").unwrap());
        }
    }

    fn words(words: &[u64]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    #[cfg(feature = "tls")]
    mod set_tls_root {
        use super::*;

        #[test]
        fn set_tls_root_should_reject_a_malformed_certificate_and_accept_a_valid_one() {
            // GIVEN
            let platform = test_platform();
            let config = Arc::new(ConfigImpl {
                tls_root: "/root.pem".into(),
                ..crate::config::default_config()
            });
            for (certificate, expected) in [
                (
                    b"not a certificate".as_slice(),
                    "root certificate '/root.pem' contains no certificates",
                ),
                (
                    b"-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n",
                    "root certificate '/root.pem' is invalid: invalid certificate encoding",
                ),
                (
                    b"-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n",
                    "root certificate '/root.pem' is invalid: invalid peer certificate: BadEncoding",
                ),
            ] {
                platform.fs.write(&config.tls_root, certificate).unwrap();

                // WHEN
                let result = set_tls_root(&platform, &config);

                // THEN
                assert_eq!(result.unwrap_err().description, expected);
            }
            platform
                .fs
                .write(
                    &config.tls_root,
                    include_bytes!("../tests/test_root_ca.pem"),
                )
                .unwrap();
            assert!(set_tls_root(&platform, &config).is_ok());
        }
    }

    mod is_legacy_log {
        use super::*;

        const LOG: &str = "/data/agdb_server.log";

        #[test]
        fn is_legacy_log_should_tell_the_logs_of_agdb_0_17_and_older_matrix() {
            let cases: [(&str, Option<Vec<u8>>, bool); 5] = [
                ("missing", None, false),
                ("empty", Some(Vec::new()), false),
                ("shorter than a record", Some(b"old".to_vec()), true),
                ("storage version 1", Some(words(&[0, 8, 1, 1, 8, 0])), true),
                ("storage version 0", Some(words(&[1, 8, 0])), true),
            ];
            for (case, content, legacy) in cases {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.fs.create_dir_all("/data").unwrap();
                if let Some(content) = content {
                    platform.fs.write(LOG, content).unwrap();
                }

                // WHEN
                let is_legacy = is_legacy_log(platform.fs(), Path::new(LOG)).unwrap();

                // THEN
                assert_eq!(is_legacy, legacy, "{case}");
            }
        }

        #[test]
        fn is_legacy_log_of_a_current_log_should_be_false() {
            // GIVEN
            let platform = Arc::new(test_platform());
            platform.fs.create_dir_all("/data").unwrap();
            let storage = ServerStorage::with_platform(platform.clone(), LOG).unwrap();
            drop(DbImpl::with_data(storage).unwrap());

            // WHEN
            let is_legacy = is_legacy_log(platform.fs(), Path::new(LOG)).unwrap();

            // THEN
            assert!(!is_legacy);
        }

        #[test]
        fn is_legacy_log_with_a_failing_operation_should_fail() {
            for operation in [FsOp::Metadata, FsOp::Open, FsOp::Read] {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.fs.create_dir_all("/data").unwrap();
                platform.fs.write(LOG, words(&[0, 8, 1])).unwrap();
                platform
                    .fs
                    .set_io_error(operation, LOG, std::io::ErrorKind::PermissionDenied);

                // WHEN
                let result = is_legacy_log(platform.fs(), Path::new(LOG));

                // THEN
                assert!(result.is_err(), "{operation:?}");
            }
        }
    }

    mod route {
        use super::*;
        use crate::cluster::message::NodeView;

        #[tokio::test]
        async fn route_of_a_follower_the_leader_resyncs_should_be_repairing_and_behind() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let mut status = nodes[1].cluster.status();
            status.applied = status.last.index;
            let resyncing = NodeView {
                resync: true,
                ..NodeView::default()
            };

            // WHEN
            let healthy = Route::from(&status);
            status.view = vec![NodeView::default(), NodeView::default(), resyncing];
            let peer_resyncs = Route::from(&status);
            status.view = vec![NodeView::default(), resyncing, NodeView::default()];
            let resyncs = Route::from(&status);

            // THEN
            assert_eq!((healthy.repairing, healthy.behind), (false, false));
            assert_eq!(
                (peer_resyncs.repairing, peer_resyncs.behind),
                (false, false)
            );
            assert_eq!((resyncs.repairing, resyncs.behind), (true, true));
        }
    }

    mod base_url {
        use super::*;

        #[test]
        fn base_url_should_add_the_scheme_and_trim_the_slash() {
            assert_eq!(base_url("a:1/"), "http://a:1");
            assert_eq!(base_url("https://a:1/p/"), "https://a:1/p");
        }
    }

    mod cluster_error {
        use super::*;

        #[test]
        fn cluster_error_should_map_every_error_to_a_known_status() {
            // GIVEN
            let errors = [
                (
                    ClusterError::NotLeader { leader: Some(2) },
                    503,
                    "this node is not the leader, the leader is node 2",
                ),
                (
                    ClusterError::NotLeader { leader: None },
                    503,
                    "the cluster has no leader",
                ),
                (
                    ClusterError::NoMajority,
                    503,
                    "the leader has not heard from a majority of the cluster",
                ),
                (
                    ClusterError::LeadershipLost,
                    520,
                    "the leadership was lost, the request may or may not have been executed",
                ),
                (ClusterError::Busy, 503, "the cluster is busy"),
                (
                    ClusterError::Stalled,
                    503,
                    "the leader cannot write its log",
                ),
                (
                    ClusterError::HandingOver { to: 1 },
                    503,
                    "the leader is handing its leadership over to node 1",
                ),
                (
                    ClusterError::Shutdown,
                    503,
                    "the cluster node is shutting down",
                ),
                (
                    ClusterError::Interrupted,
                    520,
                    "the cluster node is shutting down, the request may or may not have been executed",
                ),
                (
                    ClusterError::ResultUnknown { index: 7 },
                    521,
                    "the request was committed at index 7, its result is lost on this node",
                ),
                (
                    ClusterError::TooLarge,
                    413,
                    "the request is larger than a cluster append",
                ),
            ];

            for (error, status, description) in errors {
                // WHEN
                let mapped = super::super::cluster_error(error);

                // THEN
                assert_eq!(
                    (mapped.status.as_u16(), mapped.description.as_str()),
                    (status, description)
                );
            }
        }
    }
}
