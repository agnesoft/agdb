#[macro_use]
mod test_db;

use agdb::DbError;
use agdb::DbErrorType;
use agdb::QueryBuilder;
use agdb::QueryResult;

mod remove_aliases_query {
    use super::*;
    mod query_mut {
        use super::*;
        mod process {
            use super::*;
            #[test]
            fn process_aliases_should_remove_aliases() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias", "alias2"])
                            .query(),
                        2,
                    );
                    db.exec_mut(
                        QueryBuilder::remove().aliases(["alias", "alias2"]).query(),
                        2,
                    );
                });
            }

            #[test]
            fn process_aliases_rolled_back_should_restore_aliases() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["alias", "alias2"])
                            .query(),
                        2,
                    );

                    db.transaction_mut_error(
                        |t| -> Result<QueryResult, DbError> {
                            t.exec_mut(
                                QueryBuilder::remove().aliases(["alias", "alias2"]).query(),
                            )?;
                            t.exec(QueryBuilder::select().ids("alias2").query())
                        },
                        DbError::db(DbErrorType::NotFound, "Alias 'alias2' not found"),
                    );

                    db.exec(QueryBuilder::select().ids("alias2").query(), 1);
                });
            }

            #[test]
            fn process_missing_alias_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::remove().aliases("alias").query(), 0);
                });
            }

            #[test]
            fn process_missing_alias_rolled_back_should_succeed() {
                each_db!(|db| {
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().aliases("alias").query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                });
            }

            #[test]
            fn process_aliases_should_keep_nodes() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert().nodes().aliases(["a", "b"]).query(),
                        2,
                    );

                    db.exec_mut(QueryBuilder::remove().aliases(["a", "b"]).query(), 2);

                    assert!(db.all_aliases().is_empty());
                    db.exec_ids(QueryBuilder::search().elements().query(), &[1, 2]);
                    db.exec_error(
                        QueryBuilder::select().ids("a").query(),
                        "Alias 'a' not found",
                    );
                });
            }

            #[test]
            fn process_mixed_existing_and_missing_aliases_should_count_existing() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert().nodes().aliases(["a", "b"]).query(),
                        2,
                    );

                    db.exec_mut(
                        QueryBuilder::remove()
                            .aliases(["a", "missing", "b", "other"])
                            .query(),
                        2,
                    );
                });
            }

            #[test]
            fn process_same_alias_twice_should_remove_it_once() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("a").query(), 1);

                    db.exec_mut(QueryBuilder::remove().aliases(["a", "a"]).query(), 1);
                });
            }

            #[test]
            fn process_empty_alias_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("a").query(), 1);

                    db.exec_mut(QueryBuilder::remove().aliases(String::new()).query(), 0);

                    assert_eq!(db.all_aliases(), [(1, "a".to_string())]);
                });
            }

            #[test]
            fn process_no_aliases_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::remove().aliases(Vec::<String>::new()).query(),
                        0,
                    );
                });
            }

            #[test]
            fn process_aliases_should_allow_reinserting_them_on_other_nodes() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("a").query(), 1);
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);

                    db.exec_mut(QueryBuilder::remove().aliases("a").query(), 1);
                    db.exec_mut(QueryBuilder::insert().aliases("a").ids(2).query(), 1);

                    assert_eq!(db.all_aliases(), [(2, "a".to_string())]);
                });
            }

            #[test]
            fn process_other_aliases_should_stay_selectable() {
                each_db!(|db| {
                    let aliases: Vec<String> = (0..200).map(|i| format!("alias-{i}")).collect();
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(aliases.clone())
                            .query(),
                        200,
                    );

                    db.exec_mut(
                        QueryBuilder::remove()
                            .aliases(aliases.iter().step_by(2).cloned().collect::<Vec<_>>())
                            .query(),
                        100,
                    );

                    let remaining: Vec<String> =
                        db.all_aliases().into_iter().map(|(_, a)| a).collect();
                    assert_eq!(remaining.len(), 100);
                    assert!(
                        remaining.iter().all(|a| a
                            .trim_start_matches("alias-")
                            .parse::<u32>()
                            .unwrap()
                            % 2
                            == 1)
                    );
                    db.exec_ids(QueryBuilder::select().ids("alias-199").query(), &[200]);
                });
            }

            #[test]
            fn process_aliases_should_stay_removed_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert().nodes().aliases(["a", "b"]).query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::remove().aliases("a").query(), 1);

                    let db = db.reopen();

                    assert_eq!(db.all_aliases(), [(2, "b".to_string())]);
                    db.exec_mut(QueryBuilder::insert().aliases("a").ids(2).query(), 1);
                });
            }
        }
    }
}
