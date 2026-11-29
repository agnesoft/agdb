#[macro_use]
mod test_db;

use agdb::DbError;
use agdb::DbErrorCategory;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::QueryBuilder;
use agdb::QueryId;

fn alias(id: i64, alias: &str) -> (i64, String) {
    (id, alias.to_string())
}

mod insert_aliases_query {
    use super::*;

    mod query_mut {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_ids_should_alias_existing_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .aliases([String::from("alias"), String::from("alias2")])
                            .ids([1, 2])
                            .query(),
                        2,
                    );

                    assert_eq!(db.all_aliases(), [alias(1, "alias"), alias(2, "alias2")]);
                });
            }

            #[test]
            fn process_alias_ids_should_move_aliases() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("alias").query(), 1);
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .aliases(["alias1", "alias2"])
                            .ids([QueryId::from("alias"), 2.into()])
                            .query(),
                        2,
                    );

                    assert_eq!(db.all_aliases(), [alias(1, "alias1"), alias(2, "alias2")]);
                    db.exec_error(
                        QueryBuilder::select().ids("alias").query(),
                        "Alias 'alias' not found",
                    );
                });
            }

            #[test]
            fn process_search_should_alias_found_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .aliases(["a", "b", "c"])
                            .ids(QueryBuilder::search().elements().query())
                            .query(),
                        3,
                    );

                    assert_eq!(
                        db.all_aliases(),
                        [alias(1, "a"), alias(2, "b"), alias(3, "c")]
                    );
                });
            }

            #[test]
            fn process_search_mismatched_length_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);

                    let error = db.exec_mut_db_error(
                        QueryBuilder::insert()
                            .aliases(["a", "b"])
                            .ids(QueryBuilder::search().elements().query())
                            .query(),
                    );

                    assert_eq!(
                        error.description,
                        "Search results (3) must match aliases (2)"
                    );
                    assert_eq!(error.ty, DbErrorType::NotEnoughData);
                    assert_eq!(error.category, DbErrorCategory::Query);
                    assert!(db.all_aliases().is_empty());
                });
            }

            #[test]
            fn process_moved_alias_rolled_back_should_restore_alias() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("alias").query(), 1);
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(
                                QueryBuilder::insert()
                                    .aliases(["alias1", "alias2"])
                                    .ids([QueryId::from("alias"), 2.into()])
                                    .query(),
                            )?;
                            // WHY: the alias was moved inside the transaction so this fails.
                            t.exec(QueryBuilder::select().ids("alias").query())?;
                            Ok(())
                        },
                        DbError::db(DbErrorType::NotFound, "Alias 'alias' not found"),
                    );

                    assert_eq!(db.all_aliases(), [alias(1, "alias")]);
                });
            }

            #[test]
            fn process_taken_alias_rolled_back_should_restore_owner() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert().nodes().aliases(["a", "b"]).query(),
                        2,
                    );
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::insert().aliases("a").ids(2).query())?;
                            t.exec(QueryBuilder::select().ids("missing").query())?;
                            Ok(())
                        },
                        DbError::db(DbErrorType::NotFound, "Alias 'missing' not found"),
                    );

                    db.exec_ids(QueryBuilder::select().ids(["a", "b"]).query(), &[1, 2]);
                    assert_eq!(db.all_aliases(), [alias(1, "a"), alias(2, "b")]);
                });
            }

            #[test]
            fn process_taken_alias_should_move_alias_to_new_owner() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert().nodes().aliases(["a", "b"]).query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::insert().aliases("a").ids(2).query(), 1);

                    assert_eq!(db.all_aliases(), [alias(2, "a")]);
                    db.exec_ids(QueryBuilder::select().ids("a").query(), &[2]);
                });
            }

            #[test]
            fn process_new_alias_should_replace_previous_alias() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("old").query(), 1);
                    db.exec_mut(QueryBuilder::insert().aliases("new").ids(1).query(), 1);

                    assert_eq!(db.all_aliases(), [alias(1, "new")]);
                    db.exec_error(
                        QueryBuilder::select().ids("old").query(),
                        "Alias 'old' not found",
                    );
                });
            }

            #[test]
            fn process_edge_id_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);

                    let error = db
                        .exec_mut_db_error(QueryBuilder::insert().aliases("edge").ids(-1).query());

                    assert_eq!(
                        error.description,
                        "Edges cannot have aliases: 'edge' on '-1'"
                    );
                    assert_eq!(error.ty, DbErrorType::NotAllowed);
                    assert_eq!(error.category, DbErrorCategory::Query);
                    db.exec_error(
                        QueryBuilder::select().ids("edge").query(),
                        "Alias 'edge' not found",
                    );
                });
            }

            #[test]
            fn process_same_alias_should_keep_alias() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("a").query(), 1);
                    db.exec_mut(QueryBuilder::insert().aliases("a").ids(1).query(), 1);

                    db.exec_ids(QueryBuilder::select().ids("a").query(), &[1]);
                    assert_eq!(db.all_aliases(), [alias(1, "a")]);
                });
            }

            #[test]
            fn process_empty_alias_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    let error = db.exec_mut_db_error(
                        QueryBuilder::insert().aliases(String::new()).ids(1).query(),
                    );

                    assert_eq!(error.description, "Empty alias is not allowed");
                    assert_eq!(error.ty, DbErrorType::NotAllowed);
                    assert!(db.all_aliases().is_empty());
                });
            }

            #[test]
            fn process_ids_mismatched_length_should_fail() {
                each_db!(|db| {
                    let error = db.exec_mut_db_error(
                        QueryBuilder::insert()
                            .aliases(String::new())
                            .ids([1, 2])
                            .query(),
                    );

                    assert_eq!(error.description, "Ids (2) must match aliases (1)");
                    assert_eq!(error.ty, DbErrorType::NotEnoughData);
                });
            }

            #[test]
            fn process_more_aliases_than_ids_should_fail() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut_error(
                        QueryBuilder::insert().aliases(["a", "b"]).ids(1).query(),
                        "Ids (1) must match aliases (2)",
                    );
                    assert!(db.all_aliases().is_empty());
                });
            }

            #[test]
            fn process_missing_id_should_fail() {
                each_db!(|db| {
                    let error =
                        db.exec_mut_db_error(QueryBuilder::insert().aliases("a").ids(1).query());

                    assert_eq!(error.description, "Id '1' not found");
                    assert_eq!(error.ty, DbErrorType::NotFound);
                });
            }

            #[test]
            fn process_missing_alias_id_should_fail() {
                each_db!(|db| {
                    db.exec_mut_error(
                        QueryBuilder::insert().aliases("a").ids("missing").query(),
                        "Alias 'missing' not found",
                    );
                });
            }

            #[test]
            fn process_missing_id_midway_should_not_alias_earlier_ids() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);

                    db.exec_mut_error(
                        QueryBuilder::insert()
                            .aliases(["a", "b"])
                            .ids([1, 9])
                            .query(),
                        "Id '9' not found",
                    );

                    assert!(db.all_aliases().is_empty());
                });
            }

            #[test]
            fn process_no_ids_should_insert_nothing() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .aliases(Vec::<String>::new())
                            .ids(Vec::<DbId>::new())
                            .query(),
                        0,
                    );
                });
            }

            #[test]
            fn process_unicode_and_long_alias_should_round_trip() {
                each_db!(|db| {
                    let long = "x".repeat(10_000);
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .aliases([long.as_str(), "čeština-日本語-🦀", " "])
                            .ids([1, 2, 3])
                            .query(),
                        3,
                    );

                    assert_eq!(
                        db.all_aliases(),
                        [
                            alias(1, &long),
                            alias(2, "čeština-日本語-🦀"),
                            alias(3, " ")
                        ]
                    );
                    db.exec_ids(QueryBuilder::select().ids(long).query(), &[1]);
                });
            }

            #[test]
            fn process_after_alias_churn_should_keep_stable_aliases() {
                each_db!(|db| {
                    let stable: Vec<String> = (0..40).map(|i| format!("stable-{i}")).collect();
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(stable.clone())
                            .query(),
                        40,
                    );

                    for i in 0..100 {
                        let alias = format!("session-{i}");
                        db.exec_mut(
                            QueryBuilder::insert()
                                .nodes()
                                .aliases(alias.clone())
                                .query(),
                            1,
                        );
                        db.exec_mut(QueryBuilder::remove().ids(alias).query(), 1);
                    }

                    let aliases: Vec<String> = db
                        .all_aliases()
                        .into_iter()
                        .map(|(_, alias)| alias)
                        .collect();
                    assert_eq!(aliases, stable);
                });
            }

            #[test]
            fn process_should_persist_aliases_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert().nodes().aliases(["a", "b"]).query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::insert().aliases("c").ids("a").query(), 1);

                    let db = db.reopen();

                    assert_eq!(db.all_aliases(), [alias(1, "c"), alias(2, "b")]);
                    db.exec_ids(QueryBuilder::select().ids("c").query(), &[1]);
                });
            }

            #[test]
            fn process_rolled_back_should_not_persist_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("a").query(), 1);
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::insert().aliases("b").ids("a").query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "abort"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "abort"),
                    );

                    let db = db.reopen();

                    assert_eq!(db.all_aliases(), [alias(1, "a")]);
                });
            }
        }
    }
}
