pub(crate) mod dashboard;
pub(crate) mod db;
pub(crate) mod user;

use crate::cluster::Cluster;
use crate::cluster::LOG_FILE as CLUSTER_LOG_FILE;
use crate::cluster::node::role_name;
use crate::cluster::node::vote_text;
use crate::config::Config;
use crate::db_files::DbFiles;
use crate::logger;
use crate::server_db::ServerDb;
use crate::server_error::ServerError;
use crate::server_error::ServerResponse;
use crate::server_state::ServerPlatform;
use crate::server_state::ServerState;
use crate::user_id::AdminId;
use crate::utilities::get_size;
use crate::utilities::now_secs;
#[cfg(target_os = "linux")]
use crate::utilities::process_memory as get_process_memory;
use agdb::DbError;
use agdb::DbImpl;
use agdb::StorageData;
use agdb_api::AdminBackup;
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
    let _ = shutdown_sender.send(());
    StatusCode::ACCEPTED
}

#[utoipa::path(post,
    path = "/api/v1/admin/backup",
    operation_id = "admin_backup",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "databases, server db and cluster log of this node backed up", body = AdminBackup),
         (status = 401, description = "unauthorized"),
         (status = 471, description = "storage error"),
         (status = 503, description = "another backup or a snapshot install is running on this node, or the node is not running"),
    )
)]
pub(crate) async fn backup<P: ServerPlatform>(
    _admin_id: AdminId,
    State(db_files): State<DbFiles<P>>,
    State(cluster): State<Cluster<P>>,
) -> ServerResponse<(StatusCode, Json<AdminBackup>)> {
    let node = db_files
        .node_lock()
        .try_lock_owned()
        .map_err(|_| unavailable("another backup or a snapshot install is running on this node"))?;
    let backup = tokio::spawn(async move {
        let _node = node;
        if !cluster.node.hold_log(true).await {
            return Err(unavailable("the cluster node is unavailable for backup"));
        }
        let runtime = tokio::runtime::Handle::current();
        let log = cluster.log.clone();
        let backup = tokio::task::spawn_blocking(move || {
            runtime.block_on(db_files.backup_node(log.database(), CLUSTER_LOG_FILE))
        })
        .await;
        cluster.node.hold_log(false).await;
        backup.map_err(ServerError::from).flatten()
    })
    .await??;

    Ok((StatusCode::OK, Json(backup)))
}

fn unavailable(message: &str) -> ServerError {
    ServerError::new(StatusCode::SERVICE_UNAVAILABLE, message)
}

#[utoipa::path(post,
    path = "/api/v1/admin/optimize",
    operation_id = "admin_optimize",
    tag = "agdb",
    security(("Token" = [])),
    responses(
         (status = 200, description = "server db and cluster log of this node optimized", body = AdminOptimize),
         (status = 401, description = "unauthorized"),
         (status = 471, description = "storage error"),
         (status = 507, description = "insufficient storage"),
    )
)]
pub(crate) async fn optimize<P: ServerPlatform>(
    _admin_id: AdminId,
    State(server_db): State<ServerDb<P>>,
    State(db_files): State<DbFiles<P>>,
    State(cluster): State<Cluster<P>>,
) -> ServerResponse<(StatusCode, Json<AdminOptimize>)> {
    db_files.retry_pending().await?;
    db_files
        .preflight(server_db.db.size().max(cluster.log.database().size()))
        .await?;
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

    let cluster = state.cluster.status();

    Ok((
        StatusCode::OK,
        Json(AdminStatus {
            dbs: server_db.db_count().await?,
            log_level: logger::current_level(),
            lost_audit_entries: state.db_files.lost_audit_entries(),
            failed_snapshot_installs: cluster.install_failures,
            cluster_term: cluster.term,
            cluster_role: role_name(cluster.role).to_string(),
            cluster_leader: cluster.leader.map_or(String::new(), |leader| {
                config
                    .cluster
                    .get(leader as usize)
                    .cloned()
                    .unwrap_or_else(|| config.server_url())
            }),
            cluster_vote: cluster.vote.map_or(String::new(), vote_text),
            logged_in_users: server_db.users_with_token().await?,
            memory,
            size: size?,
            uptime: now_secs(state.platform.clock()).saturating_sub(config.start_time),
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
    use crate::action::db_add::DbAdd;
    use crate::action::db_delete::DbDelete;
    use crate::db_files::DbName;
    use crate::db_files::FREE_SPACE_RESERVE;
    use crate::db_files::db_file;
    use crate::db_files::testing::corrupt_journal;
    use crate::db_files::testing::leave_free;
    use crate::db_files::testing::run;
    use crate::db_files::testing::seeded;
    use crate::error_code::ErrorCode;
    use crate::server_state::test_state;
    use agdb_api::DbKind;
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
        async fn shutdown_without_receivers_should_be_accepted() {
            let shutdown_sender = Sender::<()>::new(1);

            let status = shutdown(AdminId(), State(shutdown_sender)).await;

            assert_eq!(status, StatusCode::ACCEPTED);
        }
    }

    mod backup {
        use super::*;
        use crate::action::db_rename::DbRename;
        use crate::db_files::testing::leave_pending;
        use crate::db_files::testing::pending_records;
        use crate::db_files::testing::sweep;
        use crate::db_files::write_all;
        use crate::utilities::remove_any;
        use agdb_api::AdminBackup;
        use std::future::Future;
        use std::task::Poll;
        use std::time::Duration;

        async fn backup_of(
            state: &ServerState<agplatform::test_platform::TestPlatform>,
        ) -> ServerResponse<(StatusCode, Json<AdminBackup>)> {
            backup(
                AdminId(),
                State(state.db_files.clone()),
                State(state.cluster.clone()),
            )
            .await
        }

        #[tokio::test]
        async fn backup_should_copy_the_node_next_to_its_data_dir() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            let add = DbAdd {
                owner: "alice".to_string(),
                db: "mem".to_string(),
                db_type: DbKind::Memory,
                files: None,
            };
            run(&state, 4, add).await.unwrap();
            let lost = DbAdd {
                owner: "alice".to_string(),
                db: "lost".to_string(),
                db_type: DbKind::File,
                files: None,
            };
            run(&state, 5, lost).await.unwrap();
            state
                .db_files
                .close(&DbName::new("alice", "lost"), DbKind::File, "lost");
            let fs = &state.platform.fs;
            fs.create_dir_all("/data_bak/stale").unwrap();

            // WHEN
            let (status, Json(backup)) = backup_of(&state).await.unwrap();

            // THEN
            assert_eq!(status, StatusCode::OK);
            assert_eq!(backup.unavailable, vec!["alice/lost".to_string()]);
            assert_eq!(backup.size, get_size(fs, Path::new("/data_bak")).unwrap());
            for path in [
                "/data_bak/agdb_server.agdb",
                "/data_bak/agdb_server.log",
                "/data_bak/alice/db",
                "/data_bak/alice/mem",
                "/data_bak/alice/lost",
                "/data_bak/alice/backups/db.bak",
            ] {
                assert!(fs.exists(path).unwrap(), "{path}");
            }
            assert_eq!(
                crate::db_files::snapshot::dir_files(fs, Path::new("/data_bak/alice/audit/db"))
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(
                crate::db_files::snapshot::dir_files(
                    fs,
                    Path::new("/data_bak/alice/backups/db.audit")
                )
                .unwrap()
                .len(),
                1
            );
            for path in ["/data_bak/stale", "/data_stage", "/data_old"] {
                assert!(!fs.exists(path).unwrap(), "{path}");
            }
        }

        #[tokio::test]
        async fn backup_with_the_default_data_dir_should_publish_and_retire_the_record() {
            // GIVEN
            let state = crate::server_state::test_state_with(crate::config::default_config()).await;

            // WHEN
            let backup = backup_of(&state).await;

            // THEN
            assert_eq!(backup.unwrap().0, StatusCode::OK);
            assert!(
                state
                    .platform
                    .fs
                    .exists("agdb_server_data_bak/agdb_server.agdb")
                    .unwrap()
            );
            assert!(pending_records(&state.db_files).is_empty());
        }

        #[tokio::test]
        async fn backup_during_a_rename_should_copy_the_catalog_and_files_before_the_rename() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            run(
                &state,
                4,
                DbAdd {
                    owner: "alice".to_string(),
                    db: "z".to_string(),
                    db_type: DbKind::File,
                    files: None,
                },
            )
            .await
            .unwrap();
            let gate = state
                .db_files
                .acquire(write_all(&[DbName::new("alice", "z")]))
                .await;
            let backup = tokio::spawn(super::super::backup(
                AdminId(),
                State(state.db_files.clone()),
                State(state.cluster.clone()),
            ));
            let staged = Path::new("/data_stage/alice/db");
            let fs = &state.platform.fs;
            tokio::time::timeout(Duration::from_secs(5), async {
                while !fs.exists(staged).unwrap() {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();

            // WHEN
            let mut rename = std::pin::pin!(run(
                &state,
                5,
                DbRename {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                    new_owner: "alice".to_string(),
                    new_db: "renamed".to_string(),
                },
            ));
            std::future::poll_fn(|cx| {
                assert!(rename.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            drop(gate);
            let (status, Json(_)) = backup.await.unwrap().unwrap();
            rename.await.unwrap();

            // THEN
            assert_eq!(status, StatusCode::OK);
            assert!(fs.exists("/data_bak/alice/db").unwrap());
            assert!(!fs.exists("/data_bak/alice/renamed").unwrap());
            assert!(fs.exists("/data/alice/renamed").unwrap());
        }

        #[tokio::test]
        async fn backup_should_copy_the_legacy_audits() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            let fs = &state.platform.fs;
            for path in ["/data/alice/audit/db.log", "/data/alice/backups/db.log"] {
                fs.write(path, "[]").unwrap();
            }

            // WHEN
            let _ = backup_of(&state).await.unwrap();

            // THEN
            for path in [
                "/data_bak/alice/audit/db.log",
                "/data_bak/alice/backups/db.log",
            ] {
                assert_eq!(fs.read(path).unwrap(), b"[]", "{path}");
            }
        }

        #[tokio::test]
        async fn backup_while_another_runs_should_fail_as_unavailable() {
            // GIVEN
            let state = test_state().await;
            let node = state.db_files.node_lock();
            let _running = node.lock().await;

            // WHEN
            let error = backup_of(&state).await.unwrap_err();

            // THEN
            assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(
                error.description,
                "another backup or a snapshot install is running on this node"
            );
        }

        #[tokio::test]
        async fn backup_of_a_stopped_node_should_fail_as_unavailable() {
            // GIVEN
            let state = test_state().await;
            state.cluster.shutdown().await;

            // WHEN
            let error = backup_of(&state).await.unwrap_err();

            // THEN
            assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(
                error.description,
                "the cluster node is unavailable for backup"
            );
            assert!(state.db_files.node_lock().try_lock().is_ok());
        }

        #[tokio::test]
        async fn backup_should_leave_the_pending_records_of_the_dbs() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            let staged = state
                .db_files
                .stage(vec![DbName::new("alice", "db")])
                .await
                .unwrap();
            leave_pending(&state.db_files, staged);

            // WHEN
            let _ = backup_of(&state).await.unwrap();

            // THEN
            assert_eq!(pending_records(&state.db_files).len(), 1);
        }

        #[tokio::test]
        async fn backup_without_blocking_workers_should_be_unavailable() {
            // GIVEN
            let state = seeded(DbKind::File).await;

            // WHEN
            let error = crate::utilities::without_blocking_workers(backup_of(&state))
                .await
                .unwrap_err();

            // THEN
            assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
            assert!(state.db_files.node_lock().try_lock().is_ok());
        }

        #[tokio::test]
        async fn backup_with_an_unreadable_journal_should_fail() {
            // GIVEN
            let state = test_state().await;
            corrupt_journal(&state.db_files);

            // WHEN
            let error = backup_of(&state).await.unwrap_err();

            // THEN
            assert_eq!(error.description, "storage error: invalid journal record");
        }

        #[tokio::test]
        async fn backup_with_failed_file_operations_should_keep_the_previous_backup() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            let lost = DbAdd {
                owner: "alice".to_string(),
                db: "lost".to_string(),
                db_type: DbKind::File,
                files: None,
            };
            run(&state, 4, lost).await.unwrap();
            state
                .db_files
                .close(&DbName::new("alice", "lost"), DbKind::File, "lost");
            let _ = backup_of(&state).await.unwrap();
            let fs = &state.platform.fs;
            let previous = fs.read("/data_bak/agdb_server.agdb").unwrap();

            for path in [
                "/data_stage",
                "/data_bak",
                "/data_old",
                "/data/alice",
                "/data/agdb_server.journal",
            ] {
                // WHEN
                let failed = sweep(
                    fs,
                    path,
                    async || backup_of(&state).await,
                    async || {
                        // THEN
                        let kept = fs.read("/data_bak/agdb_server.agdb");
                        let kept = kept.or_else(|_| fs.read("/data_old/agdb_server.agdb"));
                        assert_eq!(kept.unwrap().len(), previous.len());
                    },
                )
                .await;

                // THEN
                assert!(failed > 0, "{path}");
                state.db_files.retry_pending().await.unwrap();
            }
        }

        async fn lose_the_stage(state: &ServerState<agplatform::test_platform::TestPlatform>) {
            let fs = &state.platform.fs;
            fs.set_io_error(
                FsOp::Rename,
                "/data_stage",
                std::io::ErrorKind::PermissionDenied,
            );
            assert!(backup_of(state).await.is_err());
            fs.clear_faults();
            remove_any(fs, Path::new("/data_stage")).unwrap();
            assert!(fs.exists("/data_old").unwrap());
        }

        #[tokio::test]
        async fn backup_with_a_lost_stage_should_be_rolled_back_to_the_previous_backup() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            let _ = backup_of(&state).await.unwrap();
            let fs = &state.platform.fs;
            let previous = fs.read("/data_bak/agdb_server.agdb").unwrap();
            lose_the_stage(&state).await;

            // WHEN
            state.db_files.retry_pending().await.unwrap();

            // THEN
            assert_eq!(fs.read("/data_bak/agdb_server.agdb").unwrap(), previous);
            assert!(!fs.exists("/data_old").unwrap());
            assert!(pending_records(&state.db_files).is_empty());
        }

        #[tokio::test]
        async fn backup_after_a_lost_stage_should_succeed() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            let _ = backup_of(&state).await.unwrap();
            lose_the_stage(&state).await;

            // WHEN
            let (status, Json(_)) = backup_of(&state).await.unwrap();

            // THEN
            let fs = &state.platform.fs;
            assert_eq!(status, StatusCode::OK);
            assert!(fs.exists("/data_bak/alice/db").unwrap());
            assert!(!fs.exists("/data_old").unwrap());
            assert!(pending_records(&state.db_files).is_empty());
        }

        #[tokio::test]
        async fn backup_interrupted_after_its_record_should_be_finished_by_the_next() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            let _ = backup_of(&state).await.unwrap();
            let fs = &state.platform.fs;
            fs.set_io_error(
                FsOp::Remove,
                "/data_old",
                std::io::ErrorKind::PermissionDenied,
            );
            assert!(backup_of(&state).await.is_err());
            fs.clear_faults();
            assert!(fs.exists("/data_old").unwrap());

            // WHEN
            let _ = backup_of(&state).await.unwrap();

            // THEN
            assert!(!fs.exists("/data_old").unwrap());
            assert!(fs.exists("/data_bak/alice/db").unwrap());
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
                State(state.db_files.clone()),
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
        async fn optimize_should_retry_the_pending_file_operations() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            let file = db_file("alice", "db", &state.config);
            state.platform.fs.set_io_error(
                FsOp::Remove,
                &file,
                std::io::ErrorKind::PermissionDenied,
            );
            let delete = DbDelete {
                owner: "alice".to_string(),
                db: "db".to_string(),
            };
            run(&state, 4, delete).await.unwrap();
            state.platform.fs.clear_faults();
            assert!(state.platform.fs.exists(&file).unwrap());

            // WHEN
            let (status, _) = optimize(
                AdminId(),
                State(state.server_db.clone()),
                State(state.db_files.clone()),
                State(state.cluster.clone()),
            )
            .await
            .unwrap();

            // THEN
            assert_eq!(status, StatusCode::OK);
            assert!(!state.platform.fs.exists(&file).unwrap());
        }

        #[tokio::test]
        async fn optimize_without_room_for_a_rebuild_should_be_insufficient_storage() {
            // GIVEN
            let state = test_state().await;
            let size = state
                .server_db
                .db
                .size()
                .max(state.cluster.log.database().size());
            leave_free(&state, FREE_SPACE_RESERVE + size / 2);

            // WHEN
            let error = optimize(
                AdminId(),
                State(state.server_db.clone()),
                State(state.db_files.clone()),
                State(state.cluster.clone()),
            )
            .await
            .unwrap_err();

            // THEN
            assert_eq!(error.status, StatusCode::INSUFFICIENT_STORAGE);
        }

        #[tokio::test]
        async fn optimize_with_an_unreadable_journal_should_fail() {
            // GIVEN
            let state = test_state().await;
            corrupt_journal(&state.db_files);

            // WHEN
            let error = optimize(
                AdminId(),
                State(state.server_db.clone()),
                State(state.db_files.clone()),
                State(state.cluster.clone()),
            )
            .await
            .unwrap_err();

            // THEN
            assert_eq!(error.description, "storage error: invalid journal record");
        }

        #[tokio::test]
        async fn optimize_when_a_rebuild_file_cannot_be_created_should_report_a_storage_error() {
            // GIVEN
            let state = test_state().await;
            let optimize = || {
                super::optimize(
                    AdminId(),
                    State(state.server_db.clone()),
                    State(state.db_files.clone()),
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
        async fn status_should_report_the_lost_audit_entries() {
            // GIVEN
            use crate::db_files::testing::*;
            let state = seeded(agdb_api::DbKind::File).await;
            state.platform.fs.set_io_error(
                agplatform::test_platform::test_fs::FsOp::Open,
                "/data/alice/audit",
                std::io::ErrorKind::Other,
            );
            held(&state)
                .await
                .exec_mut(&name(), "alice", insert(3).queries)
                .await
                .unwrap();
            state.platform.fs.clear_faults();

            // WHEN
            let (_, Json(status)) = admin_status(&state).await.unwrap();

            // THEN
            assert_eq!(status.lost_audit_entries, 1);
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
            let (_, Json(status)) = admin_status(&state).await.unwrap();

            // THEN
            assert_eq!(status.uptime, 0);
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
