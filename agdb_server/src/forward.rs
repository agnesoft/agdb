//! Forwarding to the leader. The leader serves the writes, a follower passes them on and answers
//! with the reply of the leader once it applied the write itself, so a client reads its writes on
//! any node. A node repairing its state, i.e. installing a snapshot, with faulted resources or
//! resynced by the leader, passes on the reads too. A request is sent again only if it could not
//! connect. It fails with 503 if it never reached the leader and 520 if it may have. The hop-by-hop
//! headers of the reply of the leader are not passed on. A request with a body other than a login
//! is passed on only with a token valid on the node, or with any token on a node that repairs its
//! state or has not applied its log. The admin optimize of the storage of the node itself is served
//! by every node.

use crate::cluster::base_url;
use crate::config::Config;
use crate::error_code::ErrorCode;
use crate::server_state::ServerPlatform;
use crate::server_state::ServerState;
use crate::user_id::UserId;
use agplatform::Clock;
use agplatform::Platform;
use agplatform::Request as _;
use agplatform::RequestOutput;
use agplatform::TransportError;
use agplatform::TransportErrorKind;
use agplatform::interceptor::Sink;
use axum::body::Body;
use axum::body::HttpBody as _;
use axum::extract::FromRequestParts as _;
use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::middleware::Next;
use axum::response::IntoResponse as _;
use axum::response::Response;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;

const APPLIED_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
const FORWARD_TIMEOUT: Duration = Duration::from_secs(60);
const FORWARD_ATTEMPTS: u32 = 3;
const FORWARD_BACKOFF: Duration = Duration::from_millis(200);
const FORWARD_CHUNKS: usize = 16;

const HOP_BY_HOP_HEADERS: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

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

const NODE_PATHS: [&str; 2] = ["/api/v1/admin/backup", "/api/v1/admin/optimize"];

type Chunks = tokio::sync::mpsc::Receiver<std::io::Result<bytes::Bytes>>;

pub(crate) struct Forward<P> {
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

                    let connect = e.source_as::<TransportError>().map(TransportError::kind)
                        == Some(TransportErrorKind::Connect);

                    if connect && attempt < FORWARD_ATTEMPTS {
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
                            ErrorCode::UnknownOutcome.into(),
                            &format!("forward to leader failed: {}", error_chain(&e)),
                        ));
                    }
                }
            }
        };

        for name in HOP_BY_HOP_HEADERS {
            response_headers.remove(name);
        }

        let mut response = Response::builder().status(status);

        if let Some(headers) = response.headers_mut() {
            std::mem::swap(headers, &mut response_headers)
        }

        response
            .body(response_body)
            .map_err(|e| error_response(ErrorCode::UnknownOutcome.into(), &e.to_string()))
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

        let (status, headers) = head_receiver.await.map_err(agplatform::Error::other)??;

        Ok((status, headers, body_receiver))
    }
}

fn is_redirect_path(request: &Request) -> bool {
    let path = request.uri().path();

    !NODE_PATHS.iter().any(|node| path.ends_with(node))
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
    let route = cluster.route();
    let leader = route.leader.map(|leader| leader as usize);
    let path = request.uri().path();
    let served_locally = path.ends_with("/cluster")
        || path.ends_with("/cluster/status")
        || path.ends_with("/api/v1/admin/status")
        || path.contains("/api/v1/cluster/snapshot/");

    if !served_locally
        && route.repairing
        && let Some(leader) = leader
        && leader != cluster.index
    {
        let request = match authorized(&state, request, route.behind).await {
            Ok(request) => request,
            Err(response) => return response,
        };
        return cluster
            .forward
            .forward(leader, request, cluster.index, body_limit)
            .await
            .unwrap_or_else(|r| r);
    }

    if is_redirect_path(&request) {
        match leader {
            Some(leader) if leader != cluster.index => {
                let request = match authorized(&state, request, route.behind).await {
                    Ok(request) => request,
                    Err(response) => return response,
                };
                let mut response = cluster
                    .forward
                    .forward(leader, request, cluster.index, body_limit)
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

    next.run(request).await
}

#[allow(clippy::result_large_err)]
async fn authorized<P: ServerPlatform>(
    state: &ServerState<P>,
    request: Request,
    behind: bool,
) -> Result<Request, Response> {
    if request.body().size_hint().upper() == Some(0)
        || request.uri().path().ends_with("/login")
        || (behind && request.headers().contains_key(header::AUTHORIZATION))
    {
        return Ok(request);
    }

    let (mut parts, body) = request.into_parts();

    match UserId::from_request_parts(&mut parts, state).await {
        Err(e) if e.status == StatusCode::UNAUTHORIZED => Err(e.into_response()),
        _ => Ok(Request::from_parts(parts, body)),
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
    use crate::cluster::repairing;
    use crate::utilities::until;
    use agdb_api::config_impl::ConfigImpl;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_platform;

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
            .forward(1, request(body), 0, limit)
            .await
            .unwrap_or_else(|r| r)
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

        fn exec_mut_router(follower: &ServerState<TestPlatform>) -> axum::Router {
            axum::Router::new()
                .route(
                    "/api/v1/db/{owner}/{db}/exec_mut",
                    axum::routing::post(local),
                )
                .route("/api/v1/cluster/user/login", axum::routing::post(local))
                .layer(axum::middleware::from_fn_with_state(
                    follower.clone(),
                    forward_to_leader::<TestPlatform>,
                ))
                .with_state(follower.clone())
        }

        fn exec_mut(token: Option<&str>) -> Request {
            let request = Request::post("/api/v1/db/alice/db/exec_mut");
            let request = match token {
                Some(token) => request.header("authorization", format!("Bearer {token}")),
                None => request,
            };
            request.body(Body::from("[]")).unwrap()
        }

        #[tokio::test]
        async fn forward_to_leader_of_a_body_without_a_valid_token_should_be_unauthorized() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let follower = &nodes[1];
            until(async || {
                let status = follower.cluster.status();
                status.applied == status.last.index
            })
            .await;
            let router = exec_mut_router(follower);

            for token in [None, Some("unknown")] {
                // WHEN
                let response = router.clone().oneshot(exec_mut(token)).await.unwrap();

                // THEN
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{token:?}");
            }
            assert!(follower.platform.request.call_details().is_empty());
        }

        #[tokio::test]
        async fn forward_to_leader_of_a_body_with_a_valid_token_should_forward_it() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let follower = &nodes[1];
            let admin = follower.server_db.user_id("admin").await.unwrap();
            follower
                .server_db
                .save_token(admin, "token", "agent".into(), "session".into())
                .await
                .unwrap();
            follower
                .platform
                .request
                .set_response("", output(200, "leader"));

            // WHEN
            let response = exec_mut_router(follower)
                .oneshot(exec_mut(Some("token")))
                .await
                .unwrap();

            // THEN
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(text(response).await, "leader");
            assert_eq!(follower.platform.request.call_details().len(), 1);
        }

        #[tokio::test]
        async fn forward_to_leader_of_a_login_without_a_token_should_forward_it() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let follower = &nodes[1];
            follower
                .platform
                .request
                .set_response("", output(200, "leader"));

            // WHEN
            let response = exec_mut_router(follower)
                .oneshot(
                    Request::post("/api/v1/cluster/user/login")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();

            // THEN
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(text(response).await, "leader");
            assert_eq!(follower.platform.request.call_details().len(), 1);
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
                    files: None,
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
        async fn forward_to_leader_of_a_body_without_a_token_while_repairing_should_be_unauthorized()
         {
            // GIVEN
            let follower = &repairing_follower().await;
            let router = axum::Router::new()
                .route("/api/v1/db/{owner}/{db}/exec", axum::routing::post(local))
                .layer(axum::middleware::from_fn_with_state(
                    follower.clone(),
                    forward_to_leader::<TestPlatform>,
                ))
                .with_state(follower.clone());

            // WHEN
            let response = router
                .oneshot(
                    Request::post("/api/v1/db/admin/db/exec")
                        .body(Body::from("[]"))
                        .unwrap(),
                )
                .await
                .unwrap();

            // THEN
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert!(follower.platform.request.call_details().is_empty());
        }

        #[tokio::test]
        async fn forward_to_leader_of_the_cluster_and_node_status_routes_while_repairing_should_serve_them_locally()
         {
            // GIVEN
            let follower = repairing_follower().await;
            let paths = [
                "/api/v1/cluster",
                "/api/v1/cluster/status",
                "/api/v1/cluster/snapshot/9",
                "/api/v1/admin/status",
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
            assert_eq!(texts, vec!["follower"; 4]);
            assert!(follower.platform.request.call_details().is_empty());
        }
    }

    mod authorized {
        use super::*;
        use crate::cluster::tests::local_cluster;

        #[tokio::test]
        async fn authorized_of_an_unknown_token_on_a_node_behind_should_pass_the_request() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let request = Request::post("/api/v1/db/alice/db/exec_mut")
                .header("authorization", "Bearer unknown")
                .body(Body::from("[]"))
                .unwrap();

            // WHEN
            let passed = authorized(&nodes[1], request, true).await;

            // THEN
            assert!(passed.is_ok());
        }

        #[tokio::test]
        async fn authorized_of_a_known_token_should_pass_the_request() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let follower = &nodes[1];
            let admin = follower.server_db.user_id("admin").await.unwrap();
            follower
                .server_db
                .save_token(admin, "token", "agent".into(), "session".into())
                .await
                .unwrap();
            let request = Request::post("/api/v1/db/alice/db/exec_mut")
                .header("authorization", "Bearer token")
                .body(Body::from("[]"))
                .unwrap();

            // WHEN
            let passed = authorized(follower, request, false).await;

            // THEN
            assert!(passed.is_ok());
        }

        #[tokio::test]
        async fn authorized_without_a_token_on_a_node_behind_should_be_unauthorized() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let request = Request::post("/api/v1/db/alice/db/exec_mut")
                .body(Body::from("[]"))
                .unwrap();

            // WHEN
            let response = authorized(&nodes[1], request, true).await.unwrap_err();

            // THEN
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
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
                    .forward(1, request, 0, 1024)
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
            async fn forward_should_drop_the_hop_by_hop_headers_of_the_response() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let mut ok = output(200, "");
                ok.headers
                    .insert("transfer-encoding", "chunked".parse().unwrap());
                ok.headers
                    .insert("connection", "keep-alive".parse().unwrap());
                ok.headers
                    .insert("content-type", "application/json".parse().unwrap());
                platform.request.set_chunks("", ok, [b"\"token\"".to_vec()]);

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert!(!response.headers().contains_key("transfer-encoding"));
                assert!(!response.headers().contains_key("connection"));
                assert_eq!(response.headers()["content-type"], "application/json");
                assert_eq!(text(response).await, "\"token\"");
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
            async fn forward_of_an_invalid_status_should_be_unknown() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.request.set_response("", output(1000, ""));

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::from_u16(520).unwrap());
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
            async fn forward_of_another_transport_error_should_be_unknown() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform
                    .request
                    .set_transport_error("", TransportErrorKind::Timeout);

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::from_u16(520).unwrap());
                assert_eq!(platform.request.calls().len(), 1);
                assert!(
                    text(response)
                        .await
                        .starts_with("forward to leader failed: ")
                );
            }

            #[tokio::test]
            async fn forward_failing_before_its_reply_should_be_unknown_without_sending_it_again() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform
                    .request
                    .set_transport_error("", TransportErrorKind::Other);

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::from_u16(520).unwrap());
                assert_eq!(platform.request.calls().len(), 1);
                assert!(
                    text(response)
                        .await
                        .starts_with("forward to leader failed: ")
                );
            }

            #[tokio::test]
            async fn forward_of_a_panicking_request_should_be_unknown() {
                // GIVEN
                struct Panicking;
                impl agplatform::interceptor::Interceptor<agplatform::HttpRequest> for Panicking {
                    fn handle<'a>(
                        &'a self,
                        _next: agplatform::interceptor::Next<'a, agplatform::HttpRequest>,
                    ) -> agplatform::BoxFuture<'a, agplatform::Result<RequestOutput>>
                    {
                        panic!("request panicked")
                    }
                }
                let platform = Arc::new(test_platform());
                agplatform::Request::add_interceptor(&platform.request, Panicking);

                // WHEN
                let response = forwarded(&platform, Body::empty(), 1024).await;

                // THEN
                assert_eq!(response.status(), StatusCode::from_u16(520).unwrap());
                assert!(
                    text(response)
                        .await
                        .starts_with("forward to leader failed: ")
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
