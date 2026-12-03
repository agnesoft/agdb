//! The log writer: the only code that writes the log store, on its own blocking thread.
//!
//! The raft queues jobs and the writer executes them strictly in queue order. Because of the order,
//! a durable job means every earlier job is durable too: the raft grants a vote or acknowledges an
//! append only once the write queued before it is reported durable.
//!
//! - Consecutive writes are group committed: the writer merges the queued writes into one store
//!   write and reports the last job of the batch as persisted.
//! - Writes carry an epoch. A failed write fails its epoch: it and the later queued writes of the
//!   epoch are dropped unwritten, and the writer reads the state and the ids of the entries back
//!   so the node can rebuild its view of the log and continue in a new epoch. A batch never spans
//!   two epochs.
//! - A hold job parks the writer, e.g. while a snapshot is installed: it signals once every earlier
//!   job is done and runs nothing later until it is released or dropped.
//!
//! The writer runs until its job queue closes.

use crate::cluster::log_store::Data;
use crate::cluster::log_store::LogOp;
use crate::cluster::log_store::LogState;
use crate::cluster::log_store::LogStore;
use crate::cluster::log_store::StoreError;
use crate::cluster::log_store::sized_ids;
use crate::cluster::message::SizedId;
use std::panic::AssertUnwindSafe;
use std::panic::catch_unwind;
use tokio::sync::mpsc;
use tokio::sync::oneshot;

const MAX_BATCH: usize = 256;
const PANICKED: &str = "the log store panicked";

#[derive(Debug)]
pub(crate) enum Job<T, R> {
    Write {
        job: u64,
        epoch: u64,
        ops: Vec<LogOp<T, R>>,
    },
    Hold {
        held: oneshot::Sender<()>,
        release: oneshot::Receiver<()>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recovered {
    pub state: LogState,
    pub ids: Vec<SizedId>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Written {
    Persisted {
        job: u64,
    },
    Failed {
        epoch: u64,
        error: StoreError,
        recovered: Option<Recovered>,
    },
}

pub(crate) fn run<T: Data, R: Data, L: LogStore<T, R>, F: FnMut(Written)>(
    store: L,
    mut jobs: mpsc::UnboundedReceiver<Job<T, R>>,
    mut report: F,
) {
    let mut failed: Option<u64> = None;
    let mut next = jobs.blocking_recv();

    while let Some(job) = next.take() {
        match job {
            Job::Hold { held, release } => {
                let _ = held.send(());
                let _ = release.blocking_recv();
            }
            Job::Write { job, epoch, ops } => {
                let mut batch = Batch::new(failed);
                batch.add(job, epoch, ops);

                while batch.jobs < MAX_BATCH {
                    match jobs.try_recv() {
                        Ok(Job::Write { job, epoch, ops }) if batch.accepts(epoch) => {
                            batch.add(job, epoch, ops)
                        }
                        Ok(other) => {
                            next = Some(other);
                            break;
                        }
                        Err(_) => break,
                    }
                }

                if let Some((job, epoch)) = batch.last {
                    // WHY: a panicking store fails the write instead of stopping the writer.
                    let written = catch_unwind(AssertUnwindSafe(|| store.write(&batch.ops)))
                        .unwrap_or_else(|_| Err(StoreError::Storage(PANICKED.to_string())));

                    match written {
                        Ok(()) => report(Written::Persisted { job }),
                        Err(error) => {
                            failed = Some(epoch);
                            let recovered = catch_unwind(AssertUnwindSafe(|| {
                                store.state().ok().and_then(|state| {
                                    sized_ids(&store, &state)
                                        .ok()
                                        .map(|ids| Recovered { state, ids })
                                })
                            }))
                            .ok()
                            .flatten();
                            report(Written::Failed {
                                epoch,
                                error,
                                recovered,
                            });
                        }
                    }
                }
            }
        }

        if next.is_none() {
            next = jobs.blocking_recv();
        }
    }
}

struct Batch<T, R> {
    failed: Option<u64>,
    ops: Vec<LogOp<T, R>>,
    last: Option<(u64, u64)>,
    jobs: usize,
}

impl<T, R> Batch<T, R> {
    fn new(failed: Option<u64>) -> Self {
        Self {
            failed,
            ops: vec![],
            last: None,
            jobs: 0,
        }
    }

    // WHY: a store write is atomic, a newer epoch must not share it with an older one.
    fn accepts(&self, epoch: u64) -> bool {
        self.last.is_none_or(|(_, last)| last == epoch)
    }

    fn add(&mut self, job: u64, epoch: u64, ops: Vec<LogOp<T, R>>) {
        self.jobs += 1;

        if self.failed.is_some_and(|failed| epoch <= failed) {
            return;
        }

        self.ops.extend(ops);
        self.last = Some((job, epoch));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::log_store::HardState;
    use crate::cluster::log_store::tests::entries;
    use crate::cluster::message::Entry;
    use crate::cluster::testing::TestLog;
    use std::sync::Arc;
    use std::sync::Mutex;

    #[derive(Clone)]
    struct Recorder {
        log: TestLog<u64, u64>,
        writes: Arc<Mutex<Vec<usize>>>,
        panics: Arc<Mutex<usize>>,
    }

    impl Recorder {
        fn panic(&self) {
            let mut panics = self.panics.lock().unwrap();
            let panic = *panics > 0;
            *panics = panics.saturating_sub(1);
            drop(panics);
            assert!(!panic, "the store panics");
        }
    }

    impl LogStore<u64, u64> for Recorder {
        fn state(&self) -> Result<LogState, StoreError> {
            self.panic();
            self.log.state()
        }

        fn entries(
            &self,
            from: u64,
            to: u64,
            max_size: u64,
        ) -> Result<Vec<crate::cluster::message::Entry<u64, u64>>, StoreError> {
            self.log.entries(from, to, max_size)
        }

        fn ids(
            &self,
            from: u64,
            to: u64,
        ) -> Result<Vec<crate::cluster::message::SizedId>, StoreError> {
            self.log.ids(from, to)
        }

        fn write(&self, ops: &[LogOp<u64, u64>]) -> Result<(), StoreError> {
            self.panic();
            self.writes.lock().unwrap().push(ops.len());
            self.log.write(ops)
        }
    }

    fn recorder() -> Recorder {
        Recorder {
            log: TestLog::new(),
            writes: Arc::default(),
            panics: Arc::default(),
        }
    }

    fn append(job: u64, epoch: u64, index: u64) -> Job<u64, u64> {
        Job::Write {
            job,
            epoch,
            ops: vec![LogOp::Append(entries(index, index, 1))],
        }
    }

    struct Spawned {
        jobs: mpsc::UnboundedSender<Job<u64, u64>>,
        reports: Arc<Mutex<Vec<Written>>>,
        writer: std::thread::JoinHandle<()>,
    }

    impl Spawned {
        fn join(self) -> Vec<Written> {
            drop(self.jobs);
            self.writer.join().unwrap();
            std::mem::take(&mut *self.reports.lock().unwrap())
        }
    }

    // WHY: one report closure for every test, the coverage of one instantiation counts.
    fn spawn(store: Recorder, jobs: Vec<Job<u64, u64>>, then: Vec<Job<u64, u64>>) -> Spawned {
        let (tx, rx) = mpsc::unbounded_channel();

        for job in jobs {
            tx.send(job).unwrap();
        }

        let reports = Arc::new(Mutex::new(vec![]));
        let written = reports.clone();
        let mut follow = (!then.is_empty()).then(|| (tx.clone(), then));
        let writer = std::thread::spawn(move || {
            let log = store.log.clone();
            run(store, rx, |report| {
                if let Some((sender, then)) = follow.take() {
                    log.set_failing(false);

                    for job in then {
                        sender.send(job).unwrap();
                    }
                }

                written.lock().unwrap().push(report);
            });
        });

        Spawned {
            jobs: tx,
            reports,
            writer,
        }
    }

    fn run_all(store: Recorder, jobs: Vec<Job<u64, u64>>) -> Vec<Written> {
        spawn(store, jobs, vec![]).join()
    }

    mod run {
        use super::*;

        #[test]
        fn run_should_group_commit_queued_jobs() {
            // GIVEN
            let store = recorder();
            let jobs = vec![append(1, 0, 1), append(2, 0, 2), append(3, 0, 3)];

            // WHEN
            let reports = run_all(store.clone(), jobs);

            // THEN
            assert_eq!(reports, vec![Written::Persisted { job: 3 }]);
            assert_eq!(*store.writes.lock().unwrap(), vec![3]);
            let written = store.entries(1, 3, u64::MAX).unwrap();
            assert_eq!(written, entries(1, 3, 1));
        }

        #[test]
        fn run_should_write_in_batches_of_max_size() {
            // GIVEN
            let store = recorder();
            let jobs = (1..=MAX_BATCH as u64 + 1)
                .map(|i| append(i, 0, i))
                .collect();

            // WHEN
            let reports = run_all(store.clone(), jobs);

            // THEN
            assert_eq!(
                reports,
                vec![
                    Written::Persisted {
                        job: MAX_BATCH as u64
                    },
                    Written::Persisted {
                        job: MAX_BATCH as u64 + 1
                    }
                ]
            );
            assert_eq!(*store.writes.lock().unwrap(), vec![MAX_BATCH, 1]);
        }

        #[test]
        fn run_panicking_store_should_fail_the_write_and_go_on() {
            // GIVEN
            let store = recorder();
            *store.panics.lock().unwrap() = 2;

            // WHEN
            let reports = run_all(store.clone(), vec![append(1, 0, 1), append(2, 1, 1)]);

            // THEN
            assert_eq!(
                reports,
                vec![
                    Written::Failed {
                        epoch: 0,
                        error: StoreError::Storage(PANICKED.to_string()),
                        recovered: None,
                    },
                    Written::Persisted { job: 2 },
                ]
            );
            assert_eq!(store.entries(1, 1, u64::MAX).unwrap(), entries(1, 1, 1));
        }

        #[test]
        fn run_failed_write_should_drop_the_rest_of_its_epoch() {
            // GIVEN
            let store = recorder();
            store.log.write(&[LogOp::Append(entries(1, 1, 1))]).unwrap();
            let state = store.log.state().unwrap();
            store.log.set_failing(true);

            // WHEN
            let reports = spawn(
                store,
                vec![append(1, 0, 2)],
                vec![append(2, 0, 2), append(3, 1, 2)],
            )
            .join();

            // THEN
            assert_eq!(
                reports,
                vec![
                    Written::Failed {
                        epoch: 0,
                        error: StoreError::Storage("write failed".to_string()),
                        recovered: Some(Recovered {
                            state,
                            ids: entries(1, 1, 1).iter().map(Entry::sized_id).collect()
                        })
                    },
                    Written::Persisted { job: 3 }
                ]
            );
        }

        #[test]
        fn run_of_only_jobs_of_a_failed_epoch_should_not_write() {
            // GIVEN
            let store = recorder();
            store.log.set_failing(true);

            // WHEN
            let reports = spawn(store.clone(), vec![append(1, 0, 1)], vec![append(2, 0, 2)]).join();

            // THEN
            assert_eq!(reports.len(), 1);
            assert!(matches!(reports[0], Written::Failed { epoch: 0, .. }));
            assert_eq!(*store.writes.lock().unwrap(), vec![1]);
        }

        #[test]
        fn run_should_not_mix_epochs_in_one_write() {
            // GIVEN
            let store = recorder();
            let jobs = vec![append(1, 0, 1), append(2, 1, 2), append(3, 1, 3)];

            // WHEN
            let reports = run_all(store.clone(), jobs);

            // THEN
            assert_eq!(
                reports,
                vec![Written::Persisted { job: 1 }, Written::Persisted { job: 3 }]
            );
            assert_eq!(*store.writes.lock().unwrap(), vec![1, 2]);
        }

        #[test]
        fn run_should_drop_jobs_of_a_failed_epoch_in_the_same_batch() {
            // GIVEN
            let store = recorder();
            store.log.set_failing(true);
            let hard = Job::Write {
                job: 3,
                epoch: 1,
                ops: vec![LogOp::Hard(HardState {
                    term: 2,
                    voted_for: None,
                })],
            };

            // WHEN
            let reports = spawn(store, vec![append(1, 0, 1)], vec![append(2, 0, 1), hard]).join();

            // THEN
            assert_eq!(reports.len(), 2);
            assert_eq!(reports[1], Written::Persisted { job: 3 });
        }

        #[test]
        fn run_hold_should_park_until_released() {
            // GIVEN
            let store = recorder();
            let (held_tx, held_rx) = oneshot::channel();
            let (release_tx, release_rx) = oneshot::channel();
            let hold = Job::Hold {
                held: held_tx,
                release: release_rx,
            };
            let spawned = spawn(
                store.clone(),
                vec![append(1, 0, 1), hold, append(2, 0, 2)],
                vec![],
            );

            // WHEN
            held_rx.blocking_recv().unwrap();
            let while_held = spawned.reports.lock().unwrap().clone();
            store
                .log
                .write(&[LogOp::Reset {
                    to: crate::cluster::message::LogId { index: 1, term: 1 },
                }])
                .unwrap();
            drop(release_tx);
            let reports = spawned.join();

            // THEN
            assert_eq!(while_held, vec![Written::Persisted { job: 1 }]);
            assert_eq!(
                reports,
                vec![Written::Persisted { job: 1 }, Written::Persisted { job: 2 }]
            );
            assert_eq!(store.log.state().unwrap().last.index, 2);
        }

        #[test]
        fn run_should_stop_when_the_queue_closes() {
            // GIVEN
            let store = recorder();

            // WHEN
            let reports = run_all(store.clone(), vec![]);

            // THEN
            assert!(reports.is_empty());
            assert!(store.writes.lock().unwrap().is_empty());
        }
    }
}
