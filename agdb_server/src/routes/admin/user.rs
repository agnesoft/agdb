use crate::action::change_password::ChangePassword as ChangePasswordAction;
use crate::action::user_add::UserAdd;
use crate::action::user_delete::UserDelete;
use crate::cluster::Cluster;
use crate::error_code::ErrorCode;
use crate::password;
use crate::password::Password;
use crate::routes::user::LOGOUT_ALL_SESSIONS;
use crate::routes::user::LOGOUT_OTHER_SESSIONS;
use crate::routes::user::LogoutQuery;
use crate::server_db::ServerDb;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerResponse;
use crate::server_state::ServerPlatform;
use crate::user_id::AdminId;
use agdb_api::UserCredentials;
use agdb_api::UserStatus;
use axum::Json;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;

#[utoipa::path(post,
    path = "/api/v1/admin/user/{username}/add",
    operation_id = "admin_user_add",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("username" = String, Path, description = "desired user name"),
    ),
    request_body = UserCredentials,
    responses(
         (status = 201, description = "user created"),
         (status = 400, description = "invalid user name"),
         (status = 401, description = "unauthorized"),
         (status = 461, description = "password too short (<8)"),
         (status = 462, description = "name too short (<3)"),
         (status = 463, description = "user exists"),
    )
)]
pub(crate) async fn add<P: ServerPlatform>(
    _admin_id: AdminId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Path(username): Path<String>,
    Json(request): Json<UserCredentials>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    password::validate_username(&username)?;
    password::validate_password(&request.password)?;

    if server_db.find_user_id(&username).await?.is_some() {
        return Err(ErrorCode::UserExists.into());
    }

    let pswd = Password::create_async(username.clone(), request.password.clone()).await?;

    let (commit_index, _result) = cluster
        .exec(UserAdd {
            user: username,
            password: pswd.password.to_vec(),
            salt: pswd.user_salt.to_vec(),
        })
        .await?;

    Ok((
        StatusCode::CREATED,
        [("commit-index", commit_index.to_string())],
    ))
}

#[utoipa::path(put,
    path = "/api/v1/admin/user/{username}/change_password",
    operation_id = "admin_user_change_password",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("username" = String, Path, description = "user name"),
    ),
    request_body = UserCredentials,
    responses(
         (status = 201, description = "password changed"),
         (status = 401, description = "unauthorized"),
         (status = 464, description = "user not found"),
    )
)]
pub(crate) async fn change_password<P: ServerPlatform>(
    _admin_id: AdminId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Path(username): Path<String>,
    Json(request): Json<UserCredentials>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let _user = server_db.user_id(&username).await?;
    let pswd = Password::create_async(username.clone(), request.password.clone()).await?;

    let (commit_index, _result) = cluster
        .exec(ChangePasswordAction {
            user: username.to_string(),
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
    path = "/api/v1/admin/user/list",
    operation_id = "admin_user_list",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "ok", body = Vec<UserStatus>),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn list<P: ServerPlatform>(
    _admin: AdminId,
    State(server_db): State<ServerDb<P>>,
) -> ServerResponse<(StatusCode, Json<Vec<UserStatus>>)> {
    Ok((StatusCode::OK, Json(server_db.user_statuses().await?)))
}

#[utoipa::path(post,
    path = "/api/v1/admin/user/{username}/logout",
    operation_id = "admin_user_logout",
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
pub(crate) async fn logout<P: ServerPlatform>(
    _admin: AdminId,
    State(server_db): State<ServerDb<P>>,
    Path(username): Path<String>,
    Query(request): Query<LogoutQuery>,
) -> ServerResponse {
    let user_id = server_db.user_id(&username).await?;

    match request.session.as_deref() {
        None => {
            server_db.remove_tokens(user_id).await?;
        }
        Some(LOGOUT_ALL_SESSIONS) | Some(LOGOUT_OTHER_SESSIONS) => {
            server_db.remove_tokens(user_id).await?;
        }
        Some(session) => {
            server_db
                .remove_session(Some(user_id), session.to_string())
                .await?;
        }
    }

    Ok(StatusCode::CREATED)
}

#[utoipa::path(post,
    path = "/api/v1/admin/user/logout_all",
    operation_id = "admin_user_logout_all",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 201, description = "users logged out"),
         (status = 401, description = "admin only"),
    )
)]
pub(crate) async fn logout_all<P: ServerPlatform>(
    _admin: AdminId,
    State(server_db): State<ServerDb<P>>,
) -> ServerResponse {
    server_db.remove_all_tokens().await?;

    Ok(StatusCode::CREATED)
}

#[utoipa::path(delete,
    path = "/api/v1/admin/user/{username}/delete",
    operation_id = "admin_user_delete",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("username" = String, Path, description = "user name"),
    ),
    responses(
         (status = 204, description = "user deleted", body = Vec<UserStatus>),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "user not found"),
    )
)]
pub(crate) async fn delete<P: ServerPlatform>(
    _admin: AdminId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Path(username): Path<String>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    server_db.user_id(&username).await?;

    let (commit_index, _result) = cluster
        .exec(UserDelete {
            user: username.to_string(),
        })
        .await?;

    Ok((
        StatusCode::NO_CONTENT,
        [("commit-index", commit_index.to_string())],
    ))
}
