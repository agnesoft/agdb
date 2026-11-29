#[macro_use]
mod test_db;

use agdb::DbError;
use agdb::DbErrorType;
use agdb::QueryBuilder;

mod insert_index_query {
    use super::*;
    mod query_mut {
        use super::*;
        mod process {
            use super::*;
            #[test]
            fn process_empty_data_should_create_index() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                });
            }

            #[test]
            fn process_existing_data_should_be_indexed() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                vec![("username", "user1").into(), ("age", 20).into()],
                                vec![("username", "user2").into()],
                                vec![("username", "user3").into(), ("age", 33).into()],
                            ])
                            .query(),
                        3,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(1)
                            .to(2)
                            .values([[("username", "user4").into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(QueryBuilder::insert().index("username").query(), 4);
                });
            }

            #[test]
            fn process_existing_index_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                    db.exec_mut_error(
                        QueryBuilder::insert().index("username").query(),
                        "Index 'username' already exists",
                    );
                });
            }

            #[test]
            fn process_rolled_back_should_remove_index() {
                each_db!(|db| {
                    db.transaction_mut_error(
                        |t| {
                            t.exec_mut(QueryBuilder::insert().index("username").query())?;
                            t.exec_mut(
                                QueryBuilder::insert()
                                    .nodes()
                                    .values([
                                        [("username", "user1").into()],
                                        [("username", "user2").into()],
                                        [("username", "user3").into()],
                                    ])
                                    .query(),
                            )?;
                            t.exec_mut(QueryBuilder::insert().index("username").query())?;
                            Ok(())
                        },
                        DbError::db(DbErrorType::NotAllowed, "Index 'username' already exists"),
                    );
                    db.exec(QueryBuilder::select().indexes().query(), 0);
                });
            }

            #[test]
            fn process_inserted_values_should_be_indexed() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("username", "user1").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                });
            }

            #[test]
            fn process_updated_values_should_be_reindexed() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("username", "user1").into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("username", "user2").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                });
            }

            #[test]
            fn process_updated_values_rolled_back_should_restore_index() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("username", "user1").into()]])
                            .query(),
                        1,
                    );
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(
                                QueryBuilder::insert()
                                    .values([[("username", "user2").into()]])
                                    .ids(1)
                                    .query(),
                            )?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                    db.exec(
                        QueryBuilder::search()
                            .index("username")
                            .value("user1")
                            .query(),
                        1,
                    );
                });
            }

            #[test]
            fn process_existing_index_should_report_not_allowed() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("username").query(), 0);

                    let error =
                        db.exec_mut_db_error(QueryBuilder::insert().index("username").query());

                    assert_eq!(error.ty, DbErrorType::NotAllowed);
                    db.exec(QueryBuilder::select().indexes().query(), 1);
                });
            }

            #[test]
            fn process_existing_data_should_make_values_searchable() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                [("age", 20).into()],
                                [("age", 33).into()],
                                [("age", 20).into()],
                            ])
                            .query(),
                        3,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(1)
                            .to(2)
                            .values([[("age", 20).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(QueryBuilder::insert().index("age").query(), 4);

                    db.exec_ids(
                        QueryBuilder::search().index("age").value(20).query(),
                        &[1, 3, -1],
                    );
                    db.exec_ids(QueryBuilder::search().index("age").value(33).query(), &[2]);
                    db.exec_ids(QueryBuilder::search().index("age").value(7).query(), &[]);
                });
            }

            #[test]
            fn process_more_elements_than_batch_should_index_all() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .count(5_000)
                            .values_uniform([("key", 1).into()])
                            .query(),
                        5_000,
                    );
                    db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);

                    db.exec_mut(QueryBuilder::insert().index("key").query(), 5_000);

                    db.exec(QueryBuilder::search().index("key").value(1).query(), 5_000);
                });
            }

            #[test]
            fn process_exact_batch_boundary_should_index_all() {
                each_db!(|db| {
                    for count in [4_095_u64, 4_096, 4_097] {
                        db.exec_mut(
                            QueryBuilder::insert()
                                .nodes()
                                .count(count)
                                .values_uniform([(format!("k{count}"), 1).into()])
                                .query(),
                            count,
                        );

                        db.exec_mut(
                            QueryBuilder::insert().index(format!("k{count}")).query(),
                            count,
                        );

                        db.exec(
                            QueryBuilder::search()
                                .index(format!("k{count}"))
                                .value(1)
                                .query(),
                            count,
                        );
                    }
                });
            }

            #[test]
            fn process_non_string_key_should_index_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(7_i64, "seven").into()], [(7_i64, "other").into()]])
                            .query(),
                        2,
                    );

                    db.exec_mut(QueryBuilder::insert().index(7_i64).query(), 2);

                    db.exec_ids(
                        QueryBuilder::search().index(7_i64).value("seven").query(),
                        &[1],
                    );
                });
            }

            #[test]
            fn process_removed_node_should_not_be_found_by_index() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()], [("k", 1).into()]])
                            .query(),
                        2,
                    );

                    db.exec_mut(QueryBuilder::remove().ids(1).query(), 1);

                    db.exec_ids(QueryBuilder::search().index("k").value(1).query(), &[2]);
                });
            }

            #[test]
            fn process_overwritten_value_should_move_index_entry() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("k", 2).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );

                    db.exec_ids(QueryBuilder::search().index("k").value(1).query(), &[]);
                    db.exec_ids(QueryBuilder::search().index("k").value(2).query(), &[1]);
                });
            }

            #[test]
            fn process_rolled_back_should_not_leave_index_searchable() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()]])
                            .query(),
                        1,
                    );
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::insert().index("k").query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "abort"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "abort"),
                    );

                    db.exec(QueryBuilder::select().indexes().query(), 0);
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 1);
                });
            }

            #[test]
            fn process_should_persist_index_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()], [("k", 2).into()]])
                            .query(),
                        2,
                    );

                    let db = db.reopen();

                    db.exec(QueryBuilder::select().indexes().query(), 1);
                    db.exec_ids(QueryBuilder::search().index("k").value(2).query(), &[2]);
                    db.exec_mut_error(
                        QueryBuilder::insert().index("k").query(),
                        "Index 'k' already exists",
                    );
                });
            }
        }
    }
}
