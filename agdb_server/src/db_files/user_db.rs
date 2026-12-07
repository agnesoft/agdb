use crate::db_files::ErrorCode;
use crate::db_files::ServerError;
use crate::server_error::ServerResult;
use crate::server_error::is_storage;
use crate::server_error::storage_description;
use crate::server_error::storage_error;
use crate::server_state::ServerPlatform;
use crate::utilities::log_migration;
use agdb::AnyStorageImpl;
use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbImpl;
use agdb::FileStorageImpl;
use agdb::FileStorageMemoryMappedImpl;
use agdb::MemoryStorageImpl;
use agdb::QueryConditionData;
use agdb::QueryId;
use agdb::QueryIds;
use agdb::QueryResult;
use agdb::QueryType;
use agdb::SearchQuery;
use agdb::StorageConfig;
use agdb::Transaction;
use agdb::TransactionMut;
use agdb_api::DbKind;
use agdb_api::Queries;
use agdb_api::QueryAudit;
use agplatform::PlatformImpl;
use std::sync::Arc;

pub(crate) type UserStorage<P> = AnyStorageImpl<P>;

pub(crate) struct UserDb<P: ServerPlatform = PlatformImpl>(
    pub(crate) Arc<DbImpl<UserStorage<P>>>,
    pub(crate) DbKind,
);

impl<P: ServerPlatform> Clone for UserDb<P> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), self.1)
    }
}

impl<P: ServerPlatform> UserDb<P> {
    pub(crate) fn new(
        platform: &Arc<P>,
        name: &str,
        db_type: DbKind,
        config: StorageConfig,
    ) -> ServerResult<Self> {
        let db = open(platform, name, db_type).map_err(|e| {
            DbError::db(
                DbErrorType::DbCreate,
                format!("Failed to create database: {name}"),
            )
            .caused_by(e)
        })?;
        db.set_storage_config(config);
        log_migration(name, &db);
        Ok(Self(Arc::new(db), db_type))
    }

    pub(crate) fn empty(
        platform: &Arc<P>,
        name: &str,
        config: StorageConfig,
    ) -> ServerResult<Self> {
        let db = DbImpl::with_data(UserStorage::Memory(
            MemoryStorageImpl::from_buffer_with_platform(platform.clone(), name, Vec::new()),
        ));
        db.map(|db| {
            db.set_storage_config(config);
            Self(Arc::new(db), DbKind::Memory)
        })
        .map_err(ServerError::from)
    }

    pub(crate) fn exec(&self, mut queries: Queries) -> ServerResult<Vec<QueryResult>> {
        self.0.transaction(|t| {
            let mut results = vec![];

            for q in queries.0.iter_mut() {
                let result = t_exec(t, q, &results)?;
                results.push(result);
            }

            Ok(results)
        })
    }

    pub(crate) fn exec_mut(
        &self,
        queries: Queries,
        username: &str,
        timestamp: u64,
        stamp: u64,
    ) -> ServerResult<(Vec<QueryResult>, Vec<QueryAudit>)> {
        self.0.transaction_mut(|t| {
            if stamp != 0 {
                t.set_stamp(stamp);
            }
            let mut audit = vec![];
            let mut results = vec![];
            for q in queries.0 {
                let result = t_exec_mut(t, q, &results, &mut audit, username, timestamp)?;
                results.push(result);
            }

            Ok((results, audit))
        })
    }

    pub(crate) fn stamp(&self) -> ServerResult<u64> {
        Ok(self.0.transaction(|t| t.stamp())?)
    }

    pub(crate) fn set_stamp(&self, stamp: u64) -> ServerResult<()> {
        self.0.transaction_mut(|t| -> ServerResult<()> {
            t.set_stamp(stamp);
            Ok(())
        })
    }

    pub(crate) fn swap_stamp(&self, stamp: u64) -> ServerResult<u64> {
        self.0
            .transaction_mut(|t| -> Result<u64, DbError> {
                let previous = t.stamp();
                t.set_stamp(stamp);
                Ok(previous)
            })
            .map_err(ServerError::from)
    }

    pub(crate) fn optimize_storage(&self) -> ServerResult<()> {
        self.0.optimize_storage()?;
        Ok(())
    }

    pub(crate) fn rename(&self, target_name: &str) -> ServerResult<()> {
        self.0.rename(target_name)?;
        Ok(())
    }

    pub(crate) fn size(&self) -> u64 {
        self.0.size()
    }
}

fn open<P: ServerPlatform>(
    platform: &Arc<P>,
    name: &str,
    db_type: DbKind,
) -> Result<DbImpl<UserStorage<P>>, DbError> {
    let platform = platform.clone();
    DbImpl::with_data(match db_type {
        DbKind::Memory => UserStorage::Memory(MemoryStorageImpl::with_platform(platform, name)?),
        DbKind::File => UserStorage::File(FileStorageImpl::with_platform(platform, name)?),
        DbKind::Mapped => {
            UserStorage::MemoryMapped(FileStorageMemoryMappedImpl::with_platform(platform, name)?)
        }
    })
}

fn t_exec<P: ServerPlatform>(
    t: &Transaction<UserStorage<P>>,
    q: &mut QueryType,
    results: &[QueryResult],
) -> ServerResult<QueryResult> {
    match q {
        QueryType::Search(q) => {
            inject_results_search(q, results)?;
            t.exec(&*q)
        }
        QueryType::SelectAliases(q) => {
            inject_results(&mut q.0, results)?;
            t.exec(&*q)
        }
        QueryType::SelectAllAliases(q) => t.exec(&*q),
        QueryType::SelectAllEdgeCount(q) => t.exec(&*q),
        QueryType::SelectEdgeCount(q) => t.exec(&*q),
        QueryType::SelectIndexes(q) => t.exec(&*q),
        QueryType::SelectKeys(q) => {
            inject_results(&mut q.0, results)?;
            t.exec(&*q)
        }
        QueryType::SelectKeyCount(q) => {
            inject_results(&mut q.0, results)?;
            t.exec(&*q)
        }
        QueryType::SelectNodeCount(q) => t.exec(&*q),
        QueryType::SelectValues(q) => {
            inject_results(&mut q.ids, results)?;
            t.exec(&*q)
        }
        _ => Err(DbError::query(
            agdb::DbErrorType::NotAllowed,
            "mutable query not allowed",
        )),
    }
    .map_err(query_error)
}

fn audit_query(user: &str, audit: &mut Vec<QueryAudit>, query: QueryType, timestamp: u64) {
    audit.push(QueryAudit {
        timestamp,
        username: user.to_string(),
        query,
    });
}

fn t_exec_mut<P: ServerPlatform>(
    t: &mut TransactionMut<UserStorage<P>>,
    mut q: QueryType,
    results: &[QueryResult],
    audit: &mut Vec<QueryAudit>,
    username: &str,
    timestamp: u64,
) -> ServerResult<QueryResult> {
    let mut do_audit = false;

    let r = match &mut q {
        QueryType::Search(q) => {
            inject_results_search(q, results)?;
            t.exec(&*q)
        }
        QueryType::SelectAliases(q) => {
            inject_results(&mut q.0, results)?;
            t.exec(&*q)
        }
        QueryType::SelectAllAliases(q) => t.exec(&*q),
        QueryType::SelectAllEdgeCount(q) => t.exec(&*q),
        QueryType::SelectEdgeCount(q) => t.exec(&*q),
        QueryType::SelectIndexes(q) => t.exec(&*q),
        QueryType::SelectKeys(q) => {
            inject_results(&mut q.0, results)?;
            t.exec(&*q)
        }
        QueryType::SelectKeyCount(q) => {
            inject_results(&mut q.0, results)?;
            t.exec(&*q)
        }
        QueryType::SelectNodeCount(q) => t.exec(&*q),
        QueryType::SelectValues(q) => {
            inject_results(&mut q.ids, results)?;
            t.exec(&*q)
        }
        QueryType::InsertAlias(q) => {
            do_audit = true;
            inject_results(&mut q.ids, results)?;
            t.exec_mut(&*q)
        }
        QueryType::InsertEdges(q) => {
            do_audit = true;
            inject_results(&mut q.ids, results)?;
            inject_results(&mut q.from, results)?;
            inject_results(&mut q.to, results)?;

            t.exec_mut(&*q)
        }
        QueryType::InsertNodes(q) => {
            do_audit = true;
            inject_results(&mut q.ids, results)?;
            t.exec_mut(&*q)
        }
        QueryType::InsertValues(q) => {
            do_audit = true;
            inject_results(&mut q.ids, results)?;
            t.exec_mut(&*q)
        }
        QueryType::Remove(q) => {
            do_audit = true;
            inject_results(&mut q.0, results)?;
            t.exec_mut(&*q)
        }
        QueryType::InsertIndex(q) => {
            do_audit = true;
            t.exec_mut(&*q)
        }
        QueryType::RemoveAliases(q) => {
            do_audit = true;
            t.exec_mut(&*q)
        }
        QueryType::RemoveIndex(q) => {
            do_audit = true;
            t.exec_mut(&*q)
        }
        QueryType::RemoveValues(q) => {
            do_audit = true;
            inject_results(&mut q.0.ids, results)?;
            t.exec_mut(&*q)
        }
    };

    if do_audit {
        audit_query(username, audit, q, timestamp);
    }

    r.map_err(query_error)
}

fn query_error(error: DbError) -> ServerError {
    if is_storage(&error) {
        storage_error(storage_description(&error))
    } else {
        ServerError::new(ErrorCode::DbError.into(), &error.description)
    }
}

fn id_or_result(id: QueryId, results: &[QueryResult]) -> ServerResult<QueryId> {
    if let QueryId::Alias(alias) = &id
        && let Some(index) = alias.strip_prefix(':')
        && let Ok(index) = index.parse::<usize>()
    {
        return Ok(QueryId::Id(
            results
                .get(index)
                .ok_or(ServerError::new(
                    ErrorCode::DbError.into(),
                    &format!(
                        "Results index out of bounds '{index}' (> {})",
                        results.len()
                    ),
                ))?
                .elements
                .first()
                .ok_or(ServerError::new(
                    ErrorCode::DbError.into(),
                    "No element found in the result",
                ))?
                .id,
        ));
    }

    Ok(id)
}

fn inject_results(ids: &mut QueryIds, results: &[QueryResult]) -> ServerResult<()> {
    if let QueryIds::One(QueryId::Alias(alias)) = ids
        && alias.starts_with(':')
    {
        let alias = std::mem::take(alias);
        *ids = QueryIds::Ids(vec![QueryId::Alias(alias)]);
    }

    match ids {
        QueryIds::Ids(ids) => inject_results_ids(ids, results),
        QueryIds::Search(search) => inject_results_search(search, results),
        QueryIds::One(_) => Ok(()),
    }
    .map_err(|mut e| {
        e.status = ErrorCode::DbError.into();
        e
    })
}

fn inject_results_search(search: &mut SearchQuery, results: &[QueryResult]) -> ServerResult<()> {
    search.origin = id_or_result(search.origin.clone(), results)?;
    search.destination = id_or_result(search.destination.clone(), results)?;

    for c in &mut search.conditions {
        if let QueryConditionData::Ids(ids) = &mut c.data {
            inject_results_ids(ids, results)?;
        }
    }

    Ok(())
}

fn inject_results_ids(ids: &mut Vec<QueryId>, results: &[QueryResult]) -> ServerResult<()> {
    for i in (0..ids.len()).rev() {
        if let QueryId::Alias(alias) = &ids[i]
            && let Some(index) = alias.strip_prefix(':')
            && let Ok(index) = index.parse::<usize>()
        {
            let result_ids = results
                .get(index)
                .ok_or(ServerError::new(
                    ErrorCode::DbError.into(),
                    &format!(
                        "Results index out of bounds '{index}' (> {})",
                        results.len()
                    ),
                ))?
                .ids()
                .into_iter()
                .map(QueryId::Id)
                .collect::<Vec<QueryId>>();
            ids.splice(i..i + 1, result_ids);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agdb::QueryBuilder;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_platform;
    use axum::http::StatusCode;

    fn db() -> UserDb<TestPlatform> {
        UserDb::empty(&Arc::new(test_platform()), "/db", StorageConfig::default()).unwrap()
    }

    fn read_queries_with_missing_results() -> [QueryType; 7] {
        [
            QueryBuilder::select().aliases().ids(":0").query().into(),
            QueryBuilder::select().keys().ids(":0").query().into(),
            QueryBuilder::select().key_count().ids(":0").query().into(),
            QueryBuilder::select().ids(":0").query().into(),
            QueryBuilder::search().from(":0").query().into(),
            QueryBuilder::search().from(1).to(":0").query().into(),
            QueryBuilder::search()
                .elements()
                .where_()
                .ids(":0")
                .query()
                .into(),
        ]
    }

    fn missing_result(error: ServerError) {
        assert_eq!(error.status, StatusCode::from(ErrorCode::DbError));
        assert!(
            error
                .description
                .contains("Results index out of bounds '0'")
        );
    }

    mod query_error {
        use super::*;

        #[test]
        fn query_error_for_a_storage_failure_should_report_a_local_fault() {
            let cause = DbError::storage(DbErrorType::NotEnoughData, "short read");
            let error = query_error(cause);
            assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
            assert!(error.description.contains("short read"));
            assert!(!error.is_deterministic());
        }
    }

    mod user_db {
        use super::*;

        mod stamp {
            use super::*;
            use agplatform::test_platform::test_fs::FsOp;

            #[test]
            fn stamp_after_a_failed_storage_recovery_should_report_a_local_fault() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let db =
                    UserDb::new(&platform, "/db", DbKind::File, StorageConfig::default()).unwrap();
                db.set_stamp(1).unwrap();
                platform
                    .fs
                    .set_io_error(FsOp::Write, "/db", std::io::ErrorKind::StorageFull);
                assert!(db.set_stamp(2).is_err());

                // WHEN
                let error = db.stamp().unwrap_err();

                // THEN
                assert_eq!(error.status, StatusCode::INSUFFICIENT_STORAGE);
                assert!(!error.is_deterministic());

                // AND
                platform.fs.clear_faults();
                db.set_stamp(3).unwrap();
                assert_eq!(db.stamp().unwrap(), 3);
            }
        }

        mod exec {
            use super::*;

            #[test]
            fn exec_with_a_reference_to_a_missing_result_should_fail() {
                let db = db();
                for query in read_queries_with_missing_results() {
                    missing_result(db.exec(Queries(vec![query])).unwrap_err());
                }
            }

            #[test]
            fn exec_search_from_an_empty_result_should_fail() {
                let db = db();
                let error = db
                    .exec(Queries(vec![
                        QueryBuilder::search().elements().query().into(),
                        QueryBuilder::search().from(":0").query().into(),
                    ]))
                    .unwrap_err();
                assert_eq!(error.description, "No element found in the result");
            }

            #[test]
            fn exec_with_a_mutating_query_should_reject_it() {
                let db = db();
                let error = db
                    .exec(Queries(vec![
                        QueryBuilder::insert().nodes().count(1).query().into(),
                    ]))
                    .unwrap_err();
                assert_eq!(error.status, StatusCode::from(ErrorCode::DbError));
                assert_eq!(error.description, "mutable query not allowed");
            }
        }

        mod exec_mut {
            use super::*;

            #[test]
            fn exec_mut_with_a_reference_to_a_missing_result_should_roll_back_the_stamp() {
                // GIVEN
                let db = db();
                db.set_stamp(1).unwrap();
                let mut queries = read_queries_with_missing_results().to_vec();
                queries.extend([
                    QueryBuilder::insert()
                        .aliases("node")
                        .ids(":0")
                        .query()
                        .into(),
                    QueryBuilder::insert()
                        .edges()
                        .ids(":0")
                        .from(1)
                        .to(2)
                        .query()
                        .into(),
                    QueryBuilder::insert()
                        .edges()
                        .from(":0")
                        .to(2)
                        .query()
                        .into(),
                    QueryBuilder::insert()
                        .edges()
                        .from(1)
                        .to(":0")
                        .query()
                        .into(),
                    QueryBuilder::insert()
                        .nodes()
                        .ids(":0")
                        .count(1)
                        .query()
                        .into(),
                    QueryBuilder::insert()
                        .values_uniform([("key", 1).into()])
                        .ids(":0")
                        .query()
                        .into(),
                    QueryBuilder::remove().ids(":0").query().into(),
                    QueryBuilder::remove()
                        .values("key")
                        .ids(":0")
                        .query()
                        .into(),
                ]);

                // WHEN
                for query in queries {
                    missing_result(
                        db.exec_mut(Queries(vec![query]), "alice", 9, 2)
                            .unwrap_err(),
                    );
                }

                // THEN
                assert_eq!(db.stamp().unwrap(), 1);
            }

            #[test]
            fn exec_mut_with_database_edits_should_audit_each_edit_and_store_the_stamp() {
                // GIVEN
                let db = db();
                let queries = vec![
                    QueryBuilder::insert().nodes().count(2).query().into(),
                    QueryBuilder::insert()
                        .aliases("alternate")
                        .ids(1)
                        .query()
                        .into(),
                    QueryBuilder::insert()
                        .values_uniform([("score", 10).into()])
                        .ids(1)
                        .query()
                        .into(),
                    QueryBuilder::insert().index("score").query().into(),
                    QueryBuilder::remove().index("score").query().into(),
                    QueryBuilder::remove().values("score").ids(1).query().into(),
                    QueryBuilder::remove().aliases("alternate").query().into(),
                    QueryBuilder::remove().ids(2).query().into(),
                ];

                // WHEN
                let (results, audit) = db
                    .exec_mut(Queries(queries.clone()), "alice", 9, 2)
                    .unwrap();

                // THEN
                assert_eq!(results.len(), queries.len());
                assert_eq!(
                    audit.iter().map(|entry| &entry.query).collect::<Vec<_>>(),
                    queries.iter().collect::<Vec<_>>()
                );
                assert_eq!(db.stamp().unwrap(), 2);
                let final_state = db
                    .exec(Queries(vec![
                        QueryBuilder::select().node_count().query().into(),
                        QueryBuilder::select().keys().ids(1).query().into(),
                        QueryBuilder::select().indexes().query().into(),
                    ]))
                    .unwrap();
                assert_eq!(final_state[0].result, 1);
                assert!(final_state[1].elements[0].values.is_empty());
                assert!(final_state[2].elements[0].values.is_empty());
            }

            #[test]
            fn exec_mut_with_read_queries_should_match_read_transactions_and_skip_audit() {
                // GIVEN
                let db = db();
                let inserts = Queries(vec![
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["from", "to"])
                        .query()
                        .into(),
                    QueryBuilder::insert()
                        .edges()
                        .from("from")
                        .to("to")
                        .query()
                        .into(),
                ]);
                db.exec_mut(inserts, "alice", 9, 1).unwrap();
                let reads = Queries(vec![
                    QueryBuilder::search()
                        .from("from")
                        .where_()
                        .ids("to")
                        .query()
                        .into(),
                    QueryBuilder::select().aliases().ids("from").query().into(),
                    QueryBuilder::select().aliases().query().into(),
                    QueryBuilder::select().edge_count().query().into(),
                    QueryBuilder::select()
                        .edge_count()
                        .ids("from")
                        .query()
                        .into(),
                    QueryBuilder::select().indexes().query().into(),
                    QueryBuilder::select().keys().ids("from").query().into(),
                    QueryBuilder::select()
                        .key_count()
                        .ids("from")
                        .query()
                        .into(),
                    QueryBuilder::select().ids("from").query().into(),
                    QueryBuilder::select().node_count().query().into(),
                    QueryBuilder::search()
                        .elements()
                        .where_()
                        .node()
                        .query()
                        .into(),
                ]);

                // WHEN
                let (results, audit) = db.exec_mut(reads.clone(), "alice", 9, 0).unwrap();

                // THEN
                assert_eq!(results, db.exec(reads).unwrap());
                assert_eq!(results[3].result, 1);
                assert_eq!(results[4].result, 1);
                assert_eq!(results[9].result, 2);
                assert!(audit.is_empty());
            }
        }
    }
}
