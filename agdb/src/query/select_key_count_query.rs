use crate::DbError;
use crate::Query;
use crate::QueryIds;
use crate::QueryResult;
use crate::SearchQuery;
use crate::StorageData;
use crate::Transaction;
use crate::query_builder::search::SearchQueryBuilder;

/// Query to select number of properties (key count) of
/// given ids. All of the ids must exist in the database.
///
/// The result is the sum of all selected key counts.
/// The elements still contain individual
/// key counts in property `String("key_count")` as `u64`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct SelectKeyCountQuery(pub QueryIds);

impl Query for SelectKeyCountQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();
        let mut total_count = 0_u64;

        let db_ids = self.0.db_ids(db)?;

        result.elements.reserve(db_ids.len());

        for id in db_ids {
            let key_count = db.key_count(id)?;
            total_count += key_count;
            result
                .elements
                .push(db.element(id, vec![("key_count", key_count).into()])?);
        }

        result.result = total_count;

        Ok(result)
    }
}

impl Query for &SelectKeyCountQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl SearchQueryBuilder for SelectKeyCountQuery {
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
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn select(ids: impl Into<QueryIds>) -> SelectKeyCountQuery {
        SelectKeyCountQuery(ids.into())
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

    mod select_key_count_query {
        use super::*;

        #[test]
        fn select_key_count_query_should_clone_compare_and_debug_print() {
            derives(select(1), select(2));
            derives(select(nodes()), select(1));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn select_key_count_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&select(vec![1, 2]));
            agdb_round_trip(&select(nodes()));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn select_key_count_query_should_round_trip_through_serde() {
            serde_round_trip(&select(vec![1, 2]));
            serde_round_trip(&select(nodes()));
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_survive_read_faults() {
                    for q in [select(vec![1, 2, -1]), select(nodes())] {
                        assert_exec_survives_read_faults(q);
                    }
                }

                #[test]
                fn process_should_count_keys_per_element_and_in_total() {
                    let db = graph();

                    let result = db.exec(select(vec![1, 2, 3, -1, -3])).unwrap();

                    assert_eq!(counts(&result), vec![1, 2, 0, 1, 0]);
                    assert_eq!(result.result, 4);
                    assert_eq!(ids(&result), vec![1, 2, 3, -1, -3]);
                    assert_eq!(result.elements[0].values[0].key, "key_count".into());
                }

                #[test]
                fn process_by_reference_should_count_keys() {
                    let db = graph();
                    let query = select("b");

                    let result = db.exec(&query).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(db.exec(query).unwrap(), result);
                }

                #[test]
                fn process_should_not_count_the_alias() {
                    let db = graph();

                    let result = db.exec(select("c")).unwrap();

                    assert_eq!(result.result, 0);
                }

                #[test]
                fn process_empty_ids_should_return_nothing() {
                    let db = graph();

                    let result = db.exec(select(Vec::<i64>::new())).unwrap();

                    assert_eq!(result, QueryResult::default());
                }

                #[test]
                fn process_duplicate_ids_should_count_each_occurrence() {
                    let db = graph();

                    let result = db.exec(select(vec![2, 2])).unwrap();

                    assert_eq!(result.result, 4);
                }

                #[test]
                fn process_should_follow_value_changes() {
                    let db = graph();

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("new", 1).into()]])
                            .ids(3)
                            .query(),
                    )
                    .unwrap();
                    db.exec_mut(QueryBuilder::remove().values(["k", "l"]).ids(2).query())
                        .unwrap();

                    let result = db.exec(select(vec![2, 3])).unwrap();
                    assert_eq!(counts(&result), vec![0, 1]);
                }

                #[test]
                fn process_missing_ids_should_fail() {
                    let db = graph();

                    for query in [
                        select(99),
                        select(0),
                        select("missing"),
                        select(vec![1, 99]),
                    ] {
                        let error = db.exec(&query).unwrap_err();

                        assert_eq!(error.ty, DbErrorType::NotFound, "query: {query:?}");
                    }
                }

                #[test]
                fn process_search_should_count_the_found_elements() {
                    let db = graph();

                    let result = db.exec(select(nodes())).unwrap();

                    assert_eq!(counts(&result), vec![1, 2, 0]);
                    assert_eq!(result.result, 3);
                }

                #[test]
                fn process_failing_search_should_fail() {
                    let db = graph();

                    let error = db
                        .exec(select(QueryBuilder::search().from("missing").query()))
                        .unwrap_err();

                    assert_eq!(error.ty, DbErrorType::NotFound);
                }
            }
        }

        mod search_query_builder {
            use super::*;

            mod search_mut {
                use super::*;

                #[test]
                fn search_mut_should_give_access_to_the_search() {
                    let mut query = select(nodes());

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
                    select(1).search_mut();
                }
            }
        }
    }
}
