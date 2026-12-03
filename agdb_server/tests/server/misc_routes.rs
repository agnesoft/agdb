use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::CONFIG_FILE;
use crate::test_server::SERVER_DATA_DIR;
use crate::test_server::TestServer;
use crate::test_server::TestServerImpl;
use crate::test_server::next_db_name;
use crate::test_server::platform;
use crate::test_server::reqwest_client;
use crate::test_server::send;
use crate::test_server::test_dir::TestDir;
use crate::test_server::test_error::TestError;
use crate::test_server::wait_for_ready;
use agdb::QueryBuilder;
use agdb_api::AgdbApi;
use agdb_api::DbKind;
use agdb_api::LogLevelFilter;
use agdb_api::ReqwestClient;
use agdb_api::config_impl::ConfigImpl;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_APPEND_SIZE;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_CHUNK_SIZE;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_ENTRIES;
use agdb_api::config_impl::DEFAULT_LOG_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_REQUEST_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_TOKEN_EXPIRY_SECONDS;
use agplatform::Fs;
use agplatform::Platform;
#[cfg(feature = "studio")]
use agplatform::Request;
use std::path::Path;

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
    let mut server = TestServerImpl::new().await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );
    client.user_login(ADMIN, ADMIN).await?;
    client.admin_shutdown().await?;
    server.wait().await?;
    server.restart()?;
    wait_for_ready(&client).await?;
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

#[cfg(feature = "studio")]
async fn basepath_test() -> anyhow::Result<()> {
    use agdb_api::config_impl::ConfigImpl;
    use agdb_api::config_impl::DEFAULT_LOG_BODY_LIMIT;
    use agdb_api::config_impl::DEFAULT_REQUEST_BODY_LIMIT;

    let config = ConfigImpl {
        bind: String::new(),
        address: String::new(),
        basepath: "/public".to_string(),
        static_roots: Vec::new(),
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
        cluster_node_id: 0,
        start_time: 0,
        token_expiry_seconds: DEFAULT_TOKEN_EXPIRY_SECONDS,
        storage: agdb::StorageConfig::default(),
        pepper: None,
    };

    let server = TestServerImpl::with_config(config).await?;

    platform()
        .request()
        .send_async(reqwest_client().get(format!("{}/studio", server.address)))
        .await?;

    Ok(())
}

#[cfg(feature = "studio")]
async fn studio_basepath_rewrite_test() -> anyhow::Result<()> {
    use agdb_api::config_impl::ConfigImpl;
    use agdb_api::config_impl::DEFAULT_LOG_BODY_LIMIT;
    use agdb_api::config_impl::DEFAULT_REQUEST_BODY_LIMIT;

    let config = ConfigImpl {
        bind: String::new(),
        address: String::new(),
        basepath: "/public".to_string(),
        static_roots: Vec::new(),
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
        cluster_max_chunk_size: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_CHUNK_SIZE,
        cluster_max_append_size: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_APPEND_SIZE,
        cluster_max_parallel_logs: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PARALLEL_LOGS,
        cluster_rpc_timeout_ms: agdb_api::config_impl::DEFAULT_CLUSTER_RPC_TIMEOUT_MS,
        cluster_hold_timeout_ms: agdb_api::config_impl::DEFAULT_CLUSTER_HOLD_TIMEOUT_MS,
        cluster_max_log_bytes: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_BYTES,
        cluster_max_pending_bytes: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PENDING_BYTES,
        cluster_node_id: 0,
        start_time: 0,
        token_expiry_seconds: DEFAULT_TOKEN_EXPIRY_SECONDS,
        storage: agdb::StorageConfig::default(),
        pepper: None,
    };

    let server = TestServerImpl::with_config(config).await?;

    let index = platform()
        .request()
        .send_async(reqwest_client().get(format!("{}/studio", server.address)))
        .await?
        .text_lossy()
        .into_owned();

    let mut js_paths: Vec<String> = Vec::new();

    for fragment in index.split("src=\"").skip(1) {
        if let Some(end) = fragment.find('"') {
            let path = &fragment[..end];
            if path.contains("/studio/assets/") && path.ends_with(".js") {
                js_paths.push(path.to_string());
            }
        }
    }

    for fragment in index.split("href=\"").skip(1) {
        if let Some(end) = fragment.find('"') {
            let path = &fragment[..end];
            if path.contains("/studio/assets/") && path.ends_with(".js") {
                js_paths.push(path.to_string());
            }
        }
    }

    assert!(
        !js_paths.is_empty(),
        "no JS asset paths found in served HTML"
    );

    for js_path in &js_paths {
        assert!(
            js_path.starts_with("/public/studio/assets/"),
            "JS path should have basepath prefix: {js_path}"
        );

        let js_url = format!(
            "{}{}",
            server.address,
            js_path.strip_prefix("/public").unwrap_or(js_path)
        );

        let js = platform()
            .request()
            .send_async(reqwest_client().get(js_url))
            .await?
            .text_lossy()
            .into_owned();

        assert!(
            !js.contains("https://localhost:3000"),
            "{js_path} still contains https://localhost:3000"
        );

        assert!(
            !js.contains("http://localhost:3000"),
            "{js_path} still contains http://localhost:3000"
        );

        let bad_studio_prefix = ["\"/studio", "'/studio", "`/studio"]
            .iter()
            .filter_map(|needle| js.match_indices(needle).next())
            .next()
            .map(|(idx, _)| &js[idx..idx + 80.min(js.len().saturating_sub(idx))]);

        assert!(
            bad_studio_prefix.is_none(),
            "{js_path} still contains an unreplaced /studio literal prefix: {:?}",
            bad_studio_prefix
        );
    }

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

#[cfg(feature = "studio")]
async fn studio() -> anyhow::Result<()> {
    let server = TestServer::new().await?;
    platform()
        .request()
        .send_async(reqwest_client().get(server.url("/studio")))
        .await?;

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
    assert_eq!(err.status, 413);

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

pub(super) const TESTS: &[Test] = tests![
    shutdown_bad_token,
    config_reuse,
    db_list_after_shutdown,
    db_list_after_shutdown_corrupted_data,
    #[cfg(feature = "studio")]
    basepath_test,
    #[cfg(feature = "studio")]
    studio_basepath_rewrite_test,
    location_change_after_restart,
    reset_admin_password,
    memory_db_from_backup,
    #[cfg(feature = "studio")]
    studio,
    large_payload,
    static_files,
    static_files_with_basepath,
    missing,
    openapi,
];
