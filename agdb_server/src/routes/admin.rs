pub(crate) mod dashboard;
pub(crate) mod db;
pub(crate) mod user;

use crate::cluster::Cluster;
use crate::config::Config;
use crate::logger;
use crate::server_db::ServerDb;
use crate::server_error::ServerResponse;
use crate::server_state::ServerPlatform;
use crate::server_state::ServerState;
use crate::user_id::AdminId;
use crate::utilities::get_size;
#[cfg(target_os = "linux")]
use crate::utilities::process_memory as get_process_memory;
use crate::utilities::unix_secs;
use agdb::DbError;
use agdb::DbImpl;
use agdb::StorageData;
use agdb_api::AdminOptimize;
use agdb_api::AdminStatus;
use agdb_api::LogLevelFilter;
use agdb_api::StorageOptimized;
#[cfg(target_os = "windows")]
use agplatform::Fs;
use agplatform::Platform;
use axum::Json;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use std::path::Path;
use tokio::sync::broadcast::Sender;
use utoipa::IntoParams;
use utoipa::ToSchema;

#[derive(Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct SetLogLevelRequest {
    pub new_level: LogLevelFilter,
}

#[utoipa::path(post,
    path = "/api/v1/admin/shutdown",
    operation_id = "admin_shutdown",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 202, description = "server is shutting down"),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn shutdown(
    _admin_id: AdminId,
    State(shutdown_sender): State<Sender<()>>,
) -> StatusCode {
    match shutdown_sender.send(()) {
        Ok(_) => StatusCode::ACCEPTED,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[utoipa::path(post,
    path = "/api/v1/admin/optimize",
    operation_id = "admin_optimize",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "server db and cluster log of this node optimized", body = AdminOptimize),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn optimize<P: ServerPlatform>(
    _admin_id: AdminId,
    State(server_db): State<ServerDb<P>>,
    State(cluster): State<Cluster<P>>,
) -> ServerResponse<(StatusCode, Json<AdminOptimize>)> {
    let optimized = tokio::task::spawn_blocking(move || -> Result<AdminOptimize, DbError> {
        Ok(AdminOptimize {
            server_db: optimized(&server_db.db)?,
            cluster_log: optimized(cluster.log.database())?,
        })
    })
    .await??;

    Ok((StatusCode::OK, Json(optimized)))
}

fn optimized<S: StorageData>(db: &DbImpl<S>) -> Result<StorageOptimized, DbError> {
    let before = db.size();
    db.optimize_storage()?;
    Ok(StorageOptimized {
        before,
        after: db.size(),
    })
}

#[utoipa::path(get,
    path = "/api/v1/admin/status",
    operation_id = "admin_status",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "server is ready", body = AdminStatus),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn status<P: ServerPlatform>(
    _admin_id: AdminId,
    State(server_db): State<ServerDb<P>>,
    State(config): State<Config>,
    State(state): State<ServerState<P>>,
) -> ServerResponse<(StatusCode, Json<AdminStatus>)> {
    let data_dir = config.data_dir.clone();
    let blocking_platform = state.platform.clone();
    let (memory, size) = tokio::task::spawn_blocking(move || {
        let fs = blocking_platform.fs();
        (get_process_memory(fs), get_size(fs, Path::new(&data_dir)))
    })
    .await?;

    Ok((
        StatusCode::OK,
        Json(AdminStatus {
            dbs: server_db.db_count().await?,
            log_level: logger::current_level(),
            logged_in_users: server_db.users_with_token().await?,
            memory,
            size: size?,
            uptime: unix_secs(state.platform.clock())?.saturating_sub(config.start_time),
            users: server_db.user_count().await?,
        }),
    ))
}

#[utoipa::path(post,
    path = "/api/v1/admin/set_log_level",
    operation_id = "set_log_level",
    tag = "agdb",
    security(("Token" = [])),
    params(
        SetLogLevelRequest
    ),
    responses(
         (status = 200, description = "log level changed"),
         (status = 400, description = "invalid log level"),
         (status = 401, description = "unauthorized"),
    )
)]
pub(crate) async fn set_log_level(
    _admin_id: AdminId,
    request: Query<SetLogLevelRequest>,
) -> StatusCode {
    logger::set_level(request.new_level);
    crate::info!("Log level changed to: {}", request.new_level);
    StatusCode::OK
}

#[cfg(target_os = "windows")]
fn get_process_memory(_fs: &impl Fs) -> u64 {
    use windows_sys::Win32::System::ProcessStatus::K32GetProcessMemoryInfo;
    use windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    let counter_ptr: *mut PROCESS_MEMORY_COUNTERS = &mut counters as *mut _ as *mut _;

    // SAFETY: We call Win32 APIs with a valid pseudo-handle for the current process,
    // a properly initialized struct, and the correct struct size.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), counter_ptr, counters.cb) };

    counters.WorkingSetSize as u64
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn get_process_memory(_fs: &impl Fs) -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error_code::ErrorCode;
    use crate::server_state::test_state;
    use agplatform::Fs;
    use agplatform::test_platform::test_fs::FsOp;

    mod shutdown {
        use super::*;

        #[tokio::test]
        async fn shutdown_should_accept_when_a_receiver_exists() {
            let (shutdown_sender, _shutdown_receiver) = tokio::sync::broadcast::channel::<()>(1);

            let status = shutdown(AdminId(), State(shutdown_sender)).await;

            assert_eq!(status, StatusCode::ACCEPTED);
        }

        #[tokio::test]
        async fn shutdown_without_receivers_should_fail() {
            let shutdown_sender = Sender::<()>::new(1);

            let status = shutdown(AdminId(), State(shutdown_sender)).await;

            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        }
    }

    mod optimize {
        use super::*;

        #[tokio::test]
        async fn optimize_should_report_the_sizes_of_the_server_db_and_the_cluster_log() {
            // GIVEN
            let state = test_state().await;

            // WHEN
            let (status, Json(optimized)) = optimize(
                AdminId(),
                State(state.server_db.clone()),
                State(state.cluster.clone()),
            )
            .await
            .unwrap();

            // THEN
            assert_eq!(status, StatusCode::OK);
            assert_ne!(optimized.server_db.before, 0);
            assert!(optimized.server_db.after <= optimized.server_db.before);
            assert_ne!(optimized.cluster_log.before, 0);
            assert!(optimized.cluster_log.after <= optimized.cluster_log.before);
        }

        #[tokio::test]
        async fn optimize_when_a_rebuild_file_cannot_be_created_should_report_a_storage_error() {
            // GIVEN
            let state = test_state().await;
            let optimize = || {
                super::optimize(
                    AdminId(),
                    State(state.server_db.clone()),
                    State(state.cluster.clone()),
                )
            };

            for name in [crate::server_db::SERVER_DB_FILE, crate::cluster::LOG_FILE] {
                let path = format!("{}/{name}.rebuild", state.config.data_dir);
                state.platform.fs.set_io_error(
                    FsOp::Open,
                    &path,
                    std::io::ErrorKind::PermissionDenied,
                );

                // WHEN
                let error = optimize().await.expect_err(&path);
                state.platform.fs.clear_faults();

                // THEN
                assert!(!error.is_deterministic(), "{path}: {error:?}");
                assert_eq!(optimize().await.unwrap().0, StatusCode::OK);
            }
        }
    }

    mod status {
        use super::*;
        use crate::server_db::fail_query_after;

        async fn admin_status(
            state: &ServerState<agplatform::test_platform::TestPlatform>,
        ) -> ServerResponse<(StatusCode, Json<AdminStatus>)> {
            status(
                AdminId(),
                State(state.server_db.clone()),
                State(state.config.clone()),
                State(state.clone()),
            )
            .await
        }

        #[tokio::test]
        async fn status_should_report_the_server_state() {
            // GIVEN
            let state = test_state().await;
            state
                .platform
                .fs
                .write(format!("{}/file", state.config.data_dir), "12345")
                .unwrap();
            let size = get_size(&state.platform.fs, Path::new(&state.config.data_dir)).unwrap();

            // WHEN
            let (code, Json(status)) = admin_status(&state).await.unwrap();

            // THEN
            assert_eq!(code, StatusCode::OK);
            assert_eq!(status.dbs, 0);
            assert_eq!(status.users, 1);
            assert_eq!(status.size, size);
            assert!(status.size >= 5);
        }

        #[tokio::test]
        async fn status_should_report_the_uptime_by_the_clock() {
            // GIVEN a server started at the epoch
            let state = test_state().await;

            // WHEN its clock moves on
            state
                .platform
                .clock
                .advance(std::time::Duration::from_secs(42));
            let (_, Json(status)) = admin_status(&state).await.unwrap();

            // THEN the uptime follows it
            assert_eq!(status.uptime, 42);
        }

        #[tokio::test]
        async fn status_with_a_clock_moving_backwards_should_never_report_negative_uptime() {
            // GIVEN
            let state = crate::server_state::test_state_with(agdb_api::config_impl::ConfigImpl {
                data_dir: "/data".into(),
                start_time: 42,
                ..crate::config::default_config()
            })
            .await;
            let epoch = std::time::UNIX_EPOCH;
            let second = std::time::Duration::from_secs(1);

            // WHEN
            state.platform.clock.set_now(epoch + second);
            let (_, Json(status)) = admin_status(&state).await.unwrap();

            // THEN
            assert_eq!(status.uptime, 0);

            // WHEN
            state.platform.clock.set_now(epoch - second);
            let result = admin_status(&state).await;

            // THEN
            assert_eq!(
                result.unwrap_err().status,
                StatusCode::INTERNAL_SERVER_ERROR
            );
        }

        #[tokio::test]
        async fn status_with_failing_storage_should_fail() {
            // GIVEN
            let state = test_state().await;
            state
                .platform
                .fs
                .set_io_error(FsOp::Metadata, "", std::io::ErrorKind::Other);

            // WHEN
            let error = admin_status(&state).await.unwrap_err();

            // THEN
            assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
            state.platform.fs.clear_faults();
            assert!(admin_status(&state).await.is_ok());
        }

        #[tokio::test]
        async fn status_with_failed_catalog_queries_should_report_the_storage_error_and_allow_retry()
         {
            // GIVEN
            let state = test_state().await;
            let mut query = 0;

            loop {
                // WHEN
                let (response, failed) = fail_query_after(query, admin_status(&state)).await;

                // THEN
                if !failed {
                    let (_, Json(status)) = response.unwrap();
                    assert_eq!(status.users, 1);
                    assert!(query >= 3);
                    break;
                }
                assert!(!response.unwrap_err().is_deterministic());
                query += 1;
            }
        }
    }
}
