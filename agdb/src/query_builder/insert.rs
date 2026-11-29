use crate::Amend;
use crate::BitwiseOp;
use crate::DbType;
use crate::DbValue;
use crate::InsertAliasesQuery;
use crate::InsertEdgesQuery;
use crate::InsertNodesQuery;
use crate::InsertValuesQuery;
use crate::QueryIds;
use crate::query::query_aliases::QueryAliases;
use crate::query::query_values::MultiValues;
use crate::query::query_values::QueryValues;
use crate::query::query_values::SingleValues;
use crate::query_builder::insert_aliases::InsertAliases;
use crate::query_builder::insert_edge::InsertEdges;
use crate::query_builder::insert_index::InsertIndex;
use crate::query_builder::insert_nodes::InsertNodes;
use crate::query_builder::insert_values::InsertValues;
use crate::query_builder::insert_values::InsertValuesIds;

/// Insert builder for inserting various data
/// into the database.
pub struct Insert {}

impl Insert {
    /// Inserts aliases `names` into the database:
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().aliases("a").ids(1);
    /// QueryBuilder::insert().aliases(["a", "b"]).ids([1, 2]);
    /// ```
    pub fn aliases<T: Into<QueryAliases>>(self, names: T) -> InsertAliases {
        InsertAliases(InsertAliasesQuery {
            ids: QueryIds::Ids(vec![]),
            aliases: Into::<QueryAliases>::into(names).0,
        })
    }

    /// Inserts edges into the database:
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().edges().from(1);
    /// QueryBuilder::insert().edges().from([1, 2]);
    /// QueryBuilder::insert().edges().from(QueryBuilder::search().from(1).query());
    /// QueryBuilder::insert().edges().ids(-3);
    /// QueryBuilder::insert().edges().ids([-3, -4]);
    /// QueryBuilder::insert().edges().ids(QueryBuilder::search().from(1).where_().edge().query());
    /// ```
    pub fn edges(self) -> InsertEdges {
        InsertEdges(InsertEdgesQuery {
            from: QueryIds::Ids(vec![]),
            to: QueryIds::Ids(vec![]),
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(vec![]),
            each: false,
        })
    }

    /// Inserts `elem` into the database. The `elem`
    /// must implement (or derive) `DbType` that will
    /// provide the `DbId` to be inserted to and conversion
    /// to the values. If the ids() is `None` new node will
    /// be inserted. If the ids() is some it must point to
    /// valid element in the database and its values will be
    /// replaced.
    pub fn element<T: DbType + std::borrow::Borrow<T>>(self, elem: T) -> InsertValuesIds {
        InsertValuesIds(InsertValuesQuery {
            ids: QueryIds::Ids(vec![elem.db_id().unwrap_or_default()]),
            values: QueryValues::Multi(vec![elem.to_db_values()]),
            amend: Amend::None,
        })
    }

    /// Inserts the `elems` into the database. Each `elem`
    /// must implement (or derive) `DbType` that will
    /// provide the `DbId` to be inserted to and conversion
    /// to the values. If the ids() is `None` new nodes will
    /// be inserted. If the ids() is some it must point to
    /// valid elements in the database and their values will be
    /// replaced.
    pub fn elements<T: DbType>(self, elems: &[T]) -> InsertValuesIds {
        let mut ids = vec![];
        let mut values = vec![];
        ids.reserve(elems.len());
        values.reserve(elems.len());

        elems.iter().for_each(|v| {
            ids.push(v.db_id().unwrap_or_default());
            values.push(v.to_db_values());
        });

        InsertValuesIds(InsertValuesQuery {
            ids: QueryIds::Ids(ids),
            values: QueryValues::Multi(values),
            amend: Amend::None,
        })
    }

    /// Key to index on all elements in the database.
    pub fn index<T: Into<DbValue>>(self, key: T) -> InsertIndex {
        InsertIndex(key.into())
    }

    /// Inserts nodes into the database:
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().nodes().count(1);
    /// QueryBuilder::insert().nodes().aliases("a");
    /// QueryBuilder::insert().nodes().aliases(["a", "b"]);
    /// QueryBuilder::insert().nodes().ids(1);
    /// QueryBuilder::insert().nodes().ids([1, 2]);
    /// QueryBuilder::insert().nodes().ids("a");
    /// QueryBuilder::insert().nodes().ids(["a", "b"]);
    /// QueryBuilder::insert().nodes().ids(QueryBuilder::search().from(1).query());
    /// QueryBuilder::insert().nodes().values([[("k", 1).into()]]);
    /// ```
    pub fn nodes(self) -> InsertNodes {
        InsertNodes(InsertNodesQuery {
            count: 0,
            values: QueryValues::Single(vec![]),
            aliases: vec![],
            ids: QueryIds::Ids(vec![]),
        })
    }

    /// Inserts or updates list of lists `key_values` into the database.
    /// Each item in the list represents a list of key-value pairs to
    /// be inserted into database elements identified by ids in the next step.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().values([[("k", 1).into()]]).ids(1);
    /// QueryBuilder::insert().values([[("k", 1).into()], [("k", 2).into()]]).ids([1, 2]);
    /// QueryBuilder::insert().values([[("k", 1).into()]]).ids(QueryBuilder::search().from(1).query());
    /// ```
    pub fn values<T: Into<MultiValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Multi(Into::<MultiValues>::into(key_values).0),
            amend: Amend::None,
        })
    }

    /// Inserts or updates list of `key_values` into the database.
    /// The list represents a list of key-value pairs to be inserted
    /// into every database elements identified by ids in the next step.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().values_uniform([("k", 1).into()]).ids(1);
    /// QueryBuilder::insert().values_uniform([("k", 1).into()]).ids([1, 2]);
    /// QueryBuilder::insert().values_uniform([("k", 1).into()]).ids(QueryBuilder::search().from(1).query());
    /// ```
    pub fn values_uniform<T: Into<SingleValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(Into::<SingleValues>::into(key_values).0),
            amend: Amend::None,
        })
    }

    /// Amends (adds to / increments / appends) list of lists `key_values`
    /// on existing elements. Each item in the list represents a list of
    /// key-value pairs whose values will be added to existing values.
    /// For numerics this is addition, for strings concatenation,
    /// for vec types extension. If a key does not exist, it is inserted.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().amend([[("counter", 5).into()]]).ids(1);
    /// QueryBuilder::insert().amend([[("counter", 5).into()], [("counter", 10).into()]]).ids([1, 2]);
    /// ```
    pub fn amend<T: Into<MultiValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Multi(Into::<MultiValues>::into(key_values).0),
            amend: Amend::Add,
        })
    }

    /// Amends (adds to / increments / appends) a single list of `key_values`
    /// uniformly on all target elements.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().amend_uniform([("counter", 5).into()]).ids(1);
    /// QueryBuilder::insert().amend_uniform([("counter", 5).into()]).ids([1, 2]);
    /// ```
    pub fn amend_uniform<T: Into<SingleValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(Into::<SingleValues>::into(key_values).0),
            amend: Amend::Add,
        })
    }

    /// Amends (bitwise AND) list of lists `key_values` on existing elements.
    /// For integers (`i64`, `u64`) and bytes the bitwise op is applied directly.
    /// Other types fall back to add semantics. If a key does not exist, it is inserted.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().amend_and([[("flags", 0b1010_u64).into()]]).ids(1);
    /// ```
    pub fn amend_and<T: Into<MultiValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Multi(Into::<MultiValues>::into(key_values).0),
            amend: Amend::AddBitwise(BitwiseOp::And),
        })
    }

    /// Amends (bitwise AND) a single list of `key_values` uniformly
    /// on all target elements. For integers (`i64`, `u64`) and bytes the bitwise op is
    /// applied directly. Other types fall back to add semantics. If a key does not exist,
    /// it is inserted.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().amend_and_uniform([("flags", 0b1010_u64).into()]).ids(1);
    /// ```
    pub fn amend_and_uniform<T: Into<SingleValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(Into::<SingleValues>::into(key_values).0),
            amend: Amend::AddBitwise(BitwiseOp::And),
        })
    }

    /// Amends (bitwise OR) list of lists `key_values` on existing elements.
    /// For integers (`i64`, `u64`) and bytes the bitwise op is applied directly.
    /// Other types fall back to add semantics. If a key does not exist, it is inserted.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().amend_or([[("flags", 0b1010_u64).into()]]).ids(1);
    /// ```
    pub fn amend_or<T: Into<MultiValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Multi(Into::<MultiValues>::into(key_values).0),
            amend: Amend::AddBitwise(BitwiseOp::Or),
        })
    }

    /// Amends (bitwise OR) a single list of `key_values` uniformly
    /// on all target elements. For integers (`i64`, `u64`) and bytes the bitwise op is applied directly.
    /// Other types fall back to add semantics. If a key does not exist, it is inserted.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().amend_or_uniform([("flags", 0b1010_u64).into()]).ids(1);
    /// ```
    pub fn amend_or_uniform<T: Into<SingleValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(Into::<SingleValues>::into(key_values).0),
            amend: Amend::AddBitwise(BitwiseOp::Or),
        })
    }

    /// Amends (bitwise XOR) list of lists `key_values` on existing elements.
    /// For integers (`i64`, `u64`) and bytes the bitwise op is applied directly.
    /// Other types fall back to add semantics. If a key does not exist, it is inserted.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().amend_xor([[("flags", 0b1010_u64).into()]]).ids(1);
    /// ```
    pub fn amend_xor<T: Into<MultiValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Multi(Into::<MultiValues>::into(key_values).0),
            amend: Amend::AddBitwise(BitwiseOp::Xor),
        })
    }

    /// Amends (bitwise XOR) a single list of `key_values` uniformly
    /// on all target elements. For integers (`i64`, `u64`) and bytes the bitwise op is applied directly.
    /// Other types fall back to add semantics. If a key does not exist, it is inserted.
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().amend_xor_uniform([("flags", 0b1010_u64).into()]).ids(1);
    /// ```
    pub fn amend_xor_uniform<T: Into<SingleValues>>(self, key_values: T) -> InsertValues {
        InsertValues(InsertValuesQuery {
            ids: QueryIds::Ids(vec![]),
            values: QueryValues::Single(Into::<SingleValues>::into(key_values).0),
            amend: Amend::AddBitwise(BitwiseOp::Xor),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbId;
    use crate::DbMemory;
    use crate::QueryBuilder;
    use crate::QueryResult;
    use crate::query_builder::test_helpers::*;

    fn kv(k: &str, v: i64) -> crate::DbKeyValue {
        (k, v).into()
    }

    fn values_query(values: QueryValues, amend: Amend) -> InsertValuesQuery {
        InsertValuesQuery {
            ids: QueryIds::Ids(vec![1.into()]),
            values,
            amend,
        }
    }

    mod insert {
        use super::*;

        mod aliases {
            use super::*;

            #[test]
            fn aliases_should_build_insert_aliases_query() {
                let query = QueryBuilder::insert()
                    .aliases(["a", "b"])
                    .ids([1, 2])
                    .query();

                assert_eq!(
                    query,
                    InsertAliasesQuery {
                        ids: QueryIds::Ids(vec![1.into(), 2.into()]),
                        aliases: vec!["a".into(), "b".into()],
                    }
                );
            }

            #[test]
            fn aliases_empty_should_build_empty_aliases() {
                let query = QueryBuilder::insert()
                    .aliases(Vec::<String>::new())
                    .ids(Vec::<i64>::new())
                    .query();

                assert!(query.aliases.is_empty());
            }
        }

        mod edges {
            use super::*;

            #[test]
            fn edges_should_start_with_empty_edges_query() {
                assert_eq!(
                    QueryBuilder::insert().edges().0,
                    InsertEdgesQuery {
                        from: QueryIds::Ids(vec![]),
                        to: QueryIds::Ids(vec![]),
                        ids: QueryIds::Ids(vec![]),
                        values: QueryValues::Single(vec![]),
                        each: false,
                    }
                );
            }
        }

        mod element {
            use super::*;

            #[test]
            fn element_should_insert_values_of_the_element_by_its_id() {
                let query = QueryBuilder::insert()
                    .element(Elem { id: Some(5), k: 7 })
                    .query();

                assert_eq!(
                    query,
                    InsertValuesQuery {
                        ids: QueryIds::Ids(vec![5.into()]),
                        values: QueryValues::Multi(vec![vec![kv("k", 7)]]),
                        amend: Amend::None,
                    }
                );
            }

            #[test]
            fn element_without_id_should_use_zero_id() {
                let query = QueryBuilder::insert()
                    .element(Elem { id: None, k: 7 })
                    .query();

                assert_eq!(query.ids, QueryIds::Ids(vec![0.into()]));
            }

            #[test]
            fn element_should_insert_a_new_node_and_read_back() {
                let db = DbMemory::new("insert_element").unwrap();

                let inserted = db
                    .exec_mut(
                        QueryBuilder::insert()
                            .element(Elem { id: None, k: 7 })
                            .query(),
                    )
                    .unwrap();
                let result = db
                    .exec(QueryBuilder::select().ids(inserted.ids()[0].0).query())
                    .unwrap();

                let elems: Vec<Elem> = result.try_into().unwrap();
                assert_eq!(elems, vec![Elem { id: Some(1), k: 7 }]);
            }

            #[test]
            fn element_of_wrong_value_type_should_fail_to_read_back() {
                let db = DbMemory::new("insert_element_type").unwrap();
                db.exec_mut(
                    QueryBuilder::insert()
                        .values([[("k", "text").into()]])
                        .ids(0)
                        .query(),
                )
                .unwrap();

                let result = db.exec(QueryBuilder::select().ids(1).query()).unwrap();

                let elems: Result<Vec<Elem>, _> = result.try_into();
                assert!(elems.is_err());
            }
        }

        mod elements {
            use super::*;

            #[test]
            fn elements_should_insert_values_of_all_elements() {
                let query = QueryBuilder::insert()
                    .elements(&[Elem { id: Some(1), k: 1 }, Elem { id: None, k: 2 }])
                    .query();

                assert_eq!(
                    query,
                    InsertValuesQuery {
                        ids: QueryIds::Ids(vec![1.into(), 0.into()]),
                        values: QueryValues::Multi(vec![vec![kv("k", 1)], vec![kv("k", 2)]]),
                        amend: Amend::None,
                    }
                );
            }

            #[test]
            fn elements_empty_should_insert_nothing() {
                let query = QueryBuilder::insert().elements::<Elem>(&[]).query();

                assert_eq!(query.ids, QueryIds::Ids(vec![]));
                assert_eq!(query.values, QueryValues::Multi(vec![]));
            }
        }

        mod index {
            use super::*;

            #[test]
            fn index_should_build_insert_index_query() {
                assert_eq!(
                    QueryBuilder::insert().index("k").query(),
                    crate::InsertIndexQuery("k".into())
                );
                assert_eq!(
                    QueryBuilder::insert().index(1).query(),
                    crate::InsertIndexQuery(1.into())
                );
            }
        }

        mod nodes {
            use super::*;

            #[test]
            fn nodes_should_start_with_empty_nodes_query() {
                assert_eq!(
                    QueryBuilder::insert().nodes().0,
                    InsertNodesQuery {
                        count: 0,
                        values: QueryValues::Single(vec![]),
                        aliases: vec![],
                        ids: QueryIds::Ids(vec![]),
                    }
                );
            }
        }

        mod values {
            use super::*;

            #[test]
            fn values_should_set_multi_values_without_amend() {
                let query = QueryBuilder::insert()
                    .values([[("k", 1).into()], [("k", 2).into()]])
                    .ids([1, 2])
                    .query();

                assert_eq!(
                    query,
                    InsertValuesQuery {
                        ids: QueryIds::Ids(vec![1.into(), 2.into()]),
                        values: QueryValues::Multi(vec![vec![kv("k", 1)], vec![kv("k", 2)]]),
                        amend: Amend::None,
                    }
                );
            }

            #[test]
            fn values_should_insert_and_overwrite_on_every_storage() {
                let query = QueryBuilder::insert()
                    .values([[("k", 10).into()]])
                    .ids("a")
                    .query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 1);
                let all: QueryResult = after[0].clone().unwrap();
                assert_eq!(all.elements[0].id, DbId(1));
                assert_eq!(all.elements[0].values, vec![kv("k", 10)]);
            }
        }

        mod values_uniform {
            use super::*;

            #[test]
            fn values_uniform_should_set_single_values_without_amend() {
                let query = QueryBuilder::insert()
                    .values_uniform([("k", 1).into()])
                    .ids([1, 2])
                    .query();

                assert_eq!(
                    query,
                    InsertValuesQuery {
                        ids: QueryIds::Ids(vec![1.into(), 2.into()]),
                        values: QueryValues::Single(vec![kv("k", 1)]),
                        amend: Amend::None,
                    }
                );
            }
        }

        mod amend {
            use super::*;

            #[test]
            fn amend_should_set_multi_values_with_add() {
                let query = QueryBuilder::insert()
                    .amend([[("k", 1).into()]])
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    values_query(QueryValues::Multi(vec![vec![kv("k", 1)]]), Amend::Add)
                );
            }

            #[test]
            fn amend_should_add_to_existing_values_on_every_storage() {
                let query = QueryBuilder::insert()
                    .amend([[("k", 5).into()]])
                    .ids("a")
                    .query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 1);
                assert_eq!(
                    after[0].clone().unwrap().elements[0].values,
                    vec![kv("k", 6)]
                );
            }
        }

        mod amend_uniform {
            use super::*;

            #[test]
            fn amend_uniform_should_set_single_values_with_add() {
                let query = QueryBuilder::insert()
                    .amend_uniform([("k", 1).into()])
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    values_query(QueryValues::Single(vec![kv("k", 1)]), Amend::Add)
                );
            }
        }

        mod amend_and {
            use super::*;

            #[test]
            fn amend_and_should_set_multi_values_with_bitwise_and() {
                let query = QueryBuilder::insert()
                    .amend_and([[("k", 1).into()]])
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    values_query(
                        QueryValues::Multi(vec![vec![kv("k", 1)]]),
                        Amend::AddBitwise(BitwiseOp::And)
                    )
                );
            }
        }

        mod amend_and_uniform {
            use super::*;

            #[test]
            fn amend_and_uniform_should_set_single_values_with_bitwise_and() {
                let query = QueryBuilder::insert()
                    .amend_and_uniform([("k", 1).into()])
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    values_query(
                        QueryValues::Single(vec![kv("k", 1)]),
                        Amend::AddBitwise(BitwiseOp::And)
                    )
                );
            }
        }

        mod amend_or {
            use super::*;

            #[test]
            fn amend_or_should_set_multi_values_with_bitwise_or() {
                let query = QueryBuilder::insert()
                    .amend_or([[("k", 1).into()]])
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    values_query(
                        QueryValues::Multi(vec![vec![kv("k", 1)]]),
                        Amend::AddBitwise(BitwiseOp::Or)
                    )
                );
            }
        }

        mod amend_or_uniform {
            use super::*;

            #[test]
            fn amend_or_uniform_should_set_single_values_with_bitwise_or() {
                let query = QueryBuilder::insert()
                    .amend_or_uniform([("k", 1).into()])
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    values_query(
                        QueryValues::Single(vec![kv("k", 1)]),
                        Amend::AddBitwise(BitwiseOp::Or)
                    )
                );
            }
        }

        mod amend_xor {
            use super::*;

            #[test]
            fn amend_xor_should_set_multi_values_with_bitwise_xor() {
                let query = QueryBuilder::insert()
                    .amend_xor([[("k", 1).into()]])
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    values_query(
                        QueryValues::Multi(vec![vec![kv("k", 1)]]),
                        Amend::AddBitwise(BitwiseOp::Xor)
                    )
                );
            }
        }

        mod amend_xor_uniform {
            use super::*;

            #[test]
            fn amend_xor_uniform_should_set_single_values_with_bitwise_xor() {
                let query = QueryBuilder::insert()
                    .amend_xor_uniform([("k", 1).into()])
                    .ids(1)
                    .query();

                assert_eq!(
                    query,
                    values_query(
                        QueryValues::Single(vec![kv("k", 1)]),
                        Amend::AddBitwise(BitwiseOp::Xor)
                    )
                );
            }
        }
    }
}
