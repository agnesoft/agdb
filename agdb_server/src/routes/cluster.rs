//! The cluster routes. `/cluster` is the route of the agcluster transport: a message of a peer in
//! and the reply of this node out, in the binary format of agcluster, and
//! `/cluster/snapshot/{id}?offset=` the stream of a staged snapshot it fetches, 404 for one not
//! staged or an offset past its end. `/cluster/status` reports
//! every node as seen by the leader, or probed by this node without one. The user routes run their
//! action through the cluster and answer with its index for the forwarding node to apply it first.

use crate::action::Resource;
use crate::action::remove_all_tokens::RemoveAllTokens;
use crate::action::remove_user_session::RemoveUserSession;
use crate::action::remove_user_token::RemoveUserToken;
use crate::action::remove_user_tokens::RemoveUserTokens;
use crate::action::remove_user_tokens_except::RemoveUserTokensExcept;
use crate::action::save_user_token::SaveUserToken;
use crate::cluster::Cluster;
use crate::cluster::raft::PeerMode;
use crate::cluster::raft::Status;
use crate::cluster::repairing;
use crate::config::Config;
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
use agplatform::Platform;
use agplatform::Request as _;
use axum::Json;
use axum::body::Bytes;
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
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) async fn cluster<P: ServerPlatform>(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster<P>>,
    body: Bytes,
) -> ServerResult<axum::response::Response> {
    let message = crate::cluster::message::decode(&body)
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

    let (commit_index, _result) = match request.session.as_deref() {
        None | Some(LOGOUT_ALL_SESSIONS) | Some(LOGOUT_OTHER_SESSIONS) => {
            cluster.exec(RemoveUserTokens { user: username }).await?
        }
        Some(session) => {
            cluster
                .exec(RemoveUserSession {
                    session: session.to_string(),
                    user: username,
                })
                .await?
        }
    };

    Ok((
        StatusCode::CREATED,
        [("commit-index", commit_index.to_string())],
    ))
}

#[utoipa::path(post,
    path = "/api/v1/cluster/admin/user/logout_all",
    operation_id = "cluster_admin_user_logout_all",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 201, description = "users logged out"),
         (status = 401, description = "admin only"),
    )
)]
pub(crate) async fn admin_logout_all<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let (commit_index, _result) = cluster.exec(RemoveAllTokens {}).await?;

    Ok((
        StatusCode::CREATED,
        [("commit-index", commit_index.to_string())],
    ))
}

#[utoipa::path(post,
    path = "/api/v1/cluster/user/login",
    operation_id = "cluster_user_login",
    tag = "agdb",
    request_body = UserLogin,
    responses(
         (status = 200, description = "login successful", body = String),
         (status = 401, description = "invalid credentials"),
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
         (status = 401, description = "invalid credentials")
    )
)]
pub(crate) async fn logout<P: ServerPlatform>(
    username: UserName,
    token: UserToken,
    Query(request): Query<LogoutQuery>,
    State(cluster): State<Cluster<P>>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let (commit_index, _result) = match request.session.as_deref() {
        None => {
            cluster
                .exec(RemoveUserToken {
                    token: token.0,
                    user: username.0,
                })
                .await?
        }
        Some(LOGOUT_ALL_SESSIONS) => cluster.exec(RemoveUserTokens { user: username.0 }).await?,
        Some(LOGOUT_OTHER_SESSIONS) => {
            cluster
                .exec(RemoveUserTokensExcept {
                    user: username.0,
                    token: token.0,
                })
                .await?
        }
        Some(session) => {
            cluster
                .exec(RemoveUserSession {
                    session: session.to_string(),
                    user: username.0,
                })
                .await?
        }
    };

    Ok((
        StatusCode::CREATED,
        [("commit-index", commit_index.to_string())],
    ))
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
    headers: HeaderMap,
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

    let mut statuses = match status.leader {
        Some(leader) if leader as usize == cluster.index => leader_view(&config, &status),
        Some(leader) if !headers.contains_key("forwarded-by") => {
            match leader_status(&cluster, leader as usize).await {
                Some(statuses) => statuses,
                None => probe_view(&config, &cluster, &status).await,
            }
        }
        _ => probe_view(&config, &cluster, &status).await,
    };

    statuses.sort_by(|a, b| a.address.cmp(&b.address));

    Ok((StatusCode::OK, Json(statuses)))
}

fn leader_view(config: &Config, status: &Status<Resource>) -> Vec<ClusterStatus> {
    config
        .cluster
        .iter()
        .zip(&status.peers)
        .enumerate()
        .map(|(index, (address, peer))| ClusterStatus {
            address: address.clone(),
            status: peer.mode != PeerMode::Probe,
            leader: index as u64 == status.index,
            executed_index: peer.applied,
            resync: peer.mode == PeerMode::Snapshot
                || peer.resync.is_some()
                || !peer.faults.is_empty(),
        })
        .collect()
}

async fn leader_status<P: ServerPlatform>(
    cluster: &Cluster<P>,
    leader: usize,
) -> Option<Vec<ClusterStatus>> {
    let request = cluster.platform.request();
    let builder = request
        .client()
        .ok()?
        .get(format!(
            "{}/api/v1/cluster/status",
            cluster.forward.base_url(leader)
        ))
        .header("forwarded-by", cluster.index)
        .timeout(STATUS_TIMEOUT);
    let response = request.send_async(builder).await.ok()?;

    serde_json::from_slice(&response.body).ok()
}

async fn probe_view<P: ServerPlatform>(
    config: &Config,
    cluster: &Cluster<P>,
    status: &Status<Resource>,
) -> Vec<ClusterStatus> {
    let probes = config
        .cluster
        .iter()
        .enumerate()
        .map(|(index, address)| async move {
            let leader = Some(index as u64) == status.leader;

            if index == cluster.index {
                return ClusterStatus {
                    address: address.clone(),
                    status: true,
                    leader,
                    executed_index: status.applied,
                    resync: repairing(status),
                };
            }

            let alive = probe(cluster, index).await;
            ClusterStatus {
                address: address.clone(),
                status: alive,
                leader: alive && leader,
                ..Default::default()
            }
        });

    futures::future::join_all(probes).await
}

async fn probe<P: ServerPlatform>(cluster: &Cluster<P>, node: usize) -> bool {
    let request = cluster.platform.request();
    let Ok(client) = request.client() else {
        return false;
    };
    let builder = client
        .get(format!("{}/api/v1/status", cluster.forward.base_url(node)))
        .timeout(STATUS_TIMEOUT);

    request.send_async(builder).await.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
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
    use agplatform::RequestOutput;
    use agplatform::test_platform::TestPlatform;
    use tower::ServiceExt;

    fn router(state: &ServerState<TestPlatform>) -> axum::Router {
        crate::app::router(
            state.cluster.clone(),
            state.config.clone(),
            state.db_pool.clone(),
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
        crate::cluster::message::encode(&Message::<crate::action::ClusterAction, Resource> {
            hash: 1,
            from: 1,
            to: 0,
            term: 1,
            body: Body::PreVote {
                last: LogId { index: 0, term: 0 },
            },
        })
    }

    async fn statuses(
        state: &ServerState<TestPlatform>,
        headers: HeaderMap,
    ) -> Vec<(String, bool, bool)> {
        let (_, Json(statuses)) = status(
            State(state.config.clone()),
            State(state.cluster.clone()),
            headers,
        )
        .await
        .unwrap();

        statuses
            .into_iter()
            .map(|s| (s.address, s.status, s.leader))
            .collect()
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
            let (_, Json(statuses)) = status(
                State(state.config.clone()),
                State(state.cluster.clone()),
                HeaderMap::new(),
            )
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
                HeaderMap::new(),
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
        async fn status_of_a_follower_without_a_client_should_report_the_other_nodes_down() {
            // GIVEN
            let nodes = local_cluster(3).await;
            nodes[1].platform.request.set_client_failure(true);
            let mut forwarded = HeaderMap::new();
            forwarded.insert("forwarded-by", 0.into());

            // WHEN
            let statuses = statuses(&nodes[1], forwarded).await;

            // THEN
            let alive: Vec<bool> = statuses.iter().map(|s| s.1).collect();
            assert_eq!(alive, [false, true, false]);
        }

        #[tokio::test]
        async fn status_of_a_follower_should_be_the_status_of_the_leader() {
            // GIVEN
            let nodes = local_cluster(3).await;
            let leader_view = vec![ClusterStatus {
                address: "leader view".to_string(),
                ..Default::default()
            }];
            nodes[1].platform.request.set_response(
                "GET http://node0:3000/api/v1/cluster/status",
                RequestOutput {
                    success: true,
                    status: 200,
                    body: serde_json::to_vec(&leader_view).unwrap(),
                    ..Default::default()
                },
            );

            // WHEN
            let statuses = statuses(&nodes[1], HeaderMap::new()).await;

            // THEN
            assert_eq!(statuses, [("leader view".to_string(), false, false)]);
        }

        #[tokio::test]
        async fn status_of_a_follower_without_the_leader_should_probe_the_nodes() {
            // GIVEN
            let nodes = local_cluster(3).await;
            nodes[1].platform.request.set_response(
                "GET http://node2:3000/api/v1/status",
                RequestOutput {
                    success: true,
                    status: 200,
                    ..Default::default()
                },
            );
            let mut forwarded = HeaderMap::new();
            forwarded.insert("forwarded-by", 0.into());

            // WHEN
            let unreachable = statuses(&nodes[1], HeaderMap::new()).await;
            let probed = statuses(&nodes[1], forwarded).await;

            // THEN
            let expected = [
                ("http://node0:3000".to_string(), false, false),
                ("http://node1:3000".to_string(), true, false),
                ("http://node2:3000".to_string(), true, false),
            ];
            assert_eq!(unreachable, expected);
            assert_eq!(probed, expected);
        }
    }
}
