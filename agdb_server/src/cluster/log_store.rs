//! The durable log of a node and the contract of its storage.
//!
//! A log holds the entries after a boundary, the last pruned entry or the last entry of an
//! installed snapshot, and the term and vote of the node. The entry data and the resources of the
//! state machine are host types serialized with agdb.
//!
//! A log store must guarantee:
//! - A write applies its operations in order and atomically: all of them or none. Truncating a
//!   conflicting tail and appending the entries that replace it come in one write, so a crash never
//!   leaves a mix of the old and the new entries.
//! - The term and vote are durable once the write returns, before the node acts on them.
//! - The boundary (index and term of the last removed entry) is persisted with the prune, so a
//!   restarted node knows where its log starts.
//! - A write that does not fit the log, e.g. with a gap, fails as invalid and writes nothing;
//!   reading pruned entries fails as compacted.
//! - Only the writer writes, reads may run beside it.
//!
//! `apply_ops` checks a write against the current state and gives the state after it, for every
//! implementation. `sized_ids` reads the ids and sizes of the held entries without their payloads,
//! so a node learns its log without holding it in memory. The tests hold the cases every store must
//! pass.

use crate::cluster::message::Entry;
use crate::cluster::message::LogId;
use crate::cluster::message::SizedId;
use agdb::AgdbSerialize;
use std::fmt::Debug;

pub trait Data: Clone + Debug + Send + Sync + AgdbSerialize + 'static {}

impl<T: Clone + Debug + Send + Sync + AgdbSerialize + 'static> Data for T {}

pub trait Key: Data + Ord {}

impl<T: Data + Ord> Key for T {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HardState {
    pub term: u64,
    pub voted_for: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogState {
    pub hard: HardState,
    pub first: LogId,
    pub last: LogId,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LogOp<T, R> {
    Hard(HardState),
    Truncate { after: u64 },
    Append(Vec<Entry<T, R>>),
    Prune { to: LogId },
    Reset { to: LogId },
}

#[derive(Clone, Debug, PartialEq)]
pub enum StoreError {
    Compacted,
    Invalid(String),
    Storage(String),
}

impl From<agdb::DbError> for StoreError {
    fn from(error: agdb::DbError) -> Self {
        Self::Storage(error.into_details().description)
    }
}

pub trait LogStore<T: Data, R: Data>: Clone + Send + Sync + 'static {
    fn state(&self) -> Result<LogState, StoreError>;

    fn entries(&self, from: u64, to: u64, max_size: u64) -> Result<Vec<Entry<T, R>>, StoreError>;

    fn ids(&self, from: u64, to: u64) -> Result<Vec<SizedId>, StoreError>;

    fn write(&self, ops: &[LogOp<T, R>]) -> Result<(), StoreError>;
}

pub(crate) fn apply_ops<T, R>(
    mut state: LogState,
    ops: &[LogOp<T, R>],
    term_at: impl Fn(u64) -> Result<u64, StoreError>,
) -> Result<LogState, StoreError> {
    let invalid = |message: String| Err(StoreError::Invalid(message));
    let mut appended: Vec<LogId> = vec![];

    for op in ops {
        match op {
            LogOp::Hard(hard) => state.hard = *hard,
            LogOp::Truncate { after } => {
                if *after < state.first.index {
                    return invalid(format!(
                        "truncate after {after} is before the first entry {}",
                        state.first.index
                    ));
                }

                if *after < state.last.index {
                    appended.retain(|id| id.index <= *after);
                    let term = if *after == state.first.index {
                        state.first.term
                    } else if let Some(id) = appended.last() {
                        id.term
                    } else {
                        term_at(*after)?
                    };
                    state.last = LogId {
                        index: *after,
                        term,
                    };
                }
            }
            LogOp::Append(entries) => {
                for entry in entries {
                    if entry.index != state.last.index + 1 {
                        return invalid(format!(
                            "append of {} after the last entry {}",
                            entry.index, state.last.index
                        ));
                    }

                    if entry.term < state.last.term {
                        return invalid(format!(
                            "append of term {} after term {}",
                            entry.term, state.last.term
                        ));
                    }

                    state.last = entry.id();
                    appended.push(entry.id());
                }
            }
            LogOp::Prune { to } => {
                if to.index > state.last.index {
                    return invalid(format!(
                        "prune to {} after the last entry {}",
                        to.index, state.last.index
                    ));
                }

                if to.index > state.first.index {
                    let term = if to.index == state.last.index {
                        state.last.term
                    } else if let Some(id) = appended.iter().find(|id| id.index == to.index) {
                        id.term
                    } else {
                        term_at(to.index)?
                    };

                    if term != to.term {
                        return invalid(format!(
                            "prune to {}/{} of an entry of term {term}",
                            to.index, to.term
                        ));
                    }

                    state.first = *to;
                }
            }
            LogOp::Reset { to } => {
                appended.clear();
                state.first = *to;
                state.last = *to;
            }
        }
    }

    Ok(state)
}

pub(crate) fn sized_ids<T: Data, R: Data>(
    store: &impl LogStore<T, R>,
    state: &LogState,
) -> Result<Vec<SizedId>, StoreError> {
    let from = state.first.index + 1;
    let ids = store.ids(from, state.last.index)?;
    let held = ids
        .iter()
        .zip(from..)
        .take_while(|(id, index)| id.id.index == *index)
        .count() as u64;

    if from + held <= state.last.index {
        return Err(StoreError::Invalid(format!(
            "the entry {} is missing",
            from + held
        )));
    }

    Ok(ids)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cluster::message::Payload;

    pub(crate) fn entry(index: u64, term: u64) -> Entry<u64, u64> {
        Entry {
            index,
            term,
            payload: Payload::Data(index * 10),
            abandons: vec![],
        }
    }

    pub(crate) fn entries(from: u64, to: u64, term: u64) -> Vec<Entry<u64, u64>> {
        (from..=to).map(|i| entry(i, term)).collect()
    }

    fn id(index: u64, term: u64) -> LogId {
        LogId { index, term }
    }

    pub(crate) mod log_store {
        use super::*;

        pub(crate) mod state {
            use super::*;

            pub(crate) fn state_of_an_empty_log_should_be_default(store: impl LogStore<u64, u64>) {
                // WHEN
                let state = store.state();

                // THEN
                assert_eq!(state, Ok(LogState::default()));
            }
        }

        pub(crate) mod entries {
            use super::*;

            pub(crate) fn entries_should_return_the_range(store: impl LogStore<u64, u64>) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 5, 1))]).unwrap();

                // WHEN
                let result = store.entries(2, 4, u64::MAX);

                // THEN
                assert_eq!(result, Ok(entries(2, 4, 1)));
            }

            pub(crate) fn entries_should_stop_at_the_last_entry(store: impl LogStore<u64, u64>) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 3, 1))]).unwrap();

                // WHEN
                let result = store.entries(2, 10, u64::MAX);

                // THEN
                assert_eq!(result, Ok(entries(2, 3, 1)));
            }

            pub(crate) fn entries_should_fit_the_max_size_but_return_at_least_one(
                store: impl LogStore<u64, u64>,
            ) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 5, 1))]).unwrap();
                let size = entry(1, 1).serialized_size();

                // WHEN
                let one = store.entries(1, 5, 1);
                let two = store.entries(1, 5, size * 2 + 1);

                // THEN
                assert_eq!(one, Ok(entries(1, 1, 1)));
                assert_eq!(two, Ok(entries(1, 2, 1)));
            }

            pub(crate) fn entries_after_the_last_should_be_empty(store: impl LogStore<u64, u64>) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 3, 1))]).unwrap();

                // WHEN
                let result = store.entries(4, 10, u64::MAX);

                // THEN
                assert_eq!(result, Ok(vec![]));
            }

            pub(crate) fn entries_of_an_empty_range_should_be_empty(
                store: impl LogStore<u64, u64>,
            ) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 3, 1))]).unwrap();

                // WHEN
                let result = store.entries(3, 2, u64::MAX);

                // THEN
                assert_eq!(result, Ok(vec![]));
            }

            pub(crate) fn entries_pruned_should_be_compacted(store: impl LogStore<u64, u64>) {
                // GIVEN
                store
                    .write(&[
                        LogOp::Append(entries(1, 5, 1)),
                        LogOp::Prune { to: id(3, 1) },
                    ])
                    .unwrap();

                // WHEN
                let result = store.entries(3, 5, u64::MAX);

                // THEN
                assert_eq!(result, Err(StoreError::Compacted));
                assert_eq!(store.entries(4, 5, u64::MAX), Ok(entries(4, 5, 1)));
            }
        }

        pub(crate) mod ids {
            use super::*;

            fn sized(from: u64, to: u64) -> Vec<SizedId> {
                entries(from, to, 1).iter().map(Entry::sized_id).collect()
            }

            pub(crate) fn ids_should_return_the_sized_ids_of_the_range(
                store: impl LogStore<u64, u64>,
            ) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 5, 1))]).unwrap();

                // WHEN
                let result = store.ids(2, 4);

                // THEN
                assert_eq!(result, Ok(sized(2, 4)));
            }

            pub(crate) fn ids_should_stop_at_the_last_entry(store: impl LogStore<u64, u64>) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 3, 1))]).unwrap();

                // WHEN
                let result = store.ids(2, 10);

                // THEN
                assert_eq!(result, Ok(sized(2, 3)));
            }

            pub(crate) fn ids_of_an_empty_range_should_be_empty(store: impl LogStore<u64, u64>) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 3, 1))]).unwrap();

                // WHEN
                let result = store.ids(3, 2);

                // THEN
                assert_eq!(result, Ok(vec![]));
            }

            pub(crate) fn ids_pruned_should_be_compacted(store: impl LogStore<u64, u64>) {
                // GIVEN
                store
                    .write(&[
                        LogOp::Append(entries(1, 5, 1)),
                        LogOp::Prune { to: id(3, 1) },
                    ])
                    .unwrap();

                // WHEN
                let result = store.ids(3, 5);

                // THEN
                assert_eq!(result, Err(StoreError::Compacted));
                assert_eq!(store.ids(4, 5), Ok(sized(4, 5)));
            }
        }

        pub(crate) mod write {
            use super::*;

            pub(crate) fn write_should_store_the_hard_state(store: impl LogStore<u64, u64>) {
                // GIVEN
                let hard = HardState {
                    term: 3,
                    voted_for: Some(2),
                };

                // WHEN
                store.write(&[LogOp::Hard(hard)]).unwrap();

                // THEN
                assert_eq!(store.state().unwrap().hard, hard);
                store
                    .write(&[LogOp::Hard(HardState {
                        term: 4,
                        voted_for: None,
                    })])
                    .unwrap();
                assert_eq!(
                    store.state().unwrap().hard,
                    HardState {
                        term: 4,
                        voted_for: None
                    }
                );
            }

            pub(crate) fn write_should_append_after_the_last_entry(store: impl LogStore<u64, u64>) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 2, 1))]).unwrap();

                // WHEN
                store.write(&[LogOp::Append(entries(3, 4, 2))]).unwrap();

                // THEN
                assert_eq!(store.state().unwrap().last, id(4, 2));
                assert_eq!(
                    store.entries(1, 4, u64::MAX),
                    Ok([entries(1, 2, 1), entries(3, 4, 2)].concat())
                );
            }

            pub(crate) fn write_should_truncate_and_append_in_one_write(
                store: impl LogStore<u64, u64>,
            ) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 5, 1))]).unwrap();

                // WHEN
                store
                    .write(&[
                        LogOp::Truncate { after: 2 },
                        LogOp::Append(entries(3, 3, 2)),
                    ])
                    .unwrap();

                // THEN
                assert_eq!(store.state().unwrap().last, id(3, 2));
                assert_eq!(
                    store.entries(1, 5, u64::MAX),
                    Ok([entries(1, 2, 1), entries(3, 3, 2)].concat())
                );
            }

            pub(crate) fn write_truncate_after_the_last_should_keep_the_log(
                store: impl LogStore<u64, u64>,
            ) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 2, 1))]).unwrap();

                // WHEN
                store.write(&[LogOp::Truncate { after: 5 }]).unwrap();

                // THEN
                assert_eq!(store.state().unwrap().last, id(2, 1));
                assert_eq!(store.entries(1, 2, u64::MAX), Ok(entries(1, 2, 1)));
            }

            pub(crate) fn write_of_an_empty_append_should_keep_the_log(
                store: impl LogStore<u64, u64>,
            ) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 2, 1))]).unwrap();

                // WHEN
                store.write(&[LogOp::Append(vec![])]).unwrap();

                // THEN
                assert_eq!(store.state().unwrap().last, id(2, 1));
                assert_eq!(store.entries(1, 2, u64::MAX), Ok(entries(1, 2, 1)));
            }

            pub(crate) fn write_should_prune_up_to_the_boundary(store: impl LogStore<u64, u64>) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 5, 1))]).unwrap();

                // WHEN
                store.write(&[LogOp::Prune { to: id(3, 1) }]).unwrap();

                // THEN
                let state = store.state().unwrap();
                assert_eq!((state.first, state.last), (id(3, 1), id(5, 1)));
                assert_eq!(store.entries(4, 5, u64::MAX), Ok(entries(4, 5, 1)));
                assert_eq!(store.entries(3, 5, u64::MAX), Err(StoreError::Compacted));
            }

            pub(crate) fn write_prune_of_everything_should_keep_the_last_as_first(
                store: impl LogStore<u64, u64>,
            ) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 3, 2))]).unwrap();

                // WHEN
                store.write(&[LogOp::Prune { to: id(3, 2) }]).unwrap();

                // THEN
                let state = store.state().unwrap();
                assert_eq!((state.first, state.last), (id(3, 2), id(3, 2)));
                store.write(&[LogOp::Append(entries(4, 4, 2))]).unwrap();
                assert_eq!(store.entries(4, 4, u64::MAX), Ok(entries(4, 4, 2)));
            }

            pub(crate) fn write_should_reset_to_a_snapshot(store: impl LogStore<u64, u64>) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 3, 1))]).unwrap();

                // WHEN
                store.write(&[LogOp::Reset { to: id(10, 4) }]).unwrap();

                // THEN
                let state = store.state().unwrap();
                assert_eq!((state.first, state.last), (id(10, 4), id(10, 4)));
                assert_eq!(store.entries(5, 9, u64::MAX), Err(StoreError::Compacted));
                store.write(&[LogOp::Append(entries(11, 11, 4))]).unwrap();
                assert_eq!(store.entries(11, 11, u64::MAX), Ok(entries(11, 11, 4)));
            }

            pub(crate) fn write_invalid_op_should_write_nothing(store: impl LogStore<u64, u64>) {
                // GIVEN
                store.write(&[LogOp::Append(entries(1, 3, 2))]).unwrap();
                let before = store.state().unwrap();
                let invalid: Vec<Vec<LogOp<u64, u64>>> = vec![
                    vec![
                        LogOp::Hard(HardState {
                            term: 9,
                            voted_for: None,
                        }),
                        LogOp::Append(entries(5, 5, 2)),
                    ],
                    vec![
                        LogOp::Append(entries(4, 4, 2)),
                        LogOp::Append(entries(5, 5, 1)),
                    ],
                    vec![LogOp::Truncate { after: 1 }, LogOp::Prune { to: id(2, 2) }],
                    vec![LogOp::Prune { to: id(2, 1) }],
                    vec![LogOp::Prune { to: id(9, 2) }],
                    vec![LogOp::Prune { to: id(2, 2) }, LogOp::Truncate { after: 1 }],
                ];

                for ops in invalid {
                    // WHEN
                    let result = store.write(&ops);

                    // THEN
                    assert!(matches!(result, Err(StoreError::Invalid(_))), "{ops:?}");
                    assert_eq!(store.state(), Ok(before));
                    assert_eq!(store.entries(1, 3, u64::MAX), Ok(entries(1, 3, 2)));
                }
            }
        }
    }

    mod apply_ops {
        use super::*;

        // WHY: one lookup type gives one instantiation of apply_ops, fully covered here.
        type Lookup = fn(u64) -> Result<u64, StoreError>;

        fn stored(_: u64) -> Result<u64, StoreError> {
            Ok(9)
        }

        fn broken(_: u64) -> Result<u64, StoreError> {
            Err(StoreError::Storage("broken".to_string()))
        }

        fn held(first: LogId, last: LogId) -> LogState {
            LogState {
                hard: HardState::default(),
                first,
                last,
            }
        }

        fn apply(
            state: LogState,
            ops: &[LogOp<u64, u64>],
            term_at: Lookup,
        ) -> Result<LogState, StoreError> {
            apply_ops(state, ops, term_at)
        }

        #[test]
        fn apply_ops_of_valid_ops_should_return_the_state_after_them() {
            // GIVEN
            let hard = HardState {
                term: 3,
                voted_for: Some(1),
            };
            let ops = [
                LogOp::Hard(hard),
                LogOp::Truncate { after: 7 },
                LogOp::Prune { to: id(1, 1) },
                LogOp::Append(entries(6, 6, 2)),
                LogOp::Prune { to: id(6, 2) },
                LogOp::Reset { to: id(9, 3) },
            ];

            // WHEN
            let result = apply(held(id(1, 1), id(5, 2)), &ops, stored);

            // THEN
            assert_eq!(
                result,
                Ok(LogState {
                    hard,
                    first: id(9, 3),
                    last: id(9, 3),
                })
            );
        }

        #[test]
        fn apply_ops_of_invalid_ops_should_fail() {
            // GIVEN
            let invalid: Vec<Vec<LogOp<u64, u64>>> = vec![
                vec![LogOp::Truncate { after: 0 }],
                vec![LogOp::Append(entries(7, 7, 2))],
                vec![LogOp::Append(entries(6, 6, 1))],
                vec![LogOp::Prune { to: id(9, 2) }],
                vec![LogOp::Prune { to: id(3, 2) }],
            ];

            for ops in invalid {
                // WHEN
                let result = apply(held(id(1, 1), id(5, 2)), &ops, stored);

                // THEN
                assert!(matches!(result, Err(StoreError::Invalid(_))), "{ops:?}");
            }
        }

        #[test]
        fn apply_ops_truncate_of_stored_entries_should_look_up_their_term() {
            // GIVEN
            let state = held(id(0, 0), id(5, 2));

            // WHEN
            let result = apply(state, &[LogOp::Truncate { after: 3 }], stored);

            // THEN
            assert_eq!(result.unwrap().last, id(3, 9));
        }

        #[test]
        fn apply_ops_truncate_of_appended_entries_should_use_their_term() {
            // GIVEN
            let state = LogState::default();

            // WHEN
            let result = apply(
                state,
                &[
                    LogOp::Append(entries(1, 2, 1)),
                    LogOp::Append(entries(3, 4, 2)),
                    LogOp::Truncate { after: 3 },
                ],
                stored,
            );

            // THEN
            assert_eq!(result.unwrap().last, id(3, 2));
        }

        #[test]
        fn apply_ops_truncate_to_the_first_should_use_its_term() {
            // GIVEN
            let state = held(id(3, 2), id(5, 2));

            // WHEN
            let result = apply(state, &[LogOp::Truncate { after: 3 }], stored);

            // THEN
            assert_eq!(result.unwrap().last, id(3, 2));
        }

        #[test]
        fn apply_ops_prune_of_appended_entry_should_use_its_term() {
            // GIVEN
            let state = LogState::default();

            // WHEN
            let result = apply(
                state,
                &[
                    LogOp::Append(entries(1, 2, 1)),
                    LogOp::Append(entries(3, 4, 2)),
                    LogOp::Prune { to: id(2, 1) },
                ],
                stored,
            );

            // THEN
            assert_eq!(result.unwrap().first, id(2, 1));
        }

        #[test]
        fn apply_ops_failing_term_lookup_should_fail() {
            // GIVEN
            let state = held(id(0, 0), id(5, 2));

            // WHEN
            let result = apply(state, &[LogOp::Truncate { after: 3 }], broken);

            // THEN
            assert_eq!(result, Err(StoreError::Storage("broken".to_string())));
        }

        #[test]
        fn apply_ops_failing_term_lookup_of_a_prune_should_fail() {
            // GIVEN
            let state = held(id(0, 0), id(5, 2));

            // WHEN
            let result = apply(state, &[LogOp::Prune { to: id(3, 2) }], broken);

            // THEN
            assert_eq!(result, Err(StoreError::Storage("broken".to_string())));
        }
    }

    mod sized_ids {
        use super::*;
        use crate::cluster::testing::TestLog;

        fn data(index: u64, len: usize) -> Entry<Vec<u8>, u64> {
            Entry {
                index,
                term: 1,
                payload: Payload::Data(vec![0_u8; len]),
                abandons: vec![],
            }
        }

        fn state(first: u64, last: u64) -> LogState {
            LogState {
                hard: HardState::default(),
                first: id(first, 1),
                last: id(last, 1),
            }
        }

        #[test]
        fn sized_ids_should_read_every_held_entry() {
            // GIVEN
            let store = TestLog::new();
            let (large, small) = (data(1, 1024), data(2, 1));
            let expected = vec![large.sized_id(), small.sized_id()];
            store.write(&[LogOp::Append(vec![large, small])]).unwrap();

            // WHEN
            let ids = sized_ids(&store, &store.state().unwrap()).unwrap();

            // THEN
            assert_eq!(ids, expected);
        }

        #[test]
        fn sized_ids_of_a_missing_entry_should_fail() {
            // GIVEN
            let store = TestLog::new();
            store
                .write(&[LogOp::Append((1..=3).map(|i| data(i, 1)).collect())])
                .unwrap();

            // WHEN
            let result = sized_ids(&store, &state(0, 5));

            // THEN
            assert_eq!(
                result,
                Err(StoreError::Invalid("the entry 4 is missing".to_string()))
            );
        }

        #[test]
        fn sized_ids_of_a_pruned_entry_should_fail() {
            // GIVEN
            let store = TestLog::new();
            store
                .write(&[
                    LogOp::Append((1..=3).map(|i| data(i, 1)).collect()),
                    LogOp::Prune { to: id(2, 1) },
                ])
                .unwrap();

            // WHEN
            let result = sized_ids(&store, &state(0, 3));

            // THEN
            assert_eq!(result, Err(StoreError::Compacted));
        }
    }

    mod store_error {
        use super::*;

        mod from {
            use super::*;

            #[test]
            fn from_should_keep_the_description() {
                // GIVEN
                let error = agdb::DbError::from(std::io::Error::other("broken"));
                let description = error.description.clone();

                // WHEN
                let result = StoreError::from(error);

                // THEN
                assert_eq!(result, StoreError::Storage(description));
            }
        }
    }
}
