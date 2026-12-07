#[macro_use]
mod test_db;

use agdb::DbElement;
use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::QueryBuilder;

mod insert_nodes_query {
    use super::*;
    mod query_mut {
        use super::*;
        mod process {
            use super::*;
            #[test]
            fn process_aliases_rolled_back_should_remove_nodes() {
                each_db!(|db| {
                    db.transaction_mut_error(
                        |transaction| -> Result<(), DbError> {
                            transaction.exec_mut(
                                QueryBuilder::insert().nodes().aliases("alias").query(),
                            )?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                    db.exec_error(
                        QueryBuilder::select().ids("alias").query(),
                        "Alias 'alias' not found",
                    );
                });
            }

            #[test]
            fn process_existing_alias_should_reuse_node() {
                each_db!(|db| {
                    db.exec_mut_ids(
                        QueryBuilder::insert().nodes().aliases("alias").query(),
                        &[1],
                    );
                    db.exec_mut_ids(
                        QueryBuilder::insert().nodes().aliases("alias").query(),
                        &[1],
                    );
                });
            }

            #[test]
            fn process_aliases_should_insert_aliased_nodes() {
                each_db!(|db| {
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2"])
                            .query(),
                        &[1, 2],
                    );
                });
            }

            #[test]
            fn process_empty_alias_should_fail() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias", ""])
                            .query(),
                        "Empty alias is not allowed",
                    );
                    db.exec(QueryBuilder::search().elements().query(), 0);
                });
            }

            #[test]
            fn process_ids_empty_alias_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("alias").query(), 1);
                    db.exec_mut_error(
                        QueryBuilder::insert().nodes().ids(1).aliases("").query(),
                        "Empty alias is not allowed",
                    );
                    db.exec_ids(QueryBuilder::select().ids("alias").query(), &[1]);
                });
            }

            #[test]
            fn process_count_should_insert_nodes() {
                each_db!(|db| {
                    db.exec_mut_ids(QueryBuilder::insert().nodes().count(2).query(), &[1, 2]);
                });
            }

            #[test]
            fn process_aliases_values_should_insert_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2"])
                            .values([
                                vec![("key", "value").into(), ("key2", "value2").into()],
                                vec![("key", "value3").into()],
                            ])
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(["alias1", "alias2"]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value3").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_aliases_values_rolled_back_should_remove_nodes() {
                each_db!(|db| {
                    db.transaction_mut_error(
                        |transaction| -> Result<(), DbError> {
                            transaction
                                .exec_mut(
                                    QueryBuilder::insert()
                                        .nodes()
                                        .aliases(["alias1", "alias2"])
                                        .values([
                                            vec![
                                                ("key", "value").into(),
                                                ("key2", "value2").into(),
                                            ],
                                            vec![("key", "value3").into()],
                                        ])
                                        .query(),
                                )
                                .unwrap();
                            assert_eq!(
                                transaction
                                    .exec(QueryBuilder::select().ids(["alias1", "alias2"]).query())
                                    .unwrap()
                                    .elements,
                                &[
                                    DbElement {
                                        id: DbId(1),
                                        from: DbId::default(),
                                        to: DbId::default(),
                                        values: vec![
                                            ("key", "value").into(),
                                            ("key2", "value2").into()
                                        ],
                                    },
                                    DbElement {
                                        id: DbId(2),
                                        from: DbId::default(),
                                        to: DbId::default(),
                                        values: vec![("key", "value3").into()],
                                    },
                                ],
                            );
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                    db.exec_error(
                        QueryBuilder::select().ids("alias1").query(),
                        "Alias 'alias1' not found",
                    );
                    db.exec_error(
                        QueryBuilder::select().ids("alias2").query(),
                        "Alias 'alias2' not found",
                    );
                });
            }

            #[test]
            fn process_aliases_values_uniform_should_insert_same_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias1", "alias2"])
                            .values_uniform([("key", "value").into(), ("key2", "value2").into()])
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(["alias1", "alias2"]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_count_values_uniform_should_insert_same_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .count(2)
                            .values_uniform([("key", "value").into(), ("key2", "value2").into()])
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids([1, 2]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_values_should_insert_nodes() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                vec![("key", "value").into(), ("key2", "value2").into()],
                                vec![("key", "value3").into()],
                            ])
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids([1, 2]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value").into(), ("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value3").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_existing_aliases_values_should_update_nodes() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases("alias")
                            .values([[("key", 1).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["new_alias", "alias", "alias3"])
                            .values([
                                vec![("some_key", "value").into()],
                                vec![("key", 10).into(), ("new_key", 100).into()],
                                vec![],
                            ])
                            .query(),
                        3,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(["alias", "new_alias"]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", 10).into(), ("new_key", 100).into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("some_key", "value").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_aliases_values_mismatched_length_should_fail() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias", "alias2"])
                            .values([[("key", 1).into()]])
                            .query(),
                        "Aliases (2) must be less than or equal to values (1)",
                    );
                });
            }

            #[test]
            fn process_ids_missing_alias_should_insert_new_node() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("key").query(), 0);
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .nodes()
                            .ids(QueryBuilder::search().index("key").value(1).query())
                            .values([[("key", 1).into()]])
                            .query(),
                        &[1],
                    );
                });
            }

            #[test]
            fn process_ids_count_should_insert_new_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("key").query(), 0);
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .nodes()
                            .ids(QueryBuilder::search().index("key").value(1).query())
                            .count(3)
                            .query(),
                        &[1, 2, 3],
                    );
                });
            }

            #[test]
            fn process_ids_existing_should_replace_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .nodes()
                            .ids(QueryBuilder::search().from(1).query())
                            .values([[("key", 1).into()]])
                            .query(),
                        &[1],
                    );
                });
            }

            #[test]
            fn process_ids_new_alias_should_replace_values_and_alias() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .nodes()
                            .ids(QueryBuilder::search().from(1).query())
                            .aliases("my_alias")
                            .values([[("key", 1).into()]])
                            .query(),
                        &[1],
                    );
                    db.exec_ids(QueryBuilder::select().ids("my_alias").query(), &[1]);
                });
            }

            #[test]
            fn process_ids_update_alias_should_replace_alias() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert().nodes().aliases("my_alias").query(),
                        1,
                    );
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .nodes()
                            .ids(QueryBuilder::search().from(1).query())
                            .aliases("my_alias2")
                            .query(),
                        &[1],
                    );
                    db.exec_error(
                        QueryBuilder::select().ids("my_alias").query(),
                        "Alias 'my_alias' not found",
                    );
                    db.exec_ids(QueryBuilder::select().ids("my_alias2").query(), &[1]);
                });
            }

            #[test]
            fn process_ids_mismatched_length_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .nodes()
                            .ids([1, 2])
                            .values([[]])
                            .query(),
                        "Values (1) must match ids (2)",
                    );
                });
            }

            #[test]
            fn process_ids_edge_id_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
                    db.exec_mut_error(
                        QueryBuilder::insert().nodes().ids(-1).count(1).query(),
                        "The ids for insert or update must all refer to nodes - edge id '-1' found",
                    );
                });
            }

            #[test]
            fn process_aliases_and_ids_should_insert_mixed_nodes() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases("users")
                            .values([
                                vec![],
                                vec![("name", "alice").into()],
                                vec![("name", "bob").into()],
                            ])
                            .query(),
                        3,
                    );
                });
            }

            #[test]
            fn process_ids_values_uniform_should_insert_same_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .ids([1, 2])
                            .values_uniform([("key", "value").into()])
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids([1, 2]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value").into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("key", "value").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_edge_id_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);

                    let error = db.exec_mut_db_error(
                        QueryBuilder::insert()
                            .nodes()
                            .ids(-1)
                            .values([[("k", 1).into()]])
                            .query(),
                    );

                    assert_eq!(
                        error.description,
                        "The ids for insert or update must all refer to nodes - edge id '-1' found"
                    );
                    assert_eq!(error.ty, DbErrorType::NotAllowed);
                });
            }

            #[test]
            fn process_ids_mismatched_values_length_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);

                    let error = db.exec_mut_db_error(
                        QueryBuilder::insert()
                            .nodes()
                            .ids([1, 2])
                            .values([[("k", 1).into()]])
                            .query(),
                    );

                    assert_eq!(error.description, "Values (1) must match ids (2)");
                    assert_eq!(error.ty, DbErrorType::NotEnoughData);
                    db.exec_elements(
                        QueryBuilder::select().ids([1, 2]).query(),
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
            fn process_ids_missing_id_should_fail() {
                each_db!(|db| {
                    let error = db.exec_mut_db_error(
                        QueryBuilder::insert()
                            .nodes()
                            .ids(7)
                            .values([[("k", 1).into()]])
                            .query(),
                    );

                    assert_eq!(error.description, "Id '7' not found");
                    assert_eq!(error.ty, DbErrorType::NotFound);
                });
            }

            #[test]
            fn process_ids_search_should_update_found_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);

                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .nodes()
                            .ids(QueryBuilder::search().elements().query())
                            .values_uniform([("k", 1).into()])
                            .query(),
                        &[1, 2, 3],
                    );

                    db.exec(
                        QueryBuilder::search()
                            .elements()
                            .where_()
                            .key("k")
                            .value(agdb::Comparison::Equal(1.into()))
                            .query(),
                        3,
                    );
                });
            }

            #[test]
            fn process_count_zero_should_insert_nothing() {
                each_db!(|db| {
                    db.exec_mut_ids(QueryBuilder::insert().nodes().count(0).query(), &[]);

                    assert_eq!(db.count_elements(), 0);
                });
            }

            #[test]
            fn process_count_large_should_insert_all_nodes() {
                each_db!(|db| {
                    let result =
                        db.exec_mut_result(QueryBuilder::insert().nodes().count(5_000).query());

                    assert_eq!(result.result, 5_000);
                    assert_eq!(result.elements.first().unwrap().id, DbId(1));
                    assert_eq!(result.elements.last().unwrap().id, DbId(5_000));
                    assert_eq!(db.count_elements(), 5_000);
                });
            }

            #[test]
            fn process_many_aliases_should_insert_all_nodes() {
                each_db!(|db| {
                    let aliases: Vec<String> = (0..1_000).map(|i| format!("alias-{i}")).collect();

                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(aliases.clone())
                            .query(),
                        1_000,
                    );

                    assert_eq!(db.all_aliases().len(), 1_000);
                    db.exec_ids(QueryBuilder::select().ids("alias-999").query(), &[1_000]);
                });
            }

            #[test]
            fn process_duplicate_alias_in_query_should_reuse_node() {
                each_db!(|db| {
                    db.exec_mut_ids(
                        QueryBuilder::insert().nodes().aliases(["a", "a"]).query(),
                        &[1, 1],
                    );

                    assert_eq!(db.count_elements(), 1);
                });
            }

            #[test]
            fn process_empty_alias_midway_should_not_insert_earlier_nodes() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::insert().nodes().aliases(["a", ""]).query(),
                        "Empty alias is not allowed",
                    );

                    assert_eq!(db.count_elements(), 0);
                    assert!(db.all_aliases().is_empty());
                    db.exec_mut_ids(QueryBuilder::insert().nodes().count(1).query(), &[1]);
                });
            }

            #[test]
            fn process_values_duplicate_key_should_keep_the_last_value() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("key").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("key", 1).into(), ("key", 2).into()]])
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("key", 2).into()],
                        }],
                    );
                    db.exec_ids(QueryBuilder::search().index("key").value(2).query(), &[1]);
                    db.exec_ids(QueryBuilder::search().index("key").value(1).query(), &[]);
                });
            }

            #[test]
            fn process_values_duplicate_key_should_keep_its_first_position() {
                for count in [1_i64, 20] {
                    each_db!(|db| {
                        let mut values: Vec<agdb::DbKeyValue> = vec![("key", 1).into()];
                        values.extend((0..count).map(|i| (i, i).into()));
                        values.push(("key", 2).into());
                        db.exec_mut(QueryBuilder::insert().nodes().values([values]).query(), 1);

                        let mut expected: Vec<agdb::DbKeyValue> = vec![("key", 2).into()];
                        expected.extend((0..count).map(|i| (i, i).into()));
                        db.exec_elements(
                            QueryBuilder::select().ids(1).query(),
                            &[DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: expected,
                            }],
                        );
                    });
                }
            }

            #[test]
            fn process_large_values_should_round_trip() {
                each_db!(|db| {
                    let big_string = "v".repeat(50_000);
                    let big_bytes = vec![0xAB_u8; 50_000];
                    let values: Vec<agdb::DbKeyValue> = vec![
                        ("string", big_string.as_str()).into(),
                        ("bytes", big_bytes.clone()).into(),
                        ("i64", i64::MIN).into(),
                        ("u64", u64::MAX).into(),
                        ("f64", -0.5_f64).into(),
                        ("vec", vec![1_i64, 2, 3]).into(),
                        ("", "empty key").into(),
                    ];

                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([values.clone()])
                            .query(),
                        1,
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values,
                        }],
                    );
                });
            }

            #[test]
            fn process_should_persist_nodes_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["a", "b"])
                            .values([[("k", 1).into()], [("k", 2).into()]])
                            .query(),
                        2,
                    );

                    let db = db.reopen();

                    db.exec_elements(
                        QueryBuilder::select().ids(["a", "b"]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("k", 1).into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("k", 2).into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_rolled_back_should_not_persist_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("keep").query(), 1);
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(
                                QueryBuilder::insert()
                                    .nodes()
                                    .aliases(["x", "y"])
                                    .values_uniform([("k", 1).into()])
                                    .query(),
                            )?;
                            Err(DbError::db(DbErrorType::NotAllowed, "abort"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "abort"),
                    );

                    let db = db.reopen();

                    assert_eq!(db.count_elements(), 1);
                    assert_eq!(db.all_aliases(), vec![(1, "keep".to_string())]);
                });
            }
        }
    }
}
