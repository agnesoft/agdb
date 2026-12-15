#[macro_use]
mod test_db;

use agdb::DbElement;
use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::DbValue;
use agdb::QueryBuilder;

mod insert_values_query {
    use super::*;
    mod query_mut {
        use super::*;
        mod process {
            use super::*;
            #[test]
            fn process_ids_rolled_back_should_restore_values() {
                each_db!(|db| {
                    db.exec_mut_ids(QueryBuilder::insert().nodes().count(1).query(), &[1]);
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            assert_eq!(
                                t.exec_mut(
                                    QueryBuilder::insert()
                                        .values([[
                                            ("key", vec![1.1, 2.1]).into(),
                                            (vec!["a".to_string(), "b".to_string()], vec![1, 2])
                                                .into(),
                                            ("numbers", vec![1_u64, 2_u64, 3_u64]).into(),
                                            (1_u64, 10_u64).into(),
                                            ("bytes", vec![0_u8, 1_u8, 2_u8, 3_u8, 4_u8]).into(),
                                            ("really large bytes", vec![1_u8; 32]).into()
                                        ]])
                                        .ids(1)
                                        .query()
                                )?
                                .result,
                                6
                            );
                            assert_eq!(
                                t.exec(QueryBuilder::select().ids(1).query())?.elements,
                                vec![DbElement {
                                    id: DbId(1),
                                    from: DbId::default(),
                                    to: DbId::default(),
                                    values: vec![
                                        ("key", vec![1.1, 2.1]).into(),
                                        (vec!["a".to_string(), "b".to_string()], vec![1, 2]).into(),
                                        ("numbers", vec![1_u64, 2_u64, 3_u64]).into(),
                                        (1_u64, 10_u64).into(),
                                        ("bytes", vec![0_u8, 1_u8, 2_u8, 3_u8, 4_u8]).into(),
                                        ("really large bytes", vec![1_u8; 32]).into()
                                    ],
                                }]
                            );
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![],
                        }],
                    );
                });
            }

            #[test]
            fn process_ids_should_insert_values() {
                each_db!(|db| {
                    db.exec_mut_ids(QueryBuilder::insert().nodes().count(2).query(), &[1, 2]);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("some really long key", 1000).into()], [(10, 1.1).into()]])
                            .ids([1, 2])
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
                                values: vec![("some really long key", 1000).into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![(10, 1.1).into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_ids_mismatched_length_should_fail() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .values([[("key", "value").into()]])
                            .ids([1, 2])
                            .query(),
                        "Ids (2) must match values (1)",
                    )
                });
            }

            #[test]
            fn process_ids_uniform_should_insert_same_values() {
                each_db!(|db| {
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias", "alias2"])
                            .query(),
                        &[1, 2],
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values_uniform([("key", "value").into()])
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
            fn process_search_uniform_should_insert_same_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from([1, 2])
                            .to([2, 3])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values_uniform([("key", "value").into()])
                            .ids(QueryBuilder::search().from(1).query())
                            .query(),
                        5,
                    );
                    db.exec_elements(
                        QueryBuilder::select()
                            .ids(QueryBuilder::search().from(1).query())
                            .query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId(-1),
                                to: DbId::default(),
                                values: vec![("key", "value").into()],
                            },
                            DbElement {
                                id: DbId(-1),
                                from: DbId(1),
                                to: DbId(2),
                                values: vec![("key", "value").into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId(-2),
                                to: DbId(-1),
                                values: vec![("key", "value").into()],
                            },
                            DbElement {
                                id: DbId(-2),
                                from: DbId(2),
                                to: DbId(3),
                                values: vec![("key", "value").into()],
                            },
                            DbElement {
                                id: DbId(3),
                                from: DbId::default(),
                                to: DbId(-2),
                                values: vec![("key", "value").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_search_should_insert_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([
                                [("key1", "value1").into()],
                                [("key2", "value2").into()],
                                [("key3", "value3").into()],
                            ])
                            .ids(QueryBuilder::search().from(1).query())
                            .query(),
                        3,
                    );
                    db.exec_elements(
                        QueryBuilder::select()
                            .ids(QueryBuilder::search().from(1).query())
                            .query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId(-1),
                                to: DbId::default(),
                                values: vec![("key1", "value1").into()],
                            },
                            DbElement {
                                id: DbId(-1),
                                from: DbId(1),
                                to: DbId(3),
                                values: vec![("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(3),
                                from: DbId::default(),
                                to: DbId(-1),
                                values: vec![("key3", "value3").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_search_alt_should_insert_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([
                                [("key1", "value1").into()],
                                [("key2", "value2").into()],
                                [("key3", "value3").into()],
                            ])
                            .search()
                            .from(1)
                            .query(),
                        3,
                    );
                    db.exec_elements(
                        QueryBuilder::select()
                            .ids(QueryBuilder::search().from(1).query())
                            .query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId(-1),
                                to: DbId::default(),
                                values: vec![("key1", "value1").into()],
                            },
                            DbElement {
                                id: DbId(-1),
                                from: DbId(1),
                                to: DbId(3),
                                values: vec![("key2", "value2").into()],
                            },
                            DbElement {
                                id: DbId(3),
                                from: DbId::default(),
                                to: DbId(-1),
                                values: vec![("key3", "value3").into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_search_mismatched_length_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .values([[("key1", "value1").into()], [("key2", "value2").into()]])
                            .ids(QueryBuilder::search().from(1).query())
                            .query(),
                        "Ids (3) must match values (2)",
                    );
                });
            }

            #[test]
            fn process_search_empty_should_fail_and_roll_back_the_transaction() {
                // WHY: compare-and-set relies on one row of values over a
                // search whose condition no longer holds failing the query.
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("id").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("id", 1).into(), ("version", 2).into()]])
                            .query(),
                        1,
                    );

                    let error = db.db.transaction_mut(|t| -> Result<(), DbError> {
                        t.exec_mut(QueryBuilder::insert().nodes().aliases("a").query())?;
                        t.exec_mut(
                            QueryBuilder::insert()
                                .values([[("version", 3).into()]])
                                .search()
                                .index("id")
                                .value(1)
                                .where_()
                                .key("version")
                                .value(1)
                                .query(),
                        )?;
                        Ok(())
                    });

                    assert_eq!(error.unwrap_err().ty, DbErrorType::NotEnoughData);
                    db.exec_error(
                        QueryBuilder::select().ids("a").query(),
                        "Alias 'a' not found",
                    );
                    db.exec_elements(
                        QueryBuilder::select().values("version").ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("version", 2).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_new_element_duplicate_key_should_keep_the_last_value() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().index("key").query(), 0);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("key", 1).into(), ("key", 2).into()]])
                            .ids("alias")
                            .query(),
                        2,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids("alias").query(),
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
            fn process_existing_key_should_overwrite_value() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("key", 10).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values_uniform([("key", 20).into(), ("key2", 30).into()])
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
                            values: vec![("key", 20).into(), ("key2", 30).into()],
                        }],
                    )
                });
            }

            #[test]
            fn process_existing_key_in_transaction_should_overwrite_value() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("key", 10).into()]])
                            .query(),
                        1,
                    );

                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(
                                QueryBuilder::insert()
                                    .values_uniform([("key", 20).into(), ("key2", 30).into()])
                                    .ids(1)
                                    .query(),
                            )?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("key", 10).into()],
                        }],
                    )
                });
            }

            #[test]
            fn process_empty_value_should_overwrite_value() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("v", "").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("v", "a").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                });
            }

            #[test]
            fn process_amend_add_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", 10_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("counter", 5_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", 15_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_i64_negative_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", 10_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("counter", -3_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", 7_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_u64_saturating_should_saturate() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", u64::MAX - 5).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("counter", 10_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", u64::MAX).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_f64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("score", 1.5_f64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("score", 2.5_f64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("score", 4.0_f64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_string_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("name", "hello").into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("name", " world").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("name", "hello world").into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_vec_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("list", vec![1_i64, 2]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("list", vec![3_i64, 4]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("list", vec![1_i64, 2, 3, 4]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_vec_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("list", vec![1_u64, 2]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("list", vec![3_u64]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("list", vec![1_u64, 2, 3]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_vec_f64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("list", vec![1.0_f64]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("list", vec![2.0_f64]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("list", vec![1.0_f64, 2.0]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_vec_string_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("tags", vec!["a".to_string()]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("tags", vec!["b".to_string(), "c".to_string()]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![
                                (
                                    "tags",
                                    vec!["a".to_string(), "b".to_string(), "c".to_string()],
                                )
                                    .into(),
                            ],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_bytes_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("data", vec![1_u8, 2]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("data", vec![3_u8, 4]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("data", vec![1_u8, 2, 3, 4]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_missing_key_inserts_should_insert_new_value() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("counter", 5_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", 5_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_new_empty_alias_should_fail() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .values([[("key", 1).into()]])
                            .ids("")
                            .query(),
                        "Empty alias is not allowed",
                    );
                    db.exec(QueryBuilder::search().elements().query(), 0);
                });
            }

            #[test]
            fn process_amend_add_new_element_creates_should_insert_new_value() {
                each_db!(|db| {
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .amend([[("counter", 5_i64).into()]])
                            .ids(0)
                            .query(),
                        &[1],
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", 5_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_type_mismatch_should_fail() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("key", 10_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .amend([[("key", "string_value").into()]])
                            .ids(1)
                            .query(),
                        "Cannot amend 'i64' with 'string'.",
                    );
                });
            }

            #[test]
            fn process_amend_add_uniform_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", 10_i64).into()], [("counter", 20_i64).into()]])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_uniform([("counter", 5_i64).into()])
                            .ids([1, 2])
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
                                values: vec![("counter", 15_i64).into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("counter", 25_i64).into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_amend_add_with_search_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["node1", "node2"])
                            .values([[("counter", 10_i64).into()], [("counter", 20_i64).into()]])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_uniform([("counter", 100_i64).into()])
                            .ids(QueryBuilder::search().from("node1").query())
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids("node1").query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", 110_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_multiple_times_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", 0_i64).into()]])
                            .query(),
                        1,
                    );
                    for _ in 0..5 {
                        db.exec_mut(
                            QueryBuilder::insert()
                                .amend([[("counter", 2_i64).into()]])
                                .ids(1)
                                .query(),
                            1,
                        );
                    }
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", 10_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", 10_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("counter", 3_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", 7_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_u64_saturating_should_saturate() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", 3_u64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("counter", 10_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", 0_u64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_f64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("score", 10.5_f64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("score", 3.5_f64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("score", 7.0_f64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_string_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("text", "hello world hello").into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("text", "hello").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("text", " world ").into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_vec_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("list", vec![1_i64, 2, 3, 2, 4]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("list", vec![2_i64]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("list", vec![1_i64, 3, 2, 4]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_vec_string_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(
                                "tags",
                                vec!["a".to_string(), "b".to_string(), "c".to_string()],
                            )
                                .into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("tags", vec!["b".to_string()]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("tags", vec!["a".to_string(), "c".to_string()]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_bytes_should_fail() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("data", vec![1_u8, 2, 3]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut_error(
                        QueryBuilder::remove()
                            .amend([[("data", vec![1_u8]).into()]])
                            .ids(1)
                            .query(),
                        "Amend remove is not supported for bytes.",
                    );
                });
            }

            #[test]
            fn process_amend_remove_missing_key_noop_should_do_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("nonexistent", 5_i64).into()]])
                            .ids(1)
                            .query(),
                        0,
                    );
                });
            }

            #[test]
            fn process_amend_remove_new_element_should_fail() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::remove()
                            .amend([[("counter", 5_i64).into()]])
                            .ids(0)
                            .query(),
                        "Cannot amend-remove on a new element.",
                    );
                });
            }

            #[test]
            fn process_amend_remove_type_mismatch_should_fail() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("key", 10_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut_error(
                        QueryBuilder::remove()
                            .amend([[("key", "string_value").into()]])
                            .ids(1)
                            .query(),
                        "Cannot amend 'i64' with 'string'.",
                    );
                });
            }

            #[test]
            fn process_amend_remove_uniform_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", 100_i64).into()], [("counter", 200_i64).into()]])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend_uniform([("counter", 50_i64).into()])
                            .ids([1, 2])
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
                                values: vec![("counter", 50_i64).into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("counter", 150_i64).into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_amend_add_scalar_to_vec_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("list", vec![1_i64, 2]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("list", 3_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("list", vec![1_i64, 2, 3]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_scalar_to_vec_string_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("tags", vec!["a".to_string(), "b".to_string()]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("tags", "c").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![
                                (
                                    "tags",
                                    vec!["a".to_string(), "b".to_string(), "c".to_string()],
                                )
                                    .into(),
                            ],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_scalar_from_vec_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("list", vec![1_i64, 2, 3, 2]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("list", 2_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("list", vec![1_i64, 3, 2]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_scalar_from_vec_string_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(
                                "tags",
                                vec!["a".to_string(), "b".to_string(), "c".to_string()],
                            )
                                .into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("tags", "b").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("tags", vec!["a".to_string(), "c".to_string()]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_f64_with_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("score", 2.5_f64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("score", 3_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("score", 5.5_f64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_f64_with_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("score", 1.25_f64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("score", 2_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("score", 3.25_f64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_f64_with_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("score", 10.5_f64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("score", 3_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("score", 7.5_f64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_f64_with_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("score", 10.5_f64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("score", 4_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("score", 6.5_f64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_or_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1010_u64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or([[("flags", 0b0110_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1110_u64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_or_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1010_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or([[("flags", 0b0110_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1110_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_and_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1111_u64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_and([[("flags", 0b1010_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1010_u64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_and_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1111_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_and([[("flags", 0b1010_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1010_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_xor_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1010_u64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_xor([[("flags", 0b0110_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1100_u64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_xor_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1010_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_xor([[("flags", 0b0110_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1100_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_or_missing_key_inserts_should_insert_new_value() {
                each_db!(|db| {
                    db.exec_mut_ids(QueryBuilder::insert().nodes().count(1).query(), &[1]);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or([[("flags", 0b1010_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1010_u64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_or_non_integer_falls_back_to_add_should_fall_back() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("name", "hello").into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or([[("name", " world").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("name", "hello world").into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_or_uniform_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                [("flags", 0b1000_u64).into()],
                                [("flags", 0b0100_u64).into()],
                            ])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or_uniform([("flags", 0b0011_u64).into()])
                            .ids([1, 2])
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
                                values: vec![("flags", 0b1011_u64).into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("flags", 0b0111_u64).into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_amend_or_i64_with_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1000_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or([[("flags", 0b0011_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1011_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_or_u64_with_i64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1000_u64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or([[("flags", 0b0011_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1011_u64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_or_bytes_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("mask", vec![0xF0_u8, 0x00]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or([[("mask", vec![0x0F_u8, 0xFF]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("mask", vec![0xFF_u8, 0xFF]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_and_bytes_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("mask", vec![0xFF_u8, 0xAB]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_and([[("mask", vec![0x0F_u8, 0xF0]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("mask", vec![0x0F_u8, 0xA0]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_xor_bytes_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("mask", vec![0xFF_u8, 0x00]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_xor([[("mask", vec![0xAA_u8, 0x55]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("mask", vec![0x55_u8, 0x55]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_or_bytes_different_lengths_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("mask", vec![0xF0_u8, 0x0F, 0xAA]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or([[("mask", vec![0x0F_u8]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("mask", vec![0xFF_u8, 0x0F, 0xAA]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_and_bytes_different_lengths_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("mask", vec![0xFF_u8, 0xAB, 0xCD]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_and([[("mask", vec![0x0F_u8]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("mask", vec![0x0F_u8, 0x00, 0x00]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_xor_bytes_different_lengths_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("mask", vec![0xFF_u8, 0xAA]).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_xor([[("mask", vec![0x0F_u8]).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("mask", vec![0xF0_u8, 0xAA]).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_remove_amend_or_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1010_u64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend_or([[("flags", 0b0110_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1110_u64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_remove_amend_and_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1111_u64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend_and([[("flags", 0b1010_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1010_u64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_remove_amend_xor_u64_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("flags", 0b1010_u64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend_xor([[("flags", 0b0110_u64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("flags", 0b1100_u64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_remove_amend_or_missing_key_is_noop_should_do_nothing() {
                each_db!(|db| {
                    db.exec_mut_ids(QueryBuilder::insert().nodes().count(1).query(), &[1]);
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend_or([[("flags", 0b1010_u64).into()]])
                            .ids(1)
                            .query(),
                        0,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![],
                        }],
                    );
                });
            }

            #[test]
            fn process_remove_amend_or_non_integer_falls_back_to_remove_should_fall_back() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("name", "hello world").into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend_or([[("name", " world").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("name", "hello").into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_remove_amend_or_uniform_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                [("flags", 0b1000_u64).into()],
                                [("flags", 0b0100_u64).into()],
                            ])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend_or_uniform([("flags", 0b0011_u64).into()])
                            .ids([1, 2])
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
                                values: vec![("flags", 0b1011_u64).into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("flags", 0b0111_u64).into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_amend_add_vec_db_value_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::I64(1),
                                    DbValue::String("a".to_string()),
                                ]),
                            )
                                .into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::U64(2),
                                    DbValue::String("b".to_string()),
                                ]),
                            )
                                .into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![
                                (
                                    "items",
                                    DbValue::VecDbValue(vec![
                                        DbValue::I64(1),
                                        DbValue::String("a".to_string()),
                                        DbValue::U64(2),
                                        DbValue::String("b".to_string()),
                                    ]),
                                )
                                    .into(),
                            ],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_add_scalar_to_vec_db_value_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(
                                "items",
                                DbValue::VecDbValue(vec![DbValue::I64(1), DbValue::I64(2)]),
                            )
                                .into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("items", DbValue::I64(3)).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![
                                (
                                    "items",
                                    DbValue::VecDbValue(vec![
                                        DbValue::I64(1),
                                        DbValue::I64(2),
                                        DbValue::I64(3),
                                    ]),
                                )
                                    .into(),
                            ],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_vec_db_value_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::I64(1),
                                    DbValue::String("a".to_string()),
                                    DbValue::I64(2),
                                ]),
                            )
                                .into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[(
                                "items",
                                DbValue::VecDbValue(vec![DbValue::I64(1), DbValue::I64(2)]),
                            )
                                .into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![
                                (
                                    "items",
                                    DbValue::VecDbValue(vec![DbValue::String("a".to_string())]),
                                )
                                    .into(),
                            ],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_remove_scalar_from_vec_db_value_should_apply_amend() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::I64(1),
                                    DbValue::String("a".to_string()),
                                    DbValue::I64(2),
                                ]),
                            )
                                .into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend([[("items", DbValue::String("a".to_string())).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![
                                (
                                    "items",
                                    DbValue::VecDbValue(vec![DbValue::I64(1), DbValue::I64(2)]),
                                )
                                    .into(),
                            ],
                        }],
                    );
                });
            }

            #[test]
            fn process_amend_or_vec_db_value_falls_back_to_add_should_fall_back() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([
                                [("items", DbValue::VecDbValue(vec![DbValue::I64(1)])).into()],
                            ])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend_or([[
                                ("items", DbValue::VecDbValue(vec![DbValue::I64(2)])).into()
                            ]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![
                                (
                                    "items",
                                    DbValue::VecDbValue(vec![DbValue::I64(1), DbValue::I64(2)]),
                                )
                                    .into(),
                            ],
                        }],
                    );
                });
            }

            #[test]
            fn process_remove_amend_or_vec_db_value_falls_back_to_remove_should_fall_back() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::I64(1),
                                    DbValue::I64(2),
                                    DbValue::I64(3),
                                ]),
                            )
                                .into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::remove()
                            .amend_or([[
                                ("items", DbValue::VecDbValue(vec![DbValue::I64(2)])).into()
                            ]])
                            .ids(1)
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![
                                (
                                    "items",
                                    DbValue::VecDbValue(vec![DbValue::I64(1), DbValue::I64(3)]),
                                )
                                    .into(),
                            ],
                        }],
                    );
                });
            }

            #[test]
            fn process_insert_select_vec_db_value_roundtrip_should_apply_amend() {
                each_db!(|db| {
                    let items = DbValue::VecDbValue(vec![
                        DbValue::I64(42),
                        DbValue::String("hello".to_string()),
                        DbValue::Bytes(vec![1, 2, 3]),
                        DbValue::U64(99),
                    ]);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("items", items.clone()).into()]])
                            .query(),
                        1,
                    );
                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("items", items).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_missing_id_should_fail() {
                each_db!(|db| {
                    let error = db.exec_mut_db_error(
                        QueryBuilder::insert()
                            .values([[("k", 1).into()]])
                            .ids(5)
                            .query(),
                    );

                    assert_eq!(error.description, "Id '5' not found");
                    assert_eq!(error.ty, DbErrorType::NotFound);
                    assert_eq!(db.count_elements(), 0);
                });
            }

            #[test]
            fn process_new_alias_should_insert_aliased_node() {
                each_db!(|db| {
                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .values([[("k", 1).into()]])
                            .ids("fresh")
                            .query(),
                        &[1],
                    );

                    assert_eq!(db.all_aliases(), [(1, "fresh".to_string())]);
                });
            }

            #[test]
            fn process_zero_id_should_insert_new_node_next_to_existing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    db.exec_mut_ids(
                        QueryBuilder::insert()
                            .values([[("a", 1).into()], [("b", 2).into()]])
                            .ids([1, 0])
                            .query(),
                        &[2],
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids([1, 2]).query(),
                        &[
                            DbElement {
                                id: DbId(1),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("a", 1).into()],
                            },
                            DbElement {
                                id: DbId(2),
                                from: DbId::default(),
                                to: DbId::default(),
                                values: vec![("b", 2).into()],
                            },
                        ],
                    );
                });
            }

            #[test]
            fn process_amend_remove_new_alias_should_fail() {
                each_db!(|db| {
                    let error = db.exec_mut_db_error(
                        QueryBuilder::remove()
                            .amend([[("k", 1).into()]])
                            .ids("fresh")
                            .query(),
                    );

                    assert_eq!(error.ty, DbErrorType::NotAllowed);
                    assert_eq!(db.count_elements(), 0);
                });
            }

            #[test]
            fn process_empty_ids_should_require_matching_empty_values() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .values([[("k", 1).into()]])
                            .ids(Vec::<i64>::new())
                            .query(),
                        "Ids (0) must match values (1)",
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values(Vec::<Vec<agdb::DbKeyValue>>::new())
                            .ids(Vec::<i64>::new())
                            .query(),
                        0,
                    );
                });
            }

            #[test]
            fn process_empty_values_should_keep_existing_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([Vec::<agdb::DbKeyValue>::new()])
                            .ids(1)
                            .query(),
                        0,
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
            fn process_failure_midway_should_not_apply_earlier_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .values_uniform([("k", 1).into()])
                            .ids([1, 9])
                            .query(),
                        "Id '9' not found",
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![],
                        }],
                    );
                });
            }

            #[test]
            fn process_duplicate_keys_should_keep_last_value() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("k", 1).into(), ("k", 2).into()]])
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
                            values: vec![("k", 2).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_value_of_other_type_should_replace_value() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("k", 1).into()]])
                            .query(),
                        1,
                    );

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("k", "text").into()]])
                            .ids(1)
                            .query(),
                        1,
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("k", "text").into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_edge_id_should_insert_values_on_edge() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("w", 0.5_f64).into()]])
                            .ids(-1)
                            .query(),
                        1,
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(-1).query(),
                        &[DbElement {
                            id: DbId(-1),
                            from: DbId(1),
                            to: DbId(2),
                            values: vec![("w", 0.5_f64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_many_keys_should_insert_all_values() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    let values: Vec<agdb::DbKeyValue> = (0..1_000)
                        .map(|i| (format!("key-{i}"), i as i64).into())
                        .collect();

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([values.clone()])
                            .ids(1)
                            .query(),
                        1_000,
                    );

                    let result = db.exec_result(QueryBuilder::select().ids(1).query());
                    assert_eq!(result.elements[0].values.len(), 1_000);
                    assert!(
                        values
                            .iter()
                            .all(|kv| result.elements[0].values.contains(kv))
                    );
                });
            }

            #[test]
            fn process_many_nodes_search_should_insert_values_to_all() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2_000).query(), 2_000);

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values_uniform([("k", 1).into()])
                            .search()
                            .elements()
                            .query(),
                        2_000,
                    );

                    db.exec(
                        QueryBuilder::search()
                            .elements()
                            .where_()
                            .key("k")
                            .value(agdb::Comparison::Equal(1.into()))
                            .query(),
                        2_000,
                    );
                });
            }

            #[test]
            fn process_huge_value_should_round_trip() {
                each_db!(|db| {
                    let huge = "z".repeat(1_000_000);
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("huge", huge.as_str()).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );

                    let result = db.exec_result(QueryBuilder::select().ids(1).query());
                    assert_eq!(
                        result.elements[0].values,
                        vec![("huge", huge.as_str()).into()]
                    );
                });
            }

            #[test]
            fn process_amend_rolled_back_should_restore_value() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", 5_i64).into()]])
                            .query(),
                        1,
                    );
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(
                                QueryBuilder::insert()
                                    .amend([[("counter", 3_i64).into()]])
                                    .ids(1)
                                    .query(),
                            )?;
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
                            values: vec![("counter", 5_i64).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_should_persist_values_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("counter", 5_i64).into()]])
                            .query(),
                        1,
                    );
                    db.exec_mut(
                        QueryBuilder::insert()
                            .amend([[("counter", 3_i64).into()]])
                            .ids(1)
                            .query(),
                        1,
                    );

                    let db = db.reopen();

                    db.exec_elements(
                        QueryBuilder::select().ids(1).query(),
                        &[DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("counter", 8_i64).into()],
                        }],
                    );
                });
            }
        }
    }
}
