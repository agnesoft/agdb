use crate::Amend;
use crate::BitwiseOp;
use crate::DbValue;
use crate::InsertValuesQuery;
use crate::QueryIds;
use crate::RemoveAliasesQuery;
use crate::RemoveQuery;
use crate::RemoveValuesQuery;
use crate::SearchQuery;
use crate::SelectValuesQuery;
use crate::db::db_value::DbValues;
use crate::query::query_aliases::QueryAliases;
use crate::query::query_values::MultiValues;
use crate::query::query_values::QueryValues;
use crate::query::query_values::SingleValues;
use crate::query_builder::insert_values::InsertValues;
use crate::query_builder::remove_aliases::RemoveAliases;
use crate::query_builder::remove_ids::RemoveIds;
use crate::query_builder::remove_index::RemoveIndex;
use crate::query_builder::remove_values::RemoveValues;
use crate::query_builder::search::Search;

/// Remove builder to choose what to delete from the database.
pub struct Remove {}

impl Remove {
    /// List of aliases to delete from the database. It is not an error
    /// if any of the aliases does not exist in the database.
    pub fn aliases<T: Into<QueryAliases>>(self, names: T) -> RemoveAliases {
        RemoveAliases(RemoveAliasesQuery(Into::<QueryAliases>::into(names).0))
    }

    /// Id, list of ids or search of the database elements to delete
    /// from the database.
    ///
    /// NOTE: all properties (key-value pairs) associated
    /// with the elements will be also deleted. If deleting nodes its outgoing
    /// and incoming edges will also be deleted along with their properties.
    ///
    /// It is not an error if not all of the ids exist in the database.
    pub fn ids<T: Into<QueryIds>>(self, ids: T) -> RemoveIds {
        RemoveIds(RemoveQuery(ids.into()))
    }

    /// Index to be removed from the database.
    pub fn index<T: Into<DbValue>>(self, key: T) -> RemoveIndex {
        RemoveIndex(key.into())
    }

    /// Remove the elements found using the search query.
    /// Equivalent to `ids(QueryIds::Search(search)/*...*/)`.
    pub fn search(self) -> Search<RemoveQuery> {
        Search(RemoveQuery(QueryIds::Search(SearchQuery::new())))
    }

    /// List of keys to delete from ids selected in the next step. It is not an
    /// error if not all of the keys exist on the elements.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().values("k").ids(1);
    /// QueryBuilder::remove().values("k").ids([1, 2]);
    /// QueryBuilder::remove().values("k").ids(QueryBuilder::search().from(1).query());
    /// ```
    pub fn values<T: Into<DbValues>>(self, keys: T) -> RemoveValues {
        RemoveValues(RemoveValuesQuery(SelectValuesQuery {
            keys: Into::<DbValues>::into(keys).0,
            ids: QueryIds::Ids(vec![]),
        }))
    }

    /// Amend-remove (decrement / remove-from) list of lists `key_values`
    /// on existing elements. For numerics this subtracts, for strings removes
    /// all occurrences, for vec types removes first occurrence of each element.
    /// If a key does not exist on the element, it is silently skipped.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().amend([[("counter", 5).into()]]).ids(1);
    /// QueryBuilder::remove().amend([[("tags", vec!["old"]).into()]]).ids(1);
    /// ```
    pub fn amend<T: Into<MultiValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Multi(Into::<MultiValues>::into(key_values).0),
            amend: Amend::Remove,
        })
    }

    /// Amend-remove uniformly: applies the same remove operation
    /// to all target elements.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().amend_uniform([("counter", 5).into()]).ids(1);
    /// QueryBuilder::remove().amend_uniform([("counter", 5).into()]).ids([1, 2]);
    /// ```
    pub fn amend_uniform<T: Into<SingleValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(Into::<SingleValues>::into(key_values).0),
            amend: Amend::Remove,
        })
    }

    /// Amends (bitwise OR) list of lists `key_values` on existing elements.
    /// For integers (`i64`, `u64`) and bytes the bitwise op is applied directly.
    /// Other types fall back to remove semantics. If a key does not exist, it is a no-op.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().amend_or([[("flags", 0b1010_u64).into()]]).ids(1);
    /// ```
    pub fn amend_or<T: Into<MultiValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Multi(Into::<MultiValues>::into(key_values).0),
            amend: Amend::RemoveBitwise(BitwiseOp::Or),
        })
    }

    /// Amends (bitwise OR) a single list of `key_values` uniformly
    /// on all target elements. For integers (`i64`, `u64`) and bytes the bitwise op is
    /// applied directly. Other types fall back to remove semantics.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().amend_or_uniform([("flags", 0b1010_u64).into()]).ids(1);
    /// ```
    pub fn amend_or_uniform<T: Into<SingleValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(Into::<SingleValues>::into(key_values).0),
            amend: Amend::RemoveBitwise(BitwiseOp::Or),
        })
    }

    /// Amends (bitwise AND) list of lists `key_values` on existing elements.
    /// For integers (`i64`, `u64`) and bytes the bitwise op is applied directly.
    /// Other types fall back to remove semantics. If a key does not exist, it is a no-op.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().amend_and([[("flags", 0b1010_u64).into()]]).ids(1);
    /// ```
    pub fn amend_and<T: Into<MultiValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Multi(Into::<MultiValues>::into(key_values).0),
            amend: Amend::RemoveBitwise(BitwiseOp::And),
        })
    }

    /// Amends (bitwise AND) a single list of `key_values` uniformly
    /// on all target elements. For integers (`i64`, `u64`) and bytes the bitwise op is
    /// applied directly. Other types fall back to remove semantics.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().amend_and_uniform([("flags", 0b1010_u64).into()]).ids(1);
    /// ```
    pub fn amend_and_uniform<T: Into<SingleValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(Into::<SingleValues>::into(key_values).0),
            amend: Amend::RemoveBitwise(BitwiseOp::And),
        })
    }

    /// Amends (bitwise XOR) list of lists `key_values` on existing elements.
    /// For integers (`i64`, `u64`) and bytes the bitwise op is applied directly.
    /// Other types fall back to remove semantics. If a key does not exist, it is a no-op.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().amend_xor([[("flags", 0b1010_u64).into()]]).ids(1);
    /// ```
    pub fn amend_xor<T: Into<MultiValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Multi(Into::<MultiValues>::into(key_values).0),
            amend: Amend::RemoveBitwise(BitwiseOp::Xor),
        })
    }

    /// Amends (bitwise XOR) a single list of `key_values` uniformly
    /// on all target elements. For integers (`i64`, `u64`) and bytes the bitwise op is
    /// applied directly. Other types fall back to remove semantics.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().amend_xor_uniform([("flags", 0b1010_u64).into()]).ids(1);
    /// ```
    pub fn amend_xor_uniform<T: Into<SingleValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(Into::<SingleValues>::into(key_values).0),
            amend: Amend::RemoveBitwise(BitwiseOp::Xor),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbKeyValue;
    use crate::QueryBuilder;
    use crate::RemoveIndexQuery;
    use crate::SelectValuesQuery;
    use crate::query_builder::test_helpers::*;

    fn kv(v: i64) -> Vec<DbKeyValue> {
        vec![("k", v).into()]
    }

    fn amended(values: QueryValues, amend: Amend) -> InsertValuesQuery {
        InsertValuesQuery {
            ids: QueryIds::Ids(vec![1.into()]),
            values,
            amend,
        }
    }

    mod remove {
        use super::*;

        mod aliases {
            use super::*;

            #[test]
            fn aliases_should_build_remove_aliases_query() {
                assert_eq!(
                    QueryBuilder::remove().aliases(["a", "b"]).query(),
                    RemoveAliasesQuery(vec!["a".into(), "b".into()])
                );
            }

            #[test]
            fn aliases_should_remove_aliases_on_every_storage() {
                let query = QueryBuilder::remove().aliases(["a", "missing"]).query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 1);
                assert_eq!(after[1].clone().unwrap().result, 2);
            }
        }

        mod ids {
            use super::*;

            #[test]
            fn ids_should_build_remove_query() {
                assert_eq!(
                    QueryBuilder::remove().ids([1, 2]).query(),
                    RemoveQuery(QueryIds::Ids(vec![1.into(), 2.into()]))
                );
            }

            #[test]
            fn ids_should_remove_elements_on_every_storage() {
                let query = QueryBuilder::remove().ids(["a", "missing"]).query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 1);
                assert_eq!(after[0].clone().unwrap().elements.len(), 3);
            }
        }

        mod index {
            use super::*;

            #[test]
            fn index_should_build_remove_index_query() {
                assert_eq!(
                    QueryBuilder::remove().index("k").query(),
                    RemoveIndexQuery("k".into())
                );
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_should_use_a_search_query_as_ids() {
                let query = QueryBuilder::remove().search().from("a").query();

                assert_eq!(
                    query,
                    RemoveQuery(QueryIds::Search(QueryBuilder::search().from("a").query()))
                );
            }

            #[test]
            fn search_should_remove_found_elements_on_every_storage() {
                let query = QueryBuilder::remove()
                    .search()
                    .from("a")
                    .where_()
                    .edge()
                    .query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 3);
                assert_eq!(after[0].clone().unwrap().elements.len(), 3);
            }
        }

        mod values {
            use super::*;

            #[test]
            fn values_should_build_remove_values_query() {
                assert_eq!(
                    QueryBuilder::remove().values(["k", "l"]).ids(1).query(),
                    RemoveValuesQuery(SelectValuesQuery {
                        keys: vec!["k".into(), "l".into()],
                        ids: QueryIds::Ids(vec![1.into()]),
                    })
                );
            }
        }

        mod amend {
            use super::*;

            #[test]
            fn amend_should_set_multi_values_with_remove() {
                let query = QueryBuilder::remove().amend([kv(1)]).ids(1).query();

                assert_eq!(
                    query,
                    amended(QueryValues::Multi(vec![kv(1)]), Amend::Remove)
                );
            }

            #[test]
            fn amend_should_subtract_on_every_storage() {
                let query = QueryBuilder::remove().amend([kv(1)]).ids("b").query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 1);
                assert_eq!(
                    after[0].clone().unwrap().elements[1].values[0],
                    ("k", 1).into()
                );
            }
        }

        mod amend_uniform {
            use super::*;

            #[test]
            fn amend_uniform_should_set_single_values_with_remove() {
                let query = QueryBuilder::remove().amend_uniform(kv(1)).ids(1).query();

                assert_eq!(query, amended(QueryValues::Single(kv(1)), Amend::Remove));
            }
        }

        mod amend_or {
            use super::*;

            #[test]
            fn amend_or_should_set_multi_values_with_bitwise_or_remove() {
                let query = QueryBuilder::remove().amend_or([kv(1)]).ids(1).query();

                assert_eq!(
                    query,
                    amended(
                        QueryValues::Multi(vec![kv(1)]),
                        Amend::RemoveBitwise(BitwiseOp::Or)
                    )
                );
            }
        }

        mod amend_or_uniform {
            use super::*;

            #[test]
            fn amend_or_uniform_should_set_single_values_with_bitwise_or_remove() {
                let query = QueryBuilder::remove()
                    .amend_or_uniform(kv(1))
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    amended(
                        QueryValues::Single(kv(1)),
                        Amend::RemoveBitwise(BitwiseOp::Or)
                    )
                );
            }
        }

        mod amend_and {
            use super::*;

            #[test]
            fn amend_and_should_set_multi_values_with_bitwise_and_remove() {
                let query = QueryBuilder::remove().amend_and([kv(1)]).ids(1).query();

                assert_eq!(
                    query,
                    amended(
                        QueryValues::Multi(vec![kv(1)]),
                        Amend::RemoveBitwise(BitwiseOp::And)
                    )
                );
            }
        }

        mod amend_and_uniform {
            use super::*;

            #[test]
            fn amend_and_uniform_should_set_single_values_with_bitwise_and_remove() {
                let query = QueryBuilder::remove()
                    .amend_and_uniform(kv(1))
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    amended(
                        QueryValues::Single(kv(1)),
                        Amend::RemoveBitwise(BitwiseOp::And)
                    )
                );
            }
        }

        mod amend_xor {
            use super::*;

            #[test]
            fn amend_xor_should_set_multi_values_with_bitwise_xor_remove() {
                let query = QueryBuilder::remove().amend_xor([kv(1)]).ids(1).query();

                assert_eq!(
                    query,
                    amended(
                        QueryValues::Multi(vec![kv(1)]),
                        Amend::RemoveBitwise(BitwiseOp::Xor)
                    )
                );
            }
        }

        mod amend_xor_uniform {
            use super::*;

            #[test]
            fn amend_xor_uniform_should_set_single_values_with_bitwise_xor_remove() {
                let query = QueryBuilder::remove()
                    .amend_xor_uniform(kv(1))
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    amended(
                        QueryValues::Single(kv(1)),
                        Amend::RemoveBitwise(BitwiseOp::Xor)
                    )
                );
            }
        }
    }
}
