use crate::QueryIds;
use crate::RemoveValuesQuery;
use crate::SearchQuery;
use crate::query_builder::search::Search;

/// Remove values builder that lets you select the ids from
/// which to remove the values.
pub struct RemoveValues(pub RemoveValuesQuery);

/// Final builder that lets you create
/// an actual query object.
pub struct RemoveValuesIds(pub RemoveValuesQuery);

impl RemoveValues {
    /// Id, list of ids or search of the database elements to delete
    /// the values from. All of the ids must exist in the database.
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> RemoveValuesIds {
        self.0.0.ids = ids.into();

        RemoveValuesIds(self.0)
    }

    /// Remove the values from the elements found using the search query.
    /// Equivalent to `ids(QueryIds::Search(search)/*...*/)`.
    pub fn search(mut self) -> Search<RemoveValuesQuery> {
        self.0.0.ids = QueryIds::Search(SearchQuery::new());
        Search(self.0)
    }
}

impl RemoveValuesIds {
    /// Returns the built `RemoveValuesQuery` object.
    pub fn query(self) -> RemoveValuesQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::SelectValuesQuery;
    use crate::query_builder::test_helpers::*;

    fn query() -> RemoveValues {
        QueryBuilder::remove().values("k")
    }

    mod remove_values {
        use super::*;

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_the_query() {
                assert_eq!(
                    query().ids([1, 2]).query(),
                    RemoveValuesQuery(SelectValuesQuery {
                        keys: vec!["k".into()],
                        ids: QueryIds::Ids(vec![1.into(), 2.into()]),
                    })
                );
            }

            #[test]
            fn ids_should_remove_values_on_every_storage() {
                let query = query().ids(["a", "b", "c"]).query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
                assert_eq!(after[0].clone().unwrap().elements[0].values, vec![]);
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_use_a_search_query_as_ids() {
                let query = query().search().from("a").query();

                assert_eq!(
                    query.0.ids,
                    QueryIds::Search(QueryBuilder::search().from("a").query())
                );
                assert_eq!(query.0.keys, vec!["k".into()]);
            }

            #[test]
            fn search_should_remove_values_of_found_elements_on_every_storage() {
                let query = query().search().from("a").where_().node().query();

                let (outcome, _) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
            }
        }
    }

    mod remove_values_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = RemoveValuesQuery(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Ids(vec![]),
                });

                assert_eq!(RemoveValuesIds(inner.clone()).query(), inner);
            }
        }
    }
}
