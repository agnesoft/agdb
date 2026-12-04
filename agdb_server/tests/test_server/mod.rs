#[path = "../../src/bin/agdb_harness/cluster.rs"]
mod cluster;
#[path = "../../src/bin/agdb_harness/server.rs"]
mod server;
pub mod test_cluster;
pub mod test_dir;
#[path = "../../src/bin/agdb_harness/test_error.rs"]
pub mod test_error;

pub use server::ADMIN;
pub use server::CONFIG_FILE;
pub use server::SERVER_DATA_DIR;
pub use server::TestServerImpl;
pub use server::api_for_test;
#[cfg(feature = "studio")]
pub use server::default_config;
pub use server::env_var;
pub use server::platform;
pub use server::reqwest_client;
pub use server::test_agent_name;

use agdb_api::AgdbApi;
use agdb_api::QueryAudit;
use agdb_api::ReqwestClient;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_ENTRIES;
use agplatform::Env;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::Request;
use agplatform::RequestOutput;
use server::READY_POLL_INTERVAL;
use server::START_TIMEOUT;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU16;
use std::sync::atomic::Ordering;
use test_error::TestError;

static COUNTER: AtomicU16 = AtomicU16::new(1);
static SHARED: OnceLock<Shared> = OnceLock::new();

struct Shared {
    address: String,
    data_dir: String,
    cluster_addresses: Vec<String>,
    cluster_data_dirs: Vec<String>,
}

/// Starts the server and the cluster the tests share, they run until the
/// returned nodes are dropped.
pub async fn start() -> Result<Vec<TestServerImpl>, TestError> {
    let server = TestServerImpl::new().await?;
    let cluster = cluster::start_cluster(3, false, DEFAULT_CLUSTER_MAX_LOG_ENTRIES).await?;

    SHARED
        .set(Shared {
            address: server.address.clone(),
            data_dir: server.data_dir.clone(),
            cluster_addresses: cluster.iter().map(|node| node.address.clone()).collect(),
            cluster_data_dirs: cluster.iter().map(|node| node.data_dir.clone()).collect(),
        })
        .map_err(|_| TestError::new("the shared server is already started"))?;

    Ok(std::iter::once(server).chain(cluster).collect())
}

fn shared() -> &'static Shared {
    SHARED
        .get()
        .expect("the runner starts the shared server before the tests")
}

/// The shared server of the test run.
pub struct TestServer {
    pub data_dir: String,
    pub api: AgdbApi<ReqwestClient>,
}

impl TestServer {
    pub async fn new() -> Result<Self, TestError> {
        Ok(Self {
            data_dir: shared().data_dir.clone(),
            api: api_for_test(&shared().address),
        })
    }

    #[cfg(feature = "studio")]
    pub fn url(&self, uri: &str) -> String {
        format!("{}{uri}", self.api.address())
    }

    pub fn full_url(&self, uri: &str) -> String {
        self.api.base_url().to_string() + uri
    }
}

impl TestServerImpl {
    pub async fn new() -> Result<Self, TestError> {
        Self::with_config(server::default_config()).await
    }

    pub fn restart(&mut self) -> Result<(), TestError> {
        self.process = Some(server::ServerProcess::spawn(&self.dir)?);
        Ok(())
    }

    pub async fn wait(&mut self) -> Result<(), TestError> {
        if let Some(p) = self.process.as_mut() {
            p.wait().await;
        }

        Ok(())
    }
}

pub fn api_with_agent(address: &str, agent: &str) -> AgdbApi<ReqwestClient> {
    AgdbApi::new(
        ReqwestClient::with_user_agent(reqwest_client(), agent),
        address,
    )
}

/// Whether `path` exists, `false` when it cannot be checked, like [`Path::exists`].
pub fn exists(path: impl AsRef<Path>) -> bool {
    platform().fs().exists(path).unwrap_or(false)
}

/// Sends `request` through the platform and returns its response whatever its status.
pub async fn send(
    request: agplatform::reqwest::RequestBuilder,
) -> Result<RequestOutput, TestError> {
    match platform().request().send_async(request).await {
        Ok(output) => Ok(output),
        Err(error) => match error.request_output() {
            Some(output) => Ok(output.clone()),
            None => Err(error.into()),
        },
    }
}

pub fn next_user_name() -> String {
    format!(
        "db_user{}_{}",
        platform().env().process_id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    )
}

pub fn next_db_name() -> String {
    format!(
        "db{}_{}",
        platform().env().process_id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    )
}

pub fn audit_dir(data_dir: &str, owner: &str, db: &str) -> String {
    Path::new(data_dir)
        .join(owner)
        .join("audit")
        .join(db)
        .to_string_lossy()
        .to_string()
}

pub fn backup_audit_dir(data_dir: &str, owner: &str, db: &str) -> String {
    Path::new(data_dir)
        .join(owner)
        .join("backups")
        .join(format!("{db}.audit"))
        .to_string_lossy()
        .to_string()
}

pub fn audit_entries(path: &str) -> Result<usize, TestError> {
    let mut entries = 0;
    for file in platform().fs().read_dir(path)? {
        let data = platform().fs().read_to_string(file?.path())?;
        for line in data.lines().filter(|line| !line.is_empty()) {
            serde_json::from_str::<QueryAudit>(line).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("invalid audit json: {e}"),
                )
            })?;
            entries += 1;
        }
    }
    Ok(entries)
}

/// Appends an audit entry with the given `timestamp` to the day file
/// `{day}.log` (`YYYY-MM-DD`) of the audit directory `dir`.
pub fn write_audit_entry(dir: &str, day: &str, timestamp: u64) -> Result<(), TestError> {
    platform().fs().create_dir_all(dir)?;
    let entry = QueryAudit {
        timestamp,
        username: ADMIN.to_string(),
        query: agdb::QueryBuilder::insert().nodes().count(1).query().into(),
    };
    let json = serde_json::to_string(&entry).map_err(|e| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, format!("audit json: {e}"))
    })?;
    let line = format!("{json}\n");
    std::io::Write::write_all(
        &mut platform().fs().open_write_options(
            Path::new(dir).join(format!("{day}.log")),
            agplatform::OpenWriteOptions::new().create().append(),
        )?,
        line.as_bytes(),
    )?;
    Ok(())
}

pub async fn wait_for_ready(api: &AgdbApi<ReqwestClient>) -> Result<(), TestError> {
    let deadline = tokio::time::Instant::now() + START_TIMEOUT;
    loop {
        if api.status().await.is_ok() {
            return Ok(());
        }

        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(READY_POLL_INTERVAL).await;
    }

    Err(TestError::new("Server not ready"))
}
