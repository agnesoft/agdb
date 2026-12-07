//! An in-memory log store for tests and simulations.
//!
//! Clones share the same log, like handles of one database, and `duplicate` makes an independent
//! copy, e.g. of a disk at the moment of a crash. Writes can be made to fail to test the recovery
//! from storage errors. A poisoned lock is recovered.

use crate::cluster::log_store::Data;
use crate::cluster::log_store::LogOp;
use crate::cluster::log_store::LogState;
use crate::cluster::log_store::LogStore;
use crate::cluster::log_store::StoreError;
use crate::cluster::log_store::apply_ops;
use crate::cluster::log_store::tests::entries;
use crate::cluster::message::Entry;
use crate::cluster::message::SizedId;
use agdb::AgdbSerialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub(crate) struct TestLog<T, R> {
    inner: Arc<Mutex<Inner<T, R>>>,
}

#[derive(Debug)]
struct Inner<T, R> {
    state: LogState,
    entries: BTreeMap<u64, Entry<T, R>>,
    failing: bool,
}

impl<T, R> Default for TestLog<T, R> {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                state: LogState::default(),
                entries: BTreeMap::new(),
                failing: false,
            })),
        }
    }
}

impl<T: Data, R: Data> TestLog<T, R> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn set_failing(&self, failing: bool) {
        self.lock().failing = failing;
    }

    pub(crate) fn clear(&self) {
        let mut inner = self.lock();
        inner.state = LogState::default();
        inner.entries.clear();
    }

    pub(crate) fn duplicate(&self) -> Self {
        let inner = self.lock();
        Self {
            inner: Arc::new(Mutex::new(Inner {
                state: inner.state,
                entries: inner.entries.clone(),
                failing: false,
            })),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner<T, R>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl<T: Data, R: Data> LogStore<T, R> for TestLog<T, R> {
    fn state(&self) -> Result<LogState, StoreError> {
        Ok(self.lock().state)
    }

    fn entries(&self, from: u64, to: u64, max_size: u64) -> Result<Vec<Entry<T, R>>, StoreError> {
        let inner = self.lock();

        if from <= inner.state.first.index {
            return Err(StoreError::Compacted);
        }

        let mut result = vec![];
        let mut size = 0;

        if from > to {
            return Ok(result);
        }

        for entry in inner.entries.range(from..=to).map(|(_, e)| e) {
            size += entry.serialized_size();

            if size > max_size && !result.is_empty() {
                break;
            }

            result.push(entry.clone());
        }

        Ok(result)
    }

    fn ids(&self, from: u64, to: u64) -> Result<Vec<SizedId>, StoreError> {
        let inner = self.lock();

        if from <= inner.state.first.index {
            return Err(StoreError::Compacted);
        }

        if from > to {
            return Ok(vec![]);
        }

        Ok(inner
            .entries
            .range(from..=to)
            .map(|(_, e)| e.sized_id())
            .collect())
    }

    fn write(&self, ops: &[LogOp<T, R>]) -> Result<(), StoreError> {
        let mut inner = self.lock();

        if inner.failing {
            return Err(StoreError::Storage("write failed".to_string()));
        }

        let state = apply_ops(inner.state, ops, |index| {
            inner
                .entries
                .get(&index)
                .map(|e| e.term)
                .ok_or(StoreError::Compacted)
        })?;

        for op in ops {
            match op {
                LogOp::Hard(_) => {}
                LogOp::Truncate { after } => {
                    inner.entries.split_off(&(after + 1));
                }
                LogOp::Append(entries) => {
                    for entry in entries {
                        inner.entries.insert(entry.index, entry.clone());
                    }
                }
                LogOp::Prune { to } => {
                    inner.entries = inner.entries.split_off(&(to.index + 1));
                }
                LogOp::Reset { .. } => inner.entries.clear(),
            }
        }

        inner.state = state;
        Ok(())
    }
}

mod log_store {
    use super::*;
    use crate::cluster::log_store::tests::log_store as case;

    mod state {
        use super::*;

        #[test]
        fn state_of_an_empty_log_should_be_default() {
            case::state::state_of_an_empty_log_should_be_default(TestLog::new());
        }

        #[test]
        fn state_of_a_poisoned_log_should_recover_the_log() {
            // GIVEN
            let log = TestLog::<u64, u64>::new();
            let poisoner = log.clone();
            let poisoned = std::thread::spawn(move || {
                let _held = poisoner.lock();
                panic!("poisoned");
            })
            .join();

            // WHEN
            let result = log.state();

            // THEN
            assert!(poisoned.is_err());
            assert_eq!(result, Ok(LogState::default()));
        }
    }

    mod entries {
        use super::*;

        #[test]
        fn entries_should_return_the_range() {
            case::entries::entries_should_return_the_range(TestLog::new());
        }

        #[test]
        fn entries_should_stop_at_the_last_entry() {
            case::entries::entries_should_stop_at_the_last_entry(TestLog::new());
        }

        #[test]
        fn entries_should_fit_the_max_size_but_return_at_least_one() {
            case::entries::entries_should_fit_the_max_size_but_return_at_least_one(TestLog::new());
        }

        #[test]
        fn entries_after_the_last_should_be_empty() {
            case::entries::entries_after_the_last_should_be_empty(TestLog::new());
        }

        #[test]
        fn entries_of_an_empty_range_should_be_empty() {
            case::entries::entries_of_an_empty_range_should_be_empty(TestLog::new());
        }

        #[test]
        fn entries_pruned_should_be_compacted() {
            case::entries::entries_pruned_should_be_compacted(TestLog::new());
        }
    }

    mod ids {
        use super::*;

        #[test]
        fn ids_should_return_the_sized_ids_of_the_range() {
            case::ids::ids_should_return_the_sized_ids_of_the_range(TestLog::new());
        }

        #[test]
        fn ids_should_stop_at_the_last_entry() {
            case::ids::ids_should_stop_at_the_last_entry(TestLog::new());
        }

        #[test]
        fn ids_of_an_empty_range_should_be_empty() {
            case::ids::ids_of_an_empty_range_should_be_empty(TestLog::new());
        }

        #[test]
        fn ids_pruned_should_be_compacted() {
            case::ids::ids_pruned_should_be_compacted(TestLog::new());
        }
    }

    mod write {
        use super::*;

        #[test]
        fn write_should_store_the_hard_state() {
            case::write::write_should_store_the_hard_state(TestLog::new());
        }

        #[test]
        fn write_should_append_after_the_last_entry() {
            case::write::write_should_append_after_the_last_entry(TestLog::new());
        }

        #[test]
        fn write_should_truncate_and_append_in_one_write() {
            case::write::write_should_truncate_and_append_in_one_write(TestLog::new());
        }

        #[test]
        fn write_truncate_after_the_last_should_keep_the_log() {
            case::write::write_truncate_after_the_last_should_keep_the_log(TestLog::new());
        }

        #[test]
        fn write_of_an_empty_append_should_keep_the_log() {
            case::write::write_of_an_empty_append_should_keep_the_log(TestLog::new());
        }

        #[test]
        fn write_should_prune_up_to_the_boundary() {
            case::write::write_should_prune_up_to_the_boundary(TestLog::new());
        }

        #[test]
        fn write_prune_of_everything_should_keep_the_last_as_first() {
            case::write::write_prune_of_everything_should_keep_the_last_as_first(TestLog::new());
        }

        #[test]
        fn write_should_reset_to_a_snapshot() {
            case::write::write_should_reset_to_a_snapshot(TestLog::new());
        }

        #[test]
        fn write_invalid_op_should_write_nothing() {
            case::write::write_invalid_op_should_write_nothing(TestLog::new());
        }

        #[test]
        fn write_should_fail_while_set_failing() {
            // GIVEN
            let log = TestLog::<u64, u64>::new();
            log.set_failing(true);

            // WHEN
            let failed = log.write(&[LogOp::Append(entries(1, 1, 1))]);
            log.set_failing(false);
            let written = log.write(&[LogOp::Append(entries(1, 1, 1))]);

            // THEN
            assert_eq!(failed, Err(StoreError::Storage("write failed".to_string())));
            assert_eq!(written, Ok(()));
        }

        #[test]
        fn write_to_a_duplicate_should_not_change_the_original() {
            // GIVEN
            let log = TestLog::<u64, u64>::new();
            log.write(&[LogOp::Append(entries(1, 1, 1))]).unwrap();

            // WHEN
            let copy = log.duplicate();
            copy.write(&[LogOp::Append(entries(2, 2, 1))]).unwrap();

            // THEN
            assert_eq!(log.state().unwrap().last.index, 1);
            assert_eq!(copy.state().unwrap().last.index, 2);
        }
    }
}
