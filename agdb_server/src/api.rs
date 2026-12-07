//! OpenAPI contract for the agdb HTTP server.
//!
//! This module derives the server schema used by the public `/api/v1` routes,
//! including auth, database management, and query execution endpoints.

use crate::routes;
use utoipa::Modify;
use utoipa::OpenApi;
use utoipa::openapi::security::Http;
use utoipa::openapi::security::HttpAuthScheme;
use utoipa::openapi::security::SecurityScheme;

#[derive(OpenApi)]
#[openapi(
    servers(
        (url = "http://localhost:3000", description = "Local server"),
    ),
    paths(
        routes::status,
        routes::admin::dashboard::list,
        routes::admin::dashboard::get,
        routes::admin::dashboard::add,
        routes::admin::dashboard::save,
        routes::admin::dashboard::rename,
        routes::admin::dashboard::remove,
        routes::admin::dashboard::public,
        routes::admin::dashboard::user::add,
        routes::admin::dashboard::user::list,
        routes::admin::dashboard::user::remove,
        routes::admin::db::add,
        routes::admin::db::audit,
        routes::admin::db::audit_trim,
        routes::admin::db::backup,
        routes::admin::db::clear,
        routes::admin::db::convert,
        routes::admin::db::copy,
        routes::admin::db::delete,
        routes::admin::db::exec,
        routes::admin::db::exec_mut,
        routes::admin::db::list,
        routes::admin::db::optimize,
        routes::admin::db::rename,
        routes::admin::db::remove,
        routes::admin::db::restore,
        routes::admin::db::rollback,
        routes::admin::db::user::add,
        routes::admin::db::user::list,
        routes::admin::db::user::remove,
        routes::admin::user::change_password,
        routes::admin::user::add,
        routes::admin::user::list,
        routes::admin::user::logout,
        routes::admin::user::logout_all,
        routes::admin::user::delete,
        routes::admin::set_log_level,
        routes::admin::backup,
        routes::admin::optimize,
        routes::admin::shutdown,
        routes::admin::status,
        routes::user::login,
        routes::user::logout,
        routes::user::change_password,
        routes::user::status,
        routes::user::home_dashboard,
        routes::user::home_dashboard_set,
        routes::user::home_dashboard_clear,
        routes::dashboard::list,
        routes::dashboard::get,
        routes::dashboard::add,
        routes::dashboard::save,
        routes::dashboard::rename,
        routes::dashboard::remove,
        routes::dashboard::public,
        routes::dashboard::user::add,
        routes::dashboard::user::list,
        routes::dashboard::user::remove,
        routes::db::add,
        routes::db::audit,
        routes::db::audit_trim,
        routes::db::backup,
        routes::db::clear,
        routes::db::convert,
        routes::db::copy,
        routes::db::delete,
        routes::db::exec,
        routes::db::exec_mut,
        routes::db::list,
        routes::db::optimize,
        routes::db::remove,
        routes::db::rename,
        routes::db::restore,
        routes::db::rollback,
        routes::db::user::add,
        routes::db::user::list,
        routes::db::user::remove,
        routes::cluster::login,
        routes::cluster::logout,
        routes::cluster::status,
        routes::cluster::admin_logout,
        routes::cluster::admin_logout_all,
    ),
    components(schemas(
        routes::dashboard::DashboardPublicParam,
        routes::dashboard::DashboardRenameParam,
        routes::db::AuditTrimParam,
        routes::db::DbTypeParam,
        routes::admin::db::ServerDatabaseAdminRename,
        routes::db::ServerDatabaseRename,
        routes::db::ServerDatabaseResource,
        routes::db::user::DbUserRoleParam,
        routes::admin::SetLogLevelRequest,
        routes::user::LogoutQuery,
        routes::user::HomeDashboardParam,
        agdb_api::AdminBackup,
        agdb_api::AdminOptimize,
        agdb_api::AdminStatus,
        agdb_api::Dashboard,
        agdb_api::DashboardConfig,
        agdb_api::DashboardName,
        agdb_api::DashboardSummary,
        agdb_api::DbAudit,
        agdb_api::DbKind,
        agdb_api::DbUser,
        agdb_api::DbUserRole,
        agdb_api::DbResource,
        agdb_api::ChangePassword,
        agdb_api::ClusterStatus,
        agdb_api::Queries,
        agdb_api::QueriesResults,
        agdb_api::QueryAudit,
        agdb_api::ServerDatabase,
        agdb_api::StorageOptimized,
        agdb_api::UserCredentials,
        agdb_api::UserLogin,
        agdb_api::UserSession,
        agdb_api::UserStatus,
        agdb::QueryResult,
        agdb::DbElement,
        agdb::DbId,
        agdb::DbKeyValue,
        agdb::DbKeyOrder,
        agdb::DbValue,
        agdb::DbF64,
        agdb::QueryType,
        agdb::Amend,
        agdb::InsertAliasesQuery,
        agdb::InsertEdgesQuery,
        agdb::InsertIndexQuery,
        agdb::InsertNodesQuery,
        agdb::InsertValuesQuery,
        agdb::Comparison,
        agdb::CountComparison,
        agdb::KeyValueComparison,
        agdb::QueryCondition,
        agdb::QueryConditionData,
        agdb::QueryConditionLogic,
        agdb::QueryConditionModifier,
        agdb::QueryId,
        agdb::QueryIds,
        agdb::QueryResult,
        agdb::QueryValues,
        agdb::RemoveAliasesQuery,
        agdb::RemoveIndexQuery,
        agdb::RemoveQuery,
        agdb::RemoveValuesQuery,
        agdb::SearchQuery,
        agdb::SearchQueryAlgorithm,
        agdb::SelectAliasesQuery,
        agdb::SelectAllAliasesQuery,
        agdb::SelectAllEdgeCountQuery,
        agdb::SelectEdgeCountQuery,
        agdb::SelectIndexesQuery,
        agdb::SelectKeyCountQuery,
        agdb::SelectKeysQuery,
        agdb::SelectNodeCountQuery,
        agdb::SelectValuesQuery,
    )),
    modifiers(&BearerToken),
)]
pub(crate) struct Api;

pub(crate) struct BearerToken;

impl Modify for BearerToken {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "Token",
                SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::Fs;
    use agplatform::Platform;

    mod bearer_token {
        use super::*;

        mod modify {
            use super::*;

            #[test]
            fn modify_without_components_should_leave_the_schema_unchanged() {
                let mut schema = utoipa::openapi::OpenApiBuilder::new().build();
                assert!(schema.components.is_none());
                BearerToken.modify(&mut schema);
                assert!(schema.components.is_none());
            }
        }
    }

    mod api {
        use super::*;

        #[test]
        fn api_openapi_should_write_the_schema() {
            let schema = Api::openapi().to_pretty_json().unwrap();
            agplatform::platform()
                .fs()
                .write("openapi.json", schema)
                .unwrap();
        }
    }
}
