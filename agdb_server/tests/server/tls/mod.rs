use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::SERVER_DATA_DIR;
use crate::test_server::TestServerImpl;
use crate::test_server::env_var;
use crate::test_server::reqwest_client;
use crate::test_server::test_cluster::create_cluster;
use crate::test_server::test_cluster::wait_for_same_status;
use crate::test_server::wait_for_ready;
use agdb_api::AgdbApi;
use agdb_api::LogLevelFilter;
use agdb_api::ReqwestClient;
use agdb_api::config_impl::ConfigImpl;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_APPEND_SIZE;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_CHUNK_SIZE;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_ENTRIES;
use agdb_api::config_impl::DEFAULT_LOG_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_REQUEST_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_TOKEN_EXPIRY_SECONDS;

async fn https() -> anyhow::Result<()> {
    let port = TestServerImpl::next_port()?;
    let manifest_dir = env_var("CARGO_MANIFEST_DIR")
        .ok_or_else(|| anyhow::anyhow!("CARGO_MANIFEST_DIR is not set"))?;
    let config = ConfigImpl {
        bind: format!(":::{port}"),
        address: format!("https://localhost:{port}"),
        basepath: String::new(),
        static_roots: Vec::new(),
        admin: ADMIN.to_string(),
        log_level: LogLevelFilter::Debug,
        log_body_limit: DEFAULT_LOG_BODY_LIMIT,
        request_body_limit: DEFAULT_REQUEST_BODY_LIMIT,
        data_dir: SERVER_DATA_DIR.into(),
        pepper_path: String::new(),
        tls_certificate: format!("{manifest_dir}/tests/test_cert.pem"),
        tls_key: format!("{manifest_dir}/tests/test_cert.key.pem"),
        tls_root: format!("{manifest_dir}/tests/test_root_ca.pem"),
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

    TestServerImpl::with_config(config).await?;

    Ok(())
}

async fn cluster() -> anyhow::Result<()> {
    let mut servers = create_cluster(3, true).await?;
    let mut leader = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &servers[0].address,
    );
    leader.user_login(ADMIN, ADMIN).await?;
    leader.admin_shutdown().await?;
    servers[0].wait().await?;

    let apis: Vec<AgdbApi<ReqwestClient>> = servers
        .iter()
        .map(|server| {
            AgdbApi::new(
                ReqwestClient::with_client(reqwest_client()),
                &server.address,
            )
        })
        .collect();
    let others: Vec<&AgdbApi<ReqwestClient>> = apis[1..].iter().collect();

    wait_for_same_status(&others).await?;

    servers[0].restart()?;
    wait_for_ready(&leader).await?;

    let all: Vec<&AgdbApi<ReqwestClient>> = apis.iter().collect();

    wait_for_same_status(&all).await?;

    Ok(())
}

pub(super) const TESTS: &[Test] = tests![https, cluster,];
