#[macro_use]
mod test_db;

use agdb::DbElement;
use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::QueryBuilder;
use agdb::QueryResult;

mod remove_query {
    use super::*;
    mod query_mut {
        use super::*;
        mod process {
            use super::*;
            #[test]
            fn process_nodes_rolled_back_should_restore_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("alias").query(), 1);
                    db.transaction_mut_error(
                        |t| {
                            t.exec_mut(QueryBuilder::remove().ids("alias").query())
                                .unwrap();
                            t.exec(QueryBuilder::select().ids(DbId(1)).query())
                        },
                        DbError::db(DbErrorType::NotFound, "Id '1' not found"),
                    );
                    db.exec(QueryBuilder::select().ids(String::from("alias")).query(), 1);
                });
            }

            #[test]
            fn process_nodes_should_remove_nodes() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias", "alias2"])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .ids([String::from("alias"), String::from("alias2")])
                            .query(),
                        2,
                    );
                });
            }

            #[test]
            fn process_missing_nodes_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::remove().ids(1).query(), 0);
                });
            }

            #[test]
            fn process_missing_aliases_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::remove().ids("alias").query(), 0);
                });
            }

            #[test]
            fn process_nodes_with_alias_should_remove_alias() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("alias").query(), 1);
                    db.exec_mut(QueryBuilder::remove().ids(1).query(), 1);
                    db.exec_error(
                        QueryBuilder::select().ids("alias").query(),
                        "Alias 'alias' not found",
                    );
                });
            }

            #[test]
            fn process_nodes_without_alias_rolled_back_should_restore_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().ids(1).query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                    db.exec_ids(QueryBuilder::select().ids(1).query(), &[1]);
                });
            }

            #[test]
            fn process_missing_nodes_rolled_back_should_succeed() {
                each_db!(|db| {
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().ids(1).query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                });
            }

            #[test]
            fn process_missing_aliases_rolled_back_should_succeed() {
                each_db!(|db| {
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().ids("alias").query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                });
            }

            #[test]
            fn process_nodes_with_edges_should_remove_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from([1, 2])
                            .to([2, 1])
                            .query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::remove().ids(1).query(), 1);
                    db.exec_error(QueryBuilder::select().ids(-3).query(), "Id '-3' not found");
                });
            }

            #[test]
            fn process_nodes_with_edges_rolled_back_should_restore_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(1).query(), 1);
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().ids(1).query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                    db.exec_ids(QueryBuilder::select().ids(-1).query(), &[-1]);
                });
            }

            #[test]
            fn process_nodes_with_values_should_remove_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("key", "value").into()]])
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("key", "value").into()],
                        }],
                    );
                    db.exec_mut(QueryBuilder::remove().ids(1).query(), 1);
                    db.exec_error(QueryBuilder::select().ids(1).query(), "Id '1' not found");
                });
            }

            #[test]
            fn process_nodes_with_values_rolled_back_should_restore_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("key", vec![1, 2, 3]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("key", vec![1, 2, 3]).into()],
                        }],
                    );

                    db.transaction_mut_error(
                        |t| -> Result<QueryResult, DbError> {
                            t.exec_mut(QueryBuilder::remove().ids(1).query()).unwrap();
                            t.exec(QueryBuilder::select().ids(1).query())
                        },
                        DbError::db(DbErrorType::NotFound, "Id '1' not found"),
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("key", vec![1, 2, 3]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_nodes_search_should_remove_found_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut_ids(QueryBuilder::insert().edges().from(1).to(2).query(), &[-1]);

                    db.exec_mut(
                        QueryBuilder::remove()
                            .ids(QueryBuilder::search().from(1).query())
                            .query(),
                        2,
                    );
                    db.exec_error(QueryBuilder::select().ids(1).query(), "Id '1' not found");
                    db.exec_error(QueryBuilder::select().ids(2).query(), "Id '2' not found");
                });
            }

            #[test]
            fn process_nodes_search_alt_should_remove_found_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut_ids(QueryBuilder::insert().edges().from(1).to(2).query(), &[-1]);

                    db.exec_mut(QueryBuilder::remove().search().from(1).query(), 2);
                    db.exec_error(QueryBuilder::select().ids(1).query(), "Id '1' not found");
                    db.exec_error(QueryBuilder::select().ids(2).query(), "Id '2' not found");
                });
            }

            #[test]
            fn process_nodes_should_remove_edges_with_all_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(2)
                            .to(3)
                            .values([[("some_key", 100).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(QueryBuilder::remove().ids(2).query(), 1);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from([1, 1])
                            .to([3, 3])
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids([-1, -2]).query(),
                        &[
                            DbElement {
                                id: DbId(-1),
                                from: DbId(1),
                                to: DbId(3),
                                values: vec![],
                            },
                            DbElement {
                                id: DbId(-2),
                                from: DbId(1),
                                to: DbId(3),
                                values: vec![],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_nodes_rolled_back_should_restore_edges_with_all_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(2)
                            .to(3)
                            .values([[("some_key", 100).into()]])
                            .query(),
                        1,
                    );
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().ids(2).query())?;
                            t.exec_mut(
                                QueryBuilder::insert()
                                    .edges()
                                    .from([1, 1])
                                    .to([3, 3])
                                    .query(),
                            )?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(-1).query(),
                        &[DbElement {
                            id: DbId(-1),
                            from: DbId(2),
                            to: DbId(3),
                            values: vec![("some_key", 100).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_zero_id_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    db.exec_mut(QueryBuilder::remove().ids(0).query(), 0);

                    assert_eq!(db.count_elements(), 1);
                });
            }

            #[test]
            fn process_same_node_twice_should_remove_it_once() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);

                    db.exec_mut(QueryBuilder::remove().ids([1, 1]).query(), 1);

                    db.exec_ids(QueryBuilder::search().elements().query(), &[2]);
                });
            }

            #[test]
            fn process_nodes_and_edges_should_remove_both() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to([2, 3]).query(), 2);

                    db.exec_mut(QueryBuilder::remove().ids([-1, 3]).query(), 2);

                    db.exec_ids(QueryBuilder::search().elements().query(), &[1, 2]);
                });
            }

            #[test]
            fn process_node_with_self_loop_should_remove_loop() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(1).query(), 1);

                    db.exec_mut(QueryBuilder::remove().ids(1).query(), 1);

                    assert_eq!(db.count_elements(), 0);
                });
            }

            #[test]
            fn process_node_with_many_edges_should_remove_all_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(501).query(), 501);
                    let to: Vec<i64> = (2..=501).collect();
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(1)
                            .to(to.clone())
                            .query(),
                        500,
                    );
                    db.exec_mut(QueryBuilder::insert().edges().from(to).to(1).query(), 500);

                    db.exec_mut(QueryBuilder::remove().ids(1).query(), 1);

                    assert_eq!(db.count_elements(), 500);
                    db.exec(QueryBuilder::select().edge_count().ids(2).query(), 0);
                });
            }

            #[test]
            fn process_node_should_free_alias_for_reuse() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("a").query(), 1);

                    db.exec_mut(QueryBuilder::remove().ids("a").query(), 1);

                    assert!(db.all_aliases().is_empty());
                    db.exec_mut_ids(QueryBuilder::insert().nodes().aliases("a").query(), &[1]);
                    assert_eq!(db.all_aliases(), [(1, "a".to_string())]);
                });
            }

            #[test]
            fn process_node_should_unindex_its_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()], [("k", 1).into()]])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(1)
                            .to(2)
                            .values([[("k", 1).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(QueryBuilder::remove().ids(1).query(), 1);

                    db.exec_ids(QueryBuilder::search().index("k").value(1).query(), &[2]);
                });
            }

            #[test]
            fn process_nodes_rolled_back_should_restore_aliases_and_indexes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("k").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["a", "b"])
                            .values_uniform([("k", 1).into()])
                            .query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::insert().edges().from("a").to("b").query(), 1);
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().ids(["a", "b"]).query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "abort"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "abort"),
                    );

                    assert_eq!(
                        db.all_aliases(),
                        [(1, "a".to_string()), (2, "b".to_string())]
                    );
                    db.exec_ids(QueryBuilder::search().index("k").value(1).query(), &[1, 2]);
                    db.exec_ids(QueryBuilder::search().elements().query(), &[1, 2, -1]);
                });
            }

            #[test]
            fn process_search_with_limit_should_remove_limited_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);

                    db.exec_mut(
                        QueryBuilder::remove()
                            .ids(QueryBuilder::search().elements().limit(2).query())
                            .query(),
                        2,
                    );

                    db.exec_ids(QueryBuilder::search().elements().query(), &[3, 4, 5]);
                });
            }

            #[test]
            fn process_many_nodes_should_remove_all_and_reuse_ids() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(5_000).query(), 5_000);

                    db.exec_mut(
                        QueryBuilder::remove()
                            .ids(QueryBuilder::search().elements().query())
                            .query(),
                        5_000,
                    );

                    assert_eq!(db.count_elements(), 0);
                    db.exec_mut_ids(QueryBuilder::insert().nodes().count(1).query(), &[5_000]);
                });
            }

            #[test]
            fn process_missing_node_should_not_report_error() {
                each_db!(|db| {
                    let result = db.exec_mut_result(QueryBuilder::remove().ids([5, 6]).query());

                    assert_eq!(result.result, 0);
                    assert!(result.elements.is_empty());
                });
            }

            #[test]
            fn process_nodes_should_stay_removed_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["a", "b"])
                            .values_uniform([("k", 1).into()])
                            .query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::insert().edges().from("a").to("b").query(), 1);
                    db.exec_mut(QueryBuilder::remove().ids("a").query(), 1);

                    let db = db.reopen();

                    db.exec_ids(QueryBuilder::search().elements().query(), &[2]);
                    assert_eq!(db.all_aliases(), [(2, "b".to_string())]);
                    db.exec_mut_ids(QueryBuilder::insert().nodes().aliases("a").query(), &[1]);
                });
            }
        }
    }
}
