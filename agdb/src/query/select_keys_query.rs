use crate::DbError;
use crate::DbKeyValue;
use crate::Query;
use crate::QueryIds;
use crate::QueryResult;
use crate::SearchQuery;
use crate::StorageData;
use crate::Transaction;
use crate::collections::keys::KeyCache;
use crate::query_builder::search::SearchQueryBuilder;

/// Query to select only property keys of given ids. All
/// of the ids must exist in the database.
///
/// The result will be number of elements returned and the list
/// of elements with all property keys, each with the value
/// `DbValue::None`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize, Clone, Debug, PartialEq)]
pub struct SelectKeysQuery(pub QueryIds);

impl Query for SelectKeysQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        let db_ids = self.0.db_ids(db)?;

        result.elements.reserve(db_ids.len());
        result.result = db_ids.len() as u64;

        let mut cache = KeyCache::for_elements(db_ids.len());

        for id in db_ids {
            let keys = db.keys(&mut cache, id)?;
            result
                .elements
                .push(db.element(id, keys.into_iter().map(DbKeyValue::from).collect())?);
        }

        Ok(result)
    }
}

impl Query for &SelectKeysQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl SearchQueryBuilder for SelectKeysQuery {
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
    use crate::DbValue;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn select(ids: impl Into<QueryIds>) -> SelectKeysQuery {
        SelectKeysQuery(ids.into())
    }

    fn nodes() -> SearchQuery {
        QueryBuilder::search().elements().where_().node().query()
    }

    fn keys(result: &QueryResult) -> Vec<Vec<DbValue>> {
        result
            .elements
            .iter()
            .map(|e| e.values.iter().map(|kv| kv.key.clone()).collect())
            .collect()
    }

    mod select_keys_query {
        use super::*;

        #[test]
        fn select_keys_query_should_clone_compare_and_debug_print() {
            derives(select(1), select(2));
            derives(select(nodes()), select(1));
        }

        #[test]
        fn select_keys_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&select(vec![1, 2]));
            agdb_round_trip(&select(nodes()));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn select_keys_query_should_round_trip_through_serde() {
            serde_round_trip(&select(vec![1, 2]));
            serde_round_trip(&select(nodes()));
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_return_keys_with_none_values() {
                    let db = graph();

                    let result = db.exec(select(vec![2, 1, 3])).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(ids(&result), vec![2, 1, 3]);
                    assert_eq!(
                        keys(&result),
                        vec![vec!["k".into(), "l".into()], vec!["k".into()], vec![]]
                    );
                    assert!(
                        result
                            .elements
                            .iter()
                            .flat_map(|e| &e.values)
                            .all(|kv| kv.value == DbValue::None)
                    );
                }

                #[test]
                fn process_by_reference_should_return_keys() {
                    let db = graph();
                    let query = select("a");

                    let result = db.exec(&query).unwrap();

                    assert_eq!(keys(&result), vec![vec!["k".into()]]);
                    assert_eq!(db.exec(query).unwrap(), result);
                }

                #[test]
                fn process_edges_should_return_their_keys() {
                    let db = graph();

                    let result = db.exec(select(vec![-1, -3])).unwrap();

                    assert_eq!(keys(&result), vec![vec!["w".into()], vec![]]);
                    assert_eq!(result.elements[0].from.0, 1);
                    assert_eq!(result.elements[0].to.0, 2);
                }

                #[test]
                fn process_empty_ids_should_return_nothing() {
                    let db = graph();

                    let result = db.exec(select(Vec::<i64>::new())).unwrap();

                    assert_eq!(result, QueryResult::default());
                }

                #[test]
                fn process_should_follow_value_changes() {
                    let db = graph();

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("z", 1).into()]])
                            .ids(3)
                            .query(),
                    )
                    .unwrap();
                    db.exec_mut(QueryBuilder::remove().values("k").ids(1).query())
                        .unwrap();

                    let result = db.exec(select(vec![1, 3])).unwrap();
                    assert_eq!(keys(&result), vec![vec![], vec!["z".into()]]);
                }

                #[test]
                fn process_missing_ids_should_fail() {
                    let db = graph();

                    for query in [
                        select(99),
                        select(0),
                        select(-99),
                        select("missing"),
                        select(vec![1, 99]),
                    ] {
                        let error = db.exec(&query).unwrap_err();

                        assert_eq!(error.ty, DbErrorType::NotFound, "query: {query:?}");
                    }
                }

                #[test]
                fn process_search_should_return_keys_of_found_elements() {
                    let db = graph();

                    let result = db.exec(select(nodes())).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(
                        keys(&result),
                        vec![vec!["k".into()], vec!["k".into(), "l".into()], vec![]]
                    );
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
