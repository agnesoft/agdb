use crate::Comparison;
use crate::DbError;
use crate::DbErrorType;
use crate::DbId;
use crate::DbValue;
use crate::Query;
use crate::QueryCondition;
use crate::QueryConditionData;
use crate::QueryId;
use crate::QueryResult;
use crate::StorageData;
use crate::Transaction;
use crate::db::db_key_order::DbKeyOrder;
use crate::query::query_condition::equal_variants;
use crate::query_builder::search::SearchQueryBuilder;
use std::cmp::Ordering;

/// Search algorithm to be used
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize, Debug, Clone, Copy, PartialEq)]
pub enum SearchQueryAlgorithm {
    /// Examines each distance level from the search origin in full
    /// before continuing with the next level. E.g. when starting at
    /// a node it first examines all the edges and then nodes they lead
    /// to.
    BreadthFirst,

    /// Examines maximum distance it can reach following every element.
    /// E.g. when starting at a node it will go `edge -> node -> edge -> node`
    /// until it reaches dead end or encounters already visited element.
    DepthFirst,

    /// Bypasses the graph traversal and inspects only the index specified
    /// as the first condition (key). That condition must be an equality
    /// (`Comparison::Equal`) of a key value, other comparisons are rejected.
    /// The lookup also finds the values that the equality converts to the
    /// type of the operand (e.g. a stored `u64` 5 for the `i64` 5), exactly
    /// as the scan with the same condition would. The remaining conditions
    /// filter the found elements.
    Index,

    /// Examines all elements in the database disregarding the graph structure
    /// or any relationship between the elements.
    Elements,
}

/// Query to search for ids in the database following the graph.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize)]
pub struct SearchQuery {
    /// Search algorithm to be used. Will be bypassed for path
    /// searches that unconditionally use A*.
    pub algorithm: SearchQueryAlgorithm,

    /// Starting element of the search.
    pub origin: QueryId,

    /// Target element of the path search (if origin is specified)
    /// or starting element of the reverse search (if origin is not specified).
    pub destination: QueryId,

    /// How many elements maximum to return.
    pub limit: u64,

    /// How many elements that would be returned should be
    /// skipped in the result.
    pub offset: u64,

    /// Order of the elements in the result. The sorting happens before
    /// `offset` and `limit` are applied.
    pub order_by: Vec<DbKeyOrder>,

    /// Set of conditions every element must satisfy to be included in the
    /// result. Some conditions also influence the search path as well.
    pub conditions: Vec<QueryCondition>,

    /// When true and both origin and destination are set,
    /// the path search follows edges in reverse (incoming edges).
    /// Set by the `to().from()` builder order.
    pub reverse: bool,
}

impl Query for SearchQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        for id in self.search(db)? {
            result.elements.push(db.element(id, vec![])?);
        }

        result.result = result.elements.len() as u64;

        Ok(result)
    }
}

impl SearchQuery {
    pub(crate) fn search<Store: StorageData>(
        &self,
        db: &Transaction<Store>,
    ) -> Result<Vec<DbId>, DbError> {
        if self.algorithm == SearchQueryAlgorithm::Index {
            let condition = self.conditions.first().ok_or_else(|| {
                DbError::query(
                    DbErrorType::NotEnoughData,
                    "Index condition is required for index search",
                )
            })?;

            if let QueryConditionData::KeyValue(kvc) = &condition.data {
                if !matches!(kvc.value, Comparison::Equal(_)) {
                    return Err(DbError::query(
                        DbErrorType::NotAllowed,
                        "Index condition must be an equality comparison",
                    ));
                }

                let value = kvc.value.value();
                let mut ids = db.search_index(&kvc.key, value)?;

                for variant in equal_variants(value) {
                    ids.extend(db.search_index(&kvc.key, &variant)?);
                }

                if self.conditions.len() > 1 {
                    let remaining = &db.resolve(&self.conditions[1..])?;
                    let end = if self.order_by.is_empty() && self.limit != 0 {
                        usize::try_from(self.offset.saturating_add(self.limit))
                            .unwrap_or(usize::MAX)
                    } else {
                        usize::MAX
                    };
                    ids = ids
                        .into_iter()
                        .filter_map(|id| match db.evaluate_conditions(id, 0, remaining) {
                            Ok(result) => result.is_true().then_some(Ok(id)),
                            Err(e) => Some(Err(e)),
                        })
                        .take(end)
                        .collect::<Result<_, _>>()?;
                }

                self.sort(&mut ids, db)?;
                return Ok(self.slice(ids));
            } else {
                return Err(DbError::query(
                    DbErrorType::NotAllowed,
                    "Index condition must be key value",
                ));
            }
        }

        if self.algorithm == SearchQueryAlgorithm::Elements {
            if self.order_by.is_empty() {
                db.search_from(
                    DbId(0),
                    self.algorithm,
                    self.limit,
                    self.offset,
                    &self.conditions,
                )
            } else {
                let mut ids = db.search_from(DbId(0), self.algorithm, 0, 0, &self.conditions)?;
                self.sort(&mut ids, db)?;
                Ok(self.slice(ids))
            }
        } else if self.destination == QueryId::Id(DbId(0)) {
            let origin = db.db_id(&self.origin)?;

            if self.order_by.is_empty() {
                db.search_from(
                    origin,
                    self.algorithm,
                    self.limit,
                    self.offset,
                    &self.conditions,
                )
            } else {
                let mut ids = db.search_from(origin, self.algorithm, 0, 0, &self.conditions)?;
                self.sort(&mut ids, db)?;
                Ok(self.slice(ids))
            }
        } else if self.origin == QueryId::Id(DbId(0)) {
            let destination = db.db_id(&self.destination)?;

            if self.order_by.is_empty() {
                db.search_to(
                    destination,
                    self.algorithm,
                    self.limit,
                    self.offset,
                    &self.conditions,
                )
            } else {
                let mut ids = db.search_to(destination, self.algorithm, 0, 0, &self.conditions)?;
                self.sort(&mut ids, db)?;
                Ok(self.slice(ids))
            }
        } else {
            let origin = db.db_id(&self.origin)?;
            let destination = db.db_id(&self.destination)?;
            let mut ids = if self.reverse {
                db.search_to_from(origin, destination, &self.conditions)?
            } else {
                db.search_from_to(origin, destination, &self.conditions)?
            };
            self.sort(&mut ids, db)?;
            Ok(self.slice(ids))
        }
    }

    fn sort<Store: StorageData>(
        &self,
        ids: &mut Vec<DbId>,
        db: &Transaction<Store>,
    ) -> Result<(), DbError> {
        if self.order_by.is_empty() {
            return Ok(());
        }

        let keys = self
            .order_by
            .iter()
            .map(|key_order| match key_order {
                DbKeyOrder::Asc(key) | DbKeyOrder::Desc(key) => key.clone(),
            })
            .collect::<Vec<DbValue>>();

        let key_ids = db.key_ids(&keys)?;
        let mut values = Vec::with_capacity(ids.len() * keys.len());

        for id in ids.iter() {
            let kvs = db.values_by_keys(*id, &key_ids)?;

            for key in &keys {
                values.push(
                    kvs.iter()
                        .find(|kv| kv.key == *key)
                        .map(|kv| kv.value.clone()),
                );
            }
        }

        let row = |pos: usize| &values[pos * keys.len()..(pos + 1) * keys.len()];
        let compare = |left: &usize, right: &usize| {
            for (key_order, (l, r)) in self.order_by.iter().zip(row(*left).iter().zip(row(*right)))
            {
                let ordering = match (l, r) {
                    (None, None) => Ordering::Equal,
                    (None, Some(_)) => Ordering::Greater,
                    (Some(_), None) => Ordering::Less,
                    (Some(l), Some(r)) => match key_order {
                        DbKeyOrder::Asc(_) => l.cmp(r),
                        DbKeyOrder::Desc(_) => l.cmp(r).reverse(),
                    },
                };

                if ordering != Ordering::Equal {
                    return ordering;
                }
            }

            left.cmp(right)
        };

        let mut order = (0..ids.len()).collect::<Vec<usize>>();
        let end = if self.limit == 0 {
            order.len()
        } else {
            usize::try_from(self.offset.saturating_add(self.limit)).unwrap_or(usize::MAX)
        };

        if end < order.len() {
            order.select_nth_unstable_by(end, compare);
            order.truncate(end);
        }

        order.sort_unstable_by(compare);
        *ids = order.into_iter().map(|pos| ids[pos]).collect();

        Ok(())
    }

    fn slice(&self, mut ids: Vec<DbId>) -> Vec<DbId> {
        let offset = usize::try_from(self.offset).unwrap_or(usize::MAX);
        ids.drain(..offset.min(ids.len()));

        if self.limit != 0 {
            ids.truncate(usize::try_from(self.limit).unwrap_or(usize::MAX));
        }

        ids
    }

    pub(crate) fn new() -> Self {
        Self {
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
}

impl Query for &SearchQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl SearchQueryBuilder for SearchQuery {
    fn search_mut(&mut self) -> &mut SearchQuery {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Comparison;
    use crate::CountComparison;
    use crate::Db;
    use crate::DbFile;
    use crate::DbImpl;
    use crate::QueryBuilder;
    use crate::QueryConditionLogic;
    use crate::QueryConditionModifier;
    use crate::query::query_condition::KeyValueComparison;
    use crate::query::test_helpers::*;
    use crate::test_utilities::test_file::TestFile;

    fn search() -> SearchQuery {
        SearchQuery::new()
    }

    fn found(db: &TestDb, query: impl Query) -> Vec<i64> {
        ids(&db.exec(query).unwrap())
    }

    fn failure(db: &TestDb, query: impl Query) -> DbError {
        db.exec(query).unwrap_err()
    }

    fn condition(data: QueryConditionData) -> QueryCondition {
        QueryCondition {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
            data,
        }
    }

    fn key_value(key: &str, value: Comparison) -> QueryConditionData {
        QueryConditionData::KeyValue(KeyValueComparison {
            key: key.into(),
            value,
        })
    }

    /// Nodes 1..=5 with (a, b): 1 (1, "x"), 2 (1, "y"), 3 (2, "x"), 4 (2), 5 ().
    fn scores() -> TestDb {
        let db = TestDb::new("search_query_scores").unwrap();
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([
                    vec![("a", 1).into(), ("b", "x").into()],
                    vec![("a", 1).into(), ("b", "y").into()],
                    vec![("a", 2).into(), ("b", "x").into()],
                    vec![("a", 2).into()],
                    vec![],
                ])
                .query(),
        )
        .unwrap();
        db
    }

    fn ordered(order: impl Into<crate::DbKeyOrders>) -> SearchQuery {
        QueryBuilder::search().elements().order_by(order).query()
    }

    type Outcome = Result<Vec<i64>, (DbErrorType, String)>;

    fn queries() -> Vec<SearchQuery> {
        vec![
            QueryBuilder::search().from("a").query(),
            QueryBuilder::search().depth_first().from("a").query(),
            QueryBuilder::search().to("c").query(),
            QueryBuilder::search().elements().query(),
            QueryBuilder::search().from("a").to("c").query(),
            QueryBuilder::search().to("c").from("a").query(),
            QueryBuilder::search().from("zz").query(),
            QueryBuilder::search()
                .elements()
                .order_by(DbKeyOrder::Desc("k".into()))
                .offset(1)
                .limit(3)
                .query(),
            QueryBuilder::search()
                .from("a")
                .where_()
                .node()
                .and()
                .beyond()
                .keys("k")
                .query(),
            QueryBuilder::search().index("k").value(2).query(),
        ]
    }

    fn indexed_queries() -> Vec<SearchQuery> {
        let index = || QueryBuilder::search().index("k").value(2);

        vec![
            index().query(),
            index().where_().node().query(),
            index().where_().edge().query(),
            index().where_().keys("l").query(),
            index().order_by(DbKeyOrder::Desc("l".into())).query(),
            index().limit(1).query(),
            QueryBuilder::search().index("k").value(9).query(),
            SearchQuery {
                algorithm: SearchQueryAlgorithm::Index,
                ..search()
            },
            SearchQuery {
                algorithm: SearchQueryAlgorithm::Index,
                conditions: vec![condition(key_value("k", Comparison::GreaterThan(1.into())))],
                ..search()
            },
            SearchQuery {
                algorithm: SearchQueryAlgorithm::Index,
                conditions: vec![condition(QueryConditionData::Node)],
                ..search()
            },
        ]
    }

    fn outcome(result: Result<QueryResult, DbError>) -> Outcome {
        match result {
            Ok(result) => Ok(ids(&result)),
            Err(error) => Err((error.ty, error.into_details().description)),
        }
    }

    fn run<Store: StorageData>(db: &DbImpl<Store>) -> Vec<Outcome> {
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .aliases(["a", "b", "c"])
                .values([
                    vec![("k", 1).into()],
                    vec![("k", 2).into(), ("l", "x").into()],
                    vec![],
                ])
                .query(),
        )
        .unwrap();
        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from(["a", "b", "a"])
                .to(["b", "c", "c"])
                .values([vec![("w", 1).into()], vec![("w", 2).into()], vec![]])
                .query(),
        )
        .unwrap();
        let mut outcomes = vec![];

        for query in queries() {
            outcomes.push(outcome(db.exec(&query)));
        }

        db.exec_mut(QueryBuilder::insert().index("k").query())
            .unwrap();
        for query in indexed_queries() {
            outcomes.push(outcome(db.exec(&query)));
        }
        outcomes
    }

    mod search_query_algorithm {
        use super::*;

        const EVERY: [SearchQueryAlgorithm; 4] = [
            SearchQueryAlgorithm::BreadthFirst,
            SearchQueryAlgorithm::DepthFirst,
            SearchQueryAlgorithm::Index,
            SearchQueryAlgorithm::Elements,
        ];

        #[test]
        fn search_query_algorithm_should_clone_copy_compare_and_debug_print() {
            for (index, algorithm) in EVERY.iter().enumerate() {
                let copy = *algorithm;

                assert_eq!(copy, *algorithm);
                assert_ne!(*algorithm, EVERY[(index + 1) % 4]);
                assert!(!format!("{algorithm:?}").is_empty());
            }

            assert_eq!(
                format!("{:?}", SearchQueryAlgorithm::DepthFirst),
                "DepthFirst"
            );
        }

        #[test]
        fn search_query_algorithm_should_round_trip_through_agdb_serialize() {
            for algorithm in EVERY {
                agdb_round_trip(&algorithm);
            }
        }

        #[cfg(feature = "serde")]
        #[test]
        fn search_query_algorithm_should_round_trip_through_serde() {
            for algorithm in EVERY {
                serde_round_trip(&algorithm);
            }
        }
    }

    mod search_query {
        use super::*;

        fn full() -> SearchQuery {
            QueryBuilder::search()
                .depth_first()
                .from("a")
                .order_by(DbKeyOrder::Desc("k".into()))
                .offset(1)
                .limit(2)
                .where_()
                .node()
                .query()
        }

        #[test]
        fn search_query_should_clone_compare_and_debug_print() {
            derives(full(), search());
            assert_ne!(
                search(),
                SearchQuery {
                    reverse: true,
                    ..search()
                }
            );
            assert_ne!(
                search(),
                SearchQuery {
                    destination: 1.into(),
                    ..search()
                }
            );
            assert_ne!(
                search(),
                SearchQuery {
                    offset: 1,
                    ..search()
                }
            );
        }

        #[test]
        fn search_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&search());
            agdb_round_trip(&full());
            agdb_round_trip(&SearchQuery {
                limit: u64::MAX,
                offset: u64::MAX,
                reverse: true,
                ..full()
            });
        }

        #[cfg(feature = "serde")]
        #[test]
        fn search_query_should_round_trip_through_serde() {
            serde_round_trip(&search());
            serde_round_trip(&full());
            serde_round_trip(&SearchQuery {
                limit: u64::MAX,
                ..full()
            });
        }

        #[test]
        fn search_query_should_give_equal_results_on_every_storage() {
            let mapped_file = TestFile::new();
            let plain_file = TestFile::new();

            let memory = run(&TestDb::new("search_query_storages").unwrap());
            let mapped = run(&Db::new(mapped_file.file_name()).unwrap());
            let plain = run(&DbFile::new(plain_file.file_name()).unwrap());

            assert_eq!(memory[0], Ok(vec![1, -3, -1, 3, 2, -2]));
            assert_eq!(memory[6].as_ref().unwrap_err().0, DbErrorType::NotFound);
            assert_eq!(memory[9].as_ref().unwrap_err().0, DbErrorType::NotFound);
            assert_eq!(memory[10], Ok(vec![2]));
            assert_eq!(
                memory.last().unwrap().as_ref().unwrap_err().0,
                DbErrorType::NotAllowed
            );
            assert_eq!(memory, mapped);
            assert_eq!(memory, plain);
        }

        #[test]
        fn search_query_should_give_equal_results_on_the_test_platform() {
            let platform = std::sync::Arc::new(agplatform::test_platform::test_platform());
            let storage =
                crate::storage::file_storage::FileStorageImpl::with_platform(platform, "/db")
                    .unwrap();

            let simulated = run(&DbImpl::with_data(storage).unwrap());
            let memory = run(&TestDb::new("search_query_test_platform").unwrap());

            assert_eq!(simulated, memory);
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_search_everything_breadth_first_from_nowhere() {
                let query = SearchQuery::new();

                assert_eq!(query.algorithm, SearchQueryAlgorithm::BreadthFirst);
                assert_eq!(query.origin, QueryId::Id(DbId(0)));
                assert_eq!(query.destination, QueryId::Id(DbId(0)));
                assert_eq!(query.limit, 0);
                assert_eq!(query.offset, 0);
                assert!(query.order_by.is_empty());
                assert!(query.conditions.is_empty());
                assert!(!query.reverse);
            }
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_return_elements_without_values() {
                    let db = graph();

                    let result = db.exec(QueryBuilder::search().from("a").query()).unwrap();

                    assert_eq!(result.result, 6);
                    assert_eq!(ids(&result), vec![1, -3, -1, 3, 2, -2]);
                    assert!(result.elements.iter().all(|e| e.values.is_empty()));
                    assert_eq!(result.elements[0].from, DbId(-3));
                    assert_eq!(result.elements[1].from, DbId(1));
                    assert_eq!(result.elements[1].to, DbId(3));
                }

                #[test]
                fn process_by_reference_should_equal_by_value() {
                    let db = graph();
                    let query = QueryBuilder::search().from("a").query();

                    assert_eq!(db.exec(&query).unwrap(), db.exec(query).unwrap());
                }

                #[test]
                fn process_no_match_should_return_empty_result() {
                    let db = graph();

                    let result = db
                        .exec(QueryBuilder::search().from("a").where_().ids(99).query())
                        .unwrap();

                    assert_eq!(result.result, 0);
                    assert!(result.elements.is_empty());
                }

                #[test]
                fn process_empty_database_should_return_empty_result() {
                    let db = TestDb::new("search_query_empty").unwrap();

                    assert_eq!(
                        db.exec(QueryBuilder::search().elements().query()).unwrap(),
                        QueryResult::default()
                    );
                }

                #[test]
                fn process_failed_search_should_return_the_error() {
                    let db = graph();

                    let error = failure(&db, QueryBuilder::search().from("missing").query());

                    assert_eq!(error.ty, DbErrorType::NotFound);
                }

                #[test]
                fn process_in_transaction_should_see_uncommitted_changes() {
                    let db = graph();

                    let result = db
                        .transaction_mut(|t| {
                            t.exec_mut(QueryBuilder::insert().nodes().aliases("d").query())
                                .unwrap();
                            t.exec(QueryBuilder::search().elements().where_().node().query())
                        })
                        .unwrap();

                    assert_eq!(ids(&result), vec![1, 2, 3, 4]);
                    assert_eq!(
                        found(
                            &db,
                            QueryBuilder::search().elements().where_().node().query()
                        ),
                        vec![1, 2, 3, 4]
                    );
                }
            }
        }

        mod search {
            use super::*;

            #[test]
            fn search_breadth_first_should_visit_by_distance() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().from("a").query()),
                    vec![1, -3, -1, 3, 2, -2]
                );
                assert_eq!(
                    found(&db, QueryBuilder::search().from(1).query()),
                    vec![1, -3, -1, 3, 2, -2]
                );
                assert_eq!(
                    found(&db, QueryBuilder::search().from("c").query()),
                    vec![3]
                );
            }

            #[test]
            fn search_depth_first_should_follow_each_branch_to_its_end() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().depth_first().from("a").query()),
                    vec![1, -3, 3, -1, 2, -2]
                );
            }

            #[test]
            fn search_from_edge_should_start_at_the_edge() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().from(-1).query()),
                    vec![-1, 2, -2, 3]
                );
            }

            #[test]
            fn search_to_should_follow_incoming_edges() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().to("c").query()),
                    vec![3, -3, -2, 1, 2, -1]
                );
                assert_eq!(found(&db, QueryBuilder::search().to("a").query()), vec![1]);
            }

            #[test]
            fn search_elements_should_list_every_element_ignoring_the_graph() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().elements().query()),
                    vec![1, 2, 3, -1, -2, -3]
                );
                assert_eq!(
                    found(&db, QueryBuilder::search().elements().from("zz").query()),
                    vec![1, 2, 3, -1, -2, -3]
                );
            }

            #[test]
            fn search_from_to_should_find_the_shortest_path() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().from("a").to("c").query()),
                    vec![1, -3, 3]
                );
                assert_eq!(
                    found(&db, QueryBuilder::search().from("a").to("b").query()),
                    vec![1, -1, 2]
                );
            }

            #[test]
            fn search_to_from_should_find_the_reverse_path() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().to("c").from("a").query()),
                    vec![1, -3, 3]
                );
            }

            #[test]
            fn search_path_without_route_should_be_empty() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().from("c").to("a").query()),
                    Vec::<i64>::new()
                );
                assert_eq!(
                    found(&db, QueryBuilder::search().from("a").to("a").query()),
                    Vec::<i64>::new()
                );
                assert_eq!(
                    found(&db, QueryBuilder::search().to("a").from("c").query()),
                    Vec::<i64>::new()
                );
            }

            #[test]
            fn search_path_should_honour_conditions_limit_and_offset() {
                let db = graph();

                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .from("a")
                            .to("c")
                            .where_()
                            .node()
                            .query()
                    ),
                    vec![1, 3]
                );
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search().from("a").to("c").limit(2).query()
                    ),
                    vec![1, -3]
                );
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search().from("a").to("c").offset(1).query()
                    ),
                    vec![-3, 3]
                );
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .from("a")
                            .to("c")
                            .offset(1)
                            .limit(1)
                            .query()
                    ),
                    vec![-3]
                );
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .from("a")
                            .to("c")
                            .order_by(DbKeyOrder::Desc("k".into()))
                            .query()
                    ),
                    vec![1, -3, 3]
                );
            }

            #[test]
            fn search_missing_ids_should_fail_with_not_found() {
                let db = graph();

                for query in [
                    QueryBuilder::search().from("zz").query(),
                    QueryBuilder::search().from(99).query(),
                    QueryBuilder::search().depth_first().from("zz").query(),
                    QueryBuilder::search().to("zz").query(),
                    QueryBuilder::search().to(99).query(),
                    QueryBuilder::search().from("a").to("zz").query(),
                    QueryBuilder::search().from("zz").to("a").query(),
                    QueryBuilder::search().to("zz").from("a").query(),
                ] {
                    assert_eq!(failure(&db, &query).ty, DbErrorType::NotFound, "{query:?}");
                }
            }

            #[test]
            fn search_without_origin_and_destination_should_fail_with_not_found() {
                let db = graph();

                assert_eq!(failure(&db, search()).ty, DbErrorType::NotFound);
                assert_eq!(
                    failure(
                        &db,
                        SearchQuery {
                            algorithm: SearchQueryAlgorithm::DepthFirst,
                            ..search()
                        }
                    )
                    .description,
                    "Id '0' not found"
                );
            }

            #[test]
            fn search_limit_and_offset_should_slice_the_result() {
                let db = graph();
                let from = || QueryBuilder::search().from("a");

                assert_eq!(found(&db, from().limit(2).query()), vec![1, -3]);
                assert_eq!(found(&db, from().offset(2).query()), vec![-1, 3, 2, -2]);
                assert_eq!(found(&db, from().offset(1).limit(2).query()), vec![-3, -1]);
                assert_eq!(found(&db, from().offset(6).query()), Vec::<i64>::new());
                assert_eq!(
                    found(&db, from().offset(u64::MAX).query()),
                    Vec::<i64>::new()
                );
                assert_eq!(found(&db, from().limit(u64::MAX).query()).len(), 6);
                assert_eq!(found(&db, from().limit(100).query()).len(), 6);
                assert_eq!(found(&db, from().offset(5).limit(100).query()), vec![-2]);
            }

            #[test]
            fn search_elements_limit_and_offset_should_slice_the_result() {
                let db = graph();
                let elements = || QueryBuilder::search().elements();

                assert_eq!(found(&db, elements().limit(2).query()), vec![1, 2]);
                assert_eq!(found(&db, elements().offset(4).query()), vec![-2, -3]);
                assert_eq!(found(&db, elements().offset(1).limit(1).query()), vec![2]);
                assert_eq!(found(&db, elements().offset(6).query()), Vec::<i64>::new());
            }

            #[test]
            fn search_reverse_limit_and_offset_should_slice_the_result() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().to("c").limit(2).query()),
                    vec![3, -3]
                );
                assert_eq!(
                    found(&db, QueryBuilder::search().to("c").offset(4).query()),
                    vec![2, -1]
                );
            }

            #[test]
            fn search_order_by_should_sort_missing_values_last() {
                let db = graph();
                let asc = DbKeyOrder::Asc("k".into());
                let desc = DbKeyOrder::Desc("k".into());

                assert_eq!(found(&db, ordered(asc)), vec![1, 2, 3, -1, -2, -3]);
                assert_eq!(found(&db, ordered(desc)), vec![2, 1, 3, -1, -2, -3]);
                assert_eq!(
                    found(&db, ordered(DbKeyOrder::Asc("missing".into()))),
                    vec![1, 2, 3, -1, -2, -3]
                );
            }

            #[test]
            fn search_order_by_multiple_keys_should_break_ties_with_the_next_key() {
                let db = scores();

                assert_eq!(
                    found(
                        &db,
                        ordered([DbKeyOrder::Asc("a".into()), DbKeyOrder::Asc("b".into())])
                    ),
                    vec![1, 2, 3, 4, 5]
                );
                assert_eq!(
                    found(
                        &db,
                        ordered([DbKeyOrder::Desc("a".into()), DbKeyOrder::Asc("b".into())])
                    ),
                    vec![3, 4, 1, 2, 5]
                );
                assert_eq!(
                    found(
                        &db,
                        ordered([DbKeyOrder::Asc("a".into()), DbKeyOrder::Desc("b".into())])
                    ),
                    vec![2, 1, 3, 4, 5]
                );
                assert_eq!(
                    found(
                        &db,
                        ordered([DbKeyOrder::Desc("b".into()), DbKeyOrder::Desc("a".into())])
                    ),
                    vec![2, 3, 1, 4, 5]
                );
            }

            #[test]
            fn search_order_by_equal_values_should_keep_id_order() {
                let db = scores();

                assert_eq!(
                    found(&db, ordered(DbKeyOrder::Asc("zz".into()))),
                    vec![1, 2, 3, 4, 5]
                );
                assert_eq!(
                    found(&db, ordered(DbKeyOrder::Desc("zz".into()))),
                    vec![1, 2, 3, 4, 5]
                );
            }

            #[test]
            fn search_order_by_with_limit_and_offset_should_apply_them_after_sorting() {
                let db = scores();
                let order = || [DbKeyOrder::Desc("a".into()), DbKeyOrder::Asc("b".into())];
                let with = |offset: u64, limit: u64| SearchQuery {
                    offset,
                    limit,
                    ..ordered(order())
                };

                assert_eq!(found(&db, with(0, 2)), vec![3, 4]);
                assert_eq!(found(&db, with(1, 2)), vec![4, 1]);
                assert_eq!(found(&db, with(3, 2)), vec![2, 5]);
                assert_eq!(found(&db, with(4, 10)), vec![5]);
                assert_eq!(found(&db, with(5, 1)), Vec::<i64>::new());
                assert_eq!(found(&db, with(0, 5)), vec![3, 4, 1, 2, 5]);
                assert_eq!(found(&db, with(2, 0)), vec![1, 2, 5]);
                assert_eq!(found(&db, with(0, u64::MAX)), vec![3, 4, 1, 2, 5]);
                assert_eq!(found(&db, with(u64::MAX, 1)), Vec::<i64>::new());
                assert_eq!(found(&db, with(u64::MAX, u64::MAX)), Vec::<i64>::new());
            }

            #[test]
            fn search_order_by_should_sort_a_graph_traversal() {
                let db = graph();

                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .from("a")
                            .order_by(DbKeyOrder::Desc("k".into()))
                            .query()
                    ),
                    vec![2, 1, -3, -1, 3, -2]
                );
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .to("c")
                            .order_by(DbKeyOrder::Asc("w".into()))
                            .limit(3)
                            .query()
                    ),
                    vec![-1, -2, 3]
                );
            }

            #[test]
            fn search_order_by_mixed_value_types_should_follow_the_value_ordering() {
                let db = TestDb::new("search_query_mixed").unwrap();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("v", "text").into()],
                            vec![("v", 1).into()],
                            vec![("v", 1.5).into()],
                            vec![("v", 2_u64).into()],
                        ])
                        .query(),
                )
                .unwrap();

                assert_eq!(
                    found(&db, ordered(DbKeyOrder::Asc("v".into()))),
                    vec![2, 4, 3, 1]
                );
                assert_eq!(
                    found(&db, ordered(DbKeyOrder::Desc("v".into()))),
                    vec![1, 3, 4, 2]
                );
            }

            #[test]
            fn search_conditions_should_filter_by_kind() {
                let db = graph();
                let from = || QueryBuilder::search().from("a").where_();

                assert_eq!(found(&db, from().node().query()), vec![1, 3, 2]);
                assert_eq!(found(&db, from().edge().query()), vec![-3, -1, -2]);
                assert_eq!(found(&db, from().not().node().query()), vec![-3, -1, -2]);
                assert_eq!(found(&db, from().not().edge().query()), vec![1, 3, 2]);
            }

            #[test]
            fn search_distance_condition_should_limit_the_traversal() {
                let db = graph();
                let from = || QueryBuilder::search().from("a").where_();

                assert_eq!(
                    found(&db, from().distance(CountComparison::Equal(0)).query()),
                    vec![1]
                );
                assert_eq!(
                    found(&db, from().distance(CountComparison::Equal(1)).query()),
                    vec![-3, -1]
                );
                assert_eq!(
                    found(
                        &db,
                        from().distance(CountComparison::LessThanOrEqual(2)).query()
                    ),
                    vec![1, -3, -1, 3, 2]
                );
                assert_eq!(
                    found(&db, from().distance(CountComparison::LessThan(1)).query()),
                    vec![1]
                );
                assert_eq!(
                    found(
                        &db,
                        from().distance(CountComparison::GreaterThan(2)).query()
                    ),
                    vec![-2]
                );
                assert_eq!(
                    found(
                        &db,
                        from()
                            .distance(CountComparison::GreaterThanOrEqual(3))
                            .query()
                    ),
                    vec![-2]
                );
                assert_eq!(
                    found(&db, from().distance(CountComparison::NotEqual(0)).query()),
                    vec![-3, -1, 3, 2, -2]
                );
                assert_eq!(
                    found(&db, from().distance(CountComparison::Equal(99)).query()),
                    Vec::<i64>::new()
                );
            }

            #[test]
            fn search_edge_count_conditions_should_count_node_edges() {
                let db = graph();
                let elements = || QueryBuilder::search().elements().where_();

                assert_eq!(
                    found(
                        &db,
                        elements().edge_count(CountComparison::Equal(2)).query()
                    ),
                    vec![1, 2, 3]
                );
                assert_eq!(
                    found(
                        &db,
                        elements().edge_count(CountComparison::Equal(3)).query()
                    ),
                    Vec::<i64>::new()
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .edge_count_from(CountComparison::Equal(1))
                            .query()
                    ),
                    vec![2]
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .edge_count_from(CountComparison::Equal(2))
                            .query()
                    ),
                    vec![1]
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .edge_count_from(CountComparison::Equal(0))
                            .query()
                    ),
                    vec![3]
                );
                assert_eq!(
                    found(
                        &db,
                        elements().edge_count_to(CountComparison::Equal(2)).query()
                    ),
                    vec![3]
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .edge_count_to(CountComparison::GreaterThanOrEqual(1))
                            .query()
                    ),
                    vec![2, 3]
                );
            }

            #[test]
            fn search_key_value_conditions_should_compare_property_values() {
                let db = graph();
                let elements = || QueryBuilder::search().elements().where_();

                assert_eq!(
                    found(
                        &db,
                        elements()
                            .key("k")
                            .value(Comparison::GreaterThan(1.into()))
                            .query()
                    ),
                    vec![2]
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .key("k")
                            .value(Comparison::Equal(1.into()))
                            .query()
                    ),
                    vec![1]
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .key("k")
                            .value(Comparison::NotEqual(1.into()))
                            .query()
                    ),
                    vec![2]
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .key("l")
                            .value(Comparison::StartsWith("x".into()))
                            .query()
                    ),
                    vec![2]
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .key("w")
                            .value(Comparison::LessThan(2.into()))
                            .query()
                    ),
                    vec![-1]
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .key("missing")
                            .value(Comparison::Equal(1.into()))
                            .query()
                    ),
                    Vec::<i64>::new()
                );
            }

            #[test]
            fn search_keys_condition_should_require_all_keys() {
                let db = graph();
                let elements = || QueryBuilder::search().elements().where_();

                assert_eq!(found(&db, elements().keys("k").query()), vec![1, 2]);
                assert_eq!(found(&db, elements().keys(["k", "l"]).query()), vec![2]);
                assert_eq!(
                    found(&db, elements().keys(["k", "missing"]).query()),
                    Vec::<i64>::new()
                );
                assert_eq!(found(&db, elements().keys("w").query()), vec![-1, -2]);
            }

            #[test]
            fn search_ids_condition_should_match_listed_ids_and_aliases() {
                let db = graph();
                let elements = || QueryBuilder::search().elements().where_();

                assert_eq!(found(&db, elements().ids([1, -2]).query()), vec![1, -2]);
                assert_eq!(found(&db, elements().ids(["a", "c"]).query()), vec![1, 3]);
                assert_eq!(found(&db, elements().ids(99).query()), Vec::<i64>::new());
            }

            #[test]
            fn search_logic_should_combine_conditions() {
                let db = graph();
                let elements = || QueryBuilder::search().elements().where_();

                assert_eq!(
                    found(
                        &db,
                        elements()
                            .key("k")
                            .value(Comparison::Equal(1.into()))
                            .or()
                            .key("l")
                            .value(Comparison::Equal("x".into()))
                            .query()
                    ),
                    vec![1, 2]
                );
                assert_eq!(
                    found(
                        &db,
                        elements()
                            .key("k")
                            .value(Comparison::GreaterThan(0.into()))
                            .and()
                            .key("l")
                            .value(Comparison::Equal("x".into()))
                            .query()
                    ),
                    vec![2]
                );
                assert_eq!(
                    found(&db, elements().node().and().edge().query()),
                    Vec::<i64>::new()
                );
                assert_eq!(
                    found(&db, elements().node().or().edge().query()),
                    vec![1, 2, 3, -1, -2, -3]
                );
            }

            #[test]
            fn search_nested_where_should_group_conditions() {
                let db = graph();

                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .elements()
                            .where_()
                            .node()
                            .and()
                            .where_()
                            .ids(1)
                            .or()
                            .ids(3)
                            .end_where()
                            .query()
                    ),
                    vec![1, 3]
                );
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .elements()
                            .where_()
                            .ids(1)
                            .or()
                            .where_()
                            .edge()
                            .and()
                            .keys("w")
                            .end_where()
                            .query()
                    ),
                    vec![1, -1, -2]
                );
            }

            #[test]
            fn search_logic_without_nesting_should_evaluate_left_to_right() {
                let db = graph();

                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .elements()
                            .where_()
                            .ids(1)
                            .or()
                            .edge()
                            .and()
                            .keys("w")
                            .query()
                    ),
                    vec![-1, -2]
                );
            }

            #[test]
            fn search_beyond_should_continue_only_through_passing_elements() {
                let db = graph();

                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .from("a")
                            .where_()
                            .node()
                            .and()
                            .beyond()
                            .keys("zz")
                            .query()
                    ),
                    vec![1]
                );
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .from("a")
                            .where_()
                            .node()
                            .and()
                            .beyond()
                            .edge()
                            .or()
                            .node()
                            .query()
                    ),
                    vec![1, 3, 2]
                );
            }

            #[test]
            fn search_not_beyond_should_stop_at_passing_elements() {
                let db = graph();

                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .from("a")
                            .where_()
                            .not_beyond()
                            .key("k")
                            .value(Comparison::Equal(2.into()))
                            .query()
                    ),
                    vec![1, -3, -1, 3, 2]
                );
            }

            #[test]
            fn search_conditions_should_filter_the_reverse_search() {
                let db = graph();

                assert_eq!(
                    found(&db, QueryBuilder::search().to("c").where_().node().query()),
                    vec![3, 1, 2]
                );
                assert_eq!(
                    found(&db, QueryBuilder::search().to("c").where_().edge().query()),
                    vec![-3, -2, -1]
                );
            }

            #[test]
            fn search_conditions_should_filter_the_depth_first_search() {
                let db = graph();

                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .depth_first()
                            .from("a")
                            .where_()
                            .node()
                            .query()
                    ),
                    vec![1, 3, 2]
                );
            }

            #[test]
            fn search_conditions_with_limit_and_order_should_filter_first() {
                let db = graph();

                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .elements()
                            .order_by(DbKeyOrder::Desc("k".into()))
                            .limit(1)
                            .where_()
                            .node()
                            .query()
                    ),
                    vec![2]
                );
            }

            #[test]
            fn search_index_should_find_ids_by_indexed_value() {
                let db = graph();
                db.exec_mut(QueryBuilder::insert().index("k").query())
                    .unwrap();

                assert_eq!(
                    found(&db, QueryBuilder::search().index("k").value(2).query()),
                    vec![2]
                );
                assert_eq!(
                    found(&db, QueryBuilder::search().index("k").value(9).query()),
                    Vec::<i64>::new()
                );
            }

            #[test]
            fn search_index_should_filter_by_remaining_conditions() {
                let db = scores();
                db.exec_mut(QueryBuilder::insert().index("a").query())
                    .unwrap();

                assert_eq!(
                    found(&db, QueryBuilder::search().index("a").value(1).query()),
                    vec![1, 2]
                );
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .index("a")
                            .value(1)
                            .where_()
                            .key("b")
                            .value(Comparison::Equal("y".into()))
                            .query()
                    ),
                    vec![2]
                );
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .index("a")
                            .value(1)
                            .where_()
                            .key("b")
                            .value(Comparison::Equal("zz".into()))
                            .query()
                    ),
                    Vec::<i64>::new()
                );
            }

            #[test]
            fn search_index_with_limit_should_stop_filtering_at_the_limit() {
                let db = scores();
                db.exec_mut(QueryBuilder::insert().index("a").query())
                    .unwrap();

                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .index("a")
                            .value(1)
                            .limit(1)
                            .where_()
                            .keys("b")
                            .query()
                    ),
                    vec![1]
                );
            }

            #[test]
            fn search_index_should_sort_limit_and_offset() {
                let db = scores();
                db.exec_mut(QueryBuilder::insert().index("a").query())
                    .unwrap();
                let index = || QueryBuilder::search().index("a").value(2);

                assert_eq!(found(&db, index().query()), vec![3, 4]);
                assert_eq!(
                    found(&db, index().order_by(DbKeyOrder::Desc("b".into())).query()),
                    vec![3, 4]
                );
                assert_eq!(
                    found(&db, index().order_by(DbKeyOrder::Asc("b".into())).query()),
                    vec![3, 4]
                );
                assert_eq!(found(&db, index().limit(1).query()), vec![3]);
                assert_eq!(found(&db, index().offset(1).query()), vec![4]);
                assert_eq!(found(&db, index().offset(2).query()), Vec::<i64>::new());
                assert_eq!(
                    found(
                        &db,
                        QueryBuilder::search()
                            .index("a")
                            .value(1)
                            .order_by(DbKeyOrder::Desc("b".into()))
                            .query()
                    ),
                    vec![2, 1]
                );
            }

            #[test]
            fn search_index_missing_index_should_fail_with_not_found() {
                let db = graph();

                let error = failure(&db, QueryBuilder::search().index("k").value(1).query());

                assert_eq!(error.ty, DbErrorType::NotFound);
            }

            #[test]
            fn search_index_without_condition_should_fail() {
                let db = graph();
                let query = SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    ..search()
                };

                let error = failure(&db, query);

                assert_eq!(error.ty, DbErrorType::NotEnoughData);
                assert_eq!(
                    error.description,
                    "Index condition is required for index search"
                );
            }

            #[test]
            fn search_index_with_other_first_condition_should_fail() {
                let db = graph();

                for data in [
                    QueryConditionData::Node,
                    QueryConditionData::Edge,
                    QueryConditionData::Keys(vec!["k".into()]),
                    QueryConditionData::Ids(vec![1.into()]),
                    QueryConditionData::Where(vec![condition(key_value(
                        "k",
                        Comparison::Equal(1.into()),
                    ))]),
                ] {
                    let query = SearchQuery {
                        algorithm: SearchQueryAlgorithm::Index,
                        conditions: vec![condition(data)],
                        ..search()
                    };

                    let error = failure(&db, &query);

                    assert_eq!(error.ty, DbErrorType::NotAllowed, "{query:?}");
                    assert_eq!(error.description, "Index condition must be key value");
                }
            }

            #[test]
            fn search_index_with_other_comparison_should_fail() {
                let db = graph();
                db.exec_mut(QueryBuilder::insert().index("k").query())
                    .unwrap();

                for comparison in [
                    Comparison::GreaterThan(2.into()),
                    Comparison::GreaterThanOrEqual(2.into()),
                    Comparison::LessThan(2.into()),
                    Comparison::LessThanOrEqual(2.into()),
                    Comparison::NotEqual(2.into()),
                    Comparison::Contains(2.into()),
                    Comparison::StartsWith(2.into()),
                    Comparison::EndsWith(2.into()),
                    Comparison::Any(2.into()),
                    Comparison::Regex("2".into()),
                ] {
                    let query = SearchQuery {
                        algorithm: SearchQueryAlgorithm::Index,
                        conditions: vec![condition(key_value("k", comparison.clone()))],
                        ..search()
                    };

                    let error = failure(&db, &query);

                    assert_eq!(error.ty, DbErrorType::NotAllowed, "{comparison:?}");
                    assert_eq!(
                        error.description,
                        "Index condition must be an equality comparison"
                    );
                }
            }
        }

        mod slice {
            use super::*;

            fn slice(offset: u64, limit: u64, len: i64) -> Vec<i64> {
                SearchQuery {
                    offset,
                    limit,
                    ..search()
                }
                .slice((1..=len).map(DbId).collect())
                .into_iter()
                .map(|id| id.0)
                .collect()
            }

            #[test]
            fn slice_should_skip_offset_and_truncate_to_limit() {
                assert_eq!(slice(0, 0, 4), vec![1, 2, 3, 4]);
                assert_eq!(slice(1, 0, 4), vec![2, 3, 4]);
                assert_eq!(slice(0, 2, 4), vec![1, 2]);
                assert_eq!(slice(1, 2, 4), vec![2, 3]);
                assert_eq!(slice(3, 5, 4), vec![4]);
            }

            #[test]
            fn slice_out_of_range_should_be_empty() {
                assert_eq!(slice(4, 0, 4), Vec::<i64>::new());
                assert_eq!(slice(u64::MAX, 0, 4), Vec::<i64>::new());
                assert_eq!(slice(0, 3, 0), Vec::<i64>::new());
                assert_eq!(slice(1, 1, 0), Vec::<i64>::new());
            }

            #[test]
            fn slice_huge_limit_should_keep_everything() {
                assert_eq!(slice(0, u64::MAX, 3), vec![1, 2, 3]);
                assert_eq!(slice(2, u64::MAX, 3), vec![3]);
            }
        }

        mod sort {
            use super::*;

            fn sorted(query: &SearchQuery, db: &TestDb, ids: &[i64]) -> Vec<i64> {
                let mut ids = ids.iter().copied().map(DbId).collect::<Vec<_>>();
                db.transaction(|t| query.sort(&mut ids, t)).unwrap();
                ids.into_iter().map(|id| id.0).collect()
            }

            #[test]
            fn sort_should_order_by_the_keys() {
                let db = scores();
                let query = ordered([DbKeyOrder::Desc("a".into()), DbKeyOrder::Asc("b".into())]);

                assert_eq!(sorted(&query, &db, &[5, 4, 3, 2, 1]), vec![3, 4, 1, 2, 5]);
            }

            #[test]
            fn sort_empty_should_stay_empty() {
                let db = scores();

                assert_eq!(
                    sorted(&ordered(DbKeyOrder::Asc("a".into())), &db, &[]),
                    Vec::<i64>::new()
                );
            }

            #[test]
            fn sort_with_limit_should_keep_only_offset_plus_limit_smallest() {
                let db = scores();
                let query = SearchQuery {
                    limit: 2,
                    ..ordered(DbKeyOrder::Desc("a".into()))
                };

                assert_eq!(sorted(&query, &db, &[1, 2, 3, 4, 5]), vec![3, 4]);
            }

            #[test]
            fn sort_unknown_key_should_keep_the_input_order() {
                let db = scores();
                let query = ordered(DbKeyOrder::Desc("zz".into()));

                assert_eq!(sorted(&query, &db, &[3, 1, 2]), vec![3, 1, 2]);
            }

            #[test]
            fn sort_missing_id_should_order_it_as_without_values() {
                let db = scores();
                let query = ordered(DbKeyOrder::Asc("a".into()));

                assert_eq!(sorted(&query, &db, &[99, 3, 1]), vec![1, 3, 99]);
            }
        }

        mod search_query_builder {
            use super::*;

            mod search_mut {
                use super::*;

                #[test]
                fn search_mut_should_return_itself() {
                    let mut query = search();

                    query.search_mut().limit = 7;

                    assert_eq!(query.limit, 7);
                }
            }
        }
    }
}
