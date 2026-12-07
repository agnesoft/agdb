use crate::InsertNodesQuery;
use crate::QueryIds;
use crate::query::query_aliases::QueryAliases;
use crate::query::query_values::MultiValues;
use crate::query::query_values::QueryValues;
use crate::query::query_values::SingleValues;

/// Insert nodes builder to add aliases or count
/// or values.
pub struct InsertNodes(pub InsertNodesQuery);

/// Insert nodes builder to add values.
pub struct InsertNodesAliases(pub InsertNodesQuery);

/// Insert nodes builder to add uniform values.
pub struct InsertNodesCount(pub InsertNodesQuery);

/// Insert nodes builder to add aliases or count
/// or values.
pub struct InsertNodesIds(pub InsertNodesQuery);

/// Final builder that lets you create
/// an actual query object.
pub struct InsertNodesValues(pub InsertNodesQuery);

impl InsertNodesAliases {
    /// Returns the built `InsertNodesQuery` object.
    pub fn query(self) -> InsertNodesQuery {
        self.0
    }

    /// List of lists of `key_values` to be inserted into the aliased nodes.
    /// The number of lists must be the same as number of aliases.
    pub fn values<T: Into<MultiValues>>(mut self, key_values: T) -> InsertNodesValues {
        self.0.values = QueryValues::Multi(Into::<MultiValues>::into(key_values).0);

        InsertNodesValues(self.0)
    }

    /// List of `key_values` to be inserted into the all nodes that are being created.
    pub fn values_uniform<T: Into<SingleValues>>(mut self, key_values: T) -> InsertNodesValues {
        self.0.values = QueryValues::Single(Into::<SingleValues>::into(key_values).0);

        InsertNodesValues(self.0)
    }
}

impl InsertNodesCount {
    /// Returns the built `InsertNodesQuery` object.
    pub fn query(self) -> InsertNodesQuery {
        self.0
    }

    /// List of `key_values` to be inserted into the all nodes that are being created.
    pub fn values_uniform<T: Into<SingleValues>>(mut self, key_values: T) -> InsertNodesValues {
        self.0.values = QueryValues::Single(Into::<SingleValues>::into(key_values).0);

        InsertNodesValues(self.0)
    }
}

impl InsertNodesValues {
    /// Returns the built `InsertNodesQuery` object.
    pub fn query(self) -> InsertNodesQuery {
        self.0
    }
}

impl InsertNodes {
    /// A list of `names` of the inserted nodes that will work as aliases
    /// instead of the numerical ids.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().nodes().aliases("a").query();
    /// QueryBuilder::insert().nodes().aliases("a").values([[("k", 1).into()]]);
    /// QueryBuilder::insert().nodes().aliases("a").values_uniform([("k", 1).into()]);
    /// ```
    pub fn aliases<T: Into<QueryAliases>>(mut self, names: T) -> InsertNodesAliases {
        self.0.aliases = Into::<QueryAliases>::into(names).0;

        InsertNodesAliases(self.0)
    }

    /// Number of nodes to insert.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().nodes().count(1).query();
    /// QueryBuilder::insert().nodes().count(1).values_uniform([("k", 1).into()]);
    /// ```
    pub fn count(mut self, num: u64) -> InsertNodesCount {
        self.0.count = num;

        InsertNodesCount(self.0)
    }

    /// Optional ids of nodes (can be a search sub-query) to
    /// be inserted or updated. If the list is empty the nodes
    /// will be inserted. If the list is not empty all ids must
    /// exist in the database and will be updated instead.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().nodes().ids(1);
    /// QueryBuilder::insert().nodes().ids(1).aliases("a");
    /// QueryBuilder::insert().nodes().ids(1).count(1);
    /// QueryBuilder::insert().nodes().ids(1).values([[("k", 1).into()]]);
    /// ```
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> InsertNodesIds {
        self.0.ids = ids.into();

        InsertNodesIds(self.0)
    }

    /// List of lists of `key_values` to be inserted into the nodes. The number of lists
    /// will be the number of created nodes.
    pub fn values<T: Into<MultiValues>>(mut self, key_values: T) -> InsertNodesValues {
        self.0.values = QueryValues::Multi(Into::<MultiValues>::into(key_values).0);

        InsertNodesValues(self.0)
    }
}

impl InsertNodesIds {
    /// A list of `names` of the inserted nodes that will work as aliases
    /// instead of the numerical ids.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().nodes().aliases("a").query();
    /// QueryBuilder::insert().nodes().aliases("a").values([[("k", 1).into()]]);
    /// QueryBuilder::insert().nodes().aliases("a").values_uniform([("k", 1).into()]);
    /// ```
    pub fn aliases<T: Into<QueryAliases>>(mut self, names: T) -> InsertNodesAliases {
        self.0.aliases = Into::<QueryAliases>::into(names).0;

        InsertNodesAliases(self.0)
    }

    /// Number of nodes to insert.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().nodes().count(1).query();
    /// QueryBuilder::insert().nodes().count(1).values_uniform([("k", 1).into()]);
    /// ```
    pub fn count(mut self, num: u64) -> InsertNodesCount {
        self.0.count = num;

        InsertNodesCount(self.0)
    }

    /// List of lists of `key_values` to be inserted into the nodes. The number of lists
    /// will be the number of created nodes.
    pub fn values<T: Into<MultiValues>>(mut self, key_values: T) -> InsertNodesValues {
        self.0.values = QueryValues::Multi(Into::<MultiValues>::into(key_values).0);

        InsertNodesValues(self.0)
    }

    /// List of `key_values` to be inserted into the all nodes that are being created or
    /// updated.
    pub fn values_uniform<T: Into<SingleValues>>(mut self, key_values: T) -> InsertNodesValues {
        self.0.values = QueryValues::Single(Into::<SingleValues>::into(key_values).0);

        InsertNodesValues(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbKeyValue;
    use crate::QueryBuilder;
    use crate::query_builder::test_helpers::*;

    fn kv(v: i64) -> Vec<DbKeyValue> {
        vec![("k", v).into()]
    }

    fn nodes(count: u64, values: QueryValues, aliases: &[&str], ids: &[i64]) -> InsertNodesQuery {
        InsertNodesQuery {
            count,
            values,
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            ids: QueryIds::from(ids),
        }
    }

    mod insert_nodes {
        use super::*;

        mod aliases {
            use super::*;

            #[test]
            fn aliases_should_set_aliases() {
                let query = QueryBuilder::insert().nodes().aliases(["x", "y"]).query();

                assert_eq!(
                    query,
                    nodes(0, QueryValues::Single(vec![]), &["x", "y"], &[])
                );
            }
        }

        mod count {
            use super::*;

            #[test]
            fn count_should_set_count() {
                let query = QueryBuilder::insert().nodes().count(3).query();

                assert_eq!(query, nodes(3, QueryValues::Single(vec![]), &[], &[]));
            }

            #[test]
            fn count_should_insert_nodes_on_every_storage() {
                let query = QueryBuilder::insert().nodes().count(3).query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 3);
                assert_eq!(after[0].clone().unwrap().elements.len(), 9);
            }

            #[test]
            fn count_zero_should_insert_nothing_on_every_storage() {
                let query = QueryBuilder::insert().nodes().count(0).query();

                let (outcome, _) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 0);
            }
        }

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_existing_nodes() {
                let query = QueryBuilder::insert()
                    .nodes()
                    .ids([1, 2])
                    .values([kv(1), kv(2)])
                    .query();

                assert_eq!(
                    query,
                    nodes(0, QueryValues::Multi(vec![kv(1), kv(2)]), &[], &[1, 2])
                );
            }
        }

        mod values {
            use super::*;

            #[test]
            fn values_should_set_multi_values() {
                let query = QueryBuilder::insert()
                    .nodes()
                    .values([kv(1), kv(2)])
                    .query();

                assert_eq!(
                    query,
                    nodes(0, QueryValues::Multi(vec![kv(1), kv(2)]), &[], &[])
                );
            }

            #[test]
            fn values_should_insert_one_node_per_values_on_every_storage() {
                let query = QueryBuilder::insert()
                    .nodes()
                    .values([kv(1), kv(2)])
                    .query();

                let (outcome, _) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
            }
        }
    }

    mod insert_nodes_aliases {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = nodes(0, QueryValues::Single(vec![]), &["x"], &[]);

                assert_eq!(InsertNodesAliases(inner.clone()).query(), inner);
            }

            #[test]
            fn query_should_upsert_existing_alias_on_every_storage() {
                let query = QueryBuilder::insert().nodes().aliases(["a", "n"]).query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
                assert_eq!(after[1].clone().unwrap().result, 4);
            }
        }

        mod values {
            use super::*;

            #[test]
            fn values_should_set_multi_values_after_aliases() {
                let query = QueryBuilder::insert()
                    .nodes()
                    .aliases(["x", "y"])
                    .values([kv(1), kv(2)])
                    .query();

                assert_eq!(
                    query,
                    nodes(0, QueryValues::Multi(vec![kv(1), kv(2)]), &["x", "y"], &[])
                );
            }
        }

        mod values_uniform {
            use super::*;

            #[test]
            fn values_uniform_should_set_single_values_after_aliases() {
                let query = QueryBuilder::insert()
                    .nodes()
                    .aliases(["x", "y"])
                    .values_uniform(kv(1))
                    .query();

                assert_eq!(
                    query,
                    nodes(0, QueryValues::Single(kv(1)), &["x", "y"], &[])
                );
            }
        }
    }

    mod insert_nodes_count {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = nodes(2, QueryValues::Single(vec![]), &[], &[]);

                assert_eq!(InsertNodesCount(inner.clone()).query(), inner);
            }
        }

        mod values_uniform {
            use super::*;

            #[test]
            fn values_uniform_should_set_single_values_after_count() {
                let query = QueryBuilder::insert()
                    .nodes()
                    .count(2)
                    .values_uniform(kv(1))
                    .query();

                assert_eq!(query, nodes(2, QueryValues::Single(kv(1)), &[], &[]));
            }
        }
    }

    mod insert_nodes_ids {
        use super::*;

        mod aliases {
            use super::*;

            #[test]
            fn aliases_should_set_aliases_after_ids() {
                let query = QueryBuilder::insert().nodes().ids([1]).aliases("x").query();

                assert_eq!(query, nodes(0, QueryValues::Single(vec![]), &["x"], &[1]));
            }
        }

        mod count {
            use super::*;

            #[test]
            fn count_should_set_count_after_ids() {
                let query = QueryBuilder::insert().nodes().ids([1]).count(2).query();

                assert_eq!(query, nodes(2, QueryValues::Single(vec![]), &[], &[1]));
            }
        }

        mod values {
            use super::*;

            #[test]
            fn values_should_set_multi_values_after_ids() {
                let query = QueryBuilder::insert()
                    .nodes()
                    .ids([1, 2])
                    .values([kv(1), kv(2)])
                    .query();

                assert_eq!(query.values, QueryValues::Multi(vec![kv(1), kv(2)]));
            }

            #[test]
            fn values_should_update_existing_nodes_on_every_storage() {
                let query = QueryBuilder::insert()
                    .nodes()
                    .ids(["a", "b"])
                    .values([kv(10), kv(20)])
                    .query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
                assert_eq!(after[0].clone().unwrap().elements[0].values, kv(10));
            }
        }

        mod values_uniform {
            use super::*;

            #[test]
            fn values_uniform_should_set_single_values_after_ids() {
                let query = QueryBuilder::insert()
                    .nodes()
                    .ids([1, 2])
                    .values_uniform(kv(1))
                    .query();

                assert_eq!(query.values, QueryValues::Single(kv(1)));
            }
        }
    }

    mod insert_nodes_values {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = nodes(0, QueryValues::Single(kv(1)), &[], &[]);

                assert_eq!(InsertNodesValues(inner.clone()).query(), inner);
            }
        }
    }
}
