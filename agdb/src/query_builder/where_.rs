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

pub const DB_ELEMENT_ID_KEY: &str = "db_element_id";

/// Condition builder
pub struct Where<T: SearchQueryBuilder> {
    logic: QueryConditionLogic,
    modifier: QueryConditionModifier,
    conditions: Vec<Vec<QueryCondition>>,
    query: T,
}

/// Condition builder for `key` condition.
pub struct WhereKey<T: SearchQueryBuilder> {
    key: DbValue,
    where_: Where<T>,
}

/// Condition builder setting the logic operator.
pub struct WhereLogicOperator<T: SearchQueryBuilder>(pub Where<T>);

impl<T: SearchQueryBuilder> Where<T> {
    /// Sets the condition modifier for the following condition so
    /// that the search will continue beyond current element only
    /// if the condition is satisfied. For the opposite effect see
    /// `not_beyond()`.
    ///
    /// NOTE: This modifier only controls traversal (whether the search
    /// continues past an element). It does not affect which elements
    /// are selected by the conditions.
    ///
    /// Also note that `beyond()` does not block traversal from the
    /// starting element at distance 0; it only affects whether the
    /// search continues past elements where the modified condition
    /// is evaluated.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// // Only elements with `k` key will be followed during search.
    /// // The neighbor() condition selects the right elements.
    /// QueryBuilder::search().from(1).where_().neighbor().and().beyond().keys("k").query();
    ///
    /// // Only edges or nodes with exactly 1 edge are followed.
    /// QueryBuilder::search().from(1).where_().beyond().edge().or().edge_count(1);
    /// ```
    pub fn beyond(mut self) -> Self {
        self.modifier = QueryConditionModifier::Beyond;
        self
    }

    /// Sets the distance condition. It can be used both for accepting
    /// elements during search and for limiting the area of the search
    /// on the graph.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// // Search adjacent nodes that are exactly at distance 2 (neighbors) using a shorthand
    /// QueryBuilder::search().from(1).where_().neighbor().query();
    ///
    /// // Search at most to distance 2 (1 = first edge, 2 = neighbouring node)
    /// QueryBuilder::search().from(1).where_().distance(CountComparison::LessThanOrEqual(2)).query();
    ///
    /// // Start accepting elements at distance greater than 1 (2+)
    /// QueryBuilder::search().from(1).where_().distance(CountComparison::GreaterThan(1)).query();
    /// ```
    pub fn distance<Comp: Into<CountComparison>>(
        mut self,
        comparison: Comp,
    ) -> WhereLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Distance(comparison.into()),
        });

        WhereLogicOperator(self)
    }

    /// Only elements that are edges will pass this condition.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().from(1).where_().edge().query();
    /// ```
    pub fn edge(mut self) -> WhereLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Edge,
        });

        WhereLogicOperator(self)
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
    /// QueryBuilder::search().from(1).where_().edge_count(1).query(); // same as CountComparison::Equal(1)
    /// QueryBuilder::search().from(1).where_().edge_count(CountComparison::GreaterThan(1)).query();
    /// ```
    pub fn edge_count<Comp: Into<CountComparison>>(
        mut self,
        comparison: Comp,
    ) -> WhereLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::EdgeCount(comparison.into()),
        });

        WhereLogicOperator(self)
    }

    /// Only nodes can pass this condition and only if `edge_count_from`
    /// (outgoing/from edges) is compared true against `comparison`.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().from(1).where_().edge_count_from(1).query(); // same as CountComparison::Equal(1)
    /// QueryBuilder::search().from(1).where_().edge_count_from(CountComparison::GreaterThan(1)).query();
    /// ```
    pub fn edge_count_from<Comp: Into<CountComparison>>(
        mut self,
        comparison: Comp,
    ) -> WhereLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::EdgeCountFrom(comparison.into()),
        });

        WhereLogicOperator(self)
    }

    /// Only nodes can pass this condition and only if `edge_count_to`
    /// (incoming/to edges) is compared true against `comparison`.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().from(1).where_().edge_count_to(1).query(); // same as CountComparison::Equal(1)
    /// QueryBuilder::search().from(1).where_().edge_count_to(CountComparison::GreaterThan(0)).query();
    /// ```
    pub fn edge_count_to<Comp: Into<CountComparison>>(
        mut self,
        comparison: Comp,
    ) -> WhereLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::EdgeCountTo(comparison.into()),
        });

        WhereLogicOperator(self)
    }

    /// Convenience condition. If `E` returns `Some` from DbType::db_element_id()
    /// it is equivalent to `key("db_element_id").value(element_id)` otherwise
    /// it is equivalent to `keys(E::db_keys())`.
    pub fn element<E: DbType>(self) -> WhereLogicOperator<T> {
        if let Some(element_id) = E::db_element_id() {
            self.key(DB_ELEMENT_ID_KEY).value(element_id)
        } else {
            self.keys(E::db_keys())
        }
    }

    /// Only elements listed in `ids` will pass this condition. It is usually combined
    /// with a modifier like `not_beyond()` or `not()`.
    ///
    /// NOTE: Search query is NOT supported here and will be ignored.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// // Exclude element 1 from result (the starting element)
    /// QueryBuilder::search().from(1).where_().not().ids(1).query();
    ///
    /// // Do not continue the search beyond "alias" element
    /// QueryBuilder::search().from(1).where_().not_beyond().ids("alias").query();
    /// ```
    pub fn ids<I: Into<QueryIds>>(mut self, ids: I) -> WhereLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Ids(Into::<QueryIds>::into(ids).get_ids()),
        });

        WhereLogicOperator(self)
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
    /// // Includes only elements with property `String("k") == 1_i64`
    /// QueryBuilder::search().from(1).where_().key("k").value(Comparison::LessThan(1.into())).query();
    ///
    /// // Same as the `key("k").value(Comparison::Equal(1.into()))`
    /// QueryBuilder::search().from(1).where_().key("k").value(1).query();
    /// ```
    pub fn key<K: Into<DbValue>>(self, key: K) -> WhereKey<T> {
        WhereKey {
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
    /// // Include only elements with "k" property (key)
    /// QueryBuilder::search().from(1).where_().keys("k").query();
    ///
    /// // Includes only elements with either "a" or "b" properties (keys).
    /// QueryBuilder::search().from(1).where_().keys("a").or().keys("b").query();
    /// ```
    pub fn keys<K: Into<DbValues>>(mut self, keys: K) -> WhereLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Keys(Into::<DbValues>::into(keys).0),
        });

        WhereLogicOperator(self)
    }

    /// Convenience shorthand to select neighboring elements
    /// equivalent to `distance(CountComparison::Equal(2))`.
    pub fn neighbor(self) -> WhereLogicOperator<T> {
        self.distance(CountComparison::Equal(2))
    }

    /// Shortcut for `.distance(CountComparison::GreaterThan(v))`.
    pub fn distance_greater_than(self, v: u64) -> WhereLogicOperator<T> {
        self.distance(CountComparison::GreaterThan(v))
    }

    /// Shortcut for `.distance(CountComparison::GreaterThanOrEqual(v))`.
    pub fn distance_greater_than_or_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.distance(CountComparison::GreaterThanOrEqual(v))
    }

    /// Shortcut for `.distance(CountComparison::LessThan(v))`.
    pub fn distance_less_than(self, v: u64) -> WhereLogicOperator<T> {
        self.distance(CountComparison::LessThan(v))
    }

    /// Shortcut for `.distance(CountComparison::LessThanOrEqual(v))`.
    pub fn distance_less_than_or_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.distance(CountComparison::LessThanOrEqual(v))
    }

    /// Shortcut for `.distance(CountComparison::NotEqual(v))`.
    pub fn distance_not_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.distance(CountComparison::NotEqual(v))
    }

    /// Shortcut for `.edge_count(CountComparison::GreaterThan(v))`.
    pub fn edge_count_greater_than(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count(CountComparison::GreaterThan(v))
    }

    /// Shortcut for `.edge_count(CountComparison::GreaterThanOrEqual(v))`.
    pub fn edge_count_greater_than_or_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count(CountComparison::GreaterThanOrEqual(v))
    }

    /// Shortcut for `.edge_count(CountComparison::LessThan(v))`.
    pub fn edge_count_less_than(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count(CountComparison::LessThan(v))
    }

    /// Shortcut for `.edge_count(CountComparison::LessThanOrEqual(v))`.
    pub fn edge_count_less_than_or_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count(CountComparison::LessThanOrEqual(v))
    }

    /// Shortcut for `.edge_count(CountComparison::NotEqual(v))`.
    pub fn edge_count_not_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count(CountComparison::NotEqual(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::GreaterThan(v))`.
    pub fn edge_count_from_greater_than(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_from(CountComparison::GreaterThan(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::GreaterThanOrEqual(v))`.
    pub fn edge_count_from_greater_than_or_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_from(CountComparison::GreaterThanOrEqual(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::LessThan(v))`.
    pub fn edge_count_from_less_than(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_from(CountComparison::LessThan(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::LessThanOrEqual(v))`.
    pub fn edge_count_from_less_than_or_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_from(CountComparison::LessThanOrEqual(v))
    }

    /// Shortcut for `.edge_count_from(CountComparison::NotEqual(v))`.
    pub fn edge_count_from_not_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_from(CountComparison::NotEqual(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::GreaterThan(v))`.
    pub fn edge_count_to_greater_than(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_to(CountComparison::GreaterThan(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::GreaterThanOrEqual(v))`.
    pub fn edge_count_to_greater_than_or_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_to(CountComparison::GreaterThanOrEqual(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::LessThan(v))`.
    pub fn edge_count_to_less_than(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_to(CountComparison::LessThan(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::LessThanOrEqual(v))`.
    pub fn edge_count_to_less_than_or_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_to(CountComparison::LessThanOrEqual(v))
    }

    /// Shortcut for `.edge_count_to(CountComparison::NotEqual(v))`.
    pub fn edge_count_to_not_equal(self, v: u64) -> WhereLogicOperator<T> {
        self.edge_count_to(CountComparison::NotEqual(v))
    }

    /// Only elements that are nodes will pass this condition.
    ///    
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().from(1).where_().node().query();
    /// ```
    pub fn node(mut self) -> WhereLogicOperator<T> {
        self.add_condition(QueryCondition {
            logic: self.logic,
            modifier: self.modifier,
            data: QueryConditionData::Node,
        });

        WhereLogicOperator(self)
    }

    /// Sets the condition modifier reversing the outcome of the following
    /// condition.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// // Includes elements WITHOUT the "k" property (key).
    /// QueryBuilder::search().from(1).where_().not().keys("k").query();
    /// ```
    #[allow(clippy::should_implement_trait)]
    pub fn not(mut self) -> Self {
        self.modifier = QueryConditionModifier::Not;

        self
    }

    /// Sets the condition modifier for the following condition so
    /// that the search will NOT continue beyond current element only
    /// if the condition IS satisfied. For the opposite effect see
    /// `beyond()`.
    ///
    /// NOTE: This modifier only controls traversal (whether the search
    /// stops at an element). It does not affect element selection.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// // Elements with `k` key will NOT be followed during search.
    /// QueryBuilder::search().from(1).where_().not_beyond().keys("k").query();
    ///
    /// // Elements 1 and 2 will NOT be followed during search.
    /// QueryBuilder::search().from(1).where_().not_beyond().ids([1, 2]);
    /// ```
    pub fn not_beyond(mut self) -> Self {
        self.modifier = QueryConditionModifier::NotBeyond;

        self
    }

    /// Starts a sub-condition (it semantically represents an open bracket). The
    /// conditions in a sub-condition are collapsed into single condition when
    /// evaluated and passed to the previous level. Any condition modifiers can still
    /// apply to the collapsed condition if applied on the `where_()` condition.
    ///
    /// # Examples
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// // Select only neighbor elements (= nodes)
    /// // but only follow elements with "k" property
    /// // or nodes (this is to follow the starting node)
    /// QueryBuilder::search()
    ///   .from(1)
    ///   .where_()
    ///   .neighbor()
    ///   .and()
    ///   .beyond()
    ///   .where_()
    ///   .keys("k")
    ///   .or()
    ///   .node()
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

impl<T: SearchQueryBuilder> WhereKey<T> {
    /// Sets the value of the `key` condition to `comparison`. Taking comparison method. If
    /// a value is provided without a method it will default to `Comparison::Equal`).
    pub fn value<Comp: Into<Comparison>>(mut self, comparison: Comp) -> WhereLogicOperator<T> {
        let condition = QueryCondition {
            logic: self.where_.logic,
            modifier: self.where_.modifier,
            data: QueryConditionData::KeyValue(KeyValueComparison {
                key: self.key,
                value: comparison.into(),
            }),
        };
        self.where_.add_condition(condition);
        WhereLogicOperator(self.where_)
    }

    /// Shortcut for `.value(Comparison::GreaterThan(v.into()))`.
    pub fn greater_than<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::GreaterThan(v.into()))
    }

    /// Shortcut for `.value(Comparison::GreaterThanOrEqual(v.into()))`.
    pub fn greater_than_or_equal<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::GreaterThanOrEqual(v.into()))
    }

    /// Shortcut for `.value(Comparison::LessThan(v.into()))`.
    pub fn less_than<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::LessThan(v.into()))
    }

    /// Shortcut for `.value(Comparison::LessThanOrEqual(v.into()))`.
    pub fn less_than_or_equal<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::LessThanOrEqual(v.into()))
    }

    /// Shortcut for `.value(Comparison::NotEqual(v.into()))`.
    pub fn not_equal<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::NotEqual(v.into()))
    }

    /// Shortcut for `.value(Comparison::Contains(v.into()))`.
    pub fn contains<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::Contains(v.into()))
    }

    /// Shortcut for `.value(Comparison::StartsWith(v.into()))`.
    pub fn starts_with<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::StartsWith(v.into()))
    }

    /// Shortcut for `.value(Comparison::EndsWith(v.into()))`.
    pub fn ends_with<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::EndsWith(v.into()))
    }

    /// Shortcut for `.value(Comparison::Any(v.into()))`.
    pub fn any<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::Any(v.into()))
    }

    /// Shortcut for `.value(Comparison::Regex(v.into()))`.
    pub fn regex<V: Into<DbValue>>(self, v: V) -> WhereLogicOperator<T> {
        self.value(Comparison::Regex(v.into()))
    }
}

impl<T: SearchQueryBuilder> WhereLogicOperator<T> {
    /// Sets the logic operator for the following condition
    /// to logical AND (&&). The condition passes only if
    /// both sides evaluates to `true`. There is no operator
    /// precedence: the conditions of a level are combined strictly
    /// from left to right, so `a.or().b.and().c` is `(a || b) && c`.
    /// Use `where_()` / `end_where()` to group otherwise.
    pub fn and(self) -> Where<T> {
        Where {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
            conditions: self.0.conditions,
            query: self.0.query,
        }
    }

    /// Closes the current level condition level returning
    /// to the previous one. It semantically represents a
    /// closing bracket.
    pub fn end_where(mut self) -> WhereLogicOperator<T> {
        self.0.collapse_conditions();

        WhereLogicOperator(self.0)
    }

    /// Sets the logic operator for the following condition
    /// to logical OR (||). The condition passes if
    /// either side evaluates to `true`. There is no operator
    /// precedence: the conditions of a level are combined strictly
    /// from left to right, so `a.and().b.or().c` is `(a && b) || c`.
    /// Use `where_()` / `end_where()` to group otherwise.
    pub fn or(self) -> Where<T> {
        Where {
            logic: QueryConditionLogic::Or,
            modifier: QueryConditionModifier::None,
            conditions: self.0.conditions,
            query: self.0.query,
        }
    }

    /// Returns the built `SearchQuery` object.
    pub fn query(mut self) -> T {
        while self.0.collapse_conditions() {}

        if !self.0.query.search_mut().conditions.is_empty() {
            let existing_conditions = std::mem::take(&mut self.0.query.search_mut().conditions);
            self.0.conditions[0].extend(existing_conditions);
        }

        std::mem::swap(
            &mut self.0.query.search_mut().conditions,
            &mut self.0.conditions[0],
        );

        self.0.query
    }
}

#[cfg(test)]
#[allow(non_snake_case)]
mod test {
    use super::*;
    use crate::QueryBuilder;
    use crate::SearchQuery;
    use crate::query_builder::test_helpers::*;

    type Op = WhereLogicOperator<SearchQuery>;
    type Shortcut = fn(Where<SearchQuery>, u64) -> Op;

    fn where_() -> Where<SearchQuery> {
        QueryBuilder::search().from(1).where_()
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

    fn conditions(op: Op) -> Vec<QueryCondition> {
        op.query().conditions
    }

    mod r#where {
        use super::*;

        mod beyond {
            use super::*;

            #[test]
            fn beyond_should_set_the_modifier_of_the_next_condition() {
                assert_eq!(
                    conditions(where_().beyond().node()),
                    vec![cond(
                        QueryConditionLogic::And,
                        QueryConditionModifier::Beyond,
                        QueryConditionData::Node
                    )]
                );
            }
        }

        mod distance {
            use super::*;

            #[test]
            fn distance_should_accept_count_comparison_or_number() {
                assert_eq!(
                    conditions(where_().distance(2)),
                    vec![and(QueryConditionData::Distance(CountComparison::Equal(2)))]
                );
                assert_eq!(
                    conditions(where_().distance(CountComparison::LessThan(4))),
                    vec![and(QueryConditionData::Distance(
                        CountComparison::LessThan(4)
                    ))]
                );
            }

            #[test]
            fn distance_shortcuts_should_use_their_comparison() {
                let table: [(Shortcut, CountComparison); 5] = [
                    (
                        Where::distance_greater_than,
                        CountComparison::GreaterThan(3),
                    ),
                    (
                        Where::distance_greater_than_or_equal,
                        CountComparison::GreaterThanOrEqual(3),
                    ),
                    (Where::distance_less_than, CountComparison::LessThan(3)),
                    (
                        Where::distance_less_than_or_equal,
                        CountComparison::LessThanOrEqual(3),
                    ),
                    (Where::distance_not_equal, CountComparison::NotEqual(3)),
                ];

                for (shortcut, expected) in table {
                    assert_eq!(
                        conditions(shortcut(where_(), 3)),
                        vec![and(QueryConditionData::Distance(expected.clone()))],
                        "comparison: {expected:?}"
                    );
                }
            }
        }

        mod edge {
            use super::*;

            #[test]
            fn edge_should_add_the_edge_condition() {
                assert_eq!(
                    conditions(where_().edge()),
                    vec![and(QueryConditionData::Edge)]
                );
            }
        }

        mod edge_count {
            use super::*;

            #[test]
            fn edge_count_should_accept_count_comparison_or_number() {
                assert_eq!(
                    conditions(where_().edge_count(2)),
                    vec![and(QueryConditionData::EdgeCount(CountComparison::Equal(
                        2
                    )))]
                );
                assert_eq!(
                    conditions(where_().edge_count(CountComparison::NotEqual(0))),
                    vec![and(QueryConditionData::EdgeCount(
                        CountComparison::NotEqual(0)
                    ))]
                );
            }

            #[test]
            fn edge_count_shortcuts_should_use_their_comparison() {
                let table: [(Shortcut, CountComparison); 5] = [
                    (
                        Where::edge_count_greater_than,
                        CountComparison::GreaterThan(3),
                    ),
                    (
                        Where::edge_count_greater_than_or_equal,
                        CountComparison::GreaterThanOrEqual(3),
                    ),
                    (Where::edge_count_less_than, CountComparison::LessThan(3)),
                    (
                        Where::edge_count_less_than_or_equal,
                        CountComparison::LessThanOrEqual(3),
                    ),
                    (Where::edge_count_not_equal, CountComparison::NotEqual(3)),
                ];

                for (shortcut, expected) in table {
                    assert_eq!(
                        conditions(shortcut(where_(), 3)),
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
                    conditions(where_().edge_count_from(2)),
                    vec![and(QueryConditionData::EdgeCountFrom(
                        CountComparison::Equal(2)
                    ))]
                );
                assert_eq!(
                    conditions(where_().edge_count_from(CountComparison::LessThan(5))),
                    vec![and(QueryConditionData::EdgeCountFrom(
                        CountComparison::LessThan(5)
                    ))]
                );
            }

            #[test]
            fn edge_count_from_shortcuts_should_use_their_comparison() {
                let table: [(Shortcut, CountComparison); 5] = [
                    (
                        Where::edge_count_from_greater_than,
                        CountComparison::GreaterThan(3),
                    ),
                    (
                        Where::edge_count_from_greater_than_or_equal,
                        CountComparison::GreaterThanOrEqual(3),
                    ),
                    (
                        Where::edge_count_from_less_than,
                        CountComparison::LessThan(3),
                    ),
                    (
                        Where::edge_count_from_less_than_or_equal,
                        CountComparison::LessThanOrEqual(3),
                    ),
                    (
                        Where::edge_count_from_not_equal,
                        CountComparison::NotEqual(3),
                    ),
                ];

                for (shortcut, expected) in table {
                    assert_eq!(
                        conditions(shortcut(where_(), 3)),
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
                    conditions(where_().edge_count_to(2)),
                    vec![and(QueryConditionData::EdgeCountTo(
                        CountComparison::Equal(2)
                    ))]
                );
                assert_eq!(
                    conditions(where_().edge_count_to(CountComparison::GreaterThan(1))),
                    vec![and(QueryConditionData::EdgeCountTo(
                        CountComparison::GreaterThan(1)
                    ))]
                );
            }

            #[test]
            fn edge_count_to_shortcuts_should_use_their_comparison() {
                let table: [(Shortcut, CountComparison); 5] = [
                    (
                        Where::edge_count_to_greater_than,
                        CountComparison::GreaterThan(3),
                    ),
                    (
                        Where::edge_count_to_greater_than_or_equal,
                        CountComparison::GreaterThanOrEqual(3),
                    ),
                    (Where::edge_count_to_less_than, CountComparison::LessThan(3)),
                    (
                        Where::edge_count_to_less_than_or_equal,
                        CountComparison::LessThanOrEqual(3),
                    ),
                    (Where::edge_count_to_not_equal, CountComparison::NotEqual(3)),
                ];

                for (shortcut, expected) in table {
                    assert_eq!(
                        conditions(shortcut(where_(), 3)),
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
                    conditions(where_().element::<Switched>()),
                    vec![and(QueryConditionData::Keys(vec!["k".into()]))]
                );
            }

            #[test]
            fn element_with_element_id_should_compare_the_element_id_key() {
                Switched::set_element_id(Some("tagged"));

                assert_eq!(
                    conditions(where_().element::<Switched>()),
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
                    conditions(where_().ids([1.into(), crate::QueryId::from("a")])),
                    vec![and(QueryConditionData::Ids(vec![1.into(), "a".into()]))]
                );
                assert_eq!(
                    conditions(where_().ids(1)),
                    vec![and(QueryConditionData::Ids(vec![1.into()]))]
                );
            }

            #[test]
            fn ids_with_search_should_be_ignored() {
                assert_eq!(
                    conditions(where_().ids(QueryBuilder::search().from(1).query())),
                    vec![and(QueryConditionData::Ids(vec![]))]
                );
            }
        }

        mod key {
            use super::*;

            #[test]
            fn key_should_start_a_key_value_condition() {
                let key = where_().key("k");

                assert_eq!(key.key, "k".into());
            }
        }

        mod keys {
            use super::*;

            #[test]
            fn keys_should_accept_one_or_many() {
                assert_eq!(
                    conditions(where_().keys("a")),
                    vec![and(QueryConditionData::Keys(vec!["a".into()]))]
                );
                assert_eq!(
                    conditions(where_().keys(["a", "b"])),
                    vec![and(QueryConditionData::Keys(vec!["a".into(), "b".into()]))]
                );
                assert_eq!(
                    conditions(where_().keys(Vec::<String>::new())),
                    vec![and(QueryConditionData::Keys(vec![]))]
                );
            }
        }

        mod neighbor {
            use super::*;

            #[test]
            fn neighbor_should_be_distance_equal_two() {
                assert_eq!(
                    conditions(where_().neighbor()),
                    conditions(where_().distance(CountComparison::Equal(2)))
                );
            }
        }

        mod node {
            use super::*;

            #[test]
            fn node_should_add_the_node_condition() {
                assert_eq!(
                    conditions(where_().node()),
                    vec![and(QueryConditionData::Node)]
                );
            }
        }

        mod not {
            use super::*;

            #[test]
            fn not_should_set_the_modifier_of_the_next_condition_only() {
                assert_eq!(
                    conditions(where_().not().node().and().edge()),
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

        mod not_beyond {
            use super::*;

            #[test]
            fn not_beyond_should_set_the_modifier_of_the_next_condition() {
                assert_eq!(
                    conditions(where_().not_beyond().ids("a")),
                    vec![cond(
                        QueryConditionLogic::And,
                        QueryConditionModifier::NotBeyond,
                        QueryConditionData::Ids(vec!["a".into()])
                    )]
                );
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_nest_conditions_until_end_where() {
                let conditions = conditions(
                    where_()
                        .node()
                        .or()
                        .where_()
                        .edge()
                        .and()
                        .distance(1)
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
                            and(QueryConditionData::Distance(CountComparison::Equal(1))),
                        ])),
                        and(QueryConditionData::Keys(vec!["k".into()])),
                    ]
                );
            }

            #[test]
            fn where__should_collapse_unclosed_levels_on_query() {
                let conditions = conditions(where_().where_().where_().node());

                assert_eq!(
                    conditions,
                    vec![and(QueryConditionData::Where(vec![and(
                        QueryConditionData::Where(vec![and(QueryConditionData::Node)])
                    )]))]
                );
            }

            #[test]
            fn where__should_keep_the_modifier_of_the_group() {
                let conditions = conditions(where_().not().where_().node());

                assert_eq!(
                    conditions,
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
                let where_ = Where::new(SearchQuery::new());

                assert_eq!(where_.conditions, vec![vec![]]);
                assert_eq!(where_.logic, QueryConditionLogic::And);
                assert_eq!(where_.modifier, QueryConditionModifier::None);
            }
        }

        mod add_condition {
            use super::*;

            #[test]
            #[should_panic(expected = "Conditions should not be empty")]
            fn add_condition_without_levels_should_panic() {
                let mut where_ = Where::new(SearchQuery::new());
                where_.conditions.clear();

                where_.add_condition(and(QueryConditionData::Node));
            }
        }

        mod collapse_conditions {
            use super::*;

            #[test]
            fn collapse_conditions_without_group_should_do_nothing() {
                let mut where_ = Where::<SearchQuery> {
                    logic: QueryConditionLogic::And,
                    modifier: QueryConditionModifier::None,
                    conditions: vec![vec![], vec![]],
                    query: SearchQuery::new(),
                };

                assert!(!where_.collapse_conditions());
            }

            #[test]
            fn collapse_conditions_single_level_should_do_nothing() {
                let mut where_ = Where::new(SearchQuery::new());

                assert!(!where_.collapse_conditions());
            }

            #[test]
            fn collapse_conditions_should_move_the_last_level_into_the_group() {
                let mut where_ = where_().where_().where_().node().0;

                assert_eq!(where_.conditions.len(), 3);
                assert!(where_.collapse_conditions());
                assert_eq!(where_.conditions.len(), 2);
                assert!(where_.collapse_conditions());
                assert_eq!(where_.conditions.len(), 1);
                assert!(!where_.collapse_conditions());
            }
        }
    }

    mod where_key {
        use super::*;

        mod value {
            use super::*;

            #[test]
            fn value_should_default_to_equal_for_plain_values() {
                assert_eq!(
                    conditions(where_().key("k").value(1)),
                    vec![and(key_value("k", Comparison::Equal(1.into())))]
                );
                assert_eq!(
                    conditions(where_().key("k").value("text")),
                    vec![and(key_value("k", Comparison::Equal("text".into())))]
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
                        conditions(where_().key("k").value(comparison.clone())),
                        vec![and(key_value("k", comparison.clone()))],
                        "comparison: {comparison:?}"
                    );
                }
            }

            #[test]
            fn value_should_keep_logic_and_modifier() {
                assert_eq!(
                    conditions(where_().node().or().not().key("k").value(1)),
                    vec![
                        and(QueryConditionData::Node),
                        cond(
                            QueryConditionLogic::Or,
                            QueryConditionModifier::Not,
                            key_value("k", Comparison::Equal(1.into()))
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
                    conditions(WhereKey::greater_than(where_().key("k"), 1)),
                    vec![and(key_value("k", Comparison::GreaterThan(1.into())))]
                );
            }
        }

        mod greater_than_or_equal {
            use super::*;

            #[test]
            fn greater_than_or_equal_should_use_the_greater_than_or_equal_comparison() {
                assert_eq!(
                    conditions(WhereKey::greater_than_or_equal(where_().key("k"), 1)),
                    vec![and(key_value(
                        "k",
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
                    conditions(WhereKey::less_than(where_().key("k"), 1)),
                    vec![and(key_value("k", Comparison::LessThan(1.into())))]
                );
            }
        }

        mod less_than_or_equal {
            use super::*;

            #[test]
            fn less_than_or_equal_should_use_the_less_than_or_equal_comparison() {
                assert_eq!(
                    conditions(WhereKey::less_than_or_equal(where_().key("k"), 1)),
                    vec![and(key_value("k", Comparison::LessThanOrEqual(1.into())))]
                );
            }
        }

        mod not_equal {
            use super::*;

            #[test]
            fn not_equal_should_use_the_not_equal_comparison() {
                assert_eq!(
                    conditions(WhereKey::not_equal(where_().key("k"), 1)),
                    vec![and(key_value("k", Comparison::NotEqual(1.into())))]
                );
            }
        }

        mod contains {
            use super::*;

            #[test]
            fn contains_should_use_the_contains_comparison() {
                assert_eq!(
                    conditions(WhereKey::contains(where_().key("k"), 1)),
                    vec![and(key_value("k", Comparison::Contains(1.into())))]
                );
            }
        }

        mod starts_with {
            use super::*;

            #[test]
            fn starts_with_should_use_the_starts_with_comparison() {
                assert_eq!(
                    conditions(WhereKey::starts_with(where_().key("k"), 1)),
                    vec![and(key_value("k", Comparison::StartsWith(1.into())))]
                );
            }
        }

        mod ends_with {
            use super::*;

            #[test]
            fn ends_with_should_use_the_ends_with_comparison() {
                assert_eq!(
                    conditions(WhereKey::ends_with(where_().key("k"), 1)),
                    vec![and(key_value("k", Comparison::EndsWith(1.into())))]
                );
            }
        }

        mod any {
            use super::*;

            #[test]
            fn any_should_use_the_any_comparison() {
                assert_eq!(
                    conditions(WhereKey::any(where_().key("k"), 1)),
                    vec![and(key_value("k", Comparison::Any(1.into())))]
                );
            }
        }

        mod regex {
            use super::*;

            #[test]
            fn regex_should_use_the_regex_comparison() {
                assert_eq!(
                    conditions(WhereKey::regex(where_().key("k"), 1)),
                    vec![and(key_value("k", Comparison::Regex(1.into())))]
                );
            }
        }
    }

    mod where_logic_operator {
        use super::*;

        mod and {
            use super::*;

            #[test]
            fn and_should_reset_logic_and_modifier() {
                let where_ = where_().not().node().or().node().and();

                assert_eq!(where_.logic, QueryConditionLogic::And);
                assert_eq!(where_.modifier, QueryConditionModifier::None);
                assert_eq!(where_.conditions[0].len(), 2);
            }
        }

        mod end_where {
            use super::*;

            #[test]
            fn end_where_without_open_group_should_do_nothing() {
                assert_eq!(
                    conditions(where_().node().end_where()),
                    vec![and(QueryConditionData::Node)]
                );
            }

            #[test]
            fn end_where_should_close_only_one_level() {
                let conditions = conditions(
                    where_()
                        .where_()
                        .where_()
                        .node()
                        .end_where()
                        .and()
                        .edge()
                        .end_where(),
                );

                assert_eq!(
                    conditions,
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
                let where_ = where_().not().node().or();

                assert_eq!(where_.logic, QueryConditionLogic::Or);
                assert_eq!(where_.modifier, QueryConditionModifier::None);
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_set_the_conditions() {
                let query = where_().node().and().edge().query();

                assert_eq!(
                    query,
                    SearchQuery {
                        origin: 1.into(),
                        conditions: vec![
                            and(QueryConditionData::Node),
                            and(QueryConditionData::Edge)
                        ],
                        ..SearchQuery::new()
                    }
                );
            }

            #[test]
            fn query_should_append_existing_conditions_after_the_new_ones() {
                Switched::set_element_id(Some("tagged"));
                let query = QueryBuilder::select()
                    .element::<Switched>()
                    .search()
                    .from(1)
                    .where_()
                    .node()
                    .query();

                assert_eq!(
                    query.ids,
                    QueryIds::Search(SearchQuery {
                        origin: 1.into(),
                        limit: 1,
                        conditions: vec![
                            and(QueryConditionData::Node),
                            and(key_value(
                                DB_ELEMENT_ID_KEY,
                                Comparison::Equal("tagged".into())
                            )),
                        ],
                        ..SearchQuery::new()
                    })
                );
            }

            #[test]
            fn query_with_existing_conditions_on_search_query_should_put_new_ones_first() {
                let existing = and(QueryConditionData::Edge);
                let query = Where::new(SearchQuery {
                    conditions: vec![existing.clone()],
                    ..SearchQuery::new()
                })
                .node()
                .query();

                assert_eq!(
                    query.conditions,
                    vec![and(QueryConditionData::Node), existing]
                );
            }

            #[test]
            fn query_should_filter_the_same_on_every_storage() {
                let query = QueryBuilder::search()
                    .from("a")
                    .where_()
                    .node()
                    .and()
                    .key("k")
                    .greater_than(1)
                    .query();

                let outcome = exec_on_every_storage(&query).unwrap();

                assert_eq!(outcome.ids(), vec![crate::DbId(2)]);

                let any = QueryBuilder::search()
                    .from("a")
                    .where_()
                    .edge()
                    .or()
                    .node()
                    .query();

                assert_eq!(exec_on_every_storage(&any).unwrap().ids().len(), 6);
            }

            #[test]
            fn query_beyond_should_stop_searching_on_every_storage() {
                let query = QueryBuilder::search()
                    .from("a")
                    .where_()
                    .not_beyond()
                    .ids("b")
                    .query();

                let outcome = exec_on_every_storage(&query).unwrap();

                assert!(!outcome.ids().contains(&crate::DbId(-2)));
            }

            #[test]
            fn query_should_work_for_other_query_types() {
                let select = QueryBuilder::select()
                    .values("k")
                    .search()
                    .from("a")
                    .where_()
                    .node()
                    .query();
                let remove = QueryBuilder::remove()
                    .search()
                    .from("a")
                    .where_()
                    .edge()
                    .query();

                assert_eq!(
                    select.ids,
                    QueryIds::Search(QueryBuilder::search().from("a").where_().node().query())
                );
                assert_eq!(
                    remove.0,
                    QueryIds::Search(QueryBuilder::search().from("a").where_().edge().query())
                );
            }
        }
    }
}
