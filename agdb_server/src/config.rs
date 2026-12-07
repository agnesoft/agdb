use crate::utilities::now_secs;
use crate::utilities::rename_durable;
use crate::utilities::write_synced;
use agdb::StableHash;
use agdb::StorageConfig;
use agdb::SyncMode;
use agdb_api::LogLevelFilter;
use agdb_api::config_impl::ConfigImpl;
use agdb_api::config_impl::DEFAULT_CLUSTER_HOLD_TIMEOUT_MS;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_APPEND_SIZE;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_CHUNK_SIZE;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_BYTES;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_ENTRIES;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PARALLEL_LOGS;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PENDING_BYTES;
use agdb_api::config_impl::DEFAULT_CLUSTER_MIN_THROUGHPUT;
use agdb_api::config_impl::DEFAULT_CLUSTER_RPC_TIMEOUT_MS;
use agdb_api::config_impl::DEFAULT_LOG_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_REQUEST_BODY_LIMIT;
use agdb_api::config_impl::DEFAULT_TOKEN_EXPIRY_SECONDS;
use agdb_api::config_impl::MAX_TOKEN_EXPIRY_SECONDS;
use agdb_api::config_impl::MIN_TOKEN_EXPIRY_SECONDS;
use agdb_api::config_impl::SALT_LEN;
use agplatform::Fs;
use agplatform::Platform;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub(crate) type Config = Arc<ConfigImpl>;

pub(crate) fn new(platform: &impl Platform, config_file: &str) -> Result<Config, String> {
    let fs = platform.fs();
    let start_time = now_secs(platform.clock());

    match fs.read_to_string(config_file) {
        Ok(content) => load(fs, &content, start_time),
        Err(e) if is_not_found(&e) => create_default(fs, config_file, start_time),
        Err(e) => Err(format!(
            "Failed to read the config file '{config_file}': {e}"
        )),
    }
}

fn load(fs: &impl Fs, content: &str, start_time: u64) -> Result<Config, String> {
    let mut config_impl: ConfigImpl = from_str(content)?;

    config_impl.cluster_node_id = config_impl
        .cluster
        .iter()
        .position(|x| x == &config_impl.server_url())
        .unwrap_or_default();

    config_impl.start_time = start_time;

    if !config_impl.pepper_path.is_empty() {
        let pepper_raw = fs.read(&config_impl.pepper_path).map_err(|e| {
            format!(
                "Failed to read the pepper file '{}': {e}",
                config_impl.pepper_path
            )
        })?;
        let pepper = pepper_raw.trim_ascii();

        if pepper.len() != SALT_LEN {
            return Err(format!(
                "invalid pepper length {}, expected {SALT_LEN}",
                pepper.len()
            ));
        }

        config_impl.pepper = Some(
            pepper[0..SALT_LEN]
                .try_into()
                .expect("pepper length should be 16"),
        );
    }

    let config = Config::new(config_impl);

    if !config.cluster.is_empty() && !config.cluster.contains(&config.server_url()) {
        return Err(format!(
            "Cluster does not contain local node: {} ({:?})",
            config.server_url(),
            config.cluster
        ));
    }

    validate_cluster(&config)?;

    Ok(config)
}

pub(crate) fn cluster_config(config: &ConfigImpl) -> crate::cluster::config::Config {
    let index = config
        .cluster
        .iter()
        .position(|url| url == &config.server_url())
        .unwrap_or_default();
    let mut hashed: Vec<String> = config.cluster.clone();
    hashed.sort();
    hashed.push(config.cluster_max_log_entries.to_string());
    hashed.push(agdb::DB_VERSION.to_string());

    crate::cluster::config::Config {
        heartbeat_interval: Duration::from_millis(config.cluster_heartbeat_timeout_ms),
        term_timeout: Duration::from_millis(config.cluster_term_timeout_ms),
        election_factor: Duration::from_millis(config.cluster_election_factor_ms),
        rpc_timeout: Duration::from_millis(config.cluster_rpc_timeout_ms),
        hold_timeout: Duration::from_millis(config.cluster_hold_timeout_ms),
        max_log_entries: config.cluster_max_log_entries,
        max_log_bytes: config.cluster_max_log_bytes,
        max_pending_bytes: config.cluster_max_pending_bytes,
        min_throughput: config.cluster_min_throughput,
        max_append_size: config.cluster_max_append_size,
        chunk_size: config.cluster_max_chunk_size,
        ..crate::cluster::config::Config::new(
            index as u64,
            config.cluster.len().max(1) as u64,
            hashed.stable_hash(),
        )
    }
}

fn validate_cluster(config: &ConfigImpl) -> Result<(), String> {
    let cluster = cluster_config(config);
    cluster
        .validate()
        .map_err(|e| format!("Invalid cluster config: {}", e.0))?;

    if !config.cluster.is_empty() && config.request_body_limit < cluster.max_message_size() {
        return Err(format!(
            "request_body_limit ({}) must be at least the cluster message size ({})",
            config.request_body_limit,
            cluster.max_message_size()
        ));
    }

    Ok(())
}

fn create_default(fs: &impl Fs, config_file: &str, start_time: u64) -> Result<Config, String> {
    let mut config = default_config();
    config.start_time = start_time;

    let temp = format!("{config_file}.tmp");
    write_synced(
        fs,
        Path::new(&temp),
        agdb_api::config_impl::config_to_str(&config).as_bytes(),
    )
    .and_then(|_| rename_durable(fs, Path::new(&temp), Path::new(config_file)))
    .map_err(|e| {
        format!(
            "Failed to write config file '{config_file}': {}",
            e.description
        )
    })?;

    Ok(Config::new(config))
}

fn is_not_found(error: &agplatform::Error) -> bool {
    error
        .source_as::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

pub(crate) fn server_storage(config: &ConfigImpl) -> StorageConfig {
    StorageConfig {
        memory_limit: None,
        ..config.storage
    }
}

pub(crate) fn vec_from_str(value: &str) -> Vec<String> {
    let mut cluster = Vec::new();

    for node in value
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim()
        .split(',')
    {
        let node = node.trim().trim_matches(['\'', '"']);

        if node.is_empty() {
            continue;
        }

        cluster.push(node.to_string());
    }

    cluster
}

pub(crate) fn sync_mode_from_str(value: &str) -> SyncMode {
    match value {
        "commit" => SyncMode::Commit,
        "strict" => SyncMode::Strict,
        _ => SyncMode::None,
    }
}

pub(crate) fn from_str(content: &str) -> Result<ConfigImpl, String> {
    let mut config = default_config();

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim().trim_matches(['\'', '"']);
            let value = if let Some((value, _comment)) = value.rsplit_once("#") {
                value
            } else {
                value
            };
            let value = value.trim().trim_matches(['\'', '"']).trim();

            match key {
                "bind" => config.bind = value.to_string(),
                "address" => config.address = value.to_string(),
                "basepath" => {
                    config.basepath = if value.is_empty() || value.starts_with('/') {
                        value.to_string()
                    } else {
                        format!("/{value}")
                    }
                    .trim_end_matches('/')
                    .to_string()
                }
                "static_roots" => config.static_roots = vec_from_str(value),
                "admin" => config.admin = value.to_string(),
                "log_level" => config.log_level = value.try_into()?,
                "log_body_limit" => {
                    config.log_body_limit = value
                        .parse()
                        .map_err(|e| format!("Invalid log_body_limit: {e:?}"))?
                }
                "request_body_limit" => {
                    config.request_body_limit = value
                        .parse()
                        .map_err(|e| format!("Invalid request_body_limit: {e:?}"))?
                }
                "data_dir" => config.data_dir = value.to_string(),
                "pepper_path" => config.pepper_path = value.to_string(),
                "tls_certificate" => config.tls_certificate = value.to_string(),
                "tls_key" => config.tls_key = value.to_string(),
                "tls_root" => config.tls_root = value.to_string(),
                "cluster_token" => config.cluster_token = value.to_string(),
                "cluster_heartbeat_timeout_ms" => {
                    config.cluster_heartbeat_timeout_ms = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_heartbeat_timeout_ms: {e:?}"))?
                }
                "cluster_term_timeout_ms" => {
                    config.cluster_term_timeout_ms = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_term_timeout_ms: {e:?}"))?
                }
                "cluster_election_factor_ms" => {
                    config.cluster_election_factor_ms = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_election_factor_ms: {e:?}"))?
                }
                "cluster" => config.cluster = vec_from_str(value),
                "cluster_max_log_entries" => {
                    config.cluster_max_log_entries = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_max_log_entries: {e:?}"))?;
                    if config.cluster_max_log_entries == 0 {
                        return Err("cluster_max_log_entries must be greater than 0".to_string());
                    }
                }
                "cluster_max_chunk_size" => {
                    config.cluster_max_chunk_size = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_max_chunk_size: {e:?}"))?;
                    if config.cluster_max_chunk_size == 0 {
                        config.cluster_max_chunk_size = DEFAULT_CLUSTER_MAX_CHUNK_SIZE;
                    }
                }
                "cluster_max_append_size" => {
                    config.cluster_max_append_size = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_max_append_size: {e:?}"))?;
                    if config.cluster_max_append_size == 0 {
                        config.cluster_max_append_size = DEFAULT_CLUSTER_MAX_APPEND_SIZE;
                    }
                }
                "cluster_max_parallel_logs" => {
                    config.cluster_max_parallel_logs = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_max_parallel_logs: {e:?}"))?;
                    if config.cluster_max_parallel_logs == 0 {
                        config.cluster_max_parallel_logs = DEFAULT_CLUSTER_MAX_PARALLEL_LOGS;
                    }
                }
                "cluster_rpc_timeout_ms" => {
                    config.cluster_rpc_timeout_ms = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_rpc_timeout_ms: {e:?}"))?
                }
                "cluster_hold_timeout_ms" => {
                    config.cluster_hold_timeout_ms = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_hold_timeout_ms: {e:?}"))?
                }
                "cluster_max_log_bytes" => {
                    config.cluster_max_log_bytes = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_max_log_bytes: {e:?}"))?
                }
                "cluster_max_pending_bytes" => {
                    config.cluster_max_pending_bytes = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_max_pending_bytes: {e:?}"))?
                }
                "cluster_min_throughput" => {
                    config.cluster_min_throughput = value
                        .parse()
                        .map_err(|e| format!("Invalid cluster_min_throughput: {e:?}"))?
                }
                "token_expiry_seconds" => {
                    config.token_expiry_seconds = value
                        .parse()
                        .map_err(|e| format!("Invalid token_expiry_seconds: {e:?}"))?;
                    if config.token_expiry_seconds < MIN_TOKEN_EXPIRY_SECONDS
                        || config.token_expiry_seconds > MAX_TOKEN_EXPIRY_SECONDS
                    {
                        return Err(format!(
                            "token_expiry_seconds must be between {MIN_TOKEN_EXPIRY_SECONDS} and {MAX_TOKEN_EXPIRY_SECONDS}, got {}",
                            config.token_expiry_seconds
                        ));
                    }
                }
                "sync_mode" => match value {
                    "none" | "commit" | "strict" => {
                        config.storage.sync_mode = sync_mode_from_str(value)
                    }
                    _ => {
                        return Err(format!(
                            "Invalid sync_mode: '{value}'. Must be 'none', 'commit' or 'strict'."
                        ));
                    }
                },
                "overlay_limit" => {
                    config.storage.overlay_limit = value
                        .parse()
                        .map_err(|e| format!("Invalid overlay_limit: {e:?}"))?
                }
                "memory_limit" => {
                    config.storage.memory_limit = Some(
                        value
                            .parse()
                            .map_err(|e| format!("Invalid memory_limit: {e:?}"))?,
                    )
                    .filter(|&limit| limit != 0)
                }
                _ => return Err(format!("Unknown key: {key}")),
            }
        }
    }

    normalize_address(&mut config);

    Ok(config)
}

fn normalize_address(config: &mut ConfigImpl) {
    if let Some((protocol, address)) = config.address.split_once("://") {
        if let Some((url, path)) = address.split_once('/') {
            if !path.is_empty() {
                crate::warn!(
                    "Path component in address is ignored, use 'basepath' to specify the path component of the address.",
                );
            }
            config.address = format!("{protocol}://{url}");
        }
    } else if let Some((address, _)) = config.address.split_once('/') {
        config.address = address.to_string();
    }
}

pub(crate) fn default_config() -> ConfigImpl {
    ConfigImpl {
        bind: ":::3000".to_string(),
        address: "http://localhost:3000".to_string(),
        basepath: "".to_string(),
        static_roots: Vec::new(),
        admin: "admin".to_string(),
        log_level: LogLevelFilter::Info,
        log_body_limit: DEFAULT_LOG_BODY_LIMIT,
        request_body_limit: DEFAULT_REQUEST_BODY_LIMIT,
        data_dir: "agdb_server_data".to_string(),
        pepper_path: String::new(),
        tls_certificate: String::new(),
        tls_key: String::new(),
        tls_root: String::new(),
        cluster_token: "cluster".to_string(),
        cluster_heartbeat_timeout_ms: 1000,
        cluster_term_timeout_ms: 3000,
        cluster_election_factor_ms: 1000,
        cluster: vec![],
        cluster_max_log_entries: DEFAULT_CLUSTER_MAX_LOG_ENTRIES,
        cluster_max_chunk_size: DEFAULT_CLUSTER_MAX_CHUNK_SIZE,
        cluster_max_append_size: DEFAULT_CLUSTER_MAX_APPEND_SIZE,
        cluster_max_parallel_logs: DEFAULT_CLUSTER_MAX_PARALLEL_LOGS,
        cluster_rpc_timeout_ms: DEFAULT_CLUSTER_RPC_TIMEOUT_MS,
        cluster_hold_timeout_ms: DEFAULT_CLUSTER_HOLD_TIMEOUT_MS,
        cluster_max_log_bytes: DEFAULT_CLUSTER_MAX_LOG_BYTES,
        cluster_max_pending_bytes: DEFAULT_CLUSTER_MAX_PENDING_BYTES,
        cluster_min_throughput: DEFAULT_CLUSTER_MIN_THROUGHPUT,
        cluster_node_id: 0,
        start_time: 0,
        token_expiry_seconds: DEFAULT_TOKEN_EXPIRY_SECONDS,
        storage: agdb::StorageConfig::default(),
        pepper: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;
    use std::io::ErrorKind;

    const FILE: &str = "agdb_server.yaml";
    const PEPPER: &[u8; 16] = b"abcdefghijklmnop";

    fn platform_with(content: &str) -> TestPlatform {
        let platform = test_platform();
        platform.fs.write(FILE, content).unwrap();
        platform
    }

    fn with_pepper(path: &str) -> String {
        let config = ConfigImpl {
            pepper_path: path.to_string(),
            ..default_config()
        };
        agdb_api::config_impl::config_to_str(&config)
    }

    mod new {
        use super::*;

        #[test]
        fn new_missing_file_should_create_the_default_config_file() {
            let platform = test_platform();
            platform.clock.advance(std::time::Duration::from_secs(7));

            let config = new(&platform, FILE).unwrap();

            assert_eq!(config.admin, "admin");
            assert_eq!(config.start_time, 7);
            assert!(platform.fs.exists(FILE).unwrap());
            assert!(!platform.fs.exists("agdb_server.yaml.tmp").unwrap());
        }

        #[test]
        fn new_created_file_should_load_to_the_default_config() {
            let platform = test_platform();
            let created = new(&platform, FILE).unwrap();

            let loaded = new(&platform, FILE).unwrap();

            assert_eq!(created.bind, loaded.bind);
            assert_eq!(created.data_dir, loaded.data_dir);
            assert_eq!(created.storage, loaded.storage);
            assert_eq!(
                created.cluster_max_append_size,
                loaded.cluster_max_append_size
            );
        }

        #[test]
        fn new_existing_file_should_not_be_rewritten() {
            let platform = platform_with("admin: root");

            let config = new(&platform, FILE).unwrap();

            assert_eq!(config.admin, "root");
            assert_eq!(platform.fs.read_to_string(FILE).unwrap(), "admin: root");
        }

        #[test]
        fn new_unreadable_file_should_fail_and_keep_the_file() {
            let platform = platform_with("admin: root");
            platform
                .fs
                .set_io_error(FsOp::Read, FILE, ErrorKind::PermissionDenied);

            let error = new(&platform, FILE).unwrap_err();

            assert!(error.starts_with("Failed to read the config file 'agdb_server.yaml'"));
            platform.fs.clear_faults();
            assert_eq!(platform.fs.read_to_string(FILE).unwrap(), "admin: root");
        }

        #[test]
        fn new_file_with_invalid_utf8_should_fail_and_keep_the_file() {
            let platform = test_platform();
            platform.fs.write(FILE, [b'a', 0xff, 0xfe]).unwrap();

            let error = new(&platform, FILE).unwrap_err();

            assert!(error.starts_with("Failed to read the config file"));
            assert_eq!(platform.fs.read(FILE).unwrap(), [b'a', 0xff, 0xfe]);
        }

        #[test]
        fn new_invalid_file_should_fail() {
            let platform = platform_with("unknown: 1");

            let error = new(&platform, FILE).unwrap_err();

            assert_eq!(error, "Unknown key: unknown");
        }

        #[test]
        fn new_disk_full_should_fail_without_creating_the_config_file() {
            let platform = test_platform();
            platform.fs.set_capacity(Some(16));

            let error = new(&platform, FILE).unwrap_err();

            assert!(error.starts_with("Failed to write config file 'agdb_server.yaml'"));
            assert!(!platform.fs.exists(FILE).unwrap());
        }

        #[test]
        fn new_rename_failure_should_fail_without_creating_the_config_file() {
            let platform = test_platform();
            platform
                .fs
                .set_io_error(FsOp::Rename, "", ErrorKind::PermissionDenied);

            let error = new(&platform, FILE).unwrap_err();

            assert!(error.starts_with("Failed to write config file 'agdb_server.yaml'"));
            assert!(!platform.fs.exists(FILE).unwrap());
        }

        #[test]
        fn new_crash_while_creating_should_not_leave_a_partial_config_file() {
            let platform = test_platform();
            platform
                .fs
                .set_io_error(FsOp::Rename, "", ErrorKind::Interrupted);
            new(&platform, FILE).unwrap_err();

            platform.fs.crash();
            platform.fs.clear_faults();
            let config = new(&platform, FILE).unwrap();

            assert_eq!(config.admin, "admin");
            assert!(platform.fs.exists(FILE).unwrap());
        }

        #[test]
        fn new_config_path_being_a_directory_should_fail() {
            let platform = test_platform();
            platform.fs.create_dir_all(FILE).unwrap();

            let error = new(&platform, FILE).unwrap_err();

            assert!(error.starts_with("Failed to read the config file"));
            assert!(platform.fs.metadata(FILE).unwrap().file_type.is_dir());
        }

        #[test]
        fn new_malformed_value_should_fail_and_keep_the_file() {
            let platform = platform_with("log_level: shouting");

            new(&platform, FILE).unwrap_err();

            assert_eq!(
                platform.fs.read_to_string(FILE).unwrap(),
                "log_level: shouting"
            );
        }

        #[test]
        fn new_failure_at_any_call_then_crash_should_leave_no_partial_config() {
            for op in [FsOp::Write, FsOp::SyncAll, FsOp::Rename, FsOp::SyncDir] {
                for before in 0..6 {
                    // GIVEN: strict directory durability and a call that fails
                    let platform = test_platform();
                    platform.fs.set_entries_durable(false);
                    platform.fs.set_io_errors(
                        op,
                        "",
                        (0..before).map(|_| None).chain([Some(ErrorKind::Other)]),
                    );

                    // WHEN: the first start fails there, the system crashes and restarts
                    let first = new(&platform, FILE);
                    platform.fs.crash();
                    platform.fs.clear_faults();
                    let second = new(&platform, FILE).unwrap();

                    // THEN: the restart gets a complete config
                    assert_eq!(second.admin, "admin", "{op:?} {before}");
                    if first.is_ok() {
                        break;
                    }
                }
            }
        }

        #[test]
        fn new_created_file_should_survive_a_crash() {
            let platform = test_platform();
            platform.fs.set_entries_durable(false);
            new(&platform, FILE).unwrap();

            platform.fs.crash();

            assert!(platform.fs.exists(FILE).unwrap());
            assert_eq!(new(&platform, FILE).unwrap().admin, "admin");
        }

        #[test]
        fn new_should_set_the_cluster_node_id() {
            let platform = platform_with(
                "address: http://localhost:3000\nbasepath: api/\ncluster: [http://localhost:3001, http://localhost:3000/api, http://localhost:3002]",
            );

            let config = new(&platform, FILE).unwrap();

            assert_eq!(config.cluster_node_id, 1);
        }

        #[test]
        fn new_cluster_without_the_local_node_should_fail() {
            let platform = platform_with(
                "address: http://localhost:3000\nbasepath: api/\ncluster: [http://localhost:3001, http://localhost:3002]",
            );

            let error = new(&platform, FILE).unwrap_err();

            assert_eq!(
                error,
                "Cluster does not contain local node: http://localhost:3000/api ([\"http://localhost:3001\", \"http://localhost:3002\"])"
            );
        }

        #[test]
        fn new_invalid_cluster_config_should_fail() {
            // GIVEN
            let platform =
                platform_with("cluster_heartbeat_timeout_ms: 3000\ncluster_term_timeout_ms: 3000");

            // WHEN
            let error = new(&platform, FILE).unwrap_err();

            // THEN
            assert_eq!(
                error,
                "Invalid cluster config: term_timeout must not be less than heartbeat_interval + rpc_timeout"
            );
        }

        #[test]
        fn new_cluster_with_a_request_body_limit_below_the_message_size_should_fail() {
            // GIVEN
            let platform = platform_with(
                "address: http://localhost:3000\ncluster: [http://localhost:3000, http://localhost:3001]\nrequest_body_limit: 4194304",
            );

            // WHEN
            let error = new(&platform, FILE).unwrap_err();

            // THEN
            assert_eq!(
                error,
                "request_body_limit (4194304) must be at least the cluster message size (4259840)"
            );
        }

        #[test]
        fn new_single_node_with_a_small_request_body_limit_should_start() {
            // GIVEN
            let platform = platform_with("request_body_limit: 1024");

            // WHEN
            let config = new(&platform, FILE).unwrap();

            // THEN
            assert_eq!(config.request_body_limit, 1024);
        }

        #[test]
        fn new_pepper_file_should_set_the_pepper() {
            let platform = platform_with(&with_pepper("pepper"));
            platform.fs.write("pepper", PEPPER).unwrap();

            let config = new(&platform, FILE).unwrap();

            assert_eq!(config.pepper.as_ref(), Some(PEPPER));
        }

        #[test]
        fn new_pepper_file_should_be_trimmed() {
            let platform = platform_with(&with_pepper("pepper"));
            platform
                .fs
                .write("pepper", b"  abcdefghijklmnop\n")
                .unwrap();

            let config = new(&platform, FILE).unwrap();

            assert_eq!(config.pepper.as_ref(), Some(PEPPER));
        }

        #[test]
        fn new_missing_pepper_file_should_fail() {
            let platform = platform_with(&with_pepper("missing_file"));

            let error = new(&platform, FILE).unwrap_err();

            assert!(error.starts_with("Failed to read the pepper file 'missing_file'"));
        }

        #[test]
        fn new_pepper_of_invalid_length_should_fail() {
            let platform = platform_with(&with_pepper("pepper"));
            platform.fs.write("pepper", b"0123456789").unwrap();

            let error = new(&platform, FILE).unwrap_err();

            assert_eq!(error, "invalid pepper length 10, expected 16");
        }

        #[test]
        fn new_unreadable_pepper_file_should_fail() {
            let platform = platform_with(&with_pepper("pepper"));
            platform.fs.write("pepper", PEPPER).unwrap();
            platform
                .fs
                .set_io_error(FsOp::Read, "pepper", ErrorKind::PermissionDenied);

            let error = new(&platform, FILE).unwrap_err();

            assert!(error.starts_with("Failed to read the pepper file 'pepper'"));
        }
    }

    mod cluster_config {
        use super::*;

        #[test]
        fn cluster_config_should_map_the_cluster_keys() {
            // GIVEN
            let config = from_str(
                "address: http://b:1\ncluster: [http://a:1, http://b:1, http://c:1]\ncluster_heartbeat_timeout_ms: 1\ncluster_term_timeout_ms: 2\ncluster_election_factor_ms: 3\ncluster_max_log_entries: 4\ncluster_max_chunk_size: 5\ncluster_max_append_size: 6\ncluster_rpc_timeout_ms: 7\ncluster_hold_timeout_ms: 8\ncluster_max_log_bytes: 9\ncluster_max_pending_bytes: 10\ncluster_min_throughput: 11",
            )
            .unwrap();

            // WHEN
            let cluster = cluster_config(&config);

            // THEN
            assert_eq!((cluster.index, cluster.size), (1, 3));
            assert_eq!(cluster.heartbeat_interval, Duration::from_millis(1));
            assert_eq!(cluster.term_timeout, Duration::from_millis(2));
            assert_eq!(cluster.election_factor, Duration::from_millis(3));
            assert_eq!(cluster.max_log_entries, 4);
            assert_eq!(cluster.chunk_size, 5);
            assert_eq!(cluster.max_append_size, 6);
            assert_eq!(cluster.rpc_timeout, Duration::from_millis(7));
            assert_eq!(cluster.hold_timeout, Duration::from_millis(8));
            assert_eq!(cluster.max_log_bytes, 9);
            assert_eq!(cluster.max_pending_bytes, 10);
            assert_eq!(cluster.min_throughput, 11);
        }

        #[test]
        fn cluster_config_without_a_cluster_should_be_a_single_node() {
            // GIVEN
            let config = default_config();

            // WHEN
            let cluster = cluster_config(&config);

            // THEN
            assert_eq!((cluster.index, cluster.size), (0, 1));
        }

        #[test]
        fn cluster_config_should_hash_the_same_on_every_node() {
            // GIVEN
            let first = from_str("address: http://a:1\ncluster: [http://a:1, http://b:1]").unwrap();
            let second =
                from_str("address: http://b:1\ncluster: [http://b:1, http://a:1]").unwrap();
            let other = from_str("address: http://a:1\ncluster: [http://a:1, http://c:1]").unwrap();

            // WHEN
            let hashes = [&first, &second, &other].map(|c| cluster_config(c).hash);

            // THEN
            assert_eq!(hashes[0], hashes[1]);
            assert_ne!(hashes[0], hashes[2]);
        }

        #[test]
        fn cluster_config_of_the_default_config_should_be_valid() {
            // GIVEN
            let config = ConfigImpl {
                cluster: vec![
                    "http://localhost:3000".to_string(),
                    "http://b:1".to_string(),
                ],
                ..default_config()
            };

            // WHEN
            let cluster = cluster_config(&config);

            // THEN
            assert_eq!(cluster.validate(), Ok(()));
            assert!(config.request_body_limit >= cluster.max_message_size());
        }

        #[test]
        fn cluster_config_of_the_default_config_should_be_the_cluster_defaults() {
            // GIVEN
            let config = ConfigImpl {
                cluster: vec![
                    "http://localhost:3000".to_string(),
                    "http://b:1".to_string(),
                ],
                ..default_config()
            };

            // WHEN
            let cluster = cluster_config(&config);

            // THEN
            assert_eq!(
                cluster,
                crate::cluster::config::Config::new(cluster.index, cluster.size, cluster.hash)
            );
        }
    }

    mod server_storage {
        use super::*;

        #[test]
        fn server_storage_should_drop_the_memory_limit_only() {
            let config = from_str("memory_limit: 1024\noverlay_limit: 77").unwrap();

            let storage = server_storage(&config);

            assert_eq!(config.storage.memory_limit, Some(1024));
            assert_eq!(storage.memory_limit, None);
            assert_eq!(storage.overlay_limit, 77);
        }
    }

    mod vec_from_str {
        use super::*;

        #[test]
        fn vec_from_str_should_split_trim_and_unquote() {
            let value = vec_from_str(r#"[ "http://a", 'http://b' , http://c ,, ]"#);

            assert_eq!(value, ["http://a", "http://b", "http://c"]);
        }

        #[test]
        fn vec_from_str_empty_should_be_empty() {
            assert!(vec_from_str("[]").is_empty());
            assert!(vec_from_str("").is_empty());
        }
    }

    mod sync_mode_from_str {
        use super::*;

        #[test]
        fn sync_mode_from_str_should_map_the_names() {
            assert_eq!(sync_mode_from_str("none"), SyncMode::None);
            assert_eq!(sync_mode_from_str("commit"), SyncMode::Commit);
            assert_eq!(sync_mode_from_str("strict"), SyncMode::Strict);
        }

        #[test]
        fn sync_mode_from_str_unknown_should_be_none() {
            assert_eq!(sync_mode_from_str("other"), SyncMode::None);
        }
    }

    mod from_str {
        use super::*;

        #[test]
        fn from_str_empty_should_return_the_defaults() {
            let config = from_str("").unwrap();

            assert_eq!(config.bind, ":::3000");
            assert_eq!(config.address, "http://localhost:3000");
            assert_eq!(config.basepath, "");
            assert!(config.static_roots.is_empty());
            assert_eq!(config.admin, "admin");
            assert_eq!(config.log_level, LogLevelFilter::Info);
            assert_eq!(config.log_body_limit, DEFAULT_LOG_BODY_LIMIT);
            assert_eq!(config.request_body_limit, DEFAULT_REQUEST_BODY_LIMIT);
            assert_eq!(config.data_dir, "agdb_server_data");
            assert_eq!(config.pepper_path, "");
            assert_eq!(config.tls_certificate, "");
            assert_eq!(config.tls_key, "");
            assert_eq!(config.tls_root, "");
            assert_eq!(config.cluster_token, "cluster");
            assert_eq!(config.cluster_heartbeat_timeout_ms, 1000);
            assert_eq!(config.cluster_term_timeout_ms, 3000);
            assert_eq!(config.cluster_election_factor_ms, 1000);
            assert!(config.cluster.is_empty());
            assert_eq!(config.cluster_node_id, 0);
            assert_eq!(
                config.cluster_rpc_timeout_ms,
                DEFAULT_CLUSTER_RPC_TIMEOUT_MS
            );
            assert_eq!(
                config.cluster_hold_timeout_ms,
                DEFAULT_CLUSTER_HOLD_TIMEOUT_MS
            );
            assert_eq!(config.cluster_max_log_bytes, DEFAULT_CLUSTER_MAX_LOG_BYTES);
            assert_eq!(
                config.cluster_max_pending_bytes,
                DEFAULT_CLUSTER_MAX_PENDING_BYTES
            );
            assert_eq!(
                config.cluster_min_throughput,
                DEFAULT_CLUSTER_MIN_THROUGHPUT
            );
            assert_eq!(config.start_time, 0);
            assert_eq!(config.token_expiry_seconds, DEFAULT_TOKEN_EXPIRY_SECONDS);
            assert_eq!(config.storage.sync_mode, SyncMode::None);
            assert_eq!(config.storage.overlay_limit, agdb::DEFAULT_OVERLAY_LIMIT);
            assert_eq!(config.storage.memory_limit, None);
            assert!(config.pepper.is_none());
        }

        #[test]
        fn from_str_should_set_only_the_given_values() {
            let config =
                from_str("admin: root\nrequest_body_limit: 2048\ncluster_term_timeout_ms: 5000")
                    .unwrap();

            assert_eq!(config.admin, "root");
            assert_eq!(config.request_body_limit, 2048);
            assert_eq!(config.cluster_term_timeout_ms, 5000);
            assert_eq!(config.bind, ":::3000");
            assert_eq!(config.data_dir, "agdb_server_data");
        }

        #[test]
        fn from_str_should_set_every_key() {
            let config = from_str(
                "bind: 0.0.0.0:1\naddress: http://a:1\nbasepath: p\nstatic_roots: [x, y]\nadmin: root\nlog_level: debug\nlog_body_limit: 5\nrequest_body_limit: 6000\ndata_dir: d\npepper_path: pp\ntls_certificate: c\ntls_key: k\ntls_root: r\ncluster_token: t\ncluster_heartbeat_timeout_ms: 1\ncluster_term_timeout_ms: 2\ncluster_election_factor_ms: 3\ncluster: [http://a:1/p]\ncluster_max_log_entries: 4\ncluster_max_chunk_size: 7\ncluster_max_append_size: 8\ncluster_max_parallel_logs: 9\ncluster_rpc_timeout_ms: 12\ncluster_hold_timeout_ms: 13\ncluster_max_log_bytes: 14\ncluster_max_pending_bytes: 15\ncluster_min_throughput: 16\ntoken_expiry_seconds: 3600\nsync_mode: strict\noverlay_limit: 10\nmemory_limit: 11",
            )
            .unwrap();

            assert_eq!(config.bind, "0.0.0.0:1");
            assert_eq!(config.address, "http://a:1");
            assert_eq!(config.basepath, "/p");
            assert_eq!(config.static_roots, ["x", "y"]);
            assert_eq!(config.admin, "root");
            assert_eq!(config.log_level, LogLevelFilter::Debug);
            assert_eq!(config.log_body_limit, 5);
            assert_eq!(config.request_body_limit, 6000);
            assert_eq!(config.data_dir, "d");
            assert_eq!(config.pepper_path, "pp");
            assert_eq!(config.tls_certificate, "c");
            assert_eq!(config.tls_key, "k");
            assert_eq!(config.tls_root, "r");
            assert_eq!(config.cluster_token, "t");
            assert_eq!(config.cluster_heartbeat_timeout_ms, 1);
            assert_eq!(config.cluster_term_timeout_ms, 2);
            assert_eq!(config.cluster_election_factor_ms, 3);
            assert_eq!(config.cluster, ["http://a:1/p"]);
            assert_eq!(config.cluster_max_log_entries, 4);
            assert_eq!(config.cluster_max_chunk_size, 7);
            assert_eq!(config.cluster_max_append_size, 8);
            assert_eq!(config.cluster_max_parallel_logs, 9);
            assert_eq!(config.cluster_rpc_timeout_ms, 12);
            assert_eq!(config.cluster_hold_timeout_ms, 13);
            assert_eq!(config.cluster_max_log_bytes, 14);
            assert_eq!(config.cluster_max_pending_bytes, 15);
            assert_eq!(config.cluster_min_throughput, 16);
            assert_eq!(config.token_expiry_seconds, 3600);
            assert_eq!(config.storage.sync_mode, SyncMode::Strict);
            assert_eq!(config.storage.overlay_limit, 10);
            assert_eq!(config.storage.memory_limit, Some(11));
        }

        #[test]
        fn from_str_should_skip_comments_blank_and_keyless_lines() {
            let config =
                from_str("# comment\n\n  \nno colon here\nadmin: root # trailing").unwrap();

            assert_eq!(config.admin, "root");
        }

        #[test]
        fn from_str_should_unquote_keys_and_values() {
            let config = from_str("'admin': \"root\"").unwrap();

            assert_eq!(config.admin, "root");
        }

        #[test]
        fn from_str_unknown_key_should_fail() {
            assert_eq!(from_str("nope: 1").unwrap_err(), "Unknown key: nope");
        }

        #[test]
        fn from_str_invalid_log_level_should_fail() {
            from_str("log_level: loud").unwrap_err();
        }

        #[test]
        fn from_str_invalid_numbers_should_fail() {
            for key in [
                "log_body_limit",
                "request_body_limit",
                "cluster_heartbeat_timeout_ms",
                "cluster_term_timeout_ms",
                "cluster_election_factor_ms",
                "cluster_max_log_entries",
                "cluster_max_chunk_size",
                "cluster_max_append_size",
                "cluster_max_parallel_logs",
                "cluster_rpc_timeout_ms",
                "cluster_hold_timeout_ms",
                "cluster_max_log_bytes",
                "cluster_max_pending_bytes",
                "cluster_min_throughput",
                "token_expiry_seconds",
                "overlay_limit",
                "memory_limit",
            ] {
                let error = from_str(&format!("{key}: -1")).unwrap_err();

                assert!(
                    error.starts_with(&format!("Invalid {key}")),
                    "{key}: {error}"
                );
            }
        }

        #[test]
        fn from_str_zero_cluster_limits_should_use_the_defaults() {
            let config = from_str(
                "cluster_max_chunk_size: 0\ncluster_max_append_size: 0\ncluster_max_parallel_logs: 0",
            )
            .unwrap();

            assert_eq!(
                config.cluster_max_chunk_size,
                DEFAULT_CLUSTER_MAX_CHUNK_SIZE
            );
            assert_eq!(
                config.cluster_max_append_size,
                DEFAULT_CLUSTER_MAX_APPEND_SIZE
            );
            assert_eq!(
                config.cluster_max_parallel_logs,
                DEFAULT_CLUSTER_MAX_PARALLEL_LOGS
            );
        }

        #[test]
        fn from_str_zero_cluster_max_log_entries_should_fail() {
            // GIVEN
            let text = "cluster_max_log_entries: 0";

            // WHEN
            let error = from_str(text).unwrap_err();

            // THEN
            assert_eq!(error, "cluster_max_log_entries must be greater than 0");
        }

        #[test]
        fn from_str_append_size_over_the_request_limit_should_be_kept() {
            // GIVEN
            let text = "request_body_limit: 2048\ncluster_max_append_size: 20971520";

            // WHEN
            let config = from_str(text).unwrap();

            // THEN
            assert_eq!(config.cluster_max_append_size, 20971520);
            assert_eq!(config.request_body_limit, 2048);
        }

        #[test]
        fn from_str_token_expiry_should_be_range_checked() {
            let min = from_str(&format!("token_expiry_seconds: {MIN_TOKEN_EXPIRY_SECONDS}"));
            let max = from_str(&format!("token_expiry_seconds: {MAX_TOKEN_EXPIRY_SECONDS}"));
            let below = from_str(&format!(
                "token_expiry_seconds: {}",
                MIN_TOKEN_EXPIRY_SECONDS - 1
            ));
            let above = from_str(&format!(
                "token_expiry_seconds: {}",
                MAX_TOKEN_EXPIRY_SECONDS + 1
            ));

            assert_eq!(min.unwrap().token_expiry_seconds, MIN_TOKEN_EXPIRY_SECONDS);
            assert_eq!(max.unwrap().token_expiry_seconds, MAX_TOKEN_EXPIRY_SECONDS);
            assert!(
                below
                    .unwrap_err()
                    .contains("token_expiry_seconds must be between")
            );
            assert!(
                above
                    .unwrap_err()
                    .contains("token_expiry_seconds must be between")
            );
        }

        #[test]
        fn from_str_sync_mode_should_accept_the_known_modes() {
            assert_eq!(
                from_str("sync_mode: none").unwrap().storage.sync_mode,
                SyncMode::None
            );
            assert_eq!(
                from_str("sync_mode: commit").unwrap().storage.sync_mode,
                SyncMode::Commit
            );
            assert_eq!(
                from_str("sync_mode: strict").unwrap().storage.sync_mode,
                SyncMode::Strict
            );
        }

        #[test]
        fn from_str_sync_mode_unknown_should_fail() {
            assert_eq!(
                from_str("sync_mode: ").unwrap_err(),
                "Invalid sync_mode: ''. Must be 'none', 'commit' or 'strict'."
            );
            assert_eq!(
                from_str("sync_mode: invalid").unwrap_err(),
                "Invalid sync_mode: 'invalid'. Must be 'none', 'commit' or 'strict'."
            );
        }

        #[test]
        fn from_str_zero_memory_limit_should_mean_unlimited() {
            let config = from_str("memory_limit: 0").unwrap();

            assert_eq!(config.storage.memory_limit, None);
        }

        #[test]
        fn from_str_basepath_should_start_with_a_slash_and_not_end_with_one() {
            assert_eq!(from_str("basepath: api").unwrap().basepath, "/api");
            assert_eq!(from_str("basepath: api/").unwrap().basepath, "/api");
            assert_eq!(from_str("basepath: /api/").unwrap().basepath, "/api");
            assert_eq!(from_str("basepath: ").unwrap().basepath, "");
        }

        #[test]
        fn from_str_address_should_drop_the_path_and_trailing_slash() {
            for address in [
                "http://localhost:3000/api",
                "http://localhost:3000/",
                "http://localhost:3000",
            ] {
                let config = from_str(&format!("address: {address}")).unwrap();

                assert_eq!(config.address, "http://localhost:3000");
            }
        }

        #[test]
        fn from_str_address_without_protocol_should_drop_the_path() {
            for address in ["localhost:3000/api", "localhost:3000/", "localhost:3000"] {
                let config = from_str(&format!("address: {address}")).unwrap();

                assert_eq!(config.address, "localhost:3000");
            }
        }

        #[test]
        fn from_str_server_url_should_join_address_and_basepath() {
            let config = from_str("address: http://localhost:3000\nbasepath: /api/").unwrap();
            let plain = from_str("address: http://localhost:3000").unwrap();

            assert_eq!(config.server_url(), "http://localhost:3000/api");
            assert_eq!(plain.server_url(), "http://localhost:3000");
        }
    }
}
