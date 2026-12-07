pub(crate) mod user;

use crate::action::ClusterActionResult;
use crate::action::db_add::DbAdd;
use crate::action::db_audit_trim::DbAuditTrim;
use crate::action::db_backup::DbBackup;
use crate::action::db_clear::DbClear;
use crate::action::db_convert::DbConvert;
use crate::action::db_copy::DbCopy;
use crate::action::db_delete::DbDelete;
use crate::action::db_exec::DbExec;
use crate::action::db_optimize::DbOptimize;
use crate::action::db_remove::DbRemove;
use crate::action::db_rename::DbRename;
use crate::action::db_restore::DbRestore;
use crate::action::db_rollback::DbRollback;
use crate::cluster::Cluster;
use crate::cluster::cluster_error;
use crate::cluster::raft::ClusterError;
use crate::db_files::DbFiles;
use crate::db_files::DbName;
use crate::db_files::audit;
use crate::error_code::ErrorCode;
use crate::server_db::Database;
use crate::server_db::ServerDb;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerError;
use crate::server_error::ServerResponse;
use crate::server_error::ServerResult;
use crate::server_error::permission_denied;
use crate::server_state::ServerPlatform;
use crate::user_id::UserId;
use crate::utilities::now_secs;
use crate::utilities::required_role;
use crate::wire::Negotiated;
use agdb::DbId;
use agdb_api::DbAudit;
use agdb_api::DbKind;
use agdb_api::DbResource;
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
pub struct ServerDatabaseRename {
    pub new_db: String,
}

#[derive(Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub(crate) struct DbTypeParam {
    pub(crate) db_type: DbKind,
}

#[derive(Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct ServerDatabaseResource {
    pub resource: DbResource,
}

#[derive(Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct AuditTrimParam {
    /// Number of UTC days to keep before today, the audit of the older days is removed.
    pub keep_days: u64,
}

pub(crate) async fn clear_database<P: ServerPlatform>(
    cluster: &Cluster<P>,
    server_db: &ServerDb<P>,
    db_files: &DbFiles<P>,
    user: DbId,
    name: DbName,
    role: DbUserRole,
    resource: DbResource,
) -> ServerResponse<(StatusCode, CommitIndexHeader, Json<ServerDatabase>)> {
    let (index, _) = cluster
        .exec(DbClear {
            owner: name.owner.clone(),
            db: name.db.clone(),
            resource,
        })
        .await?;
    let database = server_db.user_db(user, &name.owner, &name.db).await?;
    db_files
        .db_size(&name.owner, &name.db)
        .await
        .map(|size| database_response(index, name, database, role, size))
}

pub(crate) async fn optimize_database<P: ServerPlatform>(
    cluster: &Cluster<P>,
    db_files: &DbFiles<P>,
    name: DbName,
    database: Database,
    role: DbUserRole,
) -> ServerResponse<(StatusCode, CommitIndexHeader, Json<ServerDatabase>)> {
    let (index, _) = cluster
        .exec(DbOptimize {
            owner: name.owner.clone(),
            db: name.db.clone(),
        })
        .await?;
    db_files
        .db_size(&name.owner, &name.db)
        .await
        .map(|size| database_response(index, name, database, role, size))
}

fn database_response(
    index: u64,
    name: DbName,
    database: Database,
    role: DbUserRole,
    size: u64,
) -> (StatusCode, CommitIndexHeader, Json<ServerDatabase>) {
    (
        StatusCode::OK,
        [("commit-index", index.to_string())],
        Json(ServerDatabase {
            db: name.db,
            owner: name.owner,
            db_type: database.db_type,
            role,
            backup: database.backup,
            size,
            created: database.created,
        }),
    )
}

#[utoipa::path(post,
    path = "/api/v1/db/{owner}/{db}/add",
    operation_id = "db_add",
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
         (status = 403, description = "cannot add db to another user"),
         (status = 465, description = "db already exists"),
         (status = 467, description = "db invalid"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn add<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(db_files): State<DbFiles<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<DbTypeParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let username = server_db.user_name(user.0).await?;

    if username != owner {
        return Err(ServerError::new(
            StatusCode::FORBIDDEN,
            "cannot add db to another user",
        ));
    }

    if server_db
        .find_user_db_id(user.0, &owner, &db)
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
    path = "/api/v1/db/{owner}/{db}/audit",
    operation_id = "db_audit",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name")
    ),
    responses(
         (status = 200, description = "ok", body = DbAudit),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "user / db not found"),
    )
)]
pub(crate) async fn audit<P: ServerPlatform>(
    user: UserId,
    State(db_files): State<DbFiles<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, Json<DbAudit>)> {
    server_db.user_db_id(user.0, &owner, &db).await?;

    Ok((StatusCode::OK, Json(db_files.audit(&owner, &db).await?)))
}

#[utoipa::path(post,
    path = "/api/v1/db/{owner}/{db}/audit/trim",
    operation_id = "db_audit_trim",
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
         (status = 403, description = "must be a db admin"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn audit_trim<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<AuditTrimParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let db_id = server_db.user_db_id(user.0, &owner, &db).await?;

    if !server_db.is_db_admin(user.0, db_id).await? {
        return Err(permission_denied("admin only"));
    }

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
    path = "/api/v1/db/{owner}/{db}/backup",
    operation_id = "db_backup",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 201, description = "backup created"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "must be a db admin / memory db cannot have backup"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn backup<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let db_id = server_db.user_db_id(user.0, &owner, &db).await?;

    if !server_db.is_db_admin(user.0, db_id).await? {
        return Err(permission_denied("admin only"));
    }

    cluster
        .exec_status(DbBackup { owner, db }, StatusCode::CREATED)
        .await
}

#[utoipa::path(post,
    path = "/api/v1/db/{owner}/{db}/clear",
    operation_id = "db_clear",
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
         (status = 403, description = "must be a db admin"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn clear<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(db_files): State<DbFiles<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<ServerDatabaseResource>,
) -> ServerResponse<(StatusCode, CommitIndexHeader, Json<ServerDatabase>)> {
    let db_id = server_db.user_db_id(user.0, &owner, &db).await?;
    let role = server_db.user_db_role(user.0, &owner, &db).await?;

    if !server_db.is_db_admin(user.0, db_id).await? {
        return Err(permission_denied("admin only"));
    }

    clear_database(
        &cluster,
        &server_db,
        &db_files,
        user.0,
        DbName { owner, db },
        role,
        request.resource,
    )
    .await
}

#[utoipa::path(post,
    path = "/api/v1/db/{owner}/{db}/convert",
    operation_id = "db_convert",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
        DbTypeParam,
    ),
    responses(
         (status = 201, description = "db type changes"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "must be a db admin"),
         (status = 404, description = "user / db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn convert<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<DbTypeParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let database = server_db.user_db(user.0, &owner, &db).await?;

    if !server_db
        .is_db_admin(user.0, database.db_id.unwrap_or_default())
        .await?
    {
        return Err(permission_denied("admin only"));
    }

    if database.db_type == request.db_type {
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
    path = "/api/v1/db/{owner}/{db}/copy",
    operation_id = "db_copy",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
        ServerDatabaseRename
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
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<ServerDatabaseRename>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let db_type = server_db.user_db(user.0, &owner, &db).await?.db_type;
    let username = server_db.user_name(user.0).await?;

    if server_db
        .find_user_db_id(user.0, &username, &request.new_db)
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
                new_owner: username,
                new_db: request.new_db.clone(),
                db_type,
            },
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(delete,
    path = "/api/v1/db/{owner}/{db}/delete",
    operation_id = "db_delete",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 204, description = "db deleted"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "user must be a db owner"),
         (status = 404, description = "db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn delete<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let username = server_db.user_name(user.0).await?;

    if owner != username {
        return Err(permission_denied("owner only"));
    }

    let _ = server_db.user_db_id(user.0, &owner, &db).await?;

    cluster
        .exec_status(DbDelete { owner, db }, StatusCode::NO_CONTENT)
        .await
}

#[utoipa::path(post,
    path = "/api/v1/db/{owner}/{db}/exec",
    operation_id = "db_exec",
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
    user: UserId,
    State(db_files): State<DbFiles<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    Negotiated {
        value: queries,
        binary,
    }: Negotiated<Queries>,
) -> ServerResponse<(StatusCode, Negotiated<QueriesResults>)> {
    let _ = server_db.user_db_id(user.0, &owner, &db).await?;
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
    path = "/api/v1/db/{owner}/{db}/exec_mut",
    operation_id = "db_exec_mut",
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
         (status = 403, description = "must have at least write role"),
         (status = 404, description = "db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn exec_mut<P: ServerPlatform>(
    user: UserId,
    State(db_files): State<DbFiles<P>>,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    Negotiated {
        value: queries,
        binary,
    }: Negotiated<Queries>,
) -> ServerResponse<(StatusCode, CommitIndexHeader, Negotiated<QueriesResults>)> {
    let role = server_db.user_db_role(user.0, &owner, &db).await?;
    let required_role = required_role(&queries);

    if role == DbUserRole::Read {
        return Err(permission_denied("write rights required"));
    }

    let (commit_index, results) = if required_role == DbUserRole::Read {
        (0, db_files.exec(&owner, &db, queries).await?)
    } else {
        let username = server_db.user_name(user.0).await?;
        execute_mutating_queries(
            &cluster,
            DbExec {
                user: username,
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

pub(crate) async fn execute_mutating_queries<P: ServerPlatform>(
    cluster: &Cluster<P>,
    action: DbExec,
) -> ServerResponse<(u64, Vec<agdb::QueryResult>)> {
    cluster.exec(action).await.and_then(query_results)
}

fn query_results(
    (index, result): (u64, ClusterActionResult),
) -> ServerResult<(u64, Vec<agdb::QueryResult>)> {
    match result {
        ClusterActionResult::QueryResults(results) => Ok((index, results)),
        ClusterActionResult::None => Err(cluster_error(ClusterError::ResultUnknown { index })),
    }
}

#[utoipa::path(get,
    path = "/api/v1/db/list",
    operation_id = "db_list",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "ok", body = Vec<ServerDatabase>),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn list<P: ServerPlatform>(
    user: UserId,
    State(db_files): State<DbFiles<P>>,
    State(server_db): State<ServerDb<P>>,
) -> ServerResponse<(StatusCode, Json<Vec<ServerDatabase>>)> {
    let databases = server_db.user_dbs(user.0).await?;
    let mut dbs = Vec::with_capacity(databases.len());

    for (role, db) in databases {
        dbs.push(ServerDatabase {
            size: db_files.db_size(&db.owner, &db.db).await.unwrap_or(0),
            db: db.db,
            owner: db.owner,
            db_type: db.db_type,
            role,
            backup: db.backup,
            created: db.created,
        });
    }

    Ok((StatusCode::OK, Json(dbs)))
}

#[utoipa::path(post,
    path = "/api/v1/db/{owner}/{db}/optimize",
    operation_id = "db_optimize",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 200, description = "ok", body = ServerDatabase),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "must have write permissions"),
         (status = 404, description = "db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn optimize<P: ServerPlatform>(
    user: UserId,
    State(db_files): State<DbFiles<P>>,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader, Json<ServerDatabase>)> {
    let database = server_db.user_db(user.0, &owner, &db).await?;
    let role = server_db.user_db_role(user.0, &owner, &db).await?;

    if role == DbUserRole::Read {
        return Err(permission_denied("write rights required"));
    }

    optimize_database(&cluster, &db_files, DbName { owner, db }, database, role).await
}

#[utoipa::path(delete,
    path = "/api/v1/db/{owner}/{db}/remove",
    operation_id = "db_remove",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 204, description = "db removed"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "user must be a db owner"),
         (status = 404, description = "db not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn remove<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let user_name = server_db.user_name(user.0).await?;

    if owner != user_name {
        return Err(permission_denied("owner only"));
    }

    let _ = server_db.user_db_id(user.0, &owner, &db).await?;

    cluster
        .exec_status(DbRemove { owner, db }, StatusCode::NO_CONTENT)
        .await
}

#[utoipa::path(post,
    path = "/api/v1/db/{owner}/{db}/rename",
    operation_id = "db_rename",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "db owner user name"),
        ("db" = String, Path, description = "db name"),
        ServerDatabaseRename
    ),
    responses(
         (status = 201, description = "db renamed"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "user must be a db owner"),
         (status = 404, description = "user / db not found"),
         (status = 465, description = "target db exists"),
         (status = 467, description = "invalid db"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn rename<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
    request: Query<ServerDatabaseRename>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let username = server_db.user_name(user.0).await?;

    if owner != username {
        return Err(permission_denied("owner only"));
    }

    if request.new_db == db {
        return Ok((StatusCode::CREATED, [("commit-index", String::new())]));
    }

    if server_db
        .find_user_db_id(user.0, &username, &request.new_db)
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
                new_owner: username,
                new_db: request.new_db.to_string(),
            },
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(post,
    path = "/api/v1/db/{owner}/{db}/restore",
    operation_id = "db_restore",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 201, description = "db restored"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "must be a db admin"),
         (status = 404, description = "backup not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn restore<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let db_id = server_db.user_db_id(user.0, &owner, &db).await?;

    if !server_db.is_db_admin(user.0, db_id).await? {
        return Err(permission_denied("admin only"));
    }

    cluster
        .exec_status(DbRestore { owner, db }, StatusCode::CREATED)
        .await
}

#[utoipa::path(post,
    path = "/api/v1/db/{owner}/{db}/rollback",
    operation_id = "db_rollback",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "user name"),
        ("db" = String, Path, description = "db name"),
    ),
    responses(
         (status = 201, description = "db rolled back"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "must be a db admin"),
         (status = 404, description = "backup not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn rollback<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, db)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let db_id = server_db.user_db_id(user.0, &owner, &db).await?;

    if !server_db.is_db_admin(user.0, db_id).await? {
        return Err(permission_denied("admin only"));
    }

    cluster
        .exec_status(DbRollback { owner, db }, StatusCode::CREATED)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::tests::cluster_action::exec::prepared;
    use crate::server_db::fail_query_after;
    use crate::server_state::test_state;
    use agplatform::test_platform::test_fs::FsOp;

    mod clear_database {
        use super::*;
        use crate::action::tests::cluster_action::exec::setup_actions;

        #[tokio::test]
        async fn clear_database_with_unreadable_metadata_after_commit_should_report_the_storage_error()
         {
            // GIVEN
            let state = test_state().await;
            for action in setup_actions() {
                let name = action.name();
                state.cluster.exec(action).await.expect(name);
            }
            let owner = state.server_db.user_id("alice").await.unwrap();
            assert!(
                !state
                    .db_files
                    .audit("alice", "mydb")
                    .await
                    .unwrap()
                    .0
                    .is_empty()
            );

            // WHEN
            let (response, failed) = fail_query_after(
                0,
                clear_database(
                    &state.cluster,
                    &state.server_db,
                    &state.db_files,
                    owner,
                    DbName::new("alice", "mydb"),
                    DbUserRole::Admin,
                    DbResource::Audit,
                ),
            )
            .await;

            // THEN
            assert!(failed);
            assert!(!response.unwrap_err().is_deterministic());
            assert!(
                state
                    .db_files
                    .audit("alice", "mydb")
                    .await
                    .unwrap()
                    .0
                    .is_empty()
            );
        }
    }

    mod query_results {
        use super::*;

        #[test]
        fn query_results_should_answer_the_results_with_their_commit_index() {
            let results = vec![agdb::QueryResult::default()];

            let answered =
                query_results((5, ClusterActionResult::QueryResults(results.clone()))).unwrap();

            assert_eq!(answered, (5, results));
        }

        #[test]
        fn query_results_without_results_should_report_them_lost() {
            let error = query_results((5, ClusterActionResult::None)).unwrap_err();

            assert_eq!(error.status, StatusCode::from_u16(521).unwrap());
            assert_eq!(
                error.description,
                "the request was committed at index 5, its result is lost on this node"
            );
        }
    }

    mod list {
        use super::*;

        #[tokio::test]
        async fn list_with_a_failing_catalog_should_report_the_storage_error() {
            // GIVEN
            let state = prepared().await;
            let owner = state.server_db.user_id("alice").await.unwrap();

            // WHEN
            let (response, failed) = fail_query_after(
                0,
                super::list(
                    UserId(owner),
                    State(state.db_files.clone()),
                    State(state.server_db.clone()),
                ),
            )
            .await;

            // THEN
            assert!(failed);
            assert_eq!(
                response.unwrap_err().status,
                StatusCode::from(ErrorCode::StorageError)
            );
        }

        #[tokio::test]
        async fn list_with_missing_local_storage_should_report_the_database_without_a_size() {
            // GIVEN
            let state = prepared().await;
            let owner = state.server_db.user_id("alice").await.unwrap();
            let mydb = DbName::new("alice", "mydb");
            state
                .db_files
                .acquire(crate::db_files::write_all(std::slice::from_ref(&mydb)))
                .await
                .remove_db(&mydb)
                .await
                .unwrap();

            // WHEN
            let (_, Json(list)) = super::list(
                UserId(owner),
                State(state.db_files.clone()),
                State(state.server_db.clone()),
            )
            .await
            .unwrap();

            // THEN
            assert_eq!(
                list.iter()
                    .map(|db| (db.owner.as_str(), db.db.as_str(), db.size))
                    .collect::<Vec<_>>(),
                vec![("alice", "mydb", 0)]
            );
        }
    }

    mod audit {
        use super::*;

        #[tokio::test]
        async fn audit_with_unreadable_catalog_or_audit_directory_should_report_the_storage_error()
        {
            // GIVEN
            let state = prepared().await;
            let owner = state.server_db.user_id("alice").await.unwrap();
            let audit = || {
                super::audit(
                    UserId(owner),
                    State(state.db_files.clone()),
                    State(state.server_db.clone()),
                    Path(("alice".into(), "mydb".into())),
                )
            };
            let dir = crate::db_files::db_audit_dir("alice", "mydb", &state.config);

            // WHEN
            let (response, failed) = fail_query_after(0, audit()).await;
            assert!(failed);
            assert!(!response.unwrap_err().is_deterministic());
            state.platform.fs.set_io_error(
                FsOp::ReadDir,
                dir,
                std::io::ErrorKind::PermissionDenied,
            );
            let error = audit().await.unwrap_err();
            state.platform.fs.clear_faults();

            // THEN
            assert!(!error.is_deterministic());
            let (_, Json(entries)) = audit().await.unwrap();
            assert_eq!(entries.0.len(), 1);
        }
    }

    mod add {
        use super::*;

        #[tokio::test]
        async fn add_with_an_invalid_name_should_fail_as_invalid() {
            // GIVEN
            let state = test_state().await;
            let admin = state
                .server_db
                .find_user_id("admin")
                .await
                .unwrap()
                .unwrap();

            // WHEN
            let added = add(
                UserId(admin),
                State(state.cluster.clone()),
                State(state.db_files.clone()),
                State(state.server_db.clone()),
                Path(("admin".to_string(), "../db".to_string())),
                Query(DbTypeParam {
                    db_type: DbKind::Mapped,
                }),
            )
            .await;

            // THEN
            assert_eq!(
                added.err().unwrap().status,
                StatusCode::from(ErrorCode::DbInvalid)
            );
        }

        #[tokio::test]
        async fn add_with_failing_storage_should_fail_at_once() {
            // GIVEN
            let state = test_state().await;
            let admin = state
                .server_db
                .find_user_id("admin")
                .await
                .unwrap()
                .unwrap();
            state
                .platform
                .fs
                .set_io_error(FsOp::CreateDir, "", std::io::ErrorKind::Other);

            // WHEN
            let added = add(
                UserId(admin),
                State(state.cluster.clone()),
                State(state.db_files.clone()),
                State(state.server_db.clone()),
                Path(("admin".to_string(), "db".to_string())),
                Query(DbTypeParam {
                    db_type: DbKind::Mapped,
                }),
            )
            .await;

            // THEN
            state.platform.fs.clear_faults();
            assert_eq!(added.err().unwrap().status.as_u16(), 471);
            crate::utilities::until(async || state.cluster.status().faults.is_empty()).await;
            assert!(
                state
                    .server_db
                    .user_db_id(admin, "admin", "db")
                    .await
                    .is_err()
            );
        }
    }
}
