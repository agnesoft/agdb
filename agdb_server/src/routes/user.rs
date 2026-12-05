use crate::action::change_password::ChangePassword as ChangePasswordAction;
use crate::action::dashboard_home_set::DashboardHomeSet;
use crate::cluster::Cluster;
use crate::config::Config;
use crate::password;
use crate::password::Password;
use crate::routes::ServerResult;
use crate::server_db::ServerDb;
use crate::server_db::ServerUser;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerError;
use crate::server_error::ServerResponse;
use crate::server_state::ServerPlatform;
use crate::user_id::UserAgent;
use crate::user_id::UserId;
use crate::user_id::UserName;
use crate::user_id::UserToken;
use crate::user_id::rejected;
use agdb::DbId;
use agdb_api::ChangePassword;
use agdb_api::DashboardName;
use agdb_api::UserLogin;
use agdb_api::UserStatus;
use axum::Json;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa::ToSchema;
use uuid::Uuid;

pub(crate) const LOGOUT_ALL_SESSIONS: &str = "all";
pub(crate) const LOGOUT_OTHER_SESSIONS: &str = "others";

#[derive(Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct LogoutQuery {
    pub session: Option<String>,
}

#[derive(Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct HomeDashboardParam {
    pub owner: String,
    pub name: String,
}

async fn verify_password(
    user: &ServerUser,
    password: String,
    rejected: (StatusCode, &str),
) -> ServerResult {
    let stored = Password::new(&user.username, &user.password, &user.salt)?;
    if stored.verify_password_async(password).await? {
        Ok(())
    } else {
        Err(ServerError::new(rejected.0, rejected.1))
    }
}

pub(crate) async fn do_login<P: ServerPlatform>(
    server_db: &ServerDb<P>,
    username: &str,
    password: &str,
) -> ServerResult<(DbId, String, String)> {
    let user = server_db.user(username).await.map_err(rejected)?;
    verify_password(
        &user,
        password.to_string(),
        (StatusCode::UNAUTHORIZED, "unauthorized"),
    )
    .await?;

    Ok((
        user.db_id.unwrap_or_default(),
        Uuid::new_v4().to_string(),
        Uuid::new_v4()
            .to_string()
            .chars()
            .filter(|c| *c != '-')
            .take(15)
            .collect(),
    ))
}

#[utoipa::path(post,
    path = "/api/v1/user/login",
    operation_id = "user_login",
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
    Json(request): Json<UserLogin>,
) -> ServerResponse<(StatusCode, Json<String>)> {
    let (user_id, token, session) =
        do_login(&server_db, &request.username, &request.password).await?;
    server_db
        .save_token(user_id, &token, agent.0, session)
        .await?;
    Ok((StatusCode::OK, Json(token)))
}

#[utoipa::path(post,
    path = "/api/v1/user/logout",
    operation_id = "user_logout",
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
    user: UserId,
    token: UserToken,
    Query(request): Query<LogoutQuery>,
    State(server_db): State<ServerDb<P>>,
) -> ServerResponse {
    match request.session.as_deref() {
        None => {
            server_db.remove_token(Some(user.0), &token.0).await?;
        }
        Some(LOGOUT_ALL_SESSIONS) => {
            server_db.remove_tokens(user.0).await?;
        }
        Some(LOGOUT_OTHER_SESSIONS) => {
            server_db.remove_tokens_except(user.0, &token.0).await?;
        }
        Some(session) => {
            server_db
                .remove_session(Some(user.0), session.to_string())
                .await?;
        }
    }

    Ok(StatusCode::CREATED)
}

#[utoipa::path(put,
    path = "/api/v1/user/change_password",
    operation_id = "user_change_password",
    tag = "agdb",
    security(("Token" = [])),
    request_body = ChangePassword,
    responses(
         (status = 201, description = "password changed"),
         (status = 403, description = "invalid credentials"),
         (status = 461, description = "password too short (<8)"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn change_password<P: ServerPlatform>(
    user: UserId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Json(request): Json<ChangePassword>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let user = server_db.user_by_id(user.0).await?;
    verify_password(
        &user,
        request.password,
        (StatusCode::FORBIDDEN, "invalid credentials"),
    )
    .await?;

    password::validate_password(&request.new_password)?;
    set_password(&cluster, user.username, request.new_password).await
}

pub(super) async fn set_password<P: ServerPlatform>(
    cluster: &Cluster<P>,
    username: String,
    password: String,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let pswd = Password::create_async(username, password).await?;
    cluster
        .exec_status(
            ChangePasswordAction {
                user: pswd.username,
                new_password: pswd.password.to_vec(),
                new_salt: pswd.user_salt.to_vec(),
            },
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(get,
    path = "/api/v1/user/status",
    operation_id = "user_status",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "User status", body = UserStatus),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn status<P: ServerPlatform>(
    user: UserId,
    username: UserName,
    State(server_db): State<ServerDb<P>>,
    State(config): State<Config>,
) -> ServerResponse<(StatusCode, Json<UserStatus>)> {
    let sessions = server_db.user_sessions(user.0).await?;
    Ok((
        StatusCode::OK,
        Json(UserStatus {
            admin: username.0 == config.admin,
            username: username.0,
            login: true,
            sessions,
        }),
    ))
}

#[utoipa::path(get,
    path = "/api/v1/user/home_dashboard",
    operation_id = "user_home_dashboard",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "the dashboard the user opens by default (null if none)", body = Option<DashboardName>),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn home_dashboard<P: ServerPlatform>(
    user: UserId,
    State(server_db): State<ServerDb<P>>,
) -> ServerResponse<(StatusCode, Json<Option<DashboardName>>)> {
    Ok((
        StatusCode::OK,
        Json(server_db.home_dashboard(user.0).await?),
    ))
}

#[utoipa::path(put,
    path = "/api/v1/user/home_dashboard",
    operation_id = "user_home_dashboard_set",
    tag = "agdb",
    security(("Token" = [])),
    params(HomeDashboardParam),
    responses(
         (status = 201, description = "home dashboard set"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "dashboard not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn home_dashboard_set<P: ServerPlatform>(
    user: UserId,
    username: UserName,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Query(request): Query<HomeDashboardParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let _ = server_db
        .user_dashboard(user.0, &request.owner, &request.name)
        .await?;

    cluster
        .exec_status(
            DashboardHomeSet {
                user: username.0,
                dashboard: Some((request.owner, request.name)),
            },
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(delete,
    path = "/api/v1/user/home_dashboard",
    operation_id = "user_home_dashboard_clear",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 204, description = "home dashboard cleared"),
         (status = 401, description = "unauthorized"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn home_dashboard_clear<P: ServerPlatform>(
    username: UserName,
    State(cluster): State<Cluster<P>>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    cluster
        .exec_status(
            DashboardHomeSet {
                user: username.0,
                dashboard: None,
            },
            StatusCode::NO_CONTENT,
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::tests::cluster_action::exec::prepared;
    use crate::error_code::ErrorCode;
    use crate::server_db::fail_query_after;

    mod verify_password {
        use super::*;

        #[tokio::test]
        async fn verify_password_with_an_invalid_stored_hash_should_report_the_catalog_error() {
            // GIVEN
            let state = prepared().await;
            let user = state.server_db.user("alice").await.unwrap();

            // WHEN
            let error = verify_password(
                &user,
                "password".into(),
                (StatusCode::UNAUTHORIZED, "unauthorized"),
            )
            .await
            .unwrap_err();

            // THEN
            assert!(!error.is_deterministic());
            assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
        }
    }

    mod do_login {
        use super::*;

        #[tokio::test]
        async fn do_login_with_a_failing_catalog_should_report_the_storage_error() {
            // GIVEN
            let state = prepared().await;

            // WHEN
            let (result, failed) =
                fail_query_after(0, do_login(&state.server_db, "alice", "password")).await;

            // THEN
            assert!(failed);
            assert_eq!(
                result.unwrap_err().status,
                StatusCode::from(ErrorCode::StorageError)
            );
        }

        #[tokio::test]
        async fn do_login_of_an_unknown_user_should_be_unauthorized() {
            let state = prepared().await;

            let error = do_login(&state.server_db, "nobody", "password")
                .await
                .unwrap_err();

            assert_eq!(error.status, StatusCode::UNAUTHORIZED);
        }
    }

    mod logout {
        use super::*;

        #[tokio::test]
        async fn logout_when_the_catalog_query_fails_should_keep_the_current_session() {
            // GIVEN
            let state = prepared().await;
            let id = state.server_db.user_id("alice").await.unwrap();

            for session in [
                None,
                Some(LOGOUT_ALL_SESSIONS),
                Some(LOGOUT_OTHER_SESSIONS),
                Some("s"),
            ] {
                // WHEN
                let (result, failed) = fail_query_after(
                    0,
                    logout(
                        UserId(id),
                        UserToken("t".into()),
                        Query(LogoutQuery {
                            session: session.map(str::to_owned),
                        }),
                        State(state.server_db.clone()),
                    ),
                )
                .await;

                // THEN
                assert!(failed, "{session:?}");
                assert!(!result.unwrap_err().is_deterministic());
                assert_eq!(state.server_db.user_id_from_token("t").await.unwrap(), id);
            }

            let retry = logout(
                UserId(id),
                UserToken("t".into()),
                Query(LogoutQuery { session: None }),
                State(state.server_db.clone()),
            )
            .await
            .unwrap();
            assert_eq!(retry, StatusCode::CREATED);
            assert!(state.server_db.user_id_from_token("t").await.is_err());
        }
    }

    mod login {
        use super::*;

        #[tokio::test]
        async fn login_when_the_session_cannot_be_saved_should_report_the_catalog_error() {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let user = state.server_db.user(&state.config.admin).await.unwrap();
            let id = user.db_id.unwrap();
            let request = UserLogin {
                username: user.username,
                password: state.config.admin.clone(),
            };
            let before = state.server_db.user_sessions(id).await.unwrap();

            // WHEN
            let (response, failed) = fail_query_after(
                1,
                login(
                    UserAgent("test".into()),
                    State(state.server_db.clone()),
                    Json(request),
                ),
            )
            .await;

            // THEN
            assert!(failed);
            assert!(!response.unwrap_err().is_deterministic());
            assert_eq!(state.server_db.user_sessions(id).await.unwrap(), before);
        }
    }

    mod status {
        use super::*;

        #[tokio::test]
        async fn status_with_unreadable_sessions_should_report_a_storage_error() {
            // GIVEN
            let state = prepared().await;
            let id = state.server_db.user_id("alice").await.unwrap();
            let status = || {
                super::status(
                    UserId(id),
                    UserName("alice".into()),
                    State(state.server_db.clone()),
                    State(state.config.clone()),
                )
            };

            // WHEN
            let (response, failed) = fail_query_after(0, status()).await;

            // THEN
            assert!(failed);
            assert!(!response.unwrap_err().is_deterministic());
            let (_, Json(status)) = status().await.unwrap();
            assert_eq!(status.sessions.len(), 1);
        }
    }

    mod home_dashboard {
        use super::*;

        #[tokio::test]
        async fn home_dashboard_with_an_unreadable_catalog_should_report_a_storage_error() {
            // GIVEN
            let state = prepared().await;
            let id = state.server_db.user_id("alice").await.unwrap();
            let home_dashboard =
                || super::home_dashboard(UserId(id), State(state.server_db.clone()));

            // WHEN
            let (response, failed) = fail_query_after(0, home_dashboard()).await;

            // THEN
            assert!(failed);
            assert!(!response.unwrap_err().is_deterministic());
            let (_, Json(home)) = home_dashboard().await.unwrap();
            assert!(home.is_none());
        }
    }
}
