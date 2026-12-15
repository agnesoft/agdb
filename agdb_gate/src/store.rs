use crate::BoxFuture;
use crate::StoreError;
use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbImpl;
use agdb::FileStorageImpl;
use agdb::QueryResult;
use agdb::QueryType;
use agdb::StorageData;
use agdb::SyncMode;
use agdb::Transaction;
use agdb::TransactionMut;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::WriteFile;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

/// Where the gate keeps its records: an agdb database, embedded or
/// behind a server.
///
/// Each call runs one batch of queries as one transaction: either all of
/// them take effect or none does. The gate never uses the `:N` result
/// references of the agdb server, so a batch is valid for any agdb
/// database. A server-backed consumer implements this trait over its own
/// client, e.g. with [`agdb_api`](https://docs.rs/agdb_api)'s `db_exec`
/// and `db_exec_mut`.
pub trait GateStore: Send + Sync {
    /// Runs the read-only `queries`, refusing mutable ones.
    fn exec<'a>(
        &'a self,
        queries: &'a [QueryType],
    ) -> BoxFuture<'a, Result<Vec<QueryResult>, StoreError>>;

    /// Runs the `queries` in one write transaction, rolled back if any of
    /// them fails.
    fn exec_mut<'a>(
        &'a self,
        queries: &'a [QueryType],
    ) -> BoxFuture<'a, Result<Vec<QueryResult>, StoreError>>;
}

/// A [`GateStore`] in an agdb file, for a local tool such as a CLI.
///
/// agdb keeps its file open and its indexes in memory, so two processes
/// opening the same file would not see each other's writes. This store
/// therefore opens the database for each batch only, under an exclusive
/// lock of the file `<path>.lock` (on the platform's file system), and
/// closes it afterwards. Any number of processes can share the file, one
/// batch at a time. The batch blocks the calling thread while it waits for
/// the lock and runs, and every write is synced to disk (`SyncMode::Strict`).
/// Opening reads the whole file, so batches get slower as the file grows.
pub struct EmbeddedStore<P: Platform + Default + 'static> {
    platform: Arc<P>,
    path: String,
    lock_path: String,
    local: Mutex<()>,
}

impl<P: Platform + Default + 'static> EmbeddedStore<P> {
    /// Creates the store of the database file `path` on the `platform`.
    /// The file and its lock file are created by the first batch; their
    /// directory must exist.
    pub fn new(platform: Arc<P>, path: &str) -> Self {
        Self {
            platform,
            path: path.to_string(),
            lock_path: format!("{path}.lock"),
            local: Mutex::new(()),
        }
    }

    fn run(&self, queries: &[QueryType], mutable: bool) -> Result<Vec<QueryResult>, StoreError> {
        let _local = self.local.lock().unwrap_or_else(PoisonError::into_inner);
        let lock = self.platform.fs().open_write(&self.lock_path)?;
        lock.lock()?;
        let storage = FileStorageImpl::with_platform(self.platform.clone(), &self.path)?;
        let db = DbImpl::with_data(storage)?;
        // WHY: a step marked sending must survive a power loss, or it would
        // look pending and be sent again.
        db.set_sync_mode(SyncMode::Strict);

        if mutable {
            db.transaction_mut(|t| queries.iter().map(|q| exec_mut(t, q)).collect())
        } else {
            db.transaction(|t| queries.iter().map(|q| exec(t, q)).collect())
        }
        .map_err(StoreError::from)
    }
}

impl<P: Platform + Default + 'static> GateStore for EmbeddedStore<P> {
    fn exec<'a>(
        &'a self,
        queries: &'a [QueryType],
    ) -> BoxFuture<'a, Result<Vec<QueryResult>, StoreError>> {
        Box::pin(async move { self.run(queries, false) })
    }

    fn exec_mut<'a>(
        &'a self,
        queries: &'a [QueryType],
    ) -> BoxFuture<'a, Result<Vec<QueryResult>, StoreError>> {
        Box::pin(async move { self.run(queries, true) })
    }
}

fn exec<S: StorageData>(t: &Transaction<S>, query: &QueryType) -> Result<QueryResult, DbError> {
    match query {
        QueryType::Search(q) => t.exec(q),
        QueryType::SelectAliases(q) => t.exec(q),
        QueryType::SelectAllAliases(q) => t.exec(q),
        QueryType::SelectAllEdgeCount(q) => t.exec(q),
        QueryType::SelectEdgeCount(q) => t.exec(q),
        QueryType::SelectIndexes(q) => t.exec(q),
        QueryType::SelectKeys(q) => t.exec(q),
        QueryType::SelectKeyCount(q) => t.exec(q),
        QueryType::SelectNodeCount(q) => t.exec(q),
        QueryType::SelectValues(q) => t.exec(q),
        _ => Err(DbError::query(
            DbErrorType::NotAllowed,
            "mutable query not allowed",
        )),
    }
}

fn exec_mut<S: StorageData>(
    t: &mut TransactionMut<S>,
    query: &QueryType,
) -> Result<QueryResult, DbError> {
    match query {
        QueryType::InsertAlias(q) => t.exec_mut(q),
        QueryType::InsertEdges(q) => t.exec_mut(q),
        QueryType::InsertIndex(q) => t.exec_mut(q),
        QueryType::InsertNodes(q) => t.exec_mut(q),
        QueryType::InsertValues(q) => t.exec_mut(q),
        QueryType::Remove(q) => t.exec_mut(q),
        QueryType::RemoveAliases(q) => t.exec_mut(q),
        QueryType::RemoveIndex(q) => t.exec_mut(q),
        QueryType::RemoveValues(q) => t.exec_mut(q),
        QueryType::Search(q) => t.exec(q),
        QueryType::SelectAliases(q) => t.exec(q),
        QueryType::SelectAllAliases(q) => t.exec(q),
        QueryType::SelectAllEdgeCount(q) => t.exec(q),
        QueryType::SelectEdgeCount(q) => t.exec(q),
        QueryType::SelectIndexes(q) => t.exec(q),
        QueryType::SelectKeys(q) => t.exec(q),
        QueryType::SelectKeyCount(q) => t.exec(q),
        QueryType::SelectNodeCount(q) => t.exec(q),
        QueryType::SelectValues(q) => t.exec(q),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use agdb::QueryBuilder;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;

    fn every_read() -> Vec<QueryType> {
        vec![
            QueryBuilder::search().from("a").query().into(),
            QueryBuilder::select().aliases().ids("a").query().into(),
            QueryBuilder::select().aliases().query().into(),
            QueryBuilder::select().edge_count().query().into(),
            QueryBuilder::select().edge_count().ids("a").query().into(),
            QueryBuilder::select().indexes().query().into(),
            QueryBuilder::select().keys().ids("a").query().into(),
            QueryBuilder::select().key_count().ids("a").query().into(),
            QueryBuilder::select().node_count().query().into(),
            QueryBuilder::select().ids("a").query().into(),
        ]
    }

    fn every_write() -> Vec<QueryType> {
        vec![
            QueryBuilder::insert()
                .nodes()
                .aliases(["a", "b"])
                .query()
                .into(),
            QueryBuilder::insert().aliases("c").ids("b").query().into(),
            QueryBuilder::insert()
                .edges()
                .from("a")
                .to("c")
                .query()
                .into(),
            QueryBuilder::insert().index("k").query().into(),
            QueryBuilder::insert()
                .values_uniform([("k", 1).into(), ("x", 2).into()])
                .ids("a")
                .query()
                .into(),
            QueryBuilder::remove().values("x").ids("a").query().into(),
            QueryBuilder::remove().index("k").query().into(),
            QueryBuilder::remove().aliases("c").query().into(),
            QueryBuilder::remove().ids("b").query().into(),
        ]
    }

    pub(crate) mod gate_store {
        use super::*;

        pub(crate) mod exec {
            use super::*;

            pub(crate) async fn exec_should_refuse_mutable_queries(store: &dyn GateStore) {
                let insert: QueryType = QueryBuilder::insert().nodes().count(1).query().into();

                assert!(store.exec(&[insert]).await.is_err());
                let count: QueryType = QueryBuilder::select().node_count().query().into();
                assert_eq!(store.exec(&[count]).await.unwrap()[0].result, 0);
            }
        }

        pub(crate) mod exec_mut {
            use super::*;

            pub(crate) async fn exec_mut_should_roll_back_the_whole_batch_on_error(
                store: &dyn GateStore,
            ) {
                // GIVEN a batch whose second query fails
                let batch: Vec<QueryType> = vec![
                    QueryBuilder::insert().nodes().aliases("a").query().into(),
                    QueryBuilder::insert()
                        .values([[("k", 1).into()]])
                        .search()
                        .from("a")
                        .where_()
                        .key("k")
                        .value(1)
                        .query()
                        .into(),
                ];

                // WHEN it runs
                let result = store.exec_mut(&batch).await;

                // THEN nothing of it took effect
                assert!(result.is_err());
                let count: QueryType = QueryBuilder::select().node_count().query().into();
                assert_eq!(store.exec(&[count]).await.unwrap()[0].result, 0);
            }

            pub(crate) async fn exec_mut_should_return_a_result_per_query(store: &dyn GateStore) {
                let batch: Vec<QueryType> = vec![
                    QueryBuilder::insert().nodes().aliases("a").query().into(),
                    QueryBuilder::select().node_count().query().into(),
                ];

                let results = store.exec_mut(&batch).await.unwrap();

                assert_eq!(results.len(), 2);
                assert_eq!(results[1].result, 1);
            }
        }
    }

    mod embedded_store {
        use super::*;

        fn store() -> EmbeddedStore<TestPlatform> {
            EmbeddedStore::new(Arc::new(test_platform()), "/gate.agdb")
        }

        #[tokio::test]
        async fn embedded_store_should_keep_data_between_batches() {
            let platform = Arc::new(test_platform());
            let first = EmbeddedStore::new(platform.clone(), "/gate.agdb");
            let insert: QueryType = QueryBuilder::insert().nodes().aliases("a").query().into();
            first.exec_mut(&[insert]).await.unwrap();

            let second = EmbeddedStore::new(platform, "/gate.agdb");
            let select: QueryType = QueryBuilder::select().ids("a").query().into();

            assert_eq!(second.exec(&[select]).await.unwrap()[0].result, 1);
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_lock_next_to_the_database() {
                assert_eq!(store().lock_path, "/gate.agdb.lock");
            }
        }

        mod run {
            use super::*;

            #[test]
            fn run_should_execute_every_query_type() {
                let store = store();

                let written = store.run(&every_write(), true).unwrap();
                let read = store.run(&every_read(), false).unwrap();
                let read_mut = store.run(&every_read(), true).unwrap();

                assert_eq!(written.len(), 9);
                assert_eq!(read.len(), 10);
                assert_eq!(read_mut.len(), 10);
            }

            #[test]
            fn run_should_fail_when_the_lock_file_cannot_be_opened() {
                let store = store();
                store.platform.fs.set_io_error(
                    FsOp::Open,
                    "/gate.agdb.lock",
                    std::io::ErrorKind::PermissionDenied,
                );

                assert!(store.run(&[], false).is_err());
            }

            #[test]
            fn run_should_fail_when_the_lock_cannot_be_taken() {
                let store = store();
                store.platform.fs.set_io_error(
                    FsOp::Lock,
                    "/gate.agdb.lock",
                    std::io::ErrorKind::PermissionDenied,
                );

                assert!(store.run(&[], false).is_err());
            }

            #[test]
            fn run_should_fail_when_the_database_cannot_be_opened() {
                let store = store();
                store.platform.fs.set_io_error(
                    FsOp::Open,
                    "/gate.agdb",
                    std::io::ErrorKind::PermissionDenied,
                );

                assert!(store.run(&[], false).is_err());
            }

            #[test]
            fn run_should_fail_when_the_database_cannot_be_read() {
                let store = store();
                store.platform.fs.write("/gate.agdb", b"garbage").unwrap();

                assert!(store.run(&[], false).is_err());
            }
        }

        mod gate_store {
            use super::*;

            mod exec {
                use super::*;

                #[tokio::test]
                async fn exec_should_refuse_mutable_queries() {
                    crate::store::tests::gate_store::exec::exec_should_refuse_mutable_queries(
                        &store(),
                    )
                    .await;
                }
            }

            mod exec_mut {
                use super::*;

                #[tokio::test]
                async fn exec_mut_should_roll_back_the_whole_batch_on_error() {
                    crate::store::tests::gate_store::exec_mut::exec_mut_should_roll_back_the_whole_batch_on_error(&store()).await;
                }

                #[tokio::test]
                async fn exec_mut_should_return_a_result_per_query() {
                    crate::store::tests::gate_store::exec_mut::exec_mut_should_return_a_result_per_query(&store()).await;
                }
            }
        }
    }
}
