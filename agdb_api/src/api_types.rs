pub mod config_impl;

use agdb::DbError;
use agdb::DbSerialize;
use agdb::DbType;
use agdb::DbValue;
use agdb::QueryResult;
use agdb::QueryType;
use serde::Deserialize;
use serde::Serialize;
use std::fmt::Display;
use utoipa::ToSchema;

/// Server-side log level filter.
#[derive(
    Debug, Default, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum LogLevelFilter {
    Off,
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

#[derive(
    Copy,
    Clone,
    Debug,
    Default,
    Serialize,
    Deserialize,
    ToSchema,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    DbSerialize,
)]
/// Database storage backend kind.
#[serde(rename_all = "snake_case")]
pub enum DbKind {
    #[default]
    Memory,
    Mapped,
    File,
}

#[derive(
    Copy,
    Clone,
    Debug,
    Default,
    Serialize,
    Deserialize,
    ToSchema,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    DbSerialize,
)]
/// Selects which database resource to operate on (e.g. clear or restore).
#[serde(rename_all = "snake_case")]
pub enum DbResource {
    #[default]
    All,
    Db,
    Audit,
    Backup,
}

/// A user's access entry for a database.
#[derive(Debug, Deserialize, Serialize, ToSchema, PartialEq, Eq, PartialOrd, Ord)]
pub struct DbUser {
    pub username: String,
    pub role: DbUserRole,
}

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Serialize,
    Deserialize,
    ToSchema,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    DbSerialize,
)]
/// Role a user may hold on a database or a dashboard.
#[serde(rename_all = "snake_case")]
pub enum DbUserRole {
    #[default]
    Admin,
    Write,
    Read,
}

/// Request body for changing a user's password.
#[derive(Deserialize, Serialize, ToSchema)]
pub struct ChangePassword {
    pub password: String,
    pub new_password: String,
}

/// A dashboard owned by a user and possibly shared with others. The `config`
/// is an opaque document (JSON) interpreted by the client (e.g. agdb_studio).
/// The `role` is the current user's role on the dashboard (read on a public
/// dashboard the user has no role on). A `public` dashboard can be viewed by
/// every user.
#[derive(Debug, Default, Clone, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
pub struct Dashboard {
    pub owner: String,
    pub name: String,
    pub config: String,
    pub updated: u64,
    pub role: DbUserRole,
    pub public: bool,
}

/// Request body for adding or saving a dashboard.
#[derive(Debug, Default, Clone, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
pub struct DashboardConfig {
    pub config: String,
}

/// Dashboard listing entry (without the config) with the current user's role.
/// `member` is false for a public dashboard listed only because it is public
/// (the user has no role on it and `role` is read).
#[derive(Debug, Default, Clone, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
pub struct DashboardSummary {
    pub owner: String,
    pub name: String,
    pub updated: u64,
    pub role: DbUserRole,
    pub public: bool,
    pub member: bool,
}

/// Identifies a dashboard, e.g. the user's home dashboard.
#[derive(Debug, Default, Clone, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
pub struct DashboardName {
    pub owner: String,
    pub name: String,
}

/// Status of a single node in the server cluster.
#[derive(Debug, Default, Clone, Deserialize, Serialize, ToSchema, PartialEq)]
pub struct ClusterStatus {
    pub address: String,
    pub status: bool,
    pub leader: bool,
    pub executed_index: u64,
    pub resync: bool,
}

/// Sizes in bytes of a database file before and after its storage was optimized.
#[derive(Debug, Default, Clone, Copy, Deserialize, Serialize, ToSchema, PartialEq)]
pub struct StorageOptimized {
    pub before: u64,
    pub after: u64,
}

/// The server database and the cluster log of the node, optimized by the admin optimize endpoint.
#[derive(Debug, Default, Clone, Copy, Deserialize, Serialize, ToSchema, PartialEq)]
pub struct AdminOptimize {
    pub server_db: StorageOptimized,
    pub cluster_log: StorageOptimized,
}

/// The backup of the node written by the admin backup endpoint: its size in bytes, the time it
/// completed (Unix seconds) and the databases that were unavailable and copied as their files.
#[derive(Debug, Default, Clone, Deserialize, Serialize, ToSchema, PartialEq)]
pub struct AdminBackup {
    pub size: u64,
    pub time: u64,
    pub unavailable: Vec<String>,
}

/// Server-wide status information returned by the admin status endpoint.
#[derive(Debug, Default, Clone, Deserialize, Serialize, ToSchema, PartialEq)]
pub struct AdminStatus {
    pub uptime: u64,
    pub dbs: u64,
    pub users: u64,
    pub logged_in_users: u64,
    pub size: u64,
    pub memory: u64,
    pub log_level: LogLevelFilter,
    /// Audit entries the server failed to write since it started.
    #[serde(default)]
    pub lost_audit_entries: u64,
    /// Snapshot installs that failed on the node in a row, reset by a successful install.
    #[serde(default)]
    pub failed_snapshot_installs: u64,
    /// The Raft term of the node.
    #[serde(default)]
    pub cluster_term: u64,
    /// The Raft role of the node: `follower`, `pre-candidate`, `candidate` or `leader`.
    #[serde(default)]
    pub cluster_role: String,
    /// The address of the leader the node follows, empty without one.
    #[serde(default)]
    pub cluster_leader: String,
    /// The last pre-vote or vote request the node answered, e.g. `refused the pre-vote of node 0
    /// for term 5: its log is behind`, empty if none.
    #[serde(default)]
    pub cluster_vote: String,
}

/// Batch of queries to execute against a database.
#[derive(Clone, Deserialize, Serialize, ToSchema, DbSerialize)]
pub struct Queries(pub Vec<QueryType>);

/// Results of a batch query execution, one per input query.
#[derive(Serialize, ToSchema, DbSerialize)]
pub struct QueriesResults(pub Vec<QueryResult>);

/// A single entry in the database audit log.
#[derive(Debug, Deserialize, Serialize, ToSchema, PartialEq)]
pub struct QueryAudit {
    pub timestamp: u64,
    pub username: String,
    pub query: QueryType,
}

/// Complete audit log for a database.
#[derive(Debug, Deserialize, Serialize, ToSchema, PartialEq)]
pub struct DbAudit(pub Vec<QueryAudit>);

/// Metadata for a database as seen by the current user.
#[derive(Debug, Default, Deserialize, Serialize, ToSchema, PartialEq, Eq, PartialOrd, Ord)]
pub struct ServerDatabase {
    pub db: String,
    pub owner: String,
    pub db_type: DbKind,
    pub role: DbUserRole,
    pub size: u64,
    pub backup: u64,
    pub created: u64,
}

/// Payload carrying only a password (e.g. for user creation).
#[derive(Deserialize, Serialize, ToSchema)]
pub struct UserCredentials {
    pub password: String,
}

/// Credentials for logging in a user.
#[derive(Deserialize, Serialize, ToSchema)]
pub struct UserLogin {
    pub username: String,
    pub password: String,
}

/// An active login session for a user.
#[derive(
    Debug, Default, Deserialize, Serialize, ToSchema, PartialEq, Eq, PartialOrd, Ord, DbType,
)]
pub struct UserSession {
    pub session: String,
    pub agent: String,
    pub created: u64,
    pub expires_at: u64,
}

/// Current status of a user account including active sessions.
#[derive(Debug, Deserialize, Serialize, ToSchema, PartialEq, Eq, PartialOrd, Ord)]
pub struct UserStatus {
    pub username: String,
    pub login: bool,
    pub admin: bool,
    pub sessions: Vec<UserSession>,
}

impl From<&str> for DbKind {
    fn from(value: &str) -> Self {
        match value {
            "mapped" => Self::Mapped,
            "file" => Self::File,
            _ => Self::Memory,
        }
    }
}

impl From<&str> for DbResource {
    fn from(value: &str) -> Self {
        match value {
            "db" => Self::Db,
            "audit" => Self::Audit,
            "backup" => Self::Backup,
            _ => Self::All,
        }
    }
}

impl std::convert::From<&str> for DbUserRole {
    fn from(value: &str) -> Self {
        match value {
            "admin" => Self::Admin,
            "write" => Self::Write,
            _ => Self::Read,
        }
    }
}

impl TryFrom<DbValue> for DbKind {
    type Error = DbError;

    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(Self::from(value.to_string().as_str()))
    }
}

impl TryFrom<DbValue> for DbResource {
    type Error = DbError;

    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(Self::from(value.to_string().as_str()))
    }
}

impl TryFrom<DbValue> for DbUserRole {
    type Error = DbError;

    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(Self::from(value.to_string().as_str()))
    }
}

impl From<DbKind> for DbValue {
    fn from(value: DbKind) -> Self {
        value.to_string().into()
    }
}

impl From<DbResource> for DbValue {
    fn from(value: DbResource) -> Self {
        value.to_string().into()
    }
}

impl Display for DbKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbKind::File => f.write_str("file"),
            DbKind::Mapped => f.write_str("mapped"),
            DbKind::Memory => f.write_str("memory"),
        }
    }
}

impl Display for DbResource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbResource::All => f.write_str("all"),
            DbResource::Db => f.write_str("db"),
            DbResource::Audit => f.write_str("audit"),
            DbResource::Backup => f.write_str("backup"),
        }
    }
}

impl std::convert::From<&DbValue> for DbUserRole {
    fn from(value: &DbValue) -> Self {
        Self::from(value.to_string().as_str())
    }
}

impl From<DbUserRole> for DbValue {
    fn from(value: DbUserRole) -> Self {
        value.to_string().into()
    }
}

impl Display for DbUserRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbUserRole::Admin => f.write_str("admin"),
            DbUserRole::Read => f.write_str("read"),
            DbUserRole::Write => f.write_str("write"),
        }
    }
}

impl Display for LogLevelFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LogLevelFilter::Off => f.write_str("off"),
            LogLevelFilter::Error => f.write_str("error"),
            LogLevelFilter::Warn => f.write_str("warn"),
            LogLevelFilter::Info => f.write_str("info"),
            LogLevelFilter::Debug => f.write_str("debug"),
            LogLevelFilter::Trace => f.write_str("trace"),
        }
    }
}

impl TryFrom<&str> for LogLevelFilter {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, String> {
        match value.trim().to_lowercase().as_str() {
            "off" => Ok(Self::Off),
            "error" => Ok(Self::Error),
            "warn" => Ok(Self::Warn),
            "info" => Ok(Self::Info),
            "debug" => Ok(Self::Debug),
            "trace" => Ok(Self::Trace),
            _ => Err(format!("Invalid log level: {}", value)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod queries_results {
        use super::*;
        use agdb::AgdbSerialize;

        #[test]
        fn queries_results_should_round_trip_through_agdb_serialize() {
            let results = QueriesResults(vec![QueryResult::default()]);

            let bytes = AgdbSerialize::serialize(&results);
            let decoded = <QueriesResults as AgdbSerialize>::deserialize(&bytes).unwrap();

            assert_eq!(decoded.0, results.0);
        }

        #[test]
        fn queries_results_truncated_should_fail_to_deserialize() {
            let bytes = AgdbSerialize::serialize(&QueriesResults(vec![QueryResult::default()]));

            assert!(<QueriesResults as AgdbSerialize>::deserialize(&bytes[..4]).is_err());
        }
    }

    mod log_level_filter {
        use super::*;

        mod try_from {
            use super::*;

            #[test]
            fn try_from_str_should_parse_each_level() {
                for (name, level) in [
                    ("off", LogLevelFilter::Off),
                    ("error", LogLevelFilter::Error),
                    ("warn", LogLevelFilter::Warn),
                    ("info", LogLevelFilter::Info),
                    (" Debug ", LogLevelFilter::Debug),
                    ("TRACE", LogLevelFilter::Trace),
                ] {
                    assert_eq!(LogLevelFilter::try_from(name), Ok(level));
                }
            }

            #[test]
            fn try_from_unknown_str_should_fail() {
                assert_eq!(
                    LogLevelFilter::try_from("verbose"),
                    Err("Invalid log level: verbose".to_string())
                );
            }
        }
    }

    mod db_kind {
        use super::*;

        mod from {
            use super::*;

            #[test]
            fn from_str_should_parse_each_kind() {
                assert_eq!(DbKind::from("mapped"), DbKind::Mapped);
                assert_eq!(DbKind::from("file"), DbKind::File);
                assert_eq!(DbKind::from("memory"), DbKind::Memory);
            }
        }

        mod try_from {
            use super::*;

            #[test]
            fn try_from_db_value_should_round_trip() {
                let db_kind: DbKind = DbValue::from(DbKind::Memory).try_into().unwrap();

                assert_eq!(db_kind, DbKind::Memory);
            }
        }
    }

    mod db_resource {
        use super::*;

        mod from {
            use super::*;

            #[test]
            fn from_str_should_parse_each_resource() {
                assert_eq!(DbResource::from("db"), DbResource::Db);
                assert_eq!(DbResource::from("audit"), DbResource::Audit);
                assert_eq!(DbResource::from("backup"), DbResource::Backup);
                assert_eq!(DbResource::from("all"), DbResource::All);
            }
        }

        mod try_from {
            use super::*;

            #[test]
            fn try_from_db_value_should_round_trip() {
                let db_resource: DbResource = DbValue::from(DbResource::All).try_into().unwrap();

                assert_eq!(db_resource, DbResource::All);
            }
        }
    }

    mod db_user_role {
        use super::*;

        mod std_convert_from {
            use super::*;

            mod from {
                use super::*;

                #[test]
                fn from_str_should_parse_each_role() {
                    assert_eq!(DbUserRole::from("admin"), DbUserRole::Admin);
                    assert_eq!(DbUserRole::from("write"), DbUserRole::Write);
                    assert_eq!(DbUserRole::from("read"), DbUserRole::Read);
                }
            }
        }

        mod try_from {
            use super::*;

            #[test]
            fn try_from_db_value_should_round_trip() {
                let db_role: DbUserRole = DbValue::from(DbUserRole::Admin).try_into().unwrap();

                assert_eq!(db_role, DbUserRole::Admin);
            }
        }
    }
}
