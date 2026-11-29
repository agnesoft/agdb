use crate::InsertAliasesQuery;
use crate::QueryIds;
use crate::SearchQuery;
use crate::query_builder::search::Search;

/// Insert aliases builder to select `ids`
/// of the aliases.
pub struct InsertAliases(pub InsertAliasesQuery);

/// Final builder that lets you create
/// an actual query object.
pub struct InsertAliasesIds(pub InsertAliasesQuery);

impl InsertAliases {
    /// An id or list of ids or search query to which to assign the aliases.
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> InsertAliasesIds {
        self.0.ids = ids.into();

        InsertAliasesIds(self.0)
    }

    /// Assigns aliases to elements found using the search query.
    /// Equivalent to `ids(QueryIds::Search(search)/*...*/)`.
    pub fn search(mut self) -> Search<InsertAliasesQuery> {
        self.0.ids = QueryIds::Search(SearchQuery::new());
        Search(self.0)
    }
}

impl InsertAliasesIds {
    /// Returns the built `InsertAliasesQuery` object.
    pub fn query(self) -> InsertAliasesQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query_builder::test_helpers::*;

    mod insert_aliases {
        use super::*;

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_the_query() {
                let query = QueryBuilder::insert().aliases("x").ids(1).query();

                assert_eq!(
                    query,
                    InsertAliasesQuery {
                        ids: QueryIds::Ids(vec![1.into()]),
                        aliases: vec!["x".into()],
                    }
                );
            }

            #[test]
            fn ids_should_insert_aliases_on_every_storage() {
                let query = QueryBuilder::insert()
                    .aliases(["x", "y"])
                    .ids(["a", "c"])
                    .query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
                assert_eq!(after[1].clone().unwrap().result, 3);
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_use_a_search_query_as_ids() {
                let query = QueryBuilder::insert()
                    .aliases(["x", "y", "z"])
                    .search()
                    .elements()
                    .where_()
                    .node()
                    .query();

                assert_eq!(
                    query.ids,
                    QueryIds::Search(QueryBuilder::search().elements().where_().node().query())
                );
                assert_eq!(query.aliases, vec!["x", "y", "z"]);
            }

            #[test]
            fn search_should_insert_aliases_on_every_storage() {
                let query = QueryBuilder::insert()
                    .aliases(["x", "y", "z"])
                    .search()
                    .elements()
                    .where_()
                    .node()
                    .query();

                let (outcome, _) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 3);
            }
        }
    }

    mod insert_aliases_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = InsertAliasesQuery {
                    ids: QueryIds::Ids(vec![]),
                    aliases: vec![],
                };

                assert_eq!(InsertAliasesIds(inner.clone()).query(), inner);
            }
        }
    }
}
