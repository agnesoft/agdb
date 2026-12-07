#[macro_use]
mod test_db;

use agdb::DbElement;
use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::DbKeyValue;
use agdb::QueryBuilder;

mod insert_edges_query {
    use super::*;
    mod query_mut {
        use super::*;
        mod process {
            use super::*;
            #[test]
            fn process_from_to_rolled_back_should_remove_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("alias1").query(), 1);
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(
                                QueryBuilder::insert().edges().from("alias1").to(2).query(),
                            )?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                    db.exec_error(QueryBuilder::select().ids(-3).query(), "Id '-3' not found");
                });
            }

            #[test]
            fn process_missing_from_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("alias1").query(), 1);
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut_error(
                        QueryBuilder::insert().edges().from("alias").to(2).query(),
                        "Alias 'alias' not found",
                    );
                });
            }

            #[test]
            fn process_from_to_should_insert_edges() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2", "alias3", "alias4"])
                            .query(),
                        4,
                    );
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .edges()
                            .from(["alias1", "alias2"])
                            .to(["alias3", "alias4"])
                            .each()
                            .query(),
                        &[-1, -2, -3, -4],
                    );
                });
            }

            #[test]
            fn process_from_to_each_should_insert_edge_per_pair() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2", "alias3"])
                            .query(),
                        3,
                    );
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .edges()
                            .from(["alias1", "alias2"])
                            .to("alias3")
                            .query(),
                        &[-1, -2],
                    );
                });
            }

            #[test]
            fn process_from_to_values_should_insert_values_on_every_edge() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2", "alias3", "alias4"])
                            .query(),
                        4,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(["alias1", "alias2"])
                            .to(["alias3", "alias4"])
                            .values([[("key", "value").into()], [("key", "value2").into()]])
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
                                values: vec![("key", "value").into()],
                            },
                            DbElement {
                                id: DbId(-2),
                                from: DbId(2),
                                to: DbId(4),
                                values: vec![("key", "value2").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_from_to_each_values_should_insert_values_per_edge() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2", "alias3", "alias4"])
                            .query(),
                        4,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(["alias1", "alias2"])
                            .to(["alias3", "alias4"])
                            .each()
                            .values([
                                [("key", "value1").into()],
                                [("key", "value2").into()],
                                [("key", "value3").into()],
                                [("key", "value4").into()],
                            ])
                            .query(),
                        4,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids([-1, -2, -3, -4]).query(),
                        &[
                            DbElement {
                                id: DbId(-1),
                                from: DbId(1),
                                to: DbId(3),
                                values: vec![("key", "value1").into()],
                            },
                            DbElement {
                                id: DbId(-2),
                                from: DbId(1),
                                to: DbId(4),
                                values: vec![("key", "value2").into()],
                            },
                            DbElement {
                                id: DbId(-3),
                                from: DbId(2),
                                to: DbId(3),
                                values: vec![("key", "value3").into()],
                            },
                            DbElement {
                                id: DbId(-4),
                                from: DbId(2),
                                to: DbId(4),
                                values: vec![("key", "value4").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_from_to_each_values_uniform_should_insert_same_values_on_every_edge() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2", "alias3", "alias4"])
                            .query(),
                        4,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(["alias1", "alias2"])
                            .to(["alias3", "alias4"])
                            .each()
                            .values_uniform([("key", "value").into(), ("key2", "value2").into()])
                            .query(),
                        4,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids([-1, -2, -3, -4]).query(),
                        &[
                            DbElement {
                                id: DbId(-1),
                                from: DbId(1),
                                to: DbId(3),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(-2),
                                from: DbId(1),
                                to: DbId(4),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(-3),
                                from: DbId(2),
                                to: DbId(3),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(-4),
                                from: DbId(2),
                                to: DbId(4),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_from_to_values_duplicate_key_should_keep_the_last_value() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("key").query(), 0);
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(1)
                            .to(2)
                            .values([[("key", 1).into(), ("key", 2).into()]])
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(-1).query(),
                        &[DbElement {
                            id: DbId(-1),
                            from: DbId(1),
                            to: DbId(2),
                            values: vec![("key", 2).into()],
                        }],
                    );
                    db.exec_ids(QueryBuilder::search().index("key").value(2).query(), &[-1]);
                    db.exec_ids(QueryBuilder::search().index("key").value(1).query(), &[]);
                });
            }

            #[test]
            fn process_from_to_each_values_duplicate_key_should_keep_the_last_value() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(1)
                            .to(2)
                            .each()
                            .values([[("key", 1).into(), ("key", 2).into()]])
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(-1).query(),
                        &[DbElement {
                            id: DbId(-1),
                            from: DbId(1),
                            to: DbId(2),
                            values: vec![("key", 2).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_from_to_values_bad_length_should_fail() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2", "alias3", "alias4"])
                            .query(),
                        4,
                    );
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .edges()
                            .from(["alias1", "alias2"])
                            .to(["alias3", "alias4"])
                            .values([[("key", "value").into()]])
                            .query(),
                        "Values (1) must match count (2)",
                    );
                });
            }

            #[test]
            fn process_from_to_each_values_bad_length_should_fail() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2", "alias3", "alias4"])
                            .query(),
                        4,
                    );
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .edges()
                            .from(["alias1", "alias2"])
                            .to(["alias3", "alias4"])
                            .each()
                            .values([[("key", "value").into()]])
                            .query(),
                        "Values (1) must match count (4)",
                    );
                });
            }

            #[test]
            fn process_from_to_values_asymmetric_should_insert_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2", "alias3"])
                            .query(),
                        3,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(["alias1", "alias2"])
                            .to("alias3")
                            .values([[("key", "value").into()], [("key", "value2").into()]])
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
                                values: vec![("key", "value").into()],
                            },
                            DbElement {
                                id: DbId(-2),
                                from: DbId(2),
                                to: DbId(3),
                                values: vec![("key", "value2").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_from_to_values_uniform_should_insert_same_values_on_every_edge() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2", "alias3"])
                            .query(),
                        3,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(["alias1", "alias2"])
                            .to("alias3")
                            .values_uniform([("key", "value").into(), ("key2", "value2").into()])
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
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(-2),
                                from: DbId(2),
                                to: DbId(3),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_from_to_search_should_insert_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(4).query(), 4);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from([1, 2])
                            .to([3, 4])
                            .query(),
                        2,
                    );
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .edges()
                            .from(QueryBuilder::search().from(1).query())
                            .to(QueryBuilder::search().from(3).query())
                            .query(),
                        &[-3, -4],
                    );
                });
            }

            #[test]
            fn process_from_to_inserted_nodes_should_insert_edges() {
                each_db!(|db| {
                    let from = db.exec_mut_result(QueryBuilder::insert().nodes().count(2).query());
                    let to = db.exec_mut_result(QueryBuilder::insert().nodes().count(2).query());

                    db.exec_mut_ids(
                        QueryBuilder::insert().edges().from(from).to(to).query(),
                        &[-1, -2],
                    );
                });
            }

            #[test]
            fn process_ids_search_without_edges_should_insert_new_edge() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .edges()
                            .ids(QueryBuilder::search().from(1).where_().edge().query())
                            .from(1)
                            .to(2)
                            .query(),
                        &[-1],
                    );
                });
            }

            #[test]
            fn process_ids_existing_edge_should_update_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .edges()
                            .ids(-1)
                            .from(1)
                            .to(2)
                            .values([[("key", 1).into()]])
                            .query(),
                        &[-1],
                    );
                });
            }

            #[test]
            fn process_ids_mismatched_values_length_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .edges()
                            .ids(-1)
                            .from(1)
                            .to(2)
                            .values(Vec::<Vec<DbKeyValue>>::new())
                            .query(),
                        "Values (0) must match count (1)",
                    );
                });
            }

            #[test]
            fn process_ids_unknown_edge_should_fail() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .edges()
                            .ids(-3)
                            .from(1)
                            .to(2)
                            .values([[("k", 1).into()]])
                            .query(),
                        "Id '-3' not found",
                    );
                });
            }

            #[test]
            fn process_ids_node_id_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .edges()
                            .ids(1)
                            .from(1)
                            .to(2)
                            .values([[("k", 1).into()]])
                            .query(),
                        "The ids for insert or update must all refer to edges - node id '1' found",
                    );
                });
            }

            #[test]
            fn process_missing_to_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    let error =
                        db.exec_mut_db_error(QueryBuilder::insert().edges().from(1).to(5).query());

                    assert_eq!(error.description, "Id '5' not found");
                    assert_eq!(error.ty, DbErrorType::NotFound);
                    assert_eq!(db.count_elements(), 1);
                });
            }

            #[test]
            fn process_missing_alias_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    db.exec_mut_error(
                        QueryBuilder::insert().edges().from(1).to("missing").query(),
                        "Alias 'missing' not found",
                    );
                });
            }

            #[test]
            fn process_edge_as_endpoint_should_not_insert_edge() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);

                    assert!(
                        db.db
                            .exec_mut(QueryBuilder::insert().edges().from(-1).to(2).query())
                            .is_err()
                    );
                    assert_eq!(db.count_elements(), 3);
                });
            }

            #[test]
            fn process_failure_midway_should_not_insert_earlier_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);

                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .edges()
                            .from([1, 2])
                            .to([2, 9])
                            .query(),
                        "Id '9' not found",
                    );

                    assert_eq!(db.count_elements(), 3);
                    db.exec_mut_ids(QueryBuilder::insert().edges().from(1).to(2).query(), &[-1]);
                });
            }

            #[test]
            fn process_from_to_same_node_should_insert_self_loop() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    db.exec_mut_ids(QueryBuilder::insert().edges().from(1).to(1).query(), &[-1]);

                    db.exec_elements(
                        QueryBuilder::select().ids(-1).query(),
                        &[DbElement {
                            id: DbId(-1),
                            from: DbId(1),
                            to: DbId(1),
                            values: vec![],
                        }],
                    );
                });
            }

            #[test]
            fn process_from_to_same_pair_should_insert_parallel_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);

                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .edges()
                            .from([1, 1, 1])
                            .to([2, 2, 2])
                            .query(),
                        &[-1, -2, -3],
                    );
                });
            }

            #[test]
            fn process_from_to_each_large_should_insert_all_pairs() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(50).query(), 50);
                    let nodes: Vec<i64> = (1..=50).collect();

                    let result = db.exec_mut_result(
                        QueryBuilder::insert()
                            .edges()
                            .from(nodes.clone())
                            .to(nodes)
                            .each()
                            .query(),
                    );

                    assert_eq!(result.result, 2_500);
                    assert_eq!(result.elements.last().unwrap().id, DbId(-2_500));
                    assert_eq!(db.count_elements(), 2_550);
                });
            }

            #[test]
            fn process_from_to_search_should_ignore_edges_in_search_result() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);

                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .edges()
                            .from(QueryBuilder::search().elements().query())
                            .to(2)
                            .query(),
                        &[-2, -3],
                    );
                });
            }

            #[test]
            fn process_from_to_empty_should_insert_nothing() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(Vec::<i64>::new())
                            .to(Vec::<i64>::new())
                            .query(),
                        0,
                    );

                    assert_eq!(db.count_elements(), 0);
                });
            }

            #[test]
            fn process_from_to_removed_node_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::remove().ids(2).query(), 1);

                    db.exec_mut_error(
                        QueryBuilder::insert().edges().from(1).to(2).query(),
                        "Id '2' not found",
                    );
                });
            }

            #[test]
            fn process_ids_values_should_replace_all_values_of_existing_edge() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(1)
                            .to(2)
                            .values([[("a", 1).into(), ("b", 2).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .edges()
                            .ids(-1)
                            .from(1)
                            .to(2)
                            .values([[("a", 10).into()]])
                            .query(),
                        &[-1],
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(-1).query(),
                        &[DbElement {
                            id: DbId(-1),
                            from: DbId(1),
                            to: DbId(2),
                            values: vec![("a", 10).into(), ("b", 2).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_ids_node_id_should_report_not_allowed() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);

                    let error = db.exec_mut_db_error(
                        QueryBuilder::insert()
                            .edges()
                            .ids(1)
                            .from(1)
                            .to(2)
                            .values([[("k", 1).into()]])
                            .query(),
                    );

                    assert_eq!(error.ty, DbErrorType::NotAllowed);
                    assert_eq!(db.count_elements(), 2);
                });
            }

            #[test]
            fn process_should_persist_edges_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from([1, 2])
                            .to([2, 3])
                            .values_uniform([("k", 1).into()])
                            .query(),
                        2,
                    );

                    let db = db.reopen();

                    db.exec_elements(
                        QueryBuilder::select().ids([-1, -2]).query(),
                        &[
                            DbElement {
                                id: DbId(-1),
                                from: DbId(1),
                                to: DbId(2),
                                values: vec![("k", 1).into()],
                            },
                            DbElement {
                                id: DbId(-2),
                                from: DbId(2),
                                to: DbId(3),
                                values: vec![("k", 1).into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_rolled_back_should_not_persist_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "abort"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "abort"),
                    );

                    let db = db.reopen();

                    assert_eq!(db.count_elements(), 2);
                    db.exec_mut_ids(QueryBuilder::insert().edges().from(1).to(2).query(), &[-1]);
                });
            }
        }
    }
}
