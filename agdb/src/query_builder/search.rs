use super::where_::Where;
use super::where_filter::WhereFilter;
use crate::Comparison;
use crate::DbValue;
use crate::QueryCondition;
use crate::QueryConditionData;
use crate::QueryConditionLogic;
use crate::QueryConditionModifier;
use crate::QueryId;
use crate::SearchQuery;
use crate::SearchQueryAlgorithm;
use crate::db::db_key_order::DbKeyOrders;
use crate::query::query_condition::KeyValueComparison;

pub trait SearchQueryBuilder {
    fn search_mut(&mut self) -> &mut SearchQuery;
}

/// Search builder query.
pub struct Search<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose search origin
/// and other parameters.
pub struct SearchFrom<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose search destination
/// and other parameters.
pub struct SearchTo<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose an index to search
/// instead of the graph search.
pub struct SearchIndex<T: SearchQueryBuilder> {
    pub index: DbValue,
    pub query: T,
}

/// Search builder query that lets you choose a value to find
/// in the index.
pub struct SearchIndexValue<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose limit and offset.
pub struct SearchOrderBy<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose conditions.
pub struct SelectLimit<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose limit.
pub struct SelectOffset<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose limit and where (index searches).
pub struct SelectIndexLimit<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose limit and where (index searches).
pub struct SelectIndexOffset<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose limit, offset and where (index searches).
pub struct SearchIndexOrderBy<T: SearchQueryBuilder>(pub T);

/// Search builder query that lets you choose search origin
/// and other parameters.
pub struct SearchAlgorithm<T: SearchQueryBuilder>(pub T);

impl<T: SearchQueryBuilder> Search<T> {
    /// Use breadth-first (BFS) search algorithm. This option is redundant as
    /// BFS is the default. BFS means each level of the graph is examined in full
    /// before advancing to the next level. E.g. all edges coming from a node,
    /// then all the nodes connected to them in the same order. Then all edges
    /// coming from each of those nodes etc.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().breadth_first().from(1);
    /// QueryBuilder::search().breadth_first().to(1);
    /// ```
    pub fn breadth_first(mut self) -> SearchAlgorithm<T> {
        self.0.search_mut().algorithm = SearchQueryAlgorithm::BreadthFirst;
        SearchAlgorithm(self.0)
    }

    /// Use depth-first (DFS) search algorithm. DFS means each element is followed
    /// up to its dead end (or already visited element) before examining a next element.
    /// The algorithm is exhausting each path before backtracking one step at a time to
    /// try another when it reaches the end in any direction.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().depth_first().from(1);
    /// QueryBuilder::search().depth_first().to(1);
    /// ```
    pub fn depth_first(mut self) -> SearchAlgorithm<T> {
        self.0.search_mut().algorithm = SearchQueryAlgorithm::DepthFirst;
        SearchAlgorithm(self.0)
    }

    /// Searches all elements (nodes & edges) in the database disregarding the graph
    /// structure or any relationships between elements. This performs linear search
    /// through the entire database which may be prohibitively expensive. Consider
    /// using `limit()`.
    ///
    /// Note: While the full range of conditions can be used some conditions do not
    /// make logical sense (e.g. distance, beyond, edge_count etc.).
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().elements().order_by([DbKeyOrder::Asc("k".into())]);
    /// QueryBuilder::search().elements().offset(5);
    /// QueryBuilder::search().elements().limit(10);
    /// QueryBuilder::search().elements().where_();
    /// ```
    pub fn elements(mut self) -> SearchTo<T> {
        self.0.search_mut().algorithm = SearchQueryAlgorithm::Elements;
        SearchTo(self.0)
    }

    /// Searches an index specified by `key`. This is to provide fast lookup of
    /// specific elements with particular key-value pair.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1);
    /// ```
    pub fn index<K: Into<DbValue>>(self, key: K) -> SearchIndex<T> {
        SearchIndex {
            index: key.into(),
            query: self.0,
        }
    }

    /// Sets the origin of the search.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().from(1).query();
    /// QueryBuilder::search().from(1).to(2);
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]);
    /// QueryBuilder::search().from(1).offset(5);
    /// QueryBuilder::search().from(1).limit(10);
    /// QueryBuilder::search().from(1).where_();
    /// ```
    pub fn from<I: Into<QueryId>>(mut self, id: I) -> SearchFrom<T> {
        self.0.search_mut().origin = id.into();
        SearchFrom(self.0)
    }

    /// Reverses the search setting only the destination. Reverse search
    /// follows the edges in reverse (to<-from).
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().to(1).order_by([DbKeyOrder::Asc("k".into())]);
    /// QueryBuilder::search().to(1).offset(5);
    /// QueryBuilder::search().to(1).limit(10);
    /// QueryBuilder::search().to(1).where_();
    /// ```
    pub fn to<I: Into<QueryId>>(mut self, id: I) -> SearchTo<T> {
        self.0.search_mut().destination = id.into();
        SearchTo(self.0)
    }
}

impl<T: SearchQueryBuilder> SearchAlgorithm<T> {
    /// Sets the origin of the search.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().depth_first().from(1).query();
    /// QueryBuilder::search().depth_first().from(1).to(2);
    /// QueryBuilder::search().depth_first().from(1).order_by([DbKeyOrder::Asc("k".into())]);
    /// QueryBuilder::search().depth_first().from(1).offset(5);
    /// QueryBuilder::search().depth_first().from(1).limit(10);
    /// QueryBuilder::search().depth_first().from(1).where_();
    /// ```
    pub fn from<I: Into<QueryId>>(mut self, id: I) -> SearchFrom<T> {
        self.0.search_mut().origin = id.into();
        SearchFrom(self.0)
    }

    /// Reverses the search setting only the destination. Reverse search
    /// follows the edges in reverse (to<-x<-from).
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().depth_first().to(1).order_by([DbKeyOrder::Asc("k".into())]);
    /// QueryBuilder::search().depth_first().to(1).offset(5);
    /// QueryBuilder::search().depth_first().to(1).limit(10);
    /// QueryBuilder::search().depth_first().to(1).where_();
    /// ```
    pub fn to<I: Into<QueryId>>(mut self, id: I) -> SearchTo<T> {
        self.0.search_mut().destination = id.into();
        SearchTo(self.0)
    }
}

impl<T: SearchQueryBuilder> SearchFrom<T> {
    /// Sets the limit to number of ids returned. If during the search
    /// the `limit + offset` is hit the search ends and the result is returned.
    /// However when doing a path search or requesting ordering of the result
    /// the search is first completed before the limit is applied.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().from(1).limit(10).query();
    /// QueryBuilder::search().from(1).limit(10).where_();
    /// ```
    pub fn limit(mut self, value: u64) -> SelectLimit<T> {
        self.0.search_mut().limit = value;
        SelectLimit(self.0)
    }

    /// Sets the offset to the ids returned. If during the search
    /// the `limit + offset` is hit the search ends and the result is
    /// returned. The `offset` ids will be skipped in the result.
    /// However when doing a path search or requesting ordering of the
    /// result the search is first completed before the limit is applied.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().from(1).offset(10).query();
    /// QueryBuilder::search().from(1).offset(10).limit(5);
    /// QueryBuilder::search().from(1).offset(10).where_();
    /// ```
    pub fn offset(mut self, value: u64) -> SelectOffset<T> {
        self.0.search_mut().offset = value;
        SelectOffset(self.0)
    }

    /// Orders the result by `keys`.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]).query();
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10);
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]).limit(5);
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]).where_();
    /// ```
    pub fn order_by<K: Into<DbKeyOrders>>(mut self, keys: K) -> SearchOrderBy<T> {
        self.0.search_mut().order_by = Into::<DbKeyOrders>::into(keys).0;
        SearchOrderBy(self.0)
    }

    /// Returns the built query object.
    pub fn query(self) -> T {
        self.0
    }

    /// Sets the destination (to) and changes the search algorithm to path search
    /// using the A* algorithm.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().from(1).to(2).query();
    /// QueryBuilder::search().from(1).to(2).order_by([DbKeyOrder::Asc("k".into())]);
    /// QueryBuilder::search().from(1).to(2).offset(10);
    /// QueryBuilder::search().from(1).to(2).limit(5);
    /// QueryBuilder::search().from(1).to(2).where_();
    /// ```
    pub fn to<I: Into<QueryId>>(mut self, id: I) -> SearchTo<T> {
        self.0.search_mut().destination = id.into();
        SearchTo(self.0)
    }

    /// Starts the condition builder.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().from(1).where_().node();
    /// QueryBuilder::search().from(1).where_().edge();
    /// QueryBuilder::search().from(1).where_().distance(1);
    /// QueryBuilder::search().from(1).where_().ids(1);
    /// QueryBuilder::search().from(1).where_().keys("k");
    /// QueryBuilder::search().from(1).where_().key("k");
    /// QueryBuilder::search().from(1).where_().edge_count(1);
    /// QueryBuilder::search().from(1).where_().edge_count_from(CountComparison::LessThan(1));
    /// QueryBuilder::search().from(1).where_().edge_count_to(CountComparison::GreaterThan(1));
    /// QueryBuilder::search().from(1).where_().where_();
    /// QueryBuilder::search().from(1).where_().not();
    /// QueryBuilder::search().from(1).where_().beyond();
    /// QueryBuilder::search().from(1).where_().not_beyond();
    /// ```
    pub fn where_(self) -> Where<T> {
        Where::new(self.0)
    }
}

impl<T: SearchQueryBuilder> SearchOrderBy<T> {
    /// Sets the limit to number of ids returned. If during the search
    /// the `limit + offset` is hit the search ends and the result is returned.
    /// However when doing a path search or requesting ordering of the result
    /// the search is first completed before the limit is applied.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]).limit(10).query();
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]).limit(10).where_();
    /// ```
    pub fn limit(mut self, value: u64) -> SelectLimit<T> {
        self.0.search_mut().limit = value;
        SelectLimit(self.0)
    }

    /// Sets the offset to the ids returned. If during the search
    /// the `limit + offset` is hit the search ends and the result is
    /// returned. The `offset` ids will be skipped in the result.
    /// However when doing a path search or requesting ordering of the
    /// result the search is first completed before the limit is applied.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).query();
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).limit(5);
    /// QueryBuilder::search().from(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).where_();
    /// ```
    pub fn offset(mut self, value: u64) -> SelectOffset<T> {
        self.0.search_mut().offset = value;
        SelectOffset(self.0)
    }

    /// Returns the built query object.
    pub fn query(self) -> T {
        self.0
    }

    /// Starts the condition builder.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().from(1).where_().node();
    /// QueryBuilder::search().from(1).where_().edge();
    /// QueryBuilder::search().from(1).where_().distance(2);
    /// QueryBuilder::search().from(1).where_().neighbor();
    /// QueryBuilder::search().from(1).where_().ids(1);
    /// QueryBuilder::search().from(1).where_().keys("k");
    /// QueryBuilder::search().from(1).where_().key("k");
    /// QueryBuilder::search().from(1).where_().edge_count(CountComparison::LessThan(1));
    /// QueryBuilder::search().from(1).where_().edge_count_from(1);
    /// QueryBuilder::search().from(1).where_().edge_count_to(CountComparison::GreaterThan(1));
    /// QueryBuilder::search().from(1).where_().where_();
    /// QueryBuilder::search().from(1).where_().not();
    /// QueryBuilder::search().from(1).where_().beyond();
    /// QueryBuilder::search().from(1).where_().not_beyond();
    /// ```
    pub fn where_(self) -> Where<T> {
        Where::new(self.0)
    }
}

impl<T: SearchQueryBuilder> SearchTo<T> {
    /// Sets the origin for a reverse path search. The search starts at the
    /// destination and follows edges in reverse (incoming edges) toward the
    /// origin, which can be significantly faster when the destination has
    /// fewer incoming edges than the origin has outgoing edges.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().to(2).from(1).query();
    /// QueryBuilder::search().to(2).from(1).order_by([DbKeyOrder::Asc("k".into())]);
    /// QueryBuilder::search().to(2).from(1).offset(10);
    /// QueryBuilder::search().to(2).from(1).limit(5);
    /// QueryBuilder::search().to(2).from(1).where_();
    /// ```
    pub fn from<I: Into<QueryId>>(mut self, id: I) -> SearchFrom<T> {
        self.0.search_mut().origin = id.into();
        self.0.search_mut().reverse = true;
        SearchFrom(self.0)
    }

    /// Sets the limit to number of ids returned. If during the search
    /// the `limit + offset` is hit the search ends and the result is returned.
    /// However when doing a path search or requesting ordering of the result
    /// the search is first completed before the limit is applied.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().to(1).order_by([DbKeyOrder::Asc("k".into())]).limit(10).query();
    /// QueryBuilder::search().to(1).order_by([DbKeyOrder::Asc("k".into())]).limit(10).where_();
    /// ```
    pub fn limit(mut self, value: u64) -> SelectLimit<T> {
        self.0.search_mut().limit = value;
        SelectLimit(self.0)
    }

    /// Sets the offset to the ids returned. If during the search
    /// the `limit + offset` is hit the search ends and the result is
    /// returned. The `offset` ids will be skipped in the result.
    /// However when doing a path search or requesting ordering of the
    /// result the search is first completed before the limit is applied.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().to(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).query();
    /// QueryBuilder::search().to(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).limit(5);
    /// QueryBuilder::search().to(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).where_();
    /// ```
    pub fn offset(mut self, value: u64) -> SelectOffset<T> {
        self.0.search_mut().offset = value;
        SelectOffset(self.0)
    }

    /// Orders the results by the given key(s) before applying offset
    /// and limit. The search is completed first, then sorted.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().to(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).query();
    /// QueryBuilder::search().to(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).limit(5);
    /// QueryBuilder::search().to(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).where_();
    /// ```
    pub fn order_by<K: Into<DbKeyOrders>>(mut self, keys: K) -> SearchOrderBy<T> {
        self.0.search_mut().order_by = Into::<DbKeyOrders>::into(keys).0;
        SearchOrderBy(self.0)
    }

    /// Returns the built `SearchQuery` object.
    pub fn query(self) -> T {
        self.0
    }

    /// Starts the condition builder.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().from(1).where_().node();
    /// QueryBuilder::search().from(1).where_().edge();
    /// QueryBuilder::search().from(1).where_().distance(2);
    /// QueryBuilder::search().from(1).where_().neighbor();
    /// QueryBuilder::search().from(1).where_().ids(1);
    /// QueryBuilder::search().from(1).where_().keys("k");
    /// QueryBuilder::search().from(1).where_().key("k");
    /// QueryBuilder::search().from(1).where_().edge_count(1);
    /// QueryBuilder::search().from(1).where_().edge_count_from(CountComparison::GreaterThan(1));
    /// QueryBuilder::search().from(1).where_().edge_count_to(CountComparison::LessThan(1));
    /// QueryBuilder::search().from(1).where_().where_();
    /// QueryBuilder::search().from(1).where_().not();
    /// QueryBuilder::search().from(1).where_().beyond();
    /// QueryBuilder::search().from(1).where_().not_beyond();
    /// ```
    pub fn where_(self) -> Where<T> {
        Where::new(self.0)
    }
}

impl<T: SearchQueryBuilder> SelectLimit<T> {
    /// Returns the built query object.
    pub fn query(self) -> T {
        self.0
    }

    /// Starts the condition builder.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().from(1).where_().node();
    /// QueryBuilder::search().from(1).where_().edge();
    /// QueryBuilder::search().from(1).where_().distance(2);
    /// QueryBuilder::search().from(1).where_().neighbor();
    /// QueryBuilder::search().from(1).where_().ids(1);
    /// QueryBuilder::search().from(1).where_().keys("k");
    /// QueryBuilder::search().from(1).where_().key("k");
    /// QueryBuilder::search().from(1).where_().edge_count(1);
    /// QueryBuilder::search().from(1).where_().edge_count_from(CountComparison::GreaterThan(1));
    /// QueryBuilder::search().from(1).where_().edge_count_to(CountComparison::LessThan(1));
    /// QueryBuilder::search().from(1).where_().where_();
    /// QueryBuilder::search().from(1).where_().not();
    /// QueryBuilder::search().from(1).where_().beyond();
    /// QueryBuilder::search().from(1).where_().not_beyond();
    /// ```
    pub fn where_(self) -> Where<T> {
        Where::new(self.0)
    }
}

impl<T: SearchQueryBuilder> SelectOffset<T> {
    /// Sets the limit to number of ids returned. If during the search
    /// the `limit + offset` is hit the search ends and the result is returned.
    /// However when doing a path search or requesting ordering of the result
    /// the search is first completed before the limit is applied.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().from(1).offset(10).limit(10).query();
    /// QueryBuilder::search().from(1).offset(10).limit(10).where_();
    /// ```
    pub fn limit(mut self, value: u64) -> SelectLimit<T> {
        self.0.search_mut().limit = value;
        SelectLimit(self.0)
    }

    /// Returns the built query object.
    pub fn query(self) -> T {
        self.0
    }

    /// Starts the condition builder.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().from(1).where_().node();
    /// QueryBuilder::search().from(1).where_().edge();
    /// QueryBuilder::search().from(1).where_().distance(2);
    /// QueryBuilder::search().from(1).where_().neighbor();
    /// QueryBuilder::search().from(1).where_().ids(1);
    /// QueryBuilder::search().from(1).where_().keys("k");
    /// QueryBuilder::search().from(1).where_().key("k");
    /// QueryBuilder::search().from(1).where_().edge_count(1);
    /// QueryBuilder::search().from(1).where_().edge_count_from(CountComparison::GreaterThan(1));
    /// QueryBuilder::search().from(1).where_().edge_count_to(CountComparison::LessThan(1));
    /// QueryBuilder::search().from(1).where_().where_();
    /// QueryBuilder::search().from(1).where_().not();
    /// QueryBuilder::search().from(1).where_().beyond();
    /// QueryBuilder::search().from(1).where_().not_beyond();
    /// ```
    pub fn where_(self) -> Where<T> {
        Where::new(self.0)
    }
}

impl<T: SearchQueryBuilder> SearchIndex<T> {
    /// Sets the value to be searched in the index.
    pub fn value<V: Into<DbValue>>(mut self, value: V) -> SearchIndexValue<T> {
        self.query.search_mut().algorithm = SearchQueryAlgorithm::Index;
        self.query.search_mut().conditions.push(QueryCondition {
            data: QueryConditionData::KeyValue(KeyValueComparison {
                key: self.index,
                value: Comparison::Equal(value.into()),
            }),
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
        });
        SearchIndexValue(self.query)
    }
}

impl<T: SearchQueryBuilder> SearchIndexValue<T> {
    /// Sets the limit to number of ids returned.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1).limit(10).query();
    /// QueryBuilder::search().index("k").value(1).limit(10).where_();
    /// ```
    pub fn limit(mut self, value: u64) -> SelectIndexLimit<T> {
        self.0.search_mut().limit = value;
        SelectIndexLimit(self.0)
    }

    /// Sets the offset to the ids returned.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1).offset(10).query();
    /// QueryBuilder::search().index("k").value(1).offset(10).limit(5);
    /// QueryBuilder::search().index("k").value(1).offset(10).where_();
    /// ```
    pub fn offset(mut self, value: u64) -> SelectIndexOffset<T> {
        self.0.search_mut().offset = value;
        SelectIndexOffset(self.0)
    }

    /// Orders the result by `keys`.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).query();
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10);
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).limit(5);
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).where_();
    /// ```
    pub fn order_by<K: Into<DbKeyOrders>>(mut self, keys: K) -> SearchIndexOrderBy<T> {
        self.0.search_mut().order_by = Into::<DbKeyOrders>::into(keys).0;
        SearchIndexOrderBy(self.0)
    }

    /// Returns the built query object.
    pub fn query(self) -> T {
        self.0
    }

    /// Starts the condition builder. This uses a restricted set of conditions
    /// that excludes traversal-specific conditions (`distance`, `beyond`,
    /// `not_beyond`, `neighbor`) which have no meaning for index searches.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, CountComparison};
    ///
    /// QueryBuilder::search().index("k").value(1).where_().node();
    /// QueryBuilder::search().index("k").value(1).where_().edge();
    /// QueryBuilder::search().index("k").value(1).where_().ids(1);
    /// QueryBuilder::search().index("k").value(1).where_().keys("k");
    /// QueryBuilder::search().index("k").value(1).where_().key("k");
    /// QueryBuilder::search().index("k").value(1).where_().edge_count(1);
    /// QueryBuilder::search().index("k").value(1).where_().edge_count_from(CountComparison::LessThan(1));
    /// QueryBuilder::search().index("k").value(1).where_().edge_count_to(CountComparison::GreaterThan(1));
    /// QueryBuilder::search().index("k").value(1).where_().where_();
    /// QueryBuilder::search().index("k").value(1).where_().not();
    /// ```
    pub fn where_(self) -> WhereFilter<T> {
        WhereFilter::new(self.0)
    }
}

impl<T: SearchQueryBuilder> SelectIndexLimit<T> {
    /// Returns the built query object.
    pub fn query(self) -> T {
        self.0
    }

    /// Starts the condition builder using the restricted set of conditions
    /// for index searches (excludes `distance`, `beyond`, `not_beyond`, `neighbor`).
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1).limit(10).where_().node();
    /// ```
    pub fn where_(self) -> WhereFilter<T> {
        WhereFilter::new(self.0)
    }
}

impl<T: SearchQueryBuilder> SelectIndexOffset<T> {
    /// Sets the limit to number of ids returned.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1).offset(10).limit(10).query();
    /// QueryBuilder::search().index("k").value(1).offset(10).limit(10).where_();
    /// ```
    pub fn limit(mut self, value: u64) -> SelectIndexLimit<T> {
        self.0.search_mut().limit = value;
        SelectIndexLimit(self.0)
    }

    /// Returns the built query object.
    pub fn query(self) -> T {
        self.0
    }

    /// Starts the condition builder using the restricted set of conditions
    /// for index searches (excludes `distance`, `beyond`, `not_beyond`, `neighbor`).
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().index("k").value(1).offset(10).where_().node();
    /// ```
    pub fn where_(self) -> WhereFilter<T> {
        WhereFilter::new(self.0)
    }
}

impl<T: SearchQueryBuilder> SearchIndexOrderBy<T> {
    /// Sets the limit to number of ids returned.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).limit(10).query();
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).limit(10).where_();
    /// ```
    pub fn limit(mut self, value: u64) -> SelectIndexLimit<T> {
        self.0.search_mut().limit = value;
        SelectIndexLimit(self.0)
    }

    /// Sets the offset to the ids returned.
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).query();
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).limit(5);
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).offset(10).where_();
    /// ```
    pub fn offset(mut self, value: u64) -> SelectIndexOffset<T> {
        self.0.search_mut().offset = value;
        SelectIndexOffset(self.0)
    }

    /// Returns the built query object.
    pub fn query(self) -> T {
        self.0
    }

    /// Starts the condition builder using the restricted set of conditions
    /// for index searches (excludes `distance`, `beyond`, `not_beyond`, `neighbor`).
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{QueryBuilder, DbKeyOrder};
    ///
    /// QueryBuilder::search().index("k").value(1).order_by([DbKeyOrder::Asc("k".into())]).where_().node();
    /// ```
    pub fn where_(self) -> WhereFilter<T> {
        WhereFilter::new(self.0)
    }
}

#[cfg(test)]
#[allow(non_snake_case)]
mod tests {
    use super::*;
    use crate::DbKeyOrder;
    use crate::QueryBuilder;
    use crate::QueryIds;
    use crate::SelectValuesQuery;
    use crate::query_builder::test_helpers::*;

    fn base() -> SearchQuery {
        SearchQuery::new()
    }

    fn orders() -> Vec<DbKeyOrder> {
        vec![DbKeyOrder::Desc("k".into()), DbKeyOrder::Asc("l".into())]
    }

    fn index_condition(key: &str, value: i64) -> QueryCondition {
        QueryCondition {
            data: QueryConditionData::KeyValue(KeyValueComparison {
                key: key.into(),
                value: Comparison::Equal(value.into()),
            }),
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
        }
    }

    fn select_values() -> Search<SelectValuesQuery> {
        QueryBuilder::select().search()
    }

    mod search_query_builder {
        use super::*;

        mod search_mut {
            use super::*;

            #[test]
            fn search_mut_should_give_access_to_the_search_query() {
                let mut query = SearchQuery::new();

                query.search_mut().limit = 4;

                assert_eq!(query.limit, 4);
            }
        }
    }

    mod search {
        use super::*;

        mod breadth_first {
            use super::*;

            #[test]
            fn breadth_first_should_set_the_algorithm() {
                let query = QueryBuilder::search().breadth_first().from(1).query();

                assert_eq!(query.algorithm, SearchQueryAlgorithm::BreadthFirst);
            }
        }

        mod depth_first {
            use super::*;

            #[test]
            fn depth_first_should_set_the_algorithm() {
                let query = QueryBuilder::search().depth_first().from(1).query();

                assert_eq!(
                    query,
                    SearchQuery {
                        algorithm: SearchQueryAlgorithm::DepthFirst,
                        origin: 1.into(),
                        ..base()
                    }
                );
            }

            #[test]
            fn depth_first_should_search_the_same_on_every_storage() {
                let query = QueryBuilder::search().depth_first().from("a").query();

                assert_eq!(exec_on_every_storage(&query).unwrap().result, 6);
            }
        }

        mod elements {
            use super::*;

            #[test]
            fn elements_should_set_the_algorithm() {
                let query = QueryBuilder::search().elements().query();

                assert_eq!(
                    query,
                    SearchQuery {
                        algorithm: SearchQueryAlgorithm::Elements,
                        ..base()
                    }
                );
            }

            #[test]
            fn elements_should_return_all_elements_on_every_storage() {
                let query = QueryBuilder::search().elements().query();

                assert_eq!(exec_on_every_storage(&query).unwrap().ids().len(), 6);
            }
        }

        mod index {
            use super::*;

            #[test]
            fn index_should_defer_the_algorithm_until_value() {
                let index = QueryBuilder::search().index("k");

                assert_eq!(index.index, "k".into());
                assert_eq!(index.query, base());
            }
        }

        mod from {
            use super::*;

            #[test]
            fn from_should_set_origin() {
                let query = QueryBuilder::search().from("a").query();

                assert_eq!(
                    query,
                    SearchQuery {
                        origin: "a".into(),
                        ..base()
                    }
                );
            }
        }

        mod to {
            use super::*;

            #[test]
            fn to_should_set_destination() {
                let query = QueryBuilder::search().to(3).query();

                assert_eq!(
                    query,
                    SearchQuery {
                        destination: 3.into(),
                        ..base()
                    }
                );
            }
        }
    }

    mod search_algorithm {
        use super::*;

        mod from {
            use super::*;

            #[test]
            fn from_should_set_origin_without_reverse() {
                let query = QueryBuilder::search().depth_first().from(2).query();

                assert_eq!(query.origin, 2.into());
                assert!(!query.reverse);
            }
        }

        mod to {
            use super::*;

            #[test]
            fn to_should_set_destination() {
                let query = QueryBuilder::search().depth_first().to(3).query();

                assert_eq!(query.destination, 3.into());
                assert_eq!(query.algorithm, SearchQueryAlgorithm::DepthFirst);
            }
        }
    }

    mod search_from {
        use super::*;

        mod limit {
            use super::*;

            #[test]
            fn limit_should_set_limit() {
                assert_eq!(QueryBuilder::search().from(1).limit(5).query().limit, 5);
            }
        }

        mod offset {
            use super::*;

            #[test]
            fn offset_should_set_offset() {
                assert_eq!(QueryBuilder::search().from(1).offset(5).query().offset, 5);
            }
        }

        mod order_by {
            use super::*;

            #[test]
            fn order_by_should_set_order_by_from_any_conversion() {
                assert_eq!(
                    QueryBuilder::search()
                        .from(1)
                        .order_by(orders())
                        .query()
                        .order_by,
                    orders()
                );
                assert_eq!(
                    QueryBuilder::search()
                        .from(1)
                        .order_by(DbKeyOrder::Asc("k".into()))
                        .query()
                        .order_by,
                    vec![DbKeyOrder::Asc("k".into())]
                );
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                assert_eq!(SearchFrom(base()).query(), base());
            }
        }

        mod to {
            use super::*;

            #[test]
            fn to_should_set_destination_without_reverse() {
                let query = QueryBuilder::search().from(1).to(3).query();

                assert_eq!(query.origin, 1.into());
                assert_eq!(query.destination, 3.into());
                assert!(!query.reverse);
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_start_conditions() {
                let query = QueryBuilder::search().from(1).where_().node().query();

                assert_eq!(query.conditions.len(), 1);
            }
        }
    }

    mod search_order_by {
        use super::*;

        mod limit {
            use super::*;

            #[test]
            fn limit_should_set_limit_after_order_by() {
                let query = QueryBuilder::search()
                    .from(1)
                    .order_by(orders())
                    .limit(3)
                    .query();

                assert_eq!(query.limit, 3);
                assert_eq!(query.order_by, orders());
            }
        }

        mod offset {
            use super::*;

            #[test]
            fn offset_should_set_offset_after_order_by() {
                let query = QueryBuilder::search()
                    .from(1)
                    .order_by(orders())
                    .offset(3)
                    .query();

                assert_eq!(query.offset, 3);
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                assert_eq!(SearchOrderBy(base()).query(), base());
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_start_conditions_after_order_by() {
                let query = QueryBuilder::search()
                    .from(1)
                    .order_by(orders())
                    .where_()
                    .edge()
                    .query();

                assert_eq!(query.conditions.len(), 1);
                assert_eq!(query.order_by, orders());
            }
        }
    }

    mod search_to {
        use super::*;

        mod from {
            use super::*;

            #[test]
            fn from_should_set_origin_and_reverse() {
                let query = QueryBuilder::search().to(3).from(1).query();

                assert_eq!(query.origin, 1.into());
                assert_eq!(query.destination, 3.into());
                assert!(query.reverse);
            }
        }

        mod limit {
            use super::*;

            #[test]
            fn limit_should_set_limit() {
                assert_eq!(QueryBuilder::search().to(1).limit(2).query().limit, 2);
            }
        }

        mod offset {
            use super::*;

            #[test]
            fn offset_should_set_offset() {
                assert_eq!(QueryBuilder::search().to(1).offset(2).query().offset, 2);
            }
        }

        mod order_by {
            use super::*;

            #[test]
            fn order_by_should_set_order_by() {
                assert_eq!(
                    QueryBuilder::search()
                        .to(1)
                        .order_by(orders())
                        .query()
                        .order_by,
                    orders()
                );
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                assert_eq!(SearchTo(base()).query(), base());
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_start_conditions() {
                assert_eq!(
                    QueryBuilder::search()
                        .to(1)
                        .where_()
                        .node()
                        .query()
                        .conditions
                        .len(),
                    1
                );
            }
        }
    }

    mod select_limit {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                assert_eq!(SelectLimit(base()).query(), base());
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_keep_the_limit_and_add_conditions() {
                let query = QueryBuilder::search()
                    .from(1)
                    .limit(2)
                    .where_()
                    .node()
                    .query();

                assert_eq!(query.limit, 2);
                assert_eq!(query.conditions.len(), 1);
            }
        }
    }

    mod select_offset {
        use super::*;

        mod limit {
            use super::*;

            #[test]
            fn limit_should_set_limit_after_offset() {
                let query = QueryBuilder::search().from(1).offset(4).limit(2).query();

                assert_eq!((query.offset, query.limit), (4, 2));
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                assert_eq!(SelectOffset(base()).query(), base());
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_keep_the_offset_and_add_conditions() {
                let query = QueryBuilder::search()
                    .from(1)
                    .offset(2)
                    .where_()
                    .node()
                    .query();

                assert_eq!(query.offset, 2);
                assert_eq!(query.conditions.len(), 1);
            }
        }
    }

    mod search_index {
        use super::*;

        mod value {
            use super::*;

            #[test]
            fn value_should_set_index_algorithm_and_condition() {
                let query = QueryBuilder::search().index("k").value(1).query();

                assert_eq!(
                    query,
                    SearchQuery {
                        algorithm: SearchQueryAlgorithm::Index,
                        conditions: vec![index_condition("k", 1)],
                        ..base()
                    }
                );
            }

            #[test]
            fn value_without_the_index_should_fail_on_every_storage() {
                let query = QueryBuilder::search().index("k").value(2).query();

                assert_eq!(
                    exec_on_every_storage(&query).unwrap_err().2,
                    "Index 'k' not found"
                );
            }

            #[test]
            fn value_should_find_indexed_elements() {
                let db = crate::DbMemory::new("search_index_value").unwrap();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([[("k", 1).into()], [("k", 2).into()], [("k", 2).into()]])
                        .query(),
                )
                .unwrap();
                db.exec_mut(QueryBuilder::insert().index("k").query())
                    .unwrap();

                let found = db
                    .exec(QueryBuilder::search().index("k").value(2).query())
                    .unwrap();
                let limited = db
                    .exec(QueryBuilder::search().index("k").value(2).limit(1).query())
                    .unwrap();
                let missing = db
                    .exec(QueryBuilder::search().index("k").value(3).query())
                    .unwrap();

                assert_eq!(found.ids(), vec![crate::DbId(2), crate::DbId(3)]);
                assert_eq!(limited.ids(), vec![crate::DbId(2)]);
                assert!(missing.elements.is_empty());
            }

            #[test]
            fn value_should_work_with_other_query_types() {
                let query = select_values().index("k").value(1).query();

                assert_eq!(
                    query.ids,
                    QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::Index,
                        conditions: vec![index_condition("k", 1)],
                        ..base()
                    })
                );
            }
        }
    }

    mod search_index_value {
        use super::*;

        mod limit {
            use super::*;

            #[test]
            fn limit_should_set_limit() {
                assert_eq!(
                    QueryBuilder::search()
                        .index("k")
                        .value(1)
                        .limit(2)
                        .query()
                        .limit,
                    2
                );
            }
        }

        mod offset {
            use super::*;

            #[test]
            fn offset_should_set_offset() {
                assert_eq!(
                    QueryBuilder::search()
                        .index("k")
                        .value(1)
                        .offset(2)
                        .query()
                        .offset,
                    2
                );
            }
        }

        mod order_by {
            use super::*;

            #[test]
            fn order_by_should_set_order_by() {
                assert_eq!(
                    QueryBuilder::search()
                        .index("k")
                        .value(1)
                        .order_by(orders())
                        .query()
                        .order_by,
                    orders()
                );
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                assert_eq!(SearchIndexValue(base()).query(), base());
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_append_filter_after_the_index_condition() {
                let query = QueryBuilder::search()
                    .index("k")
                    .value(1)
                    .where_()
                    .node()
                    .query();

                assert_eq!(query.conditions.len(), 2);
                assert_eq!(query.conditions[0], index_condition("k", 1));
            }
        }
    }

    mod select_index_limit {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                assert_eq!(SelectIndexLimit(base()).query(), base());
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_append_filter_after_the_index_condition() {
                let query = QueryBuilder::search()
                    .index("k")
                    .value(1)
                    .limit(3)
                    .where_()
                    .node()
                    .query();

                assert_eq!(query.limit, 3);
                assert_eq!(query.conditions.len(), 2);
            }
        }
    }

    mod select_index_offset {
        use super::*;

        mod limit {
            use super::*;

            #[test]
            fn limit_should_set_limit_after_offset() {
                let query = QueryBuilder::search()
                    .index("k")
                    .value(1)
                    .offset(1)
                    .limit(2)
                    .query();

                assert_eq!((query.offset, query.limit), (1, 2));
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                assert_eq!(SelectIndexOffset(base()).query(), base());
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_append_filter_after_the_index_condition() {
                let query = QueryBuilder::search()
                    .index("k")
                    .value(1)
                    .offset(3)
                    .where_()
                    .node()
                    .query();

                assert_eq!(query.offset, 3);
                assert_eq!(query.conditions.len(), 2);
            }
        }
    }

    mod search_index_order_by {
        use super::*;

        mod limit {
            use super::*;

            #[test]
            fn limit_should_set_limit_after_order_by() {
                let query = QueryBuilder::search()
                    .index("k")
                    .value(1)
                    .order_by(orders())
                    .limit(2)
                    .query();

                assert_eq!(query.limit, 2);
                assert_eq!(query.order_by, orders());
            }
        }

        mod offset {
            use super::*;

            #[test]
            fn offset_should_set_offset_after_order_by() {
                let query = QueryBuilder::search()
                    .index("k")
                    .value(1)
                    .order_by(orders())
                    .offset(2)
                    .query();

                assert_eq!(query.offset, 2);
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                assert_eq!(SearchIndexOrderBy(base()).query(), base());
            }
        }

        mod where_ {
            use super::*;

            #[test]
            fn where__should_append_filter_after_the_index_condition() {
                let query = QueryBuilder::search()
                    .index("k")
                    .value(1)
                    .order_by(orders())
                    .where_()
                    .node()
                    .query();

                assert_eq!(query.conditions.len(), 2);
                assert_eq!(query.order_by, orders());
            }
        }
    }
}
