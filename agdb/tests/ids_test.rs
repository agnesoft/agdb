#[macro_use]
mod test_db;

use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::DbImpl;
use agdb::QueryBuilder;
use agdb::StorageData;
use test_db::TestFile;

fn insert_nodes<S: StorageData>(db: &DbImpl<S>, count: u64) -> Vec<i64> {
    db.exec_mut(QueryBuilder::insert().nodes().count(count).query())
        .unwrap()
        .ids()
        .into_iter()
        .map(|id| id.0)
        .collect()
}

fn remove<S: StorageData>(db: &DbImpl<S>, ids: &[i64]) {
    for id in ids {
        db.exec_mut(QueryBuilder::remove().ids(DbId(*id)).query())
            .unwrap();
    }
}

fn abort() -> DbError {
    DbError::db(DbErrorType::NotAllowed, "abort")
}

mod db_impl {
    use super::*;

    #[test]
    fn db_impl_insert_after_removes_should_reuse_last_removed_first() {
        each_db!(|db| {
            insert_nodes(&db.db, 5);
            remove(&db.db, &[2, 4]);

            assert_eq!(insert_nodes(&db.db, 3), [4, 2, 6]);
        });
    }

    #[test]
    fn db_impl_insert_in_transaction_of_removes_should_reuse_them_first() {
        each_db!(|db| {
            insert_nodes(&db.db, 5);
            remove(&db.db, &[1]);

            let ids = db
                .db
                .transaction_mut(|t| -> Result<Vec<i64>, DbError> {
                    t.exec_mut(QueryBuilder::remove().ids([3, 5]).query())?;
                    let ids = t
                        .exec_mut(QueryBuilder::insert().nodes().count(4).query())?
                        .ids();
                    Ok(ids.into_iter().map(|id| id.0).collect())
                })
                .unwrap();

            assert_eq!(ids, [5, 3, 1, 6]);
        });
    }

    #[test]
    fn db_impl_aborted_transaction_should_release_ids() {
        each_db!(|db| {
            insert_nodes(&db.db, 5);
            remove(&db.db, &[2, 4]);

            let aborted = db.db.transaction_mut(|t| -> Result<(), DbError> {
                t.exec_mut(QueryBuilder::insert().nodes().count(4).query())?;
                t.exec_mut(QueryBuilder::insert().edges().from(1).to([3, 5]).query())?;
                Err(abort())
            });

            assert_eq!(aborted, Err(abort()));
            assert_eq!(insert_nodes(&db.db, 3), [4, 2, 6]);
            assert_eq!(
                db.db
                    .exec_mut(QueryBuilder::insert().edges().from(1).to(3).query())
                    .unwrap()
                    .ids(),
                [DbId(-1)]
            );
        });
    }

    #[test]
    fn db_impl_failed_query_should_release_ids() {
        each_db!(|db| {
            insert_nodes(&db.db, 2);

            let failed = db.db.transaction_mut(|t| -> Result<(), DbError> {
                t.exec_mut(QueryBuilder::insert().nodes().count(2).query())?;
                t.exec_mut(QueryBuilder::insert().edges().from(1).to(10).query())?;
                Ok(())
            });

            assert!(failed.is_err());
            assert_eq!(insert_nodes(&db.db, 1), [3]);
        });
    }

    #[test]
    fn db_impl_failed_exec_mut_should_release_ids() {
        each_db!(|db| {
            insert_nodes(&db.db, 2);
            remove(&db.db, &[1]);

            let failed = db
                .db
                .exec_mut(QueryBuilder::insert().edges().from([1, 2]).to(10).query());

            assert!(failed.is_err());
            assert_eq!(insert_nodes(&db.db, 2), [1, 3]);
        });
    }

    #[test]
    fn db_impl_removed_edges_should_reuse_ids_last_removed_first() {
        each_db!(|db| {
            insert_nodes(&db.db, 2);
            db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
            db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
            db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
            remove(&db.db, &[-1, -3]);

            db.exec_mut_ids(QueryBuilder::insert().edges().from(2).to(1).query(), &[-3]);
            db.exec_mut_ids(QueryBuilder::insert().edges().from(2).to(1).query(), &[-1]);
            db.exec_mut_ids(QueryBuilder::insert().edges().from(2).to(1).query(), &[-4]);
        });
    }

    #[test]
    fn db_impl_removed_node_with_edges_should_release_edge_ids() {
        each_db!(|db| {
            insert_nodes(&db.db, 3);
            db.exec_mut(QueryBuilder::insert().edges().from(1).to([2, 3]).query(), 2);

            remove(&db.db, &[1]);

            assert_eq!(
                db.db
                    .exec(QueryBuilder::search().elements().query())
                    .unwrap()
                    .ids(),
                [DbId(2), DbId(3)]
            );
            assert_eq!(insert_nodes(&db.db, 1), [1]);
            db.exec_mut_ids(QueryBuilder::insert().edges().from(2).to(3).query(), &[-1]);
        });
    }

    #[test]
    fn db_impl_all_removed_should_reuse_every_id() {
        each_db!(|db| {
            let inserted = insert_nodes(&db.db, 64);
            remove(&db.db, &inserted);

            let mut reinserted = insert_nodes(&db.db, 64);

            reinserted.sort();
            assert_eq!(reinserted, inserted);
        });
    }

    #[test]
    fn db_impl_reopen_after_aborted_transaction_should_keep_free_slots() {
        each_persistent_db!(|db| {
            insert_nodes(&db.db, 5);
            remove(&db.db, &[2, 4]);
            let _ = db.db.transaction_mut(|t| -> Result<(), DbError> {
                t.exec_mut(QueryBuilder::insert().nodes().count(3).query())?;
                Err(abort())
            });

            let db = db.reopen();

            assert_eq!(insert_nodes(&db.db, 3), [4, 2, 6]);
        });
    }

    #[test]
    fn db_impl_reopen_should_keep_free_edge_slots() {
        each_persistent_db!(|db| {
            insert_nodes(&db.db, 2);
            db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
            db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
            remove(&db.db, &[-1]);

            let db = db.reopen();

            db.exec_mut_ids(QueryBuilder::insert().edges().from(2).to(1).query(), &[-1]);
        });
    }

    mod optimize_storage {
        use super::*;

        #[test]
        fn optimize_storage_should_hand_out_free_slots_of_optimized() {
            each_persistent_db!(|db| {
                insert_nodes(&db.db, 8);
                remove(&db.db, &[7, 5, 3, 1]);
                let db = db.reopen();
                assert_eq!(insert_nodes(&db.db, 1), [1]);

                db.db.optimize_storage().unwrap();

                assert_eq!(insert_nodes(&db.db, 4), [7, 5, 3, 9]);
            });
        }

        #[test]
        fn optimize_storage_should_keep_ids_of_remaining_elements() {
            each_db!(|db| {
                insert_nodes(&db.db, 6);
                remove(&db.db, &[2, 3]);

                db.db.optimize_storage().unwrap();

                db.exec_ids(QueryBuilder::search().elements().query(), &[1, 4, 5, 6]);
                assert_eq!(insert_nodes(&db.db, 3), [3, 2, 7]);
            });
        }
    }

    mod restore {
        use super::*;

        #[test]
        fn restore_should_hand_out_free_slots_of_restored() {
            each_db!(|db| {
                let backup_file =
                    TestFile::from("./db_impl_restore_should_hand_out_free_slots_of_restored.agdb");
                insert_nodes(&db.db, 4);
                remove(&db.db, &[2]);
                db.db.backup(backup_file.file_name()).unwrap();
                remove(&db.db, &[3]);

                db.db.restore(backup_file.file_name()).unwrap();

                assert_eq!(insert_nodes(&db.db, 2), [2, 5]);
            });
        }
    }
}
