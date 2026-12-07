use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::CONFIG_FILE;
use crate::test_server::SERVER_DATA_DIR;
use crate::test_server::TestServer;
use crate::test_server::TestServerImpl;
use crate::test_server::default_config;
use crate::test_server::next_db_name;
use crate::test_server::next_user_name;
use crate::test_server::platform;
use crate::test_server::reqwest_client;
use crate::test_server::send;
use crate::test_server::test_dir::TestDir;
use crate::test_server::test_error::TestError;
use crate::test_server::wait_for_ready;
use agdb::QueryBuilder;
use agdb_api::AgdbApi;
use agdb_api::DbKind;
use agdb_api::DbResource;
use agdb_api::LogLevelFilter;
use agdb_api::ReqwestClient;
use agdb_api::config_impl::ConfigImpl;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_APPEND_SIZE;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_CHUNK_SIZE;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_ENTRIES;
use agdb_api::config_impl::DEFAULT_LOG_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_REQUEST_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_TOKEN_EXPIRY_SECONDS;
use agplatform::CommandExt;
use agplatform::Env;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::Process;
use std::path::Path;
use std::process::Command;

async fn shutdown_bad_token() -> anyhow::Result<()> {
    let server = TestServer::new().await?;
    let client = reqwest_client();
    let status = send(
        client
            .post(server.full_url("/admin/shutdown"))
            .bearer_auth("bad"),
    )
    .await?
    .status;
    assert_eq!(status, 401);
    Ok(())
}

async fn config_reuse() -> anyhow::Result<()> {
    // GIVEN
    let fixture = TestDir::new()?;
    let pepper = platform()
        .env()
        .current_dir()
        .join(&fixture.dir)
        .join("pepper");
    platform().fs().write(&pepper, b"test-pepper-key!")?;
    let mut server = TestServerImpl::with_config(ConfigImpl {
        pepper_path: pepper.to_string_lossy().into_owned(),
        log_level: LogLevelFilter::Debug,
        ..default_config()
    })
    .await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );
    client.user_login(ADMIN, ADMIN).await?;
    client.db_add(ADMIN, "data", DbKind::File).await?;
    client
        .db_exec_mut(
            ADMIN,
            "data",
            &[QueryBuilder::insert().nodes().count(1).query().into()],
        )
        .await?;
    client.admin_shutdown().await?;
    server.wait().await?;

    // WHEN
    server.restart()?;
    wait_for_ready(&client).await?;

    // THEN
    assert_eq!(client.user_login(ADMIN, ADMIN).await?, 200);
    let (_, counts) = client
        .db_exec(
            ADMIN,
            "data",
            &[QueryBuilder::select().node_count().query().into()],
        )
        .await?;
    assert_eq!(counts[0].result, 1);
    Ok(())
}

async fn db_list_after_shutdown() -> anyhow::Result<()> {
    let mut server = TestServerImpl::new().await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );

    {
        client.user_login(ADMIN, ADMIN).await?;
        client.admin_user_add("userx", "userxpassword").await?;
        client.user_logout().await?;
        client.user_login("userx", "userxpassword").await?;
        client
            .db_add("userx", "mydb", agdb_api::DbKind::Mapped)
            .await?;
        client.user_logout().await?;
        client.user_login(ADMIN, ADMIN).await?;
        client.admin_shutdown().await?;
        server.wait().await?;
    }

    server.restart()?;
    wait_for_ready(&client).await?;
    client.user_login("userx", "userxpassword").await?;
    let dbs = client.db_list().await?.1;
    assert_eq!(dbs.len(), 1);

    Ok(())
}

async fn db_list_after_shutdown_corrupted_data() -> anyhow::Result<()> {
    let mut server = TestServerImpl::new().await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );

    {
        client.user_login(ADMIN, ADMIN).await?;
        client.admin_user_add("userx", "userxpassword").await?;
        client.user_logout().await?;
        client.user_login("userx", "userxpassword").await?;
        client
            .db_add("userx", "mydb", agdb_api::DbKind::Mapped)
            .await?;
        client.user_logout().await?;
        client.user_login(ADMIN, ADMIN).await?;
        client.admin_shutdown().await?;
        server.wait().await?;
    }

    platform()
        .fs()
        .remove_dir_all(Path::new(&server.data_dir).join("userx"))?;

    server.restart()?;
    wait_for_ready(&client).await?;
    client.user_login("userx", "userxpassword").await?;
    let dbs = client.db_list().await?.1;
    assert_eq!(dbs.len(), 1);

    Ok(())
}

async fn location_change_after_restart() -> anyhow::Result<()> {
    let mut server = TestServerImpl::new().await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );

    {
        client.user_login(ADMIN, ADMIN).await?;
        client.admin_user_add("user1", "userxpassword").await?;
        client.user_logout().await?;
        client.user_login("user1", "userxpassword").await?;
        client
            .db_add("user1", "mydb", agdb_api::DbKind::Mapped)
            .await?;
        client
            .db_exec_mut(
                "user1",
                "mydb",
                &[QueryBuilder::insert().nodes().count(1).query().into()],
            )
            .await?;
        client.user_logout().await?;
        client.user_login(ADMIN, ADMIN).await?;
        client.admin_shutdown().await?;
        server.wait().await?;
    }

    server.restart()?;
    wait_for_ready(&client).await?;
    client.user_login("user1", "userxpassword").await?;
    let results = client
        .db_exec(
            "user1",
            "mydb",
            &[QueryBuilder::select().ids(1).query().into()],
        )
        .await?;

    assert_eq!(results.1.len(), 1);
    assert_eq!(results.1[0].result, 1);

    Ok(())
}

async fn reset_admin_password() -> anyhow::Result<()> {
    let mut server = TestServerImpl::new().await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );

    {
        client.user_login(ADMIN, ADMIN).await?;
        client.admin_user_add("user1", "password123").await?;
        client.user_change_password(ADMIN, "lostpassword").await?;
        client.admin_shutdown().await?;
        server.wait().await?;
    }

    let config_file = Path::new(&server.dir).join(CONFIG_FILE);
    let new_config = platform()
        .fs()
        .read_to_string(&config_file)?
        .replace("admin: admin", "admin: NEW_ADMIN");
    platform().fs().write(config_file, new_config)?;

    server.restart()?;
    wait_for_ready(&client).await?;

    client.user_login("NEW_ADMIN", "NEW_ADMIN").await?;
    let list = client.admin_user_list().await;
    client.admin_shutdown().await?;
    server.wait().await?;
    assert_eq!(list?.1.len(), 3);

    Ok(())
}

async fn memory_db_from_backup() -> anyhow::Result<()> {
    let mut server = TestServerImpl::new().await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );
    let owner = "user1";
    let db = "db1";

    {
        client.user_login(ADMIN, ADMIN).await?;
        client.admin_user_add(owner, "password123").await?;
        client.user_login(owner, "password123").await?;
        client.db_add(owner, db, DbKind::Memory).await?;
        client
            .db_exec_mut(
                owner,
                db,
                &[QueryBuilder::insert().nodes().count(1).query().into()],
            )
            .await?;
        let status = client.db_backup(owner, db).await?;
        assert_eq!(status, 201);
        client.user_login(ADMIN, ADMIN).await?;
        client.admin_shutdown().await?;
        server.wait().await?;
    }

    server.restart()?;
    wait_for_ready(&client).await?;
    client.user_login(owner, "password123").await?;

    let result = client
        .db_exec(
            owner,
            db,
            &[QueryBuilder::select().node_count().query().into()],
        )
        .await?
        .1;
    assert_eq!(result[0].result, 1);

    Ok(())
}

async fn large_payload() -> anyhow::Result<()> {
    let config = ConfigImpl {
        bind: String::new(),
        address: String::new(),
        basepath: String::new(),
        static_roots: Vec::new(),
        admin: ADMIN.to_string(),
        log_level: LogLevelFilter::Info,
        log_body_limit: DEFAULT_LOG_BODY_LIMIT,
        request_body_limit: 1024,
        data_dir: SERVER_DATA_DIR.into(),
        pepper_path: String::new(),
        tls_certificate: String::new(),
        tls_key: String::new(),
        tls_root: String::new(),
        cluster_token: "test".to_string(),
        cluster_heartbeat_timeout_ms: 1000,
        cluster_term_timeout_ms: 3000,
        cluster_election_factor_ms: 1000,
        cluster: Vec::new(),
        cluster_max_log_entries: DEFAULT_CLUSTER_MAX_LOG_ENTRIES,
        cluster_max_chunk_size: DEFAULT_CLUSTER_MAX_CHUNK_SIZE,
        cluster_max_append_size: 1024,
        cluster_max_parallel_logs: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PARALLEL_LOGS,
        cluster_rpc_timeout_ms: agdb_api::config_impl::DEFAULT_CLUSTER_RPC_TIMEOUT_MS,
        cluster_hold_timeout_ms: agdb_api::config_impl::DEFAULT_CLUSTER_HOLD_TIMEOUT_MS,
        cluster_max_log_bytes: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_BYTES,
        cluster_max_pending_bytes: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PENDING_BYTES,
        cluster_min_throughput: agdb_api::config_impl::DEFAULT_CLUSTER_MIN_THROUGHPUT,
        cluster_node_id: 0,
        start_time: 0,
        token_expiry_seconds: DEFAULT_TOKEN_EXPIRY_SECONDS,
        storage: agdb::StorageConfig::default(),
        pepper: None,
    };

    let server = TestServerImpl::with_config(config).await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );

    let nums: Vec<u64> = (0..100).collect();
    let nums_too_big: Vec<u64> = (0..1000).collect();
    let db = next_db_name();
    client.user_login(ADMIN, ADMIN).await?;
    client.db_add(ADMIN, &db, DbKind::Memory).await?;

    let err = client
        .db_exec_mut(
            ADMIN,
            &db,
            &[
                QueryBuilder::insert()
                    .nodes()
                    .values([[("data", nums_too_big).into()]])
                    .query()
                    .into(),
                QueryBuilder::select().ids(":0").query().into(),
            ],
        )
        .await
        .unwrap_err();
    assert_eq!(err.status, Some(413));

    let (status, result) = client
        .db_exec_mut(
            ADMIN,
            &db,
            &[
                QueryBuilder::insert()
                    .nodes()
                    .values([[("data", nums.clone()).into()]])
                    .query()
                    .into(),
                QueryBuilder::select().ids(":0").query().into(),
            ],
        )
        .await?;

    assert_eq!(status, 200);
    let data = result[1].elements[0].values[0].value.vec_u64()?;

    assert_eq!(*data, nums);
    Ok(())
}

async fn static_files() -> anyhow::Result<()> {
    let test_dir1 = TestDir::new()?;
    let test_dir2 = TestDir::new()?;

    let config = ConfigImpl {
        bind: String::new(),
        address: String::new(),
        basepath: String::new(),
        static_roots: vec![
            format!(
                "/test:{}",
                platform()
                    .fs()
                    .canonicalize(&test_dir1.dir)?
                    .to_string_lossy()
                    .to_string()
            ),
            format!(
                "/test2/nested:{}",
                platform()
                    .fs()
                    .canonicalize(&test_dir2.dir)?
                    .to_string_lossy()
                    .to_string()
            ),
        ],
        admin: ADMIN.to_string(),
        log_level: LogLevelFilter::Info,
        log_body_limit: DEFAULT_LOG_BODY_LIMIT,
        request_body_limit: DEFAULT_REQUEST_BODY_LIMIT,
        data_dir: SERVER_DATA_DIR.into(),
        pepper_path: String::new(),
        tls_certificate: String::new(),
        tls_key: String::new(),
        tls_root: String::new(),
        cluster_token: "test".to_string(),
        cluster_heartbeat_timeout_ms: 1000,
        cluster_term_timeout_ms: 3000,
        cluster_election_factor_ms: 1000,
        cluster: Vec::new(),
        cluster_max_log_entries: DEFAULT_CLUSTER_MAX_LOG_ENTRIES,
        cluster_max_chunk_size: DEFAULT_CLUSTER_MAX_CHUNK_SIZE,
        cluster_max_append_size: DEFAULT_CLUSTER_MAX_APPEND_SIZE,
        cluster_max_parallel_logs: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PARALLEL_LOGS,
        cluster_rpc_timeout_ms: agdb_api::config_impl::DEFAULT_CLUSTER_RPC_TIMEOUT_MS,
        cluster_hold_timeout_ms: agdb_api::config_impl::DEFAULT_CLUSTER_HOLD_TIMEOUT_MS,
        cluster_max_log_bytes: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_BYTES,
        cluster_max_pending_bytes: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PENDING_BYTES,
        cluster_min_throughput: agdb_api::config_impl::DEFAULT_CLUSTER_MIN_THROUGHPUT,
        cluster_node_id: 0,
        start_time: 0,
        token_expiry_seconds: DEFAULT_TOKEN_EXPIRY_SECONDS,
        storage: agdb::StorageConfig::default(),
        pepper: None,
    };

    let path1 = test_dir1.dir.join("index.html");
    platform().fs().write(path1, "Hello, World!")?;

    let path2 = test_dir2.dir.join("index.html");
    platform().fs().write(path2, "Hello, World2!")?;

    let dir = test_dir1.dir.join("sub");
    platform().fs().create_dir_all(dir)?;
    let path3 = test_dir1.dir.join("sub/index.html");
    platform().fs().write(path3, "Hello, World3!")?;

    let server = TestServerImpl::with_config(config).await?;

    let url = format!("{}/test/index.html", server.address);
    let content = send(reqwest_client().get(url))
        .await?
        .text_lossy()
        .into_owned();
    assert_eq!(content, "Hello, World!");

    let url = format!("{}/test2/nested/index.html", server.address);
    let content = send(reqwest_client().get(url))
        .await?
        .text_lossy()
        .into_owned();
    assert_eq!(content, "Hello, World2!");

    let url = format!("{}/test/sub/index.html", server.address);
    let content = send(reqwest_client().get(url))
        .await?
        .text_lossy()
        .into_owned();
    assert_eq!(content, "Hello, World3!");

    Ok(())
}

async fn static_files_with_basepath() -> anyhow::Result<()> {
    let test_dir1 = TestDir::new()?;
    let test_dir2 = TestDir::new()?;

    let config = ConfigImpl {
        bind: String::new(),
        address: String::new(),
        basepath: "/some_basepath".to_string(),
        static_roots: vec![
            format!(
                "/test:{}",
                platform()
                    .fs()
                    .canonicalize(&test_dir1.dir)?
                    .to_string_lossy()
                    .to_string()
            ),
            format!(
                "/test2/nested:{}",
                platform()
                    .fs()
                    .canonicalize(&test_dir2.dir)?
                    .to_string_lossy()
                    .to_string()
            ),
        ],
        admin: ADMIN.to_string(),
        log_level: LogLevelFilter::Info,
        log_body_limit: DEFAULT_LOG_BODY_LIMIT,
        request_body_limit: DEFAULT_REQUEST_BODY_LIMIT,
        data_dir: SERVER_DATA_DIR.into(),
        pepper_path: String::new(),
        tls_certificate: String::new(),
        tls_key: String::new(),
        tls_root: String::new(),
        cluster_token: "test".to_string(),
        cluster_heartbeat_timeout_ms: 1000,
        cluster_term_timeout_ms: 3000,
        cluster_election_factor_ms: 1000,
        cluster: Vec::new(),
        cluster_max_log_entries: DEFAULT_CLUSTER_MAX_LOG_ENTRIES,
        cluster_max_chunk_size: DEFAULT_CLUSTER_MAX_CHUNK_SIZE,
        cluster_max_append_size: DEFAULT_CLUSTER_MAX_APPEND_SIZE,
        cluster_max_parallel_logs: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PARALLEL_LOGS,
        cluster_rpc_timeout_ms: agdb_api::config_impl::DEFAULT_CLUSTER_RPC_TIMEOUT_MS,
        cluster_hold_timeout_ms: agdb_api::config_impl::DEFAULT_CLUSTER_HOLD_TIMEOUT_MS,
        cluster_max_log_bytes: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_BYTES,
        cluster_max_pending_bytes: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PENDING_BYTES,
        cluster_min_throughput: agdb_api::config_impl::DEFAULT_CLUSTER_MIN_THROUGHPUT,
        cluster_node_id: 0,
        start_time: 0,
        token_expiry_seconds: DEFAULT_TOKEN_EXPIRY_SECONDS,
        storage: agdb::StorageConfig::default(),
        pepper: None,
    };

    let path1 = test_dir1.dir.join("index.html");
    platform().fs().write(path1, "Hello, World!")?;

    let path2 = test_dir2.dir.join("index.html");
    platform().fs().write(path2, "Hello, World2!")?;

    let dir = test_dir1.dir.join("sub");
    platform().fs().create_dir_all(dir)?;
    let path3 = test_dir1.dir.join("sub/index.html");
    platform().fs().write(path3, "Hello, World3!")?;

    let server = TestServerImpl::with_config(config).await?;

    let url = format!("{}/test/index.html", server.address);
    let content = send(reqwest_client().get(url))
        .await?
        .text_lossy()
        .into_owned();
    assert_eq!(content, "Hello, World!");

    let url = format!("{}/test2/nested/index.html", server.address);
    let content = send(reqwest_client().get(url))
        .await?
        .text_lossy()
        .into_owned();
    assert_eq!(content, "Hello, World2!");

    let url = format!("{}/test/sub/index.html", server.address);
    let content = send(reqwest_client().get(url))
        .await?
        .text_lossy()
        .into_owned();
    assert_eq!(content, "Hello, World3!");

    Ok(())
}

async fn missing() -> Result<(), TestError> {
    let server = TestServer::new().await?;
    let client = reqwest_client();
    let status = send(client.get(server.full_url("/missing"))).await?.status;
    assert_eq!(status, 404);
    Ok(())
}

async fn openapi() -> Result<(), TestError> {
    let server = TestServer::new().await?;
    let client = reqwest_client();
    let status = send(client.get(server.full_url("/openapi.json")))
        .await?
        .status;
    assert_eq!(status, 200);
    Ok(())
}

async fn harness_usage() -> Result<(), TestError> {
    // GIVEN
    let command = Command::new(env!("CARGO_BIN_EXE_agdb_harness"));

    // WHEN
    let error = platform().process().run_async(&command).await.unwrap_err();

    // THEN
    let output = error.command_output().unwrap();
    assert_eq!(output.status, Some(2));
    assert!(output.stderr_str()?.contains("Usage: agdb_harness"));
    Ok(())
}

async fn failed_start(config: &ConfigImpl, files: &[(&str, &[u8])]) -> Result<String, TestError> {
    let fixture = TestDir::new()?;
    let fs = platform().fs();
    for (name, bytes) in files {
        let file = fixture.dir.join(name);
        fs.create_dir_all(file.parent().unwrap())?;
        fs.write(file, bytes)?;
    }
    fs.write(
        fixture.dir.join(CONFIG_FILE),
        agdb_api::config_impl::config_to_str(config),
    )?;
    let mut command = Command::new(env!("CARGO_BIN_EXE_agdb_server"));
    command.current_dir(&fixture.dir);
    let error = platform()
        .process()
        .run_async(command.timeout(std::time::Duration::from_secs(10)))
        .await
        .unwrap_err();
    let output = error.command_output().unwrap();
    assert_eq!(output.status, Some(1), "{output:?}");
    Ok(output.stderr_str()?.to_owned())
}

#[cfg(unix)]
async fn sigterm_shuts_the_server_down_gracefully() -> Result<(), TestError> {
    signal_shuts_the_server_down_gracefully("-TERM").await
}

#[cfg(unix)]
async fn sigint_shuts_the_server_down_gracefully() -> Result<(), TestError> {
    signal_shuts_the_server_down_gracefully("-INT").await
}

#[cfg(unix)]
async fn signal_shuts_the_server_down_gracefully(signal: &str) -> Result<(), TestError> {
    // GIVEN
    let fixture = TestDir::new()?;
    let config = with_free_port(default_config())?;
    let config = ConfigImpl {
        address: format!("http://{}", config.bind),
        ..config
    };
    platform().fs().write(
        fixture.dir.join(CONFIG_FILE),
        agdb_api::config_impl::config_to_str(&config),
    )?;
    let mut server = Command::new(env!("CARGO_BIN_EXE_agdb_server"))
        .current_dir(&fixture.dir)
        .stdout(std::process::Stdio::null())
        .spawn()?;
    let client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &config.address,
    );
    wait_for_ready(&client).await?;

    // WHEN
    platform()
        .process()
        .run_async(Command::new("kill").args([signal, &server.id().to_string()]))
        .await?;

    // THEN
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = server.try_wait()? {
            break Some(status);
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = server.kill();
            break None;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert_eq!(
        status.and_then(|status| status.code()),
        Some(0),
        "{status:?}"
    );
    Ok(())
}

fn with_free_port(config: ConfigImpl) -> Result<ConfigImpl, TestError> {
    Ok(ConfigImpl {
        bind: format!("localhost:{}", TestServerImpl::next_port()?),
        ..config
    })
}

async fn startup_rejects_an_invalid_data_directory_cluster_log_or_static_root()
-> Result<(), TestError> {
    let config = with_free_port(default_config())?;
    let data = failed_start(&config, &[(SERVER_DATA_DIR, b"not a directory")]).await?;
    assert!(data.contains(SERVER_DATA_DIR), "{data}");

    let mut corrupt_log = Vec::new();
    for value in [0_u64, 8, 2, 0, u64::MAX] {
        corrupt_log.extend(value.to_le_bytes());
    }
    let log_file = format!("{SERVER_DATA_DIR}/agdb_server.log");
    let log = failed_start(&config, &[(&log_file, &corrupt_log)]).await?;
    assert!(log.contains("storage error"), "{log}");
    assert!(
        log.replace('\\', "/").contains(&format!(
            "{SERVER_DATA_DIR}/agdb_server.log cannot be opened"
        )),
        "{log}"
    );
    let server_db_file = format!("{SERVER_DATA_DIR}/agdb_server.agdb");
    let server_db = failed_start(&config, &[(&server_db_file, &corrupt_log)]).await?;
    assert!(
        server_db
            .replace('\\', "/")
            .contains(&format!("{server_db_file} cannot be opened")),
        "{server_db}"
    );

    let root = failed_start(
        &with_free_port(ConfigImpl {
            static_roots: vec!["invalid-root".into()],
            ..default_config()
        })?,
        &[],
    )
    .await?;
    assert!(root.contains("Invalid static root"), "{root}");

    let held = std::net::TcpListener::bind("127.0.0.1:0")?;
    let info = failed_start(
        &ConfigImpl {
            bind: held.local_addr()?.to_string(),
            ..config
        },
        &[],
    )
    .await?;
    assert!(info.starts_with("agdb_server: "), "{info}");
    Ok(())
}

async fn startup_rejects_an_unreadable_database_catalog() -> Result<(), TestError> {
    // GIVEN
    let fixture = TestDir::new()?;
    let catalog = fixture.dir.join("catalog.agdb");
    let db = agdb::DbFile::new(&catalog.to_string_lossy())?;
    db.exec_mut(QueryBuilder::insert().nodes().aliases("dbs").query())?;
    let junk = db.exec_mut(
        QueryBuilder::insert()
            .nodes()
            .values([[("junk", 1).into()]])
            .query(),
    )?;
    db.exec_mut(QueryBuilder::insert().edges().from("dbs").to(junk).query())?;
    drop(db);
    let catalog = platform().fs().read(&catalog)?;
    let catalog_file = format!("{SERVER_DATA_DIR}/agdb_server.agdb");

    // WHEN
    let error = failed_start(
        &with_free_port(default_config())?,
        &[(&catalog_file, &catalog)],
    )
    .await?;

    // THEN
    assert!(error.contains("Key 'db' not found"), "{error}");
    Ok(())
}

async fn startup_serves_an_unopenable_database_as_unavailable() -> anyhow::Result<()> {
    // GIVEN
    let mut server = TestServerImpl::new().await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );
    client.user_login(ADMIN, ADMIN).await?;
    client.admin_db_add(ADMIN, "blocked", DbKind::File).await?;
    client.admin_db_add(ADMIN, "open", DbKind::File).await?;
    client.admin_shutdown().await?;
    server.wait().await?;
    let blocked = Path::new(&server.dir)
        .join(SERVER_DATA_DIR)
        .join(ADMIN)
        .join("blocked");
    platform().fs().remove_file(&blocked)?;
    platform().fs().create_dir_all(blocked.join("file"))?;

    // WHEN
    server.restart()?;
    wait_for_ready(&client).await?;
    client.user_login(ADMIN, ADMIN).await?;

    // THEN
    let count = [QueryBuilder::select().node_count().query().into()];
    let error = client
        .admin_db_exec(ADMIN, "blocked", &count)
        .await
        .unwrap_err();
    assert_eq!(error.status, Some(503), "{}", error.description);
    assert!(
        error.description.contains("blocked"),
        "{}",
        error.description
    );
    assert_eq!(client.admin_db_exec(ADMIN, "open", &count).await?.0, 200);
    Ok(())
}

#[cfg(feature = "tls")]
async fn startup_rejects_missing_or_malformed_tls_files_and_unavailable_bind_addresses()
-> Result<(), TestError> {
    let mut config = ConfigImpl {
        bind: "127.0.0.1:0".into(),
        address: "https://localhost:3000".into(),
        tls_certificate: "server.pem".into(),
        tls_key: "server.key".into(),
        log_level: LogLevelFilter::Debug,
        ..default_config()
    };
    let info = failed_start(&config, &[]).await?;
    assert!(info.contains("server.pem"), "{info}");

    let certificate = include_bytes!("../test_cert.pem");
    let info = failed_start(&config, &[("server.pem", certificate)]).await?;
    assert!(info.contains("server.key"), "{info}");

    let info = failed_start(
        &config,
        &[("server.pem", certificate), ("server.key", b"not a key")],
    )
    .await?;
    assert!(info.contains("key"), "{info}");

    let files: [(&str, &[u8]); 2] = [
        ("server.pem", certificate),
        ("server.key", include_bytes!("../test_cert.key.pem")),
    ];
    config.bind = "no-port".into();
    let invalid = failed_start(&config, &files).await?;
    assert!(invalid.starts_with("agdb_server: "), "{invalid}");
    let held = std::net::TcpListener::bind("127.0.0.1:0")?;
    config.bind = held.local_addr()?.to_string();
    let occupied = failed_start(&config, &files).await?;
    assert!(occupied.starts_with("agdb_server: "), "{occupied}");
    Ok(())
}

async fn admin_db_missing_owner() -> Result<(), TestError> {
    // GIVEN
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    let api = &mut server.api;
    api.user_login(ADMIN, ADMIN).await?;

    // WHEN
    let errors = [
        ("audit", api.admin_db_audit(owner, db).await.unwrap_err()),
        (
            "trim",
            api.admin_db_audit_trim(owner, db, 1).await.unwrap_err(),
        ),
        ("backup", api.admin_db_backup(owner, db).await.unwrap_err()),
        (
            "clear",
            api.admin_db_clear(owner, db, DbResource::All)
                .await
                .unwrap_err(),
        ),
        (
            "convert",
            api.admin_db_convert(owner, db, DbKind::Memory)
                .await
                .unwrap_err(),
        ),
        (
            "copy",
            api.admin_db_copy(owner, db, ADMIN, "copy")
                .await
                .unwrap_err(),
        ),
        (
            "restore",
            api.admin_db_restore(owner, db).await.unwrap_err(),
        ),
        (
            "rollback",
            api.admin_db_rollback(owner, db).await.unwrap_err(),
        ),
    ];

    // THEN
    for (operation, error) in errors {
        assert_eq!(error.status, Some(404), "{operation}: {error}");
        assert!(error.description.contains(owner), "{operation}: {error}");
    }
    Ok(())
}

pub(super) const TESTS: &[Test] = tests![
    shutdown_bad_token,
    config_reuse,
    db_list_after_shutdown,
    db_list_after_shutdown_corrupted_data,
    location_change_after_restart,
    reset_admin_password,
    memory_db_from_backup,
    large_payload,
    static_files,
    static_files_with_basepath,
    missing,
    openapi,
    harness_usage,
    #[cfg(unix)]
    sigterm_shuts_the_server_down_gracefully,
    #[cfg(unix)]
    sigint_shuts_the_server_down_gracefully,
    startup_rejects_an_invalid_data_directory_cluster_log_or_static_root,
    startup_rejects_an_unreadable_database_catalog,
    startup_serves_an_unopenable_database_as_unavailable,
    #[cfg(feature = "tls")]
    startup_rejects_missing_or_malformed_tls_files_and_unavailable_bind_addresses,
    admin_db_missing_owner,
];
