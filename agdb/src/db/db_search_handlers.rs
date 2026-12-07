use crate::DbError;
use crate::DbId;
use crate::StorageData;
use crate::Transaction;
use crate::graph_search::SearchControl;
use crate::graph_search::SearchHandler;
use crate::graph_search::path_search::PathSearchHandler;
use crate::transaction::Resolved;

pub struct DefaultHandler<'a, Store: StorageData> {
    db: &'a Transaction<'a, Store>,
    conditions: &'a [Resolved<'a>],
}

pub struct LimitHandler<'a, Store: StorageData> {
    limit: u64,
    counter: u64,
    db: &'a Transaction<'a, Store>,
    conditions: &'a [Resolved<'a>],
}

pub struct OffsetHandler<'a, Store: StorageData> {
    offset: u64,
    counter: u64,
    db: &'a Transaction<'a, Store>,
    conditions: &'a [Resolved<'a>],
}

pub struct LimitOffsetHandler<'a, Store: StorageData> {
    limit: u64,
    offset: u64,
    counter: u64,
    db: &'a Transaction<'a, Store>,
    conditions: &'a [Resolved<'a>],
}

pub struct PathHandler<'a, Store: StorageData> {
    db: &'a Transaction<'a, Store>,
    conditions: &'a [Resolved<'a>],
}

impl<'a, Store: StorageData> DefaultHandler<'a, Store> {
    pub fn new(db: &'a Transaction<'a, Store>, conditions: &'a [Resolved<'a>]) -> Self {
        Self { db, conditions }
    }
}

impl<'a, Store: StorageData> LimitHandler<'a, Store> {
    pub fn new(limit: u64, db: &'a Transaction<'a, Store>, conditions: &'a [Resolved<'a>]) -> Self {
        Self {
            limit,
            counter: 0,
            db,
            conditions,
        }
    }
}

impl<'a, Store: StorageData> OffsetHandler<'a, Store> {
    pub fn new(
        offset: u64,
        db: &'a Transaction<'a, Store>,
        conditions: &'a [Resolved<'a>],
    ) -> Self {
        Self {
            offset,
            counter: 0,
            db,
            conditions,
        }
    }
}

impl<'a, Store: StorageData> LimitOffsetHandler<'a, Store> {
    pub fn new(
        limit: u64,
        offset: u64,
        db: &'a Transaction<'a, Store>,
        conditions: &'a [Resolved<'a>],
    ) -> Self {
        Self {
            limit: limit.saturating_add(offset),
            offset,
            counter: 0,
            db,
            conditions,
        }
    }
}

impl<'a, Store: StorageData> PathHandler<'a, Store> {
    pub fn new(db: &'a Transaction<'a, Store>, conditions: &'a [Resolved<'a>]) -> Self {
        Self { db, conditions }
    }
}

impl<Store: StorageData> SearchHandler for DefaultHandler<'_, Store> {
    fn process(&mut self, index: DbId, distance: u64) -> Result<SearchControl, DbError> {
        self.db
            .evaluate_conditions(index, distance, self.conditions)
    }
}

impl<Store: StorageData> SearchHandler for LimitHandler<'_, Store> {
    fn process(&mut self, index: DbId, distance: u64) -> Result<SearchControl, DbError> {
        let control = self
            .db
            .evaluate_conditions(index, distance, self.conditions)?;
        let add = control.is_true();

        if add {
            self.counter += 1;
        }

        if self.counter == self.limit {
            Ok(SearchControl::Finish(add))
        } else {
            Ok(control)
        }
    }
}

impl<Store: StorageData> SearchHandler for OffsetHandler<'_, Store> {
    fn process(&mut self, index: DbId, distance: u64) -> Result<SearchControl, DbError> {
        let mut control = self
            .db
            .evaluate_conditions(index, distance, self.conditions)?;

        if control.is_true() {
            self.counter += 1;
            control.set_value(self.offset < self.counter);
        }

        Ok(control)
    }
}

impl<Store: StorageData> SearchHandler for LimitOffsetHandler<'_, Store> {
    fn process(&mut self, index: DbId, distance: u64) -> Result<SearchControl, DbError> {
        let mut control = self
            .db
            .evaluate_conditions(index, distance, self.conditions)?;

        if control.is_true() {
            self.counter += 1;
            control.set_value(self.offset < self.counter);
        }

        if self.counter == self.limit {
            Ok(SearchControl::Finish(control.is_true()))
        } else {
            Ok(control)
        }
    }
}

impl<Store: StorageData> PathSearchHandler for PathHandler<'_, Store> {
    fn process(&self, index: DbId, distance: u64) -> Result<(u64, bool), DbError> {
        let control = self
            .db
            .evaluate_conditions(index, distance, self.conditions)?;
        let add = control.is_true();

        // WHY: branchless so every storage instantiation covers the same regions.
        let step = matches!(control, SearchControl::Continue(_)) as u64 * (1 + (!add) as u64);

        Ok((step, add))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbMemory;
    use crate::MemoryStorage;
    use crate::QueryCondition;
    use crate::QueryConditionData;
    use crate::QueryConditionLogic;
    use crate::QueryConditionModifier;
    use crate::QueryId;
    use crate::query::query_condition::CountComparison;
    use crate::test_utilities::test_file::TestFile;

    const CONTINUE: fn(bool) -> SearchControl = SearchControl::Continue;
    const FINISH: fn(bool) -> SearchControl = SearchControl::Finish;
    const STOP: fn(bool) -> SearchControl = SearchControl::Stop;

    fn condition(data: QueryConditionData) -> QueryCondition {
        QueryCondition {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
            data,
        }
    }

    fn ids(ids: &[i64]) -> Vec<QueryCondition> {
        vec![condition(QueryConditionData::Ids(
            ids.iter().map(|id| QueryId::Id(DbId(*id))).collect(),
        ))]
    }

    fn distance(comparison: CountComparison) -> Vec<QueryCondition> {
        vec![condition(QueryConditionData::Distance(comparison))]
    }

    fn with_transaction(f: impl FnOnce(&Transaction<'_, MemoryStorage>)) {
        let file = TestFile::new();
        let db = DbMemory::new(file.file_name()).unwrap();

        db.transaction(|t| {
            f(t);
            Ok::<(), DbError>(())
        })
        .unwrap();
    }

    fn all() -> Vec<QueryCondition> {
        Vec::new()
    }

    mod default_handler {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_keep_conditions() {
                with_transaction(|t| {
                    let conditions = ids(&[1]);

                    let conditions = t.resolve(&conditions).unwrap();
                    let handler = DefaultHandler::new(t, &conditions);

                    assert!(std::ptr::eq(handler.conditions, &conditions[..]));
                });
            }
        }

        mod search_handler {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_without_conditions_should_accept_everything() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = DefaultHandler::new(t, &conditions);

                        for id in [1, 2, -1, i64::MAX] {
                            assert_eq!(handler.process(DbId(id), 0), Ok(CONTINUE(true)));
                        }
                    });
                }

                #[test]
                fn process_should_return_condition_result_unchanged() {
                    with_transaction(|t| {
                        let conditions = ids(&[2, 4]);
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = DefaultHandler::new(t, &conditions);

                        assert_eq!(handler.process(DbId(2), 0), Ok(CONTINUE(true)));
                        assert_eq!(handler.process(DbId(3), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(4), 9), Ok(CONTINUE(true)));
                    });
                }

                #[test]
                fn process_should_keep_stop_from_distance_condition() {
                    with_transaction(|t| {
                        let conditions = distance(CountComparison::Equal(1));
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = DefaultHandler::new(t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(1), 1), Ok(STOP(true)));
                        assert_eq!(handler.process(DbId(1), 2), Ok(STOP(false)));
                    });
                }

                #[test]
                fn process_should_not_count_calls() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = DefaultHandler::new(t, &conditions);

                        for _ in 0..100 {
                            assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(true)));
                        }
                    });
                }

                #[test]
                fn process_unknown_alias_should_reject_element() {
                    with_transaction(|t| {
                        let conditions =
                            vec![condition(QueryConditionData::Ids(vec![QueryId::Alias(
                                "missing".to_string(),
                            )]))];
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = DefaultHandler::new(t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                    });
                }
            }
        }
    }

    mod limit_handler {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_start_counting_from_zero() {
                with_transaction(|t| {
                    let conditions = all();

                    let conditions = t.resolve(&conditions).unwrap();
                    let handler = LimitHandler::new(3, t, &conditions);

                    assert_eq!(handler.limit, 3);
                    assert_eq!(handler.counter, 0);
                });
            }
        }

        mod search_handler {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_finish_with_element_reaching_limit() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitHandler::new(3, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(true)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(CONTINUE(true)));
                        assert_eq!(handler.process(DbId(3), 0), Ok(FINISH(true)));
                    });
                }

                #[test]
                fn process_limit_one_should_finish_on_first_match() {
                    with_transaction(|t| {
                        let conditions = ids(&[2]);
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitHandler::new(1, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(FINISH(true)));
                    });
                }

                #[test]
                fn process_should_not_count_rejected_elements() {
                    with_transaction(|t| {
                        let conditions = ids(&[1, 3]);
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitHandler::new(2, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(true)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(5), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.counter, 1);
                        assert_eq!(handler.process(DbId(3), 0), Ok(FINISH(true)));
                    });
                }

                #[test]
                fn process_stop_should_be_replaced_by_finish_at_limit() {
                    with_transaction(|t| {
                        let conditions = distance(CountComparison::Equal(0));
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitHandler::new(2, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(STOP(true)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(FINISH(true)));
                    });
                }

                #[test]
                fn process_stop_without_match_should_stay_stop() {
                    with_transaction(|t| {
                        let conditions = distance(CountComparison::Equal(0));
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitHandler::new(2, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 5), Ok(STOP(false)));
                        assert_eq!(handler.counter, 0);
                    });
                }

                #[test]
                fn process_with_huge_limit_should_never_finish() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitHandler::new(u64::MAX, t, &conditions);

                        for id in 1..50 {
                            assert_eq!(handler.process(DbId(id), 0), Ok(CONTINUE(true)));
                        }
                    });
                }
            }
        }
    }

    mod offset_handler {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_start_counting_from_zero() {
                with_transaction(|t| {
                    let conditions = all();

                    let conditions = t.resolve(&conditions).unwrap();
                    let handler = OffsetHandler::new(3, t, &conditions);

                    assert_eq!(handler.offset, 3);
                    assert_eq!(handler.counter, 0);
                });
            }
        }

        mod search_handler {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_skip_first_matching_elements() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = OffsetHandler::new(2, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(3), 0), Ok(CONTINUE(true)));
                        assert_eq!(handler.process(DbId(4), 0), Ok(CONTINUE(true)));
                    });
                }

                #[test]
                fn process_should_not_count_rejected_elements() {
                    with_transaction(|t| {
                        let conditions = ids(&[1, 3, 4]);
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = OffsetHandler::new(1, t, &conditions);

                        assert_eq!(handler.process(DbId(2), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.counter, 0);
                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(3), 0), Ok(CONTINUE(true)));
                        assert_eq!(handler.process(DbId(9), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(4), 0), Ok(CONTINUE(true)));
                    });
                }

                #[test]
                fn process_should_keep_control_kind_while_skipping() {
                    with_transaction(|t| {
                        let conditions = distance(CountComparison::Equal(0));
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = OffsetHandler::new(1, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(STOP(false)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(STOP(true)));
                        assert_eq!(handler.process(DbId(3), 1), Ok(STOP(false)));
                    });
                }

                #[test]
                fn process_with_offset_beyond_matches_should_accept_nothing() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = OffsetHandler::new(u64::MAX, t, &conditions);

                        for id in 1..20 {
                            assert_eq!(handler.process(DbId(id), 0), Ok(CONTINUE(false)));
                        }
                    });
                }
            }
        }
    }

    mod limit_offset_handler {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_add_offset_to_limit() {
                with_transaction(|t| {
                    let conditions = all();

                    let conditions = t.resolve(&conditions).unwrap();
                    let handler = LimitOffsetHandler::new(3, 2, t, &conditions);

                    assert_eq!(handler.limit, 5);
                    assert_eq!(handler.offset, 2);
                    assert_eq!(handler.counter, 0);
                });
            }

            #[test]
            fn new_should_saturate_limit_plus_offset() {
                with_transaction(|t| {
                    let conditions = all();

                    let conditions = t.resolve(&conditions).unwrap();
                    let handler = LimitOffsetHandler::new(u64::MAX, 5, t, &conditions);

                    assert_eq!(handler.limit, u64::MAX);
                    assert_eq!(handler.offset, 5);
                });
            }
        }

        mod search_handler {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_skip_offset_then_finish_after_limit() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitOffsetHandler::new(2, 1, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(CONTINUE(true)));
                        assert_eq!(handler.process(DbId(3), 0), Ok(FINISH(true)));
                    });
                }

                #[test]
                fn process_limit_one_offset_zero_should_finish_on_first_match() {
                    with_transaction(|t| {
                        let conditions = ids(&[2]);
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitOffsetHandler::new(1, 0, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(FINISH(true)));
                    });
                }

                #[test]
                fn process_should_not_count_rejected_elements() {
                    with_transaction(|t| {
                        let conditions = ids(&[1, 3, 5]);
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitOffsetHandler::new(1, 1, t, &conditions);

                        assert_eq!(handler.process(DbId(2), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(4), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(3), 0), Ok(FINISH(true)));
                    });
                }

                #[test]
                fn process_stop_should_be_replaced_by_finish_at_limit() {
                    with_transaction(|t| {
                        let conditions = distance(CountComparison::Equal(0));
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitOffsetHandler::new(1, 1, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(STOP(false)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(FINISH(true)));
                    });
                }

                #[test]
                fn process_finishing_inside_offset_should_not_add() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler = LimitOffsetHandler::new(0, 2, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                        assert_eq!(handler.process(DbId(2), 0), Ok(FINISH(false)));
                    });
                }

                #[test]
                fn process_with_huge_limit_and_offset_should_not_overflow() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let mut handler =
                            LimitOffsetHandler::new(u64::MAX, u64::MAX, t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok(CONTINUE(false)));
                    });
                }
            }
        }
    }

    mod path_handler {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_keep_conditions() {
                with_transaction(|t| {
                    let conditions = ids(&[7]);

                    let conditions = t.resolve(&conditions).unwrap();
                    let handler = PathHandler::new(t, &conditions);

                    assert!(std::ptr::eq(handler.conditions, &conditions[..]));
                });
            }
        }

        mod path_search_handler {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_accepted_element_should_cost_one() {
                    with_transaction(|t| {
                        let conditions = all();
                        let conditions = t.resolve(&conditions).unwrap();
                        let handler = PathHandler::new(t, &conditions);

                        assert_eq!(handler.process(DbId(1), 0), Ok((1, true)));
                    });
                }

                #[test]
                fn process_rejected_element_should_cost_two() {
                    with_transaction(|t| {
                        let conditions = ids(&[1]);
                        let conditions = t.resolve(&conditions).unwrap();
                        let handler = PathHandler::new(t, &conditions);

                        assert_eq!(handler.process(DbId(2), 0), Ok((2, false)));
                    });
                }

                #[test]
                fn process_stopped_element_should_cost_nothing() {
                    with_transaction(|t| {
                        let conditions = distance(CountComparison::Equal(1));
                        let conditions = t.resolve(&conditions).unwrap();
                        let handler = PathHandler::new(t, &conditions);

                        assert_eq!(handler.process(DbId(1), 1), Ok((0, true)));
                        assert_eq!(handler.process(DbId(1), 2), Ok((0, false)));
                        assert_eq!(handler.process(DbId(1), 0), Ok((2, false)));
                    });
                }
            }
        }
    }
}
