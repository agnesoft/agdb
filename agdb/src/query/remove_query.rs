use crate::DbError;
use crate::QueryIds;
use crate::QueryMut;
use crate::QueryResult;
use crate::SearchQuery;
use crate::StorageData;
use crate::TransactionMut;
use crate::query_builder::search::SearchQueryBuilder;

/// Query to remove database elements (nodes & edges). It
/// is not an error if any of the `ids` do not already exist.
///
/// All properties associated with a given element are also removed.
///
/// If removing nodes all of its incoming and outgoing edges are
/// also removed along with their properties.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct RemoveQuery(pub QueryIds);

impl QueryMut for RemoveQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        match &self.0 {
            QueryIds::Ids(ids) => {
                for id in ids {
                    if db.remove(id)? {
                        result.result += 1;
                    }
                }
            }
            QueryIds::Search(search_query) => {
                for db_id in search_query.search(&db.read())? {
                    if db.remove_id(db_id)? {
                        result.result += 1;
                    }
                }
            }
        }

        Ok(result)
    }
}

impl QueryMut for &RemoveQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl SearchQueryBuilder for RemoveQuery {
    fn search_mut(&mut self) -> &mut SearchQuery {
        if let QueryIds::Search(search) = &mut self.0 {
            search
        } else {
            panic!("Expected search query");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbErrorType;
    use crate::InsertIndexQuery;
    use crate::QueryBuilder;
    use crate::QueryId;
    use crate::query::test_helpers::*;

    fn remove(ids: impl Into<QueryIds>) -> RemoveQuery {
        RemoveQuery(ids.into())
    }

    fn nodes() -> SearchQuery {
        QueryBuilder::search().elements().where_().node().query()
    }

    fn counts(db: &TestDb) -> (u64, u64) {
        (
            db.exec(QueryBuilder::select().node_count().query())
                .unwrap()
                .result,
            db.exec(QueryBuilder::select().edge_count().query())
                .unwrap()
                .result,
        )
    }

    fn alias_count(db: &TestDb) -> u64 {
        db.exec(QueryBuilder::select().aliases().query())
            .unwrap()
            .result
    }

    mod remove_query {
        use super::*;

        #[test]
        fn remove_query_should_clone_compare_and_debug_print() {
            derives(remove(1), remove(2));
            derives(remove(nodes()), remove(1));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn remove_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&remove(vec![1, -2]));
            agdb_round_trip(&remove(nodes()));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn remove_query_should_round_trip_through_serde() {
            serde_round_trip(&remove(vec![1, 2]));
            serde_round_trip(&remove(nodes()));
        }

        mod query_mut {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_survive_read_faults() {
                    for q in [
                        remove(vec![-1, 2]),
                        remove("c"),
                        remove(nodes()),
                        remove(QueryBuilder::search().elements().where_().edge().query()),
                    ] {
                        assert_exec_mut_survives_read_faults(q);
                    }
                }

                #[test]
                fn process_node_should_remove_it_with_its_edges_values_and_alias() {
                    let db = graph();

                    let result = db.exec_mut(remove(2)).unwrap();

                    assert_eq!(result.result, 1);
                    assert!(result.elements.is_empty());
                    assert_eq!(counts(&db), (2, 1));
                    assert_eq!(alias_count(&db), 2);
                    assert!(db.exec(QueryBuilder::select().ids("b").query()).is_err());
                    assert!(db.exec(QueryBuilder::select().ids(2).query()).is_err());
                    assert!(db.exec(QueryBuilder::select().ids(-1).query()).is_err());
                    assert!(db.exec(QueryBuilder::select().ids(-2).query()).is_err());
                    assert!(db.exec(QueryBuilder::select().ids(-3).query()).is_ok());
                }

                #[test]
                fn process_by_reference_should_remove_elements() {
                    let db = graph();
                    let query = remove("c");

                    let result = db.exec_mut(&query).unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(counts(&db), (2, 1));
                }

                #[test]
                fn process_edge_should_remove_only_the_edge() {
                    let db = graph();

                    let result = db.exec_mut(remove(-1)).unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(counts(&db), (3, 2));
                    assert_eq!(alias_count(&db), 3);
                    assert_eq!(
                        db.exec(QueryBuilder::select().edge_count().ids("a").query())
                            .unwrap()
                            .result,
                        1
                    );
                }

                #[test]
                fn process_alias_should_remove_the_aliased_node() {
                    let db = graph();

                    db.exec_mut(remove("a")).unwrap();

                    assert_eq!(counts(&db), (2, 1));
                    assert!(db.exec(QueryBuilder::select().ids("a").query()).is_err());
                }

                #[test]
                fn process_missing_elements_should_be_skipped_and_not_counted() {
                    let db = graph();
                    let before = snapshot(&db);

                    let result = db.exec_mut(remove(vec![99, 0, -99])).unwrap();
                    let alias = db.exec_mut(remove("missing")).unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(alias.result, 0);
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_empty_should_remove_nothing() {
                    let db = graph();
                    let before = snapshot(&db);

                    let result = db.exec_mut(remove(Vec::<i64>::new())).unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_mixed_ids_should_count_only_removed() {
                    let db = graph();

                    let result = db.exec_mut(remove(vec![1, 99, -2, 3])).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(counts(&db), (1, 0));
                }

                #[test]
                fn process_duplicate_ids_should_remove_once() {
                    let db = graph();

                    let result = db
                        .exec_mut(remove(vec![
                            QueryId::from(1),
                            QueryId::from(1),
                            QueryId::from("a"),
                        ]))
                        .unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(counts(&db), (2, 1));
                }

                #[test]
                fn process_edge_whose_node_was_removed_in_the_same_query_should_be_skipped() {
                    let db = graph();

                    let result = db.exec_mut(remove(vec![1, -1])).unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(counts(&db), (2, 1));
                }

                #[test]
                fn process_all_should_leave_an_empty_database() {
                    let db = graph();

                    let result = db.exec_mut(remove(vec![1, 2, 3])).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(counts(&db), (0, 0));
                    assert_eq!(alias_count(&db), 0);
                }

                #[test]
                fn process_should_reuse_freed_ids() {
                    let db = graph();
                    db.exec_mut(remove(vec![2, 3])).unwrap();

                    let inserted = db
                        .exec_mut(QueryBuilder::insert().nodes().count(2).query())
                        .unwrap();

                    assert_eq!(counts(&db), (3, 0));
                    assert!(ids(&inserted).iter().all(|id| *id > 0));
                }

                #[test]
                fn process_should_update_indexes() {
                    let db = graph();
                    db.exec_mut(InsertIndexQuery("k".into())).unwrap();

                    db.exec_mut(remove(2)).unwrap();

                    let indexes = db.exec(QueryBuilder::select().indexes().query()).unwrap();
                    assert_eq!(indexes.elements[0].values[0].value, 1_u64.into());
                    let found = db
                        .exec(QueryBuilder::search().index("k").value(2).query())
                        .unwrap();
                    assert!(found.elements.is_empty());
                }

                #[test]
                fn process_search_should_remove_the_found_elements() {
                    let db = graph();

                    let result = db.exec_mut(remove(nodes())).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(counts(&db), (0, 0));
                }

                #[test]
                fn process_search_of_edges_should_remove_only_edges() {
                    let db = graph();
                    let edges = QueryBuilder::search().elements().where_().edge().query();

                    let result = db.exec_mut(remove(edges)).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(counts(&db), (3, 0));
                }

                #[test]
                fn process_search_of_everything_should_count_only_the_nodes_and_remove_all() {
                    let db = graph();

                    let result = db
                        .exec_mut(remove(QueryBuilder::search().elements().query()))
                        .unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(counts(&db), (0, 0));
                }

                #[test]
                fn process_failing_search_should_fail_without_removing() {
                    let db = graph();

                    assert_fails_cleanly(
                        &db,
                        remove(QueryBuilder::search().from("missing").query()),
                        DbErrorType::NotFound,
                    );
                }

                #[test]
                fn process_should_roll_back() {
                    let db = graph();
                    db.exec_mut(InsertIndexQuery("k".into())).unwrap();

                    assert_rolls_back(&db, remove(1));
                    assert_rolls_back(&db, remove(vec![-1, -2, -3]));
                    assert_rolls_back(&db, remove(QueryBuilder::search().elements().query()));
                }
            }
        }

        mod search_query_builder {
            use super::*;

            mod search_mut {
                use super::*;

                #[test]
                fn search_mut_should_give_access_to_the_search() {
                    let mut query = remove(nodes());

                    query.search_mut().limit = 3;

                    assert_eq!(
                        query.0,
                        QueryIds::Search(SearchQuery {
                            limit: 3,
                            ..nodes()
                        })
                    );
                }

                #[test]
                #[should_panic(expected = "Expected search query")]
                fn search_mut_without_search_should_panic() {
                    remove(1).search_mut();
                }
            }
        }
    }
}
