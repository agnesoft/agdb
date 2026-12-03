//! Applies the committed entries in parallel by resource, in commit order where they conflict.
//!
//! The applier runs nothing itself: it hands out tasks that the node runs on blocking threads and
//! is told when each finishes. An entry runs once every earlier entry it conflicts with finished:
//! they share a resource and one of them writes it, or one of them is a barrier. The watermark, the
//! index up to which every entry finished, is the applied index of the node.
//!
//! - A local fault: the faulted entry keeps its place as the writer of its resources, so every
//!   later entry touching them waits and the watermark stops there. Once the leader resynced the
//!   resource, the entry runs again and its stamp decides whether it is skipped.
//! - A resynced resource arrives at the leader's stamp, past the entries waiting for it. An entry
//!   at or below that stamp touching it would see a later state than it saw on the leader, so it
//!   faults the other resources it writes instead of running and those get resynced too. A barrier
//!   or a fault naming no resource cannot be resynced by resource: the node needs a snapshot.
//! - A diverged resource, applied alike but with another outcome than on the leader, is faulted
//!   after the fact: a hold writing it keeps every later entry touching it waiting until the leader
//!   resynced it. A copy from before a later hold releases only the earlier holds, the resource
//!   stays faulted from the later one.
//! - Staging a resource for a resync waits until the earlier entries writing it finished and holds
//!   the later ones, so the resource is captured with a consistent stamp.
//! - Installing a snapshot pauses the applier and resets it to the index of the snapshot.
//!
//! The scheduling rules are ported from the resource-key scheduler of agdb_server.

use crate::cluster::log_store::Key;
use crate::cluster::message::Fault;
use crate::cluster::state_machine::Access;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::VecDeque;

// WHY: the keys of holds in the schedule must not collide with entry indices.
const HOLD_KEYS: u64 = 1 << 63;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Task<T, R> {
    Apply {
        index: u64,
        data: T,
    },
    Abandon {
        index: u64,
        data: T,
    },
    Stage {
        key: u64,
        resource: R,
        admitted: u64,
    },
}

#[cfg_attr(test, derive(Debug, PartialEq))]
enum Job<T, R> {
    Task(Task<T, R>),
    Noop(u64),
    Hold,
}

struct Faulted<T, R> {
    resources: BTreeSet<R>,
    data: T,
}

struct Hold<R> {
    resources: BTreeSet<R>,
    since: u64,
}

pub(crate) struct Applier<T, R> {
    schedule: Schedule<R, Job<T, R>>,
    admitted: u64,
    pending: BTreeMap<u64, u64>,
    held: u64,
    running: BTreeSet<u64>,
    faulted: BTreeMap<u64, Faulted<T, R>>,
    holds: BTreeMap<u64, Hold<R>>,
    faults: BTreeMap<R, u64>,
    reported: Vec<Fault<R>>,
    needs_snapshot: bool,
    covers: BTreeMap<R, u64>,
    stages: Vec<(R, u64)>,
    parked: VecDeque<Task<T, R>>,
    paused: bool,
    next_hold: u64,
}

impl<T, R: Key> Applier<T, R> {
    pub(crate) fn new(applied: u64) -> Self {
        Self {
            schedule: Schedule::default(),
            admitted: applied,
            pending: BTreeMap::new(),
            held: 0,
            running: BTreeSet::new(),
            faulted: BTreeMap::new(),
            holds: BTreeMap::new(),
            faults: BTreeMap::new(),
            reported: vec![],
            needs_snapshot: false,
            covers: BTreeMap::new(),
            stages: vec![],
            parked: VecDeque::new(),
            paused: false,
            next_hold: HOLD_KEYS,
        }
    }

    pub(crate) fn admitted(&self) -> u64 {
        self.admitted
    }

    pub(crate) fn watermark(&self) -> u64 {
        self.pending
            .first_key_value()
            .map_or(self.admitted, |(index, _)| index.saturating_sub(1))
    }

    pub(crate) fn held(&self) -> u64 {
        self.held
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.running.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn faults(&self) -> &BTreeMap<R, u64> {
        &self.faults
    }

    pub(crate) fn is_faulted(&self, resource: &R) -> bool {
        self.faults.contains_key(resource)
    }

    pub(crate) fn admit(
        &mut self,
        index: u64,
        size: u64,
        entry: Option<(Access<R>, T)>,
    ) -> Vec<Task<T, R>> {
        if index <= self.admitted {
            return vec![];
        }

        self.admitted = index;
        self.pending.insert(index, size);
        self.held += size;

        let mut ready: Vec<Job<T, R>> = match entry {
            Some((access, data)) => self
                .schedule
                .admit(index, access, Job::Task(Task::Apply { index, data }))
                .into_iter()
                .collect(),
            None => self
                .schedule
                .admit(index, no_access(), Job::Noop(index))
                .into_iter()
                .collect(),
        };

        ready.extend(self.admit_stages());
        self.release(ready)
    }

    pub(crate) fn complete(&mut self, index: u64) -> Vec<Task<T, R>> {
        if !self.running.remove(&index) {
            return vec![];
        }

        self.finish(index);
        let ready = self.schedule.complete(index);
        self.release(ready)
    }

    fn finish(&mut self, index: u64) {
        self.held -= self.pending.remove(&index).unwrap_or_default();
    }

    pub(crate) fn take_faults(&mut self) -> Vec<Fault<R>> {
        std::mem::take(&mut self.reported)
    }

    pub(crate) fn take_needs_snapshot(&mut self) -> bool {
        std::mem::take(&mut self.needs_snapshot)
    }

    pub(crate) fn fault(&mut self, index: u64, data: T, resources: Vec<R>) {
        if !self.running.remove(&index) {
            return;
        }

        let resources = if resources.is_empty() {
            self.schedule.resources_of(index)
        } else {
            resources
        };

        self.fault_entry(index, data, resources);
    }

    fn fault_entry(&mut self, index: u64, data: T, resources: Vec<R>) {
        let resources: BTreeSet<R> = resources.into_iter().collect();
        let claimed: Vec<R> = resources.iter().cloned().collect();
        self.schedule.claim(index, &claimed);
        self.needs_snapshot |= resources.is_empty();
        self.report(&resources, index);
        self.faulted.insert(index, Faulted { resources, data });
    }

    fn report(&mut self, resources: &BTreeSet<R>, since: u64) {
        for resource in resources {
            if !self.faults.contains_key(resource) {
                self.faults.insert(resource.clone(), since);
                self.reported.push(Fault {
                    resource: resource.clone(),
                    since,
                });
            }
        }
    }

    // WHY: the entries admitted here already ran or run before the hold, the resync must carry them.
    pub(crate) fn diverge(&mut self, resources: Vec<R>) {
        if resources.is_empty() {
            self.needs_snapshot = true;
            return;
        }

        let resources: BTreeSet<R> = resources.into_iter().collect();
        let since = self.admitted + 1;
        let key = self.next_hold;
        self.next_hold += 1;
        let access = Access::Resources {
            read: vec![],
            write: resources.iter().cloned().collect(),
        };
        self.schedule.admit(key, access, Job::Hold);

        // WHY: a resync already under way may carry a copy from before this hold, the resource
        // is reported again so that the leader sends a copy past it.
        for resource in &resources {
            if self.faults.get(resource).is_none_or(|at| *at < since) {
                self.faults.insert(resource.clone(), since);
                self.reported.retain(|f| f.resource != *resource);
                self.reported.push(Fault {
                    resource: resource.clone(),
                    since,
                });
            }
        }

        self.holds.insert(key, Hold { resources, since });
    }

    fn tainted(&mut self, index: u64) -> Option<Vec<R>> {
        if self.covers.is_empty() {
            return None;
        }

        let watermark = self.watermark();
        self.covers.retain(|_, stamp| *stamp > watermark);
        let covers = &self.covers;
        let covered = |r: &R| covers.get(r).is_some_and(|stamp| *stamp >= index);

        match self.schedule.access_of(index) {
            None => covers.values().any(|stamp| *stamp >= index).then(Vec::new),
            Some((writes, all)) if all.iter().any(covered) => {
                let writes: Vec<R> = writes.iter().filter(|w| !covered(w)).cloned().collect();
                (!writes.is_empty()).then_some(writes)
            }
            Some(_) => None,
        }
    }

    // WHY: the faults end as they are, the entries faulted on them are not run again.
    pub(crate) fn abandon(&mut self, resources: &[R], snapshot: bool) -> Vec<Task<T, R>> {
        let ends = |held: &mut BTreeSet<R>| {
            held.retain(|r| !resources.contains(r));
            snapshot || held.is_empty()
        };

        if snapshot {
            self.faults.clear();
            self.reported.clear();
            self.needs_snapshot = false;
        } else {
            self.faults.retain(|r, _| !resources.contains(r));
            self.reported.retain(|f| !resources.contains(&f.resource));
        }

        let mut jobs: Vec<Job<T, R>> = self
            .faulted
            .extract_if(.., |_, faulted| {
                (snapshot || !faulted.resources.is_empty()) && ends(&mut faulted.resources)
            })
            .map(|(index, faulted)| {
                Job::Task(Task::Abandon {
                    index,
                    data: faulted.data,
                })
            })
            .collect();
        let released: Vec<u64> = self
            .holds
            .extract_if(.., |_, hold| ends(&mut hold.resources))
            .map(|(key, _)| key)
            .collect();

        for key in released {
            jobs.extend(self.end_hold(key));
        }

        self.release(jobs)
    }

    // WHY: a hold made past the copy stays and keeps the resource faulted for a later copy.
    pub(crate) fn installed(&mut self, resource: &R, admitted: u64, stamp: u64) -> Vec<Task<T, R>> {
        if !self.faults.contains_key(resource) {
            return vec![];
        }

        let cover = self.covers.entry(resource.clone()).or_default();
        *cover = (*cover).max(stamp);

        let mut jobs: Vec<Job<T, R>> = self
            .faulted
            .extract_if(.., |_, faulted| {
                faulted.resources.remove(resource) && faulted.resources.is_empty()
            })
            .map(|(index, faulted)| {
                Job::Task(Task::Apply {
                    index,
                    data: faulted.data,
                })
            })
            .collect();
        let released: Vec<u64> = self
            .holds
            .extract_if(.., |_, hold| {
                hold.since <= admitted + 1
                    && hold.resources.remove(resource)
                    && hold.resources.is_empty()
            })
            .map(|(key, _)| key)
            .collect();

        if !self
            .holds
            .values()
            .any(|hold| hold.resources.contains(resource))
        {
            self.faults.remove(resource);
        }

        for key in released {
            jobs.extend(self.end_hold(key));
        }

        self.release(jobs)
    }

    // WHY: a hold still waiting for an earlier writer ends after it, the later entries keep the order.
    fn end_hold(&mut self, key: u64) -> Vec<Job<T, R>> {
        match self.schedule.unfinished.get_mut(&key) {
            Some(unfinished) if unfinished.task.is_some() => {
                unfinished.task = Some(Job::Noop(key));
                vec![]
            }
            _ => self.schedule.complete(key),
        }
    }

    pub(crate) fn stage(&mut self, resource: R, since: u64) -> Option<Vec<Task<T, R>>> {
        if self.is_faulted(&resource) {
            return None;
        }

        self.stages.push((resource, since));
        let ready = self.admit_stages();
        Some(self.release(ready))
    }

    pub(crate) fn staged(&mut self, key: u64) -> Vec<Task<T, R>> {
        if !self.running.remove(&key) {
            return vec![];
        }

        let ready = self.schedule.complete(key);
        self.release(ready)
    }

    pub(crate) fn pause(&mut self) {
        self.paused = true;
    }

    pub(crate) fn resume(&mut self) -> Vec<Task<T, R>> {
        self.paused = false;
        let parked: Vec<Job<T, R>> = self.parked.drain(..).map(Job::Task).collect();
        self.release(parked)
    }

    pub(crate) fn reset(&mut self, applied: u64) -> Vec<R> {
        let mut dropped: Vec<R> = self.stages.drain(..).map(|(r, _)| r).collect();

        for job in self.schedule.unfinished.values_mut() {
            if let Some(Job::Task(Task::Stage { resource, .. })) = job.task.take() {
                dropped.push(resource);
            }
        }

        for task in self.parked.drain(..) {
            if let Task::Stage { resource, .. } = task {
                dropped.push(resource);
            }
        }

        dropped.sort();
        let paused = self.paused;
        let next_hold = self.next_hold;
        *self = Self::new(applied);
        self.paused = paused;
        self.next_hold = next_hold;
        dropped
    }

    fn admit_stages(&mut self) -> Vec<Job<T, R>> {
        let admitted = self.admitted;
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.stages)
            .into_iter()
            .partition(|(_, since)| since.saturating_sub(1) <= admitted);
        self.stages = waiting;
        let mut jobs = vec![];

        for (resource, _) in ready {
            let key = self.next_hold;
            self.next_hold += 1;
            let task = Task::Stage {
                key,
                resource: resource.clone(),
                admitted,
            };
            let access = Access::Resources {
                read: vec![resource],
                write: vec![],
            };
            jobs.extend(self.schedule.admit(key, access, Job::Task(task)));
        }

        jobs
    }

    fn release(&mut self, mut jobs: Vec<Job<T, R>>) -> Vec<Task<T, R>> {
        let mut tasks = vec![];

        while let Some(job) = jobs.pop() {
            match job {
                Job::Hold => {}
                Job::Noop(index) => {
                    self.finish(index);
                    let mut ready = self.schedule.complete(index);
                    ready.reverse();
                    jobs.extend(ready);
                }
                Job::Task(task) if self.paused => self.parked.push_back(task),
                Job::Task(Task::Apply { index, data })
                    if let Some(resources) = self.tainted(index) =>
                {
                    self.fault_entry(index, data, resources);
                }
                Job::Task(task) => {
                    self.running.insert(match &task {
                        Task::Apply { index, .. } | Task::Abandon { index, .. } => *index,
                        Task::Stage { key, .. } => *key,
                    });
                    tasks.push(task);
                }
            }
        }

        tasks.sort_by_key(|task| match task {
            Task::Apply { index, .. } | Task::Abandon { index, .. } => *index,
            Task::Stage { key, .. } => *key,
        });
        tasks
    }
}

fn no_access<R>() -> Access<R> {
    Access::Resources {
        read: vec![],
        write: vec![],
    }
}

struct Schedule<R, T> {
    resources: BTreeMap<R, Holders>,
    unfinished: BTreeMap<u64, Unfinished<R, T>>,
    barrier: Option<u64>,
}

impl<R, T> Default for Schedule<R, T> {
    fn default() -> Self {
        Self {
            resources: BTreeMap::new(),
            unfinished: BTreeMap::new(),
            barrier: None,
        }
    }
}

#[derive(Default)]
struct Holders {
    writer: Option<u64>,
    readers: Vec<u64>,
}

struct Unfinished<R, T> {
    waiting_for: usize,
    dependents: Vec<u64>,
    resources: Vec<R>,
    writes: Option<usize>,
    task: Option<T>,
}

impl<R: Key, T> Schedule<R, T> {
    fn admit(&mut self, index: u64, access: Access<R>, task: T) -> Option<T> {
        let mut earlier = BTreeSet::new();
        let writes = match &access {
            Access::Barrier => None,
            Access::Resources { write, .. } => Some(write.len()),
        };

        let resources = match access {
            Access::Barrier => {
                earlier.extend(self.unfinished.keys().copied());
                // WHY: every later entry waits for the barrier that waits for every earlier one.
                self.resources.clear();
                self.barrier = Some(index);
                Vec::new()
            }
            Access::Resources { read, write } => {
                earlier.extend(self.barrier);

                for resource in &write {
                    let holders = self.resources.entry(resource.clone()).or_default();
                    earlier.extend(holders.writer);
                    earlier.extend(holders.readers.iter().copied());
                    holders.writer = Some(index);
                    holders.readers.clear();
                }

                let read: Vec<R> = read.into_iter().filter(|r| !write.contains(r)).collect();

                for resource in &read {
                    let holders = self.resources.entry(resource.clone()).or_default();
                    earlier.extend(holders.writer);
                    holders.readers.push(index);
                }

                write.into_iter().chain(read).collect()
            }
        };

        earlier.retain(|i| *i != index && self.unfinished.contains_key(i));

        for i in &earlier {
            self.unfinished
                .entry(*i)
                .and_modify(|unfinished| unfinished.dependents.push(index));
        }

        let (ready, waiting) = if earlier.is_empty() {
            (Some(task), None)
        } else {
            (None, Some(task))
        };
        self.unfinished.insert(
            index,
            Unfinished {
                waiting_for: earlier.len(),
                dependents: Vec::new(),
                resources,
                writes,
                task: waiting,
            },
        );

        ready
    }

    fn resources_of(&self, index: u64) -> Vec<R> {
        self.unfinished
            .get(&index)
            .map(|unfinished| unfinished.resources.clone())
            .unwrap_or_default()
    }

    fn access_of(&self, index: u64) -> Option<(&[R], &[R])> {
        self.unfinished.get(&index).and_then(|unfinished| {
            let writes = unfinished.writes?;
            Some((&unfinished.resources[..writes], &unfinished.resources[..]))
        })
    }

    fn claim(&mut self, index: u64, resources: &[R]) {
        let Some(unfinished) = self.unfinished.get_mut(&index) else {
            return;
        };

        for resource in resources {
            let holders = self.resources.entry(resource.clone()).or_default();

            if holders.writer.is_none_or(|writer| writer < index) {
                holders.writer = Some(index);
            }

            if !unfinished.resources.contains(resource) {
                unfinished.resources.push(resource.clone());
            }
        }
    }

    fn complete(&mut self, index: u64) -> Vec<T> {
        let Some(finished) = self.unfinished.remove(&index) else {
            return Vec::new();
        };

        if self.barrier == Some(index) {
            self.barrier = None;
        }

        for resource in finished.resources {
            if let Some(holders) = self.resources.get_mut(&resource) {
                if holders.writer == Some(index) {
                    holders.writer = None;
                }
                holders.readers.retain(|i| *i != index);
                if holders.writer.is_none() && holders.readers.is_empty() {
                    self.resources.remove(&resource);
                }
            }
        }

        finished
            .dependents
            .into_iter()
            .filter_map(|i| {
                self.unfinished.get_mut(&i).and_then(|unfinished| {
                    unfinished.waiting_for -= 1;
                    if unfinished.waiting_for == 0 {
                        unfinished.task.take()
                    } else {
                        None
                    }
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(resources: &[u64]) -> Access<u64> {
        Access::Resources {
            read: vec![],
            write: resources.to_vec(),
        }
    }

    fn read(resources: &[u64]) -> Access<u64> {
        Access::Resources {
            read: resources.to_vec(),
            write: vec![],
        }
    }

    fn access(read: &[u64], write: &[u64]) -> Access<u64> {
        Access::Resources {
            read: read.to_vec(),
            write: write.to_vec(),
        }
    }

    type TestSchedule = Schedule<u64, Job<u64, u64>>;

    fn admit(schedule: &mut TestSchedule, index: u64, access: Access<u64>) -> bool {
        schedule.admit(index, access, Job::Noop(index)).is_some()
    }

    fn noops(indexes: &[u64]) -> Vec<Job<u64, u64>> {
        indexes.iter().copied().map(Job::Noop).collect()
    }

    fn apply(index: u64) -> Task<u64, u64> {
        Task::Apply { index, data: index }
    }

    fn entry(index: u64, access: Access<u64>) -> Option<(Access<u64>, u64)> {
        Some((access, index))
    }

    fn fault(resource: u64, since: u64) -> Fault<u64> {
        Fault { resource, since }
    }

    mod schedule {
        use super::*;

        mod admit {
            use super::*;

            #[test]
            fn admit_of_other_resources_should_run_at_once() {
                // GIVEN
                let mut schedule = TestSchedule::default();

                // WHEN
                let first = admit(&mut schedule, 1, write(&[1]));
                let second = admit(&mut schedule, 2, write(&[2]));

                // THEN
                assert!(first);
                assert!(second);
            }

            #[test]
            fn admit_readers_should_run_together_and_a_writer_after_them() {
                // GIVEN
                let mut schedule = TestSchedule::default();
                assert!(admit(&mut schedule, 1, access(&[1], &[10])));
                assert!(admit(&mut schedule, 2, access(&[1], &[11])));

                // WHEN
                let writer = admit(&mut schedule, 3, write(&[1]));
                let reader = admit(&mut schedule, 4, read(&[1]));

                // THEN
                assert!(!writer);
                assert!(!reader);
                assert!(schedule.complete(2).is_empty());
                assert_eq!(schedule.complete(1), noops(&[3]));
                assert_eq!(schedule.complete(3), noops(&[4]));
            }

            #[test]
            fn admit_barrier_should_wait_for_all_and_all_wait_for_it() {
                // GIVEN
                let mut schedule = TestSchedule::default();
                assert!(admit(&mut schedule, 1, write(&[1])));
                assert!(admit(&mut schedule, 2, write(&[2])));

                // WHEN
                let barrier = admit(&mut schedule, 3, Access::Barrier);
                let after = admit(&mut schedule, 4, write(&[3]));
                let after_too = admit(&mut schedule, 5, read(&[4]));

                // THEN
                assert!(!barrier);
                assert!(!after);
                assert!(!after_too);
                assert!(schedule.complete(1).is_empty());
                assert_eq!(schedule.complete(2), noops(&[3]));
                assert_eq!(schedule.complete(3), noops(&[4, 5]));
            }

            #[test]
            fn admit_should_ignore_finished_entries() {
                // GIVEN
                let mut schedule = TestSchedule::default();
                assert!(admit(&mut schedule, 1, write(&[1])));
                schedule.complete(1);

                // WHEN
                let writer = admit(&mut schedule, 2, write(&[1]));
                let barrier = admit(&mut schedule, 3, Access::Barrier);

                // THEN
                assert!(writer);
                assert!(!barrier);
                assert_eq!(schedule.complete(2), noops(&[3]));
                assert!(!admit(&mut schedule, 4, write(&[1])));
                assert_eq!(schedule.complete(3), noops(&[4]));
            }
        }

        mod complete {
            use super::*;

            #[test]
            fn complete_should_forget_resources_of_finished_entries() {
                // GIVEN
                let mut schedule = TestSchedule::default();
                admit(&mut schedule, 1, access(&[1], &[2, 2]));
                admit(&mut schedule, 2, access(&[1, 3], &[]));

                // WHEN
                schedule.complete(1);
                schedule.complete(2);

                // THEN
                assert!(schedule.resources.is_empty());
                assert!(schedule.unfinished.is_empty());
                assert_eq!(schedule.barrier, None);
            }

            #[test]
            fn complete_of_an_unknown_entry_should_do_nothing() {
                // GIVEN
                let mut schedule = TestSchedule::default();

                // WHEN
                let ready = schedule.complete(7);

                // THEN
                assert!(ready.is_empty());
            }
        }

        mod claim {
            use super::*;

            #[test]
            fn claim_should_make_later_readers_wait() {
                // GIVEN
                let mut schedule = TestSchedule::default();
                assert!(admit(&mut schedule, 1, read(&[1])));

                // WHEN
                schedule.claim(1, &[1]);
                let reader = admit(&mut schedule, 2, read(&[1]));

                // THEN
                assert!(!reader);
                assert_eq!(schedule.complete(1), noops(&[2]));
                assert!(schedule.complete(2).is_empty());
                assert!(schedule.resources.is_empty());
            }

            #[test]
            fn claim_of_a_finished_entry_should_do_nothing() {
                // GIVEN
                let mut schedule = TestSchedule::default();

                // WHEN
                schedule.claim(1, &[1]);

                // THEN
                assert!(admit(&mut schedule, 2, read(&[1])));
            }
        }
    }

    mod applier {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_start_at_the_applied_index() {
                // GIVEN
                let applier = Applier::<u64, u64>::new(5);

                // WHEN
                let watermark = applier.watermark();

                // THEN
                assert_eq!(watermark, 5);
                assert_eq!(applier.admitted(), 5);
                assert!(applier.is_idle());
            }
        }

        mod admit {
            use super::*;

            #[test]
            fn admit_should_run_entries_of_other_resources_in_parallel() {
                // GIVEN
                let mut applier = Applier::new(0);

                // WHEN
                let first = applier.admit(1, 1, entry(1, write(&[1])));
                let second = applier.admit(2, 1, entry(2, write(&[2])));

                // THEN
                assert_eq!(first, vec![apply(1)]);
                assert_eq!(second, vec![apply(2)]);
                assert_eq!(applier.admitted(), 2);
                assert_eq!(applier.watermark(), 0);
            }

            #[test]
            fn admit_should_run_conflicting_entries_in_commit_order() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));

                // WHEN
                let waiting = applier.admit(2, 1, entry(2, write(&[1])));
                let ready = applier.complete(1);

                // THEN
                assert!(waiting.is_empty());
                assert_eq!(ready, vec![apply(2)]);
                assert_eq!(applier.watermark(), 1);
            }

            #[test]
            fn admit_noop_should_complete_at_once() {
                // GIVEN
                let mut applier = Applier::<u64, u64>::new(3);

                // WHEN
                let ready = applier.admit(4, 1, None);

                // THEN
                assert!(ready.is_empty());
                assert_eq!(applier.watermark(), 4);
                assert!(applier.is_idle());
            }

            #[test]
            fn admit_noop_after_a_barrier_should_wait_for_it() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, Access::Barrier));

                // WHEN
                applier.admit(2, 1, None);
                let waiting = applier.watermark();
                let ready = applier.complete(1);

                // THEN
                assert_eq!(waiting, 0);
                assert!(ready.is_empty());
                assert_eq!(applier.watermark(), 2);
            }

            #[test]
            fn admit_should_ignore_entries_already_admitted() {
                // GIVEN
                let mut applier = Applier::new(5);

                // WHEN
                let ready = applier.admit(5, 1, entry(5, write(&[1])));

                // THEN
                assert!(ready.is_empty());
                assert!(applier.is_idle());
            }

            #[test]
            fn admit_while_paused_should_park_the_tasks() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.pause();

                // WHEN
                let ready = applier.admit(1, 1, entry(1, write(&[1])));

                // THEN
                assert!(ready.is_empty());
                assert!(applier.is_idle());
                assert_eq!(applier.resume(), vec![apply(1)]);
                assert!(!applier.is_idle());
            }
        }

        mod complete {
            use super::*;

            #[test]
            fn complete_should_advance_the_watermark_over_the_finished_prefix() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.admit(2, 1, entry(2, write(&[2])));
                applier.admit(3, 1, entry(3, write(&[3])));

                // WHEN
                applier.complete(2);
                let out_of_order = applier.watermark();
                applier.complete(1);

                // THEN
                assert_eq!(out_of_order, 0);
                assert_eq!(applier.watermark(), 2);
                applier.complete(3);
                assert_eq!(applier.watermark(), 3);
                assert!(applier.is_idle());
            }

            #[test]
            fn complete_of_a_task_not_running_should_hand_out_nothing() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.admit(2, 1, entry(2, write(&[1])));
                applier.complete(1);

                // WHEN
                let again = applier.complete(1);
                let unknown = applier.complete(7);

                // THEN
                assert!(again.is_empty());
                assert!(unknown.is_empty());
                assert_eq!(applier.watermark(), 1);
            }
        }

        mod fault {
            use super::*;

            #[test]
            fn fault_should_report_each_resource_once() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1, 2])));

                // WHEN
                applier.fault(1, 1, vec![1, 2, 1]);
                let faults = applier.take_faults();

                // THEN
                assert_eq!(faults, vec![fault(1, 1), fault(2, 1)]);
                assert!(applier.is_faulted(&1));
                assert!(applier.is_faulted(&2));
                assert!(applier.is_idle());
            }

            #[test]
            fn fault_should_hold_the_watermark_and_the_later_entries_of_the_resource() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.admit(2, 1, entry(2, write(&[1])));

                // WHEN
                applier.fault(1, 1, vec![1]);
                let faults = applier.take_faults();
                let other = applier.admit(3, 1, entry(3, write(&[2])));

                // THEN
                assert_eq!(faults, vec![fault(1, 1)]);
                assert_eq!(other, vec![apply(3)]);
                applier.complete(3);
                assert_eq!(applier.watermark(), 0);
                assert!(applier.is_idle());
            }

            #[test]
            fn fault_should_make_later_readers_of_the_resource_wait() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, read(&[1])));
                applier.fault(1, 1, vec![1]);

                // WHEN
                let reader = applier.admit(2, 1, entry(2, read(&[1])));

                // THEN
                assert!(reader.is_empty());
                assert_eq!(applier.installed(&1, 0, 0), vec![apply(1)]);
                assert_eq!(applier.complete(1), vec![apply(2)]);
            }

            #[test]
            fn fault_naming_no_resource_should_fault_every_resource_of_the_entry() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, access(&[1], &[2])));

                // WHEN
                applier.fault(1, 1, vec![]);

                // THEN
                assert_eq!(applier.take_faults(), vec![fault(1, 1), fault(2, 1)]);
                assert!(!applier.take_needs_snapshot());
            }

            #[test]
            fn fault_naming_no_resource_of_a_barrier_should_need_a_snapshot() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, Access::Barrier));

                // WHEN
                applier.fault(1, 1, vec![]);

                // THEN
                assert!(applier.take_faults().is_empty());
                assert!(applier.take_needs_snapshot());
                assert_eq!(applier.watermark(), 0);
            }

            #[test]
            fn fault_of_a_task_not_running_should_report_nothing() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.complete(1);

                // WHEN
                applier.fault(1, 1, vec![1]);
                let faults = applier.take_faults();

                // THEN
                assert!(faults.is_empty());
                assert!(!applier.is_faulted(&1));
                assert_eq!(applier.watermark(), 1);
            }

            #[test]
            fn fault_of_an_already_faulted_resource_should_not_report_it() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.admit(2, 1, entry(2, read(&[2])));
                applier.fault(1, 1, vec![1]);
                applier.take_faults();

                // WHEN
                applier.fault(2, 2, vec![1]);
                let faults = applier.take_faults();

                // THEN
                assert!(faults.is_empty());
                assert_eq!(applier.installed(&1, 0, 0), vec![apply(1), apply(2)]);
            }
        }

        mod abandon {
            use super::*;

            #[test]
            fn abandon_should_end_the_faulted_entries_of_the_resources_and_then_run_the_held_ones()
            {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1, 2])));
                applier.admit(2, 1, entry(2, write(&[3])));
                applier.admit(3, 1, entry(3, write(&[1])));
                applier.fault(1, 1, vec![1, 2]);
                applier.fault(2, 2, vec![3]);

                // WHEN
                let abandoned = applier.abandon(&[1, 2], false);
                let held = applier.complete(1);

                // THEN
                assert_eq!(abandoned, vec![Task::Abandon { index: 1, data: 1 }]);
                assert_eq!(held, vec![apply(3)]);
                assert!(applier.is_faulted(&3));
                assert!(!applier.is_faulted(&1));
            }

            #[test]
            fn abandon_should_release_the_holds_of_the_resources() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.diverge(vec![1]);
                applier.admit(1, 1, entry(1, write(&[1])));

                // WHEN
                let released = applier.abandon(&[1], false);

                // THEN
                assert_eq!(released, vec![apply(1)]);
                assert!(!applier.is_faulted(&1));
            }

            #[test]
            fn abandon_of_a_resource_held_and_faulted_should_release_both() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.diverge(vec![1]);
                applier.admit(2, 1, entry(2, write(&[1])));
                applier.fault(1, 1, vec![1]);

                // WHEN
                let abandoned = applier.abandon(&[1], false);
                let held = applier.complete(1);

                // THEN
                assert_eq!(abandoned, vec![Task::Abandon { index: 1, data: 1 }]);
                assert_eq!(held, vec![apply(2)]);
                assert!(applier.faults().is_empty());
            }

            #[test]
            fn abandon_of_other_resources_should_end_nothing() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.fault(1, 1, vec![1]);

                // WHEN
                let abandoned = applier.abandon(&[2], false);

                // THEN
                assert!(abandoned.is_empty());
                assert!(applier.is_faulted(&1));
            }

            #[test]
            fn abandon_should_drop_the_unreported_faults_of_the_resources() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.admit(2, 1, entry(2, write(&[2])));
                applier.fault(1, 1, vec![1]);
                applier.fault(2, 2, vec![2]);

                // WHEN
                applier.abandon(&[1], false);

                // THEN
                assert_eq!(applier.take_faults(), vec![fault(2, 2)]);
            }

            #[test]
            fn abandon_with_the_snapshot_should_end_every_faulted_entry_and_hold() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, Access::Barrier));
                applier.fault(1, 1, vec![]);
                applier.diverge(vec![2]);
                applier.admit(2, 1, entry(2, write(&[2])));

                // WHEN
                let abandoned = applier.abandon(&[], true);
                let held = applier.complete(1);

                // THEN
                assert_eq!(abandoned, vec![Task::Abandon { index: 1, data: 1 }]);
                assert_eq!(held, vec![apply(2)]);
                assert!(applier.faults().is_empty());
                assert!(applier.take_faults().is_empty());
                assert!(!applier.take_needs_snapshot());
            }
        }

        mod diverge {
            use super::*;

            #[test]
            fn diverge_should_hold_the_later_entries_until_the_resource_is_installed() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.complete(1);
                applier.diverge(vec![1]);
                let held = applier.admit(2, 1, entry(2, write(&[1])));
                let other = applier.admit(3, 1, entry(3, write(&[2])));
                let faults = applier.take_faults();

                // WHEN
                let released = applier.installed(&1, 1, 1);

                // THEN
                assert!(held.is_empty());
                assert_eq!(other, vec![apply(3)]);
                assert_eq!(faults, vec![fault(1, 2)]);
                assert_eq!(released, vec![apply(2)]);
                assert!(!applier.is_faulted(&1));
            }

            #[test]
            fn diverge_should_resync_the_resource_past_the_admitted_entries() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.admit(2, 1, entry(2, write(&[1])));
                applier.complete(1);
                applier.complete(2);

                // WHEN
                applier.diverge(vec![1]);

                // THEN
                assert_eq!(applier.take_faults(), vec![fault(1, 3)]);
            }

            #[test]
            fn diverge_should_hold_after_a_running_writer() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.diverge(vec![1]);
                let held = applier.admit(2, 1, entry(2, write(&[1])));

                // WHEN
                let completed = applier.complete(1);

                // THEN
                assert!(held.is_empty());
                assert!(completed.is_empty());
                assert_eq!(applier.installed(&1, 1, 1), vec![apply(2)]);
            }

            #[test]
            fn diverge_should_wait_for_every_resource_of_the_hold() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.diverge(vec![1, 2]);
                applier.admit(1, 1, entry(1, write(&[1])));

                // WHEN
                let first = applier.installed(&2, 0, 0);
                let second = applier.installed(&1, 0, 0);

                // THEN
                assert!(first.is_empty());
                assert_eq!(second, vec![apply(1)]);
            }

            #[test]
            fn diverge_of_a_faulted_resource_should_report_it_again_from_the_later_index() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.fault(1, 1, vec![1]);
                applier.take_faults();

                // WHEN
                applier.diverge(vec![1, 2]);
                applier.diverge(vec![1]);

                // THEN
                assert_eq!(applier.take_faults(), vec![fault(1, 2), fault(2, 2)]);
                assert_eq!(applier.faults().get(&1), Some(&2));
            }

            #[test]
            fn diverge_of_a_resource_reported_but_not_taken_should_report_only_the_later_index() {
                // GIVEN
                let mut applier = Applier::<u64, u64>::new(0);
                applier.diverge(vec![1]);
                applier.admit(1, 1, None);

                // WHEN
                applier.diverge(vec![1]);

                // THEN
                assert_eq!(applier.take_faults(), vec![fault(1, 2)]);
            }

            #[test]
            fn diverge_of_an_entry_without_resources_should_need_a_snapshot() {
                // GIVEN
                let mut applier = Applier::<u64, u64>::new(0);

                // WHEN
                applier.diverge(vec![]);

                // THEN
                assert!(applier.take_needs_snapshot());
                assert!(applier.take_faults().is_empty());
            }
        }

        mod installed {
            use super::*;

            #[test]
            fn installed_should_rerun_the_faulted_entry_and_then_the_held_ones() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.admit(2, 1, entry(2, write(&[1])));
                applier.fault(1, 1, vec![1]);

                // WHEN
                let rerun = applier.installed(&1, 0, 0);
                let held = applier.complete(1);

                // THEN
                assert_eq!(rerun, vec![apply(1)]);
                assert_eq!(held, vec![apply(2)]);
                assert!(!applier.is_faulted(&1));
                assert_eq!(applier.watermark(), 1);
            }

            #[test]
            fn installed_should_keep_a_hold_behind_a_faulted_writer_until_it_finished() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.diverge(vec![1]);
                applier.admit(2, 1, entry(2, write(&[1])));
                applier.fault(1, 1, vec![1]);

                // WHEN
                let rerun = applier.installed(&1, 1, 0);
                let held = applier.complete(1);

                // THEN
                assert_eq!(rerun, vec![apply(1)]);
                assert_eq!(held, vec![apply(2)]);
            }

            #[test]
            fn installed_should_wait_for_every_faulted_resource_of_the_entry() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1, 2])));
                applier.fault(1, 1, vec![1, 2]);

                // WHEN
                let first = applier.installed(&1, 0, 0);
                let second = applier.installed(&2, 0, 0);

                // THEN
                assert!(first.is_empty());
                assert_eq!(second, vec![apply(1)]);
            }

            #[test]
            fn installed_should_fault_the_writes_of_a_held_entry_reading_it_below_the_stamp() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.fault(1, 1, vec![1]);
                applier.take_faults();
                applier.admit(2, 1, entry(2, access(&[1], &[2])));
                applier.admit(3, 1, entry(3, write(&[1])));

                // WHEN
                let rerun = applier.installed(&1, 3, 3);
                let held = applier.complete(1);
                let tainted = applier.take_faults();
                let resynced = applier.installed(&2, 3, 3);
                let after = applier.complete(2);

                // THEN
                assert_eq!(rerun, vec![apply(1)]);
                assert!(held.is_empty());
                assert_eq!(tainted, vec![fault(2, 2)]);
                assert_eq!(resynced, vec![apply(2)]);
                assert_eq!(after, vec![apply(3)]);
            }

            #[test]
            fn installed_should_run_a_held_entry_above_the_stamp() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.fault(1, 1, vec![1]);
                applier.admit(2, 1, entry(2, access(&[1], &[2])));

                // WHEN
                applier.installed(&1, 1, 1);
                let held = applier.complete(1);

                // THEN
                assert_eq!(held, vec![apply(2)]);
            }

            #[test]
            fn installed_should_fault_a_later_admitted_entry_below_the_stamp() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.fault(1, 1, vec![1]);
                applier.take_faults();
                applier.installed(&1, 5, 5);
                applier.complete(1);

                // WHEN
                let covered = applier.admit(2, 1, entry(2, write(&[1])));
                let below = applier.admit(3, 1, entry(3, access(&[1], &[2])));
                let held = applier.complete(2);

                // THEN
                assert_eq!(covered, vec![apply(2)]);
                assert!(below.is_empty());
                assert!(held.is_empty());
                assert_eq!(applier.take_faults(), vec![fault(2, 3)]);
            }

            #[test]
            fn installed_should_need_a_snapshot_for_a_held_barrier_below_the_stamp() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.fault(1, 1, vec![1]);
                applier.admit(2, 1, entry(2, Access::Barrier));

                // WHEN
                applier.installed(&1, 2, 2);
                let held = applier.complete(1);

                // THEN
                assert!(held.is_empty());
                assert!(applier.take_needs_snapshot());
                assert!(!applier.take_needs_snapshot());
            }

            #[test]
            fn installed_below_a_later_hold_should_release_only_the_earlier_and_keep_the_fault() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.complete(1);
                applier.diverge(vec![1]);
                applier.admit(2, 1, entry(2, write(&[1])));
                applier.admit(3, 1, None);
                applier.diverge(vec![1]);
                applier.admit(4, 1, entry(4, write(&[1])));
                applier.take_faults();

                // WHEN
                let released = applier.installed(&1, 2, 1);
                let completed = applier.complete(2);
                let faulted = applier.is_faulted(&1);
                let resynced = applier.installed(&1, 3, 2);

                // THEN
                assert_eq!(released, vec![apply(2)]);
                assert!(completed.is_empty());
                assert!(faulted);
                assert_eq!(resynced, vec![apply(4)]);
                assert!(!applier.is_faulted(&1));
            }

            #[test]
            fn installed_past_every_hold_should_release_them_all() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.complete(1);
                applier.diverge(vec![1]);
                applier.admit(2, 1, entry(2, write(&[1])));
                applier.diverge(vec![1]);

                // WHEN
                let released = applier.installed(&1, 2, 1);

                // THEN
                assert_eq!(released, vec![apply(2)]);
                assert!(!applier.is_faulted(&1));
            }

            #[test]
            fn installed_of_a_healthy_resource_should_do_nothing() {
                // GIVEN
                let mut applier = Applier::<u64, u64>::new(0);

                // WHEN
                let ready = applier.installed(&1, 0, 0);

                // THEN
                assert!(ready.is_empty());
            }
        }

        mod stage {
            use super::*;

            #[test]
            fn stage_should_hold_the_resource_after_its_earlier_writers() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));

                // WHEN
                let waiting = applier.stage(1, 1);
                let writer = applier.admit(2, 1, entry(2, write(&[1])));
                let ready = applier.complete(1);

                // THEN
                assert_eq!(waiting, Some(vec![]));
                assert!(writer.is_empty());
                assert_eq!(
                    ready,
                    vec![Task::Stage {
                        key: HOLD_KEYS,
                        resource: 1,
                        admitted: 1
                    }]
                );
                assert_eq!(applier.staged(HOLD_KEYS), vec![apply(2)]);
            }

            #[test]
            fn stage_should_wait_until_the_entries_before_since_were_admitted() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[2])));

                // WHEN
                let waiting = applier.stage(1, 3);
                let ready = applier.admit(2, 1, entry(2, write(&[2])));

                // THEN
                assert_eq!(waiting, Some(vec![]));
                assert_eq!(
                    ready,
                    vec![Task::Stage {
                        key: HOLD_KEYS,
                        resource: 1,
                        admitted: 2
                    }]
                );
            }

            #[test]
            fn stage_of_a_faulted_resource_should_refuse() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.fault(1, 1, vec![1]);

                // WHEN
                let staged = applier.stage(1, 1);

                // THEN
                assert_eq!(staged, None);
            }
        }

        mod staged {
            use super::*;

            #[test]
            fn staged_should_not_move_the_watermark() {
                // GIVEN
                let mut applier = Applier::<u64, u64>::new(4);
                let ready = applier.stage(1, 1).unwrap();

                // WHEN
                let released = applier.staged(HOLD_KEYS);

                // THEN
                assert_eq!(ready.len(), 1);
                assert!(released.is_empty());
                assert_eq!(applier.watermark(), 4);
                assert!(applier.is_idle());
            }

            #[test]
            fn staged_of_a_stage_not_running_should_hand_out_nothing() {
                // GIVEN
                let mut applier = Applier::<u64, u64>::new(4);

                // WHEN
                let released = applier.staged(HOLD_KEYS);

                // THEN
                assert!(released.is_empty());
                assert!(applier.is_idle());
            }
        }

        mod reset {
            use super::*;

            #[test]
            fn reset_should_start_over_at_the_installed_index() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.admit(2, 1, entry(2, write(&[1])));
                applier.fault(1, 1, vec![1]);
                applier.pause();

                // WHEN
                let dropped = applier.reset(10);

                // THEN
                assert!(dropped.is_empty());
                assert_eq!(applier.watermark(), 10);
                assert_eq!(applier.admitted(), 10);
                assert!(!applier.is_faulted(&1));
                assert!(applier.resume().is_empty());
                assert_eq!(
                    applier.admit(11, 1, entry(11, write(&[1]))),
                    vec![apply(11)]
                );
            }

            #[test]
            fn reset_should_return_the_dropped_stages() {
                // GIVEN
                let mut applier = Applier::new(0);
                applier.admit(1, 1, entry(1, write(&[1])));
                applier.stage(1, 1);
                applier.stage(2, 5);
                applier.pause();
                applier.stage(3, 1);
                applier.admit(2, 1, entry(2, write(&[4])));

                // WHEN
                let dropped = applier.reset(10);

                // THEN
                assert_eq!(dropped, vec![1, 2, 3]);
                assert!(applier.resume().is_empty());
            }
        }
    }
}
