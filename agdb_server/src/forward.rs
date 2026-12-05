//! Forwarding to the leader. The leader serves the writes, a follower passes them on and answers
//! with the reply of the leader once it applied the write itself, so a client reads its writes on
//! any node. A node repairing its state, i.e. installing a snapshot or with faulted resources,
//! passes on the reads too. A request is sent again if it could not connect, and a write, which
//! the leader executes once per its id, also if it failed before the reply but did not time out.
//! It fails with 503 if it never reached the leader and 502 if it may have. The admin optimize of
//! the storage of the node itself is served by every node.

mod dedup;

use crate::cluster::base_url;
use crate::cluster::repairing;
use crate::config::Config;
use crate::server_state::ServerPlatform;
use crate::server_state::ServerState;
use agplatform::Clock;
use agplatform::Platform;
use agplatform::Request as _;
use agplatform::RequestOutput;
use agplatform::TransportError;
use agplatform::TransportErrorKind;
use agplatform::interceptor::Sink;
use axum::body::Body;
use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;

const APPLIED_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
const FORWARD_TIMEOUT: Duration = Duration::from_secs(60);
const FORWARD_ATTEMPTS: u32 = 3;
const FORWARD_BACKOFF: Duration = Duration::from_millis(200);
const FORWARD_CHUNKS: usize = 16;

const REDIRECT_PATHS: [&str; 19] = [
    "/add",
    "/backup",
    "/change_password",
    "/clear",
    "/cluster/user/login",
    "/cluster/user/logout",
    "/cluster/admin/user/logout_all",
    "/convert",
    "/copy",
    "/delete",
    "/exec_mut",
    "/optimize",
    "/public",
    "/remove",
    "/rename",
    "/restore",
    "/rollback",
    "/save",
    "/trim",
];

type Chunks = tokio::sync::mpsc::Receiver<std::io::Result<bytes::Bytes>>;

pub(crate) struct Forward<P> {
    pub(crate) dedup: dedup::Dedup<P>,
    platform: Arc<P>,
    base_urls: Vec<String>,
    base_path: String,
}

struct ForwardSink {
    head: Option<oneshot::Sender<agplatform::Result<(u16, HeaderMap)>>>,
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

impl<P: ServerPlatform> Forward<P> {
    pub(crate) fn new(platform: Arc<P>, config: &Config) -> Self {
        Self {
            dedup: dedup::Dedup::new(platform.clone()),
            platform,
            base_urls: config.cluster.iter().map(|a| base_url(a)).collect(),
            base_path: config.basepath.clone(),
        }
    }

    pub(crate) fn base_url(&self, node: usize) -> &str {
        &self.base_urls[node]
    }

    /// Sends the request to `node` and streams back its response.
    #[allow(clippy::result_large_err)]
    pub(crate) async fn forward(
        &self,
        node: usize,
        request: Request,
        local_index: usize,
        body_limit: usize,
        id: Option<&str>,
    ) -> Result<Response, Response> {
        let (parts, body) = request.into_parts();
        let path_query = parts
            .uri
            .path_and_query()
            .ok_or(error_response(StatusCode::BAD_REQUEST, ""))?;
        let path = path_query.as_str();
        let path = path.strip_prefix(&self.base_path).unwrap_or(path);
        let url = format!("{}{path}", self.base_url(node));
        let mut headers = HeaderMap::new();
        headers.insert("forwarded-by", local_index.into());

        if let Some(id) = id
            && let Ok(id) = id.parse()
        {
            headers.insert(dedup::FORWARD_ID, id);
        }

        for name in ["authorization", "content-type", "user-agent"] {
            if let Some(value) = parts.headers.get(name) {
                headers.insert(name, value.clone());
            }
        }

        let body = axum::body::to_bytes(body, body_limit).await.map_err(|e| {
            let too_large = is_too_large(&e);
            let status = if too_large {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            error_response(status, &format!("failed to read request body: {e}"))
        })?;
        let client = self
            .platform
            .request()
            .client()
            .map_err(|e| error_response(StatusCode::SERVICE_UNAVAILABLE, &error_chain(&e)))?;
        let mut attempt = 1;

        let (status, mut response_headers, response_body) = loop {
            let builder = client
                .request(parts.method.clone(), &url)
                .headers(headers.clone())
                .timeout(FORWARD_TIMEOUT)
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

                    let kind = e.source_as::<TransportError>().map(TransportError::kind);
                    let connect = kind == Some(TransportErrorKind::Connect);
                    let again =
                        connect || (id.is_some() && kind == Some(TransportErrorKind::Other));

                    if again && attempt < FORWARD_ATTEMPTS {
                        crate::warn!(
                            "[{local_index}] Forward to the leader failed (attempt {attempt}/{FORWARD_ATTEMPTS}): {}",
                            error_chain(&e)
                        );
                        self.platform.clock().sleep(FORWARD_BACKOFF * attempt).await;
                        attempt += 1;
                    } else if connect {
                        return Err(error_response(
                            StatusCode::SERVICE_UNAVAILABLE,
                            &format!("forward to leader failed to connect: {}", error_chain(&e)),
                        ));
                    } else {
                        return Err(error_response(
                            StatusCode::BAD_GATEWAY,
                            &format!("forward to leader failed: {}", error_chain(&e)),
                        ));
                    }
                }
            }
        };

        let mut response = Response::builder().status(status);

        if let Some(headers) = response.headers_mut() {
            std::mem::swap(headers, &mut response_headers)
        }

        response
            .body(response_body)
            .map_err(|e| error_response(StatusCode::BAD_GATEWAY, &e.to_string()))
    }

    /// Sends `builder` and returns the status and headers of its 2xx response once they
    /// arrived, its body following in the channel. A failure of the body ends the channel
    /// with an error.
    async fn send_streamed(
        &self,
        builder: agplatform::reqwest::RequestBuilder,
    ) -> agplatform::Result<(u16, HeaderMap, Chunks)> {
        let (head_sender, head_receiver) = oneshot::channel();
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

        head_receiver
            .await
            .map_err(agplatform::Error::other)
            .flatten()
            .map(|(status, headers)| (status, headers, body_receiver))
    }
}

fn is_redirect_path(request: &Request) -> bool {
    let path = request.uri().path();

    !path.ends_with("/admin/optimize")
        && REDIRECT_PATHS.iter().any(|pattern| path.ends_with(pattern))
        || (path.ends_with("/logout") && path.contains("/cluster/admin/user/"))
        // Setting and clearing it are writes, getting it is not.
        || (path.ends_with("/user/home_dashboard") && request.method() != Method::GET)
}

pub(crate) async fn forward_to_leader<P: ServerPlatform>(
    state: State<ServerState<P>>,
    request: Request,
    next: Next,
) -> Response {
    let body_limit = state.config.request_body_limit as usize;
    let cluster = &state.cluster;
    let status = cluster.status();
    let leader = status.leader.map(|leader| leader as usize);
    let path = request.uri().path();
    let served_locally = path.ends_with("/cluster")
        || path.ends_with("/cluster/status")
        || path.contains("/api/v1/cluster/snapshot/");

    if !served_locally
        && repairing(&status)
        && let Some(leader) = leader
        && leader != cluster.index
    {
        return cluster
            .forward
            .forward(leader, request, cluster.index, body_limit, None)
            .await
            .unwrap_or_else(|r| r);
    }

    if is_redirect_path(&request) {
        match leader {
            Some(leader) if leader != cluster.index => {
                let id = uuid::Uuid::new_v4().to_string();
                let mut response = cluster
                    .forward
                    .forward(leader, request, cluster.index, body_limit, Some(&id))
                    .await
                    .unwrap_or_else(|r| r);

                if response.status().is_success()
                    && let Some(index) = response.headers_mut().remove("commit-index")
                    && let Ok(index) = index.to_str()
                    && let Ok(index) = index.parse::<u64>()
                    && !cluster.applied(index, APPLIED_WAIT_TIMEOUT).await
                {
                    crate::warn!(
                        "[{}] Timed out waiting for the local apply of {index} (applied: {})",
                        cluster.index,
                        cluster.status().applied
                    );
                }

                return response;
            }
            Some(_) => {}
            None => {
                return error_response(StatusCode::SERVICE_UNAVAILABLE, "cluster is not ready yet");
            }
        }
    }

    match request
        .headers()
        .get(dedup::FORWARD_ID)
        .and_then(|id| id.to_str().ok())
    {
        Some(id) => {
            cluster
                .forward
                .dedup
                .run(id.to_string(), request, next)
                .await
        }
        None => next.run(request).await,
    }
}

fn error_response(status: StatusCode, message: &str) -> Response {
    let mut response = Response::new(Body::from(message.to_string()));
    *response.status_mut() = status;
    response
}

fn is_too_large(error: &impl std::error::Error) -> bool {
    let mut source = error.source();

    while let Some(e) = source {
        if e.is::<http_body_util::LengthLimitError>() {
            return true;
        }
        source = e.source();
    }

    false
}

fn error_chain(error: &impl std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();

    while let Some(e) = source {
        message.push_str(": ");
        message.push_str(&e.to_string());
        source = e.source();
    }

    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utilities::until;
    use agdb_api::config_impl::ConfigImpl;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_platform;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    const URL: &str = "http://localhost:3001/api/v1/db/alice/db/add?db_type=memory";

    fn forwarder(platform: &Arc<TestPlatform>) -> Forward<TestPlatform> {
        let config: Config = Arc::new(ConfigImpl {
            cluster: vec!["localhost:3000".to_string(), "localhost:3001/".to_string()],
            basepath: "/base".to_string(),
            ..crate::config::default_config()
        });
        Forward::new(platform.clone(), &config)
    }

    fn request(body: Body) -> Request {
        Request::builder()
            .method(Method::POST)
            .uri("/base/api/v1/db/alice/db/add?db_type=memory")
            .header("authorization", "Bearer token")
            .header("x-other", "dropped")
            .body(body)
            .unwrap()
    }

    fn output(status: u16, body: &str) -> RequestOutput {
        RequestOutput {
            success: (200..300).contains(&status),
            status,
            body: body.as_bytes().to_vec(),
            ..Default::default()
        }
    }

    async fn forwarded(platform: &Arc<TestPlatform>, body: Body, limit: usize) -> Response {
        forwarder(platform)
            .forward(1, request(body), 0, limit, None)
            .await
            .unwrap_or_else(|r| r)
    }

    async fn forwarded_write(platform: &Arc<TestPlatform>) -> Response {
        let pending = {
            let platform = platform.clone();
            tokio::spawn(async move {
                forwarder(&platform)
                    .forward(1, request(Body::empty()), 0, 1024, Some("id"))
                    .await
                    .unwrap_or_else(|r| r)
            })
        };

        while !pending.is_finished() {
            if platform.clock.sleepers() > 0 {
                platform.clock.advance(FORWARD_BACKOFF * FORWARD_ATTEMPTS);
            }
            tokio::task::yield_now().await;
        }

        pending.await.unwrap()
    }

    async fn text(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    mod forward_sink {
        use super::*;

        mod sink {
            use super::*;

            mod head {
                use super::*;

                #[tokio::test]
                async fn head_should_deliver_only_the_first_response_head() {
                    let (head, received) = oneshot::channel();
                    let (body, _receiver) = tokio::sync::mpsc::channel(1);
                    let mut sink = ForwardSink {
                        head: Some(head),
                        body,
                    };
                    sink.head(&output(201, "")).await.unwrap();
                    sink.head(&output(503, "")).await.unwrap();
                    assert_eq!(received.await.unwrap().unwrap().0, 201);
                }
            }

            mod write {
                use super::*;

                #[tokio::test]
                async fn write_after_the_response_is_dropped_should_fail() {
                    // GIVEN
                    let (body, receiver) = tokio::sync::mpsc::channel(1);
                    let mut sink = ForwardSink { head: None, body };
                    drop(receiver);

                    // WHEN
                    let error = sink.write((), b"chunk").await.unwrap_err();

                    // THEN
                    assert_eq!(error.description(), "forwarded response dropped");
                }
            }
        }
    }

    mod forward_to_leader {
        use super::*;
        use crate::action::db_add::DbAdd;
        use crate::action::db_exec::DbExec;
        use crate::cluster::tests::local_cluster;
        use agdb::QueryBuilder;
        use agdb_api::DbKind;
        use agdb_api::Queries;
        use agplatform::test_platform::test_fs::FsOp;
        use tower::ServiceExt;

        async fn local() -> &'static str {
            "local"
        }

        #[tokio::test]
        async fn forward_to_leader_should_release_committed_responses_after_apply_or_timeout() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let follower = &nodes[1];
            let router = axum::Router::new()
                .route("/api/v1/db/{owner}/{db}/add", axum::routing::post(local))
                .layer(axum::middleware::from_fn_with_state(
                    follower.clone(),
                    forward_to_leader::<TestPlatform>,
                ))
                .with_state(follower.clone());
            let request = || {
                Request::post("/api/v1/db/alice/db/add")
                    .body(Body::empty())
                    .unwrap()
            };
            let reply_at = |index: u64| {
                let mut committed = output(201, "committed");
                committed.headers.insert("commit-index", index.into());
                follower.platform.request.set_response("", committed);
            };

            // WHEN
            reply_at(follower.cluster.status().applied);
            let response =
                tokio::time::timeout(Duration::from_secs(5), router.clone().oneshot(request()))
                    .await
                    .unwrap()
                    .unwrap();

            // THEN
            assert_eq!(response.status(), StatusCode::CREATED);
            assert!(!response.headers().contains_key("commit-index"));
            assert_eq!(text(response).await, "committed");

            // WHEN
            let _guard = crate::logger::LEVEL_LOCK.lock().await;
            let level = crate::logger::current_level();
            crate::logger::set_level(agdb_api::LogLevelFilter::Warn);
            reply_at(u64::MAX);
            let earlier_calls = follower.platform.request.call_details().len();
            let response = tokio::spawn(router.oneshot(request()));
            until(async || follower.platform.request.call_details().len() > earlier_calls).await;
            assert!(!response.is_finished());
            until(async || {
                follower.platform.clock.advance(APPLIED_WAIT_TIMEOUT);
                response.is_finished()
            })
            .await;
            let response = response.await.unwrap().unwrap();
            crate::logger::set_level(level);

            // THEN
            assert_eq!(response.status(), StatusCode::CREATED);
            assert!(!response.headers().contains_key("commit-index"));
            assert_eq!(text(response).await, "committed");
        }

        #[tokio::test]
        async fn forward_to_leader_of_a_write_without_a_leader_should_be_unavailable() {
            // GIVEN
            let state = crate::server_state::test_state_with(ConfigImpl {
                data_dir: "/data".to_string(),
                cluster: ["localhost:3000", "localhost:3001", "localhost:3002"]
                    .map(str::to_string)
                    .to_vec(),
                ..crate::config::default_config()
            })
            .await;
            let router = axum::Router::new()
                .route("/api/v1/db/{owner}/{db}/add", axum::routing::post(local))
                .route("/api/v1/status", axum::routing::get(local))
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    forward_to_leader::<TestPlatform>,
                ))
                .with_state(state);

            // WHEN
            let response = router
                .clone()
                .oneshot(
                    Request::post("/api/v1/db/alice/db/add")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            // THEN
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(text(response).await, "cluster is not ready yet");
            let response = router
                .oneshot(Request::get("/api/v1/status").body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(text(response).await, "local");
        }

        fn executing<F, R>(
            state: &ServerState<TestPlatform>,
            reply: F,
        ) -> (axum::Router, Arc<AtomicUsize>)
        where
            F: Fn() -> R + Clone + Send + Sync + 'static,
            R: Future + Send,
            R::Output: axum::response::IntoResponse,
        {
            let executed = Arc::new(AtomicUsize::new(0));
            let counter = executed.clone();
            let router = axum::Router::new()
                .route(
                    "/api/v1/test",
                    axum::routing::post(move || {
                        let counter = counter.clone();
                        let reply = reply.clone();
                        async move {
                            counter.fetch_add(1, Ordering::SeqCst);
                            reply().await
                        }
                    }),
                )
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    forward_to_leader::<TestPlatform>,
                ))
                .with_state(state.clone());
            (router, executed)
        }

        fn sent(id: &str, token: &str) -> Request {
            Request::post("/api/v1/test")
                .header(dedup::FORWARD_ID, id)
                .header("authorization", token)
                .body(Body::empty())
                .unwrap()
        }

        async fn answered(router: &axum::Router, id: &str, token: &str) -> Response {
            router.clone().oneshot(sent(id, token)).await.unwrap()
        }

        #[tokio::test]
        async fn forward_to_leader_of_a_request_sent_again_under_its_id_should_execute_it_once() {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let (router, executed) = executing(&state, || async { b"done".to_vec() });

            // WHEN
            let first = answered(&router, "id", "Bearer a").await;
            let again = answered(&router, "id", "Bearer a").await;

            // THEN
            assert_eq!(executed.load(Ordering::SeqCst), 1);
            assert_eq!(
                (first.status(), again.status()),
                (StatusCode::OK, StatusCode::OK)
            );
            assert_eq!(
                (text(first).await, text(again).await),
                ("done".into(), "done".into())
            );
        }

        #[tokio::test]
        async fn forward_to_leader_of_a_request_dropped_before_its_reply_should_answer_it_sent_again()
         {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let release = Arc::new(tokio::sync::Notify::new());
            let gate = release.clone();
            let (router, executed) = executing(&state, move || {
                let gate = gate.clone();
                async move {
                    gate.notified().await;
                    b"done".to_vec()
                }
            });
            let dropped = tokio::spawn(router.clone().oneshot(sent("id", "Bearer a")));
            until(async || executed.load(Ordering::SeqCst) == 1).await;
            dropped.abort();
            state
                .platform
                .clock
                .advance(dedup::RETENTION + Duration::from_millis(1));

            // WHEN
            let again = {
                let router = router.clone();
                tokio::spawn(async move { answered(&router, "id", "Bearer a").await })
            };
            release.notify_one();
            let again = again.await.unwrap();

            // THEN
            assert_eq!(executed.load(Ordering::SeqCst), 1);
            assert_eq!(again.status(), StatusCode::OK);
            assert_eq!(text(again).await, "done");
        }

        #[tokio::test]
        async fn forward_to_leader_of_a_request_sent_again_after_the_retention_should_execute_it_again()
         {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let (router, executed) = executing(&state, || async { b"done".to_vec() });
            answered(&router, "id", "Bearer a").await;

            // WHEN
            state
                .platform
                .clock
                .advance(dedup::RETENTION + Duration::from_millis(1));
            answered(&router, "id", "Bearer a").await;

            // THEN
            assert_eq!(executed.load(Ordering::SeqCst), 2);
        }

        #[tokio::test]
        async fn forward_to_leader_of_an_id_sent_with_another_authorization_should_execute_it_again()
         {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let (router, executed) = executing(&state, || async { b"done".to_vec() });
            answered(&router, "id", "Bearer a").await;

            // WHEN
            answered(&router, "id", "Bearer b").await;

            // THEN
            assert_eq!(executed.load(Ordering::SeqCst), 2);
        }

        #[tokio::test]
        async fn forward_to_leader_of_a_reply_over_the_kept_size_sent_again_should_be_a_bad_gateway()
         {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let (router, executed) =
                executing(&state, || async { vec![b'a'; dedup::KEPT_BYTES + 1] });
            let first = answered(&router, "id", "Bearer a").await;

            // WHEN
            let again = answered(&router, "id", "Bearer a").await;

            // THEN
            assert_eq!(executed.load(Ordering::SeqCst), 1);
            assert_eq!(text(first).await.len(), dedup::KEPT_BYTES + 1);
            assert_eq!(again.status(), StatusCode::BAD_GATEWAY);
        }

        #[tokio::test]
        async fn forward_to_leader_of_an_interrupted_reply_should_keep_the_same_gateway_error() {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let (router, executed) = executing(&state, || async {
                Response::new(Body::from_stream(futures::stream::iter([Err::<
                    axum::body::Bytes,
                    _,
                >(
                    std::io::Error::other("reply interrupted"),
                )])))
            });

            // WHEN
            let first = answered(&router, "id", "Bearer a").await;
            let repeated = answered(&router, "id", "Bearer a").await;

            // THEN
            assert_eq!(executed.load(Ordering::SeqCst), 1);
            assert_eq!(first.status(), StatusCode::BAD_GATEWAY);
            assert_eq!(repeated.status(), StatusCode::BAD_GATEWAY);
            let message = text(first).await;
            assert!(message.contains("reply interrupted"), "{message}");
            assert_eq!(text(repeated).await, message);
        }

        #[tokio::test]
        async fn forward_to_leader_of_a_panicking_handler_should_fail_every_waiting_request() {
            async fn fail_after_release(gate: Arc<tokio::sync::Notify>) {
                gate.notified().await;
                panic!("forwarded handler failed");
            }

            // GIVEN
            let state = crate::server_state::test_state().await;
            let release = Arc::new(tokio::sync::Notify::new());
            let gate = release.clone();
            let (router, executed) = executing(&state, move || fail_after_release(gate.clone()));
            let first = {
                let router = router.clone();
                tokio::spawn(async move { answered(&router, "id", "Bearer a").await })
            };
            until(async || executed.load(Ordering::SeqCst) == 1).await;
            let mut repeated = std::pin::pin!(answered(&router, "id", "Bearer a"));

            // WHEN
            let waiting =
                std::future::poll_fn(|cx| std::task::Poll::Ready(repeated.as_mut().poll(cx))).await;
            assert!(waiting.is_pending());
            release.notify_one();
            let first = first.await.unwrap();
            let repeated = repeated.await;

            // THEN
            assert_eq!(executed.load(Ordering::SeqCst), 1);
            assert_eq!(first.status(), StatusCode::BAD_GATEWAY);
            assert_eq!(repeated.status(), StatusCode::BAD_GATEWAY);
            assert!(
                text(first)
                    .await
                    .contains("may or may not have been executed")
            );
            assert!(
                text(repeated)
                    .await
                    .contains("may or may not have been executed")
            );
        }

        #[tokio::test]
        async fn forward_to_leader_of_the_admin_optimize_should_serve_it_locally() {
            // GIVEN
            let state = crate::server_state::test_state_with(ConfigImpl {
                data_dir: "/data".to_string(),
                cluster: ["localhost:3000", "localhost:3001", "localhost:3002"]
                    .map(str::to_string)
                    .to_vec(),
                ..crate::config::default_config()
            })
            .await;
            let router = axum::Router::new()
                .route(
                    "/api/v1/admin/optimize",
                    axum::routing::post(|| async { "served" }),
                )
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    forward_to_leader::<TestPlatform>,
                ))
                .with_state(state);

            // WHEN
            let response = router
                .oneshot(
                    Request::post("/api/v1/admin/optimize")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            // THEN
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(text(response).await, "served");
        }

        async fn repairing_follower() -> ServerState<TestPlatform> {
            let nodes = local_cluster(3).await;
            nodes[0]
                .cluster
                .exec(DbAdd {
                    owner: "admin".into(),
                    db: "db".into(),
                    db_type: DbKind::Mapped,
                })
                .await
                .unwrap();
            let follower = nodes[1].clone();
            follower.platform.fs.set_io_error(
                FsOp::Write,
                "/data/admin",
                std::io::ErrorKind::Other,
            );
            nodes[0]
                .cluster
                .exec(DbExec {
                    user: "admin".into(),
                    owner: "admin".into(),
                    db: "db".into(),
                    queries: Queries(vec![QueryBuilder::insert().nodes().count(1).query().into()]),
                })
                .await
                .unwrap();
            until(async || repairing(&follower.cluster.status())).await;
            follower
        }

        #[tokio::test]
        async fn forward_to_leader_reads_while_repairing_should_use_the_leader() {
            // GIVEN
            let follower = &repairing_follower().await;
            follower
                .platform
                .request
                .set_response("", output(200, "leader"));
            let router = axum::Router::new()
                .route("/api/v1/db/list", axum::routing::get(local))
                .layer(axum::middleware::from_fn_with_state(
                    follower.clone(),
                    forward_to_leader::<TestPlatform>,
                ))
                .with_state(follower.clone());

            // WHEN
            let response = router
                .oneshot(Request::get("/api/v1/db/list").body(Body::empty()).unwrap())
                .await
                .unwrap();

            // THEN
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(text(response).await, "leader");
            let call = &follower.platform.request.call_details()[0];
            assert_eq!(call.url, "http://node0:3000/api/v1/db/list");
            assert_eq!(call.headers["forwarded-by"], "1");
        }

        #[tokio::test]
        async fn forward_to_leader_of_the_cluster_routes_while_repairing_should_serve_them_locally()
        {
            // GIVEN
            let follower = repairing_follower().await;
            let paths = [
                "/api/v1/cluster",
                "/api/v1/cluster/status",
                "/api/v1/cluster/snapshot/9",
            ];
            let router = paths
                .iter()
                .fold(axum::Router::new(), |router, path| {
                    router.route(path, axum::routing::get(|| async { "follower" }))
                })
                .layer(axum::middleware::from_fn_with_state(
                    follower.clone(),
                    forward_to_leader::<TestPlatform>,
                ))
                .with_state(follower.clone());

            // WHEN
            let mut texts = vec![];

            for path in paths {
                let response = router
                    .clone()
                    .oneshot(Request::get(path).body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                texts.push(text(response).await);
            }

            // THEN
            assert_eq!(texts, vec!["follower"; 3]);
            assert!(follower.platform.request.call_details().is_empty());
        }
    }

    mod forward {
        use super::*;

        #[allow(clippy::module_inception)]
        mod forward {
            use super::*;

            #[tokio::test]
            async fn forward_with_an_authority_only_uri_should_be_bad_request() {
                let platform = Arc::new(test_platform());
                let request = Request::builder()
                    .method(Method::CONNECT)
                    .uri("localhost:3001")
                    .body(Body::empty())
                    .unwrap();

                let response = forwarder(&platform)
                    .forward(1, request, 0, 1024, None)
                    .await
                    .unwrap_err();

                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                assert!(platform.request.call_details().is_empty());
            }

            #[tokio::test]
            async fn forward_should_stream_the_response_of_the_node() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let mut ok = output(201, "");
                ok.headers.insert("commit-index", 5.into());
                platform
                    .request
                    .set_chunks("", ok, [b"ab".to_vec(), b"c".to_vec()]);

                // WHEN
                let response = forwarded(&platform, Body::from("body"), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::CREATED);
                assert_eq!(response.headers()["commit-index"], "5");
                assert_eq!(text(response).await, "abc");
                let call = &platform.request.call_details()[0];
                assert_eq!(call.url, URL);
                assert_eq!(call.headers["forwarded-by"], "0");
                assert_eq!(call.headers["authorization"], "Bearer token");
                assert!(!call.headers.contains_key("x-other"));
                assert_eq!(call.body, b"body");
            }

            #[tokio::test]
            async fn forward_of_an_error_status_should_answer_with_it() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.request.set_response("", output(409, "exists"));

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::CONFLICT);
                assert_eq!(text(response).await, "exists");
            }

            #[tokio::test]
            async fn forward_of_an_invalid_status_should_be_a_bad_gateway() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.request.set_response("", output(1000, ""));

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
            }

            #[tokio::test]
            async fn forward_failing_to_connect_should_retry_and_then_be_unavailable() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform
                    .request
                    .set_transport_error("", TransportErrorKind::Connect);
                let pending = {
                    let platform = platform.clone();
                    tokio::spawn(async move { forwarded(&platform, Body::empty(), 1024).await })
                };

                // WHEN
                for _ in 1..FORWARD_ATTEMPTS {
                    until(async || platform.clock.sleepers() > 0).await;
                    platform.clock.advance(FORWARD_BACKOFF * FORWARD_ATTEMPTS);
                }
                let response = pending.await.unwrap();

                // THEN
                assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(platform.request.calls().len(), FORWARD_ATTEMPTS as usize);
                assert!(
                    text(response)
                        .await
                        .starts_with("forward to leader failed to connect: ")
                );
            }

            #[tokio::test]
            async fn forward_of_another_transport_error_should_be_a_bad_gateway() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform
                    .request
                    .set_transport_error("", TransportErrorKind::Timeout);

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
                assert_eq!(platform.request.calls().len(), 1);
                assert!(
                    text(response)
                        .await
                        .starts_with("forward to leader failed: ")
                );
            }

            #[tokio::test]
            async fn forward_of_a_write_failing_before_its_reply_should_send_it_again_under_its_id()
            {
                // GIVEN
                let platform = Arc::new(test_platform());
                let calls = AtomicUsize::new(0);
                platform
                    .request
                    .set_transport_error("", TransportErrorKind::Other);
                platform.request.set_response_if(
                    move |_| calls.fetch_add(1, Ordering::SeqCst) > 0,
                    output(201, "done"),
                );

                // WHEN
                let response = forwarded_write(&platform).await;

                // THEN
                assert_eq!(response.status(), StatusCode::CREATED);
                assert_eq!(text(response).await, "done");
                let ids: Vec<_> = platform
                    .request
                    .call_details()
                    .iter()
                    .map(|call| call.headers[dedup::FORWARD_ID].clone())
                    .collect();
                assert_eq!(ids, vec!["id", "id"]);
            }

            #[tokio::test]
            async fn forward_of_a_write_failing_before_its_reply_every_time_should_be_a_bad_gateway()
             {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform
                    .request
                    .set_transport_error("", TransportErrorKind::Other);

                // WHEN
                let response = forwarded_write(&platform).await;

                // THEN
                assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
                assert_eq!(platform.request.calls().len(), FORWARD_ATTEMPTS as usize);
                assert!(
                    text(response)
                        .await
                        .starts_with("forward to leader failed: ")
                );
            }

            #[tokio::test]
            async fn forward_of_a_write_timing_out_should_be_a_bad_gateway() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform
                    .request
                    .set_transport_error("", TransportErrorKind::Timeout);

                // WHEN
                let response = forwarded_write(&platform).await;

                // THEN
                assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
                assert_eq!(platform.request.calls().len(), 1);
            }

            #[tokio::test]
            async fn forward_of_a_read_failing_before_its_reply_should_be_a_bad_gateway() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform
                    .request
                    .set_transport_error("", TransportErrorKind::Other);

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
                assert_eq!(platform.request.calls().len(), 1);
                assert!(
                    !platform.request.call_details()[0]
                        .headers
                        .contains_key(dedup::FORWARD_ID)
                );
            }

            #[tokio::test]
            async fn forward_without_a_client_should_be_unavailable() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.request.set_client_failure(true);

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            }

            #[tokio::test]
            async fn forward_of_a_body_over_the_limit_should_be_too_large() {
                // GIVEN
                let platform = Arc::new(test_platform());

                // WHEN
                let response = forwarded(&platform, Body::from("body"), 1).await;

                // THEN
                assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
                assert!(platform.request.calls().is_empty());
            }

            #[tokio::test]
            async fn forward_of_a_failing_body_should_be_a_bad_request() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let body = Body::from_stream(futures::stream::iter([Err::<bytes::Bytes, _>(
                    std::io::Error::other("lost"),
                )]));

                // WHEN
                let response = forwarded(&platform, body, 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                assert!(text(response).await.contains("lost"));
            }

            #[tokio::test]
            async fn forward_of_an_interrupted_response_should_fail_its_body() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.request.set_interrupted(
                    "",
                    output(200, ""),
                    [b"ab".to_vec()],
                    TransportErrorKind::Other,
                );

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::OK);
                let body = axum::body::to_bytes(response.into_body(), usize::MAX).await;
                assert!(body.is_err());
            }
        }
    }
}
