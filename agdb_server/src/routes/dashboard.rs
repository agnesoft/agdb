pub(crate) mod user;

use crate::action::dashboard_public_set::DashboardPublicSet;
use crate::action::dashboard_remove::DashboardRemove;
use crate::action::dashboard_rename::DashboardRename;
use crate::action::dashboard_save::DashboardSave;
use crate::cluster::Cluster;
use crate::server_db::ServerDashboard;
use crate::server_db::ServerDb;
use crate::server_db::dashboard_exists;
use crate::server_error::CommitIndexHeader;
use crate::server_error::ServerError;
use crate::server_error::ServerResponse;
use crate::server_error::ServerResult;
use crate::server_error::permission_denied;
use crate::server_state::ServerPlatform;
use crate::user_id::UserId;
use crate::user_id::UserName;
use crate::utilities::now_secs;
use agdb_api::Dashboard;
use agdb_api::DashboardConfig;
use agdb_api::DashboardSummary;
use agdb_api::DbUserRole;
use agplatform::Platform;
use axum::Json;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa::ToSchema;

/// Largest accepted dashboard config (bytes).
pub(crate) const MAX_DASHBOARD_CONFIG: usize = 256 * 1024;
const MAX_DASHBOARD_NAME: usize = 64;

#[derive(Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct DashboardRenameParam {
    pub new_name: String,
}

#[derive(Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct DashboardPublicParam {
    /// Every user can view a public dashboard.
    pub public: bool,
}

fn validate_name(name: &str) -> ServerResult {
    let valid = !name.is_empty()
        && name.len() <= MAX_DASHBOARD_NAME
        // "." and ".." would be collapsed out of the URL path.
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');

    if valid {
        Ok(())
    } else {
        Err(ServerError::new(
            StatusCode::BAD_REQUEST,
            &format!(
                "invalid dashboard name '{name}': use 1-{MAX_DASHBOARD_NAME} characters [A-Za-z0-9_.-], not starting with '.'"
            ),
        ))
    }
}

pub(crate) fn validate_config(config: &str) -> ServerResult {
    if config.len() > MAX_DASHBOARD_CONFIG {
        return Err(ServerError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!("dashboard config too large (>{MAX_DASHBOARD_CONFIG} bytes)"),
        ));
    }
    Ok(())
}

pub(crate) fn dashboard_response(
    dashboard: ServerDashboard,
    role: DbUserRole,
    public: bool,
) -> Dashboard {
    Dashboard {
        owner: dashboard.owner,
        name: dashboard.name,
        config: dashboard.config,
        updated: dashboard.updated,
        role,
        public,
    }
}

/// Adds a dashboard for `owner` (an existing user).
pub(crate) async fn add_dashboard<P: ServerPlatform>(
    cluster: &Cluster<P>,
    server_db: &ServerDb<P>,
    owner: String,
    name: String,
    config: String,
) -> ServerResult<(StatusCode, CommitIndexHeader)> {
    validate_name(&name)?;
    validate_config(&config)?;

    if server_db.dashboard_exists(&owner, &name).await? {
        return Err(dashboard_exists(&name));
    }

    cluster
        .exec_status(
            DashboardSave {
                owner,
                name,
                config,
                create: true,
                updated: now_secs(cluster.platform.clock()),
            },
            StatusCode::CREATED,
        )
        .await
}

/// Replaces the config of an existing dashboard.
pub(crate) async fn save_dashboard<P: ServerPlatform>(
    cluster: &Cluster<P>,
    owner: String,
    name: String,
    config: String,
) -> ServerResult<(StatusCode, CommitIndexHeader)> {
    cluster
        .exec_status(
            DashboardSave {
                owner,
                name,
                config,
                create: false,
                updated: now_secs(cluster.platform.clock()),
            },
            StatusCode::CREATED,
        )
        .await
}

pub(crate) async fn rename_dashboard<P: ServerPlatform>(
    cluster: &Cluster<P>,
    server_db: &ServerDb<P>,
    owner: String,
    name: String,
    new_name: String,
) -> ServerResult<(StatusCode, CommitIndexHeader)> {
    validate_name(&new_name)?;

    if server_db.dashboard_exists(&owner, &new_name).await? {
        return Err(dashboard_exists(&new_name));
    }

    cluster
        .exec_status(
            DashboardRename {
                owner,
                name,
                new_name,
                updated: now_secs(cluster.platform.clock()),
            },
            StatusCode::CREATED,
        )
        .await
}

pub(crate) async fn remove_dashboard<P: ServerPlatform>(
    cluster: &Cluster<P>,
    owner: String,
    name: String,
) -> ServerResult<(StatusCode, CommitIndexHeader)> {
    cluster
        .exec_status(DashboardRemove { owner, name }, StatusCode::NO_CONTENT)
        .await
}

pub(crate) async fn set_dashboard_public<P: ServerPlatform>(
    cluster: &Cluster<P>,
    owner: String,
    name: String,
    public: bool,
) -> ServerResult<(StatusCode, CommitIndexHeader)> {
    cluster
        .exec_status(
            DashboardPublicSet {
                owner,
                name,
                public,
            },
            StatusCode::CREATED,
        )
        .await
}

#[utoipa::path(get,
    path = "/api/v1/dashboard/list",
    operation_id = "dashboard_list",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "ok", body = Vec<DashboardSummary>),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn list<P: ServerPlatform>(
    user: UserId,
    State(server_db): State<ServerDb<P>>,
) -> ServerResponse<(StatusCode, Json<Vec<DashboardSummary>>)> {
    let dashboards = server_db.user_dashboards(user.0).await?;
    Ok((StatusCode::OK, Json(dashboards)))
}

#[utoipa::path(get,
    path = "/api/v1/dashboard/{owner}/{name}",
    operation_id = "dashboard_get",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "dashboard owner user name"),
        ("name" = String, Path, description = "dashboard name"),
    ),
    responses(
         (status = 200, description = "ok", body = Dashboard),
         (status = 401, description = "unauthorized"),
         (status = 404, description = "dashboard not found"),
    )
)]
pub(crate) async fn get<P: ServerPlatform>(
    user: UserId,
    State(server_db): State<ServerDb<P>>,
    Path((owner, name)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, Json<Dashboard>)> {
    let access = server_db.user_dashboard(user.0, &owner, &name).await?;
    Ok((
        StatusCode::OK,
        Json(dashboard_response(
            access.dashboard,
            access.role,
            access.public,
        )),
    ))
}

#[utoipa::path(post,
    path = "/api/v1/dashboard/{owner}/{name}/add",
    operation_id = "dashboard_add",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "dashboard owner user name"),
        ("name" = String, Path, description = "dashboard name"),
    ),
    request_body = DashboardConfig,
    responses(
         (status = 201, description = "dashboard added"),
         (status = 400, description = "invalid dashboard name"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "cannot add dashboard to another user"),
         (status = 409, description = "dashboard already exists"),
         (status = 413, description = "dashboard config too large"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn add<P: ServerPlatform>(
    username: UserName,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, name)): Path<(String, String)>,
    Json(request): Json<DashboardConfig>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    if username.0 != owner {
        return Err(permission_denied("cannot add dashboard to another user"));
    }

    add_dashboard(&cluster, &server_db, owner, name, request.config).await
}

#[utoipa::path(put,
    path = "/api/v1/dashboard/{owner}/{name}/save",
    operation_id = "dashboard_save",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "dashboard owner user name"),
        ("name" = String, Path, description = "dashboard name"),
    ),
    request_body = DashboardConfig,
    responses(
         (status = 201, description = "dashboard saved"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "write rights required"),
         (status = 404, description = "dashboard not found"),
         (status = 413, description = "dashboard config too large"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn save<P: ServerPlatform>(
    user: UserId,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, name)): Path<(String, String)>,
    Json(request): Json<DashboardConfig>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    // Users without access learn nothing about the dashboard (404) first.
    let access = server_db.user_dashboard(user.0, &owner, &name).await?;
    validate_config(&request.config)?;

    if access.role == DbUserRole::Read {
        return Err(permission_denied("write rights required"));
    }

    save_dashboard(&cluster, owner, name, request.config).await
}

#[utoipa::path(post,
    path = "/api/v1/dashboard/{owner}/{name}/rename",
    operation_id = "dashboard_rename",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "dashboard owner user name"),
        ("name" = String, Path, description = "dashboard name"),
        DashboardRenameParam,
    ),
    responses(
         (status = 201, description = "dashboard renamed"),
         (status = 400, description = "invalid new dashboard name"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "owner only"),
         (status = 404, description = "dashboard not found"),
         (status = 409, description = "target dashboard already exists"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn rename<P: ServerPlatform>(
    user: UserId,
    username: UserName,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, name)): Path<(String, String)>,
    request: Query<DashboardRenameParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let _ = server_db.user_dashboard(user.0, &owner, &name).await?;

    if username.0 != owner {
        return Err(permission_denied("owner only"));
    }

    rename_dashboard(&cluster, &server_db, owner, name, request.new_name.clone()).await
}

#[utoipa::path(delete,
    path = "/api/v1/dashboard/{owner}/{name}/remove",
    operation_id = "dashboard_remove",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "dashboard owner user name"),
        ("name" = String, Path, description = "dashboard name"),
    ),
    responses(
         (status = 204, description = "dashboard removed"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "owner only"),
         (status = 404, description = "dashboard not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn remove<P: ServerPlatform>(
    user: UserId,
    username: UserName,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, name)): Path<(String, String)>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let _ = server_db.user_dashboard(user.0, &owner, &name).await?;

    if username.0 != owner {
        return Err(permission_denied("owner only"));
    }

    remove_dashboard(&cluster, owner, name).await
}

#[utoipa::path(put,
    path = "/api/v1/dashboard/{owner}/{name}/public",
    operation_id = "dashboard_public",
    tag = "agdb",
    security(("Token" = [])),
    params(
        ("owner" = String, Path, description = "dashboard owner user name"),
        ("name" = String, Path, description = "dashboard name"),
        DashboardPublicParam,
    ),
    responses(
         (status = 201, description = "dashboard made public / private"),
         (status = 401, description = "unauthorized"),
         (status = 403, description = "owner only"),
         (status = 404, description = "dashboard not found"),
         (status = 520, description = "unknown outcome, the request may or may not have been executed"),
         (status = 521, description = "result lost, the request was committed but its result is lost on this node"),
    )
)]
pub(crate) async fn public<P: ServerPlatform>(
    user: UserId,
    username: UserName,
    State(cluster): State<Cluster<P>>,
    State(server_db): State<ServerDb<P>>,
    Path((owner, name)): Path<(String, String)>,
    request: Query<DashboardPublicParam>,
) -> ServerResponse<(StatusCode, CommitIndexHeader)> {
    let _ = server_db.user_dashboard(user.0, &owner, &name).await?;

    if username.0 != owner {
        return Err(permission_denied("owner only"));
    }

    set_dashboard_public(&cluster, owner, name, request.public).await
}

#[cfg(test)]
mod tests {
    use super::*;

    mod validate_name {
        use super::*;

        #[test]
        fn validate_name_simple_names_should_be_accepted() {
            assert!(validate_name("ops").is_ok());
            assert!(validate_name("list").is_ok());
            assert!(validate_name("sales-2026_q1.v2").is_ok());
        }

        #[test]
        fn validate_name_invalid_names_should_be_rejected() {
            assert!(validate_name("").is_err());
            assert!(validate_name("has space").is_err());
            assert!(validate_name("a/b").is_err());
            assert!(validate_name(".").is_err());
            assert!(validate_name("..").is_err());
            assert!(validate_name(".hidden").is_err());
        }

        #[test]
        fn validate_name_too_long_should_be_rejected() {
            assert!(validate_name(&"x".repeat(MAX_DASHBOARD_NAME + 1)).is_err());
            assert!(validate_name(&"x".repeat(MAX_DASHBOARD_NAME)).is_ok());
        }
    }

    mod validate_config {
        use super::*;

        #[test]
        fn validate_config_within_limit_should_be_accepted() {
            assert!(validate_config("{}").is_ok());
        }

        #[test]
        fn validate_config_too_large_should_be_rejected() {
            assert!(validate_config(&"x".repeat(MAX_DASHBOARD_CONFIG + 1)).is_err());
        }
    }

    mod add_dashboard {
        use super::*;
        use crate::error_code::ErrorCode;
        use crate::server_db::fail_query_after;
        use crate::server_state::test_state;

        #[tokio::test]
        async fn add_dashboard_with_a_failing_catalog_should_report_the_storage_error() {
            // GIVEN
            let state = test_state().await;

            // WHEN
            let (result, failed) = fail_query_after(
                0,
                add_dashboard(
                    &state.cluster,
                    &state.server_db,
                    "admin".into(),
                    "ops".into(),
                    "{}".into(),
                ),
            )
            .await;

            // THEN
            assert!(failed);
            assert_eq!(
                result.unwrap_err().status,
                StatusCode::from(ErrorCode::StorageError)
            );
        }

        #[tokio::test]
        async fn add_dashboard_should_add_a_valid_new_dashboard_only() {
            // GIVEN
            let state = test_state().await;
            let add = |name: &str, config: String| {
                add_dashboard(
                    &state.cluster,
                    &state.server_db,
                    "admin".into(),
                    name.into(),
                    config,
                )
            };

            // WHEN
            let added = add("ops", "{}".into()).await;
            let taken = add("ops", "{}".into()).await;
            let invalid = add("a/b", "{}".into()).await;
            let too_large = add("big", "x".repeat(MAX_DASHBOARD_CONFIG + 1)).await;

            // THEN
            assert_eq!(added.unwrap().0, StatusCode::CREATED);
            assert_eq!(taken.unwrap_err().status, dashboard_exists("ops").status);
            assert_eq!(invalid.unwrap_err().status, StatusCode::BAD_REQUEST);
            assert_eq!(too_large.unwrap_err().status, StatusCode::PAYLOAD_TOO_LARGE);
        }
    }

    mod rename_dashboard {
        use super::*;
        use crate::error_code::ErrorCode;
        use crate::server_db::fail_query_after;
        use crate::server_state::test_state;

        #[tokio::test]
        async fn rename_dashboard_with_a_failing_catalog_should_report_the_storage_error() {
            // GIVEN
            let state = test_state().await;

            // WHEN
            let (result, failed) = fail_query_after(
                0,
                rename_dashboard(
                    &state.cluster,
                    &state.server_db,
                    "admin".into(),
                    "ops".into(),
                    "ops2".into(),
                ),
            )
            .await;

            // THEN
            assert!(failed);
            assert_eq!(
                result.unwrap_err().status,
                StatusCode::from(ErrorCode::StorageError)
            );
        }

        #[tokio::test]
        async fn rename_dashboard_should_rename_to_a_valid_free_name_only() {
            // GIVEN
            let state = test_state().await;
            for name in ["ops", "dev"] {
                add_dashboard(
                    &state.cluster,
                    &state.server_db,
                    "admin".into(),
                    name.into(),
                    "{}".into(),
                )
                .await
                .unwrap();
            }
            let rename = |new_name: &str| {
                rename_dashboard(
                    &state.cluster,
                    &state.server_db,
                    "admin".into(),
                    "ops".into(),
                    new_name.into(),
                )
            };

            // WHEN
            let taken = rename("dev").await;
            let invalid = rename("a/b").await;
            let renamed = rename("ops2").await;

            // THEN
            assert_eq!(taken.unwrap_err().status, dashboard_exists("dev").status);
            assert_eq!(invalid.unwrap_err().status, StatusCode::BAD_REQUEST);
            assert_eq!(renamed.unwrap().0, StatusCode::CREATED);
        }
    }
}
