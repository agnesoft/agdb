//! The cluster routes. `/cluster` is the route of the agcluster transport: a message of a peer in
//! and the reply of this node out, in the binary format of agcluster. While a message arrives it
//! tells the node its sender is heard, at once and then at most once per heartbeat interval, and
//! `/cluster/snapshot/{id}?offset=` the stream of a staged snapshot it fetches, 404 for one not
//! staged or an offset past its end. `/cluster/status` reports this node and the others as the
//! leader last told it, unknown without a recent word of the leader. The user routes run their
//! action through the cluster and answer with its index for the forwarding node to apply it first.

use crate::action::ClusterAction;
use crate::action::remove_all_tokens::RemoveAllTokens;
use crate::action::remove_user_session::RemoveUserSession;
use crate::action::remove_user_token::RemoveUserToken;
use crate::action::remove_user_tokens::RemoveUserTokens;
use crate::action::remove_user_tokens_except::RemoveUserTokensExcept;
use crate::action::save_user_token::SaveUserToken;
use crate::cluster::Cluster;
use crate::cluster::repairing;
use crate::cluster::transport::FROM_HEADER;
use crate::cluster::transport::TERM_HEADER;
use crate::config::Config;
use crate::config::cluster_config;
use crate::routes::user::LOGOUT_ALL_SESSIONS;
use crate::routes::user::LOGOUT_OTHER_SESSIONS;
use crate::routes::user::LogoutQuery;
use crate::routes::user::do_login;
use crate::server_db::ServerDb;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerError;
use crate::server_error::ServerResponse;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use crate::user_id::AdminId;
use crate::user_id::ClusterId;
use crate::user_id::UserAgent;
use crate::user_id::UserName;
use crate::user_id::UserToken;
use agdb_api::ClusterStatus;
use agdb_api::UserLogin;
use agplatform::Clock;
use agplatform::Platform;
use axum::Json;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use futures::StreamExt;
use std::time::Duration;

pub(crate) const CONTENT_TYPE: &str = "application/octet-stream";

pub(crate) async fn cluster<P: ServerPlatform>(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster<P>>,
    State(config): State<Config>,
    headers: HeaderMap,
    body: axum::body::Body,
) -> ServerResult<axum::response::Response> {
    let sender = header_u64(&headers, FROM_HEADER).zip(header_u64(&headers, TERM_HEADER));
    let body = read(
        body,
        config.request_body_limit as usize,
        cluster.platform.clock(),
        cluster_config(&config).heartbeat_interval,
        || {
            if let Some((from, term)) = sender {
                cluster.node.receiving(from, term);
            }
        },
    )
    .await?;
    let max = config.request_body_limit;
    let message = crate::cluster::message::unpack(&body, max)
        .map_err(|e| ServerError::new(StatusCode::BAD_REQUEST, &e.0))?;
    let reply = cluster.node.handle(message).await.ok_or_else(|| {
        ServerError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "the cluster node is shutting down",
        )
    })?;

    Ok((
        [(header::CONTENT_TYPE, CONTENT_TYPE)],
        crate::cluster::message::encode(&reply),
    )
        .into_response())
}

fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

async fn read(
    body: axum::body::Body,
    limit: usize,
    clock: &impl Clock,
    interval: Duration,
    mut heard: impl FnMut(),
) -> ServerResult<Vec<u8>> {
    let mut stream = body.into_data_stream();
    let mut read = Vec::new();
    let mut last = clock.instant();
    heard();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ServerError::new(StatusCode::BAD_REQUEST, &e.to_string()))?;

        if read.len() + chunk.len() > limit {
            return Err(ServerError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "the message is over the request body limit",
            ));
        }

        read.extend_from_slice(&chunk);
        let now = clock.instant();

        if now >= last + interval {
            last = now;
            heard();
        }
    }

    Ok(read)
}

#[derive(serde::Deserialize)]
pub(crate) struct SnapshotQuery {
    offset: u64,
}

pub(crate) async fn snapshot<P: ServerPlatform>(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster<P>>,
    Path(id): Path<u64>,
    Query(query): Query<SnapshotQuery>,
) -> ServerResult<axum::response::Response> {
    let frames = cluster
        .serve(id, query.offset)
        .await
        .map_err(|e| ServerError::new(StatusCode::NOT_FOUND, &e.0))?;
    let body = axum::body::Body::from_stream(
        frames.map(|frame| frame.map_err(|e| std::io::Error::other(e.0))),
    );

    Ok((
        [
            (header::CONTENT_TYPE, CONTENT_TYPE),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        body,
    )
        .into_response())
}

#[utoipa::path(post,
    path = "/api/v1/cluster/admin/user/{username}/logout",
    operation_id = "cluster_admin_user_logout",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("username" = String, Path, description = "user name"),
        LogoutQuery,
    ),
    responses(
         (status = 201, description = "user logged out"),
         (status = 401, description = "admin only"),
         (status = 404, description = "user not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn admin_logout<P: ServerPlatform>(
    _admin: AdminId,
    Query(request): Query<LogoutQuery>,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Path(username): Path<String>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let _user_id = server_db.user_id(&username).await?;

    let action: ClusterAction = match request.session.as_deref() {
        None | Some(LOGOUT_ALL_SESSIONS) | Some(LOGOUT_OTHER_SESSIONS) => {
            RemoveUserTokens { user: username }.into()
        }
        Some(session) => RemoveUserSession {
            session: session.to_string(),
            user: username,
        }
        .into(),
    };

    cluster.exec_status(action, StatusCode::CREATED).await
}

#[utoipa::path(post,
    path = "/api/v1/cluster/admin/user/logout_all",
    operation_id = "cluster_admin_user_logout_all",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 201, description = "users logged out"),
         (status = 401, description = "admin only"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn admin_logout_all<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    cluster
        .exec_status(RemoveAllTokens {}, StatusCode::CREATED)
        .await
}

#[utoipa::path(post,
    path = "/api/v1/cluster/user/login",
    operation_id = "cluster_user_login",
    tag = "agdb",
    request_body = UserLogin,
    responses(
         (status = 200, description = "login successful", body = String),
         (status = 401, description = "invalid credentials"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn login<P: ServerPlatform>(
    agent: UserAgent,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Json(request): Json<UserLogin>,
) -> ServerResponse<(StatusCode, CommitIndexHeader, Json<String>)> {
    let (_user_id, token, session) =
        do_login(&server_db, &request.username, &request.password).await?;
    let (commit_index, _result) = cluster
        .exec(SaveUserToken {
            user: request.username,
            new_token: token.clone(),
            agent: agent.0,
            session,
        })
        .await?;

    Ok((
        StatusCode::OK,
        [("commit-index", commit_index.to_string())],
        Json(token),
    ))
}

#[utoipa::path(post,
    path = "/api/v1/cluster/user/logout",
    operation_id = "cluster_user_logout",
    tag = "agdb",
    security(("Token" = [])),
    params(
        LogoutQuery,
    ),
    responses(
         (status = 201, description = "user logged out"),
         (status = 401, description = "invalid credentials"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn logout<P: ServerPlatform>(
    username: UserName,
    token: UserToken,
    Query(request): Query<LogoutQuery>,
    State(cluster): State<Cluster<P>>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let action: ClusterAction = match request.session.as_deref() {
        None => RemoveUserToken {
            token: token.0,
            user: username.0,
        }
        .into(),
        Some(LOGOUT_ALL_SESSIONS) => RemoveUserTokens { user: username.0 }.into(),
        Some(LOGOUT_OTHER_SESSIONS) => RemoveUserTokensExcept {
            user: username.0,
            token: token.0,
        }
        .into(),
        Some(session) => RemoveUserSession {
            session: session.to_string(),
            user: username.0,
        }
        .into(),
    };

    cluster.exec_status(action, StatusCode::CREATED).await
}

#[utoipa::path(get,
    path = "/api/v1/cluster/status",
    operation_id = "cluster_status",
    tag = "agdb",
    responses(
         (status = 200, description = "Cluster status", body = Vec<ClusterStatus>),
    )
)]
pub(crate) async fn status<P: ServerPlatform>(
    State(config): State<Config>,
    State(cluster): State<Cluster<P>>,
) -> ServerResult<(StatusCode, Json<Vec<ClusterStatus>>)> {
    let status = cluster.status();

    if config.cluster.is_empty() {
        let status = ClusterStatus {
            address: config.server_url(),
            status: true,
            leader: true,
            executed_index: status.applied,
            resync: false,
        };
        return Ok((StatusCode::OK, Json(vec![status])));
    }

    let mut statuses: Vec<ClusterStatus> = config
        .cluster
        .iter()
        .enumerate()
        .map(|(index, address)| {
            let leader = Some(index as u64) == status.leader;

            if index == cluster.index {
                return ClusterStatus {
                    address: address.clone(),
                    status: true,
                    leader,
                    executed_index: status.applied,
                    resync: repairing(&status),
                };
            }

            match status.view.get(index) {
                Some(node) => ClusterStatus {
                    address: address.clone(),
                    status: node.live,
                    leader,
                    executed_index: node.applied,
                    resync: node.resync,
                },
                None => ClusterStatus {
                    address: address.clone(),
                    ..Default::default()
                },
            }
        })
        .collect();

    statuses.sort_by(|a, b| a.address.cmp(&b.address));

    Ok((StatusCode::OK, Json(statuses)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Resource;
    use crate::cluster::message::Body;
    use crate::cluster::message::LogId;
    use crate::cluster::message::Message;
    use crate::cluster::message::Reply;
    use crate::cluster::message::ReplyBody;
    use crate::cluster::tests::local_cluster;
    use crate::cluster::tests::user_add;
    use crate::config::cluster_config;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use crate::utilities::until;
    use agplatform::test_platform::TestPlatform;
    use std::time::Duration;
    use tower::ServiceExt;

    fn router(state: &ServerState<TestPlatform>) -> axum::Router {
        crate::app::router(
            state.cluster.clone(),
            state.config.clone(),
            state.db_files.clone(),
            state.server_db.clone(),
            state.shutdown_sender.clone(),
            state.platform.clone(),
        )
        .unwrap()
    }

    async fn post(
        state: &ServerState<TestPlatform>,
        token: &str,
        body: Vec<u8>,
    ) -> axum::response::Response {
        let router = router(state);
        let request = axum::http::Request::post("/api/v1/cluster")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, CONTENT_TYPE)
            .body(axum::body::Body::from(body))
            .unwrap();

        router.oneshot(request).await.unwrap()
    }

    async fn get(
        state: &ServerState<TestPlatform>,
        token: &str,
        uri: &str,
    ) -> axum::response::Response {
        let router = router(state);
        let request = axum::http::Request::get(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();

        router.oneshot(request).await.unwrap()
    }

    async fn body(response: axum::response::Response) -> Vec<u8> {
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec()
    }

    fn pre_vote() -> Vec<u8> {
        crate::cluster::message::pack(&Message::<crate::action::ClusterAction, Resource> {
            hash: 1,
            from: 1,
            to: 0,
            term: 1,
            body: Body::PreVote {
                last: LogId { index: 0, term: 0 },
            },
        })
    }

    async fn statuses(state: &ServerState<TestPlatform>) -> Vec<(String, bool, bool, u64)> {
        let (_, Json(statuses)) = status(State(state.config.clone()), State(state.cluster.clone()))
            .await
            .unwrap();

        statuses
            .into_iter()
            .map(|s| (s.address, s.status, s.leader, s.executed_index))
            .collect()
    }

    mod header_u64 {
        use super::*;

        #[test]
        fn header_u64_should_only_accept_a_numeric_header() {
            // GIVEN
            let mut headers = HeaderMap::new();
            assert_eq!(header_u64(&headers, TERM_HEADER), None);

            for value in [b"42".as_slice(), b"invalid", b"\xff"] {
                headers.insert(TERM_HEADER, header::HeaderValue::from_bytes(value).unwrap());

                // WHEN
                let parsed = header_u64(&headers, TERM_HEADER);

                // THEN
                assert_eq!(parsed, (value == b"42").then_some(42));
            }
        }
    }

    mod read {
        use super::*;
        use crate::routes::cluster::read;
        use agplatform::test_platform::test_platform;
        use futures::StreamExt;
        use std::sync::Arc;

        fn chunks(platform: &Arc<TestPlatform>, step: Duration, count: usize) -> axum::body::Body {
            let platform = platform.clone();
            axum::body::Body::from_stream(futures::stream::iter(0..count).then(move |_| {
                platform.clock.advance(step);
                async { Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"ab")) }
            }))
        }

        async fn read_counting(
            platform: &TestPlatform,
            body: axum::body::Body,
            limit: usize,
        ) -> (ServerResult<Vec<u8>>, usize) {
            let mut heard = 0;
            let result = read(
                body,
                limit,
                &platform.clock,
                Duration::from_millis(100),
                || {
                    heard += 1;
                },
            )
            .await;
            (result, heard)
        }

        #[tokio::test]
        async fn read_should_hear_the_sender_at_once_and_then_once_per_interval() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let body = chunks(&platform, Duration::from_millis(30), 10);
            // WHEN
            let (read, heard) = read_counting(&platform, body, 1024).await;

            // THEN
            assert_eq!(read.unwrap(), b"ab".repeat(10));
            assert_eq!(heard, 3);
        }

        #[tokio::test]
        async fn read_over_the_limit_should_be_too_large() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let body = chunks(&platform, Duration::ZERO, 3);

            // WHEN
            let (result, heard) = read_counting(&platform, body, 5).await;

            // THEN
            assert_eq!(result.unwrap_err().status, StatusCode::PAYLOAD_TOO_LARGE);
            assert_eq!(heard, 1);
        }

        #[tokio::test]
        async fn read_of_an_interrupted_body_should_report_a_bad_request() {
            // GIVEN
            let platform = test_platform();
            let body = axum::body::Body::from_stream(futures::stream::iter([
                Ok(axum::body::Bytes::from_static(b"first")),
                Err(std::io::Error::other("cluster body interrupted")),
            ]));

            // WHEN
            let (result, heard) = read_counting(&platform, body, 1024).await;

            // THEN
            let error = result.unwrap_err();
            assert_eq!(error.status, StatusCode::BAD_REQUEST);
            assert!(error.description.contains("cluster body interrupted"));
            assert_eq!(heard, 1);
        }
    }

    mod cluster {
        use super::*;

        #[tokio::test]
        async fn cluster_message_should_be_answered_with_the_reply_of_the_node() {
            // GIVEN
            let state = test_state().await;

            // WHEN
            let response = post(&state, &state.config.cluster_token, pre_vote()).await;

            // THEN
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_TYPE], CONTENT_TYPE);
            let reply: Reply<Resource> =
                crate::cluster::message::decode(&body(response).await).unwrap();
            assert_eq!((reply.from, reply.body), (0, ReplyBody::ClusterMismatch));
        }

        #[tokio::test]
        async fn cluster_body_of_the_message_size_should_be_accepted() {
            // GIVEN
            let state = test_state().await;
            let size = cluster_config(&state.config).max_message_size() as usize;
            let over = state.config.request_body_limit as usize + 1;

            // WHEN
            let accepted = post(&state, &state.config.cluster_token, vec![0; size]).await;
            let refused = post(&state, &state.config.cluster_token, vec![0; over]).await;

            // THEN
            assert_eq!(accepted.status(), StatusCode::BAD_REQUEST);
            assert_eq!(refused.status(), StatusCode::PAYLOAD_TOO_LARGE);
        }

        #[tokio::test]
        async fn cluster_without_the_cluster_token_should_be_unauthorized() {
            // GIVEN
            let state = test_state().await;

            // WHEN
            let response = post(&state, "wrong", pre_vote()).await;

            // THEN
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }

        #[tokio::test]
        async fn cluster_of_a_stopped_node_should_be_unavailable() {
            // GIVEN
            let state = test_state().await;
            state.cluster.shutdown().await;

            // WHEN
            let response = post(&state, &state.config.cluster_token, pre_vote()).await;

            // THEN
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
    }

    mod snapshot {
        use super::*;
        use crate::cluster::message::Chunk;
        use crate::cluster::snapshot::Frames;
        use crate::cluster::snapshot::Staging;
        use crate::cluster::snapshot::checksum;
        use agplatform::Fs;
        use agplatform::Platform;
        use std::future::IntoFuture;
        use tokio::io::AsyncReadExt;
        use tokio::io::AsyncWriteExt;

        async fn staged() -> ServerState<TestPlatform> {
            let state = test_state().await;
            let path = state.cluster.staging.create(9).unwrap();
            state.platform.fs().write(path, b"abcdef").unwrap();
            state
        }

        #[tokio::test]
        async fn snapshot_should_stream_the_staged_snapshot_from_the_offset() {
            // GIVEN
            let state = staged().await;

            // WHEN
            let response = get(
                &state,
                &state.config.cluster_token,
                "/api/v1/cluster/snapshot/9?offset=2",
            )
            .await;

            // THEN
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_TYPE], CONTENT_TYPE);
            assert_eq!(response.headers()["x-accel-buffering"], "no");
            let mut frames = Frames::new(1024);
            frames.push(&body(response).await);
            assert_eq!(
                frames.next(),
                Ok(Some(Chunk {
                    offset: 2,
                    data: b"cdef".to_vec(),
                    crc: checksum(b"cdef"),
                }))
            );
            assert_eq!(frames.next(), Ok(None));
        }

        #[tokio::test]
        async fn snapshot_with_a_failed_read_should_surface_a_stream_error() {
            // GIVEN
            let state = staged().await;
            let response = get(
                &state,
                &state.config.cluster_token,
                "/api/v1/cluster/snapshot/9?offset=0",
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            state.platform.fs().set_io_error(
                agplatform::test_platform::test_fs::FsOp::Read,
                state.cluster.staging.open(9).unwrap(),
                std::io::ErrorKind::PermissionDenied,
            );

            // WHEN
            let error = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap_err();

            // THEN
            assert!(
                error.to_string().contains("simulated Read failure"),
                "{error}"
            );
        }

        #[tokio::test]
        async fn snapshot_should_stream_to_an_http_1_0_request_until_close() {
            // GIVEN
            let state = staged().await;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(axum::serve(listener, router(&state)).into_future());
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();

            // WHEN
            stream
                .write_all(
                    format!(
                        "GET /api/v1/cluster/snapshot/9?offset=2 HTTP/1.0\r\nAuthorization: Bearer {}\r\n\r\n",
                        state.config.cluster_token
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).await.unwrap();
            server.abort();

            // THEN
            let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let head = String::from_utf8_lossy(&response[..split]).to_lowercase();
            assert!(head.starts_with("http/1.0 200 ok"), "{head}");
            assert!(!head.contains("transfer-encoding"), "{head}");
            let mut frames = Frames::new(1024);
            frames.push(&response[split + 4..]);
            assert_eq!(
                frames.next(),
                Ok(Some(Chunk {
                    offset: 2,
                    data: b"cdef".to_vec(),
                    crc: checksum(b"cdef"),
                }))
            );
            assert_eq!(frames.next(), Ok(None));
        }

        #[tokio::test]
        async fn snapshot_of_a_missing_snapshot_should_be_not_found() {
            // GIVEN
            let state = staged().await;

            // WHEN
            let response = get(
                &state,
                &state.config.cluster_token,
                "/api/v1/cluster/snapshot/8?offset=0",
            )
            .await;

            // THEN
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }

        #[tokio::test]
        async fn snapshot_without_an_offset_should_be_a_bad_request() {
            // GIVEN
            let state = staged().await;

            // WHEN
            let response = get(
                &state,
                &state.config.cluster_token,
                "/api/v1/cluster/snapshot/9",
            )
            .await;

            // THEN
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }

        #[tokio::test]
        async fn snapshot_without_the_cluster_token_should_be_unauthorized() {
            // GIVEN
            let state = staged().await;

            // WHEN
            let response = get(&state, "wrong", "/api/v1/cluster/snapshot/9?offset=0").await;

            // THEN
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
    }

    mod status {
        use super::*;

        #[tokio::test]
        async fn status_of_a_single_node_should_be_the_leader_with_its_applied_index() {
            // GIVEN
            let state = test_state().await;
            let (index, _) = state.cluster.exec(user_add("alice")).await.unwrap();
            assert!(state.cluster.applied(index, Duration::from_secs(10)).await);

            // WHEN
            let (_, Json(statuses)) =
                status(State(state.config.clone()), State(state.cluster.clone()))
                    .await
                    .unwrap();

            // THEN
            assert_eq!(statuses.len(), 1);
            assert!(statuses[0].status && statuses[0].leader && !statuses[0].resync);
            assert_eq!(statuses[0].executed_index, index);
        }

        #[tokio::test]
        async fn status_of_the_leader_should_report_every_node() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let (index, _) = nodes[0].cluster.exec(user_add("alice")).await.unwrap();
            assert!(
                nodes[0]
                    .cluster
                    .applied(index, Duration::from_secs(10))
                    .await
            );

            // WHEN
            let (_, Json(statuses)) = status(
                State(nodes[0].config.clone()),
                State(nodes[0].cluster.clone()),
            )
            .await
            .unwrap();

            // THEN
            let leaders: Vec<bool> = statuses.iter().map(|s| s.leader).collect();
            assert_eq!(leaders, [true, false, false]);
            assert!(statuses.iter().all(|s| s.status && !s.resync));
            assert_eq!(statuses[0].executed_index, index);
        }

        #[tokio::test]
        async fn status_of_a_follower_should_be_the_view_of_the_leader() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let (index, _) = nodes[0].cluster.exec(user_add("alice")).await.unwrap();
            until(async || {
                nodes[0].platform.clock.advance(Duration::from_millis(10));
                let view = nodes[1].cluster.status().view;
                view.len() == 3 && view.iter().all(|node| node.applied == index)
            })
            .await;
            nodes[1].platform.request.set_client_failure(true);

            // WHEN
            let statuses = statuses(&nodes[1]).await;

            // THEN
            assert_eq!(
                statuses,
                [
                    ("http://node0:3000".to_string(), true, true, index),
                    ("http://node1:3000".to_string(), true, false, index),
                    ("http://node2:3000".to_string(), true, false, index),
                ]
            );
        }

        #[tokio::test]
        async fn status_of_a_follower_without_the_leader_should_report_only_itself() {
            // GIVEN
            let nodes = local_cluster(4).await;
            let (index, _) = nodes[0].cluster.exec(user_add("alice")).await.unwrap();
            until(async || {
                nodes[0].platform.clock.advance(Duration::from_millis(10));
                nodes[1].cluster.status().applied == index
            })
            .await;
            nodes[3].cluster.shutdown().await;
            nodes[2].cluster.shutdown().await;
            nodes[0].cluster.shutdown().await;
            until(async || {
                nodes[0].platform.clock.advance(Duration::from_millis(10));
                nodes[1].cluster.status().view.is_empty()
            })
            .await;

            // WHEN
            let statuses = statuses(&nodes[1]).await;

            // THEN
            assert_eq!(
                statuses,
                [
                    ("http://node0:3000".to_string(), false, false, 0),
                    ("http://node1:3000".to_string(), true, false, index),
                    ("http://node2:3000".to_string(), false, false, 0),
                    ("http://node3:3000".to_string(), false, false, 0),
                ]
            );
        }
    }
}
