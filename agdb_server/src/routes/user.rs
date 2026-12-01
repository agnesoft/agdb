use crate::action::change_password::ChangePassword as ChangePasswordAction;
use crate::action::dashboard_home_set::DashboardHomeSet;
use crate::cluster::Cluster;
use crate::config::Config;
use crate::password;
use crate::password::Password;
use crate::routes::ServerResult;
use crate::server_db::ServerDb;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerError;
use crate::server_error::ServerResponse;
use crate::server_state::ServerPlatform;
use crate::user_id::UserAgent;
use crate::user_id::UserId;
use crate::user_id::UserName;
use crate::user_id::UserToken;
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

pub(crate) async fn do_login<P: ServerPlatform>(
    server_db: &ServerDb<P>,
    username: &str,
    password: &str,
) -> ServerResult<(DbId, String, String)> {
    let user = server_db
        .user(username)
        .await
        .map_err(|_| ServerError::new(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let pswd = Password::new(&user.username, &user.password, &user.salt)?;

    if !pswd.verify_password_async(password.to_string()).await? {
        return Err(ServerError::new(StatusCode::UNAUTHORIZED, "unauthorized"));
    }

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
    )
)]
pub(crate) async fn change_password<P: ServerPlatform>(
    user: UserId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Json(request): Json<ChangePassword>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let user = server_db.user_by_id(user.0).await?;
    let old_pswd = Password::new(&user.username, &user.password, &user.salt)?;

    if !old_pswd
        .verify_password_async(request.password.clone())
        .await?
    {
        return Err(ServerError::new(
            StatusCode::FORBIDDEN,
            "invalid credentials",
        ));
    }

    password::validate_password(&request.new_password)?;
    let pswd = Password::create_async(user.username.clone(), request.new_password.clone()).await?;

    let (commit_index, _result) = cluster
        .exec(ChangePasswordAction {
            user: user.username,
            new_password: pswd.password.to_vec(),
            new_salt: pswd.user_salt.to_vec(),
        })
        .await?;

    Ok((
        StatusCode::CREATED,
        [("commit-index", commit_index.to_string())],
    ))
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
    )
)]
pub(crate) async fn home_dashboard_set<P: ServerPlatform>(
    user: UserId,
    username: UserName,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    request: Query<HomeDashboardParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let _ = server_db
        .user_dashboard(user.0, &request.owner, &request.name)
        .await?;

    let (commit_index, _result) = cluster
        .exec(DashboardHomeSet {
            user: username.0,
            dashboard: Some((request.owner.clone(), request.name.clone())),
        })
        .await?;

    Ok((
        StatusCode::CREATED,
        [("commit-index", commit_index.to_string())],
    ))
}

#[utoipa::path(delete,
    path = "/api/v1/user/home_dashboard",
    operation_id = "user_home_dashboard_clear",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 204, description = "home dashboard cleared"),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn home_dashboard_clear<P: ServerPlatform>(
    username: UserName,
    State(cluster): State<Cluster<P>>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let (commit_index, _result) = cluster
        .exec(DashboardHomeSet {
            user: username.0,
            dashboard: None,
        })
        .await?;

    Ok((
        StatusCode::NO_CONTENT,
        [("commit-index", commit_index.to_string())],
    ))
}
