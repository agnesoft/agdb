use crate::InsertValuesQuery;
use crate::QueryIds;
use crate::SearchQuery;
use crate::query_builder::search::Search;

/// Insert values builder to set ids to which the values
/// should be inserted.
pub struct InsertValues(pub InsertValuesQuery);

/// Final builder that lets you create
/// an actual query object.
pub struct InsertValuesIds(pub InsertValuesQuery);

impl InsertValues {
    /// An id or list of ids or search query to which to insert the values.
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> InsertValuesIds {
        self.0.ids = ids.into();

        InsertValuesIds(self.0)
    }

    /// Inserts values into elements found using the search query.
    /// Equivalent to `ids(QueryIds::Search(search)/*...*/)`.
    pub fn search(mut self) -> Search<InsertValuesQuery> {
        self.0.ids = QueryIds::Search(SearchQuery::new());
        Search(self.0)
    }
}

impl InsertValuesIds {
    /// Returns the built `InsertValuesQuery` object.
    pub fn query(self) -> InsertValuesQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Amend;
    use crate::QueryBuilder;
    use crate::query::query_values::QueryValues;
    use crate::query_builder::test_helpers::*;

    mod insert_values {
        use super::*;

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_the_query() {
                let query = QueryBuilder::insert()
                    .values_uniform([("k", 1).into()])
                    .ids([1, 2])
                    .query();

                assert_eq!(
                    query,
                    InsertValuesQuery {
                        ids: QueryIds::Ids(vec![1.into(), 2.into()]),
                        values: QueryValues::Single(vec![("k", 1).into()]),
                        amend: Amend::None,
                    }
                );
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_use_a_search_query_as_ids() {
                let query = QueryBuilder::insert()
                    .values_uniform([("k", 1).into()])
                    .search()
                    .from("a")
                    .where_()
                    .node()
                    .query();

                assert_eq!(
                    query.ids,
                    QueryIds::Search(QueryBuilder::search().from("a").where_().node().query())
                );
            }

            #[test]
            fn search_should_insert_values_on_every_storage() {
                let query = QueryBuilder::insert()
                    .values_uniform([("z", 1).into()])
                    .search()
                    .from("a")
                    .where_()
                    .node()
                    .query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 3);
                assert_eq!(after[0].clone().unwrap().elements[2].values.len(), 1);
            }
        }
    }

    mod insert_values_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = InsertValuesQuery {
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![]),
                    amend: Amend::Add,
                };

                assert_eq!(InsertValuesIds(inner.clone()).query(), inner);
            }
        }
    }
}
