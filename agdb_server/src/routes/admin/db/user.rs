use crate::action::db_user_add::DbUserAdd;
use crate::action::db_user_remove::DbUserRemove;
use crate::cluster::Cluster;
use crate::routes::db::user::DbUserRoleParam;
use crate::server_db::ServerDb;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerResponse;
use crate::server_error::permission_denied;
use crate::server_state::ServerPlatform;
use crate::user_id::AdminId;
use agdb_api::DbUser;
use axum::Json;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;

#[utoipa::path(put,
    path = "/api/v1/admin/db/{owner}/{db}/user/{username}/add",
    operation_id = "admin_db_user_add",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
        ("username" = String, Path, description = "user name"),
        DbUserRoleParam,
    ),
    responses(
         (status = 201, description = "user added"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "cannot change role of db owner"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn add<P: ServerPlatform>(
    _admin: AdminId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Path((owner, db, username)): Path<(String, String, String)>,
    request: Query<DbUserRoleParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    if owner == username {
        return Err(permission_denied("cannot change role of db owner"));
    }

    let owner_id = server_db.user_id(&owner).await?;
    let _ = server_db.user_db_id(owner_id, &owner, &db).await?;
    let _ = server_db.user_id(&username).await?;

    cluster
        .exec_status(
            DbUserAdd {
                owner,
                db,
                user: username,
                db_role: request.db_role,
            },
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(get,
    path = "/api/v1/admin/db/{owner}/{db}/user/list",
    operation_id = "admin_db_user_list",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 200, description = "ok", body = Vec<DbUser>),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "db not found"),
    )
)]
pub(crate) async fn list<P: ServerPlatform>(
    _admin: AdminId,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, Json<Vec<DbUser>>)> {
    let owner_id = server_db.user_id(&owner).await?;
    let db_id = server_db.user_db_id(owner_id, &owner, &db).await?;

    Ok((StatusCode::OK, Json(server_db.db_users(db_id).await?)))
}

#[utoipa::path(delete,
    path = "/api/v1/admin/db/{owner}/{db}/user/{username}/remove",
    operation_id = "admin_db_user_remove",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
        ("username" = String, Path, description = "user name"),
    ),
    responses(
         (status = 204, description = "user removed"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "cannot remove db owner"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn remove<P: ServerPlatform>(
    _admin: AdminId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Path((owner, db, username)): Path<(String, String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    if owner == username {
        return Err(permission_denied("cannot remove owner"));
    }

    let owner_id = server_db.user_id(&owner).await?;
    let _ = server_db.user_db_id(owner_id, &owner, &db).await?;
    let _ = server_db.user_id(&username).await?;

    cluster
        .exec_status(
            DbUserRemove {
                owner,
                db,
                user: username,
            },
            StatusCode::NO_CONTENT,
        )
        .await
}
