use crate::DbError;
use crate::Query;
use crate::QueryIds;
use crate::QueryResult;
use crate::SearchQuery;
use crate::StorageData;
use crate::Transaction;
use crate::query_builder::search::SearchQueryBuilder;

/// Query to select number of edges of given node ids.
/// All of the ids must exist in the database.
///
/// The result is the sum of all selected edge counts.
/// The elements still contain individual
/// edge counts in property `String("edge_count")` as `u64`.
/// If any of the element ids are edges their count will be 0.
///
/// NOTE: Self-referential edges are counted twice (once as
/// outgoing and once as incoming). Therefore the edge count
/// might be greater than number of unique db elements.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct SelectEdgeCountQuery {
    /// Ids of the nodes to select edge count for.
    pub ids: QueryIds,

    /// If set to `true` the query will count outgoing edges
    /// from the nodes.
    pub from: bool,

    /// If set to `true` the query will count incoming edges
    /// to the nodes.
    pub to: bool,
}

impl Query for SelectEdgeCountQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();
        let mut total_count = 0_u64;

        let db_ids = self.ids.db_ids(db)?;

        result.elements.reserve(db_ids.len());

        for id in db_ids {
            let edge_count = db.edge_count(id, self.from, self.to)?;
            total_count += edge_count;
            result
                .elements
                .push(db.element(id, vec![("edge_count", edge_count).into()])?);
        }

        result.result = total_count;

        Ok(result)
    }
}

impl Query for &SelectEdgeCountQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl SearchQueryBuilder for SelectEdgeCountQuery {
    fn search_mut(&mut self) -> &mut SearchQuery {
        if let QueryIds::Search(search) = &mut self.ids {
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
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn select(ids: impl Into<QueryIds>, from: bool, to: bool) -> SelectEdgeCountQuery {
        SelectEdgeCountQuery {
            ids: ids.into(),
            from,
            to,
        }
    }

    fn nodes() -> SearchQuery {
        QueryBuilder::search().elements().where_().node().query()
    }

    fn counts(result: &QueryResult) -> Vec<u64> {
        result
            .elements
            .iter()
            .map(|e| e.values[0].value.to_u64().unwrap())
            .collect()
    }

    fn with_loop() -> TestDb {
        let db = graph();
        db.exec_mut(QueryBuilder::insert().edges().from("a").to("a").query())
            .unwrap();
        db
    }

    mod select_edge_count_query {
        use super::*;

        #[test]
        fn select_edge_count_query_should_clone_compare_and_debug_print() {
            derives(select(1, true, false), select(1, false, true));
            derives(select(1, true, true), select(2, true, true));
            derives(select(nodes(), true, true), select(1, true, true));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn select_edge_count_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&select(vec![1, 2], true, false));
            agdb_round_trip(&select(nodes(), false, true));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn select_edge_count_query_should_round_trip_through_serde() {
            serde_round_trip(&select(vec![1, 2], true, false));
            serde_round_trip(&select(nodes(), false, true));
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_from_should_count_outgoing_edges() {
                    let db = graph();

                    let result = db.exec(select(vec![1, 2, 3], true, false)).unwrap();

                    assert_eq!(counts(&result), vec![2, 1, 0]);
                    assert_eq!(result.result, 3);
                    assert_eq!(result.elements[0].values[0].key, "edge_count".into());
                }

                #[test]
                fn process_to_should_count_incoming_edges() {
                    let db = graph();

                    let result = db.exec(select(vec![1, 2, 3], false, true)).unwrap();

                    assert_eq!(counts(&result), vec![0, 1, 2]);
                    assert_eq!(result.result, 3);
                }

                #[test]
                fn process_both_should_count_all_edges() {
                    let db = graph();

                    let result = db.exec(select(vec![1, 2, 3], true, true)).unwrap();

                    assert_eq!(counts(&result), vec![2, 2, 2]);
                    assert_eq!(result.result, 6);
                }

                #[test]
                fn process_neither_should_count_nothing() {
                    let db = graph();

                    let result = db.exec(select(vec![1, 2, 3], false, false)).unwrap();

                    assert_eq!(counts(&result), vec![0, 0, 0]);
                    assert_eq!(result.result, 0);
                    assert_eq!(result.elements.len(), 3);
                }

                #[test]
                fn process_self_loop_should_count_in_both_directions() {
                    let db = with_loop();

                    let from = db.exec(select(1, true, false)).unwrap();
                    let to = db.exec(select(1, false, true)).unwrap();
                    let both = db.exec(select(1, true, true)).unwrap();

                    assert_eq!(from.result, 3);
                    assert_eq!(to.result, 1);
                    assert_eq!(both.result, 4);
                }

                #[test]
                fn process_by_reference_should_count_edges() {
                    let db = graph();
                    let query = select("a", true, true);

                    let result = db.exec(&query).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(db.exec(query).unwrap(), result);
                }

                #[test]
                fn process_edges_should_have_no_edge_count() {
                    let db = graph();

                    let result = db.exec(select(-1, true, true)).unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(counts(&result), vec![0]);
                }

                #[test]
                fn process_empty_ids_should_return_nothing() {
                    let db = graph();

                    let result = db.exec(select(Vec::<i64>::new(), true, true)).unwrap();

                    assert_eq!(result, QueryResult::default());
                }

                #[test]
                fn process_duplicate_ids_should_count_each_occurrence() {
                    let db = graph();

                    let result = db.exec(select(vec![1, 1], true, false)).unwrap();

                    assert_eq!(result.result, 4);
                    assert_eq!(counts(&result), vec![2, 2]);
                }

                #[test]
                fn process_missing_ids_should_fail() {
                    let db = graph();

                    for query in [
                        select(99, true, true),
                        select(0, true, true),
                        select("missing", true, true),
                        select(vec![1, 99], true, true),
                    ] {
                        let error = db.exec(&query).unwrap_err();

                        assert_eq!(error.ty, DbErrorType::NotFound, "query: {query:?}");
                    }
                }

                #[test]
                fn process_search_should_count_the_found_elements() {
                    let db = graph();

                    let result = db.exec(select(nodes(), true, false)).unwrap();

                    assert_eq!(ids(&result), vec![1, 2, 3]);
                    assert_eq!(counts(&result), vec![2, 1, 0]);
                    assert_eq!(result.result, 3);
                }

                #[test]
                fn process_failing_search_should_fail() {
                    let db = graph();

                    let error = db
                        .exec(select(
                            QueryBuilder::search().from("missing").query(),
                            true,
                            true,
                        ))
                        .unwrap_err();

                    assert_eq!(error.ty, DbErrorType::NotFound);
                }

                #[test]
                fn process_should_follow_edge_removal() {
                    let db = graph();

                    db.exec_mut(QueryBuilder::remove().ids(-1).query()).unwrap();

                    let result = db.exec(select(vec![1, 2], true, true)).unwrap();
                    assert_eq!(counts(&result), vec![1, 1]);
                }
            }
        }

        mod search_query_builder {
            use super::*;

            mod search_mut {
                use super::*;

                #[test]
                fn search_mut_should_give_access_to_the_search() {
                    let mut query = select(nodes(), true, true);

                    query.search_mut().limit = 3;

                    assert_eq!(
                        query.ids,
                        QueryIds::Search(SearchQuery {
                            limit: 3,
                            ..nodes()
                        })
                    );
                }

                #[test]
                #[should_panic(expected = "Expected search query")]
                fn search_mut_without_search_should_panic() {
                    select(1, true, true).search_mut();
                }
            }
        }
    }
}
