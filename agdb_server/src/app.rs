use crate::api::Api;
use crate::cluster::Cluster;
use crate::config::Config;
use crate::db_files::DbFiles;
use crate::forward;
use crate::logger;
use crate::routes;
use crate::server_db::ServerDb;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use crate::server_state::ServerState;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::Method;
use axum::middleware;
use axum::routing;
use std::sync::Arc;
use tokio::sync::broadcast::Sender;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeDir;
use utoipa::OpenApi;
use utoipa_rapidoc::RapiDoc;

pub(crate) fn app<P: ServerPlatform>(
    cluster: Cluster<P>,
    config: Config,
    db_files: DbFiles<P>,
    server_db: ServerDb<P>,
    shutdown_sender: Sender<()>,
    platform: Arc<P>,
) -> ServerResult<Router> {
    #[cfg(feature = "studio")]
    routes::studio::init(&config)?;

    router(
        cluster,
        config,
        db_files,
        server_db,
        shutdown_sender,
        platform,
    )
}

pub(crate) fn router<P: ServerPlatform>(
    cluster: Cluster<P>,
    config: Config,
    db_files: DbFiles<P>,
    server_db: ServerDb<P>,
    shutdown_sender: Sender<()>,
    platform: Arc<P>,
) -> ServerResult<Router> {
    let server_url = config.server_url();
    let basepath = config.basepath.clone();
    let static_roots = config.static_roots.clone();
    let request_body_limit = config.request_body_limit;

    let state = ServerState {
        cluster,
        config,
        db_files,
        server_db,
        shutdown_sender,
        platform,
    };

    let api_v1 = Router::new()
        .route("/admin/backup", routing::post(routes::admin::backup::<P>))
        .route(
            "/admin/optimize",
            routing::post(routes::admin::optimize::<P>),
        )
        .route("/admin/shutdown", routing::post(routes::admin::shutdown))
        .route("/admin/status", routing::get(routes::admin::status::<P>))
        .route(
            "/admin/set_log_level",
            routing::post(routes::admin::set_log_level),
        )
        .route("/admin/user/list", routing::get(routes::admin::user::list))
        .route(
            "/admin/user/logout_all",
            routing::post(routes::admin::user::logout_all),
        )
        .route(
            "/admin/user/{username}/logout",
            routing::post(routes::admin::user::logout),
        )
        .route(
            "/admin/user/{username}/add",
            routing::post(routes::admin::user::add::<P>),
        )
        .route(
            "/admin/user/{username}/change_password",
            routing::put(routes::admin::user::change_password::<P>),
        )
        .route(
            "/admin/user/{username}/delete",
            routing::delete(routes::admin::user::delete::<P>),
        )
        .route("/admin/db/list", routing::get(routes::admin::db::list::<P>))
        .route(
            "/admin/db/{owner}/{db}/add",
            routing::post(routes::admin::db::add::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/audit",
            routing::get(routes::admin::db::audit::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/audit/trim",
            routing::post(routes::admin::db::audit_trim::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/backup",
            routing::post(routes::admin::db::backup::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/clear",
            routing::post(routes::admin::db::clear::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/convert",
            routing::post(routes::admin::db::convert::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/copy",
            routing::post(routes::admin::db::copy::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/delete",
            routing::delete(routes::admin::db::delete::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/exec",
            routing::post(routes::admin::db::exec::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/exec_mut",
            routing::post(routes::admin::db::exec_mut::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/optimize",
            routing::post(routes::admin::db::optimize::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/remove",
            routing::delete(routes::admin::db::remove::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/rename",
            routing::post(routes::admin::db::rename::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/restore",
            routing::post(routes::admin::db::restore::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/rollback",
            routing::post(routes::admin::db::rollback::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/user/list",
            routing::get(routes::admin::db::user::list),
        )
        .route(
            "/admin/db/{owner}/{db}/user/{username}/add",
            routing::put(routes::admin::db::user::add::<P>),
        )
        .route(
            "/admin/db/{owner}/{db}/user/{username}/remove",
            routing::delete(routes::admin::db::user::remove::<P>),
        )
        .route(
            "/admin/dashboard/list",
            routing::get(routes::admin::dashboard::list),
        )
        .route(
            "/admin/dashboard/{owner}/{name}",
            routing::get(routes::admin::dashboard::get),
        )
        .route(
            "/admin/dashboard/{owner}/{name}/add",
            routing::post(routes::admin::dashboard::add::<P>),
        )
        .route(
            "/admin/dashboard/{owner}/{name}/public",
            routing::put(routes::admin::dashboard::public::<P>),
        )
        .route(
            "/admin/dashboard/{owner}/{name}/remove",
            routing::delete(routes::admin::dashboard::remove::<P>),
        )
        .route(
            "/admin/dashboard/{owner}/{name}/rename",
            routing::post(routes::admin::dashboard::rename::<P>),
        )
        .route(
            "/admin/dashboard/{owner}/{name}/save",
            routing::put(routes::admin::dashboard::save::<P>),
        )
        .route(
            "/admin/dashboard/{owner}/{name}/user/list",
            routing::get(routes::admin::dashboard::user::list),
        )
        .route(
            "/admin/dashboard/{owner}/{name}/user/{username}/add",
            routing::put(routes::admin::dashboard::user::add::<P>),
        )
        .route(
            "/admin/dashboard/{owner}/{name}/user/{username}/remove",
            routing::delete(routes::admin::dashboard::user::remove::<P>),
        )
        .route("/dashboard/list", routing::get(routes::dashboard::list))
        .route(
            "/dashboard/{owner}/{name}",
            routing::get(routes::dashboard::get),
        )
        .route(
            "/dashboard/{owner}/{name}/add",
            routing::post(routes::dashboard::add::<P>),
        )
        .route(
            "/dashboard/{owner}/{name}/save",
            routing::put(routes::dashboard::save::<P>),
        )
        .route(
            "/dashboard/{owner}/{name}/rename",
            routing::post(routes::dashboard::rename::<P>),
        )
        .route(
            "/dashboard/{owner}/{name}/public",
            routing::put(routes::dashboard::public::<P>),
        )
        .route(
            "/dashboard/{owner}/{name}/remove",
            routing::delete(routes::dashboard::remove::<P>),
        )
        .route(
            "/dashboard/{owner}/{name}/user/list",
            routing::get(routes::dashboard::user::list),
        )
        .route(
            "/dashboard/{owner}/{name}/user/{username}/add",
            routing::put(routes::dashboard::user::add::<P>),
        )
        .route(
            "/dashboard/{owner}/{name}/user/{username}/remove",
            routing::delete(routes::dashboard::user::remove::<P>),
        )
        .route("/db/list", routing::get(routes::db::list::<P>))
        .route("/db/{owner}/{db}/add", routing::post(routes::db::add::<P>))
        .route(
            "/db/{owner}/{db}/audit",
            routing::get(routes::db::audit::<P>),
        )
        .route(
            "/db/{owner}/{db}/audit/trim",
            routing::post(routes::db::audit_trim::<P>),
        )
        .route(
            "/db/{owner}/{db}/backup",
            routing::post(routes::db::backup::<P>),
        )
        .route(
            "/db/{owner}/{db}/clear",
            routing::post(routes::db::clear::<P>),
        )
        .route(
            "/db/{owner}/{db}/convert",
            routing::post(routes::db::convert::<P>),
        )
        .route(
            "/db/{owner}/{db}/copy",
            routing::post(routes::db::copy::<P>),
        )
        .route(
            "/db/{owner}/{db}/delete",
            routing::delete(routes::db::delete::<P>),
        )
        .route(
            "/db/{owner}/{db}/exec",
            routing::post(routes::db::exec::<P>),
        )
        .route(
            "/db/{owner}/{db}/exec_mut",
            routing::post(routes::db::exec_mut::<P>),
        )
        .route(
            "/db/{owner}/{db}/optimize",
            routing::post(routes::db::optimize::<P>),
        )
        .route(
            "/db/{owner}/{db}/remove",
            routing::delete(routes::db::remove::<P>),
        )
        .route(
            "/db/{owner}/{db}/rename",
            routing::post(routes::db::rename::<P>),
        )
        .route(
            "/db/{owner}/{db}/restore",
            routing::post(routes::db::restore::<P>),
        )
        .route(
            "/db/{owner}/{db}/rollback",
            routing::post(routes::db::rollback::<P>),
        )
        .route(
            "/db/{owner}/{db}/user/list",
            routing::get(routes::db::user::list),
        )
        .route(
            "/db/{owner}/{db}/user/{username}/add",
            routing::put(routes::db::user::add::<P>),
        )
        .route(
            "/db/{owner}/{db}/user/{username}/remove",
            routing::delete(routes::db::user::remove::<P>),
        )
        .route("/cluster", routing::post(routes::cluster::cluster::<P>))
        .route(
            "/cluster/snapshot/{id}",
            routing::get(routes::cluster::snapshot::<P>),
        )
        .route(
            "/cluster/user/login",
            routing::post(routes::cluster::login::<P>),
        )
        .route(
            "/cluster/user/logout",
            routing::post(routes::cluster::logout::<P>),
        )
        .route(
            "/cluster/admin/user/{username}/logout",
            routing::post(routes::cluster::admin_logout::<P>),
        )
        .route(
            "/cluster/admin/user/logout_all",
            routing::post(routes::cluster::admin_logout_all::<P>),
        )
        .route(
            "/cluster/status",
            routing::get(routes::cluster::status::<P>),
        )
        .route("/user/login", routing::post(routes::user::login))
        .route("/user/logout", routing::post(routes::user::logout))
        .route(
            "/user/change_password",
            routing::put(routes::user::change_password::<P>),
        )
        .route("/user/status", routing::get(routes::user::status))
        .route(
            "/user/home_dashboard",
            routing::get(routes::user::home_dashboard)
                .put(routes::user::home_dashboard_set::<P>)
                .delete(routes::user::home_dashboard_clear::<P>),
        );

    let cors = CorsLayer::new()
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
        .allow_headers(tower_http::cors::Any)
        .allow_origin(tower_http::cors::Any);

    #[cfg(feature = "studio")]
    let router = axum_extra::routing::RouterExt::route_with_tsr(
        Router::new(),
        "/studio/",
        routing::get(routes::studio::studio_root),
    )
    .route("/studio/{*file}", routing::get(routes::studio::studio));

    #[cfg(not(feature = "studio"))]
    let router = Router::new();

    let router = if !static_roots.is_empty() {
        let mut new_router = router;

        for root in static_roots {
            let (path, dir) = root.split_once(':').ok_or(format!(
                "Invalid static root '{root}', must be '<path>:<dir>'"
            ))?;

            new_router = new_router.nest_service(path, ServeDir::new(dir));
        }

        new_router
    } else {
        router
    };

    let router = router
        .nest("/api/v1", api_v1)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            forward::forward_to_leader::<P>,
        ))
        .layer(DefaultBodyLimit::max(request_body_limit as usize))
        .with_state(state.clone());

    let mut openapi = Api::openapi();
    openapi.servers = Some(vec![utoipa::openapi::Server::new(server_url)]);

    Ok(if !basepath.is_empty() {
        Router::new().nest(&basepath, router)
    } else {
        router
    }
    .merge(
        RapiDoc::with_openapi(format!("{basepath}/api/v1/openapi.json"), openapi)
            .path(format!("{basepath}/api/v1")),
    )
    // Node health check: outside the forward layer so it is always answered
    // locally without touching any lock or database.
    .route(
        &format!("{basepath}/api/v1/status"),
        routing::get(routes::status),
    )
    .layer(middleware::from_fn_with_state(
        state.clone(),
        logger::logger::<P>,
    ))
    .layer(cors))
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "studio")]
    mod app {
        use super::super::*;

        #[tokio::test]
        async fn app_with_studio_already_initialized_should_report_the_startup_error() {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let build = || {
                app(
                    state.cluster.clone(),
                    state.config.clone(),
                    state.db_files.clone(),
                    state.server_db.clone(),
                    state.shutdown_sender.clone(),
                    state.platform.clone(),
                )
            };
            let _ = build().unwrap();

            // WHEN
            let error = build().unwrap_err();

            // THEN
            assert_eq!(error.description, "STUDIO_FILES already initialized");
            assert_eq!(error.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        }
    }

    mod router {
        use super::super::*;
        use crate::action::tests::cluster_action::exec::setup_actions;
        use crate::error_code::ErrorCode;
        use crate::server_db::fail_query_after;
        use crate::utilities::without_blocking_workers;
        use axum::body::Body;
        use axum::http::Request;
        use axum::http::StatusCode;
        use tower::ServiceExt as _;

        type TestState = crate::server_state::ServerState<agplatform::test_platform::TestPlatform>;

        fn test_router(state: &TestState) -> Router {
            router(
                state.cluster.clone(),
                state.config.clone(),
                state.db_files.clone(),
                state.server_db.clone(),
                state.shutdown_sender.clone(),
                state.platform.clone(),
            )
            .unwrap()
        }

        async fn admin_router(state: &TestState) -> Router {
            let admin = state.server_db.user_id(&state.config.admin).await.unwrap();
            state
                .server_db
                .save_token(admin, "admin-token", "agent".into(), "admin-session".into())
                .await
                .unwrap();
            test_router(state)
        }

        #[tokio::test]
        async fn router_should_return_the_commit_index_for_admin_and_owner_database_operations() {
            for (prefix, token) in [("", "t"), ("/admin", "admin-token")] {
                // GIVEN
                let state = crate::server_state::test_state().await;
                for action in setup_actions() {
                    let name = action.name();
                    state.cluster.exec(action).await.expect(name);
                }
                let app = admin_router(&state).await;
                let mut last_index = state.cluster.status().applied;

                for (method, name, suffix, expected) in [
                    ("POST", "other", "add?db_type=memory", StatusCode::CREATED),
                    ("POST", "mydb", "exec_mut", StatusCode::OK),
                    ("POST", "mydb", "audit/trim?keep_days=1", StatusCode::OK),
                    ("POST", "mydb", "backup", StatusCode::CREATED),
                    ("POST", "mydb", "clear?resource=audit", StatusCode::OK),
                    ("POST", "mydb", "convert?db_type=file", StatusCode::CREATED),
                    (
                        "POST",
                        "mydb",
                        "copy?new_db=copied&new_owner=alice",
                        StatusCode::CREATED,
                    ),
                    (
                        "POST",
                        "mydb",
                        "copy?new_db=copied&new_owner=alice",
                        crate::error_code::ErrorCode::DbExists.into(),
                    ),
                    ("POST", "mydb", "optimize", StatusCode::OK),
                    ("POST", "mydb", "restore", StatusCode::CREATED),
                    ("POST", "mydb", "rollback", StatusCode::CREATED),
                    (
                        "PUT",
                        "mydb",
                        "user/carol/add?db_role=write",
                        StatusCode::CREATED,
                    ),
                    ("DELETE", "mydb", "user/bob/remove", StatusCode::NO_CONTENT),
                    (
                        "POST",
                        "copied",
                        "rename?new_db=renamed&new_owner=alice",
                        StatusCode::CREATED,
                    ),
                    ("DELETE", "renamed", "remove", StatusCode::NO_CONTENT),
                    ("DELETE", "mydb", "delete", StatusCode::NO_CONTENT),
                ] {
                    // WHEN
                    let uri = format!("/api/v1{prefix}/db/alice/{name}/{suffix}");
                    let body = if suffix == "exec_mut" {
                        Body::from(
                            serde_json::to_vec(&[agdb::QueryType::from(
                                agdb::QueryBuilder::insert().nodes().count(1).query(),
                            )])
                            .unwrap(),
                        )
                    } else {
                        Body::empty()
                    };
                    let response = app
                        .clone()
                        .oneshot(
                            Request::builder()
                                .method(method)
                                .uri(&uri)
                                .header("authorization", format!("Bearer {token}"))
                                .header("content-type", "application/json")
                                .body(body)
                                .unwrap(),
                        )
                        .await
                        .unwrap();

                    // THEN
                    assert_eq!(response.status(), expected, "{method} {uri}");
                    if expected.is_success() {
                        let index: u64 = response.headers()["commit-index"]
                            .to_str()
                            .unwrap()
                            .parse()
                            .unwrap();
                        assert!(
                            index > last_index,
                            "{method} {uri}: {index} after {last_index}"
                        );
                        last_index = index;
                    } else {
                        assert!(!response.headers().contains_key("commit-index"));
                    }
                }
            }
        }

        #[tokio::test]
        async fn router_for_a_database_reader_should_reject_operations_requiring_write_access() {
            // GIVEN
            let state = crate::action::tests::cluster_action::exec::prepared().await;
            let reader = state.server_db.user_id("bob").await.unwrap();
            state
                .server_db
                .save_token(
                    reader,
                    "reader-token",
                    "agent".into(),
                    "reader-session".into(),
                )
                .await
                .unwrap();
            let app = test_router(&state);

            let queries = serde_json::to_string(&agdb_api::Queries(vec![
                agdb::QueryBuilder::insert().nodes().count(1).query().into(),
            ]))
            .unwrap();
            for (method, operation, body) in [
                ("POST", "backup", ""),
                ("POST", "restore", ""),
                ("POST", "rollback", ""),
                ("POST", "clear?resource=audit", ""),
                ("POST", "optimize", ""),
                ("POST", "add?db_type=memory", ""),
                ("POST", "audit/trim?keep_days=1", ""),
                ("POST", "convert?db_type=file", ""),
                ("POST", "exec_mut", &queries),
                ("POST", "rename?new_db=other", ""),
                ("DELETE", "delete", ""),
                ("DELETE", "remove", ""),
            ] {
                // WHEN
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(format!("/api/v1/db/alice/mydb/{operation}"))
                            .header("authorization", "Bearer reader-token")
                            .header("content-type", "application/json")
                            .body(Body::from(body.to_owned()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();

                // THEN
                assert_eq!(response.status(), StatusCode::FORBIDDEN, "{operation}");
            }
        }

        #[tokio::test]
        async fn router_should_handle_existing_targets_and_noop_database_changes_without_replicating()
         {
            // GIVEN
            let state = crate::action::tests::cluster_action::exec::prepared().await;
            state
                .server_db
                .insert_db(
                    state.server_db.user_id("alice").await.unwrap(),
                    crate::server_db::Database {
                        owner: "alice".into(),
                        db: "existing".into(),
                        db_type: agdb_api::DbKind::Memory,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            let app = admin_router(&state).await;
            let applied = state.cluster.status().applied;
            let exists = StatusCode::from(crate::error_code::ErrorCode::DbExists);

            for (prefix, token) in [("", "t"), ("/admin", "admin-token")] {
                for (operation, expected) in [
                    ("add?db_type=memory", exists),
                    ("rename?new_db=existing&new_owner=alice", exists),
                    ("rename?new_db=mydb&new_owner=alice", StatusCode::CREATED),
                    ("convert?db_type=memory", StatusCode::CREATED),
                ] {
                    // WHEN
                    let response = app
                        .clone()
                        .oneshot(
                            Request::post(format!("/api/v1{prefix}/db/alice/mydb/{operation}"))
                                .header("authorization", format!("Bearer {token}"))
                                .body(Body::empty())
                                .unwrap(),
                        )
                        .await
                        .unwrap();

                    // THEN
                    assert_eq!(response.status(), expected, "{prefix}/{operation}");
                    assert_eq!(state.cluster.status().applied, applied);
                }
            }
        }

        #[tokio::test]
        async fn router_for_read_only_batches_at_exec_mut_should_skip_replication_and_report_invalid_queries()
         {
            // GIVEN
            let state = crate::action::tests::cluster_action::exec::prepared().await;
            let app = test_router(&state);

            for (query, expected) in [
                (
                    agdb::QueryBuilder::select().node_count().query().into(),
                    StatusCode::OK,
                ),
                (
                    agdb::QueryBuilder::select().ids("missing").query().into(),
                    StatusCode::from(crate::error_code::ErrorCode::DbError),
                ),
            ] {
                // WHEN
                let response = app
                    .clone()
                    .oneshot(
                        Request::post("/api/v1/db/alice/mydb/exec_mut")
                            .header("authorization", "Bearer t")
                            .header("content-type", "application/json")
                            .body(Body::from(
                                serde_json::to_vec(&agdb_api::Queries(vec![query])).unwrap(),
                            ))
                            .unwrap(),
                    )
                    .await
                    .unwrap();

                // THEN
                assert_eq!(response.status(), expected);
                if expected == StatusCode::OK {
                    assert_eq!(response.headers()["commit-index"], "0");
                }
            }
        }

        #[tokio::test]
        async fn router_should_report_catalog_failures_on_reads_and_allow_retry() {
            // GIVEN
            let state = crate::action::tests::cluster_action::exec::prepared().await;
            let app = admin_router(&state).await;

            for (suffix, token) in [
                ("/admin/db/list", "admin-token"),
                ("/admin/db/alice/mydb/audit", "admin-token"),
                ("/admin/db/alice/mydb/user/list", "admin-token"),
                ("/admin/user/list", "admin-token"),
                ("/admin/dashboard/list", "admin-token"),
                ("/admin/dashboard/alice/dash", "admin-token"),
                ("/admin/dashboard/alice/dash/user/list", "admin-token"),
                ("/db/alice/mydb/user/list", "t"),
                ("/dashboard/list", "t"),
                ("/dashboard/alice/dash/user/list", "t"),
            ] {
                let uri = format!("/api/v1{suffix}");
                let mut statuses = vec![];
                loop {
                    // WHEN
                    let request = Request::get(&uri)
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap();
                    let (response, failed) =
                        fail_query_after(statuses.len(), app.clone().oneshot(request)).await;
                    let status = response.unwrap().status();

                    // THEN
                    if !failed {
                        assert_eq!(status, StatusCode::OK, "{uri}");
                        assert_failed_queries_reported(&statuses, status, &uri);
                        break;
                    }
                    statuses.push(status);
                }
            }
        }

        #[tokio::test]
        async fn router_should_protect_database_and_dashboard_roles() {
            // GIVEN
            let state = crate::action::tests::cluster_action::exec::prepared().await;
            let app = admin_router(&state).await;
            for name in ["bob", "carol"] {
                let id = state.server_db.user_id(name).await.unwrap();
                state
                    .server_db
                    .save_token(id, name, "agent".into(), name.into())
                    .await
                    .unwrap();
            }
            let (dashboard, _) = state.server_db.dashboard("alice", "dash").await.unwrap();
            state
                .server_db
                .set_dashboard_public(dashboard, true)
                .await
                .unwrap();
            let applied = state.cluster.status().applied;

            for (method, path, token, expected) in [
                (
                    "PUT",
                    "/db/alice/mydb/user/alice/add?db_role=write",
                    "t",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "DELETE",
                    "/db/alice/mydb/user/alice/remove",
                    "t",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "PUT",
                    "/admin/db/alice/mydb/user/alice/add?db_role=write",
                    "admin-token",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "DELETE",
                    "/admin/db/alice/mydb/user/alice/remove",
                    "admin-token",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "PUT",
                    "/db/alice/mydb/user/carol/add?db_role=write",
                    "bob",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "DELETE",
                    "/db/alice/mydb/user/carol/remove",
                    "bob",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "PUT",
                    "/admin/dashboard/alice/dash/user/alice/add?db_role=read",
                    "admin-token",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "DELETE",
                    "/admin/dashboard/alice/dash/user/alice/remove",
                    "admin-token",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "DELETE",
                    "/dashboard/alice/dash/user/alice/remove",
                    "t",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "DELETE",
                    "/dashboard/alice/dash/user/carol/remove",
                    "bob",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "GET",
                    "/dashboard/alice/dash/user/list",
                    "carol",
                    StatusCode::FORBIDDEN,
                ),
                (
                    "DELETE",
                    "/dashboard/alice/dash/user/carol/remove",
                    "carol",
                    StatusCode::NO_CONTENT,
                ),
            ] {
                // WHEN
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(format!("/api/v1{path}"))
                            .header("authorization", format!("Bearer {token}"))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();

                // THEN
                assert_eq!(response.status(), expected, "{method} {path}");
                assert_eq!(state.cluster.status().applied, applied);
            }
        }

        #[tokio::test]
        async fn router_should_validate_login_and_password_changes_before_creating_sessions() {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let app = admin_router(&state).await;
            let admin = &state.config.admin;
            let correct = serde_json::json!({ "username": admin, "password": admin }).to_string();
            let wrong = serde_json::json!({ "username": admin, "password": "wrong" }).to_string();
            let short =
                serde_json::json!({ "password": admin, "new_password": "short" }).to_string();
            let change = serde_json::json!({ "password": admin, "new_password": "new-password" })
                .to_string();
            let rejected_change =
                serde_json::json!({ "password": "wrong", "new_password": "new-password" })
                    .to_string();
            let new_login =
                serde_json::json!({ "username": admin, "password": "new-password" }).to_string();
            let password = r#"{"password":"another-password"}"#;
            let short_password = StatusCode::from(crate::error_code::ErrorCode::PasswordTooShort);
            let short_name = StatusCode::from(crate::error_code::ErrorCode::NameTooShort);
            let user_exists = StatusCode::from(crate::error_code::ErrorCode::UserExists);
            let duplicate = format!("/admin/user/{admin}/add");

            for (method, path, request, expected) in [
                (
                    "POST",
                    "/user/login",
                    wrong.as_str(),
                    StatusCode::UNAUTHORIZED,
                ),
                ("POST", "/user/login", correct.as_str(), StatusCode::OK),
                (
                    "POST",
                    "/cluster/user/login",
                    correct.as_str(),
                    StatusCode::OK,
                ),
                ("POST", "/admin/user/a/add", password, short_name),
                (
                    "POST",
                    "/admin/user/another/add",
                    r#"{"password":"short"}"#,
                    short_password,
                ),
                ("POST", duplicate.as_str(), password, user_exists),
                (
                    "PUT",
                    "/user/change_password",
                    rejected_change.as_str(),
                    StatusCode::FORBIDDEN,
                ),
                (
                    "PUT",
                    "/user/change_password",
                    short.as_str(),
                    short_password,
                ),
                (
                    "PUT",
                    "/user/change_password",
                    change.as_str(),
                    StatusCode::CREATED,
                ),
                (
                    "POST",
                    "/user/login",
                    correct.as_str(),
                    StatusCode::UNAUTHORIZED,
                ),
                ("POST", "/user/login", new_login.as_str(), StatusCode::OK),
            ] {
                // WHEN
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(format!("/api/v1{path}"))
                            .header("authorization", "Bearer admin-token")
                            .header("content-type", "application/json")
                            .body(Body::from(request.to_owned()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();

                // THEN
                assert_eq!(response.status(), expected, "{method} {path}");
                if expected == StatusCode::OK {
                    let body = axum::body::to_bytes(response.into_body(), 4096)
                        .await
                        .unwrap();
                    let token: String = serde_json::from_slice(&body).unwrap();
                    assert_eq!(
                        state
                            .server_db
                            .user_name(state.server_db.user_id_from_token(&token).await.unwrap())
                            .await
                            .unwrap(),
                        *admin
                    );
                }
            }
        }

        #[tokio::test]
        async fn router_when_blocking_workers_are_unavailable_should_report_the_failure() {
            // GIVEN
            let state = crate::action::tests::cluster_action::exec::prepared().await;
            let app = admin_router(&state).await;
            let login = serde_json::json!({
                "username": state.config.admin,
                "password": state.config.admin,
            })
            .to_string();
            let password = r#"{"password":"different-password"}"#;

            for (method, path, body, expected) in [
                ("GET", "/admin/status", "", StatusCode::SERVICE_UNAVAILABLE),
                (
                    "POST",
                    "/admin/optimize",
                    "",
                    StatusCode::SERVICE_UNAVAILABLE,
                ),
                (
                    "POST",
                    "/admin/user/another/add",
                    password,
                    StatusCode::SERVICE_UNAVAILABLE,
                ),
                (
                    "PUT",
                    "/admin/user/alice/change_password",
                    password,
                    StatusCode::SERVICE_UNAVAILABLE,
                ),
                (
                    "POST",
                    "/user/login",
                    login.as_str(),
                    StatusCode::SERVICE_UNAVAILABLE,
                ),
            ] {
                let request = Request::builder()
                    .method(method)
                    .uri(format!("/api/v1{path}"))
                    .header("authorization", "Bearer admin-token")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_owned()))
                    .unwrap();

                // WHEN
                let response = without_blocking_workers(app.clone().oneshot(request))
                    .await
                    .unwrap();

                // THEN
                assert_eq!(response.status(), expected, "{method} {path}");
                assert!(!response.headers().contains_key("commit-index"));
            }
            assert!(
                state
                    .server_db
                    .find_user_id("another")
                    .await
                    .unwrap()
                    .is_none()
            );
        }

        #[tokio::test]
        async fn router_for_an_oversized_dashboard_config_should_reject_the_save() {
            // GIVEN
            let state = crate::action::tests::cluster_action::exec::prepared().await;
            let app = admin_router(&state).await;
            let config = "x".repeat(crate::routes::dashboard::MAX_DASHBOARD_CONFIG + 1);
            let body = serde_json::json!({ "config": config }).to_string();

            // WHEN
            let response = app
                .oneshot(
                    Request::put("/api/v1/admin/dashboard/alice/dash/save")
                        .header("authorization", "Bearer admin-token")
                        .header("content-type", "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();

            // THEN
            assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
            assert!(!response.headers().contains_key("commit-index"));
        }

        #[tokio::test]
        async fn router_for_an_unreadable_audit_directory_should_report_the_storage_error() {
            // GIVEN
            let state = crate::action::tests::cluster_action::exec::prepared().await;
            let app = admin_router(&state).await;
            let dir = crate::db_files::db_audit_dir("alice", "mydb", &state.config);
            state.platform.fs.set_io_error(
                agplatform::test_platform::test_fs::FsOp::ReadDir,
                dir,
                std::io::ErrorKind::PermissionDenied,
            );
            let request = || {
                Request::get("/api/v1/admin/db/alice/mydb/audit")
                    .header("authorization", "Bearer admin-token")
                    .body(Body::empty())
                    .unwrap()
            };

            // WHEN
            let failed = app.clone().oneshot(request()).await.unwrap();

            // THEN
            assert_eq!(
                failed.status(),
                StatusCode::from(crate::error_code::ErrorCode::StorageError)
            );
            state.platform.fs.clear_faults();
            assert_eq!(
                app.oneshot(request()).await.unwrap().status(),
                StatusCode::OK
            );
        }

        #[tokio::test]
        async fn router_for_audit_trim_with_a_clock_before_the_epoch_should_keep_the_audit() {
            // GIVEN
            let state = crate::server_state::test_state().await;
            for action in setup_actions() {
                let name = action.name();
                state.cluster.exec(action).await.expect(name);
            }
            let app = admin_router(&state).await;
            let audit = state.db_files.audit("alice", "mydb").await.unwrap();
            assert!(!audit.0.is_empty());
            state
                .platform
                .clock
                .set_now(std::time::UNIX_EPOCH - std::time::Duration::from_secs(1));

            for (prefix, token) in [("", "t"), ("/admin", "admin-token")] {
                // WHEN
                let response = app
                    .clone()
                    .oneshot(
                        Request::post(format!(
                            "/api/v1{prefix}/db/alice/mydb/audit/trim?keep_days=1"
                        ))
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                    )
                    .await
                    .unwrap();

                // THEN
                assert_eq!(response.status(), StatusCode::OK, "{prefix}");
                assert!(response.headers().contains_key("commit-index"));
            }
            assert_eq!(
                state.db_files.audit("alice", "mydb").await.unwrap().0,
                audit.0
            );
        }

        async fn rejects_failed_writes(
            app: &Router,
            method: &str,
            uri: &str,
            token: &str,
            body: &str,
        ) {
            let mut statuses = vec![];
            loop {
                let request = Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_owned()))
                    .unwrap();
                let (response, failed) =
                    fail_query_after(statuses.len(), app.clone().oneshot(request)).await;
                let status = response.unwrap().status();
                if !failed {
                    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{method} {uri}");
                    assert_failed_queries_reported(&statuses, status, &format!("{method} {uri}"));
                    return;
                }
                statuses.push(status);
            }
        }

        fn assert_failed_queries_reported(statuses: &[StatusCode], status: StatusCode, uri: &str) {
            let request = match statuses.split_last() {
                Some((logged, request)) if *logged == status => request,
                _ => statuses,
            };
            assert!(!request.is_empty(), "{uri} should query the catalog");
            assert!(
                request
                    .iter()
                    .all(|status| *status == StatusCode::from(ErrorCode::StorageError)),
                "{uri}: {statuses:?}"
            );
        }

        #[tokio::test]
        async fn router_when_replication_stops_should_reject_writes_and_keep_local_reads_available()
        {
            // GIVEN
            let state = crate::action::tests::cluster_action::exec::prepared().await;
            let app = admin_router(&state).await;
            state.cluster.shutdown().await;
            let queries = serde_json::to_string(&agdb_api::Queries(vec![
                agdb::QueryBuilder::insert().nodes().count(1).query().into(),
            ]))
            .unwrap();

            for (method, suffix, body) in [
                ("POST", "add?db_type=memory", ""),
                ("POST", "audit/trim?keep_days=1", ""),
                ("POST", "backup", ""),
                ("POST", "clear?resource=all", ""),
                ("POST", "convert?db_type=file", ""),
                ("POST", "copy?new_db=copied&new_owner=alice", ""),
                ("DELETE", "delete", ""),
                ("POST", "exec_mut", queries.as_str()),
                ("POST", "optimize", ""),
                ("DELETE", "remove", ""),
                ("POST", "rename?new_db=renamed&new_owner=alice", ""),
                ("POST", "restore", ""),
                ("POST", "rollback", ""),
                ("PUT", "user/carol/add?db_role=write", ""),
                ("DELETE", "user/bob/remove", ""),
            ] {
                let name = if suffix.starts_with("add?") {
                    "new-db"
                } else {
                    "mydb"
                };
                for (prefix, token) in [("", "t"), ("/admin", "admin-token")] {
                    // WHEN
                    let uri = format!("/api/v1{prefix}/db/alice/{name}/{suffix}");
                    rejects_failed_writes(&app, method, &uri, token, body).await;
                }
            }

            for (method, dashboard, suffix, body) in [
                ("POST", "other", "/add", r#"{"config":"{}"}"#),
                ("PUT", "dash", "/save", r#"{"config":"{}"}"#),
                ("POST", "dash", "/rename?new_name=renamed", ""),
                ("DELETE", "dash", "/remove", ""),
                ("PUT", "dash", "/public?public=true", ""),
                ("PUT", "dash", "/user/carol/add?db_role=write", ""),
                ("DELETE", "dash", "/user/bob/remove", ""),
            ] {
                for (prefix, token) in [("", "t"), ("/admin", "admin-token")] {
                    let uri = format!("/api/v1{prefix}/dashboard/alice/{dashboard}{suffix}");
                    rejects_failed_writes(&app, method, &uri, token, body).await;
                }
            }

            for (method, uri, body) in [
                (
                    "PUT",
                    "/api/v1/user/home_dashboard?owner=alice&name=dash",
                    "",
                ),
                ("DELETE", "/api/v1/user/home_dashboard", ""),
            ] {
                rejects_failed_writes(&app, method, uri, "t", body).await;
            }

            let password_change = serde_json::json!({
                "password": state.config.admin,
                "new_password": "different-password",
            })
            .to_string();
            rejects_failed_writes(
                &app,
                "PUT",
                "/api/v1/user/change_password",
                "admin-token",
                &password_change,
            )
            .await;

            for (method, uri) in [
                ("POST", "/api/v1/admin/user/another/add"),
                ("PUT", "/api/v1/admin/user/alice/change_password"),
            ] {
                rejects_failed_writes(
                    &app,
                    method,
                    uri,
                    "admin-token",
                    r#"{"password":"different-password"}"#,
                )
                .await;
            }

            for suffix in ["", "?session=all", "?session=others", "?session=s"] {
                let uri = format!("/api/v1/cluster/user/logout{suffix}");
                rejects_failed_writes(&app, "POST", &uri, "t", "").await;
            }
            for uri in [
                "/api/v1/cluster/admin/user/alice/logout",
                "/api/v1/cluster/admin/user/alice/logout?session=s",
                "/api/v1/cluster/admin/user/logout_all",
            ] {
                rejects_failed_writes(&app, "POST", uri, "admin-token", "").await;
            }
            let login = serde_json::json!({
                "username": state.config.admin,
                "password": state.config.admin,
            })
            .to_string();
            rejects_failed_writes(
                &app,
                "POST",
                "/api/v1/cluster/user/login",
                "admin-token",
                &login,
            )
            .await;

            // WHEN
            let query = serde_json::to_vec(&agdb_api::Queries(vec![
                agdb::QueryBuilder::select().node_count().query().into(),
            ]))
            .unwrap();
            let read = app
                .oneshot(
                    Request::post("/api/v1/db/alice/mydb/exec")
                        .header("authorization", "Bearer t")
                        .header("content-type", "application/json")
                        .body(Body::from(query))
                        .unwrap(),
                )
                .await
                .unwrap();

            // THEN
            assert_eq!(read.status(), StatusCode::OK);
            let response = axum::body::to_bytes(read.into_body(), 4096).await.unwrap();
            let results = serde_json::from_slice::<Vec<agdb::QueryResult>>(&response).unwrap();
            assert_eq!(results[0].result, 1);
        }
    }
}
