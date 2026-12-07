pub(crate) mod user;

use crate::action::db_add::DbAdd;
use crate::action::db_audit_trim::DbAuditTrim;
use crate::action::db_backup::DbBackup;
use crate::action::db_convert::DbConvert;
use crate::action::db_copy::DbCopy;
use crate::action::db_delete::DbDelete;
use crate::action::db_exec::DbExec;
use crate::action::db_remove::DbRemove;
use crate::action::db_rename::DbRename;
use crate::action::db_restore::DbRestore;
use crate::action::db_rollback::DbRollback;
use crate::cluster::Cluster;
use crate::config::Config;
use crate::db_files::DbFiles;
use crate::db_files::DbName;
use crate::db_files::audit;
use crate::error_code::ErrorCode;
use crate::routes::db::AuditTrimParam;
use crate::routes::db::DbTypeParam;
use crate::routes::db::ServerDatabaseResource;
use crate::routes::db::clear_database;
use crate::routes::db::optimize_database;
use crate::server_db::ServerDb;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerResponse;
use crate::server_error::permission_denied;
use crate::server_state::ServerPlatform;
use crate::user_id::AdminId;
use crate::utilities::now_secs;
use crate::utilities::required_role;
use crate::wire::Negotiated;
use agdb_api::DbAudit;
use agdb_api::DbUserRole;
use agdb_api::Queries;
use agdb_api::QueriesResults;
use agdb_api::ServerDatabase;
use agplatform::Platform;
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
pub struct ServerDatabaseAdminRename {
    pub new_owner: String,
    pub new_db: String,
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/add",
    operation_id = "admin_db_add",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
        DbTypeParam,
    ),
    responses(
         (status = 201, description = "db added"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "user not found"),
         (status = 465, description = "db exists"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn add<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(db_files): State<DbFiles<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<DbTypeParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let owner_id = server_db.user_id(&owner).await?;

    if server_db
        .find_user_db_id(owner_id, &owner, &db)
        .await?
        .is_some()
    {
        return Err(ErrorCode::DbExists.into());
    }

    cluster
        .exec_status(
            DbAdd::new(owner, db, request.db_type, &db_files).await?,
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(get,
    path = "/api/v1/admin/db/{owner}/{db}/audit",
    operation_id = "admin_db_audit",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name")
    ),
    responses(
         (status = 200, description = "ok", body = DbAudit),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn audit<P: ServerPlatform>(
    _admin: AdminId,
    State(db_files): State<DbFiles<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, Json<DbAudit>)> {
    let owner_id = server_db.user_id(&owner).await?;
    server_db.user_db_id(owner_id, &owner, &db).await?;

    Ok((StatusCode::OK, Json(db_files.audit(&owner, &db).await?)))
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/audit/trim",
    operation_id = "admin_db_audit_trim",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
        AuditTrimParam,
    ),
    responses(
         (status = 200, description = "audit of the days before the last 'keep_days' days removed"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn audit_trim<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<AuditTrimParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let owner_id = server_db.user_id(&owner).await?;
    server_db.user_db_id(owner_id, &owner, &db).await?;

    cluster
        .exec_status(
            DbAuditTrim {
                owner,
                db,
                first_day: audit::first_kept_day(
                    now_secs(cluster.platform.clock()),
                    request.keep_days,
                ),
            },
            StatusCode::OK,
        )
        .await
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/backup",
    operation_id = "admin_db_backup",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 201, description = "backup created"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "db / user not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn backup<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let owner_id = server_db.user_id(&owner).await?;
    server_db.user_db_id(owner_id, &owner, &db).await?;

    cluster
        .exec_status(DbBackup { owner, db }, StatusCode::CREATED)
        .await
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/clear",
    operation_id = "admin_db_clear",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
        ServerDatabaseResource
    ),
    responses(
         (status = 201, description = "db resource(s) cleared", body = ServerDatabase),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn clear<P: ServerPlatform>(
    _admin: AdminId,
    State(db_files): State<DbFiles<P>>,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<ServerDatabaseResource>,
) -> ServerResponse<(StatusCode, CommitIndexHeader, Json<ServerDatabase>)> {
    let owner_id = server_db.user_id(&owner).await?;
    let role = server_db.user_db_role(owner_id, &owner, &db).await?;

    clear_database(
        &cluster,
        &server_db,
        &db_files,
        owner_id,
        DbName { owner, db },
        role,
        request.resource,
    )
    .await
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/convert",
    operation_id = "admin_db_convert",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
        DbTypeParam,
    ),
    responses(
         (status = 201, description = "db type changed"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn convert<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<DbTypeParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let owner_id = server_db.user_id(&owner).await?;
    let db_type = server_db.user_db(owner_id, &owner, &db).await?.db_type;

    if db_type == request.db_type {
        return Ok((StatusCode::CREATED, [("commit-index", String::new())]));
    }

    cluster
        .exec_status(
            DbConvert {
                owner,
                db,
                db_type: request.db_type,
            },
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/copy",
    operation_id = "admin_db_copy",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
        ServerDatabaseAdminRename
    ),
    responses(
         (status = 201, description = "db copied"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "user / db not found"),
         (status = 465, description = "target db exists"),
         (status = 467, description = "invalid db"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn copy<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<ServerDatabaseAdminRename>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let owner_id = server_db.user_id(&owner).await?;
    let db_type = server_db.user_db(owner_id, &owner, &db).await?.db_type;
    let new_owner_id = server_db.user_id(&request.new_owner).await?;

    if server_db
        .find_user_db_id(new_owner_id, &request.new_owner, &request.new_db)
        .await?
        .is_some()
    {
        return Err(ErrorCode::DbExists.into());
    }

    cluster
        .exec_status(
            DbCopy {
                owner,
                db,
                new_owner: request.new_owner.clone(),
                new_db: request.new_db.clone(),
                db_type,
            },
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(delete,
    path = "/api/v1/admin/db/{owner}/{db}/delete",
    operation_id = "admin_db_delete",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 204, description = "db deleted"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn delete<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let user_id = server_db.user_id(&owner).await?;
    let _ = server_db.user_db_id(user_id, &owner, &db).await?;

    cluster
        .exec_status(DbDelete { owner, db }, StatusCode::NO_CONTENT)
        .await
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/exec",
    operation_id = "admin_db_exec",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
    ),
    request_body = Queries,
    responses(
         (status = 200, description = "ok", body = QueriesResults),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "mutable queries not allowed"),
         (status = 404, description = "db not found"),
    )
)]
pub(crate) async fn exec<P: ServerPlatform>(
    _admin: AdminId,
    State(db_files): State<DbFiles<P>>,
    Path((owner, db)): Path<(String, String)>,
    Negotiated {
        value: queries,
        binary,
    }: Negotiated<Queries>,
) -> ServerResponse<(StatusCode, Negotiated<QueriesResults>)> {
    let required_role = required_role(&queries);
    if required_role != DbUserRole::Read {
        return Err(permission_denied(
            "mutable queries not allowed, use exec_mut endpoint",
        ));
    }
    let results = db_files.exec(&owner, &db, queries).await?;
    Ok((
        StatusCode::OK,
        Negotiated {
            value: QueriesResults(results),
            binary,
        },
    ))
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/exec_mut",
    operation_id = "admin_db_exec_mut",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
    ),
    request_body = Queries,
    responses(
         (status = 200, description = "ok", body = QueriesResults),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn exec_mut<P: ServerPlatform>(
    _admin: AdminId,
    State(db_files): State<DbFiles<P>>,
    State(cluster): State<Cluster<P>>,
    State(config): State<Config>,
    Path((owner, db)): Path<(String, String)>,
    Negotiated {
        value: queries,
        binary,
    }: Negotiated<Queries>,
) -> ServerResponse<(StatusCode, CommitIndexHeader, Negotiated<QueriesResults>)> {
    let required_role = required_role(&queries);

    let (commit_index, results) = if required_role == DbUserRole::Read {
        (0, db_files.exec(&owner, &db, queries).await?)
    } else {
        crate::routes::db::execute_mutating_queries(
            &cluster,
            DbExec {
                user: config.admin.clone(),
                owner,
                db,
                queries,
            },
        )
        .await?
    };

    Ok((
        StatusCode::OK,
        [("commit-index", commit_index.to_string())],
        Negotiated {
            value: QueriesResults(results),
            binary,
        },
    ))
}

#[utoipa::path(get,
    path = "/api/v1/admin/db/list",
    operation_id = "admin_db_list",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "ok", body = Vec<ServerDatabase>),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn list<P: ServerPlatform>(
    _admin: AdminId,
    State(db_files): State<DbFiles<P>>,
    State(server_db): State<ServerDb<P>>,
) -> ServerResponse<(StatusCode, Json<Vec<ServerDatabase>>)> {
    let databases = server_db.dbs().await?;
    let mut dbs = Vec::with_capacity(databases.len());

    for db in databases {
        dbs.push(ServerDatabase {
            size: db_files.db_size(&db.owner, &db.db).await.unwrap_or(0),
            db: db.db,
            owner: db.owner,
            db_type: db.db_type,
            role: DbUserRole::Admin,
            backup: db.backup,
            created: db.created,
        });
    }

    Ok((StatusCode::OK, Json(dbs)))
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/optimize",
    operation_id = "admin_db_optimize",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 200, description = "ok", body = ServerDatabase),
         (status = 401, description = "unauthorized"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn optimize<P: ServerPlatform>(
    _admin: AdminId,
    State(db_files): State<DbFiles<P>>,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader, Json<ServerDatabase>)> {
    let owner_id = server_db.user_id(&owner).await?;
    let database = server_db.user_db(owner_id, &owner, &db).await?;
    let role = server_db.user_db_role(owner_id, &owner, &db).await?;

    optimize_database(&cluster, &db_files, DbName { owner, db }, database, role).await
}

#[utoipa::path(delete,
    path = "/api/v1/admin/db/{owner}/{db}/remove",
    operation_id = "admin_db_remove",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 204, description = "db removed"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn remove<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let user_id = server_db.user_id(&owner).await?;
    let _ = server_db.user_db_id(user_id, &owner, &db).await?;

    cluster
        .exec_status(DbRemove { owner, db }, StatusCode::NO_CONTENT)
        .await
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/rename",
    operation_id = "admin_db_rename",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
        ServerDatabaseAdminRename
    ),
    responses(
         (status = 201, description = "db renamed"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "user / db not found"),
         (status = 465, description = "target db exists"),
         (status = 467, description = "invalid db"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn rename<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<ServerDatabaseAdminRename>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let owner_id = server_db.user_id(&owner).await?;
    let _ = server_db.user_db_id(owner_id, &owner, &db).await?;

    if owner == request.new_owner && db == request.new_db {
        return Ok((StatusCode::CREATED, [("commit-index", String::new())]));
    }

    let new_owner_id = server_db.user_id(&request.new_owner).await?;
    if server_db
        .find_user_db_id(new_owner_id, &request.new_owner, &request.new_db)
        .await?
        .is_some()
    {
        return Err(ErrorCode::DbExists.into());
    }

    cluster
        .exec_status(
            DbRename {
                owner,
                db,
                new_owner: request.new_owner.clone(),
                new_db: request.new_db.clone(),
            },
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/restore",
    operation_id = "admin_db_restore",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 201, description = "db restored"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "db or backup not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn restore<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let owner_id = server_db.user_id(&owner).await?;
    server_db.user_db_id(owner_id, &owner, &db).await?;

    cluster
        .exec_status(DbRestore { owner, db }, StatusCode::CREATED)
        .await
}

#[utoipa::path(post,
    path = "/api/v1/admin/db/{owner}/{db}/rollback",
    operation_id = "admin_db_rollback",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 201, description = "db rolled back"),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "db or backup not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn rollback<P: ServerPlatform>(
    _admin: AdminId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let owner_id = server_db.user_id(&owner).await?;
    server_db.user_db_id(owner_id, &owner, &db).await?;

    cluster
        .exec_status(DbRollback { owner, db }, StatusCode::CREATED)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_db::fail_query_after;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use agdb_api::DbKind;
    use agplatform::test_platform::TestPlatform;

    mod add {
        use super::*;

        async fn admin_add(
            state: &ServerState<TestPlatform>,
            owner: &str,
            db: &str,
        ) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
            add(
                AdminId(),
                State(state.cluster.clone()),
                State(state.db_files.clone()),
                State(state.server_db.clone()),
                Path((owner.to_string(), db.to_string())),
                Query(DbTypeParam {
                    db_type: DbKind::Mapped,
                }),
            )
            .await
        }

        #[tokio::test]
        async fn add_should_create_the_db_once() {
            // GIVEN
            let state = test_state().await;

            // WHEN
            let added = admin_add(&state, "admin", "db").await;
            let again = admin_add(&state, "admin", "db").await;

            // THEN
            assert_eq!(added.unwrap().0, StatusCode::CREATED);
            assert_eq!(
                again.err().unwrap().status,
                StatusCode::from(ErrorCode::DbExists)
            );
        }

        #[tokio::test]
        async fn add_with_an_unknown_owner_an_invalid_name_or_a_failed_query_should_fail() {
            // GIVEN
            let state = test_state().await;

            // WHEN
            let unknown = admin_add(&state, "nobody", "db").await;
            let invalid = admin_add(&state, "admin", "../db").await;
            let (failed, injected) = fail_query_after(1, admin_add(&state, "admin", "db")).await;

            // THEN
            assert_eq!(unknown.err().unwrap().status, StatusCode::NOT_FOUND);
            assert_eq!(
                invalid.err().unwrap().status,
                StatusCode::from(ErrorCode::DbInvalid)
            );
            assert!(injected);
            assert!(failed.is_err());
        }
    }
}
