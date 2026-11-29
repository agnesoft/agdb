use crate::QueryIds;
use crate::SelectAllEdgeCountQuery;
use crate::SelectEdgeCountQuery;
use crate::query_builder::search::Search;

/// Select edge count builder.
pub struct SelectEdgeCount(pub SelectEdgeCountQuery);

/// Select outgoing or incoming edge count builder.
pub struct SelectDirectedEdgeCount(pub SelectEdgeCountQuery);

/// Final builder that lets you create
/// an actual query object.
pub struct SelectEdgeCountIds(pub SelectEdgeCountQuery);

impl SelectEdgeCount {
    /// An id or list of ids or search query to select edge count of.
    /// All ids specified must exist in the database.
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> SelectEdgeCountIds {
        self.0.ids = ids.into();

        SelectEdgeCountIds(self.0)
    }

    /// Select edge count of elements returned from the search query.
    /// Equivalent to `ids(QueryBuilder::search()/* ... */)`.
    pub fn search(mut self) -> Search<SelectEdgeCountQuery> {
        self.0.ids = QueryIds::Search(crate::SearchQuery::new());
        Search(self.0)
    }

    /// Returns the built `SelectAllEdgeCountQuery` object.
    pub fn query(self) -> SelectAllEdgeCountQuery {
        SelectAllEdgeCountQuery {}
    }
}

impl SelectDirectedEdgeCount {
    /// An id or list of ids or search query to select edge count of.
    /// All ids specified must exist in the database.
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> SelectEdgeCountIds {
        self.0.ids = ids.into();

        SelectEdgeCountIds(self.0)
    }

    /// Select edge count of elements returned from the search query.
    /// Equivalent to `ids(QueryBuilder::search()/* ... */)`.
    pub fn search(mut self) -> Search<SelectEdgeCountQuery> {
        self.0.ids = QueryIds::Search(crate::SearchQuery::new());
        Search(self.0)
    }
}

impl SelectEdgeCountIds {
    /// Returns the built `SelectEdgeCountQuery` object.
    pub fn query(self) -> SelectEdgeCountQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query_builder::test_helpers::*;

    mod select_edge_count {
        use super::*;

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_the_query() {
                assert_eq!(
                    QueryBuilder::select().edge_count().ids([1, 2]).query(),
                    SelectEdgeCountQuery {
                        ids: QueryIds::Ids(vec![1.into(), 2.into()]),
                        from: true,
                        to: true,
                    }
                );
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_use_a_search_query_as_ids() {
                let query = QueryBuilder::select()
                    .edge_count()
                    .search()
                    .from("a")
                    .where_()
                    .node()
                    .query();

                assert_eq!(
                    query.ids,
                    QueryIds::Search(QueryBuilder::search().from("a").where_().node().query())
                );
                assert!(query.from && query.to);
            }

            #[test]
            fn search_should_count_edges_of_found_nodes_on_every_storage() {
                let query = QueryBuilder::select()
                    .edge_count()
                    .search()
                    .from("a")
                    .where_()
                    .node()
                    .query();

                assert_eq!(exec_on_every_storage(&query).unwrap().result, 6);
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_count_all_edges_on_every_storage() {
                let query = QueryBuilder::select().edge_count().query();

                assert_eq!(query, SelectAllEdgeCountQuery {});
                assert_eq!(exec_on_every_storage(&query).unwrap().result, 3);
            }
        }
    }

    mod select_directed_edge_count {
        use super::*;

        mod ids {
            use super::*;

            #[test]
            fn ids_should_keep_the_direction() {
                let from = QueryBuilder::select().edge_count_from().ids(1).query();
                let to = QueryBuilder::select().edge_count_to().ids(1).query();

                assert!(from.from && !from.to);
                assert!(!to.from && to.to);
                assert_eq!(from.ids, QueryIds::Ids(vec![1.into()]));
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_keep_the_direction() {
                let from = QueryBuilder::select()
                    .edge_count_from()
                    .search()
                    .from(1)
                    .query();
                let to = QueryBuilder::select()
                    .edge_count_to()
                    .search()
                    .from(1)
                    .query();

                assert!(from.from && !from.to);
                assert!(!to.from && to.to);
                assert_eq!(
                    from.ids,
                    QueryIds::Search(QueryBuilder::search().from(1).query())
                );
            }
        }
    }

    mod select_edge_count_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = SelectEdgeCountQuery {
                    ids: QueryIds::Ids(vec![]),
                    from: false,
                    to: true,
                };

                assert_eq!(SelectEdgeCountIds(inner.clone()).query(), inner);
            }
        }
    }
}
