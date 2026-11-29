use crate::Comparison;
use crate::DbType;
use crate::DbValue;
use crate::QueryIds;
use crate::db::db_value::DbValues;
use crate::query::query_condition::CountComparison;
use crate::query::query_condition::KeyValueComparison;
use crate::query::query_condition::QueryCondition;
use crate::query::query_condition::QueryConditionData;
use crate::query::query_condition::QueryConditionLogic;
use crate::query::query_condition::QueryConditionModifier;
use crate::query_builder::search::SearchQueryBuilder;
use crate::query_builder::where_::DB_ELEMENT_ID_KEY;

/// Condition builder for non-graph searches (e.g. index search).
/// This is a restricted version of [`Where`](crate::Where) that
/// excludes traversal-specific conditions that have no meaning
/// outside of a graph search: `distance`, `beyond`, `not_beyond`,
/// and `neighbor`.
pub struct WhereFilter<T: SearchQueryBuilder> {
    logic: QueryConditionLogic,
    modifier: QueryConditionModifier,
    conditions: Vec<Vec<QueryCondition>>,
    query: T,
}

/// Condition builder for `key` condition in non-graph searches.
pub struct WhereFilterKey<T: SearchQueryBuilder> {
    key: DbValue,
    where_: WhereFilter<T>,
}

/// Condition builder setting the logic operator in non-graph searches.
pub struct WhereFilterLogicOperator<T: SearchQueryBuilder>(pub WhereFilter<T>);

impl<T: SearchQueryBuilder> WhereFilter<T> {
    /// Only elements that are edges will pass this condition.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1).where_().edge().query();
    /// ```
    pub fn edge(mut self) -> WhereFilterLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Edge,
        });

        WhereFilterLogicOperator(self)
    }

    /// Only nodes can pass this condition and only if `edge_count`
    /// (from + to edges) is compared true against `comparison`. Note that self-referential
    /// edges are counted twice (e.g. node with an edge to itself will appear to have
    /// "2" edges, one outgoing and one incoming).
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().index("k").value(1).where_().edge_count(1).query();
    /// QueryBuilder::search().index("k").value(1).where_().edge_count(CountComparison::GreaterThan(1)).query();
    /// ```
    pub fn edge_count<Comp: Into<CountComparison>>(
        mut self,
        comparison: Comp,
    ) -> WhereFilterLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::EdgeCount(comparison.into()),
        });

        WhereFilterLogicOperator(self)
    }

    /// Only nodes can pass this condition and only if `edge_count_from`
    /// (outgoing/from edges) is compared true against `comparison`.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().index("k").value(1).where_().edge_count_from(1).query();
    /// QueryBuilder::search().index("k").value(1).where_().edge_count_from(CountComparison::GreaterThan(1)).query();
    /// ```
    pub fn edge_count_from<Comp: Into<CountComparison>>(
        mut self,
        comparison: Comp,
    ) -> WhereFilterLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::EdgeCountFrom(comparison.into()),
        });

        WhereFilterLogicOperator(self)
    }

    /// Only nodes can pass this condition and only if `edge_count_to`
    /// (incoming/to edges) is compared true against `comparison`.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().index("k").value(1).where_().edge_count_to(1).query();
    /// QueryBuilder::search().index("k").value(1).where_().edge_count_to(CountComparison::GreaterThan(0)).query();
    /// ```
    pub fn edge_count_to<Comp: Into<CountComparison>>(
        mut self,
        comparison: Comp,
    ) -> WhereFilterLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::EdgeCountTo(comparison.into()),
        });

        WhereFilterLogicOperator(self)
    }

    /// Convenience condition. If `E` returns `Some` from DbType::db_element_id()
    /// it is equivalent to `key("db_element_id").value(element_id)` otherwise
    /// it is equivalent to `keys(E::db_keys())`.
    pub fn element<E: DbType>(self) -> WhereFilterLogicOperator<T> {
        if let Some(element_id) = E::db_element_id() {
            self.key(DB_ELEMENT_ID_KEY).value(element_id)
        } else {
            self.keys(E::db_keys())
        }
    }

    /// Only elements listed in `ids` will pass this condition.
    ///
    /// NOTE: Search query is NOT supported here and will be ignored.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1).where_().not().ids(1).query();
    /// ```
    pub fn ids<I: Into<QueryIds>>(mut self, ids: I) -> WhereFilterLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Ids(Into::<QueryIds>::into(ids).get_ids()),
        });

        WhereFilterLogicOperator(self)
    }

    /// Initiates the `key` condition that tests the key for a
    /// particular value set in the next step. The value accepts comparison method.
    /// If a value is given without a method it will default to `Comparison::Equal`.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, Comparison};
    ///
    /// QueryBuilder::search().index("k").value(1).where_().key("k").value(Comparison::LessThan(1.into())).query();
    /// QueryBuilder::search().index("k").value(1).where_().key("k").value(1).query();
    /// ```
    pub fn key<K: Into<DbValue>>(self, key: K) -> WhereFilterKey<T> {
        WhereFilterKey {
            key: key.into(),
            where_: self,
        }
    }

    /// Only elements with all properties listed in `keys` (regardless of values)
    /// will pass this condition ("all"). To achieve "any" you need to chain the
    /// `keys()` condition with `or()`.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1).where_().keys("k").query();
    /// QueryBuilder::search().index("k").value(1).where_().keys("a").or().keys("b").query();
    /// ```
    pub fn keys<K: Into<DbValues>>(mut self, keys: K) -> WhereFilterLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Keys(Into::<DbValues>::into(keys).0),
        });

        WhereFilterLogicOperator(self)
    }

    /// Only elements that are nodes will pass this condition.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().index("k").value(1).where_().node().query();
    /// ```
    pub fn node(mut self) -> WhereFilterLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Node,
        });

        WhereFilterLogicOperator(self)
    }

    /// Sets the condition modifier reversing the outcome of the following
    /// condition.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1).where_().not().keys("k").query();
    /// ```
    #[allow(clippy::should_implement_trait)]
    pub fn not(mut self) -> Self {
        self.modifier = QueryConditionModifier::Not;

        self
    }

    /// Starts a sub-condition (it semantically represents an open bracket). The
    /// conditions in a sub-condition are collapsed into single condition when
    /// evaluated and passed to the previous level.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search()
    ///   .index("k")
    ///   .value(1)
    ///   .where_()
    ///   .node()
    ///   .and()
    ///   .where_()
    ///   .keys("a")
    ///   .or()
    ///   .keys("b")
    ///   .end_where()
    ///   .query();
    /// ```
    pub fn where_(mut self) -> Self {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Where(vec![]),
        });
        self.conditions.push(vec![]);

        Self {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
            conditions: self.conditions,
            query: self.query,
        }
    }

    /// Shortcut for `.edge_count(CountComparison::GreaterThan(v))`.
    pub fn edge_count_greater_than(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count(CountComparison::GreaterThan(v))
    }

    /// Shortcut for `.edge_count(CountComparison::GreaterThanOrEqual(v))`.
    pub fn edge_count_greater_than_or_equal(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count(CountComparison::GreaterThanOrEqual(v))
    }

    /// Shortcut for `.edge_count(CountComparison::LessThan(v))`.
    pub fn edge_count_less_than(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count(CountComparison::LessThan(v))
    }

    /// Shortcut for `.edge_count(CountComparison::LessThanOrEqual(v))`.
    pub fn edge_count_less_than_or_equal(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count(CountComparison::LessThanOrEqual(v))
    }

    /// Shortcut for `.edge_count(CountComparison::NotEqual(v))`.
    pub fn edge_count_not_equal(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count(CountComparison::NotEqual(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::GreaterThan(v))`.
    pub fn edge_count_from_greater_than(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_from(CountComparison::GreaterThan(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::GreaterThanOrEqual(v))`.
    pub fn edge_count_from_greater_than_or_equal(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_from(CountComparison::GreaterThanOrEqual(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::LessThan(v))`.
    pub fn edge_count_from_less_than(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_from(CountComparison::LessThan(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::LessThanOrEqual(v))`.
    pub fn edge_count_from_less_than_or_equal(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_from(CountComparison::LessThanOrEqual(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::NotEqual(v))`.
    pub fn edge_count_from_not_equal(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_from(CountComparison::NotEqual(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::GreaterThan(v))`.
    pub fn edge_count_to_greater_than(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_to(CountComparison::GreaterThan(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::GreaterThanOrEqual(v))`.
    pub fn edge_count_to_greater_than_or_equal(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_to(CountComparison::GreaterThanOrEqual(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::LessThan(v))`.
    pub fn edge_count_to_less_than(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_to(CountComparison::LessThan(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::LessThanOrEqual(v))`.
    pub fn edge_count_to_less_than_or_equal(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_to(CountComparison::LessThanOrEqual(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::NotEqual(v))`.
    pub fn edge_count_to_not_equal(self, v: u64) -> WhereFilterLogicOperator<T> {
        self.edge_count_to(CountComparison::NotEqual(v))
    }

    pub(crate) fn new(query: T) -> Self {
        Self {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
            conditions: vec![vec![]],
            query,
        }
    }

    fn add_condition(&mut self, condition: QueryCondition) {
        self.conditions
            .last_mut()
            .expect("Conditions should not be empty")
            .push(condition);
    }

    fn collapse_conditions(&mut self) -> bool {
        if self.conditions.len() > 1 {
            let last_conditions = self.conditions.pop().unwrap_or_default();
            let current_conditions = self
                .conditions
                .last_mut()
                .expect("Expected conditions of length of at least 2");

            if let Some(QueryCondition {
                logic: _,
                modifier: _,
                data: QueryConditionData::Where(conditions),
            }) = current_conditions.last_mut()
            {
                *conditions = last_conditions;
                return true;
            }
        }

        false
    }
}

impl<T: SearchQueryBuilder> WhereFilterKey<T> {
    /// Sets the value of the `key` condition to `comparison`. Taking comparison method. If
    /// a value is provided without a method it will default to `Comparison::Equal`).
    pub fn value<Comp: Into<Comparison>>(
        mut self,
        comparison: Comp,
    ) -> WhereFilterLogicOperator<T> {
        let condition = QueryCondition {
            logic: self.where_.logic,
            modifier: self.where_.modifier,
            data: QueryConditionData::KeyValue(KeyValueComparison {
                key: self.key,
                value: comparison.into(),
            }),
        };
        self.where_.add_condition(condition);
        WhereFilterLogicOperator(self.where_)
    }

    /// Shortcut for `.value(Comparison::GreaterThan(v.into()))`.
    pub fn greater_than<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::GreaterThan(v.into()))
    }

    /// Shortcut for `.value(Comparison::GreaterThanOrEqual(v.into()))`.
    pub fn greater_than_or_equal<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::GreaterThanOrEqual(v.into()))
    }

    /// Shortcut for `.value(Comparison::LessThan(v.into()))`.
    pub fn less_than<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::LessThan(v.into()))
    }

    /// Shortcut for `.value(Comparison::LessThanOrEqual(v.into()))`.
    pub fn less_than_or_equal<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::LessThanOrEqual(v.into()))
    }

    /// Shortcut for `.value(Comparison::NotEqual(v.into()))`.
    pub fn not_equal<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::NotEqual(v.into()))
    }

    /// Shortcut for `.value(Comparison::Contains(v.into()))`.
    pub fn contains<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::Contains(v.into()))
    }

    /// Shortcut for `.value(Comparison::StartsWith(v.into()))`.
    pub fn starts_with<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::StartsWith(v.into()))
    }

    /// Shortcut for `.value(Comparison::EndsWith(v.into()))`.
    pub fn ends_with<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::EndsWith(v.into()))
    }

    /// Shortcut for `.value(Comparison::Any(v.into()))`.
    pub fn any<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::Any(v.into()))
    }

    /// Shortcut for `.value(Comparison::Regex(v.into()))`.
    pub fn regex<V: Into<DbValue>>(self, v: V) -> WhereFilterLogicOperator<T> {
        self.value(Comparison::Regex(v.into()))
    }
}

impl<T: SearchQueryBuilder> WhereFilterLogicOperator<T> {
    /// Sets the logic operator for the following condition
    /// to logical AND (&&). The condition passes only if
    /// both sides evaluates to `true`.
    pub fn and(self) -> WhereFilter<T> {
        WhereFilter {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
            conditions: self.0.conditions,
            query: self.0.query,
        }
    }

    /// Closes the current level condition level returning
    /// to the previous one. It semantically represents a
    /// closing bracket.
    pub fn end_where(mut self) -> WhereFilterLogicOperator<T> {
        self.0.collapse_conditions();

        WhereFilterLogicOperator(self.0)
    }

    /// Sets the logic operator for the following condition
    /// to logical OR (||). The condition passes if
    /// either side evaluates to `true`.
    pub fn or(self) -> WhereFilter<T> {
        WhereFilter {
            logic: QueryConditionLogic::Or,
            modifier: QueryConditionModifier::None,
            conditions: self.0.conditions,
            query: self.0.query,
        }
    }

    /// Returns the built `SearchQuery` object.
    pub fn query(mut self) -> T {
        while self.0.collapse_conditions() {}

        // Append the filter conditions after the existing ones (the index
        // condition must remain first for the Index search algorithm).
        self.0
            .query
            .search_mut()
            .conditions
            .append(&mut self.0.conditions[0]);

        self.0.query
    }
}

#[cfg(test)]
#[allow(non_snake_case)]
mod test {
    use super::*;
    use crate::DbId;
    use crate::DbMemory;
    use crate::QueryBuilder;
    use crate::SearchQuery;
    use crate::SearchQueryAlgorithm;
    use crate::query_builder::test_helpers::*;

    type Op = WhereFilterLogicOperator<SearchQuery>;
    type Shortcut = fn(WhereFilter<SearchQuery>, u64) -> Op;

    fn filter() -> WhereFilter<SearchQuery> {
        QueryBuilder::search().index("k").value(1).where_()
    }

    fn cond(
        logic: QueryConditionLogic,
        modifier: QueryConditionModifier,
        data: QueryConditionData,
    ) -> QueryCondition {
        QueryCondition {
            logic,
            modifier,
            data,
        }
    }

    fn and(data: QueryConditionData) -> QueryCondition {
        cond(QueryConditionLogic::And, QueryConditionModifier::None, data)
    }

    fn or(data: QueryConditionData) -> QueryCondition {
        cond(QueryConditionLogic::Or, QueryConditionModifier::None, data)
    }

    fn key_value(key: &str, value: Comparison) -> QueryConditionData {
        QueryConditionData::KeyValue(KeyValueComparison {
            key: key.into(),
            value,
        })
    }

    fn index() -> QueryCondition {
        and(key_value("k", Comparison::Equal(1.into())))
    }

    fn added(op: Op) -> Vec<QueryCondition> {
        op.query().conditions.split_off(1)
    }

    mod where_filter {
        use super::*;

        mod edge {
            use super::*;

            #[test]
            fn edge_should_add_the_edge_condition() {
                assert_eq!(added(filter().edge()), vec![and(QueryConditionData::Edge)]);
            }
        }

        mod edge_count {
            use super::*;

            #[test]
            fn edge_count_should_accept_count_comparison_or_number() {
                assert_eq!(
                    added(filter().edge_count(2)),
                    vec![and(QueryConditionData::EdgeCount(CountComparison::Equal(
                        2
                    )))]
                );
                assert_eq!(
                    added(filter().edge_count(CountComparison::NotEqual(0))),
                    vec![and(QueryConditionData::EdgeCount(
                        CountComparison::NotEqual(0)
                    ))]
                );
            }

            #[test]
            fn edge_count_shortcuts_should_use_their_comparison() {
                let table: [(Shortcut, CountComparison); 5] = [
                    (
                        WhereFilter::edge_count_greater_than,
                        CountComparison::GreaterThan(3),
                    ),
                    (
                        WhereFilter::edge_count_greater_than_or_equal,
                        CountComparison::GreaterThanOrEqual(3),
                    ),
                    (
                        WhereFilter::edge_count_less_than,
                        CountComparison::LessThan(3),
                    ),
                    (
                        WhereFilter::edge_count_less_than_or_equal,
                        CountComparison::LessThanOrEqual(3),
                    ),
                    (
                        WhereFilter::edge_count_not_equal,
                        CountComparison::NotEqual(3),
                    ),
                ];

                for (shortcut, expected) in table {
                    assert_eq!(
                        added(shortcut(filter(), 3)),
                        vec![and(QueryConditionData::EdgeCount(expected.clone()))],
                        "comparison: {expected:?}"
                    );
                }
            }
        }

        mod edge_count_from {
            use super::*;

            #[test]
            fn edge_count_from_should_accept_count_comparison_or_number() {
                assert_eq!(
                    added(filter().edge_count_from(2)),
                    vec![and(QueryConditionData::EdgeCountFrom(
                        CountComparison::Equal(2)
                    ))]
                );
                assert_eq!(
                    added(filter().edge_count_from(CountComparison::LessThan(5))),
                    vec![and(QueryConditionData::EdgeCountFrom(
                        CountComparison::LessThan(5)
                    ))]
                );
            }

            #[test]
            fn edge_count_from_shortcuts_should_use_their_comparison() {
                let table: [(Shortcut, CountComparison); 5] = [
                    (
                        WhereFilter::edge_count_from_greater_than,
                        CountComparison::GreaterThan(3),
                    ),
                    (
                        WhereFilter::edge_count_from_greater_than_or_equal,
                        CountComparison::GreaterThanOrEqual(3),
                    ),
                    (
                        WhereFilter::edge_count_from_less_than,
                        CountComparison::LessThan(3),
                    ),
                    (
                        WhereFilter::edge_count_from_less_than_or_equal,
                        CountComparison::LessThanOrEqual(3),
                    ),
                    (
                        WhereFilter::edge_count_from_not_equal,
                        CountComparison::NotEqual(3),
                    ),
                ];

                for (shortcut, expected) in table {
                    assert_eq!(
                        added(shortcut(filter(), 3)),
                        vec![and(QueryConditionData::EdgeCountFrom(expected.clone()))],
                        "comparison: {expected:?}"
                    );
                }
            }
        }

        mod edge_count_to {
            use super::*;

            #[test]
            fn edge_count_to_should_accept_count_comparison_or_number() {
                assert_eq!(
                    added(filter().edge_count_to(2)),
                    vec![and(QueryConditionData::EdgeCountTo(
                        CountComparison::Equal(2)
                    ))]
                );
                assert_eq!(
                    added(filter().edge_count_to(CountComparison::GreaterThan(1))),
                    vec![and(QueryConditionData::EdgeCountTo(
                        CountComparison::GreaterThan(1)
                    ))]
                );
            }

            #[test]
            fn edge_count_to_shortcuts_should_use_their_comparison() {
                let table: [(Shortcut, CountComparison); 5] = [
                    (
                        WhereFilter::edge_count_to_greater_than,
                        CountComparison::GreaterThan(3),
                    ),
                    (
                        WhereFilter::edge_count_to_greater_than_or_equal,
                        CountComparison::GreaterThanOrEqual(3),
                    ),
                    (
                        WhereFilter::edge_count_to_less_than,
                        CountComparison::LessThan(3),
                    ),
                    (
                        WhereFilter::edge_count_to_less_than_or_equal,
                        CountComparison::LessThanOrEqual(3),
                    ),
                    (
                        WhereFilter::edge_count_to_not_equal,
                        CountComparison::NotEqual(3),
                    ),
                ];

                for (shortcut, expected) in table {
                    assert_eq!(
                        added(shortcut(filter(), 3)),
                        vec![and(QueryConditionData::EdgeCountTo(expected.clone()))],
                        "comparison: {expected:?}"
                    );
                }
            }
        }

        mod element {
            use super::*;

            #[test]
            fn element_without_element_id_should_require_the_keys() {
                Switched::set_element_id(None);

                assert_eq!(
                    added(filter().element::<Switched>()),
                    vec![and(QueryConditionData::Keys(vec!["k".into()]))]
                );
            }

            #[test]
            fn element_with_element_id_should_compare_the_element_id_key() {
                Switched::set_element_id(Some("tagged"));

                assert_eq!(
                    added(filter().element::<Switched>()),
                    vec![and(key_value(
                        DB_ELEMENT_ID_KEY,
                        Comparison::Equal("tagged".into())
                    ))]
                );
            }
        }

        mod ids {
            use super::*;

            #[test]
            fn ids_should_convert_ids_and_aliases() {
                assert_eq!(
                    added(filter().ids([1.into(), crate::QueryId::from("a")])),
                    vec![and(QueryConditionData::Ids(vec![1.into(), "a".into()]))]
                );
                assert_eq!(
                    added(filter().ids(1)),
                    vec![and(QueryConditionData::Ids(vec![1.into()]))]
                );
            }

            #[test]
            fn ids_with_search_should_be_ignored() {
                assert_eq!(
                    added(filter().ids(QueryBuilder::search().from(1).query())),
                    vec![and(QueryConditionData::Ids(vec![]))]
                );
            }
        }

        mod key {
            use super::*;

            #[test]
            fn key_should_start_a_key_value_condition() {
                assert_eq!(filter().key("k").key, "k".into());
            }
        }

        mod keys {
            use super::*;

            #[test]
            fn keys_should_accept_one_or_many() {
                assert_eq!(
                    added(filter().keys("a")),
                    vec![and(QueryConditionData::Keys(vec!["a".into()]))]
                );
                assert_eq!(
                    added(filter().keys(["a", "b"])),
                    vec![and(QueryConditionData::Keys(vec!["a".into(), "b".into()]))]
                );
            }
        }

        mod node {
            use super::*;

            #[test]
            fn node_should_add_the_node_condition() {
                assert_eq!(added(filter().node()), vec![and(QueryConditionData::Node)]);
            }
        }

        mod not {
            use super::*;

            #[test]
            fn not_should_set_the_modifier_of_the_next_condition_only() {
                assert_eq!(
                    added(filter().not().node().and().edge()),
                    vec![
                        cond(
                            QueryConditionLogic::And,
                            QueryConditionModifier::Not,
                            QueryConditionData::Node
                        ),
                        and(QueryConditionData::Edge),
                    ]
                );
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_nest_conditions_until_end_where() {
                let conditions = added(
                    filter()
                        .node()
                        .or()
                        .where_()
                        .edge()
                        .and()
                        .edge_count(1)
                        .end_where()
                        .and()
                        .keys("k"),
                );

                assert_eq!(
                    conditions,
                    vec![
                        and(QueryConditionData::Node),
                        or(QueryConditionData::Where(vec![
                            and(QueryConditionData::Edge),
                            and(QueryConditionData::EdgeCount(CountComparison::Equal(1))),
                        ])),
                        and(QueryConditionData::Keys(vec!["k".into()])),
                    ]
                );
            }

            #[test]
            fn where__should_collapse_unclosed_levels_on_query() {
                assert_eq!(
                    added(filter().where_().where_().node()),
                    vec![and(QueryConditionData::Where(vec![and(
                        QueryConditionData::Where(vec![and(QueryConditionData::Node)])
                    )]))]
                );
            }

            #[test]
            fn where__should_keep_the_modifier_of_the_group() {
                assert_eq!(
                    added(filter().not().where_().node()),
                    vec![cond(
                        QueryConditionLogic::And,
                        QueryConditionModifier::Not,
                        QueryConditionData::Where(vec![and(QueryConditionData::Node)])
                    )]
                );
            }
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_start_with_one_empty_level() {
                let filter = WhereFilter::new(SearchQuery::new());

                assert_eq!(filter.conditions, vec![vec![]]);
                assert_eq!(filter.logic, QueryConditionLogic::And);
                assert_eq!(filter.modifier, QueryConditionModifier::None);
            }
        }

        mod add_condition {
            use super::*;

            #[test]
            #[should_panic(expected = "Conditions should not be empty")]
            fn add_condition_without_levels_should_panic() {
                let mut filter = WhereFilter::new(SearchQuery::new());
                filter.conditions.clear();

                filter.add_condition(and(QueryConditionData::Node));
            }
        }

        mod collapse_conditions {
            use super::*;

            #[test]
            fn collapse_conditions_without_group_should_do_nothing() {
                let mut where_ = WhereFilter::<SearchQuery> {
                    logic: QueryConditionLogic::And,
                    modifier: QueryConditionModifier::None,
                    conditions: vec![vec![], vec![]],
                    query: SearchQuery::new(),
                };

                assert!(!where_.collapse_conditions());
            }

            #[test]
            fn collapse_conditions_single_level_should_do_nothing() {
                let mut where_ = WhereFilter::new(SearchQuery::new());

                assert!(!where_.collapse_conditions());
            }

            #[test]
            fn collapse_conditions_should_move_the_last_level_into_the_group() {
                let mut where_ = filter().where_().where_().node().0;

                assert_eq!(where_.conditions.len(), 3);
                assert!(where_.collapse_conditions());
                assert_eq!(where_.conditions.len(), 2);
                assert!(where_.collapse_conditions());
                assert_eq!(where_.conditions.len(), 1);
                assert!(!where_.collapse_conditions());
            }
        }
    }

    mod where_filter_key {
        use super::*;

        mod value {
            use super::*;

            #[test]
            fn value_should_default_to_equal_for_plain_values() {
                assert_eq!(
                    added(filter().key("l").value(1)),
                    vec![and(key_value("l", Comparison::Equal(1.into())))]
                );
                assert_eq!(
                    added(filter().key("l").value("text")),
                    vec![and(key_value("l", Comparison::Equal("text".into())))]
                );
            }

            #[test]
            fn value_should_accept_any_comparison() {
                for comparison in [
                    Comparison::Equal(1.into()),
                    Comparison::GreaterThan(1.into()),
                    Comparison::GreaterThanOrEqual(1.into()),
                    Comparison::LessThan(1.into()),
                    Comparison::LessThanOrEqual(1.into()),
                    Comparison::NotEqual(1.into()),
                    Comparison::Contains("a".into()),
                    Comparison::StartsWith("a".into()),
                    Comparison::EndsWith("a".into()),
                    Comparison::Any("a".into()),
                    Comparison::Regex("a".into()),
                ] {
                    assert_eq!(
                        added(filter().key("l").value(comparison.clone())),
                        vec![and(key_value("l", comparison.clone()))],
                        "comparison: {comparison:?}"
                    );
                }
            }

            #[test]
            fn value_should_keep_logic_and_modifier() {
                assert_eq!(
                    added(filter().node().or().not().key("l").value(1)),
                    vec![
                        and(QueryConditionData::Node),
                        cond(
                            QueryConditionLogic::Or,
                            QueryConditionModifier::Not,
                            key_value("l", Comparison::Equal(1.into()))
                        ),
                    ]
                );
            }
        }

        mod greater_than {
            use super::*;

            #[test]
            fn greater_than_should_use_the_greater_than_comparison() {
                assert_eq!(
                    added(WhereFilterKey::greater_than(filter().key("l"), 1)),
                    vec![and(key_value("l", Comparison::GreaterThan(1.into())))]
                );
            }
        }

        mod greater_than_or_equal {
            use super::*;

            #[test]
            fn greater_than_or_equal_should_use_the_greater_than_or_equal_comparison() {
                assert_eq!(
                    added(WhereFilterKey::greater_than_or_equal(filter().key("l"), 1)),
                    vec![and(key_value(
                        "l",
                        Comparison::GreaterThanOrEqual(1.into())
                    ))]
                );
            }
        }

        mod less_than {
            use super::*;

            #[test]
            fn less_than_should_use_the_less_than_comparison() {
                assert_eq!(
                    added(WhereFilterKey::less_than(filter().key("l"), 1)),
                    vec![and(key_value("l", Comparison::LessThan(1.into())))]
                );
            }
        }

        mod less_than_or_equal {
            use super::*;

            #[test]
            fn less_than_or_equal_should_use_the_less_than_or_equal_comparison() {
                assert_eq!(
                    added(WhereFilterKey::less_than_or_equal(filter().key("l"), 1)),
                    vec![and(key_value("l", Comparison::LessThanOrEqual(1.into())))]
                );
            }
        }

        mod not_equal {
            use super::*;

            #[test]
            fn not_equal_should_use_the_not_equal_comparison() {
                assert_eq!(
                    added(WhereFilterKey::not_equal(filter().key("l"), 1)),
                    vec![and(key_value("l", Comparison::NotEqual(1.into())))]
                );
            }
        }

        mod contains {
            use super::*;

            #[test]
            fn contains_should_use_the_contains_comparison() {
                assert_eq!(
                    added(WhereFilterKey::contains(filter().key("l"), 1)),
                    vec![and(key_value("l", Comparison::Contains(1.into())))]
                );
            }
        }

        mod starts_with {
            use super::*;

            #[test]
            fn starts_with_should_use_the_starts_with_comparison() {
                assert_eq!(
                    added(WhereFilterKey::starts_with(filter().key("l"), 1)),
                    vec![and(key_value("l", Comparison::StartsWith(1.into())))]
                );
            }
        }

        mod ends_with {
            use super::*;

            #[test]
            fn ends_with_should_use_the_ends_with_comparison() {
                assert_eq!(
                    added(WhereFilterKey::ends_with(filter().key("l"), 1)),
                    vec![and(key_value("l", Comparison::EndsWith(1.into())))]
                );
            }
        }

        mod any {
            use super::*;

            #[test]
            fn any_should_use_the_any_comparison() {
                assert_eq!(
                    added(WhereFilterKey::any(filter().key("l"), 1)),
                    vec![and(key_value("l", Comparison::Any(1.into())))]
                );
            }
        }

        mod regex {
            use super::*;

            #[test]
            fn regex_should_use_the_regex_comparison() {
                assert_eq!(
                    added(WhereFilterKey::regex(filter().key("l"), 1)),
                    vec![and(key_value("l", Comparison::Regex(1.into())))]
                );
            }
        }
    }

    mod where_filter_logic_operator {
        use super::*;

        mod and {
            use super::*;

            #[test]
            fn and_should_reset_logic_and_modifier() {
                let filter = filter().not().node().or().node().and();

                assert_eq!(filter.logic, QueryConditionLogic::And);
                assert_eq!(filter.modifier, QueryConditionModifier::None);
                assert_eq!(filter.conditions[0].len(), 2);
            }
        }

        mod end_where {
            use super::*;

            #[test]
            fn end_where_without_open_group_should_do_nothing() {
                assert_eq!(
                    added(filter().node().end_where()),
                    vec![and(QueryConditionData::Node)]
                );
            }

            #[test]
            fn end_where_should_close_only_one_level() {
                assert_eq!(
                    added(
                        filter()
                            .where_()
                            .where_()
                            .node()
                            .end_where()
                            .and()
                            .edge()
                            .end_where()
                    ),
                    vec![and(QueryConditionData::Where(vec![
                        and(QueryConditionData::Where(vec![and(
                            QueryConditionData::Node
                        )])),
                        and(QueryConditionData::Edge),
                    ]))]
                );
            }
        }

        mod or {
            use super::*;

            #[test]
            fn or_should_set_logic_of_the_next_condition() {
                let filter = filter().not().node().or();

                assert_eq!(filter.logic, QueryConditionLogic::Or);
                assert_eq!(filter.modifier, QueryConditionModifier::None);
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_append_filters_after_the_index_condition() {
                let query = filter().node().and().edge().query();

                assert_eq!(
                    query,
                    SearchQuery {
                        algorithm: SearchQueryAlgorithm::Index,
                        conditions: vec![
                            index(),
                            and(QueryConditionData::Node),
                            and(QueryConditionData::Edge)
                        ],
                        ..SearchQuery::new()
                    }
                );
            }

            #[test]
            fn query_should_work_for_other_query_types() {
                let query = QueryBuilder::select()
                    .values("k")
                    .search()
                    .index("k")
                    .value(1)
                    .where_()
                    .node()
                    .query();

                assert_eq!(
                    query.ids,
                    QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::Index,
                        conditions: vec![index(), and(QueryConditionData::Node)],
                        ..SearchQuery::new()
                    })
                );
            }

            #[test]
            fn query_should_filter_the_indexed_elements() {
                let db = DbMemory::new("where_filter_query").unwrap();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("k", 1).into(), ("l", 1).into()],
                            vec![("k", 1).into(), ("l", 2).into()],
                            vec![("k", 2).into(), ("l", 2).into()],
                        ])
                        .query(),
                )
                .unwrap();
                db.exec_mut(QueryBuilder::insert().index("k").query())
                    .unwrap();

                let found = db
                    .exec(
                        QueryBuilder::search()
                            .index("k")
                            .value(1)
                            .where_()
                            .key("l")
                            .greater_than(1)
                            .query(),
                    )
                    .unwrap();
                let either = db
                    .exec(
                        QueryBuilder::search()
                            .index("k")
                            .value(1)
                            .where_()
                            .key("l")
                            .value(1)
                            .or()
                            .key("l")
                            .value(2)
                            .query(),
                    )
                    .unwrap();

                assert_eq!(found.ids(), vec![DbId(2)]);
                assert_eq!(either.ids(), vec![DbId(1), DbId(2)]);
            }
        }
    }
}
