use crate::DbError;
use crate::DbErrorType;
use crate::DbValue;
use crate::Query;
use crate::QueryIds;
use crate::QueryResult;
use crate::SearchQuery;
use crate::StorageData;
use crate::Transaction;
use crate::collections::keys::KeyCache;
use crate::query_builder::search::SearchQueryBuilder;

/// Query to select elements with only certain properties of
/// given ids. All ids must exist in the database and all
/// of them must have the requested properties.
///
/// The result will be number of elements and the
/// list of elements with the requested properties.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize, Clone, Debug, PartialEq)]
pub struct SelectValuesQuery {
    pub keys: Vec<DbValue>,
    pub ids: QueryIds,
}

impl Query for SelectValuesQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        let is_search = matches!(self.ids, QueryIds::Search(_));
        let db_ids = self.ids.db_ids(db)?;

        result.elements.reserve(db_ids.len());
        result.result = db_ids.len() as u64;
        let key_ids = db.key_ids(&self.keys)?;
        let mut cache = KeyCache::for_elements(db_ids.len());

        for id in db_ids {
            let values = if self.keys.is_empty() {
                db.values(&mut cache, id)?
            } else {
                db.values_by_keys(id, &key_ids)?
            };

            if !is_search && values.len() != self.keys.len() {
                for key in &self.keys {
                    if !values.iter().any(|x| x.key == *key) {
                        return Err(DbError::query(
                            DbErrorType::NotFound,
                            format!("Key '{}' for id '{}' not found", key, id.0),
                        ));
                    }
                }
            }

            result.elements.push(db.element(id, values)?);
        }

        Ok(result)
    }
}

impl Query for &SelectValuesQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl SearchQueryBuilder for SelectValuesQuery {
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
    use crate::DbKeyValue;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn select(keys: &[&str], ids: impl Into<QueryIds>) -> SelectValuesQuery {
        SelectValuesQuery {
            keys: keys.iter().map(|k| (*k).into()).collect(),
            ids: ids.into(),
        }
    }

    fn nodes() -> SearchQuery {
        QueryBuilder::search().elements().where_().node().query()
    }

    fn kv(key: &str, value: impl Into<DbValue>) -> DbKeyValue {
        DbKeyValue {
            key: key.into(),
            value: value.into(),
        }
    }

    fn values(result: &QueryResult) -> Vec<Vec<DbKeyValue>> {
        result.elements.iter().map(|e| e.values.clone()).collect()
    }

    mod select_values_query {
        use super::*;

        #[test]
        fn select_values_query_should_clone_compare_and_debug_print() {
            derives(select(&["k"], 1), select(&["l"], 1));
            derives(select(&["k"], 1), select(&["k"], 2));
            derives(select(&["k"], nodes()), select(&["k"], 1));
        }

        #[test]
        fn select_values_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&select(&["k", "l"], vec![1, 2]));
            agdb_round_trip(&select(&[], nodes()));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn select_values_query_should_round_trip_through_serde() {
            serde_round_trip(&select(&["k"], 1));
            serde_round_trip(&select(&[], nodes()));
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_long_keys_should_survive_read_faults() {
                    let db = graph();
                    let key = "a_key_too_long_to_be_kept_inline";
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[(key, 1).into()]])
                            .ids(3)
                            .query(),
                    )
                    .unwrap();
                    let query = select(&[key], 3);
                    let expected = db.exec(query.clone()).unwrap();

                    assert_survives_read_faults(&db, &expected, |db| db.exec(query.clone()));
                }

                #[test]
                fn process_should_survive_read_faults() {
                    for q in [
                        select(&["k"], vec![1, 2]),
                        select(&[], nodes()),
                        select(&["l"], nodes()),
                    ] {
                        assert_exec_survives_read_faults(q);
                    }
                }

                #[test]
                fn process_keys_should_return_those_values_in_key_order() {
                    let db = graph();

                    let result = db.exec(select(&["l", "k"], 2)).unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(values(&result), vec![vec![kv("l", "x"), kv("k", 2)]]);
                }

                #[test]
                fn process_by_reference_should_return_values() {
                    let db = graph();
                    let query = select(&["k"], "a");

                    let result = db.exec(&query).unwrap();

                    assert_eq!(values(&result), vec![vec![kv("k", 1)]]);
                    assert_eq!(db.exec(query).unwrap(), result);
                }

                #[test]
                fn process_no_keys_should_return_all_values() {
                    let db = graph();

                    let result = db.exec(select(&[], vec![1, 2, 3])).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(
                        values(&result),
                        vec![vec![kv("k", 1)], vec![kv("k", 2), kv("l", "x")], vec![]]
                    );
                }

                #[test]
                fn process_edges_should_return_their_values_and_endpoints() {
                    let db = graph();

                    let result = db.exec(select(&["w"], vec![-1, -2])).unwrap();

                    assert_eq!(values(&result), vec![vec![kv("w", 1)], vec![kv("w", 2)]]);
                    assert_eq!((result.elements[1].from.0, result.elements[1].to.0), (2, 3));
                }

                #[test]
                fn process_empty_ids_should_return_nothing() {
                    let db = graph();

                    let result = db.exec(select(&["k"], Vec::<i64>::new())).unwrap();

                    assert_eq!(result, QueryResult::default());
                }

                #[test]
                fn process_duplicate_ids_should_repeat_elements() {
                    let db = graph();

                    let result = db.exec(select(&["k"], vec![1, 1])).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(values(&result), vec![vec![kv("k", 1)], vec![kv("k", 1)]]);
                }

                #[test]
                fn process_missing_key_of_ids_should_fail() {
                    let db = graph();

                    let error = db.exec(select(&["k", "l"], vec![2, 1])).unwrap_err();

                    assert_eq!(error.ty, DbErrorType::NotFound);
                    assert_eq!(error.description, "Key 'l' for id '1' not found");
                }

                #[test]
                fn process_unknown_key_should_fail() {
                    let db = graph();

                    let error = db.exec(select(&["unknown"], 1)).unwrap_err();

                    assert_eq!(error.ty, DbErrorType::NotFound);
                    assert_eq!(error.description, "Key 'unknown' for id '1' not found");
                }

                #[test]
                fn process_missing_ids_should_fail() {
                    let db = graph();

                    for query in [
                        select(&["k"], 99),
                        select(&["k"], 0),
                        select(&["k"], "missing"),
                        select(&["k"], vec![1, 99]),
                    ] {
                        let error = db.exec(&query).unwrap_err();

                        assert_eq!(error.ty, DbErrorType::NotFound, "query: {query:?}");
                    }
                }

                #[test]
                fn process_search_should_skip_missing_keys_instead_of_failing() {
                    let db = graph();

                    let result = db.exec(select(&["l"], nodes())).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(values(&result), vec![vec![], vec![kv("l", "x")], vec![]]);
                }

                #[test]
                fn process_search_with_no_keys_should_return_all_values() {
                    let db = graph();

                    let result = db
                        .exec(select(&[], QueryBuilder::search().elements().query()))
                        .unwrap();

                    assert_eq!(result.result, 6);
                    assert_eq!(result.elements[3].values, vec![kv("w", 1)]);
                }

                #[test]
                fn process_failing_search_should_fail() {
                    let db = graph();

                    let error = db
                        .exec(select(
                            &["k"],
                            QueryBuilder::search().from("missing").query(),
                        ))
                        .unwrap_err();

                    assert_eq!(error.ty, DbErrorType::NotFound);
                }

                #[test]
                fn process_should_follow_value_changes() {
                    let db = graph();

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("k", "new").into()]])
                            .ids(1)
                            .query(),
                    )
                    .unwrap();

                    let result = db.exec(select(&["k"], 1)).unwrap();
                    assert_eq!(values(&result), vec![vec![kv("k", "new")]]);
                }
            }
        }

        mod search_query_builder {
            use super::*;

            mod search_mut {
                use super::*;

                #[test]
                fn search_mut_should_give_access_to_the_search() {
                    let mut query = select(&["k"], nodes());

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
                    select(&["k"], 1).search_mut();
                }
            }
        }
    }
}
