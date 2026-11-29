#[macro_use]
mod test_db;

use agdb::DbElement;
use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::QueryBuilder;
use agdb::QueryId;

mod remove_query {
    use super::*;
    mod query_mut {
        use super::*;
        mod process {
            use super::*;
            #[test]
            fn process_edges_rolled_back_should_restore_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("alias1").query(), 1);
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(
                        QueryBuilder::insert().edges().from("alias1").to(2).query(),
                        1,
                    );
                    db.transaction_mut_error(
                        |t| {
                            t.exec_mut(QueryBuilder::remove().ids(-1).query())?;
                            t.exec(QueryBuilder::select().ids(-1).query())
                        },
                        DbError::db(DbErrorType::NotFound, "Id '-1' not found"),
                    );
                    db.exec(QueryBuilder::select().ids(-1).query(), 1);
                });
            }

            #[test]
            fn process_edges_should_remove_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().aliases("alias1").query(), 1);
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from([QueryId::from("alias1"), 2.into()])
                            .to([QueryId::from(2), "alias1".into()])
                            .query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::remove().ids([-1, -2]).query(), 2);
                });
            }

            #[test]
            fn process_missing_edges_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::remove().ids(-3).query(), 0);
                });
            }

            #[test]
            fn process_missing_edges_rolled_back_should_succeed() {
                each_db!(|db| {
                    db.transaction_mut_error(
                        |transaction| -> Result<(), DbError> {
                            let query = QueryBuilder::remove().ids(-3).query();
                            transaction.exec_mut(&query).unwrap();
                            Err(DbError::db(DbErrorType::NotAllowed, "error"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "error"),
                    );
                });
            }

            #[test]
            fn process_edges_search_should_remove_found_edges() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut_ids(QueryBuilder::insert().edges().from(1).to(2).query(), &[-1]);

                    db.exec_mut(
                        QueryBuilder::remove()
                            .ids(QueryBuilder::search().from(1).query())
                            .query(),
                        2,
                    );
                    db.exec_error(QueryBuilder::select().ids(-1).query(), "Id '-1' not found");
                });
            }

            #[test]
            fn process_min_id_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::remove().ids(i64::MIN).query(), 0);
                });
            }

            #[test]
            fn process_same_edge_twice_should_remove_it_once() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);

                    db.exec_mut(QueryBuilder::remove().ids([-1, -1]).query(), 1);

                    assert_eq!(db.count_elements(), 2);
                });
            }

            #[test]
            fn process_edge_should_keep_nodes_and_their_values() {
                each_db!(|db| {
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["a", "b"])
                            .values_uniform([("k", 1).into()])
                            .query(),
                        2,
                    );
                    db.exec_mut(QueryBuilder::insert().edges().from("a").to("b").query(), 1);

                    db.exec_mut(QueryBuilder::remove().ids(-1).query(), 1);

                    db.exec(QueryBuilder::select().ids(["a", "b"]).query(), 2);
                    assert_eq!(db.all_aliases().len(), 2);
                    db.exec_error(QueryBuilder::select().ids(-1).query(), "Id '-1' not found");
                });
            }

            #[test]
            fn process_edge_should_decrement_edge_counts() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from([1, 1, 2])
                            .to([2, 2, 1])
                            .query(),
                        3,
                    );

                    db.exec_mut(QueryBuilder::remove().ids([-1, -3]).query(), 2);

                    let counts: Vec<agdb::DbValue> = db
                        .exec_result(QueryBuilder::select().edge_count().ids([1, 2]).query())
                        .elements
                        .into_iter()
                        .map(|e| e.values[0].value.clone())
                        .collect();

                    assert_eq!(counts, [agdb::DbValue::from(1_u64), 1_u64.into()]);
                });
            }

            #[test]
            fn process_self_loop_should_remove_edge_once() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(1).query(), 1);

                    db.exec_mut(QueryBuilder::remove().ids(-1).query(), 1);

                    assert_eq!(db.count_elements(), 1);
                    db.exec_mut_ids(QueryBuilder::insert().edges().from(1).to(1).query(), &[-1]);
                });
            }

            #[test]
            fn process_edges_search_empty_should_remove_nothing() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);

                    db.exec_mut(
                        QueryBuilder::remove()
                            .ids(QueryBuilder::search().from(1).where_().edge().query())
                            .query(),
                        0,
                    );

                    assert_eq!(db.count_elements(), 2);
                });
            }

            #[test]
            fn process_many_edges_should_remove_all_and_reuse_ids() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    let from: Vec<i64> = vec![1; 3_000];
                    let to: Vec<i64> = vec![2; 3_000];
                    db.exec_mut(
                        QueryBuilder::insert().edges().from(from).to(to).query(),
                        3_000,
                    );
                    let ids: Vec<i64> = (1..=3_000).map(|i| -i).collect();

                    db.exec_mut(QueryBuilder::remove().ids(ids).query(), 3_000);

                    assert_eq!(db.count_elements(), 2);
                    db.exec_mut_ids(
                        QueryBuilder::insert().edges().from(1).to(2).query(),
                        &[-3_000],
                    );
                });
            }

            #[test]
            fn process_edge_rolled_back_should_restore_values_and_endpoints() {
                each_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(1)
                            .to(2)
                            .values([[("w", 3).into()]])
                            .query(),
                        1,
                    );
                    db.transaction_mut_error(
                        |t| -> Result<(), DbError> {
                            t.exec_mut(QueryBuilder::remove().ids(-1).query())?;
                            Err(DbError::db(DbErrorType::NotAllowed, "abort"))
                        },
                        DbError::db(DbErrorType::NotAllowed, "abort"),
                    );

                    db.exec_elements(
                        QueryBuilder::select().ids(-1).query(),
                        &[DbElement {
                            id: DbId(-1),
                            from: DbId(1),
                            to: DbId(2),
                            values: vec![("w", 3).into()],
                        }],
                    );
                });
            }

            #[test]
            fn process_edges_should_stay_removed_after_reopen() {
                each_persistent_db!(|db| {
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                    db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
                    db.exec_mut(QueryBuilder::remove().ids(-1).query(), 1);

                    let db = db.reopen();

                    assert_eq!(db.count_elements(), 2);
                    db.exec_mut_ids(QueryBuilder::insert().edges().from(1).to(2).query(), &[-1]);
                });
            }
        }
    }
}
