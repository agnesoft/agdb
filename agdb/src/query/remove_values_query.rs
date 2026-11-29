use crate::DbError;
use crate::QueryIds;
use crate::QueryMut;
use crate::QueryResult;
use crate::SearchQuery;
use crate::SelectValuesQuery;
use crate::StorageData;
use crate::TransactionMut;
use crate::query_builder::search::SearchQueryBuilder;

/// Query to remove properties from existing elements
/// in the database. All of the specified `ids` must
/// exist in the database however they do not need to have
/// all the listed keys (it is NOT an error if any or all keys
/// do not exist on any of the elements).
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct RemoveValuesQuery(pub SelectValuesQuery);

impl QueryMut for RemoveValuesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        match &self.0.ids {
            QueryIds::Ids(ids) => {
                for id in ids {
                    let db_id = db.db_id(id)?;
                    result.result += db.remove_keys(db_id, &self.0.keys)?;
                }
            }
            QueryIds::Search(search_query) => {
                for db_id in search_query.search(&db.read())? {
                    result.result += db.remove_keys(db_id, &self.0.keys)?;
                }
            }
        }

        Ok(result)
    }
}

impl QueryMut for &RemoveValuesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl SearchQueryBuilder for RemoveValuesQuery {
    fn search_mut(&mut self) -> &mut SearchQuery {
        if let QueryIds::Search(search) = &mut self.0.ids {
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
    use crate::InsertIndexQuery;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn remove(keys: &[&str], ids: impl Into<QueryIds>) -> RemoveValuesQuery {
        RemoveValuesQuery(SelectValuesQuery {
            keys: keys.iter().map(|k| (*k).into()).collect(),
            ids: ids.into(),
        })
    }

    fn nodes() -> SearchQuery {
        QueryBuilder::search().elements().where_().node().query()
    }

    fn keys_of(db: &TestDb, id: impl Into<crate::QueryId>) -> Vec<DbValue> {
        db.exec(QueryBuilder::select().keys().ids(id).query())
            .unwrap()
            .elements
            .remove(0)
            .values
            .into_iter()
            .map(|kv| kv.key)
            .collect()
    }

    mod remove_values_query {
        use super::*;

        #[test]
        fn remove_values_query_should_clone_compare_and_debug_print() {
            derives(remove(&["k"], 1), remove(&["l"], 1));
            derives(remove(&["k"], nodes()), remove(&["k"], 1));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn remove_values_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&remove(&["k", "l"], vec![1, 2]));
            agdb_round_trip(&remove(&[], nodes()));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn remove_values_query_should_round_trip_through_serde() {
            serde_round_trip(&remove(&["k"], 1));
            serde_round_trip(&remove(&["k"], nodes()));
        }

        mod query_mut {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_survive_read_faults() {
                    for q in [remove(&["k", "l"], vec![1, 2]), remove(&["k"], nodes())] {
                        assert_exec_mut_survives_read_faults(q);
                    }
                }

                #[test]
                fn process_should_remove_the_keys_and_count_removed_values() {
                    let db = graph();

                    let result = db.exec_mut(remove(&["k", "l"], vec![1, 2])).unwrap();

                    assert_eq!(result.result, 3);
                    assert!(result.elements.is_empty());
                    assert!(keys_of(&db, 1).is_empty());
                    assert!(keys_of(&db, 2).is_empty());
                }

                #[test]
                fn process_by_reference_should_remove_the_values() {
                    let db = graph();
                    let query = remove(&["k"], 1);

                    let result = db.exec_mut(&query).unwrap();

                    assert_eq!(result.result, 1);
                    assert!(keys_of(&db, 1).is_empty());
                }

                #[test]
                fn process_should_keep_other_keys() {
                    let db = graph();

                    db.exec_mut(remove(&["k"], 2)).unwrap();

                    assert_eq!(keys_of(&db, 2), vec!["l".into()]);
                }

                #[test]
                fn process_missing_keys_should_not_be_an_error() {
                    let db = graph();
                    let before = snapshot(&db);

                    let result = db
                        .exec_mut(remove(&["missing", "other"], vec![1, 2, 3]))
                        .unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_partially_present_keys_should_count_only_present() {
                    let db = graph();

                    let result = db.exec_mut(remove(&["k", "l"], vec![1, 3])).unwrap();

                    assert_eq!(result.result, 1);
                }

                #[test]
                fn process_no_keys_should_remove_nothing() {
                    let db = graph();
                    let before = snapshot(&db);

                    let result = db.exec_mut(remove(&[], vec![1, 2])).unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_duplicate_keys_should_count_once() {
                    let db = graph();

                    let result = db.exec_mut(remove(&["k", "k"], 1)).unwrap();

                    assert_eq!(result.result, 1);
                }

                #[test]
                fn process_edge_values_should_be_removed() {
                    let db = graph();

                    let result = db.exec_mut(remove(&["w"], vec![-1, -2, -3])).unwrap();

                    assert_eq!(result.result, 2);
                    assert!(keys_of(&db, -1).is_empty());
                }

                #[test]
                fn process_aliases_should_resolve_to_ids() {
                    let db = graph();

                    let result = db.exec_mut(remove(&["k"], vec!["a", "b"])).unwrap();

                    assert_eq!(result.result, 2);
                }

                #[test]
                fn process_missing_id_should_fail_without_partial_removal() {
                    let db = graph();

                    assert_fails_cleanly(&db, remove(&["k"], vec![1, 99]), DbErrorType::NotFound);
                    assert_fails_cleanly(&db, remove(&["k"], vec![1, 0]), DbErrorType::NotFound);
                    assert_fails_cleanly(&db, remove(&["k"], "missing"), DbErrorType::NotFound);
                }

                #[test]
                fn process_search_should_remove_from_found_elements() {
                    let db = graph();

                    let result = db.exec_mut(remove(&["k"], nodes())).unwrap();

                    assert_eq!(result.result, 2);
                    assert!(keys_of(&db, 1).is_empty());
                    assert_eq!(keys_of(&db, 2), vec!["l".into()]);
                }

                #[test]
                fn process_failing_search_should_fail() {
                    let db = graph();

                    assert_fails_cleanly(
                        &db,
                        remove(&["k"], QueryBuilder::search().from("missing").query()),
                        DbErrorType::NotFound,
                    );
                }

                #[test]
                fn process_should_update_indexes() {
                    let db = graph();
                    db.exec_mut(InsertIndexQuery("k".into())).unwrap();

                    db.exec_mut(remove(&["k"], 1)).unwrap();

                    let indexes = db.exec(QueryBuilder::select().indexes().query()).unwrap();
                    assert_eq!(indexes.elements[0].values[0].value, 1_u64.into());
                    let found = db
                        .exec(QueryBuilder::search().index("k").value(1).query())
                        .unwrap();
                    assert!(found.elements.is_empty());
                }

                #[test]
                fn process_should_roll_back() {
                    let db = graph();
                    db.exec_mut(InsertIndexQuery("k".into())).unwrap();

                    assert_rolls_back(&db, remove(&["k", "l", "w"], vec![1, 2, -1]));
                    assert_rolls_back(&db, remove(&["k"], nodes()));
                }
            }
        }

        mod search_query_builder {
            use super::*;

            mod search_mut {
                use super::*;

                #[test]
                fn search_mut_should_give_access_to_the_search() {
                    let mut query = remove(&["k"], nodes());

                    query.search_mut().limit = 3;

                    assert_eq!(
                        query.0.ids,
                        QueryIds::Search(SearchQuery {
                            limit: 3,
                            ..nodes()
                        })
                    );
                }

                #[test]
                #[should_panic(expected = "Expected search query")]
                fn search_mut_without_search_should_panic() {
                    remove(&["k"], 1).search_mut();
                }
            }
        }
    }
}
