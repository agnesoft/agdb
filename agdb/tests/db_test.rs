mod derive_test;
mod efficient_agdb;
#[cfg(feature = "openapi")]
mod openapi_feature_test;
mod quickstart;
#[cfg(feature = "serde")]
mod serde_feature_test;
mod test_db;

use agdb::Db;
use agdb::DbAny;
use agdb::DbElement;
use agdb::DbFile;
use agdb::DbId;
use agdb::DbMemory;
use agdb::DbMigration;
use agdb::DbValue;
use agdb::MemoryStorage;
use agdb::QueryBuilder;
use agdb::QueryId;
use agdb::QueryMut;
use agdb::SearchQuery;
use agdb::StorageData;
use std::sync::Arc;
use std::sync::RwLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Instant;
use test_db::TestDb;
use test_db::test_file::TestFile;

fn memory_limited(limit: u64) -> agdb::StorageConfig {
    agdb::StorageConfig {
        memory_limit: Some(limit),
        ..Default::default()
    }
}

fn insert_until_failure<Store: StorageData>(db: &agdb::DbImpl<Store>) -> (agdb::DbError, u64) {
    let value = vec![7_u8; 1024];

    for inserted in 0.. {
        if let Err(error) = db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([[("v", value.clone()).into()]])
                .query(),
        ) {
            return (error, inserted);
        }
    }

    unreachable!()
}

fn node_count<Store: StorageData>(db: &agdb::DbImpl<Store>) -> u64 {
    db.exec(QueryBuilder::select().node_count().query())
        .unwrap()
        .result
}

fn copy_and_backup_during_writes<Store: StorageData + Send + Sync>(
    db: agdb::DbImpl<Store>,
    name: &str,
) {
    let done = AtomicBool::new(false);

    thread::scope(|scope| {
        let writer = scope.spawn(|| {
            while !done.load(Ordering::Acquire) {
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .count(10)
                        .values_uniform([("v", vec![1_u8; 256]).into()])
                        .query(),
                )
                .unwrap();
            }
        });

        struct Done<'a>(&'a AtomicBool);

        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let _done = Done(&done);

        for _ in 0..20 {
            let test_file = TestFile::from(format!("./{name}_copy.testfile"));
            let copy = db.copy(test_file.file_name()).unwrap();
            assert_eq!(node_count(&copy) % 10, 0);
            drop(copy);

            let test_file = TestFile::from(format!("./{name}_backup.testfile"));
            db.backup(test_file.file_name()).unwrap();
            let backup = agdb::DbImpl::<Store>::new(test_file.file_name()).unwrap();
            assert_eq!(node_count(&backup) % 10, 0);
        }

        drop(_done);
        writer.join().unwrap();
    });
}

mod db_impl {
    use super::*;

    #[allow(unused_imports)]
    #[test]
    fn db_impl_public_types_should_be_exported() {
        use agdb::AgdbSerialize;
        use agdb::Comparison;
        use agdb::CountComparison;
        use agdb::Db;
        use agdb::DbElement;
        use agdb::DbError;
        use agdb::DbF64;
        use agdb::DbFile;
        use agdb::DbFileTransaction;
        use agdb::DbFileTransactionMut;
        use agdb::DbId;
        use agdb::DbImpl;
        use agdb::DbKeyOrder;
        use agdb::DbKeyValue;
        use agdb::DbMemory;
        use agdb::DbMemoryTransaction;
        use agdb::DbMemoryTransactionMut;
        use agdb::DbTransaction;
        use agdb::DbTransactionMut;
        use agdb::DbType;
        use agdb::DbValue;
        use agdb::FileStorage;
        use agdb::FileStorageMemoryMapped;
        use agdb::InsertAliasesQuery;
        use agdb::InsertEdgesQuery;
        use agdb::InsertIndexQuery;
        use agdb::InsertNodesQuery;
        use agdb::InsertValuesQuery;
        use agdb::MemoryStorage;
        use agdb::Query;
        use agdb::QueryBuilder;
        use agdb::QueryCondition;
        use agdb::QueryConditionData;
        use agdb::QueryConditionLogic;
        use agdb::QueryConditionModifier;
        use agdb::QueryId;
        use agdb::QueryIds;
        use agdb::QueryMut;
        use agdb::QueryResult;
        use agdb::QueryValues;
        use agdb::RemoveAliasesQuery;
        use agdb::RemoveQuery;
        use agdb::RemoveValuesQuery;
        use agdb::SearchQuery;
        use agdb::SearchQueryAlgorithm;
        use agdb::SelectAliasesQuery;
        use agdb::SelectAllAliasesQuery;
        use agdb::SelectAllEdgeCountQuery;
        use agdb::SelectEdgeCountQuery;
        use agdb::SelectIndexesQuery;
        use agdb::SelectKeyCountQuery;
        use agdb::SelectKeysQuery;
        use agdb::SelectNodeCountQuery;
        use agdb::SelectValuesQuery;
        use agdb::StableHash;
        use agdb::StorageData;
        use agdb::StorageSlice;
        use agdb::SyncMode;
        use agdb::Transaction;
        use agdb::TransactionMut;
    }

    #[test]
    fn db_impl_should_be_shareable_between_threads() {
        let test_file = TestFile::new();
        let db = Arc::new(RwLock::new(Db::new(test_file.file_name()).unwrap()));
        db.write()
            .unwrap()
            .exec_mut(QueryBuilder::insert().nodes().count(1).query())
            .unwrap();
        let db2 = db.clone();

        let t1 = std::thread::spawn(move || {
            db.read()
                .unwrap()
                .exec(QueryBuilder::search().from(1).query())
                .unwrap()
        });
        let t2 = std::thread::spawn(move || {
            db2.read()
                .unwrap()
                .exec(QueryBuilder::search().from(1).query())
                .unwrap()
        });

        t1.join().unwrap();
        t2.join().unwrap();
    }

    #[test]
    fn db_impl_queries_by_reference_should_execute_like_by_value() {
        let test_file = TestFile::new();
        let db = DbFile::new(test_file.file_name()).unwrap();

        let query = QueryBuilder::insert()
            .nodes()
            .aliases(["root", "users"])
            .query();
        db.exec_mut(&query).unwrap();

        let query = QueryBuilder::insert().aliases("root").ids("root").query();
        db.exec_mut(&query).unwrap();

        let query = QueryBuilder::insert()
            .edges()
            .from("root")
            .to("users")
            .query();
        db.exec_mut(&query).unwrap();

        let query = QueryBuilder::insert().index("username").query();
        db.exec_mut(&query).unwrap();

        let query = QueryBuilder::insert()
            .values([[("username", "admin").into()]])
            .ids("users")
            .query();
        db.exec_mut(&query).unwrap();

        let query = QueryBuilder::remove().aliases("new_root").query();
        db.exec_mut(&query).unwrap();

        let query = QueryBuilder::remove().index("username").query();
        db.exec_mut(&query).unwrap();

        let query = QueryBuilder::remove()
            .values("username")
            .ids("users")
            .query();
        db.exec_mut(&query).unwrap();

        let query = QueryBuilder::remove().ids("users").query();
        db.exec_mut(&query).unwrap();

        let query = QueryBuilder::search().from("root").query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().aliases().query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().aliases().ids(1).query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().edge_count().ids("root").query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().edge_count_from().ids("root").query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().edge_count_to().ids("root").query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().indexes().query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().key_count().ids("root").query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().keys().ids("root").query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().node_count().query();
        db.exec(&query).unwrap();

        let query = QueryBuilder::select().ids("root").query();
        db.exec(&query).unwrap();
    }

    #[test]
    fn db_impl_large_queries_should_execute() {
        const COUNT: i64 = 10000;
        let db = DbMemory::new("test").unwrap();
        db.exec_mut(QueryBuilder::insert().nodes().count(COUNT as u64).query())
            .unwrap();

        let mut now = Instant::now();
        let mut times = vec![];

        for (from, to) in (1..COUNT).step_by(2).zip((2..COUNT).step_by(2)) {
            let r = db
                .exec_mut(QueryBuilder::insert().edges().from(from).to(to).query())
                .unwrap();
            let vals: Vec<agdb::DbKeyValue> = (1..10)
                .map(|j| (format!("key{}", from + j), format!("value{}", from + j)).into())
                .collect();
            db.exec_mut(
                QueryBuilder::insert()
                    .values([vals])
                    .ids(r.elements[0].id)
                    .query(),
            )
            .unwrap();

            if to % 1000 == 0 {
                times.push(now.elapsed());
                now = Instant::now();
            }
        }

        times.push(now.elapsed());

        let min = times.iter().min().unwrap();
        let max = times.iter().max().unwrap();
        let avg = times.iter().map(|t| t.as_millis() as u64).sum::<u64>() / times.len() as u64;

        println!("Min: {}ms", min.as_millis());
        println!("Max: {}ms", max.as_millis());
        println!("Avg: {avg}ms");
        println!("{times:?}");
    }

    #[test]
    fn db_impl_memory_db_memory_limit_should_fail_growing_transaction_keeping_data() {
        let db = DbMemory::new("memory_db_memory_limit").unwrap();
        let limit = db.size() + 64 * 1024;
        db.set_storage_config(memory_limited(limit));

        let (error, inserted) = insert_until_failure(&db);

        assert_eq!(error.ty, agdb::DbErrorType::NotAllowed);
        assert!(inserted > 10);
        assert!(db.size() <= limit);
        assert_eq!(node_count(&db), inserted);
        assert_eq!(
            db.exec(QueryBuilder::select().ids(1).query())
                .unwrap()
                .elements[0]
                .values,
            vec![("v", vec![7_u8; 1024]).into()]
        );
        db.set_storage_config(memory_limited(0));
        db.exec_mut(QueryBuilder::insert().nodes().count(1).query())
            .unwrap();
        assert_eq!(node_count(&db), inserted + 1);
    }

    #[test]
    fn db_impl_mapped_db_memory_limit_should_fail_growing_transaction_keeping_data() {
        let test_file = TestFile::new();
        let inserted = {
            let db = Db::new(test_file.file_name()).unwrap();
            let limit = db.size() + 64 * 1024;
            db.set_storage_config(memory_limited(limit));

            let (error, inserted) = insert_until_failure(&db);
            let (again, _) = insert_until_failure(&db);

            assert_eq!(error.ty, agdb::DbErrorType::NotAllowed);
            assert_eq!(again.ty, agdb::DbErrorType::NotAllowed);
            assert_eq!(db.storage_config().memory_limit, Some(limit));
            assert_eq!(node_count(&db), inserted);
            inserted
        };

        let db = Db::new(test_file.file_name()).unwrap();
        assert_eq!(node_count(&db), inserted);
    }

    #[test]
    fn db_impl_file_db_memory_limit_should_cache_reads() {
        let test_file = TestFile::new();
        let value = vec![7_u8; 1024];
        {
            let db = DbFile::new(test_file.file_name()).unwrap();
            db.set_storage_config(memory_limited(16 * 4096));
            db.exec_mut(
                QueryBuilder::insert()
                    .nodes()
                    .count(100)
                    .values_uniform([("v", value.clone()).into()])
                    .query(),
            )
            .unwrap();
            db.exec(QueryBuilder::select().ids(1).query()).unwrap();
            db.transaction_mut(|t| -> Result<(), agdb::DbError> {
                t.exec_mut(
                    QueryBuilder::insert()
                        .values_uniform([("v", 1).into()])
                        .ids(1)
                        .query(),
                )?;
                t.exec_mut(QueryBuilder::insert().nodes().count(100).query())?;
                Err(agdb::DbError::db(agdb::DbErrorType::NotAllowed, "rollback"))
            })
            .unwrap_err();

            assert_eq!(node_count(&db), 100);
            assert_eq!(
                db.exec(QueryBuilder::select().ids(1).query())
                    .unwrap()
                    .elements[0]
                    .values,
                vec![("v", value.clone()).into()]
            );
            db.exec_mut(
                QueryBuilder::remove()
                    .ids((51..=100).collect::<Vec<i64>>())
                    .query(),
            )
            .unwrap();
            db.optimize_storage().unwrap();
            assert_eq!(db.storage_config().memory_limit, Some(16 * 4096));
            assert_eq!(node_count(&db), 50);
        }

        let db = DbFile::new(test_file.file_name()).unwrap();
        assert_eq!(node_count(&db), 50);
        assert_eq!(
            db.exec(QueryBuilder::select().ids(50).query())
                .unwrap()
                .elements[0]
                .values,
            vec![("v", value).into()]
        );
    }

    #[test]
    fn db_impl_file_db_cached_readers_should_see_committed_values() {
        let test_file = TestFile::new();
        let db = Arc::new(DbFile::new(test_file.file_name()).unwrap());
        db.set_storage_config(agdb::StorageConfig {
            memory_limit: Some(8 * 4096),
            ..Default::default()
        });
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .count(200)
                .values_uniform([("v", vec![0_u8; 512]).into()])
                .query(),
        )
        .unwrap();
        let done = Arc::new(AtomicBool::new(false));

        let readers: Vec<_> = (0..4)
            .map(|r| {
                let db = db.clone();
                let done = done.clone();
                thread::spawn(move || {
                    let mut id = r;
                    while !done.load(Ordering::Acquire) {
                        id = id % 200 + 1;
                        let result = db.exec(QueryBuilder::select().ids(id).query()).unwrap();
                        let DbValue::Bytes(bytes) = &result.elements[0].values[0].value else {
                            panic!("not bytes");
                        };
                        assert!(bytes.iter().all(|&byte| byte == bytes[0]));
                    }
                })
            })
            .collect();

        for i in 1..=50_u8 {
            db.exec_mut(
                QueryBuilder::insert()
                    .values_uniform([("v", vec![i; 512]).into()])
                    .ids((1..=200).collect::<Vec<i64>>())
                    .query(),
            )
            .unwrap();
        }

        done.store(true, Ordering::Release);

        for r in readers {
            r.join().unwrap();
        }

        let values = db.exec(QueryBuilder::select().ids(200).query()).unwrap();
        assert_eq!(values.elements[0].values[0].value, vec![50_u8; 512].into());
    }

    #[test]
    fn db_impl_memory_db_copy_and_backup_during_writes_should_hold_whole_transactions() {
        copy_and_backup_during_writes(DbMemory::new("memdb").unwrap(), "memory_during_writes");
    }

    #[test]
    fn db_impl_mapped_db_copy_and_backup_during_writes_should_hold_whole_transactions() {
        let test_file = TestFile::new();
        copy_and_backup_during_writes(
            Db::new(test_file.file_name()).unwrap(),
            "mapped_during_writes",
        );
    }

    #[test]
    fn db_impl_file_db_copy_and_backup_during_writes_should_hold_whole_transactions() {
        let test_file = TestFile::new();
        copy_and_backup_during_writes(
            DbFile::new(test_file.file_name()).unwrap(),
            "file_during_writes",
        );
    }

    type Snapshot = (Vec<DbElement>, Vec<DbElement>, Vec<DbElement>);

    fn snapshot<Store: StorageData>(db: &agdb::DbImpl<Store>) -> Snapshot {
        let elements = db
            .exec(
                QueryBuilder::select()
                    .ids(QueryBuilder::search().elements().query())
                    .query(),
            )
            .unwrap()
            .elements;
        let aliases = db
            .exec(QueryBuilder::select().aliases().query())
            .unwrap()
            .elements;
        let indexes = db
            .exec(QueryBuilder::select().indexes().query())
            .unwrap()
            .elements;

        (elements, aliases, indexes)
    }

    fn populate<Store: StorageData>(db: &agdb::DbImpl<Store>) {
        db.exec_mut(QueryBuilder::insert().index("k").query())
            .unwrap();
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .aliases(["a", "b", "c"])
                .values([
                    [("k", 1).into(), ("name", "first").into()],
                    [("k", 2).into(), ("name", "second").into()],
                    [("k", 3).into(), ("vec", vec![1_u8, 2, 3]).into()],
                ])
                .query(),
        )
        .unwrap();
        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from(["a", "b"])
                .to(["b", "c"])
                .values_uniform([("w", 1.5_f64).into()])
                .query(),
        )
        .unwrap();
        db.exec_mut(QueryBuilder::remove().ids("c").query())
            .unwrap();
        db.exec_mut(QueryBuilder::insert().nodes().aliases("d").query())
            .unwrap();
    }

    fn rolled_back<Store: StorageData, Q: QueryMut + Clone>(db: &agdb::DbImpl<Store>, query: Q) {
        let before = snapshot(db);

        let result = db.transaction_mut(|t| -> Result<(), agdb::DbError> {
            t.exec_mut(query.clone())?;
            Err(agdb::DbError::db(agdb::DbErrorType::NotAllowed, "rollback"))
        });

        assert!(result.is_err());
        assert_eq!(snapshot(db), before);
    }

    fn check_every_mutation_rolls_back<Store: StorageData>(db: agdb::DbImpl<Store>) {
        populate(&db);

        rolled_back(&db, QueryBuilder::insert().nodes().count(3).query());
        rolled_back(&db, QueryBuilder::insert().nodes().aliases("n").query());
        rolled_back(
            &db,
            QueryBuilder::insert()
                .nodes()
                .values([[("k", 9).into()]])
                .query(),
        );
        rolled_back(
            &db,
            QueryBuilder::insert().edges().from("a").to("d").query(),
        );
        rolled_back(&db, QueryBuilder::insert().aliases("z").ids("a").query());
        rolled_back(&db, QueryBuilder::insert().aliases("a").ids("d").query());
        rolled_back(
            &db,
            QueryBuilder::insert()
                .values([[("k", 5).into()]])
                .ids("a")
                .query(),
        );
        rolled_back(&db, QueryBuilder::insert().index("name").query());
        rolled_back(&db, QueryBuilder::remove().ids("a").query());
        rolled_back(&db, QueryBuilder::remove().ids(-1).query());
        rolled_back(&db, QueryBuilder::remove().aliases("a").query());
        rolled_back(&db, QueryBuilder::remove().values("k").ids("a").query());
        rolled_back(&db, QueryBuilder::remove().index("k").query());
    }

    #[test]
    fn db_impl_memory_db_every_mutation_should_roll_back() {
        check_every_mutation_rolls_back(DbMemory::new("memdb").unwrap());
    }

    #[test]
    fn db_impl_mapped_db_every_mutation_should_roll_back() {
        let test_file = TestFile::new();

        check_every_mutation_rolls_back(Db::new(test_file.file_name()).unwrap());
    }

    #[test]
    fn db_impl_file_db_every_mutation_should_roll_back() {
        let test_file = TestFile::new();

        check_every_mutation_rolls_back(DbFile::new(test_file.file_name()).unwrap());
    }

    #[test]
    fn db_impl_mapped_db_should_persist_every_kind_of_data_across_reopen() {
        let test_file = TestFile::new();
        let before = {
            let db = Db::new(test_file.file_name()).unwrap();
            populate(&db);
            snapshot(&db)
        };

        let db = Db::new(test_file.file_name()).unwrap();

        assert_eq!(snapshot(&db), before);
        assert_eq!(
            db.exec(QueryBuilder::search().index("k").value(2).query())
                .unwrap()
                .ids(),
            vec![DbId(2)]
        );
    }

    #[test]
    fn db_impl_file_db_should_persist_every_kind_of_data_across_reopen() {
        let test_file = TestFile::new();
        let before = {
            let db = DbFile::new(test_file.file_name()).unwrap();
            populate(&db);
            snapshot(&db)
        };

        let db = DbFile::new(test_file.file_name()).unwrap();

        assert_eq!(snapshot(&db), before);
        assert_eq!(
            db.exec(QueryBuilder::search().index("k").value(2).query())
                .unwrap()
                .ids(),
            vec![DbId(2)]
        );
    }

    #[test]
    fn db_impl_rolled_back_transaction_should_not_survive_reopen() {
        let test_file = TestFile::new();
        let before = {
            let db = Db::new(test_file.file_name()).unwrap();
            populate(&db);
            let before = snapshot(&db);
            let result = db.transaction_mut(|t| -> Result<(), agdb::DbError> {
                t.exec_mut(QueryBuilder::remove().ids("a").query())?;
                Err(agdb::DbError::db(agdb::DbErrorType::NotAllowed, "rollback"))
            });
            assert!(result.is_err());
            before
        };

        let db = Db::new(test_file.file_name()).unwrap();

        assert_eq!(snapshot(&db), before);
    }

    #[test]
    fn db_impl_every_storage_should_return_same_results() {
        let test_file1 = TestFile::new();
        let test_file2 = TestFile::new();
        let memory = DbMemory::new("memdb").unwrap();
        let mapped = Db::new(test_file1.file_name()).unwrap();
        let file = DbFile::new(test_file2.file_name()).unwrap();

        populate(&memory);
        populate(&mapped);
        populate(&file);

        assert_eq!(snapshot(&memory), snapshot(&mapped));
        assert_eq!(snapshot(&memory), snapshot(&file));
    }

    #[test]
    fn db_impl_copy_should_preserve_every_kind_of_data() {
        let test_file1 = TestFile::new();
        let test_file2 = TestFile::new();
        let db = Db::new(test_file1.file_name()).unwrap();
        populate(&db);

        let copy = db.copy(test_file2.file_name()).unwrap();

        assert_eq!(snapshot(&copy), snapshot(&db));
    }

    mod new {
        use super::*;

        #[test]
        fn new_should_persist_data_across_reopen() {
            let test_file = TestFile::new();
            let values = vec![
                ("key", "String that is much longer than 15 characters").into(),
                (-10_i64, 2000000000000_i64).into(),
                (10_u64, 1.1_f64).into(),
                (vec!["Some", "List"], vec![1_u64, 2_u64]).into(),
                (
                    vec![-1_i64, -2_i64, -3_i64],
                    vec![-3.3_f64, -3.4_f64, -720.984_f64],
                )
                    .into(),
                (vec![3_u8; 5], vec![15_u8; 20]).into(),
                (
                    "vec_db",
                    DbValue::VecDbValue(vec![
                        DbValue::I64(42),
                        DbValue::String("hello".to_string()),
                        DbValue::Bytes(vec![1, 2, 3]),
                    ]),
                )
                    .into(),
            ];

            {
                let db = Db::new(test_file.file_name()).unwrap();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias", "alias2"])
                        .values_uniform(values.clone())
                        .query(),
                )
                .unwrap();
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query())
                    .unwrap();
                let result = db
                    .exec(
                        QueryBuilder::select()
                            .ids([QueryId::from("alias"), "alias2".into(), (-1).into()])
                            .query(),
                    )
                    .unwrap();

                assert_eq!(
                    result.elements,
                    &[
                        DbElement {
                            id: DbId(1),
                            from: DbId(-1),
                            to: DbId::default(),
                            values: values.clone(),
                        },
                        DbElement {
                            id: DbId(2),
                            from: DbId::default(),
                            to: DbId(-1),
                            values: values.clone(),
                        },
                        DbElement {
                            id: DbId(-1),
                            from: DbId(1),
                            to: DbId(2),
                            values: vec![],
                        }
                    ]
                );
            }

            let db = Db::new(test_file.file_name()).unwrap();
            let result = db
                .exec(
                    QueryBuilder::select()
                        .ids([QueryId::from("alias"), "alias2".into(), (-1).into()])
                        .query(),
                )
                .unwrap();

            assert_eq!(
                result.elements,
                &[
                    DbElement {
                        id: DbId(1),
                        from: DbId(-1),
                        to: DbId::default(),
                        values: values.clone(),
                    },
                    DbElement {
                        id: DbId(2),
                        from: DbId::default(),
                        to: DbId(-1),
                        values,
                    },
                    DbElement {
                        id: DbId(-1),
                        from: DbId(1),
                        to: DbId(2),
                        values: vec![],
                    }
                ]
            );
        }

        #[test]
        fn new_should_persist_removals_across_reopen() {
            let test_file = TestFile::new();

            {
                let db = Db::new(test_file.file_name()).unwrap();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias", "alias2"])
                        .values_uniform([("key", 100).into()])
                        .query(),
                )
                .unwrap();
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query())
                    .unwrap();
                let result = db
                    .exec(
                        QueryBuilder::select()
                            .ids([QueryId::from("alias"), "alias2".into(), (-1).into()])
                            .query(),
                    )
                    .unwrap();

                assert_eq!(
                    result.elements,
                    &[
                        DbElement {
                            id: DbId(1),
                            from: DbId(-1),
                            to: DbId::default(),
                            values: vec![("key", 100).into()],
                        },
                        DbElement {
                            id: DbId(2),
                            from: DbId::default(),
                            to: DbId(-1),
                            values: vec![("key", 100).into()],
                        },
                        DbElement {
                            id: DbId(-1),
                            from: DbId(1),
                            to: DbId(2),
                            values: vec![],
                        }
                    ]
                );

                db.exec_mut(QueryBuilder::remove().ids(-1).query()).unwrap();
                db.exec_mut(QueryBuilder::remove().values("key").ids(1).query())
                    .unwrap();
            }

            let db = Db::new(test_file.file_name()).unwrap();
            let result = db
                .exec(QueryBuilder::select().ids(["alias", "alias2"]).query())
                .unwrap();

            assert_eq!(
                result.elements,
                &[
                    DbElement {
                        id: DbId(1),
                        from: DbId::default(),
                        to: DbId::default(),
                        values: vec![],
                    },
                    DbElement {
                        id: DbId(2),
                        from: DbId::default(),
                        to: DbId::default(),
                        values: vec![("key", 100).into()],
                    }
                ]
            );

            let error = db.exec(QueryBuilder::select().ids(-1).query()).unwrap_err();
            assert_eq!(error.description, "Id '-1' not found");
        }

        #[test]
        fn new_invalid_file_should_return_error() {
            let test_file = TestFile::new();
            let bytes = [0_u64.to_le_bytes(), 0_u64.to_le_bytes()].concat();
            std::fs::write(test_file.file_name(), bytes).unwrap();
            let error = Db::new(test_file.file_name()).unwrap_err();

            assert_eq!(
                error.description,
                format!("Failed to create database: {}", test_file.file_name())
            );
            assert_eq!(
                error.into_details().cause.unwrap().description,
                "Invalid version record size (0 < 8)"
            );
        }

        #[test]
        fn new_db_before_0_11_0_should_convert() {
            let test_file = TestFile::new();
            std::fs::copy("tests/test_db_prior_0_11_0.agdb", test_file.file_name()).unwrap();
            let db = Db::new(test_file.file_name()).unwrap();
            let result = db
                .exec(QueryBuilder::select().search().elements().query())
                .unwrap();
            assert_eq!(result.elements.len(), 3);
            assert_eq!(
                result.elements[0].values,
                vec![("key1", "value1").into(), ("key2", 123).into()]
            );
            assert_eq!(result.elements[1].values, vec![(1, 2).into()]);
            assert_eq!(result.elements[2].values, vec![("tag", "label").into()]);
            assert_eq!(db.migration().map(|m| (m.from, m.to)), Some((0, 2)));
        }

        #[test]
        fn new_db_v1_should_convert() {
            let test_file = TestFile::new();
            std::fs::copy("tests/test_db_v1.agdb", test_file.file_name()).unwrap();

            let db = Db::new(test_file.file_name()).unwrap();

            assert_eq!(
                db.migration(),
                Some(&DbMigration {
                    from: 1,
                    to: 2,
                    fixed: vec![
                        "empty alias of node 3 removed: aliases cannot be empty".to_string(),
                        "alias 'edge_alias' of edge -8 removed: edges cannot have aliases"
                            .to_string(),
                        "alias 'gone_edge' of missing element -12 removed".to_string(),
                    ],
                })
            );
            let aliases = db
                .exec(QueryBuilder::select().aliases().query())
                .unwrap()
                .elements
                .into_iter()
                .map(|e| (e.id.0, e.values[0].value.to_string()))
                .collect::<Vec<_>>();
            assert_eq!(
                aliases,
                vec![
                    (1, "users".to_string()),
                    (2, "workspace_mappings_long".to_string())
                ]
            );
            let ids = |db: &Db, query: SearchQuery| {
                db.exec(query)
                    .unwrap()
                    .elements
                    .iter()
                    .map(|e| e.id.0)
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                ids(&db, QueryBuilder::search().elements().query()),
                vec![1, 2, 3, 4, 5, -1, -2, -3]
            );
            assert_eq!(
                ids(&db, QueryBuilder::search().from(1).query()),
                vec![1, -2, -1, 3, 2]
            );
            assert_eq!(
                ids(&db, QueryBuilder::search().depth_first().from(1).query()),
                vec![1, -2, 3, -1, 2]
            );
            assert_eq!(ids(&db, QueryBuilder::search().to(1).query()), vec![1]);
            assert_eq!(
                db.exec(
                    QueryBuilder::select()
                        .edge_count()
                        .ids([1, 2, 4, 5])
                        .query()
                )
                .unwrap()
                .elements
                .iter()
                .map(|e| e.values[0].value.to_u64().unwrap())
                .collect::<Vec<_>>(),
                vec![2, 1, 2, 0]
            );
            assert_eq!(
                db.exec(QueryBuilder::select().ids(4).query())
                    .unwrap()
                    .elements[0]
                    .values,
                vec![("name", "b").into(), ("k", 1).into()]
            );
            assert_eq!(
                db.exec(QueryBuilder::search().index("name").value("b").query())
                    .unwrap()
                    .ids(),
                vec![DbId(2), DbId(4)]
            );
            assert_eq!(
                db.exec(QueryBuilder::select().node_count().query())
                    .unwrap()
                    .result,
                5
            );

            let nodes = db
                .exec_mut(QueryBuilder::insert().nodes().count(3).query())
                .unwrap()
                .ids();
            let edges = db
                .exec_mut(QueryBuilder::insert().edges().from(1).to(2).query())
                .unwrap()
                .ids();

            assert_eq!(nodes, vec![DbId(6), DbId(7), DbId(8)]);
            assert_eq!(edges, vec![DbId(-4)]);
            assert_eq!(
                ids(&db, QueryBuilder::search().from(1).query()),
                vec![1, -4, -2, -1, 2, 3]
            );

            drop(db);
            let db = Db::new(test_file.file_name()).unwrap();
            assert_eq!(db.migration(), None);
            assert_eq!(
                ids(&db, QueryBuilder::search().depth_first().from(1).query()),
                vec![1, -4, 2, -2, 3, -1]
            );
        }
    }

    mod backup {
        use super::*;

        #[test]
        fn backup_mapped_should_create_copy_of_open_db() {
            let test_file = TestFile::new();
            let signal = Arc::new(RwLock::new(true));
            let db = Arc::new(RwLock::new(Db::new(test_file.file_name()).unwrap()));
            db.write()
                .unwrap()
                .exec_mut(QueryBuilder::insert().nodes().count(1).query())
                .unwrap();

            let db2 = db.clone();
            let signal2 = signal.clone();
            let t1 = std::thread::spawn(move || {
                while *signal2.read().unwrap() {
                    db2.write()
                        .unwrap()
                        .exec_mut(QueryBuilder::insert().nodes().count(1).query())
                        .unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            });

            let test_file2 = TestFile::new();
            db.write().unwrap().backup(test_file2.file_name()).unwrap();
            *signal.write().unwrap() = false;
            let db = Db::new(test_file2.file_name()).unwrap();
            assert_eq!(
                db.exec(QueryBuilder::select().ids(1).query())
                    .unwrap()
                    .result,
                1
            );
            t1.join().unwrap();
        }

        #[test]
        fn backup_memory_should_create_copy_of_open_db() {
            let test_file = TestFile::new();

            {
                let db = DbMemory::new("memdb").unwrap();
                db.exec_mut(QueryBuilder::insert().nodes().count(1).query())
                    .unwrap();
                db.backup(test_file.file_name()).unwrap();
                assert!(std::fs::exists(test_file.file_name()).unwrap());
                db.exec_mut(QueryBuilder::insert().nodes().count(1).query())
                    .unwrap();
            }

            let db = DbMemory::new(test_file.file_name()).unwrap();
            assert_eq!(
                db.exec(QueryBuilder::select().node_count().query())
                    .unwrap()
                    .result,
                1
            );
        }
    }

    mod filename {
        use super::*;

        #[test]
        fn filename_should_return_name_of_db() {
            let test_file = TestFile::new();
            let db = Db::new(test_file.file_name()).unwrap();
            assert_eq!(&db.filename(), test_file.file_name());
        }
    }

    mod optimize_storage {
        use super::*;

        #[test]
        fn optimize_storage_should_shrink_storage_keeping_data() {
            let db = TestDb::new();

            db.exec_mut(
                QueryBuilder::insert()
                    .nodes()
                    .count(100)
                    .values_uniform([("key", 123).into()])
                    .query(),
                100,
            );
            db.exec_mut(
                QueryBuilder::remove()
                    .ids((1..=50).collect::<Vec<i64>>())
                    .query(),
                50,
            );

            let size = db.db.size();
            db.db.optimize_storage().unwrap();
            let optimized_size = db.db.size();

            assert!(optimized_size < size);
        }
    }

    mod rename {
        use super::*;

        #[test]
        fn rename_memory_should_change_filename() {
            let db = DbMemory::new("memdb").unwrap();
            db.rename("mydb").unwrap();
            assert_eq!(db.filename(), "mydb");
        }

        #[test]
        fn rename_mapped_should_move_file() {
            let test_file = TestFile::new();
            let test_file2 = TestFile::new();
            let db = Db::new(test_file.file_name()).unwrap();
            db.rename(test_file2.file_name()).unwrap();
            assert_eq!(&db.filename(), test_file2.file_name());
        }

        #[test]
        fn rename_file_should_move_file() {
            let test_file = TestFile::new();
            let test_file2 = TestFile::new();
            {
                let db = DbFile::new(test_file.file_name()).unwrap();
                db.exec_mut(QueryBuilder::insert().nodes().count(1).query())
                    .unwrap();
                db.rename(test_file2.file_name()).unwrap();
                assert_eq!(
                    db.exec(QueryBuilder::select().ids(1).query())
                        .unwrap()
                        .result,
                    1
                );
            }
            let db = DbFile::new(test_file2.file_name()).unwrap();
            assert_eq!(
                db.exec(QueryBuilder::select().ids(1).query())
                    .unwrap()
                    .result,
                1
            );
        }
    }

    mod copy {
        use super::*;

        #[test]
        fn copy_memory_should_create_independent_db() {
            let db = DbMemory::new("memdb").unwrap();
            db.exec_mut(QueryBuilder::insert().nodes().aliases("root").query())
                .unwrap();
            let other = db.copy("mydb").unwrap();
            assert_eq!(other.filename(), "mydb");
            assert_eq!(
                other
                    .exec(QueryBuilder::select().ids("root").query())
                    .unwrap()
                    .result,
                1
            );
        }

        #[test]
        fn copy_mapped_should_create_independent_db() {
            let test_file = TestFile::new();
            let test_file2 = TestFile::new();
            let db = Db::new(test_file.file_name()).unwrap();
            db.exec_mut(QueryBuilder::insert().nodes().aliases("root").query())
                .unwrap();
            let other = db.copy(test_file2.file_name()).unwrap();
            assert_eq!(&other.filename(), test_file2.file_name());
            assert_eq!(
                other
                    .exec(QueryBuilder::select().ids("root").query())
                    .unwrap()
                    .result,
                1
            );
        }

        #[test]
        fn copy_file_should_create_independent_db() {
            let test_file = TestFile::new();
            let test_file2 = TestFile::new();
            let db = DbFile::new(test_file.file_name()).unwrap();
            db.exec_mut(QueryBuilder::insert().nodes().aliases("root").query())
                .unwrap();
            let other = db.copy(test_file2.file_name()).unwrap();
            assert_eq!(&other.filename(), test_file2.file_name());
            assert_eq!(
                other
                    .exec(QueryBuilder::select().ids("root").query())
                    .unwrap()
                    .result,
                1
            );
        }
    }

    mod with_data {
        use super::*;

        #[test]
        fn with_data_memory_storage_should_create_usable_db() {
            let db = DbMemory::with_data(MemoryStorage::new("test").unwrap()).unwrap();
            db.exec_mut(QueryBuilder::insert().nodes().count(1).query())
                .unwrap();
            let count = db
                .exec(QueryBuilder::select().node_count().query())
                .unwrap()
                .result;

            assert_eq!(count, 1);
        }
    }

    mod exec_mut {
        use super::*;

        #[test]
        fn exec_mut_insert_element_by_ref_should_insert() {
            struct S {}

            impl agdb::DbType for S {
                type ValueType = Self;

                fn db_id(&self) -> Option<QueryId> {
                    None
                }

                fn db_keys() -> Vec<agdb::DbValue> {
                    vec![]
                }

                fn from_db_element(
                    _element: agdb::DbElement,
                ) -> Result<Self::ValueType, agdb::DbError> {
                    Ok(S {})
                }

                fn to_db_values(&self) -> Vec<agdb::DbKeyValue> {
                    vec![]
                }
            }

            let db = DbMemory::new("test").unwrap();
            let s = S {};
            db.exec_mut(QueryBuilder::insert().element(&s).query())
                .unwrap();
            db.exec_mut(QueryBuilder::insert().element(s).query())
                .unwrap();
        }
    }

    mod transaction_mut {
        use super::*;

        #[test]
        fn transaction_mut_rollback_after_replace_should_restore_values()
        -> Result<(), agdb::DbError> {
            let db = DbMemory::new("test")?;
            db.exec_mut(
                QueryBuilder::insert()
                    .nodes()
                    .aliases("a")
                    .values(vec![vec![("k", "v1").into()]])
                    .query(),
            )?;

            let err = db
                .transaction_mut(|t| -> Result<(), agdb::DbError> {
                    t.exec_mut(QueryBuilder::insert().nodes().aliases("b").query())?;
                    t.exec_mut(
                        QueryBuilder::insert()
                            .values(vec![vec![("k", "v2").into()]])
                            .ids("a")
                            .query(),
                    )?;
                    Err(agdb::DbError::db(agdb::DbErrorType::NotAllowed, "fail"))
                })
                .unwrap_err();

            assert_eq!(err.ty, agdb::DbErrorType::NotAllowed);
            assert_eq!(err.description, "fail");

            let result = db.exec(QueryBuilder::select().ids("a").query())?;

            assert_eq!(result.elements[0].values, vec![("k", "v1").into()]);
            assert!(db.exec(QueryBuilder::select().ids("b").query()).is_err());

            Ok(())
        }
        #[test]
        fn transaction_mut_panic_should_roll_back_and_keep_db_writable() {
            let file1 = TestFile::new();
            let file2 = TestFile::new();

            for db in [
                DbAny::new_file(file1.file_name()).unwrap(),
                DbAny::new_mapped(file2.file_name()).unwrap(),
                DbAny::new_memory("memdb").unwrap(),
            ] {
                db.exec_mut(QueryBuilder::insert().nodes().aliases("a").query())
                    .unwrap();

                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = db.transaction_mut(|t| -> Result<(), agdb::DbError> {
                        t.exec_mut(QueryBuilder::insert().nodes().aliases("b").query())?;
                        panic!("boom")
                    });
                }));

                assert!(result.is_err());
                assert!(db.exec(QueryBuilder::select().ids("b").query()).is_err());
                db.exec_mut(QueryBuilder::insert().nodes().aliases("c").query())
                    .unwrap();
                assert_eq!(
                    db.exec(QueryBuilder::select().node_count().query())
                        .unwrap()
                        .result,
                    2
                );
            }
        }
    }

    mod set_storage_config {
        use super::*;

        #[test]
        fn set_storage_config_file_db_should_apply_config() -> Result<(), agdb::DbError> {
            let test_file = TestFile::new();
            let db = DbFile::new(test_file.file_name())?;
            assert_eq!(db.storage_config(), agdb::StorageConfig::default());
            let config = agdb::StorageConfig {
                sync_mode: agdb::SyncMode::Strict,
                overlay_limit: 0,
                memory_limit: None,
            };

            db.set_storage_config(config);
            db.exec_mut(QueryBuilder::insert().nodes().count(1).query())?;

            assert_eq!(db.storage_config(), config);
            assert_eq!(db.sync_mode(), agdb::SyncMode::Strict);
            Ok(())
        }
    }

    mod sync {
        use super::*;

        #[test]
        fn sync_file_db_should_flush_data() -> Result<(), agdb::DbError> {
            let test_file = TestFile::new();
            let db = DbFile::new(test_file.file_name())?;

            assert_eq!(db.sync_mode(), agdb::SyncMode::None);

            db.exec_mut(QueryBuilder::insert().nodes().count(1).query())?;

            db.set_sync_mode(agdb::SyncMode::Commit);
            assert_eq!(db.sync_mode(), agdb::SyncMode::Commit);

            db.exec_mut(QueryBuilder::insert().nodes().count(1).query())?;
            db.set_sync_mode(agdb::SyncMode::None);
            db.exec_mut(QueryBuilder::insert().nodes().count(1).query())?;
            db.sync()?;

            assert_eq!(
                db.exec(QueryBuilder::select().node_count().query())?.result,
                3
            );

            Ok(())
        }
    }

    mod size {
        use super::*;

        #[test]
        fn size_in_transaction_mut_should_be_of_last_commit() {
            let db = DbMemory::new("memdb").unwrap();
            let size = db.size();
            let config = db.storage_config();

            db.transaction_mut(|t| -> Result<(), agdb::DbError> {
                t.exec_mut(QueryBuilder::insert().nodes().count(100).query())?;
                assert_eq!(db.size(), size);
                assert_eq!(db.storage_config(), config);
                Ok(())
            })
            .unwrap();

            assert!(db.size() > size);
        }
    }
}

mod db_any {
    use super::*;

    #[test]
    fn db_any_should_open_every_storage_kind() {
        let test_file1 = TestFile::new();
        let test_file2 = TestFile::new();

        let dbs = [
            DbAny::new_file(test_file1.file_name()).unwrap(),
            DbAny::new_mapped(test_file2.file_name()).unwrap(),
            DbAny::new_memory("memdb").unwrap(),
        ];

        let names = dbs.iter().map(|db| db.filename()).collect::<Vec<String>>();

        assert_eq!(
            names,
            &[test_file1.file_name(), test_file2.file_name(), "memdb"]
        );
    }

    #[test]
    fn db_any_should_be_usable_as_struct_field() {
        struct MyDb {
            db: DbAny,
        }

        let test_file = TestFile::new();
        let db = DbAny::new(test_file.file_name()).unwrap();
        let mut my_db = MyDb { db };

        assert_eq!(&my_db.db.filename(), test_file.file_name());

        my_db = MyDb {
            db: DbAny::new_memory("memdb").unwrap(),
        };

        assert_eq!(my_db.db.filename(), "memdb");
    }
}
