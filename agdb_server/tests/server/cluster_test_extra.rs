use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::platform;
use crate::test_server::reqwest_client;
use crate::test_server::send;
use crate::test_server::test_cluster::create_cluster;
use crate::test_server::test_cluster::create_cluster_with_max_log_entries;
use crate::test_server::test_cluster::wait_for_leader;
use crate::test_server::test_error::TestError;
use crate::test_server::wait_for_ready;
use agdb::QueryBuilder;
use agdb_api::AgdbApi;
use agdb_api::DbKind;
use agdb_api::ReqwestClient;
use agplatform::Clock;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::Platform;

async fn snapshot_transfer() -> Result<(), TestError> {
    let mut servers = create_cluster_with_max_log_entries(3, 1).await?;
    let mut follower = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );
    follower.cluster_user_login(ADMIN, ADMIN).await?;
    follower.admin_shutdown().await?;
    servers[2].wait().await?;

    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.cluster_user_login(ADMIN, ADMIN).await?;
    leader
        .db_add(ADMIN, "snapshot_test", DbKind::Mapped)
        .await?;
    leader
        .db_exec_mut(
            ADMIN,
            "snapshot_test",
            &[QueryBuilder::insert()
                .nodes()
                .aliases("root")
                .values(vec![vec![("key", 1).into()]])
                .query()
                .into()],
        )
        .await?;
    leader.db_backup(ADMIN, "snapshot_test").await?;

    for i in 0..10 {
        leader
            .db_exec_mut(
                ADMIN,
                "snapshot_test",
                &[QueryBuilder::insert()
                    .values(vec![vec![("key", i).into()]])
                    .ids("root")
                    .query()
                    .into()],
            )
            .await?;
    }

    // Restart the leader to flush queued messages for downed follower (required on Win)
    leader.admin_shutdown().await?;
    servers[0].wait().await?;
    servers[0].restart()?;
    wait_for_ready(&leader).await?;
    let node1 = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[1].address,
    );
    wait_for_leader(&node1).await?;

    servers[2].restart()?;
    wait_for_ready(&follower).await?;

    let mut synced = false;

    for _ in 0..3 {
        if let Ok(result) = follower
            .db_exec(
                ADMIN,
                "snapshot_test",
                &[QueryBuilder::select()
                    .values("key")
                    .ids("root")
                    .query()
                    .into()],
            )
            .await
            && let Ok(value) = result.1[0].elements[0].values[0].value.to_u64()
        {
            synced = true;
            assert_eq!(value, 9, "snapshot must transfer the post backup key value");
            break;
        } else {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    assert!(synced, "follower did not sync post backup changes");

    follower.db_restore(ADMIN, "snapshot_test").await?;

    assert_eq!(
        follower
            .db_exec(
                ADMIN,
                "snapshot_test",
                &[QueryBuilder::select()
                    .values("key")
                    .ids("root")
                    .query()
                    .into()]
            )
            .await?
            .1[0]
            .elements[0]
            .values[0]
            .value
            .to_u64()
            .expect("failed to read value"),
        1
    );

    Ok(())
}

async fn rebalance() -> Result<(), TestError> {
    let mut servers = create_cluster(3, false).await?;
    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.user_login(ADMIN, ADMIN).await?;
    leader.admin_shutdown().await?;
    servers[0].wait().await?;

    let mut statuses = Vec::with_capacity(servers.len() - 1);

    for server in &servers[1..] {
        let status = wait_for_leader(&AgdbApi::new(
            ReqwestClient::with_client(reqwest_client()),
            &server.address,
        ))
        .await?;
        statuses.push(status);
    }

    for status in &statuses {
        assert_eq!(statuses[0], *status);
    }

    servers[0].restart()?;
    wait_for_ready(&leader).await?;

    statuses.clear();

    for server in &servers {
        let status = wait_for_leader(&AgdbApi::new(
            ReqwestClient::with_client(reqwest_client()),
            &server.address,
        ))
        .await?;
        statuses.push(status);
    }

    for status in &statuses {
        assert_eq!(statuses[0], *status);
    }

    Ok(())
}

async fn log_catchup_after_append_failures() -> Result<(), TestError> {
    // Default max_log_entries (1000): logs are NOT pruned.
    // While the follower is down, Append delivery fails. Unreachable nodes
    // are not counted toward APPEND_FAILURE_THRESHOLD, so no resync is
    // forced; after restart the follower reports a LogMismatch and the
    // leader catches it up from the still-available log entries.
    let mut servers = create_cluster(3, false).await?;
    let mut follower = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );
    follower.cluster_user_login(ADMIN, ADMIN).await?;
    follower.admin_shutdown().await?;
    servers[2].wait().await?;

    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.cluster_user_login(ADMIN, ADMIN).await?;
    leader
        .db_add(ADMIN, "log_catchup_test", DbKind::Mapped)
        .await?;
    leader
        .db_exec_mut(
            ADMIN,
            "log_catchup_test",
            &[QueryBuilder::insert()
                .nodes()
                .aliases("root")
                .values(vec![vec![("key", 1).into()]])
                .query()
                .into()],
        )
        .await?;

    for i in 0..10 {
        leader
            .db_exec_mut(
                ADMIN,
                "log_catchup_test",
                &[QueryBuilder::insert()
                    .values(vec![vec![("key", i).into()]])
                    .ids("root")
                    .query()
                    .into()],
            )
            .await?;
    }

    servers[2].restart()?;
    wait_for_ready(&follower).await?;

    let node1 = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[1].address,
    );
    wait_for_leader(&node1).await?;

    let mut synced = false;

    for _ in 0..10 {
        if follower.user_login(ADMIN, ADMIN).await.is_ok()
            && let Ok(result) = follower
                .db_exec(
                    ADMIN,
                    "log_catchup_test",
                    &[QueryBuilder::select()
                        .values("key")
                        .ids("root")
                        .query()
                        .into()],
                )
                .await
            && let Ok(value) = result.1[0].elements[0].values[0].value.to_u64()
            && value == 9
        {
            synced = true;
            break;
        }

        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }

    assert!(synced, "follower did not sync after append failures");

    Ok(())
}

fn cluster_log_entry_count(data_dir: &str) -> u64 {
    let log_path = format!("{data_dir}/agdb_server.log");
    let db = agdb::Db::new(&log_path).expect("failed to open cluster log");
    db.exec(
        QueryBuilder::select()
            .edge_count_from()
            .ids("cluster_log")
            .query(),
    )
    .expect("failed to query cluster log")
    .elements[0]
        .values[0]
        .value
        .to_u64()
        .expect("failed to read edge count")
}

async fn log_compaction_bounds_log_size() -> Result<(), TestError> {
    let mut servers = create_cluster_with_max_log_entries(3, 5).await?;

    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.cluster_user_login(ADMIN, ADMIN).await?;

    leader
        .db_add(ADMIN, "compaction_test", DbKind::Memory)
        .await?;

    for i in 0..20 {
        leader
            .db_exec_mut(
                ADMIN,
                "compaction_test",
                &[QueryBuilder::insert()
                    .nodes()
                    .values(vec![vec![("key", i).into()]])
                    .query()
                    .into()],
            )
            .await?;
    }

    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    leader.admin_shutdown().await?;
    servers[0].wait().await?;
    let mut api1 = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[1].address,
    );
    api1.user_login(ADMIN, ADMIN).await?;
    api1.admin_shutdown().await?;
    servers[1].wait().await?;
    let mut api2 = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );
    api2.user_login(ADMIN, ADMIN).await?;
    api2.admin_shutdown().await?;
    servers[2].wait().await?;

    for server in &servers {
        let count = cluster_log_entry_count(&server.data_dir);
        assert!(
            count <= 6,
            "Log should stay bounded by max_log_entries + 1 in a healthy cluster: {} has {count}",
            server.address
        );
    }

    Ok(())
}

async fn lagging_node_catches_up_after_restart() -> Result<(), TestError> {
    let mut servers = create_cluster_with_max_log_entries(3, 50).await?;

    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.cluster_user_login(ADMIN, ADMIN).await?;

    leader.db_add(ADMIN, "catchup_test", DbKind::Mapped).await?;

    for i in 0..3 {
        leader
            .db_exec_mut(
                ADMIN,
                "catchup_test",
                &[QueryBuilder::insert()
                    .nodes()
                    .values(vec![vec![("key", i).into()]])
                    .query()
                    .into()],
            )
            .await?;
    }

    let mut follower_api = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );
    follower_api.user_login(ADMIN, ADMIN).await?;
    follower_api.admin_shutdown().await?;
    servers[2].wait().await?;

    for i in 3..8 {
        leader
            .db_exec_mut(
                ADMIN,
                "catchup_test",
                &[QueryBuilder::insert()
                    .nodes()
                    .values(vec![vec![("key", i).into()]])
                    .query()
                    .into()],
            )
            .await?;
    }

    servers[2].restart()?;
    follower_api = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );

    wait_for_ready(&follower_api).await?;
    wait_for_leader(&follower_api).await?;

    follower_api.user_login(ADMIN, ADMIN).await?;
    let result = follower_api
        .db_exec(
            ADMIN,
            "catchup_test",
            &[QueryBuilder::select().node_count().query().into()],
        )
        .await?;

    assert_eq!(result.1[0].result, 8);

    let statuses = wait_for_converged_executed_index(&follower_api).await?;
    assert!(
        statuses.iter().all(|s| s.status && !s.resync),
        "{statuses:?}"
    );
    assert!(
        statuses
            .iter()
            .all(|s| s.executed_index == statuses[0].executed_index && s.executed_index > 0),
        "{statuses:?}"
    );

    leader.admin_shutdown().await?;
    servers[0].wait().await?;
    let mut api1 = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[1].address,
    );
    api1.user_login(ADMIN, ADMIN).await?;
    api1.admin_shutdown().await?;
    servers[1].wait().await?;
    follower_api.admin_shutdown().await?;
    servers[2].wait().await?;

    for server in &servers {
        let count = cluster_log_entry_count(&server.data_dir);
        assert_eq!(
            count, 1,
            "Log should have one (last) entry after catching up: {}",
            server.address
        );
    }

    Ok(())
}

async fn too_far_behind_triggers_resync() -> Result<(), TestError> {
    let mut servers = create_cluster_with_max_log_entries(3, 5).await?;

    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.cluster_user_login(ADMIN, ADMIN).await?;
    leader.db_add(ADMIN, "resync_test", DbKind::Mapped).await?;

    for i in 0..3 {
        leader
            .db_exec_mut(
                ADMIN,
                "resync_test",
                &[QueryBuilder::insert()
                    .nodes()
                    .values(vec![vec![("key", i).into()]])
                    .query()
                    .into()],
            )
            .await?;
    }

    let mut follower_api = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );
    follower_api.user_login(ADMIN, ADMIN).await?;
    follower_api.admin_shutdown().await?;
    servers[2].wait().await?;

    for i in 3..20 {
        leader
            .db_exec_mut(
                ADMIN,
                "resync_test",
                &[QueryBuilder::insert()
                    .nodes()
                    .values(vec![vec![("key", i).into()]])
                    .query()
                    .into()],
            )
            .await?;
    }

    servers[2].restart()?;
    follower_api = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );
    wait_for_ready(&follower_api).await?;

    let mut node_count = 0u64;

    for _ in 0..20 {
        if follower_api.user_login(ADMIN, ADMIN).await.is_ok()
            && let Ok(result) = follower_api
                .db_exec(
                    ADMIN,
                    "resync_test",
                    &[QueryBuilder::select().node_count().query().into()],
                )
                .await
        {
            node_count = result.1[0].result;

            if node_count == 20 {
                break;
            }
        }

        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }

    assert_eq!(node_count, 20);

    let statuses = wait_for_converged_executed_index(&follower_api).await?;
    assert!(
        statuses.iter().all(|s| s.status && !s.resync),
        "{statuses:?}"
    );
    assert!(
        statuses
            .iter()
            .all(|s| s.executed_index == statuses[0].executed_index && s.executed_index > 0),
        "{statuses:?}"
    );

    leader.admin_shutdown().await?;
    servers[0].wait().await?;
    let mut api1 = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[1].address,
    );
    api1.user_login(ADMIN, ADMIN).await?;
    api1.admin_shutdown().await?;
    servers[1].wait().await?;
    let _ = follower_api.user_login(ADMIN, ADMIN).await;
    let _ = follower_api.admin_shutdown().await;
    servers[2].wait().await?;

    for server in &servers {
        let count = cluster_log_entry_count(&server.data_dir);
        assert!(
            count <= 6,
            "Log should stay bounded by max_log_entries + 1 after full resync: {} has {count}",
            server.address
        );
    }

    Ok(())
}

async fn per_db_resync_after_file_corruption() -> Result<(), TestError> {
    let servers = create_cluster(3, false).await?;

    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.cluster_user_login(ADMIN, ADMIN).await?;

    // Use DbKind::File — FileStorage uses seek()+read_exact() on a raw
    // file descriptor (no mmap).  Truncating the file on disk from
    // outside the process is therefore immediately visible: the next
    // read_exact() returns UnexpectedEof → DbError → exec failure.
    leader.db_add(ADMIN, "per_db_resync", DbKind::File).await?;

    // Write via the follower — leader-forwarding means the call only
    // returns once Raft has committed, so the follower already has the
    // data when it completes (no poll loop needed).
    let mut follower = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[1].address,
    );
    follower.cluster_user_login(ADMIN, ADMIN).await?;
    follower
        .db_exec_mut(
            ADMIN,
            "per_db_resync",
            &[QueryBuilder::insert()
                .nodes()
                .aliases("root")
                .values(vec![vec![("key", 1).into()]])
                .query()
                .into()],
        )
        .await?;

    // Truncate the follower's DB file and WAL to 0 bytes while the
    // server is still running.  FileStorage's read() does
    // seek(pos) + read_exact(buf) → the next storage access returns
    // UnexpectedEof → the Raft exec fails on this node.
    let db_path = format!("{}/admin/per_db_resync", servers[1].data_dir);
    let wal_path = format!("{}/admin/.per_db_resync", servers[1].data_dir);
    platform()
        .fs()
        .open_write_options(&db_path, OpenWriteOptions::new().truncate())
        .expect("truncate db file");
    // WAL may already be empty/cleared; ignore missing file.
    let _ = platform()
        .fs()
        .open_write_options(&wal_path, OpenWriteOptions::new().truncate());

    // Trigger a new mutation that touches the truncated DB.
    // On the follower the storage read fails → LOG_FAILED →
    // OkReport → leader sends ResyncDbs → per-DB resync downloads
    // the correct DB from the leader — all on the live running node,
    // no restart needed.
    leader
        .db_exec_mut(
            ADMIN,
            "per_db_resync",
            &[QueryBuilder::insert()
                .values(vec![vec![("key", 2).into()]])
                .ids("root")
                .query()
                .into()],
        )
        .await?;

    // Wait for per-DB resync to restore the database on the follower.
    let mut final_value = 0u64;
    for _ in 0..30 {
        if let Ok(result) = follower
            .db_exec(
                ADMIN,
                "per_db_resync",
                &[QueryBuilder::select()
                    .values("key")
                    .ids("root")
                    .query()
                    .into()],
            )
            .await
            && let Ok(v) = result.1[0].elements[0].values[0].value.to_u64()
        {
            final_value = v;

            if v == 2 {
                break;
            }
        }

        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }

    assert_eq!(
        final_value, 2,
        "per-DB resync did not restore data to follower"
    );

    Ok(())
}

async fn server_db_resync_after_corruption() -> Result<(), TestError> {
    let mut servers = create_cluster(3, false).await?;

    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.cluster_user_login(ADMIN, ADMIN).await?;

    // Create a user via the leader (replicates through Raft to all nodes).
    leader.admin_user_add("test_user", "password123").await?;

    // Ensure follower has the user (can log in as test_user).
    let mut follower = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[1].address,
    );

    let mut user_exists = false;
    for _ in 0..10 {
        if follower
            .user_login("test_user", "password123")
            .await
            .is_ok()
        {
            user_exists = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    assert!(user_exists, "follower did not replicate test_user");

    // The server_db uses mmap (FileStorageMemoryMapped) so we cannot
    // corrupt it from outside the running process without risking
    // SIGBUS.  Instead: shut down the follower, delete its server_db,
    // restart it.  The fresh empty server_db means the follower is at
    // the same Raft commit but is missing all user data.  The NEXT
    // server_db action will fail on the live node → per-DB resync
    // restores it automatically, no second restart required.
    follower.cluster_user_login(ADMIN, ADMIN).await?;
    follower.admin_shutdown().await?;
    servers[1].wait().await?;

    let server_db_path = format!("{}/agdb_server.agdb", servers[1].data_dir);
    let server_db_wal = format!("{}/.agdb_server.agdb", servers[1].data_dir);
    platform()
        .fs()
        .remove_file(&server_db_path)
        .expect("remove server_db");
    let _ = platform().fs().remove_file(&server_db_wal); // WAL may not exist

    servers[1].restart()?;
    follower = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[1].address,
    );
    wait_for_ready(&follower).await?;
    wait_for_leader(&follower).await?;

    // Trigger a server_db–targeted action from the leader.
    // cluster_user_login replicates SaveUserToken via Raft.
    // The follower's empty server_db has no "test_user" → exec fails →
    // LOG_FAILED → OkReport → leader sends ResyncDbs for server_db
    // → per-DB resync downloads the correct server_db from the leader.
    leader
        .cluster_user_login("test_user", "password123")
        .await?;

    // Wait for server_db resync to complete — verify by logging in
    // as test_user on the follower (which requires the user to exist
    // in the follower's server_db).
    let mut user_synced = false;
    for _ in 0..30 {
        if follower
            .user_login("test_user", "password123")
            .await
            .is_ok()
        {
            user_synced = true;
            break;
        }

        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }

    assert!(
        user_synced,
        "server_db resync did not restore test_user to follower"
    );

    Ok(())
}

async fn wait_for_converged_executed_index(
    api: &AgdbApi<ReqwestClient>,
) -> Result<Vec<agdb_api::ClusterStatus>, TestError> {
    let mut statuses = Vec::new();

    for _ in 0..50 {
        statuses = api.cluster_status().await?.1;
        let first = statuses[0].executed_index;

        if statuses
            .iter()
            .all(|s| s.status && !s.resync && s.executed_index == first)
        {
            break;
        }

        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    Ok(statuses)
}

async fn cluster_status_reports_replication_state() -> Result<(), TestError> {
    // GIVEN
    let servers = create_cluster(3, false).await?;
    let mut follower = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[1].address,
    );
    follower.cluster_user_login(ADMIN, ADMIN).await?;
    follower
        .admin_db_add(ADMIN, "status_test", DbKind::Memory)
        .await?;

    // WHEN
    for i in 0..5 {
        follower
            .admin_db_exec_mut(
                ADMIN,
                "status_test",
                &[QueryBuilder::insert()
                    .nodes()
                    .values(vec![vec![("key", i).into()]])
                    .query()
                    .into()],
            )
            .await?;
        let count = follower
            .admin_db_exec(
                ADMIN,
                "status_test",
                &[QueryBuilder::select().node_count().query().into()],
            )
            .await?
            .1[0]
            .result;
        assert_eq!(count, i + 1, "forwarded write is visible on the follower");
    }

    let statuses = wait_for_converged_executed_index(&follower).await?;

    // THEN
    assert_eq!(statuses.iter().filter(|s| s.leader).count(), 1);
    assert!(
        statuses.iter().all(|s| s.status && !s.resync),
        "{statuses:?}"
    );
    assert!(
        statuses
            .iter()
            .all(|s| s.executed_index == statuses[0].executed_index && s.executed_index > 0),
        "peers' executed indices come from the leader: {statuses:?}"
    );

    Ok(())
}

async fn executed_index_advances_after_snapshot_resync() -> Result<(), TestError> {
    // GIVEN
    let mut servers = create_cluster_with_max_log_entries(3, 5).await?;
    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.cluster_user_login(ADMIN, ADMIN).await?;
    leader
        .db_add(ADMIN, "executed_test", DbKind::Mapped)
        .await?;
    let mut follower = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );
    follower.user_login(ADMIN, ADMIN).await?;
    follower.admin_shutdown().await?;
    servers[2].wait().await?;

    for i in 0..20 {
        leader
            .db_exec_mut(
                ADMIN,
                "executed_test",
                &[QueryBuilder::insert()
                    .nodes()
                    .values(vec![vec![("key", i).into()]])
                    .query()
                    .into()],
            )
            .await?;
    }

    // WHEN
    servers[2].restart()?;
    follower = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );
    wait_for_ready(&follower).await?;
    let mut leader_executed = 0;
    let mut follower_executed = 0;

    for _ in 0..20 {
        let statuses = leader.cluster_status().await?.1;
        leader_executed = statuses
            .iter()
            .find(|s| s.leader)
            .map_or(0, |s| s.executed_index);
        follower_executed = statuses
            .iter()
            .find(|s| s.address == servers[2].address)
            .map_or(0, |s| s.executed_index);

        if follower_executed >= leader_executed {
            break;
        }

        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }

    while follower.cluster_user_login(ADMIN, ADMIN).await.is_err() {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    let start = platform().clock().instant();
    follower
        .db_exec_mut(
            ADMIN,
            "executed_test",
            &[QueryBuilder::insert()
                .nodes()
                .values(vec![vec![("key", 20).into()]])
                .query()
                .into()],
        )
        .await?;
    let count = follower
        .db_exec(
            ADMIN,
            "executed_test",
            &[QueryBuilder::select().node_count().query().into()],
        )
        .await?
        .1[0]
        .result;

    // THEN
    assert!(
        follower_executed >= leader_executed,
        "resynced node executed index {follower_executed} reaches leader's {leader_executed}"
    );
    assert!(
        platform().clock().instant().duration_since(start) < std::time::Duration::from_secs(10),
        "forwarded write on resynced node does not wait for the timeout"
    );
    assert_eq!(count, 21, "forwarded write is visible on the resynced node");

    Ok(())
}

async fn cluster_status_reports_stopped_follower_as_down() -> Result<(), TestError> {
    // GIVEN
    let mut servers = create_cluster(3, false).await?;
    let leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    let mut stopped = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[2].address,
    );
    wait_for_converged_executed_index(&leader).await?;

    // WHEN
    stopped.user_login(ADMIN, ADMIN).await?;
    stopped.admin_shutdown().await?;
    servers[2].wait().await?;
    let mut statuses = Vec::new();

    for _ in 0..30 {
        statuses = leader.cluster_status().await?.1;

        if statuses
            .iter()
            .any(|s| s.address == servers[2].address && !s.status)
        {
            break;
        }

        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    // THEN
    for status in &statuses {
        assert_eq!(
            status.status,
            status.address != servers[2].address,
            "only the stopped node is down: {statuses:?}"
        );
    }

    Ok(())
}

async fn cluster_endpoint_negotiates_encoding() -> Result<(), TestError> {
    const WIRE: &str = "application/vnd.agdb.cluster.v1";
    let server = crate::test_server::TestServer::new().await?;
    let url = format!("{}/api/v1/cluster", server.api.address());
    let client = reqwest_client();

    // Older leaders send JSON and must get JSON back. The hash does not
    // match, so the node answers without changing any state.
    let json = send(
        client
            .post(&url)
            .bearer_auth("test")
            .json(&serde_json::json!({
                "hash": 0, "index": 0, "target": 0, "term": 0, "log_index": 0,
                "log_term": 0, "log_commit": 0, "prune_index": 0,
                "exec_reconciled": 0, "data": "Heartbeat"
            })),
    )
    .await?;
    assert_eq!(json.status, 200);
    assert!(
        json.headers["content-type"]
            .to_str()
            .unwrap_or_default()
            .starts_with("application/json")
    );
    let body: serde_json::Value = serde_json::from_slice(&json.body)?;
    assert!(body["result"].is_object() || body["result"].is_string());

    // agdb serialization of a Request: nine u64 header fields, then the
    // RequestType::Heartbeat variant index.
    let mut binary_request = vec![0u8; 9 * 8];
    binary_request.push(1);
    let binary = send(
        client
            .post(&url)
            .bearer_auth("test")
            .header("content-type", WIRE)
            .body(binary_request.clone()),
    )
    .await?;
    assert_eq!(binary.status, 200);
    assert_eq!(binary.headers["content-type"], WIRE);
    assert!(!binary.body.is_empty());

    let truncated = send(
        client
            .post(&url)
            .bearer_auth("test")
            .header("content-type", WIRE)
            .body(binary_request[..10].to_vec()),
    )
    .await?;
    assert_eq!(truncated.status, 400);

    let unknown = send(client.post(&url).bearer_auth("test").body(binary_request)).await?;
    assert_eq!(unknown.status, 415);

    Ok(())
}

async fn concurrent_writes_to_many_dbs_converge() -> Result<(), TestError> {
    // GIVEN
    let servers = create_cluster(3, false).await?;
    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.cluster_user_login(ADMIN, ADMIN).await?;
    let dbs: Vec<String> = (0..4).map(|i| format!("concurrent_{i}")).collect();
    for db in &dbs {
        leader.db_add(ADMIN, db, DbKind::Memory).await?;
    }

    // WHEN
    let mut writers = Vec::new();
    for task in 0..8_u64 {
        let address = servers[task as usize % servers.len()].address.clone();
        let db = dbs[task as usize % dbs.len()].clone();
        writers.push(tokio::spawn(async move {
            let mut client = AgdbApi::new(ReqwestClient::with_client(reqwest_client()), &address);
            client.cluster_user_login(ADMIN, ADMIN).await?;

            for k in 0..10_u64 {
                client
                    .db_exec_mut(
                        ADMIN,
                        &db,
                        &[QueryBuilder::insert()
                            .nodes()
                            .values([[("task", task).into(), ("k", k).into()]])
                            .query()
                            .into()],
                    )
                    .await?;

                if k == 5 {
                    let user = format!("concurrent_user_{task}");
                    client.admin_user_add(&user, &user).await?;
                }

                let own = client
                    .db_exec(
                        ADMIN,
                        &db,
                        &[QueryBuilder::search()
                            .elements()
                            .where_()
                            .key("task")
                            .value(task)
                            .query()
                            .into()],
                    )
                    .await?
                    .1[0]
                    .result;
                assert_eq!(own, k + 1, "read your writes on {address}");
            }

            Ok::<(), TestError>(())
        }));
    }
    for writer in writers {
        writer.await??;
    }
    let statuses = wait_for_converged_executed_index(&leader).await?;

    // THEN
    assert!(
        statuses
            .iter()
            .all(|s| s.executed_index == statuses[0].executed_index)
    );
    let mut states = Vec::new();
    for server in &servers {
        let mut client = AgdbApi::new(
            ReqwestClient::with_client(reqwest_client()),
            &server.address,
        );
        client.cluster_user_login(ADMIN, ADMIN).await?;
        let mut users: Vec<String> = client
            .admin_user_list()
            .await?
            .1
            .into_iter()
            .map(|u| u.username)
            .collect();
        users.sort();
        let mut contents = Vec::new();
        for db in &dbs {
            contents.push(
                client
                    .db_exec(
                        ADMIN,
                        db,
                        &[QueryBuilder::select().search().elements().query().into()],
                    )
                    .await?
                    .1,
            );
        }
        states.push((users, contents));
    }
    assert_eq!(states[0].1.iter().map(|r| r[0].result).sum::<u64>(), 80);
    assert_eq!(states[0], states[1]);
    assert_eq!(states[0], states[2]);
    Ok(())
}

pub(super) const TESTS: &[Test] = tests![
    snapshot_transfer,
    rebalance,
    log_catchup_after_append_failures,
    log_compaction_bounds_log_size,
    lagging_node_catches_up_after_restart,
    too_far_behind_triggers_resync,
    per_db_resync_after_file_corruption,
    server_db_resync_after_corruption,
    cluster_status_reports_replication_state,
    executed_index_advances_after_snapshot_resync,
    cluster_status_reports_stopped_follower_as_down,
    cluster_endpoint_negotiates_encoding,
    concurrent_writes_to_many_dbs_converge,
];
