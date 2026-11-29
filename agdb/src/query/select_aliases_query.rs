use crate::DbError;
use crate::Query;
use crate::QueryId;
use crate::QueryIds;
use crate::QueryResult;
use crate::SearchQuery;
use crate::StorageData;
use crate::Transaction;
use crate::query_builder::search::SearchQueryBuilder;

/// Query to select aliases of given ids. All of the ids
/// must exist in the database and have an alias.
///
/// The result will be number of returned aliases and list
/// of elements with a single property `String("alias")` holding
/// the value `String`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct SelectAliasesQuery(pub QueryIds);

impl Query for SelectAliasesQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        match &self.0 {
            QueryIds::Ids(ids) => {
                result.elements.reserve(ids.len());
                result.result += ids.len() as u64;

                for id in ids {
                    match id {
                        QueryId::Id(db_id) => {
                            let alias = db.alias(*db_id)?;
                            result
                                .elements
                                .push(db.element(*db_id, vec![("alias", alias).into()])?)
                        }
                        QueryId::Alias(alias) => {
                            let id = db.db_id(id)?;
                            result
                                .elements
                                .push(db.element(id, vec![("alias", alias).into()])?)
                        }
                    }
                }
            }
            QueryIds::Search(search_query) => {
                for db_id in search_query.search(db)? {
                    if let Some(alias) = db.find_alias(db_id)? {
                        result
                            .elements
                            .push(db.element(db_id, vec![("alias", alias).into()])?);
                    }
                }

                result.result = result.elements.len() as u64;
            }
        }

        Ok(result)
    }
}

impl Query for &SelectAliasesQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl SearchQueryBuilder for SelectAliasesQuery {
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

    fn select(ids: impl Into<QueryIds>) -> SelectAliasesQuery {
        SelectAliasesQuery(ids.into())
    }

    fn nodes() -> SearchQuery {
        QueryBuilder::search().elements().where_().node().query()
    }

    fn alias_of(result: &QueryResult, index: usize) -> DbValue {
        result.elements[index].values[0].value.clone()
    }

    fn unnamed() -> TestDb {
        let db = graph();
        db.exec_mut(QueryBuilder::remove().aliases("b").query())
            .unwrap();
        db
    }

    mod select_aliases_query {
        use super::*;

        #[test]
        fn select_aliases_query_should_clone_compare_and_debug_print() {
            derives(select(1), select(2));
            derives(select(nodes()), select(1));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn select_aliases_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&select(vec![1, 2]));
            agdb_round_trip(&select(nodes()));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn select_aliases_query_should_round_trip_through_serde() {
            serde_round_trip(&select(vec![1, 2]));
            serde_round_trip(&select(nodes()));
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_survive_read_faults() {
                    for q in [select(vec![1, 2]), select("a"), select(nodes())] {
                        assert_exec_survives_read_faults(q);
                    }
                }

                #[test]
                fn process_ids_should_return_their_aliases_in_order() {
                    let db = graph();

                    let result = db.exec(select(vec![3, 1])).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(ids(&result), vec![3, 1]);
                    assert_eq!(result.elements[0].values[0].key, "alias".into());
                    assert_eq!(alias_of(&result, 0), "c".into());
                    assert_eq!(alias_of(&result, 1), "a".into());
                }

                #[test]
                fn process_by_reference_should_return_aliases() {
                    let db = graph();
                    let query = select(1);

                    let result = db.exec(&query).unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(alias_of(&result, 0), "a".into());
                }

                #[test]
                fn process_alias_ids_should_return_the_alias() {
                    let db = graph();

                    let result = db.exec(select("b")).unwrap();

                    assert_eq!(ids(&result), vec![2]);
                    assert_eq!(alias_of(&result, 0), "b".into());
                }

                #[test]
                fn process_empty_ids_should_return_nothing() {
                    let db = graph();

                    let result = db.exec(select(Vec::<i64>::new())).unwrap();

                    assert_eq!(result.result, 0);
                    assert!(result.elements.is_empty());
                }

                #[test]
                fn process_duplicate_ids_should_repeat_elements() {
                    let db = graph();

                    let result = db.exec(select(vec![1, 1])).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(ids(&result), vec![1, 1]);
                }

                #[test]
                fn process_node_without_alias_should_fail() {
                    let db = unnamed();

                    let error = db.exec(select(2)).unwrap_err();

                    assert_eq!(error.ty, DbErrorType::NotFound);
                }

                #[test]
                fn process_missing_or_edge_ids_should_fail() {
                    let db = graph();

                    for query in [
                        select(99),
                        select(0),
                        select(-1),
                        select("missing"),
                        select(vec![1, 99]),
                    ] {
                        let error = db.exec(&query).unwrap_err();

                        assert_eq!(error.ty, DbErrorType::NotFound, "query: {query:?}");
                    }
                }

                #[test]
                fn process_search_should_return_only_aliased_elements() {
                    let db = unnamed();

                    let result = db.exec(select(nodes())).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(ids(&result), vec![1, 3]);
                    assert_eq!(alias_of(&result, 1), "c".into());
                }

                #[test]
                fn process_search_of_elements_should_skip_edges() {
                    let db = graph();

                    let result = db
                        .exec(select(QueryBuilder::search().elements().query()))
                        .unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(ids(&result), vec![1, 2, 3]);
                }

                #[test]
                fn process_search_without_results_should_return_nothing() {
                    let db = graph();

                    let result = db
                        .exec(select(
                            QueryBuilder::search()
                                .from(3)
                                .where_()
                                .node()
                                .and()
                                .distance(2)
                                .query(),
                        ))
                        .unwrap();

                    assert_eq!(result.result, 0);
                    assert!(result.elements.is_empty());
                }

                #[test]
                fn process_failing_search_should_fail() {
                    let db = graph();

                    let error = db
                        .exec(select(QueryBuilder::search().from("missing").query()))
                        .unwrap_err();

                    assert_eq!(error.ty, DbErrorType::NotFound);
                }

                #[test]
                fn process_should_be_equal_in_a_read_transaction() {
                    let db = graph();

                    let direct = db.exec(select(vec![1, 2])).unwrap();
                    let transacted = db.transaction(|t| t.exec(select(vec![1, 2]))).unwrap();

                    assert_eq!(direct, transacted);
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
