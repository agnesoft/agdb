use crate::QueryIds;
use crate::SelectKeyCountQuery;
use crate::query_builder::search::Search;

/// Select key count builder.
pub struct SelectKeyCount(pub SelectKeyCountQuery);

/// Final builder that lets you create
/// an actual query object.
pub struct SelectKeyCountIds(pub SelectKeyCountQuery);

impl SelectKeyCount {
    /// An id or list of ids or search query to select key count of.
    /// All ids specified must exist in the database.
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> SelectKeyCountIds {
        self.0.0 = ids.into();

        SelectKeyCountIds(self.0)
    }

    /// Select key count for elements returned from the search query.
    /// Equivalent to `ids(QueryBuilder::search()/* ... */)`.
    pub fn search(self) -> Search<SelectKeyCountQuery> {
        Search(SelectKeyCountQuery(QueryIds::Search(
            crate::SearchQuery::new(),
        )))
    }
}

impl SelectKeyCountIds {
    /// Returns the built `SelectKeyCountQuery` object.
    pub fn query(self) -> SelectKeyCountQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query_builder::test_helpers::*;

    mod select_key_count {
        use super::*;

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_the_query() {
                assert_eq!(
                    QueryBuilder::select().key_count().ids([1, 2]).query(),
                    SelectKeyCountQuery(QueryIds::Ids(vec![1.into(), 2.into()]))
                );
            }

            #[test]
            fn ids_should_count_keys_on_every_storage() {
                let query = QueryBuilder::select()
                    .key_count()
                    .ids(["a", "b", "c"])
                    .query();

                assert_eq!(exec_on_every_storage(&query).unwrap().result, 3);
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_use_a_search_query_as_ids() {
                assert_eq!(
                    QueryBuilder::select().key_count().search().from(1).query(),
                    SelectKeyCountQuery(QueryIds::Search(QueryBuilder::search().from(1).query()))
                );
            }
        }
    }

    mod select_key_count_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = SelectKeyCountQuery(QueryIds::Ids(vec![]));

                assert_eq!(SelectKeyCountIds(inner.clone()).query(), inner);
            }
        }
    }
}
