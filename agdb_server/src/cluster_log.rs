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
const STARTED: &str = "started";
const COMMITTED: &str = "committed";
const INDEX: &str = "index";
const LOG_FAILED: &str = "log_failed";
const INTERRUPTED: &str = "interrupted";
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

    pub(crate) fn append_log(&self, log: &Log<ClusterAction>) -> ServerResult<DbId> {
        self.0
            .transaction_mut(|t: &mut agdb::TransactionMut<'_, ServerStorage<P>>| {
                // WHY: removing the replaced tail in its own transaction loses it without the new log on a crash in between.
                let replaced: Vec<DbId> = t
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
                    .filter(|e| e.values[0].value.to_u64().unwrap_or_default() >= log.index)
                    .map(|e| e.id)
                    .collect();
                t.exec_mut(QueryBuilder::remove().ids(replaced).query())?;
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

    pub(crate) fn cluster_log(&self) -> ServerResult<(u64, u64, u64)> {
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
    pub(crate) fn current_term(&self) -> ServerResult<u64> {
        Ok(self
            .0
            .exec(QueryBuilder::select().ids(CLUSTER_LOG).query())?
            .elements
            .first()
            .and_then(|e| e.values.iter().find(|kv| kv.key == CURRENT_TERM.into()))
            .and_then(|kv| kv.value.to_u64().ok())
            .unwrap_or(0))
    }

    pub(crate) fn set_current_term(&self, term: u64) -> ServerResult<()> {
        self.0.exec_mut(
            QueryBuilder::insert()
                .values([[(CURRENT_TERM, term).into()]])
                .ids(CLUSTER_LOG)
                .query(),
        )?;
        Ok(())
    }

    pub(crate) fn log_committed(&self, log_id: DbId) -> ServerResult<()> {
        self.0
            .exec_mut(QueryBuilder::remove().values(COMMITTED).ids(log_id).query())?;
        Ok(())
    }

    pub(crate) fn log_executed(&self, log_id: DbId) -> ServerResult<()> {
        self.0
            .exec_mut(QueryBuilder::remove().values(EXECUTED).ids(log_id).query())?;
        Ok(())
    }

    pub(crate) fn log_started(&self, log_id: DbId) -> ServerResult<()> {
        self.logs_started(vec![log_id])
    }

    pub(crate) fn logs_started(&self, log_ids: Vec<DbId>) -> ServerResult<()> {
        if log_ids.is_empty() {
            return Ok(());
        }

        self.0.exec_mut(
            QueryBuilder::insert()
                .values_uniform([(EXECUTED, STARTED).into()])
                .ids(log_ids)
                .query(),
        )?;
        Ok(())
    }

    // WHY: a log running when the node stopped may or may not have stored its effect, it is reported failed so the leader resyncs its db.
    pub(crate) fn fail_started(&self) -> ServerResult<Vec<u64>> {
        self.0.transaction_mut(|t| {
            let started = t.exec(
                QueryBuilder::select()
                    .values(INDEX)
                    .search()
                    .index(EXECUTED)
                    .value(STARTED)
                    .query(),
            )?;
            let ids: Vec<DbId> = started.elements.iter().map(|e| e.id).collect();

            if ids.is_empty() {
                return Ok(vec![]);
            }

            t.exec_mut(
                QueryBuilder::insert()
                    .values_uniform([(LOG_FAILED, true).into(), (INTERRUPTED, true).into()])
                    .ids(ids.clone())
                    .query(),
            )?;
            t.exec_mut(QueryBuilder::remove().values(EXECUTED).ids(ids).query())?;
            let mut indices: Vec<u64> = started
                .elements
                .iter()
                .map(|e| e.values[0].value.to_u64().unwrap_or_default())
                .collect();
            indices.sort_unstable();
            Ok(indices)
        })
    }

    pub(crate) fn logs_unexecuted(&self, index: u64) -> ServerResult<Vec<Log<ClusterAction>>> {
        self.logs_until(index, EXECUTED)
    }

    pub(crate) fn logs_uncommitted(&self, index: u64) -> ServerResult<Vec<Log<ClusterAction>>> {
        self.logs_until(index, COMMITTED)
    }

    fn logs_until(&self, index: u64, label: &str) -> ServerResult<Vec<Log<ClusterAction>>> {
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

    pub(crate) fn prune(&self, up_to_index: u64) -> ServerResult<()> {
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

    pub(crate) fn set_log_failed(&self, log_id: DbId) -> ServerResult<()> {
        self.0.exec_mut(
            QueryBuilder::insert()
                .values([[(LOG_FAILED, true).into()]])
                .ids(log_id)
                .query(),
        )?;
        Ok(())
    }

    pub(crate) fn clear_log_failed(&self, indices: &[u64]) -> ServerResult<()> {
        if indices.is_empty() {
            return Ok(());
        }

        self.0.exec_mut(
            QueryBuilder::remove()
                .values([LOG_FAILED, INTERRUPTED])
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

    pub(crate) fn failed_indices(&self) -> ServerResult<Vec<u64>> {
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

    /// The given failed logs that failed because the node stopped while they were executing.
    pub(crate) fn interrupted_among(&self, indices: &[u64]) -> ServerResult<Vec<u64>> {
        if indices.is_empty() {
            return Ok(vec![]);
        }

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
                    .keys(INTERRUPTED)
                    .and()
                    .key(INDEX)
                    .any(indices.to_vec())
                    .query(),
            )?
            .elements
            .iter()
            .filter_map(|e| e.values[0].value.to_u64().ok())
            .collect())
    }

    pub(crate) fn term_at(&self, index: u64) -> ServerResult<Option<u64>> {
        Ok(self
            .0
            .exec(
                QueryBuilder::select()
                    .values(TERM)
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
            .elements
            .first()
            .and_then(|e| e.values[0].value.to_u64().ok()))
    }

    pub(crate) fn action_at_index(&self, index: u64) -> ServerResult<Option<ClusterAction>> {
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

    pub(crate) fn logs_since(&self, from_index: u64) -> ServerResult<Vec<Log<ClusterAction>>> {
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
        let copied = cluster_log
            .0
            .exec(
                QueryBuilder::select()
                    .search()
                    .depth_first()
                    .from(CLUSTER_LOG)
                    .where_()
                    .neighbor()
                    .query(),
            )?
            .elements
            .into_iter()
            .map(|e| e.values)
            .rev()
            .collect::<Vec<_>>();

        // WHY: a crash between the copy and the cleanup below leaves the same logs in both databases.
        if copied != logs {
            return Err(ServerError::from(
                "Cluster log already has logs, cannot migrate from the server db",
            ));
        }
    } else {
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
    }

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
            start_time: 0,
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

    mod migrate_from_server_db {
        use super::*;

        #[tokio::test]
        async fn migrate_from_server_db_with_nothing_to_migrate_should_do_nothing()
        -> ServerResult<()> {
            // GIVEN
            let (config, platform) = test_config();
            let server_db = crate::server_db::new(
                platform.clone(),
                &config,
                tokio::sync::broadcast::channel(1).0.subscribe(),
            )
            .await?;
            let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

            // WHEN
            migrate_from_server_db(&server_db, &cluster_log).await?;

            // THEN
            assert!(!legacy_server_log_exists(&server_db).await);
            assert!(cluster_log.logs_since(0)?.is_empty());

            Ok(())
        }

        #[tokio::test]
        async fn migrate_from_server_db_should_move_the_logs_in_order() -> ServerResult<()> {
            // GIVEN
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

            // WHEN
            crate::cluster_log::migrate_from_server_db(&server_db, &cluster_log).await?;

            // THEN
            assert!(!legacy_server_log_exists(&server_db).await);

            let migrated_logs = cluster_log.logs_since(0)?;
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
        async fn migrate_from_server_db_with_both_logs_should_fail() -> ServerResult<()> {
            // GIVEN
            let (config, platform) = test_config();
            let server_db = crate::server_db::new(
                platform.clone(),
                &config,
                tokio::sync::broadcast::channel(1).0.subscribe(),
            )
            .await?;
            let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

            seed_legacy_server_logs(&server_db, &[test_log(1, 1, "server")]).await?;
            cluster_log.append_log(&test_log(2, 1, "cluster"))?;

            // WHEN
            let error = migrate_from_server_db(&server_db, &cluster_log)
                .await
                .expect_err("migration should fail when both logs exist");

            // THEN
            assert!(
                error
                    .description
                    .contains("Cluster log already has logs, cannot migrate from the server db")
            );

            Ok(())
        }

        #[tokio::test]
        async fn migrate_from_server_db_crashing_at_any_write_should_complete_on_restart() {
            for writes in 0.. {
                // GIVEN
                let (_, platform) = test_config();
                let config = Config::new(ConfigImpl {
                    data_dir: format!("/migrate_crash_{writes}"),
                    storage: agdb::StorageConfig {
                        sync_mode: agdb::SyncMode::Strict,
                        ..Default::default()
                    },
                    ..crate::config::default_config()
                });
                let server_db = crate::server_db::new(
                    platform.clone(),
                    &config,
                    tokio::sync::broadcast::channel(1).0.subscribe(),
                )
                .await
                .unwrap();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config)
                    .await
                    .unwrap();
                let logs = vec![
                    test_log(1, 1, "first"),
                    test_log(2, 1, "second"),
                    test_log(3, 2, "third"),
                ];
                seed_legacy_server_logs(&server_db, &logs).await.unwrap();
                platform.fs.set_io_errors(
                    agplatform::test_platform::test_fs::FsOp::Write,
                    &config.data_dir,
                    std::iter::repeat_n(None, writes).chain([Some(std::io::ErrorKind::Other)]),
                );

                // WHEN
                let migrated = migrate_from_server_db(&server_db, &cluster_log).await;
                platform.fs.crash();
                platform.fs.clear_faults();
                drop((server_db, cluster_log));
                let server_db = crate::server_db::new(
                    platform.clone(),
                    &config,
                    tokio::sync::broadcast::channel(1).0.subscribe(),
                )
                .await
                .unwrap();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config)
                    .await
                    .unwrap();
                let restarted = migrate_from_server_db(&server_db, &cluster_log).await;

                // THEN
                assert!(
                    restarted.is_ok(),
                    "a crash at write {writes}: {restarted:?}"
                );
                assert!(!legacy_server_log_exists(&server_db).await);
                let indices = cluster_log
                    .logs_since(0)
                    .unwrap()
                    .iter()
                    .map(|log| (log.index, log.term))
                    .collect::<Vec<_>>();
                assert_eq!(
                    indices,
                    vec![(1, 1), (2, 1), (3, 2)],
                    "a crash at write {writes}"
                );
                if migrated.is_ok() {
                    break;
                }
            }
        }
    }

    mod cluster_log {
        use super::*;

        mod prune {
            use super::*;

            #[tokio::test]
            async fn prune_should_remove_the_entries_up_to_the_index() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                for i in 1..=10 {
                    let db_id = cluster_log.append_log(&test_log(i, 1, &format!("entry_{i}")))?;
                    cluster_log.log_committed(db_id)?;
                    cluster_log.log_executed(db_id)?;
                }

                // WHEN
                cluster_log.prune(5)?;

                // THEN
                let remaining = cluster_log.logs_since(0)?;
                let indices: Vec<u64> = remaining.iter().map(|l| l.index).collect();
                assert_eq!(indices, vec![6, 7, 8, 9, 10]);

                Ok(())
            }

            #[tokio::test]
            async fn prune_twice_should_remove_the_entries_once() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                for i in 1..=5 {
                    let db_id = cluster_log.append_log(&test_log(i, 1, &format!("entry_{i}")))?;
                    cluster_log.log_committed(db_id)?;
                    cluster_log.log_executed(db_id)?;
                }

                // WHEN
                cluster_log.prune(3)?;
                cluster_log.prune(3)?;

                // THEN
                let remaining = cluster_log.logs_since(0)?;
                assert_eq!(remaining.len(), 2);

                Ok(())
            }

            #[tokio::test]
            async fn prune_up_to_the_last_but_one_entry_should_keep_the_last_entry()
            -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                for i in 1..=5 {
                    let db_id = cluster_log.append_log(&test_log(i, 1, &format!("entry_{i}")))?;
                    cluster_log.log_committed(db_id)?;
                    cluster_log.log_executed(db_id)?;
                }

                // WHEN
                cluster_log.prune(4)?;

                // THEN
                let logs = cluster_log.logs_since(0)?;
                assert_eq!(logs.len(), 1);

                Ok(())
            }
        }

        mod logs_since {
            use super::*;

            #[tokio::test]
            async fn logs_since_a_pruned_index_should_return_the_remaining_entries()
            -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                for i in 1..=10 {
                    let db_id = cluster_log.append_log(&test_log(i, 1, &format!("entry_{i}")))?;
                    cluster_log.log_committed(db_id)?;
                    cluster_log.log_executed(db_id)?;
                }

                cluster_log.prune(5)?;

                // WHEN
                let logs = cluster_log.logs_since(3)?;
                let indices: Vec<u64> = logs.iter().map(|l| l.index).collect();

                // THEN
                assert_eq!(indices, vec![6, 7, 8, 9, 10]);

                // AND
                let logs = cluster_log.logs_since(7)?;
                let indices: Vec<u64> = logs.iter().map(|l| l.index).collect();
                assert_eq!(indices, vec![8, 9, 10]);

                Ok(())
            }

            #[tokio::test]
            async fn logs_since_should_return_the_entries_in_ascending_order() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                for i in 1..=5 {
                    cluster_log.append_log(&test_log(i, 1, &format!("entry_{i}")))?;
                }

                // WHEN
                let logs = cluster_log.logs_since(0)?;
                let indices: Vec<u64> = logs.iter().map(|l| l.index).collect();

                // THEN
                assert_eq!(indices, vec![1, 2, 3, 4, 5]);

                Ok(())
            }
        }

        #[allow(clippy::module_inception)]
        mod cluster_log {
            use super::*;

            #[tokio::test]
            async fn cluster_log_after_prune_should_return_the_last_entry() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                for i in 1..=10 {
                    cluster_log.append_log(&test_log(i, 2, &format!("entry_{i}")))?;
                }

                cluster_log.prune(7)?;

                // WHEN
                let (index, term, _commit) = cluster_log.cluster_log()?;

                // THEN
                assert_eq!(index, 10);
                assert_eq!(term, 2);

                Ok(())
            }
        }

        mod log_started {
            use super::*;

            #[tokio::test]
            async fn log_started_should_keep_the_log_from_running_again() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
                let db_id = cluster_log.append_log(&test_log(1, 1, "a"))?;
                cluster_log.log_committed(db_id)?;
                // WHEN
                cluster_log.log_started(db_id)?;
                // THEN
                assert!(cluster_log.logs_unexecuted(1)?.is_empty());
                Ok(())
            }

            #[tokio::test]
            async fn log_started_should_keep_the_log_from_a_prune() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
                for index in 1..=3 {
                    let db_id = cluster_log.append_log(&test_log(index, 1, "a"))?;
                    cluster_log.log_committed(db_id)?;
                    if index == 1 {
                        cluster_log.log_started(db_id)?;
                    } else {
                        cluster_log.log_executed(db_id)?;
                    }
                }
                // WHEN
                cluster_log.prune(2)?;
                // THEN
                assert_eq!(cluster_log.fail_started()?, vec![1]);
                Ok(())
            }
        }

        mod fail_started {
            use super::*;

            #[tokio::test]
            async fn fail_started_should_report_the_started_logs_failed_and_executed()
            -> ServerResult<()> {
                // GIVEN: logs running when the node stopped, their effect may or may not be stored
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
                let mut ids = vec![];
                for index in 1..=3 {
                    let db_id = cluster_log.append_log(&test_log(index, 1, "a"))?;
                    cluster_log.log_committed(db_id)?;
                    ids.push(db_id);
                }
                cluster_log.log_started(ids[1])?;
                cluster_log.log_started(ids[2])?;
                // WHEN
                let failed = cluster_log.fail_started()?;
                // THEN
                assert_eq!(failed, vec![2, 3]);
                // AND
                let mut indices = cluster_log.failed_indices()?;
                indices.sort();
                assert_eq!(indices, vec![2, 3]);
                let unexecuted: Vec<u64> = cluster_log
                    .logs_unexecuted(3)?
                    .iter()
                    .map(|l| l.index)
                    .collect();
                assert_eq!(unexecuted, vec![1]);
                Ok(())
            }

            #[tokio::test]
            async fn fail_started_twice_should_report_the_logs_once() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
                let db_id = cluster_log.append_log(&test_log(1, 1, "a"))?;
                cluster_log.log_committed(db_id)?;
                cluster_log.log_started(db_id)?;
                cluster_log.fail_started()?;
                // WHEN
                let failed = cluster_log.fail_started()?;
                // THEN
                assert!(failed.is_empty());
                Ok(())
            }

            #[tokio::test]
            async fn fail_started_without_started_logs_should_be_empty() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
                let db_id = cluster_log.append_log(&test_log(1, 1, "a"))?;
                cluster_log.log_committed(db_id)?;
                // WHEN
                let failed = cluster_log.fail_started()?;
                // THEN
                assert!(failed.is_empty());
                assert!(cluster_log.failed_indices()?.is_empty());
                Ok(())
            }
        }

        mod set_log_failed {
            use super::*;

            #[tokio::test]
            async fn set_log_failed_should_report_the_index_as_failed() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                let db_id1 = cluster_log.append_log(&test_log(1, 1, "a"))?;
                let db_id2 = cluster_log.append_log(&test_log(2, 1, "b"))?;
                let _db_id3 = cluster_log.append_log(&test_log(3, 1, "c"))?;

                // WHEN
                cluster_log.set_log_failed(db_id1)?;
                cluster_log.set_log_failed(db_id2)?;

                // THEN
                let mut failed = cluster_log.failed_indices()?;
                failed.sort();
                assert_eq!(failed, vec![1, 2]);

                Ok(())
            }

            #[tokio::test]
            async fn set_log_failed_twice_should_report_the_index_once() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                let db_id1 = cluster_log.append_log(&test_log(1, 1, "a"))?;

                // WHEN
                cluster_log.set_log_failed(db_id1)?;
                cluster_log.set_log_failed(db_id1)?;

                // THEN
                let failed = cluster_log.failed_indices()?;
                assert_eq!(failed, vec![1]);

                Ok(())
            }
        }

        mod failed_indices {
            use super::*;

            #[tokio::test]
            async fn failed_indices_without_failed_logs_should_be_empty() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                cluster_log.append_log(&test_log(1, 1, "a"))?;
                cluster_log.append_log(&test_log(2, 1, "b"))?;

                // WHEN
                let failed = cluster_log.failed_indices()?;

                // THEN
                assert!(failed.is_empty());

                Ok(())
            }
        }

        mod clear_log_failed {
            use super::*;

            #[tokio::test]
            async fn clear_log_failed_should_clear_only_the_given_indices() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                let db_id1 = cluster_log.append_log(&test_log(1, 1, "a"))?;
                let db_id2 = cluster_log.append_log(&test_log(2, 1, "b"))?;
                let db_id3 = cluster_log.append_log(&test_log(3, 1, "c"))?;

                cluster_log.set_log_failed(db_id1)?;
                cluster_log.set_log_failed(db_id2)?;
                cluster_log.set_log_failed(db_id3)?;

                // WHEN
                cluster_log.clear_log_failed(&[1, 3])?;

                // THEN
                let failed = cluster_log.failed_indices()?;
                assert_eq!(failed, vec![2]);

                Ok(())
            }

            #[tokio::test]
            async fn clear_log_failed_without_indices_should_keep_the_failed_logs()
            -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                let db_id1 = cluster_log.append_log(&test_log(1, 1, "a"))?;
                cluster_log.set_log_failed(db_id1)?;

                // WHEN
                cluster_log.clear_log_failed(&[])?;

                // THEN
                let failed = cluster_log.failed_indices()?;
                assert_eq!(failed, vec![1]);

                Ok(())
            }
        }

        mod action_at_index {
            use super::*;

            #[tokio::test]
            async fn action_at_index_should_return_the_action_at_the_index() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                cluster_log.append_log(&test_log(1, 1, "first"))?;
                cluster_log.append_log(&test_log(2, 1, "second"))?;
                cluster_log.append_log(&test_log(3, 1, "third"))?;

                // WHEN
                let action = cluster_log
                    .action_at_index(2)?
                    .expect("should find action at index 2");

                // THEN
                match action {
                    ClusterAction::UserAdd(user_add) => {
                        assert_eq!(user_add.user, "user_second");
                    }
                    _ => panic!("expected UserAdd"),
                }

                Ok(())
            }

            #[tokio::test]
            async fn action_at_index_past_the_log_should_return_none() -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                cluster_log.append_log(&test_log(1, 1, "only"))?;

                // WHEN
                let action = cluster_log.action_at_index(99)?;

                // THEN
                assert!(action.is_none());

                Ok(())
            }
        }

        mod current_term {
            use super::*;

            #[tokio::test]
            async fn current_term_of_a_log_stored_before_it_was_kept_should_be_zero()
            -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
                cluster_log.append_log(&test_log(1, 3, "entry"))?;

                // THEN
                assert_eq!(cluster_log.current_term()?, 0);
                assert_eq!(cluster_log.cluster_log()?, (1, 3, 0));

                Ok(())
            }

            #[tokio::test]
            async fn current_term_should_survive_a_reopen_and_leave_the_log_untouched()
            -> ServerResult<()> {
                // GIVEN
                let (config, platform) = test_config();
                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;
                cluster_log.append_log(&test_log(1, 3, "entry"))?;
                cluster_log.set_current_term(5)?;
                cluster_log.set_current_term(6)?;

                // WHEN
                drop(cluster_log);

                let cluster_log = crate::cluster_log::new(platform.clone(), &config).await?;

                // THEN
                assert_eq!(cluster_log.current_term()?, 6);
                assert_eq!(cluster_log.cluster_log()?, (1, 3, 0));
                assert!(cluster_log.failed_indices()?.is_empty());

                Ok(())
            }
        }
    }
}
