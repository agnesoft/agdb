use crate::ServerResult;
use crate::action::ClusterAction;
use crate::config::Config;
use crate::raft::Log;
use crate::server_db::ServerDb;
use crate::server_db::ServerStorage;
use crate::server_error::ServerError;
use crate::server_state::ServerPlatform;
use agdb::DbId;
use agdb::DbImpl;
use agdb::DbKeyOrder;
use agdb::QueryBuilder;
use agdb::StorageData;
use agdb::Transaction;
use agplatform::Fs;
use agplatform::PlatformImpl;
use std::sync::Arc;

pub(crate) struct ClusterLog<P: ServerPlatform = PlatformImpl>(
    pub(crate) Arc<DbImpl<ServerStorage<P>>>,
);

// WHY: a derive would require `P: Clone`, the database is shared through the `Arc`.
impl<P: ServerPlatform> Clone for ClusterLog<P> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

const CLUSTER_LOG: &str = "cluster_log";
const EXECUTED: &str = "executed";
const COMMITTED: &str = "committed";
const INDEX: &str = "index";
const LOG_FAILED: &str = "log_failed";
const TERM: &str = "term";
const CURRENT_TERM: &str = "current_term";

pub(crate) const CLUSTER_LOG_FILE: &str = "agdb_server.log";

pub(crate) async fn new<P: ServerPlatform>(
    platform: Arc<P>,
    config: &Config,
) -> ServerResult<ClusterLog<P>> {
    platform.fs().create_dir_all(&config.data_dir)?;
    let file = format!("{}/{}", config.data_dir, CLUSTER_LOG_FILE);
    let log = ClusterLog::new(platform, &file)?;
    log.0
        .set_storage_config(crate::config::server_storage(config));

    Ok(log)
}

impl<P: ServerPlatform> ClusterLog<P> {
    fn new(platform: Arc<P>, name: &str) -> ServerResult<Self> {
        let db = DbImpl::with_data(ServerStorage::with_platform(platform, name)?)?;
        crate::utilities::log_migration(name, &db);

        db.transaction_mut(|t| -> ServerResult<()> {
            let indexes: Vec<String> = t.exec(QueryBuilder::select().indexes().query())?.elements
                [0]
            .values
            .iter()
            .map(|kv| kv.key.to_string())
            .collect();

            if !indexes.iter().any(|i| i == EXECUTED) {
                t.exec_mut(QueryBuilder::insert().index(EXECUTED).query())?;
            }

            if !indexes.iter().any(|i| i == COMMITTED) {
                t.exec_mut(QueryBuilder::insert().index(COMMITTED).query())?;
            }

            if t.exec(QueryBuilder::select().ids(CLUSTER_LOG).query())
                .is_err()
            {
                t.exec_mut(QueryBuilder::insert().nodes().aliases(CLUSTER_LOG).query())?;
            }

            Ok(())
        })?;

        Ok(Self(Arc::new(db)))
    }

    pub(crate) async fn append_log(&self, log: &Log<ClusterAction>) -> ServerResult<DbId> {
        self.0
            .transaction_mut(|t: &mut agdb::TransactionMut<'_, ServerStorage<P>>| {
                let log_id = t
                    .exec_mut(QueryBuilder::insert().element(log).query())?
                    .elements[0]
                    .id;
                t.exec_mut(
                    QueryBuilder::insert()
                        .values([[(COMMITTED, false).into(), (EXECUTED, false).into()]])
                        .ids(log_id)
                        .query(),
                )?;
                t.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(CLUSTER_LOG)
                        .to(log_id)
                        .query(),
                )?;
                Ok(log_id)
            })
    }

    pub(crate) async fn cluster_log(&self) -> ServerResult<(u64, u64, u64)> {
        self.0.transaction(|t| {
            if let Some(e) = t
                .exec(
                    QueryBuilder::select()
                        .values([INDEX, TERM])
                        .search()
                        .depth_first()
                        .from(CLUSTER_LOG)
                        .limit(1)
                        .where_()
                        .neighbor()
                        .query(),
                )?
                .elements
                .first()
            {
                let commit = if let Some(c) = t
                    .exec(
                        QueryBuilder::select()
                            .values(INDEX)
                            .search()
                            .depth_first()
                            .from(CLUSTER_LOG)
                            .limit(1)
                            .where_()
                            .neighbor()
                            .and()
                            .not()
                            .keys(COMMITTED)
                            .query(),
                    )?
                    .elements
                    .first()
                {
                    c.values[0].value.to_u64()?
                } else {
                    0
                };

                return Ok((
                    e.values[0].value.to_u64()?,
                    e.values[1].value.to_u64()?,
                    commit,
                ));
            }

            Ok((0, 0, 0))
        })
    }

    /// The term this node took part in, 0 in a log stored before it was kept.
    pub(crate) async fn current_term(&self) -> ServerResult<u64> {
        Ok(self
            .0
            .exec(QueryBuilder::select().ids(CLUSTER_LOG).query())?
            .elements
            .first()
            .and_then(|e| e.values.iter().find(|kv| kv.key == CURRENT_TERM.into()))
            .and_then(|kv| kv.value.to_u64().ok())
            .unwrap_or(0))
    }

    pub(crate) async fn set_current_term(&self, term: u64) -> ServerResult<()> {
        self.0.exec_mut(
            QueryBuilder::insert()
                .values([[(CURRENT_TERM, term).into()]])
                .ids(CLUSTER_LOG)
                .query(),
        )?;
        Ok(())
    }

    pub(crate) async fn log_committed(&self, log_id: DbId) -> ServerResult<()> {
        self.0
            .exec_mut(QueryBuilder::remove().values(COMMITTED).ids(log_id).query())?;
        Ok(())
    }

    pub(crate) async fn log_executed(&self, log_id: DbId) -> ServerResult<()> {
        self.0
            .exec_mut(QueryBuilder::remove().values(EXECUTED).ids(log_id).query())?;
        Ok(())
    }

    pub(crate) async fn logs_unexecuted(
        &self,
        index: u64,
    ) -> ServerResult<Vec<Log<ClusterAction>>> {
        self.logs_until(index, EXECUTED).await
    }

    pub(crate) async fn logs_uncommitted(
        &self,
        index: u64,
    ) -> ServerResult<Vec<Log<ClusterAction>>> {
        self.logs_until(index, COMMITTED).await
    }

    async fn logs_until(&self, index: u64, label: &str) -> ServerResult<Vec<Log<ClusterAction>>> {
        self.0.transaction(|t| {
            let mut log_ids: Vec<(u64, DbId)> = t
                .exec(
                    QueryBuilder::select()
                        .values(INDEX)
                        .search()
                        .index(label)
                        .value(false)
                        .query(),
                )?
                .elements
                .into_iter()
                .filter_map(|e| {
                    let log_index = e.values[0].value.to_u64().unwrap_or_default();

                    if log_index <= index {
                        Some((log_index, e.id))
                    } else {
                        None
                    }
                })
                .collect();
            log_ids.sort_by_key(|l| l.0);
            logs(t, log_ids.into_iter().map(|l| l.1).collect())
        })
    }

    pub(crate) async fn prune(&self, up_to_index: u64) -> ServerResult<()> {
        self.0.transaction_mut(|t| {
            t.exec_mut(
                QueryBuilder::remove()
                    .search()
                    .depth_first()
                    .from(CLUSTER_LOG)
                    .where_()
                    .neighbor()
                    .and()
                    .key(INDEX)
                    .less_than_or_equal(up_to_index)
                    .and()
                    .not()
                    .keys(COMMITTED)
                    .and()
                    .not()
                    .keys(EXECUTED)
                    .query(),
            )?;
            Ok(())
        })
    }

    pub(crate) async fn remove_uncommitted_logs(&self, from_index: u64) -> ServerResult<()> {
        self.0.transaction_mut(|t| {
            let logs: Vec<DbId> = t
                .exec(
                    QueryBuilder::select()
                        .values(INDEX)
                        .search()
                        .index(COMMITTED)
                        .value(false)
                        .query(),
                )?
                .elements
                .into_iter()
                .filter_map(|e| {
                    let index = e.values[0].value.to_u64().unwrap_or_default();

                    if index >= from_index {
                        Some(e.id)
                    } else {
                        None
                    }
                })
                .collect();

            t.exec_mut(QueryBuilder::remove().ids(logs).query())
        })?;

        Ok(())
    }

    pub(crate) async fn set_log_failed(&self, log_id: DbId) -> ServerResult<()> {
        self.0.exec_mut(
            QueryBuilder::insert()
                .values([[(LOG_FAILED, true).into()]])
                .ids(log_id)
                .query(),
        )?;
        Ok(())
    }

    pub(crate) async fn clear_log_failed(&self, indices: &[u64]) -> ServerResult<()> {
        if indices.is_empty() {
            return Ok(());
        }

        self.0.exec_mut(
            QueryBuilder::remove()
                .values(LOG_FAILED)
                .search()
                .depth_first()
                .from(CLUSTER_LOG)
                .where_()
                .neighbor()
                .and()
                .keys(LOG_FAILED)
                .and()
                .key(INDEX)
                .any(indices.to_vec())
                .query(),
        )?;

        Ok(())
    }

    pub(crate) async fn failed_indices(&self) -> ServerResult<Vec<u64>> {
        Ok(self
            .0
            .exec(
                QueryBuilder::select()
                    .values(INDEX)
                    .search()
                    .depth_first()
                    .from(CLUSTER_LOG)
                    .where_()
                    .neighbor()
                    .and()
                    .keys(LOG_FAILED)
                    .query(),
            )?
            .elements
            .iter()
            .filter_map(|e| e.values[0].value.to_u64().ok())
            .collect())
    }

    pub(crate) async fn action_at_index(&self, index: u64) -> ServerResult<Option<ClusterAction>> {
        Ok(self
            .0
            .exec(
                QueryBuilder::select()
                    .element::<Log<ClusterAction>>()
                    .search()
                    .depth_first()
                    .from(CLUSTER_LOG)
                    .where_()
                    .neighbor()
                    .and()
                    .key(INDEX)
                    .value(index)
                    .query(),
            )?
            .try_into()
            .ok()
            .and_then(|elements: Vec<Log<ClusterAction>>| {
                elements.into_iter().next().map(|e| e.data)
            }))
    }

    pub(crate) async fn logs_since(
        &self,
        from_index: u64,
    ) -> ServerResult<Vec<Log<ClusterAction>>> {
        self.0.transaction(|t| {
            let log_ids = t
                .exec(
                    QueryBuilder::select()
                        .values(INDEX)
                        .search()
                        .depth_first()
                        .from(CLUSTER_LOG)
                        .order_by(DbKeyOrder::Asc(INDEX.into()))
                        .where_()
                        .neighbor()
                        .and()
                        .key(INDEX)
                        .greater_than(from_index)
                        .query(),
                )?
                .ids();

            logs(t, log_ids)
        })
    }
}

fn logs<T: StorageData>(
    t: &Transaction<T>,
    log_ids: Vec<DbId>,
) -> ServerResult<Vec<Log<ClusterAction>>> {
    Ok(t.exec(
        QueryBuilder::select()
            .elements::<Log<ClusterAction>>()
            .ids(log_ids)
            .query(),
    )?
    .try_into()?)
}

pub(crate) async fn migrate_from_server_db<P: ServerPlatform>(
    server_db: &ServerDb<P>,
    cluster_log: &ClusterLog<P>,
) -> ServerResult<()> {
    if server_db
        .db
        .exec(QueryBuilder::select().ids(CLUSTER_LOG).query())
        .is_err()
    {
        return Ok(());
    }

    if cluster_log
        .0
        .exec(
            QueryBuilder::select()
                .edge_count_from()
                .ids(CLUSTER_LOG)
                .query(),
        )?
        .elements[0]
        .values[0]
        .value
        .to_u64()?
        > 0
    {
        return Err(ServerError::from(
            "Cluster log already has logs, cannot migrate from the server db",
        ));
    }

    let mut log_ids = Vec::new();
    let logs = server_db
        .db
        .exec(
            QueryBuilder::select()
                .search()
                .depth_first()
                .from(CLUSTER_LOG)
                .where_()
                .neighbor()
                .query(),
        )?
        .elements;

    let logs = logs
        .into_iter()
        .map(|e| {
            log_ids.push(e.id);
            e.values
        })
        .rev()
        .collect::<Vec<_>>();

    cluster_log.0.transaction_mut(|t| {
        let ids = t.exec_mut(QueryBuilder::insert().nodes().values(logs).query())?;
        t.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from(CLUSTER_LOG)
                .to(ids)
                .query(),
        )
    })?;

    server_db.db.transaction_mut(|t| {
        t.exec_mut(QueryBuilder::remove().index(COMMITTED).query())?;
        t.exec_mut(QueryBuilder::remove().index(EXECUTED).query())?;
        t.exec_mut(QueryBuilder::remove().ids(log_ids).query())?;
        t.exec_mut(QueryBuilder::remove().ids(CLUSTER_LOG).query())
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::user_add::UserAdd;
    use crate::password;
    use agdb_api::LogLevelFilter;
    use agdb_api::config_impl::ConfigImpl;
    use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_APPEND_SIZE;
    use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_CHUNK_SIZE;
    use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_ENTRIES;
    use agdb_api::config_impl::DEFAULT_LOG_BODY_LIMIT;
    use agdb_api::config_impl::DEFAULT_REQUEST_BODY_LIMIT;
    use agdb_api::config_impl::DEFAULT_TOKEN_EXPIRY_SECONDS;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_platform;
    use std::time::SystemTime;
    use std::time::UNIX_EPOCH;

    fn test_config() -> (Config, Arc<TestPlatform>) {
        password::init(None);

        let config = Config::new(ConfigImpl {
            bind: ":::3000".to_string(),
            address: "http://localhost:3000".to_string(),
            basepath: String::new(),
            static_roots: Vec::new(),
            admin: "admin".to_string(),
            log_level: LogLevelFilter::Info,
            log_body_limit: DEFAULT_LOG_BODY_LIMIT,
            request_body_limit: DEFAULT_REQUEST_BODY_LIMIT,
            data_dir: "/data/".to_string(),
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
            cluster_max_parallel_logs: agdb_api::config_impl::DEFAULT_CLUSTER_MAX_PARALLEL_LOGS,
            cluster_node_id: 0,
            start_time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time should be after unix epoch")
                .as_secs(),
            token_expiry_seconds: DEFAULT_TOKEN_EXPIRY_SECONDS,
            storage: agdb::StorageConfig::default(),
            pepper: None,
        });

        (config, Arc::new(test_platform()))
    }

    fn test_log(index: u64, term: u64, suffix: &str) -> Log<ClusterAction> {
        Log {
            db_id: None,
            index,
            term,
            data: ClusterAction::UserAdd(UserAdd {
                user: format!("user_{suffix}"),
                password: vec![index as u8],
                salt: vec![term as u8],
            }),
        }
    }

    async fn seed_legacy_server_logs(
        server_db: &ServerDb<TestPlatform>,
        logs: &[Log<ClusterAction>],
    ) -> ServerResult<()> {
        server_db.db.transaction_mut(|t| -> ServerResult<()> {
            let indexes: Vec<String> = t.exec(QueryBuilder::select().indexes().query())?.elements
                [0]
            .values
            .iter()
            .map(|kv| kv.key.to_string())
            .collect();

            if !indexes.iter().any(|index| index == EXECUTED) {
                t.exec_mut(QueryBuilder::insert().index(EXECUTED).query())?;
            }

            if !indexes.iter().any(|index| index == COMMITTED) {
                t.exec_mut(QueryBuilder::insert().index(COMMITTED).query())?;
            }

            if t.exec(QueryBuilder::select().ids(CLUSTER_LOG).query())
                .is_err()
            {
                t.exec_mut(QueryBuilder::insert().nodes().aliases(CLUSTER_LOG).query())?;
            }

            for log in logs {
                let log_id = t
                    .exec_mut(QueryBuilder::insert().element(log).query())?
                    .elements[0]
                    .id;
                t.exec_mut(
                    QueryBuilder::insert()
                        .values([[(COMMITTED, false).into(), (EXECUTED, false).into()]])
                        .ids(log_id)
                        .query(),
                )?;
                t.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(CLUSTER_LOG)
                        .to(log_id)
                        .query(),
                )?;
            }

            Ok(())
        })?;

        Ok(())
    }

    async fn legacy_server_log_exists(server_db: &ServerDb<TestPlatform>) -> bool {
        server_db
            .db
            .exec(QueryBuilder::select().ids(CLUSTER_LOG).query())
            .is_ok()
    }

    #[tokio::test]
    async fn migrate_from_server_db_noop_when_nothing_to_migrate() -> ServerResult<()> {
        let (config, platform) = test_config();
        let server_db = crate::server_db::new(
            platform.clone(),
            &config,
            tokio::sync::broadcast::channel(1).0.subscribe(),
        )
        .await?;
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        migrate_from_server_db(&server_db, &cluster_log).await?;

        assert!(!legacy_server_log_exists(&server_db).await);
        assert!(cluster_log.logs_since(0).await?.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn migrate_from_server_db_moves_logs_in_order() -> ServerResult<()> {
        let (config, platform) = test_config();
        let server_db = crate::server_db::new(
            platform.clone(),
            &config,
            tokio::sync::broadcast::channel(1).0.subscribe(),
        )
        .await?;
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
        let logs = vec![
            test_log(1, 1, "first"),
            test_log(2, 1, "second"),
            test_log(3, 2, "third"),
        ];

        seed_legacy_server_logs(&server_db, &logs).await?;
        crate::cluster_log::migrate_from_server_db(&server_db, &cluster_log).await?;

        assert!(!legacy_server_log_exists(&server_db).await);

        let migrated_logs = cluster_log.logs_since(0).await?;
        let migrated_indices = migrated_logs
            .iter()
            .map(|log| log.index)
            .collect::<Vec<_>>();
        let migrated_terms = migrated_logs.iter().map(|log| log.term).collect::<Vec<_>>();

        assert_eq!(migrated_indices, vec![1, 2, 3]);
        assert_eq!(migrated_terms, vec![1, 1, 2]);

        Ok(())
    }

    #[tokio::test]
    async fn migrate_from_server_db_errors_when_both_logs_exist() -> ServerResult<()> {
        let (config, platform) = test_config();
        let server_db = crate::server_db::new(
            platform.clone(),
            &config,
            tokio::sync::broadcast::channel(1).0.subscribe(),
        )
        .await?;
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        seed_legacy_server_logs(&server_db, &[test_log(1, 1, "server")]).await?;
        cluster_log.append_log(&test_log(2, 1, "cluster")).await?;

        let error = migrate_from_server_db(&server_db, &cluster_log)
            .await
            .expect_err("migration should fail when both logs exist");

        assert!(
            error
                .description
                .contains("Cluster log already has logs, cannot migrate from the server db")
        );

        Ok(())
    }

    #[tokio::test]
    async fn prune_removes_entries_up_to_index() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        for i in 1..=10 {
            let db_id = cluster_log
                .append_log(&test_log(i, 1, &format!("entry_{i}")))
                .await?;
            cluster_log.log_committed(db_id).await?;
            cluster_log.log_executed(db_id).await?;
        }

        cluster_log.prune(5).await?;

        let remaining = cluster_log.logs_since(0).await?;
        let indices: Vec<u64> = remaining.iter().map(|l| l.index).collect();
        assert_eq!(indices, vec![6, 7, 8, 9, 10]);

        Ok(())
    }

    #[tokio::test]
    async fn prune_is_idempotent() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        for i in 1..=5 {
            let db_id = cluster_log
                .append_log(&test_log(i, 1, &format!("entry_{i}")))
                .await?;
            cluster_log.log_committed(db_id).await?;
            cluster_log.log_executed(db_id).await?;
        }

        cluster_log.prune(3).await?;
        cluster_log.prune(3).await?;

        let remaining = cluster_log.logs_since(0).await?;
        assert_eq!(remaining.len(), 2);

        Ok(())
    }

    #[tokio::test]
    async fn logs_since_after_prune() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        for i in 1..=10 {
            let db_id = cluster_log
                .append_log(&test_log(i, 1, &format!("entry_{i}")))
                .await?;
            cluster_log.log_committed(db_id).await?;
            cluster_log.log_executed(db_id).await?;
        }

        cluster_log.prune(5).await?;

        // Ask for logs since index 3 — entries 4,5 are pruned, should return 6-10
        let logs = cluster_log.logs_since(3).await?;
        let indices: Vec<u64> = logs.iter().map(|l| l.index).collect();
        assert_eq!(indices, vec![6, 7, 8, 9, 10]);

        // Ask for logs since index 7 — should return 8,9,10
        let logs = cluster_log.logs_since(7).await?;
        let indices: Vec<u64> = logs.iter().map(|l| l.index).collect();
        assert_eq!(indices, vec![8, 9, 10]);

        Ok(())
    }

    #[tokio::test]
    async fn logs_since_sorted_ascending() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        for i in 1..=5 {
            cluster_log
                .append_log(&test_log(i, 1, &format!("entry_{i}")))
                .await?;
        }

        let logs = cluster_log.logs_since(0).await?;
        let indices: Vec<u64> = logs.iter().map(|l| l.index).collect();
        assert_eq!(indices, vec![1, 2, 3, 4, 5]);

        Ok(())
    }

    #[tokio::test]
    async fn cluster_log_state_after_prune() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        for i in 1..=10 {
            cluster_log
                .append_log(&test_log(i, 2, &format!("entry_{i}")))
                .await?;
        }

        cluster_log.prune(7).await?;

        // cluster_log() returns the state of the most recent entry
        let (index, term, _commit) = cluster_log.cluster_log().await?;
        assert_eq!(index, 10);
        assert_eq!(term, 2);

        Ok(())
    }

    #[tokio::test]
    async fn prune_all_entries_but_one() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        for i in 1..=5 {
            let db_id = cluster_log
                .append_log(&test_log(i, 1, &format!("entry_{i}")))
                .await?;
            cluster_log.log_committed(db_id).await?;
            cluster_log.log_executed(db_id).await?;
        }

        cluster_log.prune(4).await?;

        let logs = cluster_log.logs_since(0).await?;
        assert_eq!(logs.len(), 1);

        Ok(())
    }

    // ── Failed-index tracking tests ─────────────────────────────────────

    #[tokio::test]
    async fn set_and_query_failed_indices() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        let db_id1 = cluster_log.append_log(&test_log(1, 1, "a")).await?;
        let db_id2 = cluster_log.append_log(&test_log(2, 1, "b")).await?;
        let _db_id3 = cluster_log.append_log(&test_log(3, 1, "c")).await?;

        cluster_log.set_log_failed(db_id1).await?;
        cluster_log.set_log_failed(db_id2).await?;

        let mut failed = cluster_log.failed_indices().await?;
        failed.sort();
        assert_eq!(failed, vec![1, 2]);

        Ok(())
    }

    #[tokio::test]
    async fn failed_indices_empty_when_none_failed() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        cluster_log.append_log(&test_log(1, 1, "a")).await?;
        cluster_log.append_log(&test_log(2, 1, "b")).await?;

        let failed = cluster_log.failed_indices().await?;
        assert!(failed.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn clear_log_failed_removes_subset() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        let db_id1 = cluster_log.append_log(&test_log(1, 1, "a")).await?;
        let db_id2 = cluster_log.append_log(&test_log(2, 1, "b")).await?;
        let db_id3 = cluster_log.append_log(&test_log(3, 1, "c")).await?;

        cluster_log.set_log_failed(db_id1).await?;
        cluster_log.set_log_failed(db_id2).await?;
        cluster_log.set_log_failed(db_id3).await?;

        // Clear only indices 1 and 3
        cluster_log.clear_log_failed(&[1, 3]).await?;

        let failed = cluster_log.failed_indices().await?;
        assert_eq!(failed, vec![2]);

        Ok(())
    }

    #[tokio::test]
    async fn clear_log_failed_empty_slice_is_noop() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        let db_id1 = cluster_log.append_log(&test_log(1, 1, "a")).await?;
        cluster_log.set_log_failed(db_id1).await?;

        cluster_log.clear_log_failed(&[]).await?;

        let failed = cluster_log.failed_indices().await?;
        assert_eq!(failed, vec![1]);

        Ok(())
    }

    #[tokio::test]
    async fn action_at_index_returns_correct_action() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        cluster_log.append_log(&test_log(1, 1, "first")).await?;
        cluster_log.append_log(&test_log(2, 1, "second")).await?;
        cluster_log.append_log(&test_log(3, 1, "third")).await?;

        let action = cluster_log
            .action_at_index(2)
            .await?
            .expect("should find action at index 2");

        match action {
            ClusterAction::UserAdd(user_add) => {
                assert_eq!(user_add.user, "user_second");
            }
            _ => panic!("expected UserAdd"),
        }

        Ok(())
    }

    #[tokio::test]
    async fn action_at_index_returns_none_for_missing() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        cluster_log.append_log(&test_log(1, 1, "only")).await?;

        let action = cluster_log.action_at_index(99).await?;
        assert!(action.is_none());

        Ok(())
    }

    #[tokio::test]
    async fn set_log_failed_idempotent() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        let db_id1 = cluster_log.append_log(&test_log(1, 1, "a")).await?;
        cluster_log.set_log_failed(db_id1).await?;
        cluster_log.set_log_failed(db_id1).await?;

        let failed = cluster_log.failed_indices().await?;
        assert_eq!(failed, vec![1]);

        Ok(())
    }

    #[tokio::test]
    async fn current_term_is_zero_in_a_log_stored_before_it_was_kept() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
        cluster_log.append_log(&test_log(1, 3, "entry")).await?;

        assert_eq!(cluster_log.current_term().await?, 0);
        assert_eq!(cluster_log.cluster_log().await?, (1, 3, 0));

        Ok(())
    }

    #[tokio::test]
    async fn current_term_survives_reopen_and_leaves_the_log_untouched() -> ServerResult<()> {
        let (config, platform) = test_config();
        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
        cluster_log.append_log(&test_log(1, 3, "entry")).await?;
        cluster_log.set_current_term(5).await?;
        cluster_log.set_current_term(6).await?;
        drop(cluster_log);

        let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

        assert_eq!(cluster_log.current_term().await?, 6);
        assert_eq!(cluster_log.cluster_log().await?, (1, 3, 0));
        assert!(cluster_log.failed_indices().await?.is_empty());

        Ok(())
    }
}
