//! The compact view of the accepted log the raft decides on, without the entries.
//!
//! It holds the boundary (the last pruned entry), the last entry, the term of every held entry as
//! runs of equal terms, and how far the log is durable. That is what the raft needs for log
//! matching, for votes and for the conflict hints that let the leader skip back a whole term at
//! once. It also holds the running total of the serialized sizes of the held entries, so the raft
//! measures the byte budgets of the pending and the retained entries without the entries.
//!
//! The accepted log is ahead of the durable one: an entry handed to the writer counts for matching
//! at once, but is acknowledged only once durable.

use crate::cluster::message::LogId;
use crate::cluster::message::SizedId;
use std::collections::VecDeque;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LogView {
    pub(crate) first: LogId,
    pub(crate) last: LogId,
    runs: Vec<LogId>,
    pub(crate) durable: u64,
    totals: VecDeque<u64>,
    base: u64,
}

impl LogView {
    pub(crate) fn new(first: LogId, ids: &[SizedId]) -> Self {
        let mut view = Self {
            first,
            last: first,
            runs: vec![],
            durable: 0,
            totals: VecDeque::new(),
            base: 0,
        };

        for sized in ids {
            view.push(sized.id, sized.size);
        }

        view.durable = view.last.index;
        view
    }

    pub(crate) fn term_at(&self, index: u64) -> Option<u64> {
        if index == self.first.index {
            return Some(self.first.term);
        }

        if index < self.first.index || index > self.last.index {
            return None;
        }

        let run = self.runs.partition_point(|run| run.index <= index);
        Some(self.runs[run - 1].term)
    }

    pub(crate) fn push(&mut self, id: LogId, size: u64) {
        if self.runs.last().is_none_or(|run| run.term != id.term) {
            self.runs.push(id);
        }

        let total = self.totals.back().copied().unwrap_or(self.base) + size;
        self.totals.push_back(total);
        self.last = id;
    }

    pub(crate) fn bytes(&self, from: u64, to: u64) -> u64 {
        self.total(to).saturating_sub(self.total(from))
    }

    pub(crate) fn boundary(&self, to: u64, budget: u64) -> u64 {
        let threshold = self.total(to).saturating_sub(budget);
        let after = self.totals.partition_point(|total| *total < threshold) as u64;
        self.first.index + after + u64::from(self.base < threshold)
    }

    fn total(&self, index: u64) -> u64 {
        let held = (index.saturating_sub(self.first.index) as usize).min(self.totals.len());

        match held {
            0 => self.base,
            held => self.totals[held - 1],
        }
    }

    pub(crate) fn truncate(&mut self, after: u64) {
        if after >= self.last.index {
            return;
        }

        let term = self.term_at(after).unwrap_or(self.first.term);
        self.runs.retain(|run| run.index <= after);
        self.totals
            .truncate(after.saturating_sub(self.first.index) as usize);
        self.last = LogId { index: after, term };
        self.durable = self.durable.min(after);
    }

    pub(crate) fn prune(&mut self, to: LogId) {
        if to.index <= self.first.index || to.index > self.last.index {
            return;
        }

        let start = to.index + 1;
        let head = self.term_at(start).map(|term| LogId { index: start, term });
        let after = self.runs.partition_point(|run| run.index <= start);
        self.runs = head.into_iter().chain(self.runs.drain(after..)).collect();
        self.base = self.total(to.index);
        self.totals.drain(..(to.index - self.first.index) as usize);
        self.first = to;
    }

    pub(crate) fn reset(&mut self, to: LogId) {
        self.runs.clear();
        self.totals.clear();
        self.first = to;
        self.last = to;
        self.durable = to.index;
    }

    pub(crate) fn first_of_term_at(&self, index: u64) -> u64 {
        let run = self.runs.partition_point(|run| run.index <= index);

        if run == 0 {
            return self.first.index + 1;
        }

        self.runs[run - 1].index
    }

    pub(crate) fn last_of_term(&self, term: u64) -> Option<u64> {
        let run = self.runs.iter().rposition(|run| run.term == term)?;

        Some(
            self.runs
                .get(run + 1)
                .map_or(self.last.index, |next| next.index - 1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(index: u64, term: u64) -> LogId {
        LogId { index, term }
    }

    fn sized(index: u64, term: u64) -> SizedId {
        SizedId {
            id: id(index, term),
            size: index,
        }
    }

    fn view() -> LogView {
        LogView::new(
            id(2, 1),
            &[
                sized(3, 1),
                sized(4, 2),
                sized(5, 2),
                sized(6, 4),
                sized(7, 4),
            ],
        )
    }

    mod log_view {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_make_everything_durable() {
                // WHEN
                let view = view();

                // THEN
                assert_eq!(view.last, id(7, 4));
                assert_eq!(view.durable, 7);
            }
        }

        mod term_at {
            use super::*;

            #[test]
            fn term_at_should_return_the_term_of_held_entries_only() {
                // GIVEN
                let view = view();
                let expected = [
                    (1, None),
                    (2, Some(1)),
                    (3, Some(1)),
                    (4, Some(2)),
                    (5, Some(2)),
                    (6, Some(4)),
                    (7, Some(4)),
                    (8, None),
                ];

                for (index, term) in expected {
                    // WHEN
                    let result = view.term_at(index);

                    // THEN
                    assert_eq!(result, term, "{index}");
                }
            }
        }

        mod push {
            use super::*;

            #[test]
            fn push_should_extend_the_run_of_the_same_term() {
                // GIVEN
                let mut view = view();

                // WHEN
                view.push(id(8, 4), 8);
                view.push(id(9, 5), 9);

                // THEN
                assert_eq!(view.term_at(8), Some(4));
                assert_eq!(view.term_at(9), Some(5));
                assert_eq!(view.first_of_term_at(8), 6);
                assert_eq!(view.bytes(7, 9), 17);
            }
        }

        mod truncate {
            use super::*;

            #[test]
            fn truncate_should_drop_the_tail_and_lower_the_durable() {
                // GIVEN
                let mut view = view();

                // WHEN
                view.truncate(4);

                // THEN
                assert_eq!(view.last, id(4, 2));
                assert_eq!(view.durable, 4);
                assert_eq!(view.term_at(5), None);
                assert_eq!(view.bytes(2, 9), 7);
                view.push(id(5, 3), 1);
                assert_eq!(view.term_at(5), Some(3));
                assert_eq!(view.bytes(2, 9), 8);
            }

            #[test]
            fn truncate_after_the_last_should_do_nothing() {
                // GIVEN
                let mut view = view();

                // WHEN
                view.truncate(9);

                // THEN
                assert_eq!(view, self::view());
            }

            #[test]
            fn truncate_to_the_first_should_keep_its_term() {
                // GIVEN
                let mut view = view();

                // WHEN
                view.truncate(2);

                // THEN
                assert_eq!(view.last, id(2, 1));
                assert_eq!(view.term_at(3), None);
            }
        }

        mod prune {
            use super::*;

            #[test]
            fn prune_should_keep_the_terms_after_the_boundary() {
                // GIVEN
                let mut view = view();

                // WHEN
                view.prune(id(4, 2));

                // THEN
                assert_eq!(view.first, id(4, 2));
                assert_eq!(view.term_at(3), None);
                assert_eq!(view.term_at(4), Some(2));
                assert_eq!(view.term_at(5), Some(2));
                assert_eq!(view.term_at(6), Some(4));
                assert_eq!(view.first_of_term_at(5), 5);
                assert_eq!(view.bytes(0, 9), 18);
                assert_eq!(view.bytes(5, 6), 6);
            }

            #[test]
            fn prune_at_the_end_of_a_run_should_drop_it() {
                // GIVEN
                let mut view = view();

                // WHEN
                view.prune(id(5, 2));

                // THEN
                assert_eq!(view.term_at(6), Some(4));
                assert_eq!(view.first_of_term_at(6), 6);
                assert_eq!(view.last_of_term(2), None);
            }

            #[test]
            fn prune_of_everything_should_leave_no_runs() {
                // GIVEN
                let mut view = view();

                // WHEN
                view.prune(id(7, 4));

                // THEN
                assert_eq!((view.first, view.last), (id(7, 4), id(7, 4)));
                assert_eq!(view.last_of_term(4), None);
                view.push(id(8, 4), 8);
                assert_eq!(view.term_at(8), Some(4));
                assert_eq!(view.bytes(7, 8), 8);
            }

            #[test]
            fn prune_outside_the_log_should_do_nothing() {
                // GIVEN
                let mut view = view();

                // WHEN
                view.prune(id(1, 1));
                view.prune(id(9, 4));

                // THEN
                assert_eq!(view, self::view());
            }
        }

        mod reset {
            use super::*;

            #[test]
            fn reset_should_hold_only_the_boundary() {
                // GIVEN
                let mut view = view();

                // WHEN
                view.reset(id(20, 6));

                // THEN
                assert_eq!(
                    (view.first, view.last, view.durable),
                    (id(20, 6), id(20, 6), 20)
                );
                assert_eq!(view.term_at(7), None);
                assert_eq!(view.term_at(20), Some(6));
                assert_eq!(view.bytes(0, 30), 0);
            }
        }

        mod boundary {
            use super::*;

            #[test]
            fn boundary_should_keep_at_most_the_budget_up_to_the_index() {
                // GIVEN
                let view = view();

                // WHEN
                let result = [(7, 13), (7, 12), (7, 100), (7, 0), (5, 5)]
                    .map(|(to, budget)| view.boundary(to, budget));

                // THEN
                assert_eq!(result, [5, 6, 2, 7, 4]);
            }
        }

        mod bytes {
            use super::*;

            #[test]
            fn bytes_should_sum_the_held_entries_after_from_up_to_to() {
                // GIVEN
                let view = view();

                // WHEN
                let result =
                    [(2, 7), (3, 5), (0, 9), (5, 3), (7, 7)].map(|(f, t)| view.bytes(f, t));

                // THEN
                assert_eq!(result, [25, 9, 25, 0, 0]);
            }
        }

        mod first_of_term_at {
            use super::*;

            #[test]
            fn first_of_term_at_should_return_the_start_of_the_run() {
                // GIVEN
                let view = view();

                // WHEN
                let result = [3, 5, 7].map(|i| view.first_of_term_at(i));

                // THEN
                assert_eq!(result, [3, 4, 6]);
            }

            #[test]
            fn first_of_term_at_of_the_boundary_should_be_after_it() {
                // GIVEN
                let view = view();

                // WHEN
                let result = view.first_of_term_at(2);

                // THEN
                assert_eq!(result, 3);
            }
        }

        mod last_of_term {
            use super::*;

            #[test]
            fn last_of_term_should_return_the_end_of_the_run() {
                // GIVEN
                let view = view();

                // WHEN
                let result = [1, 2, 3, 4].map(|t| view.last_of_term(t));

                // THEN
                assert_eq!(result, [Some(3), Some(5), None, Some(7)]);
            }
        }
    }
}
