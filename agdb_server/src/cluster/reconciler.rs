//! Reconciles the outcomes of the applied entries with the leader's.
//!
//! An entry that failed deterministically on one node and not on another, e.g. on a corrupted
//! file read without an I/O error, left the nodes with different states. Every node records the
//! outcome of its recent entries: done, failed, or unknown when it was skipped by the stamps. The
//! leader sends the failed and unknown indices above the watermark a follower acknowledged with
//! every append. The follower compares them with its own records up to its applied index and the
//! resources written by an entry whose outcome differs are resynced from the leader. An index
//! unknown on either side, or no longer recorded, is not compared.

use crate::cluster::message::Outcomes;
use std::collections::BTreeMap;
use std::ops::Bound;

// WHY: a report lists only failed and unknown indices, a limit keeps an append small however
// many failed.
const MAX_REPORTED: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Done,
    Failed,
    Unknown,
}

struct Record<R> {
    kind: Kind,
    writes: Vec<R>,
}

pub(crate) struct Reconciler<R> {
    records: BTreeMap<u64, Record<R>>,
    floor: u64,
    reconciled: u64,
    acked: BTreeMap<u64, u64>,
    capacity: usize,
}

impl<R: Clone> Reconciler<R> {
    pub(crate) fn new(applied: u64, capacity: usize) -> Self {
        Self {
            records: BTreeMap::new(),
            floor: applied,
            reconciled: applied,
            acked: BTreeMap::new(),
            capacity: capacity.max(1),
        }
    }

    pub(crate) fn reconciled(&self) -> u64 {
        self.reconciled
    }

    pub(crate) fn record(&mut self, index: u64, kind: Kind, writes: Vec<R>) {
        if index <= self.floor {
            return;
        }

        self.records.insert(index, Record { kind, writes });

        // WHY: one record is added at a time, so at most one is evicted.
        if self.records.len() > self.capacity
            && let Some((index, _)) = self.records.pop_first()
        {
            self.floor = index;
        }
    }

    pub(crate) fn acked(&mut self, peer: u64, reconciled: u64) {
        let acked = self.acked.entry(peer).or_default();
        *acked = (*acked).max(reconciled);
    }

    pub(crate) fn report(&self, peer: u64, applied: u64) -> Outcomes {
        let from = self
            .acked
            .get(&peer)
            .copied()
            .unwrap_or_default()
            .max(self.floor)
            .min(applied);
        let mut report = Outcomes {
            from,
            through: applied,
            failed: vec![],
            unknown: vec![],
        };

        for (index, record) in self
            .records
            .range((Bound::Excluded(from), Bound::Included(applied)))
        {
            if record.kind == Kind::Done {
                continue;
            }

            if report.failed.len() + report.unknown.len() == MAX_REPORTED {
                report.through = index - 1;
                break;
            }

            match record.kind {
                Kind::Failed => report.failed.push(*index),
                _ => report.unknown.push(*index),
            }
        }

        report
    }

    /// The entries whose outcome differs from the leader's report, with the resources they wrote.
    pub(crate) fn reconcile(&mut self, report: &Outcomes, applied: u64) -> Vec<(u64, Vec<R>)> {
        let upto = report.through.min(applied);
        let from = self.reconciled.max(report.from).max(self.floor);

        if upto <= from {
            return vec![];
        }

        self.reconciled = upto;
        self.records
            .range(from + 1..=upto)
            .filter(|(index, record)| {
                record.kind != Kind::Unknown
                    && !report.unknown.contains(index)
                    && (record.kind == Kind::Failed) != report.failed.contains(index)
            })
            .map(|(index, record)| (*index, record.writes.clone()))
            .collect()
    }

    pub(crate) fn reset(&mut self, applied: u64) {
        self.records = self.records.split_off(&(applied + 1));
        self.floor = self.floor.max(applied);
        self.reconciled = self.reconciled.max(applied);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcomes(from: u64, through: u64, failed: &[u64], unknown: &[u64]) -> Outcomes {
        Outcomes {
            from,
            through,
            failed: failed.to_vec(),
            unknown: unknown.to_vec(),
        }
    }

    fn recorded(kinds: &[Kind]) -> Reconciler<u64> {
        let mut reconciler = Reconciler::new(0, 100);
        for (i, kind) in kinds.iter().enumerate() {
            let index = i as u64 + 1;
            reconciler.record(index, *kind, vec![index * 10]);
        }
        reconciler
    }

    mod reconciler {
        use super::*;

        mod record {
            use super::*;

            #[test]
            fn record_beyond_the_capacity_should_forget_the_oldest() {
                // GIVEN
                let mut reconciler = Reconciler::new(0, 2);

                // WHEN
                for index in 1..=3 {
                    reconciler.record(index, Kind::Failed, vec![index]);
                }

                // THEN
                assert_eq!(reconciler.report(1, 3), outcomes(1, 3, &[2, 3], &[]));
            }

            #[test]
            fn record_at_or_below_the_applied_index_of_the_start_should_be_ignored() {
                // GIVEN
                let mut reconciler = Reconciler::new(5, 10);

                // WHEN
                reconciler.record(5, Kind::Failed, vec![1]);
                reconciler.record(6, Kind::Failed, vec![1]);

                // THEN
                assert_eq!(reconciler.report(1, 6), outcomes(5, 6, &[6], &[]));
            }
        }

        mod report {
            use super::*;

            #[test]
            fn report_should_list_the_failed_and_unknown_indices_above_the_acked_watermark() {
                // GIVEN
                let mut reconciler = recorded(&[
                    Kind::Failed,
                    Kind::Done,
                    Kind::Unknown,
                    Kind::Failed,
                    Kind::Failed,
                ]);
                reconciler.acked(1, 1);

                // WHEN
                let report = (reconciler.report(1, 4), reconciler.report(2, 4));

                // THEN
                assert_eq!(
                    report,
                    (outcomes(1, 4, &[4], &[3]), outcomes(0, 4, &[1, 4], &[3]))
                );
            }

            #[test]
            fn report_should_keep_the_highest_acked_watermark() {
                // GIVEN
                let mut reconciler = recorded(&[Kind::Failed, Kind::Failed]);
                reconciler.acked(1, 1);

                // WHEN
                reconciler.acked(1, 0);

                // THEN
                assert_eq!(reconciler.report(1, 2), outcomes(1, 2, &[2], &[]));
            }

            #[test]
            fn report_of_a_peer_acked_ahead_should_be_empty() {
                // GIVEN
                let mut reconciler = recorded(&[Kind::Failed]);
                reconciler.acked(1, 3);

                // WHEN
                let report = reconciler.report(1, 1);

                // THEN
                assert_eq!(report, outcomes(1, 1, &[], &[]));
            }

            #[test]
            fn report_beyond_the_limit_should_end_before_the_first_unlisted_index() {
                // GIVEN
                let count = MAX_REPORTED as u64 + 2;
                let mut reconciler = Reconciler::<u64>::new(0, count as usize);
                for index in 1..=count {
                    reconciler.record(index, Kind::Failed, vec![]);
                }

                // WHEN
                let report = reconciler.report(1, count);

                // THEN
                assert_eq!(report.through, MAX_REPORTED as u64);
                assert_eq!(report.failed.len(), MAX_REPORTED);
            }
        }

        mod reconcile {
            use super::*;

            #[test]
            fn reconcile_should_be_the_entries_whose_outcome_differs() {
                // GIVEN
                let mut reconciler =
                    recorded(&[Kind::Failed, Kind::Done, Kind::Done, Kind::Failed]);

                // WHEN
                let diverged = reconciler.reconcile(&outcomes(0, 4, &[2, 4], &[]), 4);

                // THEN
                assert_eq!(diverged, vec![(1, vec![10]), (2, vec![20])]);
                assert_eq!(reconciler.reconciled(), 4);
            }

            #[test]
            fn reconcile_should_not_compare_unknown_outcomes() {
                // GIVEN
                let mut reconciler = recorded(&[Kind::Failed, Kind::Unknown]);

                // WHEN
                let diverged = reconciler.reconcile(&outcomes(0, 2, &[2], &[1]), 2);

                // THEN
                assert!(diverged.is_empty());
            }

            #[test]
            fn reconcile_should_stop_at_the_applied_index_and_compare_the_rest_later() {
                // GIVEN
                let mut reconciler = recorded(&[Kind::Done, Kind::Done]);
                let report = outcomes(0, 2, &[1, 2], &[]);

                // WHEN
                let first = reconciler.reconcile(&report, 1);
                let second = reconciler.reconcile(&report, 2);
                let again = reconciler.reconcile(&report, 2);

                // THEN
                assert_eq!(first, vec![(1, vec![10])]);
                assert_eq!(second, vec![(2, vec![20])]);
                assert!(again.is_empty());
            }

            #[test]
            fn reconcile_should_skip_the_indices_below_the_report() {
                // GIVEN
                let mut reconciler = recorded(&[Kind::Done, Kind::Done]);

                // WHEN
                let diverged = reconciler.reconcile(&outcomes(1, 2, &[1, 2], &[]), 2);

                // THEN
                assert_eq!(diverged, vec![(2, vec![20])]);
            }

            #[test]
            fn reconcile_after_a_reset_should_skip_the_installed_indices() {
                // GIVEN
                let mut reconciler = recorded(&[Kind::Done, Kind::Done, Kind::Done]);

                // WHEN
                reconciler.reset(2);
                let diverged = reconciler.reconcile(&outcomes(0, 3, &[1, 2, 3], &[]), 3);

                // THEN
                assert_eq!(diverged, vec![(3, vec![30])]);
            }
        }
    }
}
