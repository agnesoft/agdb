use crate::action::db_user_add::DbUserAdd;
use crate::action::db_user_remove::DbUserRemove;
use crate::cluster::Cluster;
use crate::server_db::ServerDb;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerResponse;
use crate::server_error::permission_denied;
use crate::server_state::ServerPlatform;
use crate::user_id::UserId;
use agdb_api::DbUser;
use agdb_api::DbUserRole;
use axum::Json;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa::ToSchema;

#[derive(Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub(crate) struct DbUserRoleParam {
    pub(crate) db_role: DbUserRole,
}

#[utoipa::path(put,
    path = "/api/v1/db/{owner}/{db}/user/{username}/add",
    operation_id = "db_user_add",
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
         (status = 403, description = "user must be a db admin / cannot change role of db owner"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn add<P: ServerPlatform>(
    user: UserId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Path((owner, db, username)): Path<(String, String, String)>,
    request: Query<DbUserRoleParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    if owner == username {
        return Err(permission_denied("cannot change role of db owner"));
    }

    let db_id = server_db.user_db_id(user.0, &owner, &db).await?;

    if !server_db.is_db_admin(user.0, db_id).await? {
        return Err(permission_denied("admin only"));
    }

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
    path = "/api/v1/db/{owner}/{db}/user/list",
    operation_id = "db_user_list",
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
    user: UserId,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, Json<Vec<DbUser>>)> {
    let db_id = server_db.user_db_id(user.0, &owner, &db).await?;

    Ok((StatusCode::OK, Json(server_db.db_users(db_id).await?)))
}

#[utoipa::path(delete,
    path = "/api/v1/db/{owner}/{db}/user/{username}/remove",
    operation_id = "db_user_remove",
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
         (status = 403, description = "must be admin / cannot remove db owner"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn remove<P: ServerPlatform>(
    user: UserId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
    Path((owner, db, username)): Path<(String, String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    if owner == username {
        return Err(permission_denied("cannot remove owner"));
    }

    let db_id = server_db.user_db_id(user.0, &owner, &db).await?;
    let user_id = server_db.user_id(&username).await?;

    if user.0 != user_id && !server_db.is_db_admin(user.0, db_id).await? {
        return Err(permission_denied("admin only"));
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    mod db_user_role_param {
        use super::*;

        #[test]
        fn db_user_role_param_should_deserialize_the_role() {
            let param: DbUserRoleParam = serde_json::from_str(r#"{"db_role":"admin"}"#).unwrap();

            assert_eq!(param.db_role, DbUserRole::Admin);
        }
    }
}
