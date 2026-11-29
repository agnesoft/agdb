use crate::DbType;
use crate::QueryIds;
use crate::SelectAliasesQuery;
use crate::SelectEdgeCountQuery;
use crate::SelectKeyCountQuery;
use crate::SelectKeysQuery;
use crate::SelectValuesQuery;
use crate::db::db_value::DbValues;
use crate::query_builder::search::Search;
use crate::query_builder::select_aliases::SelectAliases;
use crate::query_builder::select_edge_count::SelectDirectedEdgeCount;
use crate::query_builder::select_edge_count::SelectEdgeCount;
use crate::query_builder::select_ids::SelectIds;
use crate::query_builder::select_indexes::SelectIndexes;
use crate::query_builder::select_key_count::SelectKeyCount;
use crate::query_builder::select_keys::SelectKeys;
use crate::query_builder::select_node_count::SelectNodeCount;
use crate::query_builder::select_values::SelectValues;

/// Select builder that lets you choose what
/// data you want to select from the database.
pub struct Select {}

impl Select {
    /// Select aliases. If no ids are given all aliases
    /// in the database will be selected. Each element
    /// of the result will have a property `String("alias")`
    /// holding the alias. If `ids` are specified and any
    /// of them does not have an alias an error will occur
    /// when running such query.
    pub fn aliases(self) -> SelectAliases {
        SelectAliases(SelectAliasesQuery(QueryIds::Ids(vec![])))
    }

    /// Select number of outgoing and incoming edges of elements or,
    /// without ids, number of edges in the database.
    ///
    /// The aggregated edge count is returned in `QueryResult::result`. Each element of
    /// the result also has a property `String("edge_count")` with
    /// `u64` as the value. Without ids the result has no elements.
    pub fn edge_count(self) -> SelectEdgeCount {
        SelectEdgeCount(SelectEdgeCountQuery {
            ids: QueryIds::Ids(vec![]),
            from: true,
            to: true,
        })
    }

    /// Select number of outgoing edges.
    ///
    /// The aggregated edge count is returned in `QueryResult::result`. Each element of
    /// the result also has a property `String("edge_count")` with
    /// `u64` as the value.
    pub fn edge_count_from(self) -> SelectDirectedEdgeCount {
        SelectDirectedEdgeCount(SelectEdgeCountQuery {
            ids: QueryIds::Ids(vec![]),
            from: true,
            to: false,
        })
    }

    /// Select number of incoming edges.
    ///
    /// The aggregated edge count is returned in `QueryResult::result`. Each element of
    /// the result also has a property `String("edge_count")` with
    /// `u64` as the value.
    pub fn edge_count_to(self) -> SelectDirectedEdgeCount {
        SelectDirectedEdgeCount(SelectEdgeCountQuery {
            ids: QueryIds::Ids(vec![]),
            from: false,
            to: true,
        })
    }

    /// Select single element with  `T::db_keys()`
    /// properties (key-values) that also satisfies T::db_element_id()
    /// if it returns `Some`.
    pub fn element<T: DbType>(self) -> SelectValues {
        SelectValues {
            query: SelectValuesQuery {
                keys: T::db_keys(),
                ids: QueryIds::Ids(vec![]),
            },
            element_id: T::db_element_id(),
            limit: 1,
        }
    }

    /// Select elements with `T::db_keys()`
    /// properties (key-values) that must exist on all
    /// selected elements. If T::db_element_id()
    /// returns `Some` this condition is automatically added
    /// if used in search.
    pub fn elements<T: DbType>(self) -> SelectValues {
        SelectValues {
            query: SelectValuesQuery {
                keys: T::db_keys(),
                ids: QueryIds::Ids(vec![]),
            },
            element_id: T::db_element_id(),
            limit: 0,
        }
    }

    /// Select elements with `ids` with all properties (key-values).
    /// All ids specified must exist in the database.
    pub fn ids<T: Into<QueryIds>>(self, ids: T) -> SelectIds {
        SelectIds(SelectValuesQuery {
            keys: vec![],
            ids: ids.into(),
        })
    }

    /// Select all indexes in the database. The returned result
    /// will contain single element with each value representing
    /// index name and number of indexed values in that index.
    pub fn indexes(self) -> SelectIndexes {
        SelectIndexes {}
    }

    /// Select keys only (values will be empty).
    pub fn keys(self) -> SelectKeys {
        SelectKeys(SelectKeysQuery(QueryIds::Ids(vec![])))
    }

    /// Select number of keys.
    ///
    /// The aggregated key count is returned in `QueryResult::result`. Each element of
    /// the result also has a property `String("key_count")` with
    /// `u64` as the value.
    pub fn key_count(self) -> SelectKeyCount {
        SelectKeyCount(SelectKeyCountQuery(QueryIds::Ids(vec![])))
    }

    /// Select number of nodes in the database.
    ///
    /// The node count is returned in `QueryResult::result`.
    pub fn node_count(self) -> SelectNodeCount {
        SelectNodeCount {}
    }

    /// Select with all properties (key-values) using result
    /// of the search query as ids. Equivalent to `ids(QueryBuilder::search()/* ... */)`.
    pub fn search(self) -> Search<SelectValuesQuery> {
        Search(SelectValuesQuery {
            keys: vec![],
            ids: QueryIds::Search(crate::SearchQuery::new()),
        })
    }

    /// Select elements with `ids` with only `keys` properties (key-values).
    /// All ids specified must exist in the database.
    pub fn values<T: Into<DbValues>>(self, keys: T) -> SelectValues {
        SelectValues {
            query: SelectValuesQuery {
                keys: Into::<DbValues>::into(keys).0,
                ids: QueryIds::Ids(vec![]),
            },
            element_id: None,
            limit: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::SelectAliasesQuery;
    use crate::SelectAllAliasesQuery;
    use crate::SelectIndexesQuery;
    use crate::SelectKeyCountQuery;
    use crate::SelectKeysQuery;
    use crate::SelectNodeCountQuery;
    use crate::query_builder::test_helpers::*;

    fn edge_count(ids: QueryIds, from: bool, to: bool) -> SelectEdgeCountQuery {
        SelectEdgeCountQuery { ids, from, to }
    }

    mod select {
        use super::*;

        mod aliases {
            use super::*;

            #[test]
            fn aliases_should_build_select_aliases_query() {
                assert_eq!(
                    QueryBuilder::select().aliases().ids(1).query(),
                    SelectAliasesQuery(QueryIds::Ids(vec![1.into()]))
                );
                assert_eq!(
                    QueryBuilder::select().aliases().query(),
                    SelectAllAliasesQuery {}
                );
            }
        }

        mod edge_count {
            use super::*;

            #[test]
            fn edge_count_should_count_both_directions() {
                assert_eq!(
                    QueryBuilder::select().edge_count().ids(1).query(),
                    edge_count(QueryIds::Ids(vec![1.into()]), true, true)
                );
            }

            #[test]
            fn edge_count_should_count_edges_on_every_storage() {
                let query = QueryBuilder::select().edge_count().ids("a").query();

                let outcome = exec_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
            }
        }

        mod edge_count_from {
            use super::*;

            #[test]
            fn edge_count_from_should_count_outgoing_only() {
                assert_eq!(
                    QueryBuilder::select().edge_count_from().ids(1).query(),
                    edge_count(QueryIds::Ids(vec![1.into()]), true, false)
                );
            }

            #[test]
            fn edge_count_from_should_count_edges_on_every_storage() {
                let query = QueryBuilder::select().edge_count_from().ids("c").query();

                assert_eq!(exec_on_every_storage(&query).unwrap().result, 0);
            }
        }

        mod edge_count_to {
            use super::*;

            #[test]
            fn edge_count_to_should_count_incoming_only() {
                assert_eq!(
                    QueryBuilder::select().edge_count_to().ids(1).query(),
                    edge_count(QueryIds::Ids(vec![1.into()]), false, true)
                );
            }

            #[test]
            fn edge_count_to_should_count_edges_on_every_storage() {
                let query = QueryBuilder::select().edge_count_to().ids("c").query();

                assert_eq!(exec_on_every_storage(&query).unwrap().result, 2);
            }
        }

        mod element {
            use super::*;

            #[test]
            fn element_should_select_values_of_the_element_keys_with_limit_one() {
                let select = QueryBuilder::select().element::<Elem>();

                assert_eq!(select.query.keys, vec!["k".into()]);
                assert_eq!(select.element_id, None);
                assert_eq!(select.limit, 1);
            }

            #[test]
            fn element_with_element_id_should_keep_the_element_id() {
                let select = QueryBuilder::select().element::<Tagged>();

                assert_eq!(select.query.keys, vec!["t1".into(), "t2".into()]);
                assert_eq!(select.element_id, Some("tagged".into()));
                assert_eq!(select.limit, 1);
            }
        }

        mod elements {
            use super::*;

            #[test]
            fn elements_should_select_values_of_the_element_keys_without_limit() {
                let select = QueryBuilder::select().elements::<Elem>();

                assert_eq!(select.query.keys, vec!["k".into()]);
                assert_eq!(select.element_id, None);
                assert_eq!(select.limit, 0);
            }

            #[test]
            fn elements_with_element_id_should_keep_the_element_id() {
                let select = QueryBuilder::select().elements::<Tagged>();

                assert_eq!(select.element_id, Some("tagged".into()));
                assert_eq!(select.limit, 0);
            }
        }

        mod ids {
            use super::*;

            #[test]
            fn ids_should_select_all_values_of_the_ids() {
                assert_eq!(
                    QueryBuilder::select().ids([1, 2]).query(),
                    SelectValuesQuery {
                        keys: vec![],
                        ids: QueryIds::Ids(vec![1.into(), 2.into()]),
                    }
                );
            }

            #[test]
            fn ids_should_select_values_on_every_storage() {
                let query = QueryBuilder::select().ids(["a", "b"]).query();

                let outcome = exec_on_every_storage(&query).unwrap();

                assert_eq!(outcome.elements.len(), 2);
                assert_eq!(outcome.elements[1].values.len(), 2);
            }

            #[test]
            fn ids_missing_should_fail_the_same_on_every_storage() {
                let query = QueryBuilder::select().ids(99).query();

                assert_eq!(
                    exec_on_every_storage(&query).unwrap_err().2,
                    "Id '99' not found"
                );
            }
        }

        mod indexes {
            use super::*;

            #[test]
            fn indexes_should_build_select_indexes_query() {
                assert_eq!(
                    QueryBuilder::select().indexes().query(),
                    SelectIndexesQuery {}
                );
            }
        }

        mod keys {
            use super::*;

            #[test]
            fn keys_should_build_select_keys_query() {
                assert_eq!(
                    QueryBuilder::select().keys().ids(1).query(),
                    SelectKeysQuery(QueryIds::Ids(vec![1.into()]))
                );
            }
        }

        mod key_count {
            use super::*;

            #[test]
            fn key_count_should_build_select_key_count_query() {
                assert_eq!(
                    QueryBuilder::select().key_count().ids(1).query(),
                    SelectKeyCountQuery(QueryIds::Ids(vec![1.into()]))
                );
            }
        }

        mod node_count {
            use super::*;

            #[test]
            fn node_count_should_build_select_node_count_query() {
                assert_eq!(
                    QueryBuilder::select().node_count().query(),
                    SelectNodeCountQuery {}
                );
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_select_all_values_of_found_elements() {
                let query = QueryBuilder::select().search().from(1).query();

                assert_eq!(
                    query,
                    SelectValuesQuery {
                        keys: vec![],
                        ids: QueryIds::Search(QueryBuilder::search().from(1).query()),
                    }
                );
            }
        }

        mod values {
            use super::*;

            #[test]
            fn values_should_select_the_keys() {
                let select = QueryBuilder::select().values(["k", "l"]);

                assert_eq!(select.query.keys, vec!["k".into(), "l".into()]);
                assert_eq!(select.element_id, None);
                assert_eq!(select.limit, 0);
            }
        }
    }
}
