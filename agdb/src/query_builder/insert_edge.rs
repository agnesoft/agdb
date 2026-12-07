use crate::InsertEdgesQuery;
use crate::QueryIds;
use crate::query::query_values::MultiValues;
use crate::query::query_values::QueryValues;
use crate::query::query_values::SingleValues;

/// Insert edges builder that lets you add `from`
/// (origin) nodes.
pub struct InsertEdges(pub InsertEdgesQuery);

/// Insert edges builder that lets you add values.
pub struct InsertEdgesEach(pub InsertEdgesQuery);

/// Insert edges builder that lets you add `to`
/// (destination) nodes.
pub struct InsertEdgesFrom(pub InsertEdgesQuery);

/// Insert edges builder that lets you add values
/// or set `each`.
pub struct InsertEdgesFromTo(pub InsertEdgesQuery);

/// Insert edges builder with ids allowing insert
/// or update semantics that lets you add `from`
/// (origin) nodes.
pub struct InsertEdgesIds(pub InsertEdgesQuery);

/// Final builder that lets you create
/// an actual query object.
pub struct InsertEdgesValues(pub InsertEdgesQuery);

impl InsertEdges {
    /// An id or list of ids or search query from where the edges should come from (origin).
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().edges().from(1).to(2);
    /// QueryBuilder::insert().edges().from(1).to([2, 3]);
    /// QueryBuilder::insert().edges().from(1).to(QueryBuilder::search().from(1).query());
    /// ```
    pub fn from<T: Into<QueryIds>>(mut self, ids: T) -> InsertEdgesFrom {
        self.0.from = ids.into();

        InsertEdgesFrom(self.0)
    }

    /// Optional ids of edges (can be search sub-query) to be
    /// inserted or updated. If the list is empty the edges will be
    /// inserted. If the list is not empty all ids must exist in the
    /// database and will be updated instead:
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().edges().ids(1).from(1);
    /// QueryBuilder::insert().edges().ids(1).from([1, 2]);
    /// QueryBuilder::insert().edges().ids(1).from(QueryBuilder::search().from(1).query());
    /// ```
    pub fn ids<T: Into<QueryIds>>(mut self, ids: T) -> InsertEdgesIds {
        self.0.ids = ids.into();

        InsertEdgesIds(self.0)
    }
}

impl InsertEdgesIds {
    /// An id or list of ids or search query from where the edges should come from (origin).
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().edges().from(1).to(2);
    /// QueryBuilder::insert().edges().from(1).to([2, 3]);
    /// QueryBuilder::insert().edges().from(1).to(QueryBuilder::search().from(1).query());
    /// ```
    pub fn from<T: Into<QueryIds>>(mut self, ids: T) -> InsertEdgesFrom {
        self.0.from = ids.into();

        InsertEdgesFrom(self.0)
    }
}

impl InsertEdgesEach {
    /// Returns the built `InsertEdgesQuery` object.
    pub fn query(self) -> InsertEdgesQuery {
        self.0
    }

    /// List of lists of `key_values` to be inserted into the edges. There must be exactly
    /// as many lists as the number of created edges.
    pub fn values<T: Into<MultiValues>>(mut self, key_values: T) -> InsertEdgesValues {
        self.0.values = QueryValues::Multi(Into::<MultiValues>::into(key_values).0);

        InsertEdgesValues(self.0)
    }

    /// List of `key_values` to be inserted into all created edges.
    pub fn values_uniform<T: Into<SingleValues>>(mut self, key_values: T) -> InsertEdgesValues {
        self.0.values = QueryValues::Single(Into::<SingleValues>::into(key_values).0);

        InsertEdgesValues(self.0)
    }
}

impl InsertEdgesFrom {
    /// An id or list of ids or search query to where the edges should go (destination).
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().edges().from(1).to(2).query();
    /// QueryBuilder::insert().edges().from(1).to(2).each();
    /// QueryBuilder::insert().edges().from(1).to(2).values([[("k", 1).into()]]);
    /// QueryBuilder::insert().edges().from(1).to(2).values_uniform([("k", 1).into()]);
    /// ```
    pub fn to<T: Into<QueryIds>>(mut self, ids: T) -> InsertEdgesFromTo {
        self.0.to = ids.into();

        InsertEdgesFromTo(self.0)
    }
}

impl InsertEdgesFromTo {
    /// A modifier to create edges from each origin (from) to each destination (to)
    /// even if the number of origins and destinations is the same. This modifier is assumed
    /// and thus not needed if they are already asymmetric.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::insert().edges().from(1).to(2).each().query();
    /// QueryBuilder::insert().edges().from(1).to(2).each().values([[("k", 1).into()]]);
    /// QueryBuilder::insert().edges().from(1).to(2).each().values_uniform([("k", 1).into()]);
    /// ```
    pub fn each(mut self) -> InsertEdgesEach {
        self.0.each = true;

        InsertEdgesEach(self.0)
    }

    /// Returns the built `InsertEdgesQuery` object.
    pub fn query(self) -> InsertEdgesQuery {
        self.0
    }

    /// List of lists of `key_values` to be inserted into the edges. There must be exactly
    /// as many lists as the number of created edges.
    pub fn values<T: Into<MultiValues>>(mut self, key_values: T) -> InsertEdgesValues {
        self.0.values = QueryValues::Multi(Into::<MultiValues>::into(key_values).0);

        InsertEdgesValues(self.0)
    }

    /// List of `key_values` to be inserted into all created edges.
    pub fn values_uniform<T: Into<SingleValues>>(mut self, key_values: T) -> InsertEdgesValues {
        self.0.values = QueryValues::Single(Into::<SingleValues>::into(key_values).0);

        InsertEdgesValues(self.0)
    }
}

impl InsertEdgesValues {
    /// Returns the built `InsertEdgesQuery` object.
    pub fn query(self) -> InsertEdgesQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbKeyValue;
    use crate::QueryBuilder;
    use crate::query_builder::test_helpers::*;

    fn kv(v: i64) -> Vec<DbKeyValue> {
        vec![("w", v).into()]
    }

    fn edges(
        from: &[i64],
        to: &[i64],
        ids: &[i64],
        values: QueryValues,
        each: bool,
    ) -> InsertEdgesQuery {
        InsertEdgesQuery {
            from: QueryIds::from(from),
            to: QueryIds::from(to),
            ids: QueryIds::from(ids),
            values,
            each,
        }
    }

    mod insert_edges {
        use super::*;

        mod from {
            use super::*;

            #[test]
            fn from_should_set_origins() {
                let query = QueryBuilder::insert().edges().from([1, 2]).to([3]).query();

                assert_eq!(
                    query,
                    edges(&[1, 2], &[3], &[], QueryValues::Single(vec![]), false)
                );
            }
        }

        mod ids {
            use super::*;

            #[test]
            fn ids_should_set_ids_of_existing_edges() {
                let query = QueryBuilder::insert()
                    .edges()
                    .ids([-1])
                    .from([1])
                    .to([2])
                    .values_uniform([("w", 9).into()])
                    .query();

                assert_eq!(
                    query,
                    edges(&[1], &[2], &[-1], QueryValues::Single(kv(9)), false)
                );
            }
        }
    }

    mod insert_edges_ids {
        use super::*;

        mod from {
            use super::*;

            #[test]
            fn from_should_keep_the_ids_and_set_origins() {
                let query = QueryBuilder::insert()
                    .edges()
                    .ids([-1, -2])
                    .from([1])
                    .to([2])
                    .query();

                assert_eq!(
                    query,
                    edges(&[1], &[2], &[-1, -2], QueryValues::Single(vec![]), false)
                );
            }
        }
    }

    mod insert_edges_from {
        use super::*;

        mod to {
            use super::*;

            #[test]
            fn to_should_set_destinations() {
                let query = QueryBuilder::insert()
                    .edges()
                    .from("a")
                    .to(["b", "c"])
                    .query();

                assert_eq!(query.to, QueryIds::Ids(vec!["b".into(), "c".into()]));
            }
        }
    }

    mod insert_edges_from_to {
        use super::*;

        mod each {
            use super::*;

            #[test]
            fn each_should_set_the_each_flag() {
                let query = QueryBuilder::insert()
                    .edges()
                    .from([1, 2])
                    .to([2, 3])
                    .each()
                    .query();

                assert_eq!(
                    query,
                    edges(&[1, 2], &[2, 3], &[], QueryValues::Single(vec![]), true)
                );
            }

            #[test]
            fn each_should_connect_every_pair_on_every_storage() {
                let query = QueryBuilder::insert()
                    .edges()
                    .from(["a", "b"])
                    .to(["b", "c"])
                    .each()
                    .query();

                let (outcome, _) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 4);
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_connect_the_pairs_on_every_storage() {
                let query = QueryBuilder::insert()
                    .edges()
                    .from(["a", "b"])
                    .to(["b", "c"])
                    .query();

                let (outcome, _) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
            }
        }

        mod values {
            use super::*;

            #[test]
            fn values_should_set_multi_values() {
                let query = QueryBuilder::insert()
                    .edges()
                    .from([1, 2])
                    .to([2, 3])
                    .values([kv(1), kv(2)])
                    .query();

                assert_eq!(
                    query,
                    edges(
                        &[1, 2],
                        &[2, 3],
                        &[],
                        QueryValues::Multi(vec![kv(1), kv(2)]),
                        false
                    )
                );
            }

            #[test]
            fn values_of_wrong_count_should_fail_on_every_storage() {
                let query = QueryBuilder::insert()
                    .edges()
                    .from(["a", "b"])
                    .to(["b", "c"])
                    .values([kv(1)])
                    .query();

                let (outcome, _) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap_err().2, "Values (1) must match count (2)");
            }
        }

        mod values_uniform {
            use super::*;

            #[test]
            fn values_uniform_should_set_single_values() {
                let query = QueryBuilder::insert()
                    .edges()
                    .from([1, 2])
                    .to([2, 3])
                    .values_uniform(kv(5))
                    .query();

                assert_eq!(
                    query,
                    edges(&[1, 2], &[2, 3], &[], QueryValues::Single(kv(5)), false)
                );
            }
        }
    }

    mod insert_edges_each {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = edges(&[1], &[2], &[], QueryValues::Single(vec![]), true);

                assert_eq!(InsertEdgesEach(inner.clone()).query(), inner);
            }
        }

        mod values {
            use super::*;

            #[test]
            fn values_should_set_multi_values_for_each() {
                let query = QueryBuilder::insert()
                    .edges()
                    .from([1, 2])
                    .to([1, 2])
                    .each()
                    .values([kv(1), kv(2), kv(3), kv(4)])
                    .query();

                assert!(query.each);
                assert_eq!(
                    query.values,
                    QueryValues::Multi(vec![kv(1), kv(2), kv(3), kv(4)])
                );
            }
        }

        mod values_uniform {
            use super::*;

            #[test]
            fn values_uniform_should_set_single_values_for_each() {
                let query = QueryBuilder::insert()
                    .edges()
                    .from([1, 2])
                    .to([1, 2])
                    .each()
                    .values_uniform(kv(1))
                    .query();

                assert!(query.each);
                assert_eq!(query.values, QueryValues::Single(kv(1)));
            }
        }
    }

    mod insert_edges_values {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = edges(&[1], &[2], &[], QueryValues::Single(kv(1)), false);

                assert_eq!(InsertEdgesValues(inner.clone()).query(), inner);
            }
        }
    }
}
