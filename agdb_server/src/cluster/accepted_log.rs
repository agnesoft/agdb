//! The entries of the log as accepted by the raft, kept in memory ahead of the log store.
//!
//! The node applies every write it queues to the writer to the accepted log as well, so the leader
//! streams entries to its followers while they are still being written and the applier reads the
//! committed entries without going to the store.
//!
//! Only a window of the latest admitted entries and the entries not admitted to the applier yet are
//! held in memory, the latter up to a budget once they are durable, so the memory does not grow with
//! the retained log or with a lagging applier. The entries up to the floor are durable and read from
//! the store instead: a read below the floor answers `Store` with the
//! end of that read. A read at or below the boundary of the log answers `Compacted`, that follower
//! needs a snapshot. A started node and a node recovered from a failed write hold no entries until
//! new ones are accepted.
//!
//! An entry keeps its serialized size and shares its payload, so sizing a batch costs nothing and
//! the committed entries go to the applier without a copy.

use crate::cluster::log_store::LogOp;
use crate::cluster::message::Abandon;
use crate::cluster::message::Entry;
use crate::cluster::message::LogId;
use crate::cluster::message::Payload;
use agdb::AgdbSerialize;
use std::collections::VecDeque;
use std::sync::Arc;

struct Accepted<T, R> {
    index: u64,
    term: u64,
    payload: Payload<Arc<T>>,
    abandons: Vec<Abandon<R>>,
    size: u64,
}

impl<T: Clone, R: Clone> Accepted<T, R> {
    fn entry(&self) -> Entry<T, R> {
        Entry {
            index: self.index,
            term: self.term,
            payload: self.payload.clone().map(|data| T::clone(&data)),
            abandons: self.abandons.clone(),
        }
    }
}

pub(crate) type Admitted<T, R> = (u64, u64, Payload<Arc<T>>, Vec<Abandon<R>>);

#[derive(Debug, PartialEq)]
pub(crate) enum Read<V> {
    Memory(V),
    Store { to: u64 },
    Compacted,
}

impl<V> Read<V> {
    pub(crate) fn memory(self) -> Option<V> {
        match self {
            Read::Memory(value) => Some(value),
            _ => None,
        }
    }

    fn map<U>(self, f: impl FnOnce(V) -> U) -> Read<U> {
        match self {
            Read::Memory(value) => Read::Memory(f(value)),
            Read::Store { to } => Read::Store { to },
            Read::Compacted => Read::Compacted,
        }
    }
}

pub(crate) struct AcceptedLog<T, R> {
    first: LogId,
    floor: u64,
    entries: VecDeque<Accepted<T, R>>,
    window: u64,
    budget: u64,
    admitted: u64,
    kept: u64,
    total: u64,
}

impl<T: Clone + AgdbSerialize, R: Clone + AgdbSerialize> AcceptedLog<T, R> {
    pub(crate) fn new(first: LogId, last: u64, window: u64, budget: u64) -> Self {
        Self {
            first,
            floor: last,
            entries: VecDeque::new(),
            window,
            budget,
            admitted: first.index,
            kept: 0,
            total: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn first(&self) -> LogId {
        self.first
    }

    pub(crate) fn apply(&mut self, ops: &[LogOp<T, R>]) {
        for op in ops {
            match op {
                LogOp::Hard(_) => {}
                LogOp::Truncate { after } => {
                    let keep = (after.saturating_sub(self.floor) as usize).min(self.entries.len());
                    self.drop(keep..);
                    self.floor = self.floor.min(*after);
                    self.admitted = self.admitted.min(*after);
                }
                LogOp::Append(entries) => self.extend(entries.iter()),
                LogOp::Prune { to } => {
                    let drop =
                        (to.index.saturating_sub(self.floor) as usize).min(self.entries.len());
                    self.drop(..drop);
                    self.floor = self.floor.max(to.index);
                    self.first = *to;
                }
                LogOp::Reset { to } => {
                    self.entries.clear();
                    self.first = *to;
                    self.floor = to.index;
                    self.admitted = to.index;
                    self.kept = 0;
                    self.total = 0;
                }
            }
        }
    }

    pub(crate) fn release(&mut self, admitted: u64, durable: u64) {
        let end = (admitted.saturating_sub(self.floor) as usize).min(self.entries.len());
        let start = (self.admitted.saturating_sub(self.floor) as usize).min(end);
        self.kept += self
            .entries
            .range(start..end)
            .map(|entry| entry.size)
            .sum::<u64>();
        self.admitted = self.admitted.max(admitted);

        while let Some(front) = self.entries.front()
            && (self.kept > self.window
                || self.total > self.window.saturating_add(self.budget) && front.index <= durable)
        {
            self.floor = front.index;
            self.drop(..1);
        }
    }

    fn drop(&mut self, range: impl std::ops::RangeBounds<usize>) {
        let admitted = self.admitted;

        for entry in self.entries.drain(range) {
            self.total -= entry.size;

            if entry.index <= admitted {
                self.kept -= entry.size;
            }
        }
    }

    pub(crate) fn entries(&self, from: u64, to: u64, max_size: u64) -> Read<Vec<Entry<T, R>>> {
        let mut size = 0;
        self.accepted(from, to, |entry| {
            size += entry.size;
            size <= max_size
        })
        .map(|accepted| accepted.iter().map(|entry| entry.entry()).collect())
    }

    pub(crate) fn range(&self, from: u64, to: u64, max_size: u64) -> Read<Vec<Admitted<T, R>>> {
        let mut size = 0;
        self.accepted(from, to, |entry| {
            size += entry.size;
            size <= max_size
        })
        .map(|accepted| {
            accepted
                .iter()
                .map(|entry| {
                    (
                        entry.index,
                        entry.size,
                        entry.payload.clone(),
                        entry.abandons.clone(),
                    )
                })
                .collect()
        })
    }

    fn accepted(
        &self,
        from: u64,
        to: u64,
        mut fits: impl FnMut(&Accepted<T, R>) -> bool,
    ) -> Read<Vec<&Accepted<T, R>>> {
        if from > to {
            return Read::Memory(vec![]);
        }

        if from <= self.first.index {
            return Read::Compacted;
        }

        if from <= self.floor {
            return Read::Store {
                to: to.min(self.floor),
            };
        }

        let skip = (from - self.floor - 1) as usize;
        let mut entries = vec![];

        for entry in self.entries.iter().skip(skip) {
            if entry.index > to || (!fits(entry) && !entries.is_empty()) {
                break;
            }

            entries.push(entry);
        }

        if entries.first().is_some_and(|entry| entry.index != from) {
            return Read::Compacted;
        }

        Read::Memory(entries)
    }

    fn extend<'a>(&mut self, entries: impl Iterator<Item = &'a Entry<T, R>>)
    where
        T: 'a,
        R: 'a,
    {
        for entry in entries {
            let size = entry.serialized_size();
            self.total += size;
            self.entries.push_back(Accepted {
                index: entry.index,
                term: entry.term,
                size,
                payload: entry.payload.clone().map(Arc::new),
                abandons: entry.abandons.clone(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::log_store::tests::entries;

    fn ids(read: Read<Vec<Entry<u64, u64>>>) -> Vec<u64> {
        read.memory()
            .unwrap()
            .iter()
            .map(|entry| entry.index)
            .collect()
    }

    fn id(index: u64, term: u64) -> LogId {
        LogId { index, term }
    }

    fn accepted_log() -> AcceptedLog<u64, u64> {
        let mut log = AcceptedLog::new(LogId::default(), 0, u64::MAX, u64::MAX);
        log.apply(&[LogOp::Append(entries(1, 5, 1))]);
        log
    }

    fn size() -> u64 {
        entries(1, 1, 1)[0].serialized_size()
    }

    mod accepted_log {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_read_the_held_entries_from_the_store() {
                // WHEN
                let log = AcceptedLog::<u64, u64>::new(id(2, 1), 7, u64::MAX, u64::MAX);

                // THEN
                assert_eq!(log.entries(3, 9, u64::MAX), Read::Store { to: 7 });
                assert_eq!(log.entries(2, 9, u64::MAX), Read::Compacted);
                assert_eq!(ids(log.entries(8, 9, u64::MAX)), Vec::<u64>::new());
            }
        }

        mod entries {
            use super::*;

            #[test]
            fn entries_should_return_the_range() {
                // GIVEN
                let log = accepted_log();

                // WHEN
                let range = log.entries(2, 4, u64::MAX);

                // THEN
                assert_eq!(ids(range), vec![2, 3, 4]);
            }

            #[test]
            fn entries_out_of_step_with_their_positions_should_be_compacted() {
                // GIVEN
                let mut log = AcceptedLog::new(LogId::default(), 0, u64::MAX, u64::MAX);
                log.apply(&[LogOp::Append(entries(2, 4, 1))]);

                // WHEN
                let shifted = log.entries(1, 3, u64::MAX);

                // THEN
                assert_eq!(shifted, Read::Compacted);
            }

            #[test]
            fn entries_should_stop_at_the_size_but_return_one() {
                // GIVEN
                let log = accepted_log();

                // WHEN
                let two = log.entries(1, 5, size() * 2);
                let at_least_one = log.entries(1, 5, 1);

                // THEN
                assert_eq!(ids(two), vec![1, 2]);
                assert_eq!(ids(at_least_one), vec![1]);
            }

            #[test]
            fn entries_of_a_pruned_index_should_be_compacted() {
                // GIVEN
                let mut log = accepted_log();
                log.apply(&[LogOp::Prune { to: id(2, 1) }]);

                // WHEN
                let pruned = log.entries(2, 4, u64::MAX);
                let empty = log.entries(2, 1, u64::MAX);

                // THEN
                assert_eq!(pruned, Read::Compacted);
                assert_eq!(ids(empty), Vec::<u64>::new());
                assert_eq!(ids(log.entries(3, 9, u64::MAX)), vec![3, 4, 5]);
            }
        }

        mod range {
            use super::*;

            #[test]
            fn range_should_share_the_payloads() {
                // GIVEN
                let mut log = AcceptedLog::<u64, u64>::new(LogId::default(), 0, u64::MAX, u64::MAX);
                log.apply(&[LogOp::Append(vec![
                    Entry {
                        index: 1,
                        term: 1,
                        payload: Payload::Noop,
                        abandons: vec![],
                    },
                    Entry {
                        index: 2,
                        term: 1,
                        payload: Payload::Data(7_u64),
                        abandons: vec![],
                    },
                ])]);

                // WHEN
                let first = log.range(1, 2, u64::MAX);
                let second = log.range(2, 2, u64::MAX);

                // THEN
                let (first, second) = (first.memory().unwrap(), second.memory().unwrap());
                let data: Vec<_> = first.iter().map(|(i, _, d, _)| (*i, d.clone())).collect();
                assert_eq!(
                    data,
                    vec![(1, Payload::Noop), (2, Payload::Data(Arc::new(7)))]
                );
                let (Payload::Data(first), Payload::Data(second)) = (&first[1].2, &second[0].2)
                else {
                    panic!("data expected");
                };
                assert!(Arc::ptr_eq(first, second));
            }

            #[test]
            fn range_should_stop_at_the_size_but_return_one() {
                // GIVEN
                let log = accepted_log();

                // WHEN
                let two = log.range(1, 5, size() * 2).memory().unwrap();
                let at_least_one = log.range(1, 5, 1).memory().unwrap();

                // THEN
                assert_eq!(
                    two.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>(),
                    vec![(1, size()), (2, size())]
                );
                assert_eq!(at_least_one.len(), 1);
            }

            #[test]
            fn range_below_the_floor_should_read_the_store() {
                // GIVEN
                let log = AcceptedLog::<u64, u64>::new(LogId::default(), 4, u64::MAX, u64::MAX);

                // WHEN
                let range = log.range(2, 9, u64::MAX);

                // THEN
                assert_eq!(range, Read::Store { to: 4 });
            }

            #[test]
            fn range_should_carry_the_abandons_of_an_entry() {
                // GIVEN
                let mut log = AcceptedLog::<u64, u64>::new(LogId::default(), 0, u64::MAX, u64::MAX);
                let abandon = Abandon {
                    index: 1,
                    origin: 0,
                    resources: vec![7],
                    snapshot: false,
                };
                log.apply(&[LogOp::Append(vec![Entry {
                    index: 1,
                    term: 1,
                    payload: Payload::Noop,
                    abandons: vec![abandon.clone()],
                }])]);

                // WHEN
                let range = log.range(1, 1, u64::MAX).memory().unwrap();
                let entries = log.entries(1, 1, u64::MAX).memory().unwrap();

                // THEN
                assert_eq!(range[0].3, vec![abandon.clone()]);
                assert_eq!(entries[0].abandons, vec![abandon]);
            }
        }

        mod release {
            use super::*;

            #[test]
            fn release_should_keep_only_the_window_of_admitted_entries() {
                // GIVEN
                let mut log = AcceptedLog::new(LogId::default(), 0, size() * 2, u64::MAX);
                log.apply(&[LogOp::Append(entries(1, 5, 1))]);

                // WHEN
                log.release(2, 0);
                let kept = ids(log.entries(1, 5, u64::MAX));
                log.release(4, 0);

                // THEN
                assert_eq!(kept, vec![1, 2, 3, 4, 5]);
                assert_eq!(log.entries(1, 5, u64::MAX), Read::Store { to: 2 });
                assert_eq!(ids(log.entries(3, 5, u64::MAX)), vec![3, 4, 5]);
            }

            #[test]
            fn release_past_the_held_entries_should_drop_them_all() {
                // GIVEN
                let mut log = AcceptedLog::new(LogId::default(), 0, 0, u64::MAX);
                log.apply(&[LogOp::Append(entries(1, 3, 1))]);
                log.release(2, 0);

                // WHEN
                log.release(9, 0);
                log.apply(&[LogOp::Append(entries(4, 4, 1))]);

                // THEN
                assert_eq!(log.entries(1, 4, u64::MAX), Read::Store { to: 3 });
                assert_eq!(ids(log.entries(4, 4, u64::MAX)), vec![4]);
            }

            #[test]
            fn release_past_the_budget_should_drop_the_durable_entries_not_admitted() {
                // GIVEN
                let mut log = AcceptedLog::new(LogId::default(), 0, 0, size() * 2);
                log.apply(&[LogOp::Append(entries(1, 5, 1))]);

                // WHEN
                log.release(0, 1);
                let durable = log.entries(1, 5, u64::MAX);
                log.release(0, 5);

                // THEN
                assert_eq!(durable, Read::Store { to: 1 });
                assert_eq!(log.entries(1, 5, u64::MAX), Read::Store { to: 3 });
                assert_eq!(ids(log.entries(4, 5, u64::MAX)), vec![4, 5]);
            }

            #[test]
            fn release_of_entries_dropped_past_the_budget_should_keep_no_window() {
                // GIVEN
                let mut log = AcceptedLog::new(LogId::default(), 0, size(), 0);
                log.apply(&[LogOp::Append(entries(1, 3, 1))]);
                log.release(0, 2);

                // WHEN
                log.release(3, 3);

                // THEN
                assert_eq!(log.entries(1, 3, u64::MAX), Read::Store { to: 2 });
                assert_eq!(ids(log.entries(3, 3, u64::MAX)), vec![3]);
            }
        }

        mod apply {
            use super::*;

            #[test]
            fn apply_should_mirror_the_log_ops() {
                // GIVEN
                let mut log = accepted_log();

                // WHEN
                log.apply(&[
                    LogOp::Hard(crate::cluster::log_store::HardState::default()),
                    LogOp::Truncate { after: 3 },
                    LogOp::Append(vec![Entry {
                        index: 4,
                        term: 2,
                        payload: Payload::Noop,
                        abandons: vec![],
                    }]),
                    LogOp::Prune { to: id(1, 1) },
                ]);

                // THEN
                assert_eq!(log.first(), id(1, 1));
                let all = log.entries(2, 9, u64::MAX).memory().unwrap();
                assert_eq!(
                    all.iter().map(|e| e.index).collect::<Vec<_>>(),
                    vec![2, 3, 4]
                );
                assert_eq!(all[2].term, 2);
            }

            #[test]
            fn apply_truncate_of_admitted_entries_should_release_their_window() {
                // GIVEN
                let mut log = AcceptedLog::new(LogId::default(), 0, size() * 2, u64::MAX);
                log.apply(&[LogOp::Append(entries(1, 5, 1))]);
                log.release(2, 0);

                // WHEN
                log.apply(&[LogOp::Truncate { after: 1 }]);
                log.apply(&[LogOp::Append(entries(2, 4, 2))]);
                log.release(4, 0);

                // THEN
                assert_eq!(log.entries(1, 4, u64::MAX), Read::Store { to: 2 });
                assert_eq!(ids(log.entries(3, 4, u64::MAX)), vec![3, 4]);
            }

            #[test]
            fn apply_truncate_below_the_floor_should_lower_it() {
                // GIVEN
                let mut log = AcceptedLog::<u64, u64>::new(LogId::default(), 5, u64::MAX, u64::MAX);

                // WHEN
                log.apply(&[LogOp::Truncate { after: 3 }]);
                log.apply(&[LogOp::Append(entries(4, 4, 2))]);

                // THEN
                assert_eq!(ids(log.entries(4, 4, u64::MAX)), vec![4]);
                assert_eq!(log.entries(3, 4, u64::MAX), Read::Store { to: 3 });
            }

            #[test]
            fn apply_prune_should_release_the_pruned_window() {
                // GIVEN
                let mut log = AcceptedLog::new(LogId::default(), 0, size() * 2, u64::MAX);
                log.apply(&[LogOp::Append(entries(1, 5, 1))]);
                log.release(2, 0);

                // WHEN
                log.apply(&[LogOp::Prune { to: id(2, 1) }]);
                log.release(4, 0);

                // THEN
                assert_eq!(ids(log.entries(3, 5, u64::MAX)), vec![3, 4, 5]);
            }

            #[test]
            fn apply_reset_should_drop_every_entry() {
                // GIVEN
                let mut log = accepted_log();
                let to = id(9, 3);

                // WHEN
                log.apply(&[LogOp::Reset { to }]);

                // THEN
                assert_eq!(log.first(), to);
                assert_eq!(log.range(10, 12, u64::MAX), Read::Memory(vec![]));
                assert_eq!(log.range(9, 12, u64::MAX), Read::Compacted);
            }
        }
    }

    mod read {
        use super::*;

        mod memory {
            use super::*;

            #[test]
            fn memory_should_hold_only_a_read_from_memory() {
                // GIVEN
                let reads = [Read::Memory(1), Read::Store { to: 2 }, Read::Compacted];

                // WHEN
                let result = reads.map(Read::memory);

                // THEN
                assert_eq!(result, [Some(1), None, None]);
            }
        }
    }
}
