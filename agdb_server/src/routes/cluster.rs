use crate::action::ClusterAction;
use crate::action::ResyncTarget;
use crate::action::remove_all_tokens::RemoveAllTokens;
use crate::action::remove_user_session::RemoveUserSession;
use crate::action::remove_user_token::RemoveUserToken;
use crate::action::remove_user_tokens::RemoveUserTokens;
use crate::action::remove_user_tokens_except::RemoveUserTokensExcept;
use crate::action::save_user_token::SaveUserToken;
use crate::cluster::Cluster;
use crate::config::Config;
use crate::raft::Request;
use crate::raft::Response;
use crate::raft::ResponseType;
use crate::resync::RESYNC_SERVER_DB_NAME;
use crate::resync::RESYNC_SERVER_DB_OWNER;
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
use crate::wire;
use agdb_api::ClusterStatus;
use agdb_api::UserLogin;
use agplatform::Clock;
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
use std::sync::atomic::Ordering;
use std::time::Duration;

// Accepts the binary protocol and JSON (older leaders) and answers in kind.
pub(crate) async fn cluster<P: ServerPlatform>(
    _cluster_id: ClusterId,
    State(cluster): State<Cluster<P>>,
    State(config): State<Config>,
    headers: HeaderMap,
    body: Bytes,
) -> ServerResult<axum::response::Response> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let binary = content_type == wire::CONTENT_TYPE;

    let request: Request<ClusterAction> = if binary {
        wire::decode(&body)
            .map_err(|e| ServerError::new(StatusCode::BAD_REQUEST, &e.description))?
    } else if content_type.starts_with("application/json") {
        serde_json::from_slice(&body)
            .map_err(|e| ServerError::new(StatusCode::BAD_REQUEST, &e.to_string()))?
    } else {
        return Ok(StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response());
    };

    if cluster.resync.load(Ordering::Relaxed) {
        let response = Response::new(request.index, ResponseType::Resyncing);
        return Ok(reply(with_node_state(response, &cluster), binary));
    }

    // WHY: a failure is recorded before the prefix passes it, so a prefix read first is covered by the reported failures.
    let executed_index = cluster.executed.borrow().prefix();
    let response = Response {
        executed_index,
        ..cluster.request(&request).await
    };

    if let Some(dbs) = request.resync_dbs()
        && response.result == ResponseType::Ok
    {
        // Drain matching failed indices from memory synchronously so
        // the very next OkReport won't re-trigger ResyncDbs.
        {
            let storage = &cluster.storage;
            let all: Vec<u64> = storage
                .failed_indices
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let mut matched = Vec::new();
            for &idx in &all {
                if let Ok(Some(action)) = storage.cluster_log.action_at_index(idx)
                    && action.resync_targets().iter().any(|t| match t {
                        ResyncTarget::UserDb(o, d) => {
                            dbs.iter().any(|(ow, db)| *o == *ow && *d == *db)
                        }
                        ResyncTarget::ServerDb => dbs.iter().any(|(ow, db)| {
                            ow == RESYNC_SERVER_DB_OWNER && db == RESYNC_SERVER_DB_NAME
                        }),
                    })
                {
                    matched.push(idx);
                }
            }
            if !matched.is_empty() {
                storage
                    .failed_indices
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|idx| !matched.contains(idx));
            }
        }

        crate::resync::spawn_db_resyncs(
            cluster.clone(),
            config.clone(),
            dbs.clone(),
            request.index as usize,
        );
    }

    Ok(reply(response, binary))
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

fn reply(response: Response, binary: bool) -> axum::response::Response {
    if binary {
        (
            [(header::CONTENT_TYPE, wire::CONTENT_TYPE)],
            wire::encode(&response),
        )
            .into_response()
    } else {
        Json(response).into_response()
    }
}

fn with_node_state<P: ServerPlatform>(mut response: Response, cluster: &Cluster<P>) -> Response {
    response.executed_index = cluster.executed.borrow().prefix();
    response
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
    if config.cluster.is_empty() {
        let status = ClusterStatus {
            address: config.server_url(),
            status: true,
            leader: true,
            executed_index: cluster.executed.borrow().prefix(),
            resync: false,
        };
        return Ok((StatusCode::OK, Json(vec![status])));
    }

    let leader = cluster.raft().leader();

    let mut statuses = match leader {
        Some(leader) if leader as usize == cluster.index => leader_view(&config, &cluster),
        // A forwarded request is answered locally even if leadership moved, to avoid ping-pong.
        Some(leader) if !headers.contains_key("forwarded-by") => {
            match leader_status(&cluster, leader as usize).await {
                Some(statuses) => statuses,
                None => probe_view(&config, &cluster, Some(leader)).await?,
            }
        }
        _ => probe_view(&config, &cluster, leader).await?,
    };

    statuses.sort_by(|a, b| a.address.cmp(&b.address));

    Ok((StatusCode::OK, Json(statuses)))
}

fn leader_view<P: ServerPlatform>(config: &Config, cluster: &Cluster<P>) -> Vec<ClusterStatus> {
    // Wider than the term timeout so a peer busy with a slow append is not reported down.
    let alive = Duration::from_millis(config.cluster_term_timeout_ms * 2);
    let now = cluster.platform.clock().instant();

    config
        .cluster
        .iter()
        .zip(&cluster.nodes)
        .enumerate()
        .map(|(index, (address, node))| {
            if index == cluster.index {
                ClusterStatus {
                    address: address.as_str().to_string(),
                    status: true,
                    leader: true,
                    executed_index: cluster.executed.borrow().prefix(),
                    resync: false,
                }
            } else {
                let peer = node.peer_state();
                ClusterStatus {
                    address: address.as_str().to_string(),
                    status: peer
                        .last_response
                        .is_some_and(|t| now.duration_since(t) < alive),
                    leader: false,
                    executed_index: peer.executed_index,
                    resync: peer.resync,
                }
            }
        })
        .collect()
}

async fn leader_status<P: ServerPlatform>(
    cluster: &Cluster<P>,
    leader: usize,
) -> Option<Vec<ClusterStatus>> {
    let node = &cluster.nodes[leader];
    let request = node
        .http_client()
        .get(format!("{}/api/v1/cluster/status", node.base_url()))
        .header("forwarded-by", cluster.index)
        .timeout(Duration::from_secs(5));
    let response = cluster.platform.request().send_async(request).await.ok()?;

    serde_json::from_slice(&response.body).ok()
}

async fn probe_view<P: ServerPlatform>(
    config: &Config,
    cluster: &Cluster<P>,
    leader: Option<u64>,
) -> ServerResult<Vec<ClusterStatus>> {
    let mut statuses = vec![ClusterStatus::default(); config.cluster.len()];
    let mut tasks = Vec::new();

    for (index, node) in config.cluster.iter().enumerate() {
        if index != cluster.index {
            let address = node.as_str().to_string();
            let url = format!("{}/api/v1/status", node.trim_end_matches("/"));
            let request = cluster.client.get(&url).timeout(Duration::from_secs(5));
            let platform = cluster.platform.clone();

            tasks.push(tokio::spawn(async move {
                let status = platform.request().send_async(request).await.is_ok();

                (
                    index,
                    ClusterStatus {
                        address,
                        status,
                        leader: status && Some(index as u64) == leader,
                        ..Default::default()
                    },
                )
            }));
        } else {
            statuses[index] = ClusterStatus {
                address: node.as_str().to_string(),
                status: true,
                leader: Some(index as u64) == leader,
                executed_index: cluster.executed.borrow().prefix(),
                resync: cluster.resync.load(Ordering::Relaxed),
            };
        }
    }

    for task in tasks {
        if let Ok((index, status)) = task.await {
            statuses[index] = status;
        }
    }

    Ok(statuses)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::db_add::DbAdd;
    use crate::raft::Log;
    use crate::raft::RequestType;
    use crate::resync::test_cluster::*;
    use agdb_api::DbKind;

    async fn resync_dbs(node: &Node) {
        resync(node, "admin", "db").await;
    }

    async fn resync(node: &Node, owner: &str, db: &str) {
        let request = node.cluster.raft().request_from(
            1,
            RequestType::ResyncDbs(vec![(owner.to_string(), db.to_string())]),
        );
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        cluster(
            ClusterId(),
            State(node.cluster.clone()),
            State(node.config.clone()),
            headers,
            Bytes::from(serde_json::to_vec(&request).unwrap()),
        )
        .await
        .unwrap();
    }

    async fn failed_log(node: &Node, index: u64, db: &str) {
        failed_action(
            node,
            index,
            ClusterAction::DbAdd(DbAdd {
                owner: "admin".to_string(),
                db: db.to_string(),
                db_type: DbKind::Mapped,
            }),
        )
        .await;
    }

    async fn failed_action(node: &Node, index: u64, data: ClusterAction) {
        let storage = &node.cluster.raft().storage;
        let log = Log {
            db_id: None,
            index,
            term: 1,
            data,
        };
        let id = storage.cluster_log.append_log(&log).unwrap();
        storage.cluster_log.set_log_failed(id).unwrap();
        *storage.failed_indices.write().unwrap() = storage.cluster_log.failed_indices().unwrap();
        storage.executed.send_modify(|e| e.complete(index));
    }

    async fn failed_indices(node: &Node) -> (Vec<u64>, Vec<u64>) {
        let storage = &node.cluster.raft().storage;
        let local = storage.failed_indices.read().unwrap().clone();
        (local, storage.cluster_log.failed_indices().unwrap())
    }

    fn resyncing(node: &Node) -> bool {
        !node.cluster.resync_in_progress.lock().unwrap().is_empty()
    }

    // WHY: of the leader in the term the follower knows already, so no term write is needed.
    async fn from_leader(
        node: &Node,
        last: (u64, u64),
        data: RequestType<ClusterAction>,
    ) -> Request<ClusterAction> {
        node.cluster.raft().request_in_term(1, last, data)
    }

    async fn post(node: &Node, request: &Request<ClusterAction>) -> Response {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        let response = cluster(
            ClusterId(),
            State(node.cluster.clone()),
            State(node.config.clone()),
            headers,
            Bytes::from(serde_json::to_vec(request).unwrap()),
        )
        .await
        .unwrap();
        serde_json::from_slice(&output(response).await.body).unwrap()
    }

    mod cluster {
        use super::*;

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn cluster_heartbeat_while_an_append_is_held_should_be_answered() {
            // GIVEN: a follower whose append of log 1 is held writing the cluster log
            let follower = follower().await;
            let gates = hold_cluster_log(&follower.platform, "/data");
            let log = Log {
                db_id: None,
                index: 1,
                term: 1,
                data: ClusterAction::Noop,
            };
            let append = from_leader(&follower, (1, 1), RequestType::Append(vec![log])).await;
            let heartbeat = from_leader(&follower, (0, 0), RequestType::Heartbeat).await;
            let node = follower.clone();
            let appending = tokio::spawn(async move { post(&node, &append).await });
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;

            // WHEN
            let answer = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                post(&follower, &heartbeat),
            )
            .await;

            // THEN
            assert!(matches!(
                answer.expect("the heartbeat should be answered").result,
                ResponseType::OkReport(_)
            ));
            assert!(!appending.is_finished());

            // AND: the append is answered once its write is released
            drop(gates);
            assert!(matches!(
                appending.await.unwrap().result,
                ResponseType::OkReport(_)
            ));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn cluster_append_should_report_every_failure_up_to_its_executed_index() {
            // GIVEN: a follower whose append is held writing the cluster log
            let follower = follower().await;
            let gates = hold_cluster_log(&follower.platform, "/data");
            let log = Log {
                db_id: None,
                index: 1,
                term: 1,
                data: ClusterAction::Noop,
            };
            let append = from_leader(&follower, (1, 1), RequestType::Append(vec![log])).await;
            let node = follower.clone();
            let appending = tokio::spawn(async move { post(&node, &append).await });
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;

            // WHEN: a log fails and completes before the append is answered
            {
                let raft = follower.cluster.raft();
                raft.storage.failed_indices.write().unwrap().push(1);
                raft.storage.executed.send_modify(|e| e.complete(1));
            }
            drop(gates);
            let response = appending.await.unwrap();

            // THEN
            let ResponseType::OkReport(failed) = response.result else {
                panic!("{:?}", response.result);
            };
            assert!(
                response.executed_index < 1 || failed.contains(&1),
                "executed {} failed {failed:?}",
                response.executed_index
            );
        }

        #[tokio::test]
        async fn cluster_resync_dbs_during_a_resync_of_the_db_should_not_download_it_again() {
            // GIVEN: a follower resyncing admin/db, its download waiting
            let follower = follower().await;
            add_db(&follower, 1).await;
            let leader = leader(2).await;
            let download = follower
                .platform
                .request
                .set_pending(DB_SNAPSHOT, db_snapshot(&leader, admitted(&follower)).await);
            resync_dbs(&follower).await;
            until(async || follower.platform.request.calls().len() == 1).await;

            // WHEN: the leader asks for it again meanwhile
            resync_dbs(&follower).await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            download.release();
            until(async || !resyncing(&follower)).await;

            // THEN: it was downloaded once
            assert_eq!(follower.platform.request.calls().len(), 1);
            assert_eq!(node_count(&follower).await, 2);

            // AND: once done, a new request resyncs it again
            resync_dbs(&follower).await;
            until(async || follower.platform.request.calls().len() == 2).await;
            until(async || !resyncing(&follower)).await;
        }

        #[tokio::test]
        async fn cluster_resync_dbs_should_drain_the_failed_indices_of_the_db_at_once() {
            // GIVEN: failed logs of admin/db and admin/other, the download waiting
            let follower = follower().await;
            add_db(&follower, 1).await;
            failed_log(&follower, 1, "db").await;
            failed_log(&follower, 2, "other").await;
            let leader = leader(2).await;
            let download = follower
                .platform
                .request
                .set_pending(DB_SNAPSHOT, db_snapshot(&leader, admitted(&follower)).await);

            // WHEN
            resync_dbs(&follower).await;

            // THEN: the next report omits admin/db before its resync is done
            assert_eq!(failed_indices(&follower).await.0, [2]);

            // AND: its persisted failure is cleared once the resync succeeds
            until(async || follower.platform.request.calls().len() == 1).await;
            download.release();
            until(async || !resyncing(&follower)).await;
            assert_eq!(failed_indices(&follower).await, (vec![2], vec![2]));
        }

        #[tokio::test]
        async fn cluster_resync_dbs_server_db_should_drain_and_clear_its_failed_indices() {
            // GIVEN: failed logs of the server_db and of admin/db
            let follower = follower().await;
            add_db(&follower, 1).await;
            failed_action(
                &follower,
                1,
                ClusterAction::RemoveAllTokens(RemoveAllTokens {}),
            )
            .await;
            failed_log(&follower, 2, "db").await;
            let leader = leader(0).await;
            follower.platform.request.set_response(
                SERVER_DB_SNAPSHOT,
                server_db_snapshot(&leader, admitted(&follower)).await,
            );

            // WHEN
            resync(&follower, RESYNC_SERVER_DB_OWNER, RESYNC_SERVER_DB_NAME).await;

            // THEN
            assert_eq!(failed_indices(&follower).await.0, [2]);
            until(async || follower.platform.request.calls().len() == 1).await;
            until(async || !resyncing(&follower)).await;
            assert_eq!(failed_indices(&follower).await, (vec![2], vec![2]));
        }

        #[tokio::test]
        async fn cluster_resync_dbs_failing_resync_should_report_the_failed_indices_again() {
            // GIVEN: a failed log of admin/db whose download fails
            let follower = follower().await;
            add_db(&follower, 1).await;
            failed_log(&follower, 1, "db").await;
            follower
                .platform
                .request
                .set_response(DB_SNAPSHOT, agplatform::RequestOutput::status(503));

            // WHEN
            resync_dbs(&follower).await;
            until(async || follower.platform.request.calls().len() == 1).await;
            until(async || !resyncing(&follower)).await;

            // THEN: the leader is asked to retry by the next report
            assert_eq!(failed_indices(&follower).await, (vec![1], vec![1]));
            assert_eq!(node_count(&follower).await, 1);
        }
    }
}
