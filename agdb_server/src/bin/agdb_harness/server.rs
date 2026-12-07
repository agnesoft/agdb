use super::test_error::TestError;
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
use agdb_api::config_impl::config_to_str;
use agplatform::CommandExt as _;
use agplatform::CommandOutput;
use agplatform::Env;
use agplatform::Fs;
use agplatform::OutputStream;
use agplatform::Platform;
use agplatform::PlatformImpl;
use agplatform::Process as _;
use agplatform::Request as _;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use tokio::task::JoinHandle;

pub const ADMIN: &str = "admin";
pub const CONFIG_FILE: &str = "agdb_server.yaml";
pub const SERVER_DATA_DIR: &str = "agdb_server_data";
pub const HOST: &str = "localhost";
const BINARY: &str = "agdb_server";
pub const START_TIMEOUT: Duration = Duration::from_secs(10);
pub const READY_POLL_INTERVAL: Duration = Duration::from_millis(50);
const START_ATTEMPTS: u16 = 3;
const SHUTDOWN_RETRY_TIMEOUT: Duration = Duration::from_millis(100);
const SHUTDOWN_RETRY_ATTEMPTS: u16 = 100;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(30);

pub struct TestServerImpl {
    pub dir: String,
    pub data_dir: String,
    pub address: String,
    pub process: Option<ServerProcess>,
}

/// The platform of the harness and the tests, shared so that it is set up once.
pub fn platform() -> &'static PlatformImpl {
    static PLATFORM: std::sync::OnceLock<PlatformImpl> = std::sync::OnceLock::new();

    PLATFORM.get_or_init(agplatform::platform)
}

/// The value of the environment variable `key`, unset when not Unicode.
pub fn env_var(key: &str) -> Option<String> {
    platform()
        .env()
        .var(key)
        .and_then(|value| value.into_string().ok())
}

fn server_bin(platform: &impl Platform) -> Result<PathBuf, TestError> {
    // test executables are in `<profile>/deps` or, since Rust 1.100, `<profile>/build/<package>/<hash>/out`
    let exe = platform.env().current_exe();
    let name = format!("{BINARY}{}", std::env::consts::EXE_SUFFIX);
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(&name))
        .find(|path| {
            platform
                .fs()
                .metadata(path)
                .is_ok_and(|metadata| metadata.file_type.is_file())
        })
        .ok_or_else(|| {
            TestError::new(format!(
                "{name} not found above {}, build it first: cargo build -p agdb_server",
                exe.display()
            ))
        })
}

/// The runtime of the server processes and their shutdown, which outlives
/// the runtimes of the tests sharing the servers.
fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();

    RUNTIME.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
}

/// A server process run to completion in the background, killed with its
/// process group when dropped or when the harness dies.
pub struct ServerProcess {
    run: Option<JoinHandle<agplatform::Result<CommandOutput>>>,
    exit: Option<String>,
}

impl ServerProcess {
    /// Starts the server binary in `dir`, the server reads its config from there.
    pub fn spawn(dir: &str) -> Result<Self, TestError> {
        server_bin(platform()).map(|binary| Self::spawn_binary(dir, &binary))
    }

    fn spawn_binary(dir: &str, binary: &Path) -> Self {
        let mut command = Command::new(binary);
        command.current_dir(dir);
        let run = command.timeout(Duration::MAX);

        Self {
            run: Some(runtime().spawn(async move {
                let mut sink = |stream: OutputStream, chunk: &[u8]| {
                    let _ = match stream {
                        OutputStream::Stdout => std::io::stdout().write_all(chunk),
                        OutputStream::Stderr => std::io::stderr().write_all(chunk),
                    };
                    Ok(())
                };
                platform()
                    .process()
                    .run_async_with_sink(run, &mut sink)
                    .await
            })),
            exit: None,
        }
    }

    /// How the process exited, `None` while it runs.
    pub async fn try_wait(&mut self) -> Option<String> {
        if self.run.as_ref().is_some_and(JoinHandle::is_finished) {
            self.wait().await;
        }

        self.exit.clone()
    }

    /// Waits for the process to exit and returns how it did.
    pub async fn wait(&mut self) -> String {
        if let Some(run) = self.run.take() {
            self.exit = Some(match run.await {
                Ok(Ok(output)) => exit_description(&output),
                Ok(Err(error)) => error
                    .command_output()
                    .map_or_else(|| error.to_string(), exit_description),
                Err(error) if error.is_cancelled() => "killed".to_string(),
                Err(error) => error.to_string(),
            });
        }

        self.exit.clone().unwrap_or_default()
    }

    /// Kills the process and waits for it to exit.
    pub async fn kill(&mut self) -> String {
        if let Some(run) = &self.run {
            run.abort();
        }

        self.wait().await
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        if let Some(run) = &self.run {
            run.abort();
        }
    }
}

fn exit_description(output: &CommandOutput) -> String {
    match (output.status, output.signal) {
        (Some(status), _) => format!("exit status: {status}"),
        (None, Some(signal)) => format!("signal: {signal}"),
        (None, None) => "no exit status".to_string(),
    }
}

pub fn server_dir(port: &str) -> PathBuf {
    platform()
        .env()
        .tmp_dir()
        .join(format!("{BINARY}.{port}.test"))
}

pub fn test_agent_name() -> String {
    agent_name(env_var("NEXTEST_TEST_NAME"), std::thread::current().name())
}

fn agent_name(test_name: Option<String>, thread_name: Option<&str>) -> String {
    test_name
        .filter(|name| !name.is_empty())
        .or_else(|| {
            thread_name
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "agdb_api_test".to_string())
}

pub fn api_for_test(address: &str) -> AgdbApi<ReqwestClient> {
    AgdbApi::new(
        ReqwestClient::with_user_agent(reqwest_client(), test_agent_name()),
        address,
    )
}

#[cfg(feature = "tls")]
pub fn root_ca() -> agplatform::reqwest::Certificate {
    static ROOT_CA: std::sync::OnceLock<agplatform::reqwest::Certificate> =
        std::sync::OnceLock::new();

    ROOT_CA
        .get_or_init(|| {
            let manifest_dir = env_var("CARGO_MANIFEST_DIR").unwrap();
            let root_ca_buf = platform()
                .fs()
                .read(format!("{manifest_dir}/tests/test_root_ca.pem"))
                .unwrap();
            agplatform::reqwest::Certificate::from_pem(&root_ca_buf).unwrap()
        })
        .clone()
}

#[cfg(feature = "tls")]
pub fn reqwest_client() -> agplatform::reqwest::Client {
    platform()
        .request()
        .client_builder()
        .add_root_certificate(root_ca())
        .use_rustls_tls()
        .timeout(CLIENT_TIMEOUT)
        .build()
        .unwrap()
}

#[cfg(not(feature = "tls"))]
pub fn reqwest_client() -> agplatform::reqwest::Client {
    platform()
        .request()
        .client_builder()
        .timeout(CLIENT_TIMEOUT)
        .build()
        .unwrap()
}

pub fn default_config() -> ConfigImpl {
    ConfigImpl {
        bind: String::new(),
        address: String::new(),
        basepath: String::new(),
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
        cluster_min_throughput: agdb_api::config_impl::DEFAULT_CLUSTER_MIN_THROUGHPUT,
        cluster_node_id: 0,
        start_time: 0,
        token_expiry_seconds: DEFAULT_TOKEN_EXPIRY_SECONDS,
        storage: agdb::StorageConfig::default(),
        pepper: None,
    }
}

enum Start {
    Running(Box<TestServerImpl>),
    Exited(String),
}

impl TestServerImpl {
    /// Without an address in the `config` the server gets a free port, and
    /// another one if it exits before it answers (e.g. the port was taken).
    pub async fn with_config(config: ConfigImpl) -> Result<Self, TestError> {
        Self::with_port_allocator(config, Self::next_port).await
    }

    async fn with_port_allocator(
        mut config: ConfigImpl,
        next_port: fn() -> Result<u16, TestError>,
    ) -> Result<Self, TestError> {
        let pick_port = config.address.is_empty();

        for _ in 0..START_ATTEMPTS {
            if pick_port {
                let port = next_port()?;
                config.bind = format!("{HOST}:{port}");
                config.address = format!("http://{HOST}:{port}");
            }

            match Self::start(&config, START_TIMEOUT).await? {
                Start::Running(server) => return Ok(*server),
                Start::Exited(status) if pick_port => {
                    println!(
                        "Server '{}' exited ({status}), retrying",
                        config.server_url()
                    );
                }
                Start::Exited(status) => {
                    return Err(TestError::new(format!(
                        "Server '{}' exited ({status}) before it answered",
                        config.server_url()
                    )));
                }
            }
        }

        Err(TestError::new(format!(
            "Server exited {START_ATTEMPTS} times before it answered"
        )))
    }

    /// The status of a server answering on a port that its process does not
    /// hold comes from another server, so the process must still run.
    async fn start(config: &ConfigImpl, timeout: Duration) -> Result<Start, TestError> {
        let dir = server_dir(config.address.split(':').next_back().unwrap())
            .to_string_lossy()
            .to_string();
        let data_dir = Path::new(&dir)
            .join(SERVER_DATA_DIR)
            .to_string_lossy()
            .to_string();

        let mut process = Self::prepare_directory(platform().fs(), Path::new(&dir), config)
            .and_then(|()| ServerProcess::spawn(&dir))?;

        let api_address = config.server_url();

        let api = api_for_test(&api_address);

        let deadline = tokio::time::Instant::now() + timeout;
        let failed_start = match Self::wait_ready(&api, &mut process, deadline).await {
            Ok(None) => {
                return Ok(Start::Running(Box::new(Self {
                    dir,
                    data_dir,
                    address: api_address,
                    process: Some(process),
                })));
            }
            Ok(Some(exit)) => Ok(Start::Exited(exit)),
            Err(status) => Err(TestError::new(format!(
                "Server '{api_address}' did not become ready: {status}"
            ))),
        };

        process.kill().await;
        Self::remove_dir_if_exists(platform().fs(), Path::new(&dir)).and(failed_start)
    }

    async fn wait_ready(
        api: &AgdbApi<ReqwestClient>,
        process: &mut ServerProcess,
        deadline: tokio::time::Instant,
    ) -> Result<Option<String>, String> {
        loop {
            let status = tokio::time::timeout_at(deadline, api.status()).await;

            if let Some(exit) = process.try_wait().await {
                return Ok(Some(exit));
            }

            if matches!(status, Ok(Ok(200))) {
                return Ok(None);
            }

            if tokio::time::Instant::now() >= deadline {
                return Err(format!("{status:?}"));
            }
            tokio::time::sleep_until(
                (tokio::time::Instant::now() + READY_POLL_INTERVAL).min(deadline),
            )
            .await;
        }
    }

    /// A port the OS reports free, never the same twice in this process.
    pub fn next_port() -> Result<u16, TestError> {
        static PORTS: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());

        Self::reserve_port(&PORTS, || {
            std::net::TcpListener::bind((HOST, 0))
                .and_then(|listener| listener.local_addr())
                .map(|address| address.port())
        })
    }

    fn reserve_port(
        ports: &Mutex<BTreeSet<u16>>,
        mut ephemeral_port: impl FnMut() -> std::io::Result<u16>,
    ) -> Result<u16, TestError> {
        loop {
            let port = ephemeral_port()?;

            if free_on_loopback(port)
                && ports
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(port)
            {
                return Ok(port);
            }
        }
    }

    async fn shutdown_server(
        mut process: ServerProcess,
        address: String,
        retry_attempts: u16,
    ) -> Result<(), TestError> {
        if process.try_wait().await.is_some() {
            return Ok(());
        }

        let mut admin = HashMap::<&str, String>::new();
        admin.insert("username", ADMIN.to_string());
        admin.insert("password", ADMIN.to_string());

        let client = reqwest_client();

        let login = client
            .post(format!("{address}/api/v1/user/login"))
            .json(&admin)
            .timeout(CLIENT_TIMEOUT);
        let token: String =
            serde_json::from_slice(&platform().request().send_async(login).await?.body)?;
        let shutdown = client
            .post(format!("{address}/api/v1/admin/shutdown"))
            .timeout(CLIENT_TIMEOUT)
            .bearer_auth(token);
        platform().request().send_async(shutdown).await?;
        // WHY: graceful shutdown waits for connections to close.
        drop(client);

        for _ in 0..retry_attempts {
            if process.try_wait().await.is_some() {
                return Ok(());
            }
            tokio::time::sleep(SHUTDOWN_RETRY_TIMEOUT).await;
        }

        process.kill().await;

        Ok(())
    }

    fn prepare_directory(fs: &impl Fs, dir: &Path, config: &ConfigImpl) -> Result<(), TestError> {
        Self::remove_dir_if_exists(fs, dir)?;
        fs.create_dir(dir)?;
        fs.write(dir.join(CONFIG_FILE), config_to_str(config))?;
        Ok(())
    }

    fn remove_dir_if_exists(fs: &impl Fs, dir: &Path) -> Result<(), TestError> {
        if fs.exists(dir)? {
            fs.remove_dir_all(dir)?;
        }

        Ok(())
    }
}

impl Drop for TestServerImpl {
    fn drop(&mut self) {
        if let Some(p) = self.process.take() {
            let address = self.address.clone();
            let dir = self.dir.clone();

            let f = runtime().spawn(async move {
                let _ = Self::shutdown_server(p, address, SHUTDOWN_RETRY_ATTEMPTS)
                    .await
                    .inspect_err(|e| println!("{e:?}"));
            });

            for _ in 0..SHUTDOWN_RETRY_ATTEMPTS {
                if f.is_finished() {
                    break;
                }

                std::thread::sleep(SHUTDOWN_RETRY_TIMEOUT);
            }

            let _ = Self::remove_dir_if_exists(platform().fs(), Path::new(&dir))
                .inspect_err(|e| println!("{e:?}"));
        }
    }
}

// WHY: `localhost` resolves to both families, another process may hold the port on the one not probed.
fn free_on_loopback(port: u16) -> bool {
    [
        std::net::IpAddr::from(std::net::Ipv4Addr::LOCALHOST),
        std::net::IpAddr::from(std::net::Ipv6Addr::LOCALHOST),
    ]
    .into_iter()
    .all(|ip| match std::net::TcpListener::bind((ip, port)) {
        Ok(_) => true,
        Err(e) => e.kind() == std::io::ErrorKind::AddrNotAvailable,
    })
}

#[cfg(test)]
mod tests {
    mod agent_name {
        #[test]
        fn agent_name_should_prefer_the_test_name_and_fall_back_to_the_thread_or_default() {
            use super::super::agent_name;
            assert_eq!(agent_name(Some("test".into()), Some("thread")), "test");
            assert_eq!(agent_name(Some(String::new()), Some("thread")), "thread");
            assert_eq!(agent_name(None, Some("")), "agdb_api_test");
            assert_eq!(agent_name(None, None), "agdb_api_test");
        }
    }

    mod exit_description {
        #[test]
        fn exit_description_without_an_exit_code_should_show_the_signal_when_available() {
            use super::super::*;
            let mut output = CommandOutput {
                status: None,
                signal: Some(9),
                ..CommandOutput::default()
            };
            assert_eq!(exit_description(&output), "signal: 9");
            output.signal = None;
            assert_eq!(exit_description(&output), "no exit status");
        }
    }

    mod server_bin {
        #[test]
        fn server_bin_without_a_built_server_should_name_the_executable_and_search_origin() {
            use super::super::*;
            let platform = agplatform::test_platform::test_platform();
            let error = server_bin(&platform).unwrap_err().to_string();
            assert!(error.contains(&format!(
                "{BINARY}{} not found above",
                std::env::consts::EXE_SUFFIX
            )));
            assert!(error.contains(&platform.env().current_exe().display().to_string()));
        }
    }

    mod server_process {
        mod wait {
            #[tokio::test]
            async fn wait_after_a_spawn_failure_should_report_the_cause() {
                use super::super::super::*;
                // GIVEN
                let port = TestServerImpl::next_port().unwrap();
                let directory = server_dir(&format!("{port}.missing"));
                assert!(!platform().fs().exists(&directory).unwrap());

                // WHEN
                let mut process = ServerProcess::spawn(directory.to_str().unwrap()).unwrap();
                let exit = process.wait().await;

                // THEN
                assert!(exit.contains(BINARY), "{exit}");
                assert_eq!(process.try_wait().await.as_deref(), Some(exit.as_str()));
            }

            #[tokio::test]
            async fn wait_after_a_task_panic_should_report_the_join_error() {
                use super::super::super::*;
                // GIVEN
                let run = tokio::spawn(async { panic!("process task failed") });
                let mut process = ServerProcess {
                    run: Some(run),
                    exit: None,
                };

                // WHEN
                let exit = process.wait().await;

                // THEN
                assert!(exit.contains("process task failed"), "{exit}");
            }
        }

        mod kill {
            #[tokio::test]
            async fn kill_should_wait_for_the_process_and_remember_its_exit() {
                use super::super::super::*;

                // GIVEN
                let mut server = TestServerImpl::with_config(default_config()).await.unwrap();
                let process = server.process.as_mut().unwrap();

                // WHEN
                let exit = process.kill().await;

                // THEN
                assert_eq!(exit, "killed");
                assert_eq!(process.try_wait().await.as_deref(), Some("killed"));
                assert_eq!(process.kill().await, exit);
            }
        }
    }

    mod test_server_impl {
        mod prepare_directory {
            #[test]
            fn prepare_directory_with_failed_io_should_report_the_error_and_allow_retry() {
                use super::super::super::*;
                use agplatform::test_platform::test_fs::FsOp;

                // GIVEN
                let dir = Path::new("/server");
                let config = default_config();
                for (operation, path) in [
                    (FsOp::Metadata, dir.to_path_buf()),
                    (FsOp::Remove, dir.to_path_buf()),
                    (FsOp::CreateDir, dir.to_path_buf()),
                    (FsOp::Open, dir.join(CONFIG_FILE)),
                ] {
                    let platform = agplatform::test_platform::test_platform();
                    platform.fs.create_dir(dir).unwrap();
                    let old = dir.join("old");
                    platform.fs.write(&old, "old server").unwrap();
                    platform.fs.set_io_error(
                        operation,
                        &path,
                        std::io::ErrorKind::PermissionDenied,
                    );

                    // WHEN
                    let error =
                        TestServerImpl::prepare_directory(&platform.fs, dir, &config).unwrap_err();

                    // THEN
                    assert!(
                        error.to_string().contains("failure"),
                        "{operation:?}: {error}"
                    );
                    platform.fs.clear_faults();
                    TestServerImpl::prepare_directory(&platform.fs, dir, &config).unwrap();
                    assert!(!platform.fs.exists(old).unwrap());
                    assert_eq!(
                        platform.fs.read_to_string(dir.join(CONFIG_FILE)).unwrap(),
                        config_to_str(&config),
                    );
                }
            }
        }

        mod reserve_port {
            #[test]
            fn reserve_port_should_skip_unavailable_ports_and_report_binding_failure() {
                use super::super::super::*;

                // GIVEN
                let held = std::net::TcpListener::bind((HOST, 0)).unwrap();
                let held_port = held.local_addr().unwrap().port();
                let reserved = TestServerImpl::next_port().unwrap();
                let available = TestServerImpl::next_port().unwrap();
                let ports = Mutex::new(BTreeSet::from([reserved]));
                let reserve = |candidates: Vec<std::io::Result<u16>>| {
                    let mut candidates = candidates.into_iter();
                    TestServerImpl::reserve_port(&ports, || candidates.next().unwrap())
                };

                // WHEN
                let port = reserve(vec![Ok(held_port), Ok(reserved), Ok(available)]).unwrap();

                // THEN
                assert_eq!(port, available);
                assert_eq!(
                    *ports.lock().unwrap(),
                    BTreeSet::from([reserved, available])
                );

                // WHEN
                let error = reserve(vec![Err(std::io::Error::other("no test ports available"))])
                    .unwrap_err();

                // THEN
                assert!(error.to_string().contains("no test ports available"));
                assert_eq!(
                    *ports.lock().unwrap(),
                    BTreeSet::from([reserved, available])
                );
            }
        }

        mod start {
            #[tokio::test]
            async fn start_with_an_unready_status_should_retry_then_stop_and_clean_up() {
                use super::super::super::*;
                use axum::Router;
                use axum::http::StatusCode;
                use axum::routing::get;
                use std::sync::Arc;
                use std::sync::atomic::AtomicUsize;
                use std::sync::atomic::Ordering;

                // GIVEN
                let listener = tokio::net::TcpListener::bind((HOST, 0)).await.unwrap();
                let address = listener.local_addr().unwrap();
                let polls = Arc::new(AtomicUsize::new(0));
                let count = polls.clone();
                let app = Router::new().route(
                    "/api/v1/status",
                    get(move || {
                        count.fetch_add(1, Ordering::Relaxed);
                        async { StatusCode::SERVICE_UNAVAILABLE }
                    }),
                );
                let status_endpoint = tokio::spawn(std::future::IntoFuture::into_future(
                    axum::serve(listener, app),
                ));
                let port = TestServerImpl::next_port().unwrap();
                let config = ConfigImpl {
                    bind: format!("{HOST}:{port}"),
                    address: format!("http://{address}"),
                    ..default_config()
                };

                // WHEN
                let result = TestServerImpl::start(&config, Duration::from_secs(1)).await;
                status_endpoint.abort();

                // THEN
                assert!(polls.load(Ordering::Relaxed) >= 2);
                assert!(
                    result
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("did not become ready")
                );
                assert!(
                    !platform()
                        .fs()
                        .exists(server_dir(&address.port().to_string()))
                        .unwrap()
                );
            }
        }

        mod shutdown_server {
            #[tokio::test]
            async fn shutdown_server_when_the_process_keeps_running_should_cancel_it() {
                use super::super::super::*;
                use axum::Router;
                use axum::routing::post;

                // GIVEN
                let listener = tokio::net::TcpListener::bind((HOST, 0)).await.unwrap();
                let address = format!("http://{}", listener.local_addr().unwrap());
                let accepted = std::sync::Arc::new(tokio::sync::Notify::new());
                let shutdown = accepted.clone();
                let router = Router::new()
                    .route("/api/v1/user/login", post(|| async { "\"token\"" }))
                    .route(
                        "/api/v1/admin/shutdown",
                        post(move || async move {
                            shutdown.notify_one();
                        }),
                    );
                let http = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
                    listener, router,
                )));
                let run = tokio::spawn(std::future::pending());
                let task = run.abort_handle();
                let process = ServerProcess {
                    run: Some(run),
                    exit: None,
                };

                // WHEN
                TestServerImpl::shutdown_server(process, address, 1)
                    .await
                    .unwrap();

                // THEN
                tokio::time::timeout(Duration::from_secs(1), accepted.notified())
                    .await
                    .unwrap();
                assert!(task.is_finished());
                http.abort();
            }

            #[tokio::test]
            async fn shutdown_server_with_an_invalid_login_or_refused_shutdown_should_stop_its_process()
             {
                use super::super::super::*;
                use axum::Router;
                use axum::http::StatusCode;
                use axum::routing::post;

                for (login, expected) in [("invalid", "expected value"), ("\"token\"", "502")] {
                    // GIVEN
                    let listener = tokio::net::TcpListener::bind((HOST, 0)).await.unwrap();
                    let address = format!("http://{}", listener.local_addr().unwrap());
                    let router = Router::new()
                        .route("/api/v1/user/login", post(move || async move { login }))
                        .route(
                            "/api/v1/admin/shutdown",
                            post(|| async { StatusCode::BAD_GATEWAY }),
                        );
                    let http = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
                        listener, router,
                    )));
                    let run = tokio::spawn(std::future::pending());
                    let task = run.abort_handle();
                    let process = ServerProcess {
                        run: Some(run),
                        exit: None,
                    };

                    // WHEN
                    let error = TestServerImpl::shutdown_server(process, address, 1)
                        .await
                        .unwrap_err();

                    // THEN
                    assert!(error.to_string().contains(expected), "{login}: {error}");
                    tokio::time::timeout(Duration::from_secs(1), async {
                        while !task.is_finished() {
                            tokio::task::yield_now().await;
                        }
                    })
                    .await
                    .unwrap();
                    http.abort();
                }
            }
        }

        mod drop {
            #[test]
            fn drop_without_a_process_should_keep_the_directory() {
                use super::super::super::*;

                // GIVEN
                let port = TestServerImpl::next_port().unwrap();
                let directory = server_dir(&port.to_string());
                platform().fs().create_dir(&directory).unwrap();
                let server = TestServerImpl {
                    dir: directory.to_str().unwrap().into(),
                    data_dir: String::new(),
                    address: String::new(),
                    process: None,
                };

                // WHEN
                drop(server);

                // THEN
                assert!(platform().fs().exists(&directory).unwrap());
                platform().fs().remove_dir(&directory).unwrap();
            }

            #[test]
            fn drop_with_failed_shutdown_and_cleanup_should_return() {
                use super::super::super::*;

                // GIVEN
                let port = TestServerImpl::next_port().unwrap();
                let path = server_dir(&port.to_string());
                platform().fs().write(&path, "keep this file").unwrap();
                let server = TestServerImpl {
                    dir: path.to_str().unwrap().into(),
                    data_dir: String::new(),
                    address: "http://[".into(),
                    process: Some(ServerProcess {
                        run: Some(runtime().spawn(std::future::pending())),
                        exit: None,
                    }),
                };

                // WHEN
                drop(server);

                // THEN
                assert_eq!(platform().fs().read(&path).unwrap(), b"keep this file");
                platform().fs().remove_file(&path).unwrap();
            }
        }

        mod with_port_allocator {
            #[tokio::test]
            async fn with_port_allocator_that_cannot_bind_should_report_the_port_error() {
                use super::super::super::*;

                let result = TestServerImpl::with_port_allocator(default_config(), || {
                    Err(TestError::new("no free port"))
                })
                .await;

                assert_eq!(result.err().unwrap().to_string(), "no free port");
            }
        }

        mod with_config {
            #[tokio::test]
            async fn with_config_with_a_file_at_the_server_directory_should_report_the_file_error()
            {
                use super::super::super::*;

                // GIVEN
                let port = TestServerImpl::next_port().unwrap();
                let dir = server_dir(&port.to_string());
                let config = ConfigImpl {
                    bind: format!("{HOST}:{port}"),
                    address: format!("http://{HOST}:{port}"),
                    ..default_config()
                };
                platform().fs().write(&dir, b"existing file").unwrap();

                // WHEN
                let error = TestServerImpl::with_config(config).await.err().unwrap();

                // THEN
                assert!(error.to_string().contains(&format!("{BINARY}.{port}.test")));
                assert_eq!(platform().fs().read(&dir).unwrap(), b"existing file");
                platform().fs().remove_file(dir).unwrap();
            }

            #[tokio::test]
            async fn with_config_with_an_invalid_config_should_fail_after_retrying_ports() {
                use super::super::super::*;

                // GIVEN
                let config = ConfigImpl {
                    token_expiry_seconds: 0,
                    ..default_config()
                };

                // WHEN
                let error = TestServerImpl::with_config(config).await.err().unwrap();

                // THEN
                assert_eq!(
                    error.to_string(),
                    format!("Server exited {START_ATTEMPTS} times before it answered")
                );
            }

            #[tokio::test]
            async fn with_config_with_an_invalid_config_and_explicit_port_should_report_the_exit() {
                use super::super::super::*;

                // GIVEN
                let port = TestServerImpl::next_port().unwrap();
                let config = ConfigImpl {
                    bind: format!("{HOST}:{port}"),
                    address: format!("http://{HOST}:{port}"),
                    token_expiry_seconds: 0,
                    ..default_config()
                };

                // WHEN
                let error = TestServerImpl::with_config(config).await.err().unwrap();

                // THEN
                assert!(
                    error
                        .to_string()
                        .contains("exited (exit status: 1) before it answered")
                );
                assert!(
                    !platform()
                        .fs()
                        .exists(server_dir(&port.to_string()))
                        .unwrap()
                );
            }
        }
    }

    mod free_on_loopback {

        #[test]
        fn free_on_loopback_should_reject_the_port_held_on_either_ip_family() {
            // GIVEN
            let ipv4 = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
            let ipv6 = std::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0));

            for held in std::iter::once(ipv4).chain(ipv6) {
                // WHEN
                let free = super::super::free_on_loopback(held.local_addr().unwrap().port());

                // THEN
                assert!(!free);
            }
        }

        #[test]
        fn free_on_loopback_with_the_port_released_should_be_true() {
            // GIVEN
            let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            // WHEN
            let free = super::super::free_on_loopback(port);
            // THEN
            assert!(free);
        }
    }
}
