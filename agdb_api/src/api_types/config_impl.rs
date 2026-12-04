use crate::LogLevelFilter;
use agdb::StorageConfig;

pub const SALT_LEN: usize = 16;
pub const DEFAULT_LOG_BODY_LIMIT: u64 = 10 * 1024;
pub const DEFAULT_REQUEST_BODY_LIMIT: u64 = 10 * 1024 * 1024;
pub const DEFAULT_TOKEN_EXPIRY_SECONDS: u64 = 3600;
pub const MIN_TOKEN_EXPIRY_SECONDS: u64 = 60;
pub const MAX_TOKEN_EXPIRY_SECONDS: u64 = 86400;
pub const DEFAULT_CLUSTER_MAX_LOG_ENTRIES: u64 = 1000;
pub const DEFAULT_CLUSTER_MAX_CHUNK_SIZE: u64 = 4 * 1024 * 1024;
pub const DEFAULT_CLUSTER_MAX_APPEND_SIZE: u64 = 4 * 1024 * 1024;
pub const DEFAULT_CLUSTER_MAX_PARALLEL_LOGS: u64 = 64;
pub const DEFAULT_CLUSTER_RPC_TIMEOUT_MS: u64 = 2000;
pub const DEFAULT_CLUSTER_HOLD_TIMEOUT_MS: u64 = 300_000;
pub const DEFAULT_CLUSTER_MAX_LOG_BYTES: u64 = 1024 * 1024 * 1024;
pub const DEFAULT_CLUSTER_MAX_PENDING_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_CLUSTER_MIN_THROUGHPUT: u64 = 32 * 1024;

#[derive(Debug)]
pub struct ConfigImpl {
    pub bind: String,
    pub address: String,
    pub basepath: String,
    pub static_roots: Vec<String>,
    pub admin: String,
    pub log_level: LogLevelFilter,
    pub log_body_limit: u64,
    pub request_body_limit: u64,
    pub data_dir: String,
    pub pepper_path: String,
    pub tls_certificate: String,
    pub tls_key: String,
    pub tls_root: String,
    pub cluster_token: String,
    pub cluster_heartbeat_timeout_ms: u64,
    pub cluster_term_timeout_ms: u64,
    pub cluster_election_factor_ms: u64,
    pub cluster: Vec<String>,
    pub cluster_max_log_entries: u64,
    pub cluster_max_chunk_size: u64,
    pub cluster_max_append_size: u64,
    pub cluster_max_parallel_logs: u64,
    pub cluster_rpc_timeout_ms: u64,
    pub cluster_hold_timeout_ms: u64,
    pub cluster_max_log_bytes: u64,
    pub cluster_max_pending_bytes: u64,
    pub cluster_min_throughput: u64,
    pub cluster_node_id: usize,
    pub start_time: u64,
    pub token_expiry_seconds: u64,
    pub storage: StorageConfig,
    pub pepper: Option<[u8; SALT_LEN]>,
}

impl ConfigImpl {
    pub fn server_url(&self) -> String {
        format!("{}{}", self.address, self.basepath)
    }
}

pub fn config_to_str(config: &ConfigImpl) -> String {
    let mut buffer = String::new();
    buffer.push_str(&format!("bind: {}\n", config.bind));
    buffer.push_str(&format!("address: {}\n", config.address));
    buffer.push_str(&format!("basepath: {}\n", config.basepath));
    buffer.push_str(&format!(
        "static_roots: {}\n",
        config.static_roots.join(", ")
    ));
    buffer.push_str(&format!("admin: {}\n", config.admin));
    buffer.push_str(&format!("log_level: {}\n", config.log_level));
    buffer.push_str(&format!("log_body_limit: {}\n", config.log_body_limit));
    buffer.push_str(&format!(
        "request_body_limit: {}\n",
        config.request_body_limit
    ));
    buffer.push_str(&format!("data_dir: {}\n", config.data_dir));
    buffer.push_str(&format!("pepper_path: {}\n", config.pepper_path));
    buffer.push_str(&format!("tls_certificate: {}\n", config.tls_certificate));
    buffer.push_str(&format!("tls_key: {}\n", config.tls_key));
    buffer.push_str(&format!("tls_root: {}\n", config.tls_root));
    buffer.push_str(&format!("cluster_token: {}\n", config.cluster_token));

    buffer.push_str(&format!(
        "cluster_heartbeat_timeout_ms: {}\n",
        config.cluster_heartbeat_timeout_ms
    ));
    buffer.push_str(&format!(
        "cluster_term_timeout_ms: {}\n",
        config.cluster_term_timeout_ms
    ));
    buffer.push_str(&format!(
        "cluster_election_factor_ms: {}\n",
        config.cluster_election_factor_ms
    ));
    buffer.push_str(&format!("cluster: [{}]\n", config.cluster.join(", ")));
    buffer.push_str(&format!(
        "cluster_max_log_entries: {}\n",
        config.cluster_max_log_entries
    ));
    buffer.push_str(&format!(
        "cluster_max_chunk_size: {}\n",
        config.cluster_max_chunk_size
    ));
    buffer.push_str(&format!(
        "cluster_max_append_size: {}\n",
        config.cluster_max_append_size
    ));
    buffer.push_str(&format!(
        "cluster_max_parallel_logs: {}\n",
        config.cluster_max_parallel_logs
    ));
    buffer.push_str(&format!(
        "cluster_rpc_timeout_ms: {}\n",
        config.cluster_rpc_timeout_ms
    ));
    buffer.push_str(&format!(
        "cluster_hold_timeout_ms: {}\n",
        config.cluster_hold_timeout_ms
    ));
    buffer.push_str(&format!(
        "cluster_max_log_bytes: {}\n",
        config.cluster_max_log_bytes
    ));
    buffer.push_str(&format!(
        "cluster_max_pending_bytes: {}\n",
        config.cluster_max_pending_bytes
    ));
    buffer.push_str(&format!(
        "cluster_min_throughput: {}\n",
        config.cluster_min_throughput
    ));
    buffer.push_str(&format!(
        "token_expiry_seconds: {}\n",
        config.token_expiry_seconds
    ));
    buffer.push_str(&format!("sync_mode: {}\n", config.storage.sync_mode));
    buffer.push_str(&format!(
        "overlay_limit: {}\n",
        config.storage.overlay_limit
    ));
    buffer.push_str(&format!(
        "memory_limit: {}\n",
        config.storage.memory_limit.unwrap_or(0)
    ));
    buffer
}
