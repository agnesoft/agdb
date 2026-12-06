use super::server::ADMIN;
use super::server::HOST;
use super::server::SERVER_DATA_DIR;
use super::server::TestServerImpl;
use super::server::api_for_test;
use super::server::env_var;
use super::test_error::TestError;
use agdb_api::AgdbApi;
use agdb_api::ClusterStatus;
use agdb_api::LogLevelFilter;
use agdb_api::ReqwestClient;
use agdb_api::config_impl::ConfigImpl;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_APPEND_SIZE;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_CHUNK_SIZE;
use agdb_api::config_impl::DEFAULT_LOG_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_REQUEST_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_TOKEN_EXPIRY_SECONDS;
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::Instant;

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const TEST_TIMEOUT: Duration = Duration::from_secs(30);
static STARTING: Semaphore = Semaphore::const_new(4);

#[cfg(test)]
pub async fn wait_for_leader(
    api: &AgdbApi<ReqwestClient>,
) -> Result<Vec<ClusterStatus>, TestError> {
    wait_for_leader_until(api, Instant::now() + TEST_TIMEOUT).await
}

async fn wait_for_leader_until(
    api: &AgdbApi<ReqwestClient>,
    deadline: Instant,
) -> Result<Vec<ClusterStatus>, TestError> {
    while Instant::now() < deadline {
        let Ok(status) = tokio::time::timeout_at(deadline, api.cluster_status()).await else {
            break;
        };
        let (_, status) = status?;

        if status.iter().any(|s| s.leader) {
            return Ok(status);
        }

        tokio::time::sleep_until((Instant::now() + POLL_INTERVAL).min(deadline)).await;
    }

    Err(TestError::new("Timed out waiting for a cluster leader"))
}

/// Every node reports all nodes up and the same leader. Right after the start the
/// nodes still learn about each other, so one snapshot of each can disagree.
async fn wait_for_agreement(
    apis: &[&AgdbApi<ReqwestClient>],
) -> Result<Vec<ClusterStatus>, TestError> {
    wait_for_statuses(apis, |status| status.iter().all(|node| node.status)).await
}

pub async fn wait_for_statuses(
    apis: &[&AgdbApi<ReqwestClient>],
    settled: impl Fn(&[ClusterStatus]) -> bool,
) -> Result<Vec<ClusterStatus>, TestError> {
    wait_for_statuses_until(apis, settled, Instant::now() + TEST_TIMEOUT).await
}

async fn wait_for_statuses_until(
    apis: &[&AgdbApi<ReqwestClient>],
    settled: impl Fn(&[ClusterStatus]) -> bool,
    deadline: Instant,
) -> Result<Vec<ClusterStatus>, TestError> {
    if apis.is_empty() {
        return Err(TestError::new("No cluster nodes to query"));
    }

    while Instant::now() < deadline {
        let mut statuses = Vec::with_capacity(apis.len());

        for api in apis {
            statuses.push(wait_for_leader_until(api, deadline).await?);
        }

        if statuses
            .iter()
            .all(|status| *status == statuses[0] && settled(status))
        {
            return Ok(statuses.swap_remove(0));
        }

        tokio::time::sleep_until((Instant::now() + POLL_INTERVAL).min(deadline)).await;
    }

    Err(TestError::new(
        "Timed out waiting for cluster nodes to agree",
    ))
}

fn tls_paths(tls: bool, manifest_dir: Option<String>) -> Result<[String; 3], TestError> {
    if !tls {
        return Ok(Default::default());
    }

    let manifest_dir =
        manifest_dir.ok_or_else(|| TestError::new("CARGO_MANIFEST_DIR is not set"))?;
    Ok([
        format!("{manifest_dir}/tests/test_cert.pem"),
        format!("{manifest_dir}/tests/test_cert.key.pem"),
        format!("{manifest_dir}/tests/test_root_ca.pem"),
    ])
}

fn leader_index<'a>(
    statuses: &[ClusterStatus],
    addresses: impl Iterator<Item = &'a str>,
) -> Result<usize, TestError> {
    let mut addresses = addresses;
    statuses
        .iter()
        .find(|status| status.leader)
        .and_then(|status| addresses.position(|address| address == status.address))
        .ok_or_else(|| TestError::new(format!("Leader is not a started node: {statuses:?}")))
}

pub async fn start_cluster(
    nodes: usize,
    tls: bool,
    max_log_entries: u64,
) -> Result<Vec<TestServerImpl>, TestError> {
    start_cluster_with(
        nodes,
        tls,
        max_log_entries,
        env_var("CARGO_MANIFEST_DIR"),
        TestServerImpl::next_port,
    )
    .await
}

async fn start_cluster_with(
    nodes: usize,
    tls: bool,
    max_log_entries: u64,
    manifest_dir: Option<String>,
    next_port: fn() -> Result<u16, TestError>,
) -> Result<Vec<TestServerImpl>, TestError> {
    let mut configs = Vec::with_capacity(nodes);
    let mut cluster = Vec::with_capacity(nodes);
    let protocol = if tls { "https" } else { "http" };
    let [tls_cert, tls_key, tls_root] = tls_paths(tls, manifest_dir)?;

    for _ in 0..nodes {
        let port = next_port()?;
        let config = ConfigImpl {
            bind: format!("{HOST}:{port}"),
            address: format!("{protocol}://{HOST}:{port}"),
            basepath: "/base".to_string(),
            static_roots: Vec::new(),
            admin: ADMIN.to_string(),
            log_level: LogLevelFilter::Info,
            log_body_limit: DEFAULT_LOG_BODY_LIMIT,
            request_body_limit: DEFAULT_REQUEST_BODY_LIMIT,
            data_dir: SERVER_DATA_DIR.into(),
            pepper_path: String::new(),
            tls_certificate: tls_cert.clone(),
            tls_key: tls_key.clone(),
            tls_root: tls_root.clone(),
            cluster_token: "test".to_string(),
            cluster_heartbeat_timeout_ms: 250,
            cluster_term_timeout_ms: 1000,
            cluster_election_factor_ms: 250,
            cluster: Vec::new(),
            cluster_max_log_entries: max_log_entries,
            cluster_max_chunk_size: DEFAULT_CLUSTER_MAX_CHUNK_SIZE,
            cluster_max_append_size: DEFAULT_CLUSTER_MAX_APPEND_SIZE,
            cluster_max_parallel_logs: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PARALLEL_LOGS,
            cluster_rpc_timeout_ms: 500,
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

        configs.push(config);
        cluster.push(format!("{protocol}://{HOST}:{port}/base"));
    }

    for config in &mut configs {
        config.cluster = cluster.clone();
    }

    start_nodes(configs).await
}

async fn start_nodes(configs: Vec<ConfigImpl>) -> Result<Vec<TestServerImpl>, TestError> {
    let mut servers = Vec::with_capacity(configs.len());
    // Many clusters electing at once starve each other into re-elections, and the
    // tests expect the leader they were given to stay leader.
    let _starting = STARTING
        .acquire()
        .await
        .expect("cluster startup semaphore stays open");

    let started = futures::future::join_all(configs.into_iter().map(TestServerImpl::with_config));
    for server in started.await {
        let server = server?;
        let api = api_for_test(&server.address);
        servers.push((server, api));
    }

    let apis: Vec<&AgdbApi<ReqwestClient>> = servers.iter().map(|server| &server.1).collect();
    // The statuses are sorted by address, not in the order of the nodes.
    let statuses = wait_for_agreement(&apis).await?;
    leader_index(
        &statuses,
        servers.iter().map(|server| server.0.address.as_str()),
    )
    .map(|leader| {
        servers.swap(0, leader);
        servers.into_iter().map(|server| server.0).collect()
    })
}

#[cfg(test)]
mod tests {
    mod tls_paths {
        #[test]
        fn tls_paths_should_only_require_the_manifest_directory_for_tls() {
            use super::super::*;

            assert_eq!(tls_paths(false, None).unwrap(), ["", "", ""]);
            assert_eq!(
                tls_paths(true, None).unwrap_err().to_string(),
                "CARGO_MANIFEST_DIR is not set"
            );
            assert_eq!(
                tls_paths(true, Some("repo".into())).unwrap(),
                [
                    "repo/tests/test_cert.pem",
                    "repo/tests/test_cert.key.pem",
                    "repo/tests/test_root_ca.pem"
                ]
            );
        }
    }

    mod leader_index {
        #[test]
        fn leader_index_should_find_the_leader_in_startup_order_or_report_a_missing_node() {
            use super::super::*;

            let statuses = [ClusterStatus {
                address: "leader".into(),
                leader: true,
                ..Default::default()
            }];
            assert_eq!(
                leader_index(&statuses, ["follower", "leader"].into_iter()).unwrap(),
                1
            );
            assert!(
                leader_index(&statuses, ["follower"].into_iter())
                    .unwrap_err()
                    .to_string()
                    .contains("Leader is not a started node")
            );
        }
    }

    mod wait_for_statuses_until {
        #[tokio::test]
        async fn wait_for_statuses_until_should_retry_unsettled_nodes_until_its_deadline_and_fail_on_errors()
         {
            use super::super::*;
            use axum::http::StatusCode;
            use axum::response::IntoResponse;
            use std::sync::Arc;
            use std::sync::atomic::{AtomicBool, Ordering};

            // GIVEN
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let api = api_for_test(&format!("http://{}", listener.local_addr().unwrap()));
            let (stop, stopped) = tokio::sync::oneshot::channel();
            let fail = Arc::new(AtomicBool::new(false));
            let unavailable = fail.clone();
            let task = tokio::spawn(async move {
                let queried = Arc::new(AtomicBool::new(false));
                let router = axum::Router::new().route(
                    "/api/v1/cluster/status",
                    axum::routing::get(move || {
                        let queried = queried.clone();
                        let unavailable = unavailable.clone();
                        async move {
                            if unavailable.load(Ordering::Relaxed) {
                                return StatusCode::SERVICE_UNAVAILABLE.into_response();
                            }
                            axum::Json(vec![ClusterStatus {
                                leader: queried.swap(true, Ordering::Relaxed),
                                ..Default::default()
                            }])
                            .into_response()
                        }
                    }),
                );
                axum::serve(listener, router)
                    .with_graceful_shutdown(async { stopped.await.unwrap() })
                    .await
            });
            let polls = std::cell::Cell::new(0);
            let settled = |_: &[ClusterStatus]| {
                let count = polls.get() + 1;
                polls.set(count);
                count == 2
            };

            // WHEN
            let leader = wait_for_leader(&api).await.unwrap();
            let agreed =
                wait_for_statuses_until(&[&api], settled, Instant::now() + Duration::from_secs(5))
                    .await
                    .unwrap();

            // THEN
            assert_eq!(polls.get(), 2);
            assert_eq!(agreed, leader);
            assert!(
                wait_for_statuses_until(&[&api], settled, Instant::now())
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("agree")
            );
            assert!(
                wait_for_statuses_until(&[], settled, Instant::now())
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("No cluster nodes")
            );
            assert!(
                wait_for_leader_until(&api, Instant::now())
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("leader")
            );
            fail.store(true, Ordering::Relaxed);
            let unavailable =
                wait_for_statuses_until(&[&api], settled, Instant::now() + Duration::from_secs(5))
                    .await
                    .unwrap_err();
            assert!(unavailable.to_string().contains("503"));
            stop.send(()).unwrap();
            task.await.unwrap().unwrap();
        }
    }

    mod wait_for_leader_until {
        #[tokio::test]
        async fn wait_for_leader_until_with_an_unresponsive_endpoint_should_time_out() {
            use super::super::*;

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let api = api_for_test(&format!("http://{}", listener.local_addr().unwrap()));
            let error = wait_for_leader_until(&api, Instant::now() + Duration::from_millis(100))
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), "Timed out waiting for a cluster leader");
        }
    }

    mod start_cluster {
        #[tokio::test]
        async fn start_cluster_without_any_nodes_should_report_the_missing_nodes() {
            use super::super::*;

            let error = start_cluster(0, false, 1000).await.err().unwrap();

            assert_eq!(error.to_string(), "No cluster nodes to query");
        }

        #[cfg(feature = "tls")]
        #[tokio::test]
        async fn start_cluster_with_a_tls_node_should_find_its_leader() {
            use super::super::*;

            let servers = start_cluster(1, true, 1000).await.unwrap();

            assert!(servers[0].address.starts_with("https://"));
            let api = api_for_test(&servers[0].address);
            let (_, statuses) = api.cluster_status().await.unwrap();
            assert!(statuses[0].status && statuses[0].leader);
        }
    }

    mod start_cluster_with {
        #[tokio::test]
        async fn start_cluster_with_tls_and_no_manifest_directory_should_fail() {
            use super::super::*;

            let result = start_cluster_with(1, true, 1000, None, TestServerImpl::next_port).await;

            assert_eq!(
                result.err().unwrap().to_string(),
                "CARGO_MANIFEST_DIR is not set"
            );
        }

        #[tokio::test]
        async fn start_cluster_with_a_port_allocator_failure_should_fail_before_launch() {
            use super::super::*;

            let result =
                start_cluster_with(1, false, 1000, None, || Err(TestError::new("no free port")))
                    .await;

            assert_eq!(result.err().unwrap().to_string(), "no free port");
        }
    }

    mod start_nodes {
        #[tokio::test]
        async fn start_nodes_with_an_invalid_server_configuration_should_report_its_exit() {
            use super::super::*;

            let port = TestServerImpl::next_port().unwrap();
            let config = ConfigImpl {
                bind: format!("{HOST}:{port}"),
                address: format!("http://{HOST}:{port}"),
                token_expiry_seconds: 0,
                ..super::super::super::server::default_config()
            };

            let result = start_nodes(vec![config]).await;

            assert!(
                result
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("exited (exit status: 1) before it answered")
            );
        }
    }
}
