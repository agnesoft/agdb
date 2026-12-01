use crate::action::Access;
use crate::action::Action;
use crate::action::ClusterAction;
use crate::action::ClusterActionResult;
use crate::action::Resource;
use crate::action::ResyncTarget;
use crate::cluster_log::CLUSTER_LOG_FILE;
use crate::cluster_log::ClusterLog;
use crate::config::Config;
use crate::db_pool::DbPool;
use crate::raft;
use crate::raft::Log;
use crate::raft::Request;
use crate::raft::Response;
use crate::raft::Storage;
use crate::resync::RESYNC_SERVER_DB_NAME;
use crate::resync::RESYNC_SERVER_DB_OWNER;
use crate::server_db::SERVER_DB_FILE;
use crate::server_db::ServerDb;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::server_error::storage_error;
use crate::server_state::ServerPlatform;
use crate::wire;
use agdb::StableHash;
use agplatform::Clock;
#[cfg(feature = "tls")]
use agplatform::Fs;
use agplatform::Platform;
use agplatform::PlatformImpl;
use agplatform::Request as _;
use agplatform::RequestOutput;
use agplatform::TransportError;
use agplatform::TransportErrorKind;
use agplatform::interceptor::Sink;
use axum::body::Body;
use axum::extract::Request as AxumRequest;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response as AxumResponse;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::RwLock as StdRwLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;
use tokio::signal;
use tokio::sync::RwLock;
use tokio::sync::broadcast;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot::Sender;
use tokio::sync::watch;

pub(crate) type Cluster<P = PlatformImpl> = Arc<ClusterImpl<P>>;

type ClusterNode<P> = Arc<ClusterNodeImpl<P>>;
type ResultNotifier = Sender<ServerResult<(u64, ClusterActionResult)>>;
type ClusterResponseReceiver = UnboundedReceiver<(Request<ClusterAction>, Response)>;
pub(crate) type Raft<P> =
    raft::Cluster<ClusterAction, ResultNotifier, ClusterStorage<P>, <P as Platform>::Clock>;

const FORWARD_CONNECT_ATTEMPTS: u32 = 3;
const FORWARD_CONNECT_BACKOFF: Duration = Duration::from_millis(200);
const CLUSTER_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct ClusterNodeImpl<P: ServerPlatform = PlatformImpl> {
    platform: Arc<P>,
    client: agplatform::reqwest::Client,
    url: String,
    base_url: String,
    base_path: String,
    token: Option<String>,
    requests_sender: UnboundedSender<Request<ClusterAction>>,
    requests_receiver: RwLock<UnboundedReceiver<Request<ClusterAction>>>,
    responses: UnboundedSender<(Request<ClusterAction>, Response)>,
    peer: Mutex<PeerState>,
    // Set when the node rejected the binary protocol (an older version) and
    // cleared once it was unreachable, i.e. probably restarted or upgraded.
    json_only: AtomicBool,
}

type ForwardChunks = tokio::sync::mpsc::Receiver<std::io::Result<bytes::Bytes>>;

const FORWARD_CHUNKS: usize = 16;

struct ForwardSink {
    head: Option<Sender<agplatform::Result<(u16, HeaderMap)>>>,
    body: tokio::sync::mpsc::Sender<std::io::Result<bytes::Bytes>>,
}

impl Sink<agplatform::HttpRequest> for ForwardSink {
    fn head<'a>(
        &'a mut self,
        head: &'a RequestOutput,
    ) -> agplatform::BoxFuture<'a, agplatform::Result> {
        if let Some(sender) = self.head.take() {
            let _ = sender.send(Ok((head.status, head.headers.clone())));
        }

        Box::pin(std::future::ready(Ok(())))
    }

    fn write<'a>(
        &'a mut self,
        (): (),
        data: &'a [u8],
    ) -> agplatform::BoxFuture<'a, agplatform::Result> {
        Box::pin(async move {
            self.body
                .send(Ok(bytes::Bytes::copy_from_slice(data)))
                .await
                .map_err(|_| agplatform::Error::other("forwarded response dropped"))
        })
    }
}

enum SendError {
    Status(u16, String),
    Transport(agplatform::Error),
    Decode(ServerError),
}

#[derive(Clone, Copy, Default)]
pub(crate) struct PeerState {
    pub(crate) last_response: Option<Instant>,
    pub(crate) executed_index: u64,
    pub(crate) resync: bool,
}

pub(crate) struct ClusterImpl<P: ServerPlatform = PlatformImpl> {
    pub(crate) index: usize,
    pub(crate) nodes: Vec<ClusterNode<P>>,
    pub(crate) raft: Arc<Mutex<Raft<P>>>,
    pub(crate) storage: ClusterStorage<P>,
    pub(crate) responses: Option<RwLock<ClusterResponseReceiver>>,
    pub(crate) resync: Arc<AtomicBool>,
    pub(crate) snapshot_in_flight: Arc<AtomicUsize>,
    pub(crate) poisoned: Arc<AtomicBool>,
    pub(crate) resync_in_progress: Arc<Mutex<std::collections::HashSet<(String, String)>>>,
    pub(crate) executed: watch::Receiver<Executed>,
    pub(crate) platform: Arc<P>,
    pub(crate) client: agplatform::reqwest::Client,
    writer: UnboundedSender<WriteJob>,
    append_gate: tokio::sync::Mutex<()>,
}

impl<P: ServerPlatform> ClusterImpl<P> {
    // WHY: held only for in-memory steps, a std guard cannot be held across an await of a spawned task.
    pub(crate) fn raft(&self) -> std::sync::MutexGuard<'_, Raft<P>> {
        self.raft.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) async fn request(&self, request: &Request<ClusterAction>) -> Response {
        // WHY: an append is validated against the stored log, the one before it must be stored first.
        let _gate = if request.is_append() {
            Some(self.append_gate.lock().await)
        } else {
            None
        };

        loop {
            let (reply, sent) = {
                let mut raft = self.raft();
                let step = raft.request(request);
                let awaited = step.writes.iter().any(raft::Write::awaited);
                (
                    step.reply,
                    (self.send_writes(step.writes, awaited), awaited),
                )
            };
            let failure = match sent {
                (Ok(Some(receiver)), _) => {
                    receiver.await.unwrap_or_else(|_| Some(writer_stopped()))
                }
                (Ok(None), _) => None,
                (Err(e), awaited) => awaited.then_some(e),
            };

            match (reply, failure) {
                (_, Some(e)) => return Response::commit_error(request, e),
                (Some(reply), None) => return reply,
                (None, None) => {}
            }
        }
    }

    pub(crate) async fn write(&self, writes: Vec<raft::Write<ClusterAction>>) -> ServerResult<()> {
        {
            // WHY: sent under the raft lock like the writes of the state machine, so the order is kept.
            let _raft = self.raft();
            self.send_writes(writes, false)?;
        }
        self.flush().await
    }

    pub(crate) async fn hold_writer(&self) -> ServerResult<WriterHold> {
        let (resume, hold) = std::sync::mpsc::channel();
        let (release, held) = tokio::sync::oneshot::channel();
        {
            let _raft = self.raft();
            self.writer
                .send(WriteJob {
                    writes: vec![],
                    release: Some(release),
                    hold: Some(hold),
                })
                .map_err(|_| writer_stopped())?;
        }
        held.await.map_err(|_| writer_stopped())?;
        Ok(WriterHold { _resume: resume })
    }

    pub(crate) async fn flush(&self) -> ServerResult<()> {
        match self.send_writes(vec![], true)? {
            Some(receiver) => receiver
                .await
                .map_err(|_| writer_stopped())?
                .map_or(Ok(()), Err),
            None => Ok(()),
        }
    }

    // WHY: sent under the raft lock, the writer runs the writes in the order the state machine made them.
    fn send_writes(
        &self,
        writes: Vec<raft::Write<ClusterAction>>,
        awaited: bool,
    ) -> ServerResult<Option<tokio::sync::oneshot::Receiver<Option<ServerError>>>> {
        if writes.is_empty() && !awaited {
            return Ok(None);
        }

        let (release, receiver) = if awaited {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            (Some(sender), Some(receiver))
        } else {
            (None, None)
        };

        if self
            .writer
            .send(WriteJob {
                writes,
                release,
                hold: None,
            })
            .is_err()
        {
            crate::error!("[{}] The cluster log writer stopped", self.index);
            return Err(writer_stopped());
        }

        Ok(receiver)
    }

    pub(crate) async fn exec<T: Action + Into<ClusterAction>>(
        &self,
        action: T,
    ) -> ServerResult<(u64, ClusterActionResult)> {
        let (sender, receiver) =
            tokio::sync::oneshot::channel::<ServerResult<(u64, ClusterActionResult)>>();
        {
            let mut raft = self.raft();
            raft.append(action.into(), Some(sender))?;
            self.send_writes(raft.take_writes(), false)?;
        }
        receiver.await?
    }
}

impl<P: ServerPlatform> ClusterNodeImpl<P> {
    fn new(
        platform: Arc<P>,
        address: &str,
        token: &str,
        responses: UnboundedSender<(Request<ClusterAction>, Response)>,
        config: &Config,
        client: agplatform::reqwest::Client,
    ) -> ServerResult<Self> {
        let base = if address.starts_with("http") || address.starts_with("https") {
            address.to_string()
        } else {
            format!("http://{address}")
        };

        let (requests_sender, requests_receiver) = tokio::sync::mpsc::unbounded_channel();
        let base_url = base.trim_end_matches("/").to_string();

        Ok(Self {
            platform,
            client,
            url: format!("{base_url}/api/v1/cluster"),
            base_url,
            base_path: config.basepath.clone(),
            token: Some(token.to_string()),
            requests_sender,
            requests_receiver: RwLock::new(requests_receiver),
            responses,
            peer: Mutex::new(PeerState::default()),
            json_only: AtomicBool::new(false),
        })
    }

    pub(crate) fn peer_state(&self) -> PeerState {
        *self.peer.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn record_peer_state(&self, response: &Response, now: Instant) {
        *self.peer.lock().unwrap_or_else(|e| e.into_inner()) = PeerState {
            last_response: Some(now),
            executed_index: response.executed_index,
            resync: response.result == raft::ResponseType::Resyncing,
        };
    }

    pub(crate) fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Returns a reference to the node's shared reqwest client,
    /// avoiding per-call TLS/connection-pool setup costs.
    pub(crate) fn http_client(&self) -> &agplatform::reqwest::Client {
        &self.client
    }

    fn error_response(status: StatusCode, message: &str) -> AxumResponse {
        AxumResponse::builder()
            .status(status)
            .body(message.to_owned().into())
            .expect("error response")
    }

    fn bad_request(message: &str) -> AxumResponse {
        Self::error_response(StatusCode::BAD_REQUEST, message)
    }

    /// Failures to reach the leader are reported as `503` when the request was never sent
    /// (safe to retry) and `502` when it may have been (outcome unknown).
    #[allow(clippy::result_large_err)]
    pub(crate) async fn forward(
        &self,
        axum_request: AxumRequest,
        local_index: usize,
        body_limit: usize,
    ) -> Result<AxumResponse, AxumResponse> {
        let (parts, body) = axum_request.into_parts();
        let path_query = parts.uri.path_and_query().ok_or(Self::bad_request(""))?;
        let path_str = path_query.as_str();
        let stripped_path = path_str.strip_prefix(&self.base_path).unwrap_or(path_str);
        let url = format!("{}{stripped_path}", self.base_url);
        let mut headers = HeaderMap::new();

        headers.insert("forwarded-by", local_index.into());

        if let Some(auth_header) = parts.headers.get("authorization") {
            headers.insert("authorization", auth_header.clone());
        }

        if let Some(content_type) = parts.headers.get("content-type") {
            headers.insert("content-type", content_type.clone());
        }

        if let Some(user_agent) = parts.headers.get("user-agent") {
            headers.insert("user-agent", user_agent.clone());
        }

        let body = axum::body::to_bytes(body, body_limit).await.map_err(|e| {
            let too_large =
                std::iter::successors(Some(&e as &dyn std::error::Error), |e| e.source())
                    .any(|e| e.is::<http_body_util::LengthLimitError>());
            let status = if too_large {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            Self::error_response(status, &format!("failed to read request body: {e}"))
        })?;
        let mut attempt = 1;

        let (status, mut response_headers, response_body) = loop {
            let builder = self
                .client
                .request(parts.method.clone(), &url)
                .headers(headers.clone())
                .body(body.clone());

            match self.send_streamed(builder).await {
                Ok((status, headers, chunks)) => {
                    let stream = futures::stream::unfold(chunks, |mut chunks| async move {
                        chunks.recv().await.map(|chunk| (chunk, chunks))
                    });
                    break (status, headers, Body::from_stream(stream));
                }
                Err(e) => {
                    if let Some(output) = e.request_output() {
                        break (
                            output.status,
                            output.headers.clone(),
                            Body::from(output.body.clone()),
                        );
                    }

                    let connect = e
                        .source_as::<TransportError>()
                        .is_some_and(|e| e.kind() == TransportErrorKind::Connect);

                    if connect && attempt < FORWARD_CONNECT_ATTEMPTS {
                        crate::warn!(
                            "[{local_index}] Forward to leader failed to connect (attempt {attempt}/{FORWARD_CONNECT_ATTEMPTS}): {}",
                            error_chain(&e)
                        );
                        self.platform
                            .clock()
                            .sleep(FORWARD_CONNECT_BACKOFF * attempt)
                            .await;
                        attempt += 1;
                    } else if connect {
                        return Err(Self::error_response(
                            StatusCode::SERVICE_UNAVAILABLE,
                            &format!("forward to leader failed to connect: {}", error_chain(&e)),
                        ));
                    } else {
                        return Err(Self::error_response(
                            StatusCode::BAD_GATEWAY,
                            &format!("forward to leader failed: {}", error_chain(&e)),
                        ));
                    }
                }
            }
        };

        let mut axum_response = AxumResponse::builder().status(status);

        if let Some(headers) = axum_response.headers_mut() {
            std::mem::swap(headers, &mut response_headers)
        }

        axum_response
            .body(response_body)
            .map_err(|e| Self::error_response(StatusCode::BAD_GATEWAY, &e.to_string()))
    }

    /// Sends `builder` and returns the status and headers of its 2xx response once they
    /// arrived, its body following in the channel. A failure of the body ends the channel
    /// with an error.
    async fn send_streamed(
        &self,
        builder: agplatform::reqwest::RequestBuilder,
    ) -> agplatform::Result<(u16, HeaderMap, ForwardChunks)> {
        let (head_sender, head_receiver) = tokio::sync::oneshot::channel();
        let (body_sender, body_receiver) = tokio::sync::mpsc::channel(FORWARD_CHUNKS);
        let platform = self.platform.clone();

        tokio::spawn(async move {
            let mut sink = ForwardSink {
                head: Some(head_sender),
                body: body_sender,
            };

            if let Err(error) = platform
                .request()
                .send_async_with_sink(builder, &mut sink)
                .await
            {
                if let Some(head) = sink.head.take() {
                    let _ = head.send(Err(error));
                } else {
                    let _ = sink.body.send(Err(std::io::Error::other(error))).await;
                }
            }
        });

        let (status, headers) = head_receiver.await.map_err(agplatform::Error::other)??;

        Ok((status, headers, body_receiver))
    }

    async fn send(&self, request: &raft::Request<ClusterAction>) -> Result<raft::Response, u16> {
        let mut result = self
            .post(request, !self.json_only.load(Ordering::Relaxed))
            .await;

        if let Err(SendError::Status(415, _)) = result {
            crate::info!(
                "[{}] Cluster node '{}' does not support the binary protocol, falling back to JSON",
                request.index,
                request.target,
            );
            self.json_only.store(true, Ordering::Relaxed);
            result = self.post(request, false).await;
        }

        result.map_err(|error| {
            let status = match &error {
                SendError::Status(status, body) => {
                    crate::warn!(
                        "[{}] Cluster node '{}' answered {status}: {body}",
                        request.index,
                        request.target,
                    );
                    *status
                }
                SendError::Transport(e) => {
                    crate::warn!(
                        "[{}] Error sending request to cluster node '{}': {e:?}",
                        request.index,
                        request.target,
                    );
                    0
                }
                SendError::Decode(e) => {
                    crate::warn!(
                        "[{}] Invalid response from cluster node '{}': {}",
                        request.index,
                        request.target,
                        e.description,
                    );
                    0
                }
            };

            if matches!(error, SendError::Transport(_)) || matches!(status, 502..=504) {
                self.json_only.store(false, Ordering::Relaxed);
            }

            status
        })
    }

    async fn post(
        &self,
        request: &raft::Request<ClusterAction>,
        binary: bool,
    ) -> Result<raft::Response, SendError> {
        let mut builder = self.client.post(&self.url);

        if let Some(token) = &self.token {
            builder = builder.bearer_auth(token);
        }

        builder = if binary {
            builder
                .header(header::CONTENT_TYPE, wire::CONTENT_TYPE)
                .body(wire::encode(request))
        } else {
            builder.json(request)
        };

        let response = self
            .platform
            .request()
            .send_async(builder)
            .await
            .map_err(|e| match e.request_output() {
                Some(output) => SendError::Status(output.status, output.text_lossy().into_owned()),
                None => SendError::Transport(e),
            })?;
        let is_wire = response
            .headers
            .get(header::CONTENT_TYPE)
            .is_some_and(|value| value == wire::CONTENT_TYPE);

        if is_wire {
            wire::decode(&response.body).map_err(SendError::Decode)
        } else {
            serde_json::from_slice(&response.body)
                .map_err(|e| SendError::Decode(ServerError::from(e.to_string())))
        }
    }
}

pub(crate) async fn new<P: ServerPlatform>(
    config: &Config,
    db: &ServerDb<P>,
    cluster_log: &ClusterLog<P>,
    db_pool: &DbPool<P>,
) -> ServerResult<Cluster<P>> {
    let index = config
        .cluster
        .iter()
        .position(|url| url == &config.server_url())
        .unwrap_or_default();
    let mut sorted_cluster: Vec<String> =
        config.cluster.iter().map(|url| url.to_string()).collect();
    sorted_cluster.sort();
    sorted_cluster.push(config.cluster_max_log_entries.to_string());
    // Nodes on different database formats must not replicate to each other.
    sorted_cluster.push(agdb::DB_VERSION.to_string());
    let hash = sorted_cluster.stable_hash();
    let resync = Arc::new(AtomicBool::new(false));
    let snapshot_in_flight = Arc::new(AtomicUsize::new(0));
    let poisoned = Arc::new(AtomicBool::new(false));
    let storage = ClusterStorage::new(
        index,
        config.log_body_limit,
        db.clone(),
        cluster_log.clone(),
        db_pool.clone(),
        config.cluster_max_log_entries,
        config.cluster_max_parallel_logs,
        snapshot_in_flight.clone(),
        poisoned.clone(),
    )
    .await?;
    let settings = raft::ClusterSettings {
        index: index as u64,
        hash,
        size: std::cmp::max(config.cluster.len() as u64, 1),
        election_factor_ms: config.cluster_election_factor_ms,
        heartbeat_timeout: Duration::from_millis(config.cluster_heartbeat_timeout_ms),
        term_timeout: Duration::from_millis(config.cluster_term_timeout_ms),
        max_log_entries: config.cluster_max_log_entries,
        max_append_size: config.cluster_max_append_size,
        in_flight_timeout: CLUSTER_REQUEST_TIMEOUT * 2,
    };
    let executed = storage.executed.subscribe();
    let journal = storage.journal.clone();
    let shared_storage = storage.clone();
    let raft = Arc::new(Mutex::new(raft::Cluster::new(
        storage,
        settings,
        db_pool.platform.clock().clone(),
    )));
    let mut nodes = vec![];
    let client = reqwest_client(db_pool.platform.as_ref(), config)?;

    let responses = if !sorted_cluster.is_empty() {
        let (requests, responses) = tokio::sync::mpsc::unbounded_channel();

        for node in config.cluster.iter() {
            nodes.push(ClusterNode::new(ClusterNodeImpl::new(
                db_pool.platform.clone(),
                node.as_str(),
                &config.cluster_token,
                requests.clone(),
                config,
                client.clone(),
            )?));
        }

        Some(RwLock::new(responses))
    } else {
        None
    };

    let (writer, jobs) = tokio::sync::mpsc::unbounded_channel();
    spawn_writer(
        raft.clone(),
        journal,
        nodes
            .iter()
            .map(|node| node.requests_sender.clone())
            .collect(),
        jobs,
    )?;

    Ok(Cluster::new(ClusterImpl {
        index,
        nodes,
        raft,
        storage: shared_storage,
        responses,
        resync,
        snapshot_in_flight,
        poisoned,
        resync_in_progress: Arc::new(Mutex::new(std::collections::HashSet::new())),
        executed,
        platform: db_pool.platform.clone(),
        client,
        writer,
        append_gate: tokio::sync::Mutex::new(()),
    }))
}

fn writer_stopped() -> ServerError {
    ServerError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "the cluster log writer stopped",
    )
}

async fn deliver<P: ServerPlatform, C: Clock>(
    node: ClusterNode<P>,
    request: Request<ClusterAction>,
    clock: C,
    index: usize,
    node_index: usize,
) {
    match node.send(&request).await {
        Ok(response) => {
            node.record_peer_state(&response, clock.instant());
            if let Err(e) = node.responses.send((request, response)) {
                crate::warn!(
                    "[{index}] Error sending response to cluster node '{node_index}': {e:?}"
                );
            }
        }
        Err(status)
            if request.is_append() || request.is_heartbeat() || request.resync_dbs().is_some() =>
        {
            let result = if status == 413 {
                raft::ResponseType::PayloadTooLarge
            } else {
                raft::ResponseType::Unreachable
            };
            let response = raft::Response::new(request.index, result);
            let _ = node.responses.send((request, response));
        }
        Err(_) => {}
    }
}

async fn start_cluster<P: ServerPlatform>(
    cluster: Cluster<P>,
    shutdown_signal: Arc<AtomicBool>,
    config: Config,
) -> ServerResult<()> {
    if cluster.nodes.is_empty() {
        return Ok(());
    }

    let index = cluster.index;

    for (node_index, node) in cluster.nodes.iter().enumerate() {
        let node = node.clone();
        let shutdown_signal = shutdown_signal.clone();
        let clock = cluster.platform.clock().clone();
        let (ordered, mut ordered_requests) = tokio::sync::mpsc::unbounded_channel();
        let ordered_node = node.clone();
        let ordered_clock = clock.clone();
        tokio::spawn(async move {
            let mut pending = std::collections::VecDeque::<Request<ClusterAction>>::new();
            let mut open = true;

            loop {
                let request = match pending.pop_front() {
                    Some(request) => request,
                    None if open => match ordered_requests.recv().await {
                        Some(request) => request,
                        None => break,
                    },
                    None => break,
                };
                let append = request.is_append();
                let delivery = deliver(
                    ordered_node.clone(),
                    request,
                    ordered_clock.clone(),
                    index,
                    node_index,
                );
                tokio::pin!(delivery);

                loop {
                    tokio::select! {
                        () = &mut delivery => break,
                        next = ordered_requests.recv(), if open => match next {
                            Some(next) => {
                                // WHY: raft sends the next append only once it gave up on this one, a hung connection must not hold it.
                                let abandoned = append && next.is_append();
                                pending.push_back(next);

                                if abandoned {
                                    break;
                                }
                            }
                            None => open = false,
                        },
                    }
                }
            }
        });
        tokio::spawn(async move {
            while !shutdown_signal.load(Ordering::Relaxed) {
                if let Some(request) = node.requests_receiver.write().await.recv().await {
                    // WHY: a heartbeat queued behind a hung append would leave the follower without its leader.
                    if request.is_heartbeat() {
                        tokio::spawn(deliver(
                            node.clone(),
                            request,
                            clock.clone(),
                            index,
                            node_index,
                        ));
                    } else if ordered.send(request).is_err() {
                        break;
                    }
                } else {
                    break;
                }
            }

            ServerResult::Ok(())
        });
    }

    let responses_shutdown_signal = shutdown_signal.clone();
    let response_cluster = cluster.clone();
    tokio::spawn(async move {
        while !responses_shutdown_signal.load(Ordering::Relaxed) {
            if let Some((request, response)) = response_cluster
                .responses
                .as_ref()
                .expect("responses is initialized")
                .write()
                .await
                .recv()
                .await
            {
                let requests = {
                    let mut raft = response_cluster.raft();
                    let requests = raft.response(&request, &response);
                    let _ = response_cluster.send_writes(raft.take_writes(), false);
                    requests
                };
                let requests = match requests {
                    Ok(requests) => requests,
                    Err(e) => {
                        crate::error!(
                            "[{index}] Failed to process the response of node '{}': {}",
                            request.target,
                            e.description
                        );
                        None
                    }
                };
                if let Some(requests) = requests {
                    for request in requests {
                        let target = request.target;
                        let _ = response_cluster.nodes[request.target as usize]
                            .requests_sender
                            .send(request)
                            .inspect_err(|e| {
                                crate::warn!(
                                    "[{index}] Error sending follow up request to node '{target}': {e:?}"
                                )
                            });
                    }
                }
            } else {
                break;
            }
        }
        ServerResult::Ok(())
    });

    let mut resync_retry_at: Option<Instant> = None;
    let mut panic_resync_done = false;

    while !shutdown_signal.load(Ordering::Relaxed) {
        let is_poisoned = cluster.poisoned.load(Ordering::Relaxed);

        if (cluster.raft().needs_resync() || is_poisoned)
            && !cluster.resync.load(Ordering::Relaxed)
            && resync_retry_at
                .map(|t| cluster.platform.clock().instant() >= t)
                .unwrap_or(true)
        {
            if is_poisoned {
                if panic_resync_done {
                    crate::error!(
                        "[{index}] Repeated worker panic after resync, shutting down for restart"
                    );
                    shutdown_signal.store(true, Ordering::Relaxed);
                    break;
                }

                let leader = cluster.raft().leader();
                if leader == Some(index as u64) {
                    crate::error!(
                        "[{index}] Worker panic on leader node, shutting down for restart"
                    );
                    shutdown_signal.store(true, Ordering::Relaxed);
                    break;
                }
            }

            crate::warn!("[{index}] Node needs resync, initiating resync from leader");

            match crate::resync::resync_from_leader(&cluster, &config, is_poisoned).await {
                Ok(_) => {
                    cluster.raft().clear_needs_resync();
                    if is_poisoned {
                        panic_resync_done = true;
                    }
                }
                Err(e) => {
                    resync_retry_at =
                        Some(cluster.platform.clock().instant() + Duration::from_secs(5));
                    crate::error!("[{index}] Resync attempt failed: {}", e.description);
                }
            }
        }

        let (requests, pulls) = {
            let mut raft = cluster.raft();
            (raft.process(), raft.take_pulls())
        };

        for (source, dbs) in pulls {
            crate::resync::spawn_db_resyncs(cluster.clone(), config.clone(), dbs, source as usize);
        }

        if let Some(requests) = requests {
            for request in requests {
                let target = request.target;
                let _ = cluster.nodes[request.target as usize]
                    .requests_sender
                    .send(request)
                    .inspect_err(|e| {
                        crate::warn!(
                            "[{index}] Error sending new request to node '{target}': {e:?}"
                        )
                    });
            }
        } else {
            cluster
                .platform
                .clock()
                .sleep(Duration::from_millis(10))
                .await;
        }
    }

    Ok(())
}

pub(crate) async fn start_with_shutdown<P: ServerPlatform>(
    cluster: Cluster<P>,
    config: Config,
    mut shutdown_receiver: broadcast::Receiver<()>,
) {
    let shutdown_signal = Arc::new(AtomicBool::new(false));
    let cluster_handle = tokio::spawn(start_cluster(
        cluster.clone(),
        shutdown_signal.clone(),
        config,
    ));

    tokio::select! {
        _ = signal::ctrl_c() => {},
        _ = shutdown_receiver.recv() => {},
    }

    shutdown_signal.store(true, Ordering::Relaxed);
    let _ = cluster_handle.await;
}

enum ExecTask {
    Run(Log<ClusterAction>, Option<ResultNotifier>),
    Hold(Hold),
}

struct Hold {
    access: Access,
    held: Sender<u64>,
    release: tokio::sync::oneshot::Receiver<Vec<u64>>,
}

/// A place in the execution order taken like a log with the given access: the
/// conflicting logs admitted before it finished and those admitted after it
/// wait until it is released or dropped.
pub(crate) struct Held {
    /// Every log up to this index was admitted before the hold.
    pub(crate) admitted: u64,
    release: Sender<Vec<u64>>,
}

impl Held {
    /// Releases the hold, the given waiting logs are marked executed without running.
    pub(crate) fn release(self, skipped: Vec<u64>) {
        let _ = self.release.send(skipped);
    }

    /// Whether the execution that granted the hold still runs.
    pub(crate) fn is_active(&self) -> bool {
        !self.release.is_closed()
    }
}

// WHY: the keys of holds in the schedule must not collide with log indices.
const HOLD_KEYS: u64 = 1 << 63;

enum Job {
    Run(Log<ClusterAction>, Option<ResultNotifier>),
    Hold {
        key: u64,
        admitted: u64,
        held: Sender<u64>,
        release: tokio::sync::oneshot::Receiver<Vec<u64>>,
    },
}

/// The logs executed so far: every index up to `high` except the `pending` ones.
#[derive(Debug, Default)]
pub(crate) struct Executed {
    high: u64,
    pending: BTreeSet<u64>,
    unadmitted: BTreeSet<u64>,
}

impl Executed {
    fn new(commit: u64, unexecuted: &[Log<ClusterAction>]) -> Self {
        let pending: BTreeSet<u64> = unexecuted.iter().map(|log| log.index).collect();
        Self {
            high: commit,
            unadmitted: pending.clone(),
            pending,
        }
    }

    /// The highest index up to which all logs were given to the execution.
    pub(crate) fn admitted(&self) -> u64 {
        self.unadmitted
            .first()
            .map_or(self.high, |index| index.saturating_sub(1))
    }

    /// The highest index up to which all logs were executed.
    pub(crate) fn prefix(&self) -> u64 {
        self.pending
            .first()
            .map_or(self.high, |index| index.saturating_sub(1))
    }

    pub(crate) fn is_executed(&self, index: u64) -> bool {
        index <= self.high && !self.pending.contains(&index)
    }

    fn dispatch(&mut self, index: u64) {
        self.pending.insert(index);
        self.unadmitted.remove(&index);
        self.high = self.high.max(index);
    }

    pub(crate) fn complete(&mut self, index: u64) {
        self.pending.remove(&index);
        self.high = self.high.max(index);
    }

    fn reset(&mut self, commit: u64, unexecuted: &[Log<ClusterAction>]) {
        self.pending = unexecuted.iter().map(|log| log.index).collect();
        self.unadmitted = self.pending.clone();
        self.high = self.high.max(commit);
    }
}

/// The order constraints between the committed logs not finished yet: a log runs
/// once the earlier logs it conflicts with (see [`Access`]) finished.
struct Schedule<T> {
    resources: HashMap<Resource, Holders>,
    unfinished: HashMap<u64, Unfinished<T>>,
    barrier: Option<u64>,
}

impl<T> Default for Schedule<T> {
    fn default() -> Self {
        Self {
            resources: HashMap::new(),
            unfinished: HashMap::new(),
            barrier: None,
        }
    }
}

#[derive(Default)]
struct Holders {
    writer: Option<u64>,
    readers: Vec<u64>,
}

struct Unfinished<T> {
    waiting_for: usize,
    dependents: Vec<u64>,
    resources: Vec<Resource>,
    task: Option<T>,
}

impl<T> Schedule<T> {
    /// Adds the log, returns its task when it can run now and keeps it otherwise.
    fn admit(&mut self, index: u64, access: Access, task: T) -> Option<T> {
        let mut earlier = BTreeSet::new();

        let resources = match access {
            Access::Barrier => {
                earlier.extend(self.unfinished.keys().copied());
                // WHY: every later log waits for the barrier that waits for every earlier log.
                self.resources.clear();
                self.barrier = Some(index);
                Vec::new()
            }
            Access::Resources { read, write } => {
                earlier.extend(self.barrier);

                for resource in &write {
                    let holders = self.resources.entry(resource.clone()).or_default();
                    earlier.extend(holders.writer);
                    earlier.extend(holders.readers.iter().copied());
                    holders.writer = Some(index);
                    holders.readers.clear();
                }

                let read: Vec<Resource> = read.into_iter().filter(|r| !write.contains(r)).collect();

                for resource in &read {
                    let holders = self.resources.entry(resource.clone()).or_default();
                    earlier.extend(holders.writer);
                    holders.readers.push(index);
                }

                write.into_iter().chain(read).collect()
            }
        };

        earlier.retain(|i| *i != index && self.unfinished.contains_key(i));

        for i in &earlier {
            if let Some(unfinished) = self.unfinished.get_mut(i) {
                unfinished.dependents.push(index);
            }
        }

        let (ready, waiting) = if earlier.is_empty() {
            (Some(task), None)
        } else {
            (None, Some(task))
        };
        self.unfinished.insert(
            index,
            Unfinished {
                waiting_for: earlier.len(),
                dependents: Vec::new(),
                resources,
                task: waiting,
            },
        );

        ready
    }

    /// Removes the finished log, returns the tasks of the logs that can run now in commit order.
    fn complete(&mut self, index: u64) -> Vec<T> {
        let Some(finished) = self.unfinished.remove(&index) else {
            return Vec::new();
        };

        if self.barrier == Some(index) {
            self.barrier = None;
        }

        for resource in finished.resources {
            if let Some(holders) = self.resources.get_mut(&resource) {
                if holders.writer == Some(index) {
                    holders.writer = None;
                }
                holders.readers.retain(|i| *i != index);
                if holders.writer.is_none() && holders.readers.is_empty() {
                    self.resources.remove(&resource);
                }
            }
        }

        finished
            .dependents
            .into_iter()
            .filter_map(|i| {
                let unfinished = self.unfinished.get_mut(&i)?;
                unfinished.waiting_for -= 1;
                if unfinished.waiting_for == 0 {
                    unfinished.task.take()
                } else {
                    None
                }
            })
            .collect()
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Position {
    pub(crate) index: u64,
    pub(crate) term: u64,
    pub(crate) commit: u64,
    pub(crate) prune_index: u64,
    pub(crate) current_term: u64,
}

struct ExecQueue {
    sender: UnboundedSender<ExecTask>,
    notifiers: HashMap<u64, ResultNotifier>,
}

pub(crate) struct ClusterJournal<P: ServerPlatform = PlatformImpl> {
    cluster_log: ClusterLog<P>,
    position: Arc<Mutex<Position>>,
    exec: Arc<Mutex<ExecQueue>>,
    failed_indices: Arc<StdRwLock<Vec<u64>>>,
    snapshot_in_flight: Arc<AtomicUsize>,
    executed: watch::Receiver<Executed>,
}

// WHY: a derive would require `P: Clone`, the state is shared through the `Arc`s.
impl<P: ServerPlatform> Clone for ClusterJournal<P> {
    fn clone(&self) -> Self {
        Self {
            cluster_log: self.cluster_log.clone(),
            position: self.position.clone(),
            exec: self.exec.clone(),
            failed_indices: self.failed_indices.clone(),
            snapshot_in_flight: self.snapshot_in_flight.clone(),
            executed: self.executed.clone(),
        }
    }
}

impl<P: ServerPlatform> ClusterJournal<P> {
    pub(crate) fn position(&self) -> Position {
        *self.position.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update(&self, update: impl FnOnce(&mut Position)) {
        update(&mut self.position.lock().unwrap_or_else(|e| e.into_inner()));
    }

    fn exec(&self) -> std::sync::MutexGuard<'_, ExecQueue> {
        self.exec.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn register(&self, index: u64, notifier: ResultNotifier) {
        self.exec().notifiers.insert(index, notifier);
    }

    fn execute(&self, log: Log<ClusterAction>) {
        let mut exec = self.exec();
        let notifier = exec.notifiers.remove(&log.index);

        let index = log.index;

        if exec.sender.send(ExecTask::Run(log, notifier)).is_err() {
            crate::error!("Exec worker is dead, log entry {index} skipped");
        }
    }

    fn write_log(&self, write: &raft::Write<ClusterAction>) -> ServerResult<()> {
        match write {
            raft::Write::Term(term) => {
                if *term > self.position().current_term {
                    self.cluster_log.set_current_term(*term)?;
                    self.update(|p| p.current_term = *term);
                }
            }
            raft::Write::Append(log) => {
                let position = self.position();

                if log.index > position.index + 1 || log.index <= position.commit {
                    return Err(ServerError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        &format!(
                            "log {} does not follow the cluster log at {} committed at {}",
                            log.index, position.index, position.commit
                        ),
                    ));
                }

                // WHY: an entry of the same index and term is the same entry, replacing it would drop those after it.
                if log.index <= position.index
                    && self.cluster_log.term_at(log.index)? == Some(log.term)
                {
                    return Ok(());
                }

                self.cluster_log.append_log(log)?;
                self.update(|p| {
                    p.index = log.index;
                    p.term = log.term;
                });
            }
            raft::Write::Commit(index) => {
                for log in self.cluster_log.logs_uncommitted(*index)? {
                    let log_id = log.db_id.expect("log should have db_id");
                    self.cluster_log.log_committed(log_id)?;
                    let committed = log.index;
                    self.update(|p| p.commit = committed);
                    self.execute(log);
                }
            }
            raft::Write::Prune(up_to_index) => {
                let position = self.position();
                // WHY: a log not executed yet must survive a restart, and so must the newest committed one, a restart derives the commit from it.
                let up_to_index = (*up_to_index)
                    .min(position.commit.saturating_sub(1))
                    .min(self.executed.borrow().prefix());
                let ceiling = up_to_index.max(position.prune_index);

                if ceiling > 0 && self.snapshot_in_flight.load(Ordering::Acquire) == 0 {
                    self.cluster_log.prune(ceiling)?;
                    self.update(|p| p.prune_index = ceiling);
                    self.failed_indices
                        .write()
                        .unwrap_or_else(|e| e.into_inner())
                        .retain(|&idx| idx > ceiling);
                }
            }
            raft::Write::ClearFailed(indices) => self.cluster_log.clear_log_failed(indices)?,
        }

        Ok(())
    }
}

struct WriteJob {
    writes: Vec<raft::Write<ClusterAction>>,
    release: Option<tokio::sync::oneshot::Sender<Option<ServerError>>>,
    hold: Option<std::sync::mpsc::Receiver<()>>,
}

pub(crate) struct WriterHold {
    _resume: std::sync::mpsc::Sender<()>,
}

// WHY: the cluster log blocks on I/O, on the async workers or under the raft lock it would stall the raft ceremonies.
fn spawn_writer<P: ServerPlatform>(
    raft: Arc<Mutex<Raft<P>>>,
    journal: ClusterJournal<P>,
    nodes: Vec<UnboundedSender<Request<ClusterAction>>>,
    mut jobs: UnboundedReceiver<WriteJob>,
) -> ServerResult<()> {
    std::thread::Builder::new()
        .name("agdb_cluster_log".to_string())
        .spawn(move || {
            let mut follow_ups = VecDeque::new();

            loop {
                let WriteJob {
                    writes,
                    release,
                    hold,
                } = match follow_ups.pop_front() {
                    Some(writes) => WriteJob {
                        writes,
                        release: None,
                        hold: None,
                    },
                    None => match jobs.blocking_recv() {
                        Some(job) => job,
                        None => break,
                    },
                };

                raft::run_writes(
                    &writes,
                    |write, run| {
                        let result = if run {
                            journal.write_log(write)
                        } else {
                            Err(raft::skipped_write())
                        };
                        let (requests, writes) = {
                            let mut raft = raft.lock().unwrap_or_else(|e| e.into_inner());
                            (raft.applied(write, &result), raft.take_writes())
                        };

                        for request in requests {
                            let target = request.target as usize;
                            let _ = nodes[target].send(request);
                        }

                        if !writes.is_empty() {
                            follow_ups.push_back(writes);
                        }

                        if run { result } else { Ok(()) }
                    },
                    |failure| {
                        if let Some(release) = release {
                            let _ = release.send(failure);
                        }
                    },
                );

                if let Some(hold) = hold {
                    let _ = hold.recv();
                }
            }
        })
        .map_err(|e| {
            ServerError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                &format!("failed to start the cluster log writer: {e}"),
            )
        })?;

    Ok(())
}

pub(crate) struct ClusterStorage<P: ServerPlatform = PlatformImpl> {
    pub(crate) journal: ClusterJournal<P>,
    exec_worker: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    exec_parallelism: usize,
    node: usize,
    log_body_limit: usize,
    pub(crate) executed: watch::Sender<Executed>,
    pub(crate) max_log_entries: u64,
    pub(crate) snapshot_lock: Arc<RwLock<()>>,
    pub(crate) poisoned: Arc<AtomicBool>,
    interrupted: bool,
    pub(crate) db: ServerDb<P>,
    pub(crate) cluster_log: ClusterLog<P>,
    pub(crate) db_pool: DbPool<P>,
    pub(crate) failed_indices: Arc<StdRwLock<Vec<u64>>>,
}

// WHY: a derive would require `P: Clone`, the state is shared through the `Arc`s.
impl<P: ServerPlatform> Clone for ClusterStorage<P> {
    fn clone(&self) -> Self {
        Self {
            journal: self.journal.clone(),
            exec_worker: self.exec_worker.clone(),
            exec_parallelism: self.exec_parallelism,
            node: self.node,
            log_body_limit: self.log_body_limit,
            executed: self.executed.clone(),
            max_log_entries: self.max_log_entries,
            snapshot_lock: self.snapshot_lock.clone(),
            poisoned: self.poisoned.clone(),
            interrupted: self.interrupted,
            db: self.db.clone(),
            cluster_log: self.cluster_log.clone(),
            db_pool: self.db_pool.clone(),
            failed_indices: self.failed_indices.clone(),
        }
    }
}

impl<P: ServerPlatform> ClusterStorage<P> {
    #[allow(clippy::too_many_arguments)]
    async fn new(
        node: usize,
        log_body_limit: u64,
        db: ServerDb<P>,
        cluster_log: ClusterLog<P>,
        db_pool: DbPool<P>,
        max_log_entries: u64,
        exec_parallelism: u64,
        snapshot_in_flight: Arc<AtomicUsize>,
        poisoned: Arc<AtomicBool>,
    ) -> ServerResult<Self> {
        let (index, term, commit) = cluster_log.cluster_log()?;
        let interrupted = fail_interrupted(node, &cluster_log)?;
        let logs = cluster_log.logs_unexecuted(commit)?;
        let (exec_sender, exec_rx) = tokio::sync::mpsc::unbounded_channel();
        let snapshot_lock = Arc::new(RwLock::new(()));
        let executed = watch::Sender::new(Executed::new(commit, &logs));
        let failed_indices = Arc::new(StdRwLock::new(cluster_log.failed_indices()?));
        let current_term = cluster_log.current_term()?;
        let journal = ClusterJournal {
            cluster_log: cluster_log.clone(),
            position: Arc::new(Mutex::new(Position {
                index,
                term,
                commit,
                prune_index: commit.saturating_sub(max_log_entries),
                current_term,
            })),
            exec: Arc::new(Mutex::new(ExecQueue {
                sender: exec_sender,
                notifiers: HashMap::new(),
            })),
            failed_indices: failed_indices.clone(),
            snapshot_in_flight,
            executed: executed.subscribe(),
        };

        let storage = Self {
            journal,
            executed,
            exec_worker: Arc::new(Mutex::new(None)),
            exec_parallelism: exec_parallelism as usize,
            node,
            log_body_limit: log_body_limit as usize,
            max_log_entries,
            snapshot_lock,
            poisoned,
            interrupted,
            db,
            cluster_log,
            db_pool,
            failed_indices,
        };

        storage.start_exec_worker(exec_rx);

        for log in logs {
            storage.execute_log(log);
        }

        Ok(storage)
    }

    fn spawn_exec_worker(
        mut exec_rx: UnboundedReceiver<ExecTask>,
        ctx: Arc<ExecContext<P>>,
        parallelism: usize,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let runtime = tokio::runtime::Handle::current();
            let mut schedule = Schedule::default();
            let mut ready = VecDeque::new();
            let mut running = tokio::task::JoinSet::new();
            let mut holds = tokio::task::JoinSet::new();
            let mut skipped = std::collections::HashSet::new();
            let mut next_hold = HOLD_KEYS;
            let mut open = true;

            while !ctx.poisoned.load(Ordering::Relaxed) {
                tokio::select! {
                    task = exec_rx.recv(), if open => match task {
                        Some(ExecTask::Run(log, notifier)) => {
                            let index = log.index;
                            ctx.executed.send_if_modified(|e| {
                                e.dispatch(index);
                                false
                            });
                            let access = log.data.access();
                            ready.extend(schedule.admit(index, access, Job::Run(log, notifier)));
                        }
                        Some(ExecTask::Hold(Hold { access, held, release })) => {
                            let key = next_hold;
                            next_hold += 1;
                            let admitted = ctx.executed.borrow().admitted();
                            let job = Job::Hold { key, admitted, held, release };
                            ready.extend(schedule.admit(key, access, job));
                        }
                        None => open = false,
                    },
                    Some(done) = running.join_next() => match done {
                        Ok(index) => ready.extend(schedule.complete(index)),
                        Err(e) => {
                            crate::error!("Log execution panicked, stopping worker: {e}");
                            ctx.poisoned.store(true, Ordering::Relaxed);
                            break;
                        }
                    },
                    Some(Ok((key, skip))) = holds.join_next() => {
                        skipped.extend(skip);
                        ready.extend(schedule.complete(key));
                    }
                    else => break,
                }

                // WHY: a hold waits on a download, it must not take the place of a log that runs.
                for job in std::mem::take(&mut ready) {
                    match job {
                        Job::Hold {
                            key,
                            admitted,
                            held,
                            release,
                        } => {
                            holds.spawn(async move {
                                if held.send(admitted).is_err() {
                                    return (key, Vec::new());
                                }
                                (key, release.await.unwrap_or_default())
                            });
                        }
                        run => ready.push_back(run),
                    }
                }

                while running.len() < parallelism
                    && let Some(Job::Run(log, notifier)) = ready.pop_front()
                {
                    let ctx = ctx.clone();
                    let runtime = runtime.clone();
                    let skip = skipped.remove(&log.index);
                    // WHY: the database calls block, on the async workers they would starve the raft heartbeats.
                    running.spawn_blocking(move || {
                        let index = log.index;
                        if skip {
                            runtime.block_on(ctx.skip(log, notifier));
                        } else {
                            runtime.block_on(ctx.run(log, notifier));
                        }
                        index
                    });
                }
            }

            while running.join_next().await.is_some() {}
        })
    }

    fn start_exec_worker(&self, exec_rx: UnboundedReceiver<ExecTask>) {
        let ctx = Arc::new(ExecContext {
            node: self.node,
            log_body_limit: self.log_body_limit,
            snapshot_lock: self.snapshot_lock.clone(),
            db: self.db.clone(),
            db_pool: self.db_pool.clone(),
            cluster_log: self.cluster_log.clone(),
            executed: self.executed.clone(),
            failed_indices: self.failed_indices.clone(),
            poisoned: self.poisoned.clone(),
        });
        *self.exec_worker.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Self::spawn_exec_worker(exec_rx, ctx, self.exec_parallelism));
    }

    pub(crate) async fn reinit(&self, config: &Config) -> ServerResult<()> {
        let (exec_sender, exec_rx) = tokio::sync::mpsc::unbounded_channel();
        {
            let mut exec = self.journal.exec();
            exec.sender = exec_sender;
            exec.notifiers.clear();
        }
        let worker = self
            .exec_worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = worker {
            let _ = handle.await;
        }

        let db_path = format!("{}/{}", config.data_dir, SERVER_DB_FILE);
        self.db.db.restore(&db_path)?;
        self.db
            .db
            .set_storage_config(crate::config::server_storage(config));

        let log_path = format!("{}/{}", config.data_dir, CLUSTER_LOG_FILE);
        self.cluster_log.0.restore(&log_path)?;
        self.cluster_log
            .0
            .set_storage_config(crate::config::server_storage(config));

        let (index, term, commit) = self.cluster_log.cluster_log()?;
        fail_interrupted(self.node, &self.cluster_log)?;
        let logs = self.cluster_log.logs_unexecuted(commit)?;

        // WHY: the restored log carries the term of the node it came from, this node must not go back.
        let restored_term = self.cluster_log.current_term()?;
        let current_term = self.journal.position().current_term;
        if current_term > restored_term {
            self.cluster_log.set_current_term(current_term)?;
        }
        let max_log_entries = self.max_log_entries;
        self.journal.update(|p| {
            *p = Position {
                index,
                term,
                commit,
                prune_index: commit.saturating_sub(max_log_entries),
                current_term: current_term.max(restored_term),
            }
        });
        // Indices covered by the snapshot are never executed locally, so waiters must be released here.
        self.executed.send_modify(|e| e.reset(commit, &logs));
        *self
            .failed_indices
            .write()
            .unwrap_or_else(|e| e.into_inner()) = self.cluster_log.failed_indices()?;

        self.db_pool.reload(&self.db).await?;
        self.poisoned.store(false, Ordering::Relaxed);
        self.start_exec_worker(exec_rx);

        for log in logs {
            self.execute_log(log);
        }

        Ok(())
    }

    pub(crate) async fn close_handles(&self, temp_dir: &Path) -> ServerResult<()> {
        let _snapshot_guard = self.snapshot_lock.write().await;
        self.db_pool.clear().await;

        let path = temp_dir.join("_placeholder_server.agdb");
        self.db.db.restore(&path.to_string_lossy())?;

        let path = temp_dir.join("_placeholder_log.agdb");
        self.cluster_log.0.restore(&path.to_string_lossy())?;

        Ok(())
    }

    fn execute_log(&self, log: Log<ClusterAction>) {
        self.journal.execute(log);
    }
}

fn error_chain(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();

    while let Some(e) = source {
        message.push_str(": ");
        message.push_str(&e.to_string());
        source = e.source();
    }

    message
}

fn truncate(s: String, limit: usize) -> String {
    if s.len() <= limit {
        s
    } else {
        let end = (0..=limit)
            .rev()
            .find(|&i| s.is_char_boundary(i))
            .unwrap_or(0);
        let mut t = s;
        t.truncate(end);
        t.push_str("...");
        t
    }
}

struct ExecContext<P: ServerPlatform> {
    node: usize,
    log_body_limit: usize,
    snapshot_lock: Arc<RwLock<()>>,
    db: ServerDb<P>,
    db_pool: DbPool<P>,
    cluster_log: ClusterLog<P>,
    executed: watch::Sender<Executed>,
    failed_indices: Arc<StdRwLock<Vec<u64>>>,
    poisoned: Arc<AtomicBool>,
}

fn fail_interrupted<P: ServerPlatform>(
    node: usize,
    cluster_log: &ClusterLog<P>,
) -> ServerResult<bool> {
    let interrupted = cluster_log.fail_started()?;

    for index in &interrupted {
        crate::warn!(
            "[{node}] Log {index} was executing when the node stopped, its db is resynced from the leader"
        );
    }

    Ok(!interrupted.is_empty())
}

impl<P: ServerPlatform> ExecContext<P> {
    async fn run(&self, log: Log<ClusterAction>, result_notifier: Option<ResultNotifier>) {
        let _snapshot_guard = self.snapshot_lock.read().await;
        let action_name = log.data.name();
        let log_index = log.index;
        let log_id = log.db_id.expect("log should have db_id");
        let clock = self.db_pool.platform.clock();
        let start = clock.instant();
        // WHY: a DbExec cannot run twice, a restart that finds it started resyncs its db instead.
        let started = if matches!(log.data, ClusterAction::DbExec(_)) {
            self.cluster_log.log_started(log_id).map_err(|e| {
                storage_error(&format!(
                    "the start of the log was not stored: {}",
                    e.description
                ))
            })
        } else {
            Ok(())
        };
        let result = match started {
            Ok(()) => log.data.exec(self.db.clone(), self.db_pool.clone()).await,
            Err(e) => Err(e),
        };
        let duration_us = clock.instant().duration_since(start).as_micros();

        let success = result.is_ok();

        let show_details = self.log_body_limit > 0
            && (crate::logger::debug_enabled() || (!success && crate::logger::warn_enabled()));
        let limit = self.log_body_limit;
        let result_detail = if show_details {
            result
                .as_ref()
                .ok()
                .filter(|r| !matches!(r, ClusterActionResult::None))
                .map(|r| truncate(r.summary(), limit))
        } else {
            None
        };
        let error_detail = if show_details {
            result
                .as_ref()
                .err()
                .map(|e| truncate(e.description.clone(), limit))
        } else {
            None
        };

        let mut notes: Vec<String> = Vec::new();

        if !success {
            match self.cluster_log.set_log_failed(log_id) {
                Ok(()) => {
                    self.failed_indices
                        .write()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(log_index);
                }
                Err(e) => {
                    notes.push(format!("set_log_failed: {e:?} — flag lost"));
                }
            }
        }

        if let Err(e) = self.cluster_log.log_executed(log_id) {
            notes.push(format!("log_executed failed: {e:?}"));
        }

        // WHY: the prune is capped at the executed prefix, the log must keep its flags until here.
        self.executed.send_modify(|e| e.complete(log_index));

        if let Some(rs) = result_notifier
            && rs.send(result.map(|r| (log_index, r))).is_err()
        {
            notes.push("result receiver dropped".to_string());
        }

        crate::logger::log_exec(
            self.node,
            success,
            action_name,
            log_index,
            duration_us,
            result_detail,
            error_detail,
            &notes,
        );
    }
}

impl<P: ServerPlatform> ExecContext<P> {
    // WHY: the database was resynced from a node that executed it, running it again would apply it twice.
    async fn skip(&self, log: Log<ClusterAction>, result_notifier: Option<ResultNotifier>) {
        let _snapshot_guard = self.snapshot_lock.read().await;
        let log_index = log.index;
        let mut notes = vec!["skipped, the resynced db holds its effect".to_string()];

        if let Some(log_id) = log.db_id
            && let Err(e) = self.cluster_log.log_executed(log_id)
        {
            notes.push(format!("log_executed failed: {e:?}"));
        }

        self.executed.send_modify(|e| e.complete(log_index));

        if let Some(rs) = result_notifier {
            let _ = rs.send(Err(ServerError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "the write was committed while its db was resynced from another node, its result is unknown",
            )));
        }

        crate::logger::log_exec(
            self.node,
            true,
            log.data.name(),
            log_index,
            0,
            None,
            None,
            &notes,
        );
    }
}

impl<P: ServerPlatform> ClusterStorage<P> {
    /// Takes a place in the execution order (see [`Held`]), waits until it is reached.
    pub(crate) async fn hold(&self, access: Access) -> ServerResult<Held> {
        let (held, reached) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        self.journal
            .exec()
            .sender
            .send(ExecTask::Hold(Hold {
                access,
                held,
                release: released,
            }))
            .map_err(|_| execution_stopped())?;
        let admitted = reached.await.map_err(|_| execution_stopped())?;

        Ok(Held { admitted, release })
    }

    /// Waits until every log up to `index` was given to the execution, false after `timeout`.
    pub(crate) async fn wait_admitted(&self, index: u64, timeout: Duration) -> bool {
        let clock = self.db_pool.platform.clock();
        let deadline = clock.instant() + timeout;
        let mut executed = self.executed.subscribe();

        loop {
            if executed.borrow_and_update().admitted() >= index {
                return true;
            }

            let now = clock.instant();

            if now >= deadline {
                return false;
            }

            // WHY: admitting a log does not notify, only its completion does.
            tokio::select! {
                _ = executed.changed() => {}
                () = clock.sleep(Duration::from_millis(10).min(deadline - now)) => {}
            }
        }
    }
}

fn execution_stopped() -> ServerError {
    ServerError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "the execution of the logs restarted",
    )
}

// WHY: the server writes the cluster log on the log writer only, the tests write it directly.
#[cfg(test)]
impl<P: ServerPlatform> ClusterStorage<P> {
    pub(crate) fn append(
        &mut self,
        log: Log<ClusterAction>,
        notifier: Option<ResultNotifier>,
    ) -> ServerResult<()> {
        let index = log.index;
        self.journal.write_log(&raft::Write::Append(log))?;

        if let Some(notifier) = notifier {
            self.journal.register(index, notifier);
        }

        Ok(())
    }

    pub(crate) fn commit(&mut self, index: u64) -> ServerResult<()> {
        self.journal.write_log(&raft::Write::Commit(index))
    }
}

impl<P: ServerPlatform> Storage<ClusterAction, ResultNotifier> for ClusterStorage<P> {
    fn log_commit(&self) -> u64 {
        self.journal.position().commit
    }

    fn log_index(&self) -> u64 {
        self.journal.position().index
    }

    fn log_term(&self) -> u64 {
        self.journal.position().term
    }

    fn prune_index(&self) -> u64 {
        self.journal.position().prune_index
    }

    fn executed_index(&self) -> u64 {
        self.executed.borrow().prefix()
    }

    fn logs(&self, from_index: u64) -> ServerResult<Vec<Log<ClusterAction>>> {
        self.cluster_log.logs_since(from_index)
    }

    fn local_failed_indices(&self) -> Vec<u64> {
        self.failed_indices
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn current_term(&self) -> u64 {
        self.journal.position().current_term
    }

    fn noop(&self) -> ClusterAction {
        ClusterAction::Noop
    }

    fn interrupted(&self) -> bool {
        self.interrupted
    }

    fn interrupted_among(&self, indices: &[u64]) -> Vec<u64> {
        self.cluster_log
            .interrupted_among(indices)
            .unwrap_or_default()
    }

    // WHY: a notifier is removed when its log commits, so those left belong to uncommitted logs.
    fn abandon_pending(&mut self) {
        for (_, notifier) in self.journal.exec().notifiers.drain() {
            let _ = notifier.send(Err(ServerError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "leadership lost before the write was committed, its outcome is unknown",
            )));
        }
    }

    fn register(&mut self, index: u64, notifier: ResultNotifier) {
        self.journal.register(index, notifier);
    }

    fn fail_pending(&mut self, indices: std::ops::RangeInclusive<u64>, error: &ServerError) {
        let mut exec = self.journal.exec();

        for index in indices {
            if let Some(notifier) = exec.notifiers.remove(&index) {
                let _ = notifier.send(Err(crate::server_error::storage_error(&error.description)));
            }
        }
    }

    fn take_failed_up_to(&mut self, up_to: u64) -> Vec<u64> {
        let mut failed = self
            .failed_indices
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let (cleared, kept) = failed.iter().partition(|&&idx| idx <= up_to);
        *failed = kept;
        cleared
    }

    fn term_at(&self, index: u64) -> Option<u64> {
        self.cluster_log.term_at(index).ok().flatten()
    }

    fn resolve_resync_targets(&self, indices: &[u64]) -> Vec<(String, String)> {
        let mut dbs = Vec::new();
        for &idx in indices {
            if let Ok(Some(action)) = self.cluster_log.action_at_index(idx) {
                for target in action.resync_targets() {
                    let pair = match target {
                        ResyncTarget::UserDb(o, d) => (o.to_string(), d.to_string()),
                        ResyncTarget::ServerDb => (
                            RESYNC_SERVER_DB_OWNER.to_string(),
                            RESYNC_SERVER_DB_NAME.to_string(),
                        ),
                    };
                    if !dbs.contains(&pair) {
                        dbs.push(pair);
                    }
                }
            }
        }
        dbs
    }
}

impl<P: ServerPlatform> ClusterStorage<P> {
    /// Remove failed indices that map to the given resync target (owner, db).
    /// Called after a successful per-DB resync to prevent re-detection.
    pub(crate) async fn clear_resolved_indices(&self, owner: &str, db: &str, through: u64) {
        // WHY: the request already drained them from memory, only the persisted markers still name them.
        let indices = self.cluster_log.failed_indices().unwrap_or_default();
        let mut to_remove = Vec::new();

        for idx in indices.iter().filter(|idx| **idx <= through) {
            if let Ok(Some(action)) = self.cluster_log.action_at_index(*idx) {
                let matches = action.resync_targets().iter().any(|target| match target {
                    ResyncTarget::UserDb(o, d) => *o == owner && *d == db,
                    ResyncTarget::ServerDb => {
                        owner == RESYNC_SERVER_DB_OWNER && db == RESYNC_SERVER_DB_NAME
                    }
                });
                if matches {
                    to_remove.push(*idx);
                }
            }
        }

        if !to_remove.is_empty() {
            // Clear persistent LOG_FAILED markers so a restart does not
            // re-populate these indices into failed_indices.
            if let Err(e) = self.cluster_log.clear_log_failed(&to_remove) {
                crate::error!(
                    "Failed to clear persistent LOG_FAILED for indices {:?}: {:?}",
                    to_remove,
                    e
                );
            }

            let mut guard = self
                .failed_indices
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.retain(|idx| !to_remove.contains(idx));
        }
    }
}

#[cfg(feature = "tls")]
pub(crate) fn reqwest_client(
    platform: &impl Platform,
    config: &Config,
) -> ServerResult<agplatform::reqwest::Client> {
    let mut builder = platform
        .request()
        .client_builder()
        .timeout(CLUSTER_REQUEST_TIMEOUT);

    if !config.tls_root.is_empty() {
        let cert = platform.fs().read(&config.tls_root).map_err(|e| {
            ServerError::from(format!(
                "root certificate '{}' could not be read: {e}",
                config.tls_root
            ))
        })?;
        builder = builder
            .add_root_certificate(agplatform::reqwest::Certificate::from_pem(&cert)?)
            .use_rustls_tls();
    }

    Ok(builder.build()?)
}

#[cfg(not(feature = "tls"))]
pub(crate) fn reqwest_client(
    platform: &impl Platform,
    _config: &Config,
) -> ServerResult<agplatform::reqwest::Client> {
    Ok(platform
        .request()
        .client_builder()
        .timeout(CLUSTER_REQUEST_TIMEOUT)
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_pool::DbName;
    use agplatform::test_platform::TestPlatform;
    use axum::response::IntoResponse;
    use tokio::io::AsyncReadExt;
    fn node(address: &str) -> ClusterNodeImpl {
        let config = Config::new(crate::config::default_config());
        let (responses, _) = tokio::sync::mpsc::unbounded_channel();
        let platform = Arc::new(agplatform::platform());
        let client = reqwest_client(platform.as_ref(), &config).unwrap();
        ClusterNodeImpl::new(platform, address, "token", responses, &config, client).unwrap()
    }

    // An older node: rejects the binary protocol, speaks JSON, and can be
    // switched to answer 503 like an ingress in front of a restarting pod.
    async fn old_node(binary_hits: Arc<AtomicUsize>, down: Arc<AtomicBool>) -> String {
        let app = axum::Router::new().route(
            "/api/v1/cluster",
            axum::routing::post(move |headers: HeaderMap| {
                let binary_hits = binary_hits.clone();
                let down = down.clone();
                async move {
                    if down.load(Ordering::Relaxed) {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    if headers[axum::http::header::CONTENT_TYPE] == wire::CONTENT_TYPE {
                        binary_hits.fetch_add(1, Ordering::Relaxed);
                        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
                    }
                    axum::Json(serde_json::json!({
                        "target": 1, "result": "Ok", "executed_index": 7
                    }))
                    .into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        address
    }

    fn heartbeat() -> raft::Request<ClusterAction> {
        serde_json::from_value(serde_json::json!({
            "hash": 0, "index": 0, "target": 1, "term": 0, "log_index": 0,
            "log_term": 0, "log_commit": 0, "prune_index": 0,
            "exec_reconciled": 0, "data": "Heartbeat"
        }))
        .unwrap()
    }

    fn request() -> AxumRequest {
        AxumRequest::builder()
            .method("POST")
            .uri("/api/v1/db/admin/db/exec_mut")
            .body(Body::from("[]"))
            .unwrap()
    }

    async fn body_text(response: AxumResponse) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8_lossy(&bytes).to_string()
    }

    struct TestStorage {
        storage: ClusterStorage<TestPlatform>,
        _shutdown: broadcast::Sender<()>,
    }

    type Notified = tokio::sync::oneshot::Receiver<ServerResult<(u64, ClusterActionResult)>>;

    const WAIT: Duration = Duration::from_secs(10);

    async fn test_storage(name: &str) -> TestStorage {
        restarted_storage(name, Vec::new()).await
    }

    // WHY: the logs are committed and those flagged as executed were executed before the restart.
    async fn restarted_storage(name: &str, logs: Vec<(ClusterAction, bool)>) -> TestStorage {
        let config = Config::new(agdb_api::config_impl::ConfigImpl {
            data_dir: format!("/{name}"),
            ..crate::config::default_config()
        });
        storage_with(&config, logs).await
    }

    async fn storage_with(config: &Config, logs: Vec<(ClusterAction, bool)>) -> TestStorage {
        crate::password::init(None);
        let platform = Arc::new(agplatform::test_platform::test_platform());
        storage_on(platform, config, logs).await
    }

    async fn storage_on(
        platform: Arc<TestPlatform>,
        config: &Config,
        logs: Vec<(ClusterAction, bool)>,
    ) -> TestStorage {
        let (shutdown, shutdown_receiver) = broadcast::channel(1);
        let db = crate::server_db::new(platform.clone(), config, shutdown_receiver)
            .await
            .unwrap();
        let cluster_log = crate::cluster_log::new(platform.clone(), config)
            .await
            .unwrap();
        for (i, (action, executed)) in logs.into_iter().enumerate() {
            let log = Log {
                db_id: None,
                index: i as u64 + 1,
                term: 1,
                data: action,
            };
            let log_id = cluster_log.append_log(&log).unwrap();
            cluster_log.log_committed(log_id).unwrap();
            if executed {
                cluster_log.log_executed(log_id).unwrap();
            }
        }
        let db_pool = crate::db_pool::new(platform, config.clone(), &db)
            .await
            .unwrap();
        let storage = ClusterStorage::new(
            0,
            0,
            db,
            cluster_log,
            db_pool,
            config.cluster_max_log_entries,
            config.cluster_max_parallel_logs,
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .unwrap();

        TestStorage {
            storage,
            _shutdown: shutdown,
        }
    }

    async fn commit(
        storage: &mut ClusterStorage<TestPlatform>,
        action: impl Into<ClusterAction>,
    ) -> Notified {
        let index = storage.log_index() + 1;
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let log = Log {
            db_id: None,
            index,
            term: 1,
            data: action.into(),
        };
        storage.append(log, Some(sender)).unwrap();
        storage.commit(index).unwrap();
        receiver
    }

    async fn finished(receiver: Notified) -> (u64, ClusterActionResult) {
        tokio::time::timeout(WAIT, receiver)
            .await
            .expect("log should finish")
            .expect("notifier should be kept")
            .expect("log should succeed")
    }

    async fn still_running(receiver: &mut Notified) -> bool {
        tokio::time::timeout(Duration::from_millis(200), receiver)
            .await
            .is_err()
    }

    fn db_add(db: &str) -> crate::action::db_add::DbAdd {
        crate::action::db_add::DbAdd {
            owner: "admin".to_string(),
            db: db.to_string(),
            db_type: agdb_api::DbKind::Memory,
        }
    }

    fn insert_node(db: &str, k: u64) -> crate::action::db_exec::DbExec {
        crate::action::db_exec::DbExec {
            user: "admin".to_string(),
            owner: "admin".to_string(),
            db: db.to_string(),
            queries: agdb_api::Queries(vec![
                agdb::QueryBuilder::insert()
                    .nodes()
                    .values([[("k", k).into()]])
                    .query()
                    .into(),
            ]),
        }
    }

    fn remove_all_tokens() -> ClusterAction {
        ClusterAction::RemoveAllTokens(crate::action::remove_all_tokens::RemoveAllTokens {})
    }

    fn user_add(user: &str) -> crate::action::user_add::UserAdd {
        crate::action::user_add::UserAdd {
            user: user.to_string(),
            password: vec![],
            salt: vec![],
        }
    }

    fn inserted_id(result: ClusterActionResult) -> i64 {
        match result {
            ClusterActionResult::QueryResults(results) => results[0].elements[0].id.0,
            ClusterActionResult::None => panic!("query results expected"),
        }
    }

    // WHY: holds the writer of the database, a log on it blocks until the returned sender is dropped.
    async fn block_db(
        storage: &ClusterStorage<TestPlatform>,
        db: &str,
    ) -> std::sync::mpsc::Sender<()> {
        let user_db = storage.db_pool.pool.read().await[&DbName::new("admin", db)].clone();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (locked, is_locked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            user_db
                .0
                .transaction_mut(|_| -> Result<(), agdb::DbError> {
                    locked.send(()).unwrap();
                    let _ = released.recv();
                    Ok(())
                })
                .unwrap();
        });
        is_locked.recv().unwrap();
        release
    }

    // WHY: replaces the worker the way reinit does, with the given number of logs running at once.
    async fn restart_worker(storage: &mut ClusterStorage<TestPlatform>, parallelism: usize) {
        let (exec_sender, exec_rx) = tokio::sync::mpsc::unbounded_channel();
        storage.journal.exec().sender = exec_sender;
        let worker = storage.exec_worker.lock().unwrap().take();
        if let Some(handle) = worker {
            handle.await.unwrap();
        }
        storage.exec_parallelism = parallelism;
        storage.start_exec_worker(exec_rx);
    }

    fn user(name: &str) -> Resource {
        Resource::User(name.to_string())
    }

    fn admit(schedule: &mut Schedule<u64>, index: u64, access: Access) -> bool {
        schedule.admit(index, access, index).is_some()
    }

    fn access(read: &[Resource], write: &[Resource]) -> Access {
        Access::Resources {
            read: read.to_vec(),
            write: write.to_vec(),
        }
    }

    fn log(index: u64) -> Log<ClusterAction> {
        Log {
            db_id: None,
            index,
            term: 1,
            data: ClusterAction::RemoveAllTokens(
                crate::action::remove_all_tokens::RemoveAllTokens {},
            ),
        }
    }

    #[cfg(feature = "tls")]
    mod reqwest_client {
        use super::*;
        use agplatform::test_platform::test_platform;

        fn config(tls_root: &str) -> Config {
            Config::new(agdb_api::config_impl::ConfigImpl {
                tls_root: tls_root.to_string(),
                ..crate::config::default_config()
            })
        }

        #[test]
        fn reqwest_client_should_trust_the_root_certificate() {
            // GIVEN
            let platform = test_platform();
            platform
                .fs
                .write("/root_ca.pem", include_bytes!("../tests/test_root_ca.pem"))
                .unwrap();

            // WHEN
            let client = reqwest_client(&platform, &config("/root_ca.pem"));

            // THEN
            assert!(client.is_ok());
        }

        #[test]
        fn reqwest_client_missing_root_certificate_should_fail() {
            // GIVEN
            let platform = test_platform();

            // WHEN
            let error = reqwest_client(&platform, &config("/root_ca.pem")).unwrap_err();

            // THEN
            assert!(
                error
                    .description
                    .starts_with("root certificate '/root_ca.pem' could not be read"),
                "{}",
                error.description
            );
        }

        #[test]
        fn reqwest_client_invalid_root_certificate_should_fail() {
            // GIVEN
            let platform = test_platform();
            platform
                .fs
                .write(
                    "/root_ca.pem",
                    "-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n",
                )
                .unwrap();

            // WHEN
            let client = reqwest_client(&platform, &config("/root_ca.pem"));

            // THEN
            assert!(client.is_err());
        }
    }

    mod cluster_impl {
        use super::*;

        mod exec {
            use super::*;

            #[tokio::test]
            async fn exec_on_a_node_that_is_not_the_leader_should_be_service_unavailable() {
                // GIVEN
                let config = crate::config::default_config();
                let state =
                    crate::server_state::test_state_with(agdb_api::config_impl::ConfigImpl {
                        data_dir: "/data".to_string(),
                        cluster: vec![
                            config.server_url(),
                            "http://node1:3000".to_string(),
                            "http://node2:3000".to_string(),
                        ],
                        ..config
                    })
                    .await;

                // WHEN
                let error = state
                    .cluster
                    .exec(crate::action::remove_all_tokens::RemoveAllTokens {})
                    .await
                    .err()
                    .unwrap();

                // THEN
                assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(error.description, raft::NOT_READY);
                assert_eq!(state.cluster.storage.log_index(), 0);
            }
        }
    }

    mod cluster_node_impl {
        use super::*;

        mod send {
            use super::*;

            #[tokio::test]
            async fn send_older_node_should_fall_back_to_json() {
                // GIVEN
                let binary_hits = Arc::new(AtomicUsize::new(0));
                let down = Arc::new(AtomicBool::new(false));
                let node = node(&old_node(binary_hits.clone(), down.clone()).await);

                // WHEN
                let response = node.send(&heartbeat()).await.ok().unwrap();

                // THEN
                assert_eq!(response.result, raft::ResponseType::Ok);
                assert_eq!(response.executed_index, 7);
                assert!(node.json_only.load(Ordering::Relaxed));

                // AND
                node.send(&heartbeat()).await.ok().unwrap();
                assert_eq!(binary_hits.load(Ordering::Relaxed), 1, "JSON is sticky");

                // AND
                // WHY: an unreachable node may come back upgraded, so binary is retried.
                down.store(true, Ordering::Relaxed);
                assert_eq!(node.send(&heartbeat()).await.err(), Some(503));
                assert!(!node.json_only.load(Ordering::Relaxed));

                down.store(false, Ordering::Relaxed);
                node.send(&heartbeat()).await.ok().unwrap();
                assert_eq!(binary_hits.load(Ordering::Relaxed), 2);
                assert!(node.json_only.load(Ordering::Relaxed));
            }
        }

        mod forward {
            use super::*;

            #[tokio::test]
            async fn forward_connect_failure_should_be_service_unavailable() {
                // GIVEN
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let address = format!("http://{}", listener.local_addr().unwrap());
                drop(listener);
                let platform = agplatform::platform();
                let clock = platform.clock();
                let start = clock.instant();

                // WHEN
                let response = node(&address)
                    .forward(request(), 1, usize::MAX)
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
                assert!(
                    clock.instant().duration_since(start) >= FORWARD_CONNECT_BACKOFF * 3,
                    "retries with backoff before giving up"
                );
                assert!(body_text(response).await.contains("failed to connect"));
            }

            #[tokio::test]
            async fn forward_failure_after_send_should_be_bad_gateway() {
                // GIVEN
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let address = format!("http://{}", listener.local_addr().unwrap());
                let accepts = tokio::spawn(async move {
                    let mut count = 0;
                    while let Ok(Ok((mut stream, _))) =
                        tokio::time::timeout(Duration::from_millis(500), listener.accept()).await
                    {
                        count += 1;
                        let mut buf = [0u8; 1024];
                        let _ = stream.read(&mut buf).await;
                    }
                    count
                });

                // WHEN
                let response = node(&address)
                    .forward(request(), 1, usize::MAX)
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
                assert!(
                    body_text(response)
                        .await
                        .contains("forward to leader failed")
                );
                assert_eq!(
                    accepts.await.unwrap(),
                    1,
                    "request that may have been executed is not resent"
                );
            }

            #[tokio::test]
            async fn forward_oversized_body_should_be_payload_too_large() {
                // GIVEN
                let body_limit = 1;

                // WHEN
                let response = node("http://127.0.0.1:1")
                    .forward(request(), 1, body_limit)
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
            }
        }
    }

    mod start_cluster {
        use super::*;
        use crate::resync::test_cluster::advance;
        use crate::resync::test_cluster::hold_cluster_log;
        use crate::resync::test_cluster::until;

        const TERM_TIMEOUT: Duration = Duration::from_millis(3000);

        struct RunningLeader {
            state: crate::server_state::ServerState<TestPlatform>,
            shutdown: broadcast::Sender<()>,
            running: tokio::task::JoinHandle<()>,
        }

        impl RunningLeader {
            async fn stop(self) {
                self.shutdown.send(()).unwrap();
                until(async || {
                    self.state.platform.clock.advance(Duration::from_millis(10));
                    self.running.is_finished()
                })
                .await;
            }
        }

        // WHY: the leader of three nodes whose followers acknowledge every request.
        async fn running_leader() -> RunningLeader {
            let config = crate::config::default_config();
            let state = crate::server_state::test_state_with(agdb_api::config_impl::ConfigImpl {
                data_dir: "/data".to_string(),
                cluster: vec![
                    config.server_url(),
                    "http://node1:3000".to_string(),
                    "http://node2:3000".to_string(),
                ],
                ..config
            })
            .await;
            let mut ok = RequestOutput {
                success: true,
                status: 200,
                body: wire::encode(&Response::new(1, raft::ResponseType::Ok)),
                ..Default::default()
            };
            ok.headers
                .insert(header::CONTENT_TYPE, wire::CONTENT_TYPE.parse().unwrap());
            state.platform.request.set_response("http://node", ok);
            let (shutdown, receiver) = broadcast::channel(1);
            let running = tokio::spawn(start_with_shutdown(
                state.cluster.clone(),
                state.config.clone(),
                receiver,
            ));
            until(async || {
                state.platform.clock.advance(Duration::from_millis(10));
                state.cluster.storage.log_commit() == 1
            })
            .await;

            RunningLeader {
                state,
                shutdown,
                running,
            }
        }

        fn heartbeats(state: &crate::server_state::ServerState<TestPlatform>) -> usize {
            state
                .platform
                .request
                .call_details()
                .iter()
                .filter(|call| {
                    wire::decode::<Request<ClusterAction>>(&call.body)
                        .is_ok_and(|request| request.is_heartbeat())
                })
                .count()
        }

        async fn committed(
            leader: &RunningLeader,
            exec: tokio::task::JoinHandle<ServerResult<(u64, ClusterActionResult)>>,
        ) -> u64 {
            until(async || {
                leader
                    .state
                    .platform
                    .clock
                    .advance(Duration::from_millis(10));
                exec.is_finished()
            })
            .await;
            exec.await.unwrap().unwrap().0
        }

        // WHY: an append that hangs on the way, e.g. a dropped connection waiting for its timeout.
        struct HoldAppends(tokio::sync::watch::Receiver<bool>);

        impl agplatform::interceptor::Interceptor<agplatform::HttpRequest> for HoldAppends {
            fn handle<'a>(
                &'a self,
                next: agplatform::interceptor::Next<'a, agplatform::HttpRequest>,
            ) -> agplatform::interceptor::BoxFuture<'a, agplatform::Result<RequestOutput>>
            {
                Box::pin(async move {
                    let append = next.run().subject().body().is_some_and(|body| {
                        wire::decode::<Request<ClusterAction>>(body).is_ok_and(|r| r.is_append())
                    });

                    if append {
                        let _ = self.0.clone().wait_for(|released| *released).await;
                    }

                    next.forward().await
                })
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn start_cluster_leader_with_a_hung_append_should_keep_sending_heartbeats() {
            // GIVEN: a leader whose append of a new entry hangs on the way to both followers
            let leader = running_leader().await;
            let (release, released) = tokio::sync::watch::channel(false);
            agplatform::Request::add_interceptor(
                &leader.state.platform.request,
                HoldAppends(released),
            );
            let cluster = leader.state.cluster.clone();
            let exec = tokio::spawn(async move {
                cluster
                    .exec(crate::action::remove_all_tokens::RemoveAllTokens {})
                    .await
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
            let sent = heartbeats(&leader.state);

            // WHEN: three term timeouts pass
            advance(&leader.state, TERM_TIMEOUT * 3).await;

            // THEN: the followers keep hearing their leader
            assert!(heartbeats(&leader.state) >= sent + 10);

            // AND: the entry commits, here already by the heartbeats these followers acknowledge
            release.send(true).unwrap();
            assert_eq!(committed(&leader, exec).await, 2);
            leader.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn start_cluster_leader_holding_an_append_should_keep_sending_heartbeats() {
            // GIVEN: a leader whose append of a new entry is held writing the cluster log
            let leader = running_leader().await;
            let gates = hold_cluster_log(&leader.state.platform, "/data");
            let cluster = leader.state.cluster.clone();
            let exec = tokio::spawn(async move {
                cluster
                    .exec(crate::action::remove_all_tokens::RemoveAllTokens {})
                    .await
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
            let sent = heartbeats(&leader.state);

            // WHEN: three term timeouts pass
            advance(&leader.state, TERM_TIMEOUT * 3).await;

            // THEN: the heartbeats keep going out while the entry waits for its write
            assert!(heartbeats(&leader.state) >= sent + 10);
            assert!(!exec.is_finished());

            // AND: the entry commits once the write is released
            drop(gates);
            assert_eq!(committed(&leader, exec).await, 2);
            leader.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn start_cluster_leader_holding_a_commit_should_keep_sending_heartbeats() {
            // GIVEN: a leader whose commit of an acknowledged entry is held writing the cluster log
            let leader = running_leader().await;
            let held = Arc::new(Mutex::new(Vec::new()));
            let hold = Arc::downgrade(&held);
            let platform = leader.state.platform.clone();
            // WHY: armed once the entry is durable and sent, so only the writes of its commit are held.
            leader.state.platform.request.set_response_if(
                move |call| {
                    if wire::decode::<Request<ClusterAction>>(&call.body)
                        .is_ok_and(|request| request.is_append())
                        && let Some(held) = hold.upgrade()
                    {
                        let mut held = held.lock().unwrap();
                        if held.is_empty() {
                            held.extend(hold_cluster_log(&platform, "/data"));
                        }
                    }
                    false
                },
                RequestOutput::default(),
            );
            let cluster = leader.state.cluster.clone();
            let exec = tokio::spawn(async move {
                cluster
                    .exec(crate::action::remove_all_tokens::RemoveAllTokens {})
                    .await
            });
            until(async || !held.lock().unwrap().is_empty()).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            let sent = heartbeats(&leader.state);

            // WHEN: three term timeouts pass
            advance(&leader.state, TERM_TIMEOUT * 3).await;

            // THEN: the heartbeats keep going out while the entry waits for its commit
            assert!(heartbeats(&leader.state) >= sent + 10);
            assert!(!exec.is_finished());

            // AND: the entry commits once the write is released
            held.lock().unwrap().clear();
            assert_eq!(committed(&leader, exec).await, 2);
            leader.stop().await;
        }

        #[tokio::test]
        async fn start_cluster_failing_commit_should_keep_processing_responses() {
            // GIVEN
            let config = crate::config::default_config();
            let state = crate::server_state::test_state_with(agdb_api::config_impl::ConfigImpl {
                data_dir: "/data".to_string(),
                cluster: vec![
                    config.server_url(),
                    "http://node1:3000".to_string(),
                    "http://node2:3000".to_string(),
                ],
                ..config
            })
            .await;
            let mut ok = RequestOutput {
                success: true,
                status: 200,
                body: wire::encode(&Response::new(1, raft::ResponseType::Ok)),
                ..Default::default()
            };
            ok.headers
                .insert(header::CONTENT_TYPE, wire::CONTENT_TYPE.parse().unwrap());
            state.platform.request.set_response("http://node", ok);
            let platform = state.platform.clone();
            let armed = Arc::new(AtomicBool::new(false));
            let arm = armed.clone();
            let faulted = AtomicBool::new(false);
            // WHY: the cluster log fails from the send of log 2 to the next heartbeat, so only its commit fails.
            state.platform.request.set_response_if(
                move |call| {
                    let request: Request<ClusterAction> = wire::decode(&call.body).unwrap();
                    if request.is_append() && armed.swap(false, Ordering::Relaxed) {
                        for file in [CLUSTER_LOG_FILE.to_string(), format!(".{CLUSTER_LOG_FILE}")] {
                            platform.fs.set_io_error(
                                agplatform::test_platform::test_fs::FsOp::Write,
                                format!("/data/{file}"),
                                std::io::ErrorKind::Other,
                            );
                        }
                        faulted.store(true, Ordering::Relaxed);
                    } else if request.is_heartbeat() && faulted.swap(false, Ordering::Relaxed) {
                        platform.fs.clear_faults();
                    }
                    false
                },
                RequestOutput::default(),
            );
            let (shutdown, receiver) = broadcast::channel(1);
            let running = tokio::spawn(start_with_shutdown(
                state.cluster.clone(),
                state.config.clone(),
                receiver,
            ));
            crate::resync::test_cluster::until(async || {
                state.platform.clock.advance(Duration::from_millis(10));
                state.cluster.storage.log_commit() == 1
            })
            .await;

            arm.store(true, Ordering::Relaxed);

            // WHEN
            let cluster = state.cluster.clone();
            let exec = tokio::spawn(async move {
                cluster
                    .exec(crate::action::remove_all_tokens::RemoveAllTokens {})
                    .await
            });

            // THEN
            crate::resync::test_cluster::until(async || {
                state.platform.clock.advance(Duration::from_millis(10));
                exec.is_finished()
            })
            .await;
            assert_eq!(exec.await.unwrap().unwrap().0, 2);
            shutdown.send(()).unwrap();
            crate::resync::test_cluster::until(async || {
                state.platform.clock.advance(Duration::from_millis(10));
                running.is_finished()
            })
            .await;
        }
    }

    mod executed {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_logs_executed_before_restart_should_count_as_executed() {
                // GIVEN
                let mut executed = Executed::new(10, &[log(7), log(9)]);

                // WHEN
                executed.dispatch(7);
                executed.complete(7);

                // THEN
                assert_eq!(executed.prefix(), 8);
                assert!(executed.is_executed(8));
                assert!(!executed.is_executed(9), "not replayed yet");
                assert!(executed.is_executed(10));

                executed.complete(9);
                assert_eq!(executed.prefix(), 10);
            }
        }

        mod prefix {
            use super::*;

            #[test]
            fn prefix_should_wait_for_pending_logs() {
                // GIVEN
                let mut executed = Executed::new(5, &[]);

                // WHEN
                executed.dispatch(6);
                executed.dispatch(7);
                executed.complete(7);

                // THEN
                assert_eq!(executed.prefix(), 5);
                assert!(executed.is_executed(5));
                assert!(!executed.is_executed(6), "pending");
                assert!(executed.is_executed(7), "completed out of order");
                assert!(!executed.is_executed(8), "not dispatched");

                executed.complete(6);
                assert_eq!(executed.prefix(), 7);
                assert!(executed.is_executed(6));
            }
        }

        mod reset {
            use super::*;

            #[test]
            fn reset_should_replace_pending_and_keep_high() {
                // GIVEN
                let mut executed = Executed::new(5, &[]);
                executed.dispatch(9);

                // WHEN
                executed.reset(3, &[log(4)]);

                // THEN
                assert_eq!(executed.prefix(), 3);
                assert!(executed.is_executed(9), "waiters are released");
                assert!(!executed.is_executed(4));
            }
        }
    }

    mod schedule {
        use super::*;

        mod admit {
            use super::*;

            #[test]
            fn admit_of_other_resources_should_run_at_once() {
                // GIVEN
                let mut schedule = Schedule::<u64>::default();

                // WHEN
                let first = admit(&mut schedule, 1, access(&[], &[user("a")]));
                let second = admit(&mut schedule, 2, access(&[], &[user("b")]));

                // THEN
                assert!(first);
                assert!(second);
            }

            #[test]
            fn admit_readers_should_run_together_and_a_writer_after_them() {
                // GIVEN
                let mut schedule = Schedule::<u64>::default();
                assert!(admit(&mut schedule, 1, access(&[user("a")], &[user("x")])));
                assert!(admit(&mut schedule, 2, access(&[user("a")], &[user("y")])));

                // WHEN
                let writer = admit(&mut schedule, 3, access(&[], &[user("a")]));
                let reader = admit(&mut schedule, 4, access(&[user("a")], &[]));

                // THEN
                assert!(!writer);
                assert!(!reader, "a reader waits for the earlier writer");
                assert_eq!(schedule.complete(2), Vec::<u64>::new());
                assert_eq!(schedule.complete(1), vec![3]);
                assert_eq!(schedule.complete(3), vec![4]);
            }

            #[test]
            fn admit_barrier_should_wait_for_all_and_all_wait_for_it() {
                // GIVEN
                let mut schedule = Schedule::<u64>::default();
                assert!(admit(&mut schedule, 1, access(&[], &[user("a")])));
                assert!(admit(&mut schedule, 2, access(&[], &[user("b")])));

                // WHEN
                let barrier = admit(&mut schedule, 3, Access::Barrier);
                let after = admit(&mut schedule, 4, access(&[], &[user("c")]));
                let after_too = admit(&mut schedule, 5, access(&[user("d")], &[]));

                // THEN
                assert!(!barrier);
                assert!(!after);
                assert!(!after_too);
                assert_eq!(schedule.complete(1), Vec::<u64>::new());
                assert_eq!(schedule.complete(2), vec![3]);
                assert_eq!(schedule.complete(3), vec![4, 5]);
            }

            #[test]
            fn admit_should_ignore_finished_logs() {
                // GIVEN
                let mut schedule = Schedule::<u64>::default();
                assert!(admit(&mut schedule, 1, access(&[], &[user("a")])));
                schedule.complete(1);

                // WHEN
                let writer = admit(&mut schedule, 2, access(&[], &[user("a")]));
                let barrier = admit(&mut schedule, 3, Access::Barrier);

                // THEN
                assert!(writer);
                assert!(!barrier);
                assert_eq!(schedule.complete(2), vec![3]);
                assert!(
                    !admit(&mut schedule, 4, access(&[], &[user("a")])),
                    "it waits for the barrier"
                );
                assert_eq!(schedule.complete(3), vec![4]);
            }
        }

        mod complete {
            use super::*;

            #[test]
            fn complete_should_forget_resources_of_finished_logs() {
                // GIVEN
                let mut schedule = Schedule::<u64>::default();
                admit(
                    &mut schedule,
                    1,
                    access(&[user("a")], &[user("b"), user("b")]),
                );
                admit(&mut schedule, 2, access(&[user("a"), user("c")], &[]));

                // WHEN
                schedule.complete(1);
                schedule.complete(2);

                // THEN
                assert!(schedule.resources.is_empty());
                assert!(schedule.unfinished.is_empty());
                assert_eq!(schedule.barrier, None);
            }
        }
    }

    mod cluster_storage {
        use super::*;

        mod new {
            use super::*;

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn new_unexecuted_logs_should_be_replayed() {
                // GIVEN
                let logs = vec![
                    (db_add("a").into(), false),
                    (insert_node("a", 0).into(), false),
                    (
                        ClusterAction::RemoveAllTokens(
                            crate::action::remove_all_tokens::RemoveAllTokens {},
                        ),
                        true,
                    ),
                ];

                // WHEN
                let test = restarted_storage("restart", logs).await;
                let mut executed = test.storage.executed.subscribe();
                let replayed =
                    tokio::time::timeout(WAIT, executed.wait_for(|e| e.prefix() == 3)).await;

                // THEN
                assert!(replayed.is_ok(), "{:?}", test.storage.executed.borrow());
                let user_db =
                    test.storage.db_pool.pool.read().await[&DbName::new("admin", "a")].clone();
                let inserted = user_db
                    .0
                    .transaction(|t| t.exec(agdb::QueryBuilder::select().ids(1).query()));
                assert_eq!(
                    inserted.unwrap().elements[0].values[0]
                        .value
                        .to_u64()
                        .unwrap(),
                    0
                );
            }
        }

        mod execute_log {
            use super::*;

            async fn node_count(storage: &ClusterStorage<TestPlatform>, db: &str) -> u64 {
                let user_db = storage.db_pool.pool.read().await[&DbName::new("admin", db)].clone();
                user_db
                    .0
                    .transaction(|t| t.exec(agdb::QueryBuilder::select().node_count().query()))
                    .unwrap()
                    .result as u64
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn execute_log_db_exec_crashing_at_any_write_should_never_apply_it_twice() {
                for writes in 0.. {
                    assert!(writes < 500, "the exec never completed");
                    // GIVEN: a file db and a committed exec that crashes the node at the given write
                    let config = Config::new(agdb_api::config_impl::ConfigImpl {
                        data_dir: format!("/exec_crash_{writes}"),
                        storage: agdb::StorageConfig {
                            sync_mode: agdb::SyncMode::Strict,
                            ..Default::default()
                        },
                        ..crate::config::default_config()
                    });
                    crate::password::init(None);
                    let platform = Arc::new(agplatform::test_platform::test_platform());
                    let mut test = storage_on(platform.clone(), &config, Vec::new()).await;
                    let add = commit(
                        &mut test.storage,
                        crate::action::db_add::DbAdd {
                            db_type: agdb_api::DbKind::File,
                            ..db_add("a")
                        },
                    )
                    .await;
                    finished(add).await;
                    // WHY: the exec waits for the snapshot lock before its first write.
                    let held = test.storage.snapshot_lock.clone().write_owned().await;
                    let exec = commit(&mut test.storage, insert_node("a", 0)).await;
                    let fault = std::iter::repeat_n(None, writes)
                        .chain([Some(std::io::ErrorKind::Other), None]);
                    let write = agplatform::test_platform::test_fs::FsOp::Write;
                    platform.fs.set_io_errors(write, &config.data_dir, fault);
                    drop(held);
                    let index = test.storage.log_index();
                    let _ = tokio::time::timeout(WAIT, exec).await;
                    let mut executed = test.storage.executed.subscribe();
                    let _ = tokio::time::timeout(WAIT, executed.wait_for(|e| e.prefix() >= index))
                        .await;
                    // WHY: the probe takes the fault only if every write of the exec succeeded.
                    let past_every_write = platform
                        .fs
                        .write(format!("{}/probe", config.data_dir), "probe")
                        .is_err();

                    // WHEN
                    platform.fs.crash();
                    platform.fs.clear_faults();
                    drop(executed);
                    drop(test);
                    let restarted = storage_on(platform.clone(), &config, Vec::new()).await;
                    let mut executed = restarted.storage.executed.subscribe();
                    let replayed =
                        tokio::time::timeout(WAIT, executed.wait_for(|e| e.prefix() >= index))
                            .await;

                    // THEN
                    assert!(replayed.is_ok(), "a crash at write {writes}");
                    let count = node_count(&restarted.storage, "a").await;
                    let failed = restarted.storage.local_failed_indices().contains(&index);
                    assert!(
                        count <= 1,
                        "applied {count} times, a crash at write {writes}"
                    );
                    // WHY: an exec not known to be applied is reported failed, the leader resyncs its db.
                    assert!(
                        count == 1 || failed,
                        "lost without a resync, a crash at write {writes}"
                    );

                    if past_every_write {
                        assert!(count == 1 && !failed);
                        break;
                    }
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn execute_log_beyond_the_parallelism_should_wait_for_a_running_one() {
                // GIVEN
                let mut test = test_storage("parallelism").await;
                let storage = &mut test.storage;
                let add_a = commit(storage, db_add("a")).await;
                let add_b = commit(storage, db_add("b")).await;
                finished(add_a).await;
                finished(add_b).await;
                restart_worker(storage, 1).await;
                let release = block_db(storage, "a").await;
                let exec_a = commit(storage, insert_node("a", 0)).await;

                // WHEN
                let mut exec_b = commit(storage, insert_node("b", 0)).await;

                // THEN
                assert!(
                    still_running(&mut exec_b).await,
                    "the blocked log takes the only slot"
                );
                drop(release);
                finished(exec_a).await;
                finished(exec_b).await;
                assert_eq!(storage.executed.borrow().prefix(), storage.log_index());
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn execute_log_of_another_db_should_not_wait_for_a_blocked_db() {
                // GIVEN
                let mut test = test_storage("other_dbs").await;
                let storage = &mut test.storage;
                let add_a = commit(storage, db_add("a")).await;
                let add_b = commit(storage, db_add("b")).await;
                finished(add_a).await;
                finished(add_b).await;
                let release = block_db(storage, "a").await;

                // WHEN
                let mut exec_a = commit(storage, insert_node("a", 0)).await;
                let a_index = storage.log_index();
                let exec_b = commit(storage, insert_node("b", 0)).await;
                let add_c = commit(storage, db_add("c")).await;
                let mut barrier = commit(storage, remove_all_tokens()).await;
                let barrier_index = storage.log_index();
                let (b_index, _) = finished(exec_b).await;
                finished(add_c).await;

                // THEN
                assert!(still_running(&mut exec_a).await);
                assert!(
                    still_running(&mut barrier).await,
                    "a barrier waits for all earlier logs"
                );
                {
                    let executed = storage.executed.borrow();
                    assert_eq!(executed.prefix(), a_index - 1);
                    assert!(executed.is_executed(b_index));
                    assert!(!executed.is_executed(a_index));
                }
                storage
                    .journal
                    .write_log(&raft::Write::Prune(u64::MAX))
                    .unwrap();
                assert_eq!(
                    storage.prune_index(),
                    a_index - 1,
                    "a log not executed yet is not pruned"
                );

                drop(release);
                finished(exec_a).await;
                finished(barrier).await;
                assert_eq!(storage.executed.borrow().prefix(), barrier_index);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn execute_log_with_more_blocked_dbs_than_workers_should_not_stall_other_dbs() {
                // GIVEN
                let mut test = test_storage("blocked_dbs").await;
                let storage = &mut test.storage;
                let dbs = ["a", "b", "c", "d"];
                for db in dbs {
                    let add = commit(storage, db_add(db)).await;
                    finished(add).await;
                }
                let mut releases = Vec::new();
                for db in &dbs[..3] {
                    releases.push(block_db(storage, db).await);
                }
                let mut blocked = Vec::new();
                for db in &dbs[..3] {
                    blocked.push(commit(storage, insert_node(db, 0)).await);
                }

                // WHEN
                let exec_d = commit(storage, insert_node("d", 0)).await;
                let (_, result) = finished(exec_d).await;

                // THEN
                assert_eq!(inserted_id(result), 1);
                for exec in &mut blocked {
                    assert!(still_running(exec).await);
                }
                drop(releases);
                for exec in blocked {
                    finished(exec).await;
                }
                assert_eq!(storage.executed.borrow().prefix(), storage.log_index());
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn execute_log_of_one_db_should_run_in_commit_order() {
                // GIVEN
                let mut test = test_storage("db_order").await;
                let storage = &mut test.storage;
                let add_a = commit(storage, db_add("a")).await;
                let add_b = commit(storage, db_add("b")).await;
                finished(add_a).await;
                finished(add_b).await;
                let mut execs = Vec::new();

                // WHEN
                for k in 0..30 {
                    execs.push(("a", k, commit(storage, insert_node("a", k)).await));
                    execs.push(("b", k, commit(storage, insert_node("b", k)).await));
                }

                // THEN
                for (db, k, exec) in execs {
                    let (_, result) = finished(exec).await;
                    assert_eq!(inserted_id(result), k as i64 + 1, "{db}: {k}");
                }
                assert_eq!(storage.executed.borrow().prefix(), storage.log_index());
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn execute_log_of_a_user_should_not_wait_for_a_blocked_db() {
                // GIVEN
                let mut test = test_storage("keys_users").await;
                let storage = &mut test.storage;
                let add_a = commit(storage, db_add("a")).await;
                finished(add_a).await;
                let release = block_db(storage, "a").await;
                let mut exec_a = commit(storage, insert_node("a", 0)).await;

                // WHEN
                let add_bob = commit(storage, user_add("bob")).await;
                let logout_bob = commit(
                    storage,
                    crate::action::remove_user_tokens::RemoveUserTokens {
                        user: "bob".to_string(),
                    },
                )
                .await;

                // THEN
                finished(add_bob).await;
                finished(logout_bob).await;
                assert!(still_running(&mut exec_a).await);
                drop(release);
                finished(exec_a).await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn execute_log_copy_should_wait_for_the_writes_to_its_source() {
                // GIVEN
                let mut test = test_storage("keys_copy").await;
                let storage = &mut test.storage;
                let add_a = commit(storage, db_add("a")).await;
                let add_b = commit(storage, db_add("b")).await;
                finished(add_a).await;
                finished(add_b).await;
                let release = block_db(storage, "a").await;
                let exec_a = commit(storage, insert_node("a", 7)).await;

                // WHEN
                let mut copy = commit(
                    storage,
                    crate::action::db_copy::DbCopy {
                        owner: "admin".to_string(),
                        db: "a".to_string(),
                        new_owner: "admin".to_string(),
                        new_db: "c".to_string(),
                        db_type: agdb_api::DbKind::Memory,
                    },
                )
                .await;
                let exec_b = commit(storage, insert_node("b", 0)).await;

                // THEN
                finished(exec_b).await;
                assert!(still_running(&mut copy).await);
                drop(release);
                finished(exec_a).await;
                finished(copy).await;
                let copied = storage.db_pool.pool.read().await[&DbName::new("admin", "c")].clone();
                let node = copied
                    .0
                    .transaction(|t| t.exec(agdb::QueryBuilder::select().ids(1).query()))
                    .unwrap();
                assert_eq!(node.elements[0].values[0].value.to_u64().unwrap(), 7);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn execute_log_after_a_barrier_should_wait_for_it() {
                // GIVEN
                let mut test = test_storage("keys_barrier").await;
                let storage = &mut test.storage;
                let add_a = commit(storage, db_add("a")).await;
                let add_b = commit(storage, db_add("b")).await;
                finished(add_a).await;
                finished(add_b).await;
                let release = block_db(storage, "a").await;
                let exec_a = commit(storage, insert_node("a", 0)).await;
                let mut barrier = commit(storage, remove_all_tokens()).await;

                // WHEN
                let mut exec_b = commit(storage, insert_node("b", 0)).await;
                let mut add_bob = commit(storage, user_add("bob")).await;

                // THEN
                assert!(still_running(&mut barrier).await);
                assert!(still_running(&mut exec_b).await);
                assert!(still_running(&mut add_bob).await);
                drop(release);
                finished(exec_a).await;
                finished(barrier).await;
                finished(exec_b).await;
                finished(add_bob).await;
                assert_eq!(storage.executed.borrow().prefix(), storage.log_index());
            }

            #[tokio::test]
            async fn execute_log_noop_should_execute_as_nothing_and_advance_the_executed_prefix() {
                // GIVEN
                let mut test = test_storage("noop_executes").await;
                let storage = &mut test.storage;

                // WHEN
                let receiver = commit(storage, ClusterAction::Noop).await;
                let (index, result) = finished(receiver).await;

                // THEN
                assert_eq!(index, 1);
                assert!(matches!(result, ClusterActionResult::None));
            }
        }

        mod storage {
            use super::*;

            mod append {
                use super::*;

                #[tokio::test]
                async fn append_crashing_at_any_write_should_keep_the_old_tail_or_store_the_new_log()
                 {
                    for writes in 0.. {
                        // GIVEN
                        let config = Config::new(agdb_api::config_impl::ConfigImpl {
                            data_dir: format!("/append_crash_{writes}"),
                            storage: agdb::StorageConfig {
                                sync_mode: agdb::SyncMode::Strict,
                                ..Default::default()
                            },
                            ..crate::config::default_config()
                        });
                        let mut test = storage_with(&config, Vec::new()).await;
                        let platform = test.storage.db_pool.platform.clone();
                        for index in 1..=3 {
                            test.storage.append(log(index), None).unwrap();
                        }
                        platform.fs.set_io_errors(
                            agplatform::test_platform::test_fs::FsOp::Write,
                            &config.data_dir,
                            std::iter::repeat_n(None, writes)
                                .chain([Some(std::io::ErrorKind::Other)]),
                        );
                        let replacement = Log { term: 2, ..log(2) };

                        // WHEN
                        let appended = test.storage.append(replacement, None);
                        platform.fs.crash();

                        // THEN
                        platform.fs.clear_faults();
                        drop(test);
                        let reopened = crate::cluster_log::new(platform, &config).await.unwrap();
                        let (index, term, _) = reopened.cluster_log().unwrap();
                        if appended.is_ok() {
                            assert_eq!((index, term), (2, 2));
                            break;
                        }
                        assert_eq!((index, term), (3, 1), "a crash at write {writes}");
                    }
                }

                #[tokio::test]
                async fn append_of_a_stored_entry_should_keep_the_entries_after_it() {
                    // GIVEN: e.g. a delayed append of the leader arriving after a log catch-up stored more
                    let mut test = test_storage("append_stored").await;
                    let storage = &mut test.storage;
                    for index in 1..=3 {
                        storage.append(log(index), None).unwrap();
                    }

                    // WHEN
                    storage.append(log(2), None).unwrap();

                    // THEN
                    assert_eq!(storage.log_index(), 3);
                    assert_eq!(storage.cluster_log.cluster_log().unwrap().0, 3);
                }
            }

            mod commit {
                use super::*;

                #[tokio::test]
                async fn commit_failing_cluster_log_should_not_advance_the_commit() {
                    // GIVEN
                    let mut test = test_storage("commit_failing").await;
                    let storage = &mut test.storage;
                    storage.append(log(1), None).unwrap();
                    storage.append(log(2), None).unwrap();
                    for file in [CLUSTER_LOG_FILE.to_string(), format!(".{CLUSTER_LOG_FILE}")] {
                        storage.db_pool.platform.fs.set_io_error(
                            agplatform::test_platform::test_fs::FsOp::Write,
                            format!("/commit_failing/{file}"),
                            std::io::ErrorKind::Other,
                        );
                    }

                    // WHEN
                    let committed = storage.commit(2);

                    // THEN
                    assert!(committed.is_err());
                    assert_eq!(storage.log_commit(), 0);

                    // AND
                    storage.db_pool.platform.fs.clear_faults();
                    storage.commit(2).unwrap();
                    let mut executed = storage.executed.subscribe();
                    tokio::time::timeout(WAIT, executed.wait_for(|e| e.prefix() == 2))
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(storage.log_commit(), 2);
                }
            }

            mod prune {
                use super::*;

                #[tokio::test]
                async fn prune_with_an_uncommitted_log_should_keep_the_commit_for_a_restart() {
                    // GIVEN
                    let mut test = test_storage("prune_commit").await;
                    let storage = &mut test.storage;
                    for _ in 0..3 {
                        let receiver = commit(storage, remove_all_tokens()).await;
                        finished(receiver).await;
                    }
                    storage.append(log(4), None).unwrap();

                    // WHEN
                    storage.journal.write_log(&raft::Write::Prune(3)).unwrap();

                    // THEN
                    let (index, _, restarted_commit) = storage.cluster_log.cluster_log().unwrap();
                    assert_eq!((index, restarted_commit), (4, storage.log_commit()));
                }
            }

            mod abandon_pending {
                use super::*;

                #[tokio::test]
                async fn abandon_pending_should_fail_uncommitted_notifiers_with_service_unavailable()
                 {
                    // GIVEN
                    let mut test = test_storage("abandon_pending").await;
                    let storage = &mut test.storage;
                    let (sender, receiver) = tokio::sync::oneshot::channel();
                    storage.append(log(1), Some(sender)).unwrap();

                    // WHEN
                    storage.abandon_pending();

                    // THEN
                    let error = receiver.await.unwrap().err().unwrap();
                    assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);

                    // AND
                    assert!(storage.journal.exec().notifiers.is_empty());
                }
            }

            mod set_current_term {
                use super::*;

                #[tokio::test]
                async fn set_current_term_should_persist_in_the_cluster_log() {
                    // GIVEN
                    let mut test = test_storage("current_term").await;
                    let storage = &mut test.storage;
                    assert_eq!(storage.current_term(), 0);

                    // WHEN
                    storage.journal.write_log(&raft::Write::Term(5)).unwrap();

                    // THEN
                    assert_eq!(storage.current_term(), 5);
                    assert_eq!(storage.cluster_log.current_term().unwrap(), 5);
                }
            }
        }
    }
}
