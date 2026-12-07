use crate::DbError;
use crate::DbId;
use crate::QueryId;
use crate::QueryResult;
use crate::SearchQuery;
use crate::StorageData;
use crate::Transaction;

/// List of database ids used in queries. It
/// can either represent a list of [`QueryId`]s
/// or a search query. Search query allows query
/// nesting and sourcing the ids dynamically for
/// another query most commonly with the
/// select queries.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize)]
pub enum QueryIds {
    /// List of [`QueryId`]s
    Ids(Vec<QueryId>),

    /// Search query
    Search(SearchQuery),

    /// Single [`QueryId`]
    One(QueryId),
}

pub(crate) enum IdsView<'a> {
    Ids(&'a [QueryId]),
    Search(&'a SearchQuery),
}

impl QueryIds {
    pub(crate) fn get_ids(self) -> Vec<QueryId> {
        match self {
            QueryIds::Ids(ids) => ids,
            QueryIds::Search(_) => vec![],
            QueryIds::One(id) => vec![id],
        }
    }

    pub(crate) fn view(&self) -> IdsView<'_> {
        match self {
            QueryIds::Ids(ids) => IdsView::Ids(ids),
            QueryIds::Search(search) => IdsView::Search(search),
            QueryIds::One(id) => IdsView::Ids(std::slice::from_ref(id)),
        }
    }

    pub(crate) fn db_ids<Store: StorageData>(
        &self,
        db: &Transaction<Store>,
    ) -> Result<Vec<DbId>, DbError> {
        match self.view() {
            IdsView::Ids(ids) => {
                let mut db_ids = Vec::with_capacity(ids.len());

                for query_id in ids {
                    db_ids.push(db.db_id(query_id)?);
                }

                Ok(db_ids)
            }
            IdsView::Search(search_query) => search_query.search(db),
        }
    }
}

impl<T: Into<QueryId>> From<Vec<T>> for QueryIds {
    fn from(value: Vec<T>) -> Self {
        QueryIds::Ids(value.into_iter().map(|v| v.into()).collect())
    }
}

impl<T: Into<QueryId> + Clone> From<&Vec<T>> for QueryIds {
    fn from(value: &Vec<T>) -> Self {
        QueryIds::Ids(value.iter().map(|v| v.clone().into()).collect())
    }
}

impl<T: Into<QueryId> + Clone> From<&[T]> for QueryIds {
    fn from(value: &[T]) -> Self {
        QueryIds::Ids(value.iter().map(|v| v.clone().into()).collect())
    }
}

impl<T: Into<QueryId> + Clone, const N: usize> From<[T; N]> for QueryIds {
    fn from(value: [T; N]) -> Self {
        QueryIds::Ids(value.into_iter().map(|v| v.into()).collect())
    }
}

impl<T: Into<QueryId>> From<T> for QueryIds {
    fn from(value: T) -> Self {
        QueryIds::One(value.into())
    }
}

impl From<QueryResult> for QueryIds {
    fn from(value: QueryResult) -> Self {
        Self::from(&value)
    }
}

impl From<&QueryResult> for QueryIds {
    fn from(value: &QueryResult) -> Self {
        QueryIds::Ids(value.elements.iter().map(|e| QueryId::from(e.id)).collect())
    }
}

impl From<SearchQuery> for QueryIds {
    fn from(query: SearchQuery) -> Self {
        QueryIds::Search(query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbElement;
    use crate::DbId;
    use crate::query::search_query::SearchQueryAlgorithm;

    fn search() -> SearchQuery {
        SearchQuery {
            algorithm: SearchQueryAlgorithm::BreadthFirst,
            origin: QueryId::Id(DbId(0)),
            destination: QueryId::Id(DbId(0)),
            limit: 0,
            offset: 0,
            order_by: vec![],
            conditions: vec![],
            reverse: false,
        }
    }

    fn element(id: i64) -> DbElement {
        DbElement {
            id: DbId(id),
            from: DbId(0),
            to: DbId(0),
            values: vec![],
        }
    }

    mod query_ids {
        use super::*;

        #[test]
        #[allow(clippy::redundant_clone)]
        fn query_ids_clone_should_equal_original() {
            let ids = QueryIds::Ids(vec![QueryId::from(0)]);
            let search = QueryIds::Search(search());

            assert_eq!(ids.clone(), ids);
            assert_eq!(search.clone(), search);
        }

        #[test]
        fn query_ids_should_compare_by_variant_and_content() {
            assert_ne!(
                QueryIds::Ids(vec![QueryId::from(0)]),
                QueryIds::Ids(vec![QueryId::from(1)])
            );
            assert_ne!(QueryIds::Ids(vec![]), QueryIds::Search(search()));
        }

        #[test]
        fn query_ids_should_debug_print_the_variant() {
            assert!(format!("{:?}", QueryIds::Ids(vec![])).starts_with("Ids("));
            assert!(format!("{:?}", QueryIds::Search(search())).starts_with("Search("));
        }

        mod get_ids {
            use super::*;

            #[test]
            fn get_ids_search_should_return_empty() {
                assert_eq!(QueryIds::Search(search()).get_ids(), vec![]);
            }

            #[test]
            fn get_ids_should_return_the_ids() {
                let ids = vec![QueryId::from(1), QueryId::from("alias")];

                assert_eq!(QueryIds::Ids(ids.clone()).get_ids(), ids);
            }

            #[test]
            fn get_ids_empty_should_return_empty() {
                assert_eq!(QueryIds::Ids(vec![]).get_ids(), vec![]);
            }
        }

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_collections_should_convert_each_item() {
                    let expected = QueryIds::Ids(vec![QueryId::from(1), QueryId::from(2)]);

                    assert_eq!(QueryIds::from(vec![1, 2]), expected);
                    assert_eq!(QueryIds::from(&vec![1, 2]), expected);
                    assert_eq!(QueryIds::from([1, 2].as_slice()), expected);
                    assert_eq!(QueryIds::from([1, 2]), expected);
                    assert_eq!(QueryIds::from(vec![DbId(1), DbId(2)]), expected);
                    assert_eq!(
                        QueryIds::from([QueryId::from(1), QueryId::from(2)]),
                        expected
                    );
                }

                #[test]
                fn from_empty_collections_should_be_empty_ids() {
                    let empty: [i64; 0] = [];

                    assert_eq!(QueryIds::from(empty), QueryIds::Ids(vec![]));
                    assert_eq!(QueryIds::from(Vec::<i64>::new()), QueryIds::Ids(vec![]));
                    assert_eq!(QueryIds::from(empty.as_slice()), QueryIds::Ids(vec![]));
                }

                #[test]
                fn from_aliases_should_convert_to_alias_ids() {
                    let expected = QueryIds::Ids(vec![QueryId::from("a"), QueryId::from("b")]);

                    assert_eq!(QueryIds::from(vec!["a", "b"]), expected);
                    assert_eq!(QueryIds::from(["a", "b"]), expected);
                    assert_eq!(QueryIds::from(["a", "b"].as_slice()), expected);
                    assert_eq!(QueryIds::from(&vec!["a", "b"]), expected);
                }

                #[test]
                fn from_single_should_make_one_id() {
                    assert_eq!(QueryIds::from(1), QueryIds::One(QueryId::Id(DbId(1))));
                    assert_eq!(QueryIds::from(DbId(1)), QueryIds::One(QueryId::Id(DbId(1))));
                    assert_eq!(
                        QueryIds::from("alias"),
                        QueryIds::One(QueryId::Alias("alias".to_string()))
                    );
                    assert_eq!(
                        QueryIds::from("alias".to_string()),
                        QueryIds::One(QueryId::Alias("alias".to_string()))
                    );
                    assert_eq!(
                        QueryIds::from(&"alias".to_string()),
                        QueryIds::One(QueryId::Alias("alias".to_string()))
                    );
                }

                #[test]
                fn from_query_result_should_use_element_ids() {
                    let result = QueryResult {
                        result: 2,
                        elements: vec![element(3), element(-4)],
                    };
                    let expected = QueryIds::Ids(vec![QueryId::from(3), QueryId::from(-4)]);

                    assert_eq!(QueryIds::from(&result), expected);
                    assert_eq!(QueryIds::from(result), expected);
                }

                #[test]
                fn from_empty_query_result_should_be_empty_ids() {
                    assert_eq!(
                        QueryIds::from(QueryResult::default()),
                        QueryIds::Ids(vec![])
                    );
                }

                #[test]
                fn from_search_query_should_be_search() {
                    assert_eq!(QueryIds::from(search()), QueryIds::Search(search()));
                }
            }
        }
    }
}
