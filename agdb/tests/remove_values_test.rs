#[macro_use]
mod test_db;

use agdb::DbElement;
use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::QueryBuilder;

mod remove_values_query {
    use super::*;
    mod query_mut {
        use super::*;
        mod process {
            use super::*;
            #[test]
            fn process_ids_should_remove_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias", "alias2"])
                            .values_uniform([("key1", "value1").into()])
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(["alias", "alias2"]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key1", "value1").into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key1", "value1").into()],
                            },
                        ],
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .values("key1")
                            .ids(["alias", "alias2"])
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(["alias", "alias2"]).query(),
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
                                values: vec![],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_search_should_remove_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("key", 1).into()], [("key", 2).into()]])
                            .query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
                    db.exec_mut(
                        QueryBuilder::remove()
                            .values("key")
                            .ids(QueryBuilder::search().from(1).query())
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids([1, 2]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId(-1),
                                to: DbId::default(),
                                values: vec![],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId(-1),
                                values: vec![],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_search_alt_should_remove_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("key", 1).into()], [("key", 2).into()]])
                            .query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
                    db.exec_mut(
                        QueryBuilder::remove()
                            .values("key")
                            .search()
                            .from(1)
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids([1, 2]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId(-1),
                                to: DbId::default(),
                                values: vec![],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId(-1),
                                values: vec![],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_missing_key_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias", "alias2"])
                            .values_uniform([("key1", "value1").into(), ("key2", 100).into()])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .values("key3")
                            .ids(["alias", "alias2"])
                            .query(),
                        0,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(["alias", "alias2"]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key1", "value1").into(), ("key2", 100).into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key1", "value1").into(), ("key2", 100).into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_missing_id_should_fail() {
                each_db!(|db| {
                    let error =
                        db.exec_mut_db_error(QueryBuilder::remove().values("k").ids(3).query());

                    assert_eq!(error.description, "Id '3' not found");
                    assert_eq!(error.ty, DbErrorType::NotFound);
                });
            }

            #[test]
            fn process_missing_alias_should_fail() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::remove().values("k").ids("missing").query(),
                        "Alias 'missing' not found",
                    );
                });
            }

            #[test]
            fn process_missing_id_midway_should_not_remove_earlier_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut_error(
                        QueryBuilder::remove().values("k").ids([1, 9]).query(),
                        "Id '9' not found",
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("k", 1).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_no_keys_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(
                        QueryBuilder::remove()
                            .values(Vec::<&str>::new())
                            .ids(1)
                            .query(),
                        0,
                    );

                    db.exec(QueryBuilder::select().ids(1).query(), 1);
                });
            }

            #[test]
            fn process_some_missing_keys_should_count_removed_only() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("a", 1).into(), ("b", 2).into(), ("c", 3).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(
                        QueryBuilder::remove()
                            .values(["a", "missing", "c"])
                            .ids(1)
                            .query(),
                        2,
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("b", 2).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_edge_id_should_remove_values_of_edge() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(1)
                            .to(2)
                            .values([[("w", 1).into(), ("x", 2).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(QueryBuilder::remove().values("w").ids(-1).query(), 1);

                    db.exec_elements(
                        QueryBuilder::select().ids(-1).query(),
                        &[DbElement {
                            id: DbId(-1),
                            from: DbId(1),
                            to: DbId(2),
                            values: vec![("x", 2).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_non_string_key_should_remove_value() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(1_i64, "one").into(), (2_u64, "two").into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(QueryBuilder::remove().values([1_i64]).ids(1).query(), 1);

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![(2_u64, "two").into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_many_keys_should_remove_all_values() {
                each_db!(|db| {
                    let values: Vec<agdb::DbKeyValue> = (0..1_000)
                        .map(|i| (format!("key-{i}"), i as i64).into())
                        .collect();
                    let keys: Vec<String> = (0..1_000).map(|i| format!("key-{i}")).collect();
                    db.exec_mut(QueryBuilder::insert().nodes().values([values]).query(), 1);

                    db.exec_mut(QueryBuilder::remove().values(keys).ids(1).query(), 1_000);

                    assert!(
                        db.exec_result(QueryBuilder::select().ids(1).query())
                            .elements[0]
                            .values
                            .is_empty()
                    );
                });
            }

            #[test]
            fn process_search_empty_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(
                        QueryBuilder::remove()
                            .values("k")
                            .search()
                            .from(1)
                            .where_()
                            .edge()
                            .query(),
                        0,
                    );
                });
            }

            #[test]
            fn process_rolled_back_should_restore_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("a", 1).into(), ("b", 2).into()]])
                            .query(),
                        1,
                    );
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().values(["a", "b"]).ids(1).query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "abort"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "abort"),
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("a", 1).into(), ("b", 2).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_should_persist_removal_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("a", 1).into(), ("b", 2).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(QueryBuilder::remove().values("a").ids(1).query(), 1);

                    let db = db.reopen();

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("b", 2).into()],
                        }],
                    );
                });
            }
        }
    }
}
