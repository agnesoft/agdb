use crate::Comparison;
use crate::DbValue;
use crate::KeyValueComparison;
use crate::QueryCondition;
use crate::QueryConditionData;
use crate::QueryConditionLogic;
use crate::QueryConditionModifier;
use crate::QueryIds;
use crate::SearchQuery;
use crate::SelectValuesQuery;
use crate::query_builder::search::Search;
use crate::query_builder::where_::DB_ELEMENT_ID_KEY;

/// Select values builder.
pub struct SelectValues {
    pub query: SelectValuesQuery,
    pub element_id: Option<DbValue>,
    pub limit: u64,
}

/// Final builder that lets you create
/// an actual query object.
pub struct SelectValuesIds(pub SelectValuesQuery);

impl SelectValues {
    /// An id or list of ids or search query to select values of.
    /// All ids specified must exist in the database.
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> SelectValuesIds {
        self.query.ids = ids.into();

        SelectValuesIds(self.query)
    }

    /// Select using the result of a search query as ids.
    /// Equivalent to `ids(QueryBuilder::search()/* ... */)`.
    pub fn search(mut self) -> Search<SelectValuesQuery> {
        let mut search = SearchQuery::new();
        search.limit = self.limit;
        if let Some(element_id) = self.element_id {
            search.conditions.push(QueryCondition {
                logic: QueryConditionLogic::And,
                modifier: QueryConditionModifier::None,
                data: QueryConditionData::KeyValue(KeyValueComparison {
                    key: DB_ELEMENT_ID_KEY.into(),
                    value: Comparison::Equal(element_id),
                }),
            });
        }
        self.query.ids = QueryIds::Search(search);
        Search(self.query)
    }
}

impl SelectValuesIds {
    /// Returns the built `SelectValuesQuery` object.
    pub fn query(self) -> SelectValuesQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbValue;
    use crate::QueryBuilder;
    use crate::query_builder::test_helpers::*;

    fn select(element_id: Option<DbValue>, limit: u64) -> SelectValues {
        SelectValues {
            query: SelectValuesQuery {
                keys: vec!["k".into()],
                ids: QueryIds::Ids(vec![]),
            },
            element_id,
            limit,
        }
    }

    mod select_values {
        use super::*;

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_the_query() {
                assert_eq!(
                    select(None, 0).ids([1, 2]).query(),
                    SelectValuesQuery {
                        keys: vec!["k".into()],
                        ids: QueryIds::Ids(vec![1.into(), 2.into()]),
                    }
                );
            }

            #[test]
            fn ids_should_select_the_keys_on_every_storage() {
                let query = QueryBuilder::select().values("k").ids(["a", "b"]).query();

                let outcome = exec_on_every_storage(&query).unwrap();

                assert_eq!(outcome.elements[1].values, vec![("k", 2).into()]);
            }

            #[test]
            fn ids_missing_key_should_fail_the_same_on_every_storage() {
                let query = QueryBuilder::select().values("l").ids(["a", "b"]).query();

                let error = exec_on_every_storage(&query).unwrap_err();

                assert_eq!(error.2, "Key 'l' for id '1' not found");
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_use_the_limit_of_the_select() {
                let query = select(None, 3).search().from(1).query();

                assert_eq!(
                    query.ids,
                    QueryIds::Search(SearchQuery {
                        limit: 3,
                        ..QueryBuilder::search().from(1).query()
                    })
                );
            }

            #[test]
            fn search_without_element_id_should_have_no_conditions() {
                let query = select(None, 0).search().0;

                assert_eq!(query.ids, QueryIds::Search(crate::SearchQuery::new()));
            }

            #[test]
            fn search_with_element_id_should_filter_by_it() {
                let query = select(Some("tagged".into()), 1).search().0;

                assert_eq!(
                    query.ids,
                    QueryIds::Search(crate::SearchQuery {
                        limit: 1,
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DB_ELEMENT_ID_KEY.into(),
                                value: Comparison::Equal("tagged".into()),
                            }),
                        }],
                        ..crate::SearchQuery::new()
                    })
                );
            }

            #[test]
            fn search_should_select_values_of_found_elements_on_every_storage() {
                let query = QueryBuilder::select()
                    .values("k")
                    .search()
                    .from("a")
                    .where_()
                    .key("k")
                    .value(1)
                    .query();

                let outcome = exec_on_every_storage(&query).unwrap();

                assert_eq!(outcome.result, 1);
            }
        }
    }

    mod select_values_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Ids(vec![]),
                };

                assert_eq!(SelectValuesIds(inner.clone()).query(), inner);
            }
        }
    }
}
