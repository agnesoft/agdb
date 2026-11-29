use crate::QueryIds;
use crate::SearchQuery;
use crate::SelectAliasesQuery;
use crate::SelectAllAliasesQuery;
use crate::query_builder::search::Search;

/// Select aliases builder.
pub struct SelectAliases(pub SelectAliasesQuery);

/// Final builder that lets you create
/// an actual query object.
pub struct SelectAliasesIds(pub SelectAliasesQuery);

impl SelectAliases {
    /// An id or list of ids or search query to select aliases of.
    /// All ids specified must exist in the database.
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> SelectAliasesIds {
        self.0.0 = ids.into();

        SelectAliasesIds(self.0)
    }

    /// Select using the result of a search query as ids.
    /// Equivalent to `ids(QueryBuilder::search()/* ... */)`.
    pub fn search(mut self) -> Search<SelectAliasesQuery> {
        self.0.0 = QueryIds::Search(SearchQuery::new());
        Search(self.0)
    }

    /// Returns the built `SelectAllAliases` object.
    pub fn query(self) -> SelectAllAliasesQuery {
        SelectAllAliasesQuery {}
    }
}

impl SelectAliasesIds {
    /// Returns the built `SelectAliasesQuery` object.
    pub fn query(self) -> SelectAliasesQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query_builder::test_helpers::*;

    mod select_aliases {
        use super::*;

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_the_query() {
                assert_eq!(
                    QueryBuilder::select().aliases().ids([1, 2]).query(),
                    SelectAliasesQuery(QueryIds::Ids(vec![1.into(), 2.into()]))
                );
            }

            #[test]
            fn ids_should_select_aliases_on_every_storage() {
                let query = QueryBuilder::select().aliases().ids([1, 3]).query();

                let outcome = exec_on_every_storage(&query).unwrap();

                assert_eq!(outcome.result, 2);
                assert_eq!(outcome.elements[0].values, vec![("alias", "a").into()]);
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_use_a_search_query_as_ids() {
                assert_eq!(
                    QueryBuilder::select().aliases().search().from(1).query(),
                    SelectAliasesQuery(QueryIds::Search(QueryBuilder::search().from(1).query()))
                );
            }

            #[test]
            fn search_should_select_aliases_of_found_elements_on_every_storage() {
                let query = QueryBuilder::select().aliases().search().from("a").query();

                assert_eq!(exec_on_every_storage(&query).unwrap().result, 3);
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_select_all_aliases_on_every_storage() {
                let query = QueryBuilder::select().aliases().query();

                assert_eq!(query, SelectAllAliasesQuery {});
                assert_eq!(exec_on_every_storage(&query).unwrap().result, 3);
            }
        }
    }

    mod select_aliases_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = SelectAliasesQuery(QueryIds::Ids(vec![]));

                assert_eq!(SelectAliasesIds(inner.clone()).query(), inner);
            }
        }
    }
}
