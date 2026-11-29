use crate::QueryIds;
use crate::SelectKeysQuery;
use crate::query_builder::search::Search;

/// Select keys builder.
pub struct SelectKeys(pub SelectKeysQuery);

/// Final builder that lets you create
/// an actual query object.
pub struct SelectKeysIds(pub SelectKeysQuery);

impl SelectKeys {
    /// An id or list of ids or search query to select keys of.
    /// All ids specified must exist in the database.
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> SelectKeysIds {
        self.0.0 = ids.into();

        SelectKeysIds(self.0)
    }

    /// Select keys of elements returned from the search query.
    /// Equivalent to `ids(QueryBuilder::search()/* ... */)`.
    pub fn search(self) -> Search<SelectKeysQuery> {
        Search(SelectKeysQuery(QueryIds::Search(crate::SearchQuery::new())))
    }
}

impl SelectKeysIds {
    /// Returns the built `SelectKeysQuery` object.
    pub fn query(self) -> SelectKeysQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query_builder::test_helpers::*;

    mod select_keys {
        use super::*;

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_the_query() {
                assert_eq!(
                    QueryBuilder::select().keys().ids([1, 2]).query(),
                    SelectKeysQuery(QueryIds::Ids(vec![1.into(), 2.into()]))
                );
            }

            #[test]
            fn ids_should_select_keys_on_every_storage() {
                let query = QueryBuilder::select().keys().ids("b").query();

                let outcome = exec_on_every_storage(&query).unwrap();

                assert_eq!(outcome.elements[0].values.len(), 2);
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_use_a_search_query_as_ids() {
                assert_eq!(
                    QueryBuilder::select().keys().search().from(1).query(),
                    SelectKeysQuery(QueryIds::Search(QueryBuilder::search().from(1).query()))
                );
            }
        }
    }

    mod select_keys_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = SelectKeysQuery(QueryIds::Ids(vec![]));

                assert_eq!(SelectKeysIds(inner.clone()).query(), inner);
            }
        }
    }
}
