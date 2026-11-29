#[macro_use]
mod test_db;

use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbValue;
use agdb::QueryBuilder;

mod remove_index_query {
    use super::*;
    mod query_mut {
        use super::*;
        mod process {
            use super::*;
            #[test]
            fn process_index_with_data_should_remove_index() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                vec![("username", "user1").into()],
                                vec![("username", "user2").into()],
                                vec![("username", "user3").into()],
                            ])
                            .query(),
                        3,
                    );
                    db.exec_mut(QueryBuilder::remove().index("username").query(), 3);
                    db.exec(QueryBuilder::select().indexes().query(), 0);
                });
            }

            #[test]
            fn process_missing_index_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::remove().index("username").query(), 0);
                });
            }

            #[test]
            fn process_index_rolled_back_should_restore_index() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                [("username", "user1").into()],
                                [("username", "user2").into()],
                                [("username", "user3").into()],
                            ])
                            .query(),
                        3,
                    );
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().index("username").query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                    db.exec(QueryBuilder::select().indexes().query(), 1);
                });
            }

            #[test]
            fn process_node_with_indexed_values_should_unindex_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                vec![("username", "user1").into(), ("age", 20).into()],
                                vec![("username", "user2").into(), ("age", 33).into()],
                                vec![("username", "user3").into()],
                            ])
                            .query(),
                        3,
                    );
                    db.exec_mut(QueryBuilder::remove().ids(2).query(), 1);
                    let result = db.exec_result(QueryBuilder::select().indexes().query());
                    assert_eq!(result.elements[0].values[0].value, DbValue::from(2_u64));
                });
            }

            #[test]
            fn process_indexed_key_should_unindex_removed_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                vec![("username", "user1").into(), ("age", 20).into()],
                                vec![("username", "user2").into(), ("age", 33).into()],
                                vec![("username", "user3").into()],
                            ])
                            .query(),
                        3,
                    );
                    db.exec_mut(QueryBuilder::remove().values("username").ids(2).query(), 1);
                    let result = db.exec_result(QueryBuilder::select().indexes().query());
                    assert_eq!(result.elements[0].values[0].value, DbValue::from(2_u64));
                });
            }

            #[test]
            fn process_indexed_key_rolled_back_should_restore_index() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                vec![("username", "user1").into(), ("age", 20).into()],
                                vec![("username", "user2").into(), ("age", 33).into()],
                                vec![("username", "user3").into()],
                            ])
                            .query(),
                        3,
                    );
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().values("username").ids(2).query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );

                    let result = db.exec_result(QueryBuilder::select().indexes().query());
                    assert_eq!(result.elements[0].values[0].value, DbValue::from(3_u64));
                });
            }

            #[test]
            fn process_index_should_report_number_of_indexed_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()], [("k", 2).into()], [("other", 1).into()]])
                            .query(),
                        3,
                    );
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 2);

                    db.exec_mut(QueryBuilder::remove().index("k").query(), 2);

                    db.exec(QueryBuilder::select().indexes().query(), 0);
                });
            }

            #[test]
            fn process_index_should_keep_values_and_other_indexes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("a").query(), 0);
                    db.exec_mut(QueryBuilder::insert().index("b").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("a", 1).into(), ("b", 2).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(QueryBuilder::remove().index("a").query(), 1);

                    db.exec_ids(QueryBuilder::search().index("b").value(2).query(), &[1]);
                    db.exec(QueryBuilder::select().indexes().query(), 1);
                    db.exec(QueryBuilder::select().ids(1).query(), 1);
                });
            }

            #[test]
            fn process_index_should_not_be_searchable_afterwards() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);
                    db.exec_mut(QueryBuilder::remove().index("k").query(), 0);

                    let error =
                        db.exec_db_error(QueryBuilder::search().index("k").value(1).query());

                    assert_eq!(error.ty, DbErrorType::NotFound);
                });
            }

            #[test]
            fn process_index_twice_should_remove_it_once() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);

                    db.exec_mut(QueryBuilder::remove().index("k").query(), 0);
                    db.exec_mut(QueryBuilder::remove().index("k").query(), 0);
                });
            }

            #[test]
            fn process_index_should_allow_recreating_it() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 1);
                    db.exec_mut(QueryBuilder::remove().index("k").query(), 1);

                    db.exec_mut(QueryBuilder::insert().index("k").query(), 1);

                    db.exec_ids(QueryBuilder::search().index("k").value(1).query(), &[1]);
                });
            }

            #[test]
            fn process_index_with_many_values_should_remove_all_entries() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .count(5_000)
                            .values_uniform([("k", 1).into()])
                            .query(),
                        5_000,
                    );
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 5_000);

                    db.exec_mut(QueryBuilder::remove().index("k").query(), 5_000);

                    db.exec(QueryBuilder::select().indexes().query(), 0);
                });
            }

            #[test]
            fn process_non_string_index_should_remove_index() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index(5_i64).query(), 0);

                    db.exec_mut(QueryBuilder::remove().index(5_i64).query(), 0);

                    db.exec(QueryBuilder::select().indexes().query(), 0);
                });
            }

            #[test]
            fn process_removed_values_should_not_be_found_by_index() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()], [("k", 1).into()]])
                            .query(),
                        2,
                    );

                    db.exec_mut(QueryBuilder::remove().values("k").ids(1).query(), 1);

                    db.exec_ids(QueryBuilder::search().index("k").value(1).query(), &[2]);
                });
            }

            #[test]
            fn process_index_should_stay_removed_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);
                    db.exec_mut(QueryBuilder::remove().index("k").query(), 0);

                    let db = db.reopen();

                    db.exec(QueryBuilder::select().indexes().query(), 0);
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);
                });
            }
        }
    }
}
