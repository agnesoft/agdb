//! The runtime of a cluster node: it drives the pure raft with real time, storage and network.
//!
//! `Node::start` validates the config, reads the ids of the log and returns a cheap handle with the
//! future that runs the node. The host spawns the future, ideally on a runtime of its own so that a
//! busy host does not delay the timers, and must call `shutdown` to stop it: dropping the handles
//! does not end the node. A leader of several nodes first hands its leadership over to a current
//! follower and stops once another node took it or a term timeout passed, or at once without such a
//! follower. The committed proposals not yet applied then fail with `ResultUnknown`, the others in
//! the log with `Interrupted` as they may still commit, the rest with `Shutdown`, and the future
//! resolves once the writer, the apply workers and every blocking task finished, so the host may
//! reopen the log and the state machine.
//!
//! - `propose` resolves on the leader once the entry is committed and applied there, with its index
//!   and output. It fails with `NotLeader` naming the leader if known, `NoMajority` when the leader
//!   has not heard a majority within the term timeout, `TooLarge` for an entry larger than an
//!   append, `Busy` while too many bytes wait to be applied, or `LeadershipLost` when the entry
//!   may or may not commit. `ResultUnknown` means the entry committed but its output is lost on
//!   this node: it was skipped by its stamp, faulted here and was resynced, arrived with an
//!   installed snapshot, or the node stopped before applying it.
//! - `handle` is the cluster route of the host: it takes a message of a peer and gives the reply,
//!   nothing once the node stopped. `receiving` tells it a message of `from` in `term` is still
//!   arriving, so a follower keeps hearing its leader during a long append.
//! - `status` watches the role, term, leader, commit and applied index of the node and, on the
//!   leader, the progress of every follower, e.g. to forward requests to the leader.
//!
//! Inside, one task owns the raft and steps it on every inbox event and timer deadline, then
//! carries out its effects: log writes go to the single writer, committed entries to the applier
//! and requests to the peers through the transport, each bounded by the rpc timeout. A follower
//! fetches an offered snapshot from the leader through the transport as one stream, steps every
//! chunk into the raft and reads on only once it is stored; the fetch ends when no data arrives
//! within the rpc timeout or the raft takes no more. The log store,
//! the state machine and the staging run on blocking threads; the writer and `parallelism` apply
//! workers live as long as the node. The entries no longer in memory, for a lagging follower or for
//! the replay after a restart, are read from the store in batches of an append; a replay retries a
//! failing read three times a heartbeat apart, one that still cannot read them or finds them
//! missing needs a snapshot, a leader steps down for it, and reads them again a heartbeat later. A
//! panicking apply is a local fault and a panicking task answers as failed. Every append
//! carries the outcomes of the leader's applied entries, which a follower reconciles with its own,
//! see `reconciler`. A leader abandoning its faults ends them in the applier once the abandon
//! commits, the other nodes, and the leader itself after a restart, resync the resources it names
//! when they admit it, but those a replay from the store finds stamped past it; a copy from before
//! their latest hold leaves the resource faulted for a later one. The leader stages snapshots under
//! ids unique across leaders: its term in the high 32 bits and a counter in the low 32 bits.

use crate::cluster::accepted_log::AcceptedLog;
use crate::cluster::accepted_log::Read;
use crate::cluster::applier::Applier;
use crate::cluster::applier::Task;
use crate::cluster::config::Config;
use crate::cluster::log_store::Data;
use crate::cluster::log_store::LogOp;
use crate::cluster::log_store::LogStore;
use crate::cluster::log_store::StoreError;
use crate::cluster::log_store::sized_ids;
use crate::cluster::message::Abandon;
use crate::cluster::message::Body;
use crate::cluster::message::Chunk;
use crate::cluster::message::Entry;
use crate::cluster::message::Message;
use crate::cluster::message::Outcomes;
use crate::cluster::message::Payload;
use crate::cluster::message::Reply;
use crate::cluster::message::ReplyBody;
use crate::cluster::message::ResourceMeta;
use crate::cluster::message::SnapshotMeta;
use crate::cluster::raft::ClusterError;
use crate::cluster::raft::ControlKind;
use crate::cluster::raft::Effect;
use crate::cluster::raft::Input;
use crate::cluster::raft::Outbound;
use crate::cluster::raft::Raft;
use crate::cluster::raft::Role;
use crate::cluster::raft::StagedResource;
use crate::cluster::raft::StagedSnapshot;
use crate::cluster::raft::Status;
use crate::cluster::raft::StreamError;
use crate::cluster::raft::Target;
use crate::cluster::raft::Vote;
use crate::cluster::reconciler::Kind;
use crate::cluster::reconciler::Reconciler;
use crate::cluster::snapshot::Frames;
use crate::cluster::snapshot::Staging;
use crate::cluster::snapshot::checksum;
use crate::cluster::state_machine::Access;
use crate::cluster::state_machine::Outcome;
use crate::cluster::state_machine::StateMachine;
use crate::cluster::transport::Transport;
use crate::cluster::writer;
use crate::cluster::writer::Job;
use crate::cluster::writer::Written;
use agdb::AgdbSerialize;
use agplatform::Clock;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::sync::watch;
use tokio::task::JoinSet;

const MAX_BATCH: usize = 256;
const FETCH_BUFFER: usize = 16;
const READ_RETRIES: u32 = 3;

pub type Proposal<O> = Result<(u64, O), ClusterError>;

type Waiter<O> = oneshot::Sender<Proposal<O>>;

#[derive(Clone, Debug, PartialEq)]
pub struct NodeError(pub String);

pub struct Parts<M, L, S, X, C> {
    pub config: Config,
    pub clock: C,
    pub log: L,
    pub machine: Arc<M>,
    pub staging: Arc<S>,
    pub transport: Arc<X>,
    pub parallelism: usize,
}

enum Event<T, R, O> {
    Propose {
        data: T,
        done: Waiter<O>,
    },
    Message {
        message: Message<T, R>,
        reply: oneshot::Sender<Reply<R>>,
    },
    Receiving {
        from: u64,
        term: u64,
    },
    Written(Written),
    Replied {
        peer: u64,
        result: Result<Reply<R>, StreamError>,
    },
    Answered {
        peer: u64,
        kind: ControlKind,
        term: u64,
        result: Result<Reply<R>, StreamError>,
    },
    FetchedChunk {
        fetch: u64,
        chunk: Chunk,
        reply: oneshot::Sender<Reply<R>>,
    },
    FetchEnded {
        fetch: u64,
    },
    ChunkStored {
        id: u64,
        target: Target<R>,
        ok: bool,
    },
    Applied {
        index: u64,
        data: Arc<T>,
        outcome: Outcome<R, O>,
    },
    SnapshotStaged(Option<StagedSnapshot>),
    Refetch,
    ResourceStaged {
        key: u64,
        resource: R,
        staged: Option<StagedResource>,
    },
    Installed {
        meta: SnapshotMeta,
        ok: bool,
    },
    ResourceInstalled {
        meta: ResourceMeta<R>,
        ok: bool,
    },
    Fetched(Result<Vec<Entry<T, R>>, StoreError>),
    HoldLog {
        hold: bool,
        done: oneshot::Sender<bool>,
    },
    Shutdown,
}

pub struct Node<T, R, O> {
    inbox: mpsc::UnboundedSender<Event<T, R, O>>,
    status: watch::Receiver<Status<R>>,
}

impl<T, R, O> Clone for Node<T, R, O> {
    fn clone(&self) -> Self {
        Self {
            inbox: self.inbox.clone(),
            status: self.status.clone(),
        }
    }
}

impl<T: Data, R: crate::cluster::log_store::Key, O: Send + 'static> Node<T, R, O> {
    pub fn start<M, L, S, X, C>(
        parts: Parts<M, L, S, X, C>,
    ) -> Result<(Self, impl Future<Output = ()> + Send + 'static), NodeError>
    where
        M: StateMachine<T, Resource = R, Output = O>,
        L: LogStore<T, R>,
        S: Staging,
        X: Transport<T, R>,
        C: Clock + 'static,
    {
        let (inbox, events) = mpsc::unbounded_channel();
        let (jobs, jobs_rx) = mpsc::unbounded_channel();
        let (applies, applies_rx) = std::sync::mpsc::channel();
        let runner = Runner::new(parts, inbox.clone(), jobs, applies)?;
        let status = runner.status.subscribe();
        Ok((
            Self { inbox, status },
            runner.run(events, jobs_rx, applies_rx),
        ))
    }

    pub async fn propose(&self, data: T) -> Proposal<O> {
        let (done, result) = oneshot::channel();

        if self.inbox.send(Event::Propose { data, done }).is_err() {
            return Err(ClusterError::Shutdown);
        }

        result.await.unwrap_or(Err(ClusterError::Interrupted))
    }

    pub fn receiving(&self, from: u64, term: u64) {
        let _ = self.inbox.send(Event::Receiving { from, term });
    }

    pub async fn handle(&self, message: Message<T, R>) -> Option<Reply<R>> {
        let (reply, result) = oneshot::channel();
        self.inbox.send(Event::Message { message, reply }).ok()?;
        result.await.ok()
    }

    pub fn status(&self) -> watch::Receiver<Status<R>> {
        self.status.clone()
    }

    pub async fn hold_log(&self, hold: bool) -> bool {
        let (done, held) = oneshot::channel();
        self.inbox.send(Event::HoldLog { hold, done }).is_ok() && held.await.unwrap_or(false)
    }

    pub fn shutdown(&self) {
        let _ = self.inbox.send(Event::Shutdown);
    }
}

struct Report<T, R, O> {
    inbox: mpsc::UnboundedSender<Event<T, R, O>>,
    failed: Option<Event<T, R, O>>,
}

impl<T, R, O> Report<T, R, O> {
    fn new(inbox: mpsc::UnboundedSender<Event<T, R, O>>, failed: Event<T, R, O>) -> Self {
        Self {
            inbox,
            failed: Some(failed),
        }
    }

    fn send(mut self, event: Event<T, R, O>) {
        self.failed = None;
        let _ = self.inbox.send(event);
    }
}

impl<T, R, O> Drop for Report<T, R, O> {
    fn drop(&mut self) {
        if let Some(failed) = self.failed.take() {
            let _ = self.inbox.send(failed);
        }
    }
}

fn panicked() -> StreamError {
    StreamError::Unreachable("the request panicked".to_string())
}

struct Reading(Arc<AtomicBool>);

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy)]
enum Run {
    Apply,
    Abandon,
}

fn next_apply<T>(
    applies: &std::sync::Mutex<std::sync::mpsc::Receiver<(u64, Arc<T>, Run)>>,
) -> Option<(u64, Arc<T>, Run)> {
    applies
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .recv()
        .ok()
}

struct Fetching {
    fetch: u64,
    offset: u64,
    idle: std::time::Duration,
    max: u64,
}

/// Streams the snapshot from the peer into the raft chunk by chunk until a chunk is not taken,
/// the stream ends, fails or brings no data within `idle`, or `cancelled` fires or is dropped.
async fn fetch<T: Data, R: crate::cluster::log_store::Key, O, C: Clock, F: Future>(
    request: impl FnOnce(mpsc::Sender<Vec<u8>>) -> F,
    clock: C,
    inbox: mpsc::UnboundedSender<Event<T, R, O>>,
    fetching: Fetching,
    mut cancelled: oneshot::Receiver<()>,
) {
    let Fetching {
        fetch,
        offset,
        idle,
        max,
    } = fetching;
    let (sink, mut received) = mpsc::channel(FETCH_BUFFER);
    let request = request(sink);
    tokio::pin!(request);
    let mut requested = false;
    let mut frames = Frames::new(max);
    let mut next = offset;

    loop {
        let data = tokio::select! {
            biased;
            _ = &mut cancelled => return,
            _ = &mut request, if !requested => {
                requested = true;
                continue;
            }
            data = clock.timeout(idle, received.recv()) => data,
        };
        let Some(Some(data)) = data else {
            return;
        };
        frames.push(&data);

        loop {
            let chunk = match frames.next() {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(_) => return,
            };
            let end = next + chunk.data.len() as u64;
            let (reply, replied) = oneshot::channel();

            if inbox
                .send(Event::FetchedChunk {
                    fetch,
                    chunk,
                    reply,
                })
                .is_err()
            {
                return;
            }

            let replied = tokio::select! {
                biased;
                _ = &mut cancelled => return,
                replied = replied => replied,
            };

            match replied {
                Ok(reply) if reply.body == ReplyBody::Received { offset: end } => next = end,
                _ => return,
            }
        }
    }
}

struct Runner<T: Data, M: StateMachine<T>, L, S, X, C> {
    raft: Raft<T, M::Resource>,
    config: Config,
    clock: C,
    log: L,
    machine: Arc<M>,
    staging: Arc<S>,
    transport: Arc<X>,
    parallelism: usize,
    jobs: mpsc::UnboundedSender<Job<T, M::Resource>>,
    applies: std::sync::mpsc::Sender<(u64, Arc<T>, Run)>,
    inbox: mpsc::UnboundedSender<Event<T, M::Resource, M::Output>>,
    status: watch::Sender<Status<M::Resource>>,
    inputs: VecDeque<Input<T, M::Resource>>,
    accepted: AcceptedLog<T, M::Resource>,
    applier: Applier<Arc<T>, M::Resource>,
    reconciler: Reconciler<M::Resource>,
    proposals: BTreeMap<u64, Waiter<M::Output>>,
    waiters: BTreeMap<u64, Waiter<M::Output>>,
    incoming: BTreeMap<u64, oneshot::Sender<Reply<M::Resource>>>,
    next_id: u64,
    next_stage: u64,
    ready: VecDeque<Task<Arc<T>, M::Resource>>,
    running: usize,
    reported: u64,
    install: Option<SnapshotMeta>,
    installing: bool,
    log_held: bool,
    resource_installs: usize,
    taken: BTreeSet<u64>,
    fetching: bool,
    refetching: bool,
    read_failures: u32,
    reading: Vec<Arc<AtomicBool>>,
    leaving: Option<Instant>,
    committed: u64,
    fetches: BTreeMap<u64, oneshot::Sender<()>>,
    tasks: JoinSet<()>,
    network: JoinSet<()>,
    leaderless: Leaderless,
}

impl<T, M, L, S, X, C> Runner<T, M, L, S, X, C>
where
    T: Data,
    M: StateMachine<T>,
    L: LogStore<T, M::Resource>,
    S: Staging,
    X: Transport<T, M::Resource>,
    C: Clock + 'static,
{
    fn new(
        parts: Parts<M, L, S, X, C>,
        inbox: mpsc::UnboundedSender<Event<T, M::Resource, M::Output>>,
        jobs: mpsc::UnboundedSender<Job<T, M::Resource>>,
        applies: std::sync::mpsc::Sender<(u64, Arc<T>, Run)>,
    ) -> Result<Self, NodeError> {
        parts.config.validate().map_err(|e| NodeError(e.0))?;
        let log = &parts.log;
        let (state, ids) = log
            .state()
            .and_then(|state| sized_ids(log, &state).map(|ids| (state, ids)))
            .map_err(|e| NodeError(format!("{e:?}")))?;
        let raft = Raft::new(parts.config.clone(), state, &ids, parts.clock.instant());
        let window = parts.config.max_append_size;
        let size = parts.config.size;

        Ok(Self {
            accepted: AcceptedLog::new(
                state.first,
                state.last.index,
                window,
                parts.config.max_pending_bytes,
            ),
            applier: Applier::new(state.first.index),
            reconciler: Reconciler::new(
                state.first.index,
                usize::try_from(parts.config.max_log_entries).unwrap_or(usize::MAX),
            ),
            status: watch::Sender::new(raft.status()),
            raft,
            config: parts.config,
            clock: parts.clock,
            log: parts.log,
            machine: parts.machine,
            staging: parts.staging,
            transport: parts.transport,
            parallelism: parts.parallelism.max(1),
            jobs,
            applies,
            inbox,
            inputs: VecDeque::new(),
            proposals: BTreeMap::new(),
            waiters: BTreeMap::new(),
            incoming: BTreeMap::new(),
            next_id: 0,
            next_stage: 0,
            ready: VecDeque::new(),
            running: 0,
            reported: state.first.index,
            install: None,
            installing: false,
            log_held: false,
            resource_installs: 0,
            taken: BTreeSet::new(),
            fetching: false,
            refetching: false,
            read_failures: 0,
            reading: (0..size).map(|_| Arc::default()).collect(),
            leaving: None,
            committed: state.first.index,
            fetches: BTreeMap::new(),
            tasks: JoinSet::new(),
            network: JoinSet::new(),
            leaderless: Leaderless::default(),
        })
    }

    async fn run(
        mut self,
        mut events: mpsc::UnboundedReceiver<Event<T, M::Resource, M::Output>>,
        jobs: mpsc::UnboundedReceiver<Job<T, M::Resource>>,
        applies: std::sync::mpsc::Receiver<(u64, Arc<T>, Run)>,
    ) {
        let store = self.log.clone();
        let reports = self.inbox.clone();
        let writer = tokio::task::spawn_blocking(move || {
            writer::run(store, jobs, |written| {
                let _ = reports.send(Event::Written(written));
            });
        });
        let applies = Arc::new(std::sync::Mutex::new(applies));

        let mut workers = vec![];

        for _ in 0..self.parallelism {
            let applies = applies.clone();
            let machine = self.machine.clone();
            let inbox = self.inbox.clone();
            workers.push(tokio::task::spawn_blocking(move || {
                while let Some((index, data, run)) = next_apply(&applies) {
                    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| match run {
                        Run::Apply => machine.apply(index, &data),
                        Run::Abandon => machine.abandon(index, &data),
                    }))
                    .unwrap_or(Outcome::Fault(vec![]));
                    let _ = inbox.send(Event::Applied {
                        index,
                        data,
                        outcome,
                    });
                }
            }));
        }

        loop {
            let deadline = self
                .raft
                .next_deadline()
                .into_iter()
                .chain(self.leaving)
                .min();
            let sleep = self.clock.clone();
            let timer = async move {
                match deadline {
                    Some(deadline) => sleep.sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            };

            let next = tokio::select! {
                Some(event) = events.recv() => Some(event),
                () = timer => {
                    self.step(Input::Tick);
                    None
                }
            };

            if !self.batch(next, &mut events) || self.left() {
                self.stop();
                break;
            }

            while self.tasks.try_join_next().is_some() {}
            while self.network.try_join_next().is_some() {}
            self.publish();
        }

        let mut tasks = std::mem::take(&mut self.tasks);
        drop(self);
        while tasks.join_next().await.is_some() {}
        let _ = writer.await;

        for worker in workers {
            let _ = worker.await;
        }
    }

    fn batch(
        &mut self,
        mut next: Option<Event<T, M::Resource, M::Output>>,
        events: &mut mpsc::UnboundedReceiver<Event<T, M::Resource, M::Output>>,
    ) -> bool {
        let mut handled = 0;

        while let Some(event) = next.take() {
            if !self.event(event) {
                return false;
            }

            handled += 1;

            if handled < MAX_BATCH {
                next = events.try_recv().ok();
            }
        }

        true
    }

    fn stop(&mut self) {
        for (index, waiter) in std::mem::take(&mut self.waiters) {
            let _ = waiter.send(Err(if index <= self.committed {
                ClusterError::ResultUnknown { index }
            } else {
                ClusterError::Interrupted
            }));
        }
    }

    fn publish(&mut self) {
        let status = self.raft.status();
        self.leaderless.track(self.clock.instant(), &status);
        self.status.send_if_modified(|current| {
            let changed = *current != status;

            if changed {
                log_change(current, &status);
                *current = status;
            }

            changed
        });
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn stage_id(&mut self) -> u64 {
        self.next_stage += 1;
        (self.raft.term() << 32) | (self.next_stage & 0xFFFF_FFFF)
    }

    fn event(&mut self, event: Event<T, M::Resource, M::Output>) -> bool {
        match event {
            Event::Propose { data, done } => {
                let id = self.id();
                self.proposals.insert(id, done);
                self.step(Input::Propose { id, data });
            }
            Event::Message { message, reply } => {
                if let Body::Append { outcomes, .. } = &message.body
                    && message.term >= self.raft.term()
                {
                    self.reconcile(outcomes);
                }

                let id = self.id();
                self.incoming.insert(id, reply);
                self.step(Input::Message { id, message });
            }
            Event::Receiving { from, term } => self.step(Input::Receiving { from, term }),
            Event::Written(Written::Persisted { job }) => self.step(Input::Persisted { job }),
            Event::Written(Written::Failed {
                epoch, recovered, ..
            }) => {
                if let Some(recovered) = &recovered {
                    let (first, last) = (recovered.state.first, recovered.state.last.index);
                    self.accepted = AcceptedLog::new(
                        first,
                        last,
                        self.config.max_append_size,
                        self.config.max_pending_bytes,
                    );
                }

                self.step(Input::WriteFailed { epoch, recovered });
                let last = self.raft.last().index;
                self.accepted.apply(&[LogOp::Truncate { after: last }]);
            }
            Event::Replied { peer, result } => {
                if let Ok(reply) = &result {
                    self.reconciler.acked(peer, reply.reconciled);
                }

                self.step(Input::Replied { peer, result })
            }
            Event::Answered {
                peer,
                kind,
                term,
                result,
            } => self.step(Input::Answered {
                peer,
                kind,
                term,
                result,
            }),
            Event::FetchedChunk {
                fetch,
                chunk,
                reply,
            } => {
                let id = self.id();
                self.incoming.insert(id, reply);
                self.step(Input::Fetched { id, fetch, chunk });
            }
            Event::FetchEnded { fetch } => {
                self.fetches.remove(&fetch);
                self.step(Input::FetchEnded { fetch });
            }
            Event::ChunkStored { id, target, ok } => {
                self.step(Input::ChunkStored { id, target, ok })
            }
            Event::Applied {
                index,
                data,
                outcome,
            } => {
                self.running -= 1;
                let kind = match &outcome {
                    Outcome::Done(_) => Some(Kind::Done),
                    Outcome::Failed(_) => Some(Kind::Failed),
                    Outcome::Skipped => Some(Kind::Unknown),
                    Outcome::Fault(_) => None,
                };

                if let Some(kind) = kind {
                    let writes = match self.machine.access(&data) {
                        Access::Resources { write, .. } => write,
                        Access::Barrier => vec![],
                    };
                    self.reconciler.record(index, kind, writes);
                }

                let tasks = match outcome {
                    Outcome::Done(output) | Outcome::Failed(output) => {
                        self.resolve(index, Ok((index, output)));
                        self.applier.complete(index)
                    }
                    Outcome::Fault(resources) => {
                        self.applier.fault(index, data, resources);
                        vec![]
                    }
                    Outcome::Skipped => {
                        self.resolve(index, Err(ClusterError::ResultUnknown { index }));
                        self.applier.complete(index)
                    }
                };
                self.schedule(tasks);
                self.commit();
                self.step_queued();
            }
            Event::SnapshotStaged(staged) => self.step(Input::SnapshotStaged { staged }),
            Event::ResourceStaged {
                key,
                resource,
                staged,
            } => {
                self.running -= 1;
                self.inputs
                    .push_back(Input::ResourceStaged { resource, staged });
                let tasks = self.applier.staged(key);
                self.schedule(tasks);
                self.step_queued();
            }
            Event::Installed { meta, ok } => self.installed(meta, ok),
            Event::ResourceInstalled { meta, ok } => {
                self.resource_installs -= 1;
                self.remove_staged(meta.id);

                if ok {
                    let tasks = self
                        .applier
                        .installed(&meta.resource, meta.admitted, meta.stamp);
                    self.schedule(tasks);
                    self.commit();
                }

                let ok = ok && !self.applier.is_faulted(&meta.resource);
                self.step(Input::ResourceInstalled {
                    resource: meta.resource,
                    ok,
                });
            }
            Event::Fetched(entries) => {
                self.fetching = false;

                match entries {
                    Ok(entries) => {
                        self.read_failures = 0;
                        self.admit(entries.into_iter().map(|entry| {
                            let size = entry.serialized_size();
                            (
                                entry.index,
                                size,
                                entry.payload.map(Arc::new),
                                entry.abandons,
                            )
                        }));
                        self.commit();
                    }
                    Err(StoreError::Storage(_)) if self.read_failures < READ_RETRIES => {
                        self.read_failures += 1;
                        self.refetch();
                    }
                    Err(_) => {
                        self.read_failures = 0;
                        self.step(Input::LogUnreadable);
                        self.refetch();
                    }
                }
            }
            Event::Refetch => {
                self.refetching = false;
                self.commit();
            }
            Event::HoldLog { hold, done } => {
                let accepted = !hold || !self.installing;
                if accepted {
                    self.log_held = hold;
                    self.step(Input::HoldLog { hold });
                }
                let _ = done.send(accepted);
            }
            Event::Shutdown => {
                if self.leaving.is_some() || !self.raft.is_leader() || self.config.size == 1 {
                    return false;
                }

                self.step(Input::HandOver);

                if !self.raft.is_handing_over(self.clock.instant()) {
                    return false;
                }

                self.leaving = Some(self.clock.instant() + self.config.term_timeout);
            }
        }

        self.accepted
            .release(self.applier.admitted(), self.raft.durable());
        self.report_faults();
        self.report_applied();
        self.try_install();
        true
    }

    fn left(&self) -> bool {
        self.leaving.is_some_and(|at| {
            !self.raft.is_leader() && self.incoming.is_empty() || self.clock.instant() >= at
        })
    }

    fn resolve(&mut self, index: u64, result: Proposal<M::Output>) {
        if let Some(waiter) = self.waiters.remove(&index) {
            let _ = waiter.send(result);
        }
    }

    fn reconcile(&mut self, outcomes: &Outcomes) {
        let applied = self.applier.watermark();

        for (_, writes) in self.reconciler.reconcile(outcomes, applied) {
            self.applier.diverge(writes);
        }
    }

    fn report_faults(&mut self) {
        let faults = self.applier.take_faults();
        self.inputs
            .extend(faults.into_iter().map(|fault| Input::Faulted { fault }));

        if self.applier.take_needs_snapshot() {
            self.inputs.push_back(Input::NeedsSnapshot);
        }

        self.step_queued();
    }

    fn report_applied(&mut self) {
        let applied = self.applier.watermark();

        if applied != self.reported {
            self.reported = applied;
            self.step(Input::Applied { index: applied });
        }
    }

    fn step(&mut self, input: Input<T, M::Resource>) {
        self.inputs.push_back(input);
        self.step_queued();
    }

    fn step_queued(&mut self) {
        while let Some(input) = self.inputs.pop_front() {
            let mut out = vec![];
            self.raft.step(self.clock.instant(), input, &mut out);

            for effect in out {
                self.effect(effect);
            }
        }
    }

    fn effect(&mut self, effect: Effect<T, M::Resource>) {
        match effect {
            Effect::Write { job, epoch, ops } => {
                self.accepted.apply(&ops);
                let _ = self.jobs.send(Job::Write { job, epoch, ops });
            }
            Effect::Send { peer, outbound } => self.send(peer, outbound),
            Effect::Control {
                peer,
                kind,
                message,
            } => {
                let term = message.term;
                let request = self.request(peer, message);
                let report = Report::new(
                    self.inbox.clone(),
                    Event::Answered {
                        peer,
                        kind,
                        term,
                        result: Err(panicked()),
                    },
                );
                self.network.spawn(async move {
                    let result = request.await;
                    report.send(Event::Answered {
                        peer,
                        kind,
                        term,
                        result,
                    });
                });
            }
            Effect::Reply { id, mut reply } => {
                reply.reconciled = self.reconciler.reconciled();
                let _ = self.incoming.remove(&id).map(|sender| sender.send(reply));
            }
            Effect::Proposed { id, index } => {
                let waiter = self.proposals.remove(&id);
                self.waiters.extend(waiter.map(|waiter| (index, waiter)));
            }
            Effect::Refused { id, error } => {
                let _ = self
                    .proposals
                    .remove(&id)
                    .map(|waiter| waiter.send(Err(error)));
            }
            Effect::Commit { index } => {
                self.committed = self.committed.max(index);
                self.commit();
            }
            Effect::Abandon { after } => {
                for (_, waiter) in self.waiters.split_off(&(after + 1)) {
                    let _ = waiter.send(Err(ClusterError::LeadershipLost));
                }
            }
            Effect::Fetch {
                fetch,
                peer,
                target,
                offset,
            } => {
                let (cancel, cancelled) = oneshot::channel();
                self.fetches.insert(fetch, cancel);
                let fetching = Fetching {
                    fetch,
                    offset,
                    idle: self.config.rpc_timeout,
                    max: self.config.max_frame_size(),
                };
                let transport = self.transport.clone();
                let id = target.id();
                let task = self::fetch(
                    move |sink| async move { transport.fetch(peer, id, offset, sink).await },
                    self.clock.clone(),
                    self.inbox.clone(),
                    fetching,
                    cancelled,
                );
                let report = Report::new(self.inbox.clone(), Event::FetchEnded { fetch });
                self.network.spawn(async move {
                    task.await;
                    report.send(Event::FetchEnded { fetch });
                });
            }
            Effect::CancelFetch { fetch } => {
                self.fetches.remove(&fetch);
            }
            Effect::StoreChunk { id, target, chunk } => {
                let staging = self.staging.clone();
                let report = Report::new(
                    self.inbox.clone(),
                    Event::ChunkStored {
                        id,
                        target: target.clone(),
                        ok: false,
                    },
                );
                self.tasks.spawn_blocking(move || {
                    let ok = checksum(&chunk.data) == chunk.crc
                        && staging
                            .receive(target.id(), chunk.offset, &chunk.data)
                            .unwrap_or(false);
                    report.send(Event::ChunkStored { id, target, ok });
                });
            }
            Effect::StageSnapshot { upto } => {
                let id = self.stage_id();
                let index = self.applier.watermark().min(upto);
                let machine = self.machine.clone();
                let staging = self.staging.clone();
                let report = Report::new(self.inbox.clone(), Event::SnapshotStaged(None));
                self.tasks.spawn_blocking(move || {
                    let staged = staging
                        .create(id)
                        .ok()
                        .filter(|path| machine.snapshot(path).is_ok())
                        .and_then(|_| staging.size(id).ok())
                        .map(|size| StagedSnapshot { id, index, size });
                    report.send(Event::SnapshotStaged(staged));
                });
            }
            Effect::StageResource { resource, since } => {
                match self.applier.stage(resource.clone(), since) {
                    Some(tasks) => self.schedule(tasks),
                    None => self.inputs.push_back(Self::unstaged(resource)),
                }
            }
            Effect::Install { meta } => {
                self.applier.pause();
                self.install = Some(meta);
            }
            Effect::RemoveStaged { id } => self.remove_staged(id),
            Effect::AbandonFaults {
                index,
                resources,
                snapshot,
            } => {
                self.taken.insert(index);
                let tasks = self.applier.abandon(&resources, snapshot);
                self.schedule(tasks);
                self.commit();
            }
            Effect::InstallResource { meta } => {
                self.resource_installs += 1;
                let machine = self.machine.clone();
                let staging = self.staging.clone();
                let report = Report::new(
                    self.inbox.clone(),
                    Event::ResourceInstalled {
                        meta: meta.clone(),
                        ok: false,
                    },
                );
                self.tasks.spawn_blocking(move || {
                    let ok = staging
                        .open(meta.id)
                        .is_ok_and(|path| machine.install_resource(&meta.resource, &path).is_ok());
                    report.send(Event::ResourceInstalled { meta, ok });
                });
            }
        }
    }

    fn request(
        &self,
        peer: u64,
        message: Message<T, M::Resource>,
    ) -> impl Future<Output = Result<Reply<M::Resource>, StreamError>> + Send + 'static {
        let transport = self.transport.clone();
        let clock = self.clock.clone();
        let timeout = self.config.rpc_timeout;

        async move {
            clock
                .timeout(timeout, transport.send(peer, message))
                .await
                .unwrap_or(Err(StreamError::Timeout))
        }
    }

    fn send(&mut self, peer: u64, outbound: Outbound<M::Resource>) {
        let (term, target) = match outbound {
            Outbound::Append {
                term,
                prev,
                from,
                to,
                commit,
                max,
            } => {
                let (hash, index) = (self.config.hash, self.config.index);
                let outcomes = self.reconciler.report(peer, self.applier.watermark());
                let view = self.raft.view();
                let message = move |entries| Message {
                    hash,
                    from: index,
                    to: peer,
                    term,
                    body: Body::Append {
                        prev,
                        entries,
                        commit,
                        outcomes,
                        view,
                    },
                };

                match self.accepted.entries(from, to, max) {
                    Read::Memory(entries) => {
                        let message = message(entries);
                        self.spawn_stream(peer, async move { Ok(message) });
                    }
                    Read::Store { to } => {
                        let reading = &self.reading[peer as usize];

                        if reading.swap(true, Ordering::AcqRel) {
                            let sleep = self.clock.sleep(self.config.heartbeat_interval);
                            self.spawn_stream(peer, async move {
                                sleep.await;
                                Ok(message(vec![]))
                            });
                        } else {
                            let reading = Reading(reading.clone());
                            let log = self.log.clone();
                            let entries = self.blocking(move || {
                                let _reading = reading;
                                log.entries(from, to, max)
                            });
                            let (clock, timeout) = (self.clock.clone(), self.config.rpc_timeout);
                            self.spawn_stream(peer, async move {
                                match clock.timeout(timeout, entries).await {
                                    Some(Ok(Ok(entries)))
                                        if entries
                                            .first()
                                            .is_some_and(|entry| entry.index == from) =>
                                    {
                                        Ok(message(entries))
                                    }
                                    None => Ok(message(vec![])),
                                    _ => Err(StreamError::Unreachable(format!(
                                        "the log at {from} is unreadable"
                                    ))),
                                }
                            });
                        }
                    }
                    Read::Compacted => self.inputs.push_back(Input::Replied {
                        peer,
                        result: Err(StreamError::Compacted),
                    }),
                }

                return;
            }
            Outbound::Offer { term, target } => (term, target),
        };

        let (hash, from) = (self.config.hash, self.config.index);
        let body = match target {
            Target::Snapshot(meta) => Body::Snapshot { meta },
            Target::Resource(meta) => Body::Resource { meta },
        };
        let message = Message {
            hash,
            from,
            to: peer,
            term,
            body,
        };
        self.spawn_stream(peer, async move { Ok(message) });
    }

    fn blocking<V: Send + 'static>(
        &mut self,
        read: impl FnOnce() -> V + Send + 'static,
    ) -> oneshot::Receiver<V> {
        let (sender, receiver) = oneshot::channel();
        self.tasks.spawn_blocking(move || {
            let _ = sender.send(read());
        });
        receiver
    }

    fn spawn_stream(
        &mut self,
        peer: u64,
        message: impl Future<Output = Result<Message<T, M::Resource>, StreamError>> + Send + 'static,
    ) {
        let transport = self.transport.clone();
        let clock = self.clock.clone();
        let config = self.config.clone();
        let report = Report::new(
            self.inbox.clone(),
            Event::Replied {
                peer,
                result: Err(panicked()),
            },
        );

        self.network.spawn(async move {
            let result = match message.await {
                Ok(message) => clock
                    .timeout(
                        config.stream_timeout(message.serialized_size()),
                        transport.send(peer, message),
                    )
                    .await
                    .unwrap_or(Err(StreamError::Timeout)),
                Err(error) => Err(error),
            };
            report.send(Event::Replied { peer, result });
        });
    }

    fn commit(&mut self) {
        let room = self
            .config
            .max_pending_bytes
            .saturating_sub(self.applier.held());

        if self.fetching || self.refetching || room == 0 {
            return;
        }

        let from = self.applier.admitted() + 1;

        match self.accepted.range(from, self.committed, room) {
            Read::Store { to } => self.fetch(from, to, room),
            read => self.admit(read.memory().unwrap_or_default()),
        }
    }

    fn admit(
        &mut self,
        entries: impl IntoIterator<Item = (u64, u64, Payload<Arc<T>>, Vec<Abandon<M::Resource>>)>,
    ) {
        let mut tasks = vec![];

        for (index, size, payload, abandons) in entries {
            if index <= self.applier.admitted() {
                continue;
            }

            match payload {
                Payload::Noop => tasks.extend(self.applier.admit(index, size, None)),
                Payload::Data(data) => {
                    let access = self.machine.access(&data);
                    tasks.extend(self.applier.admit(index, size, Some((access, data))));
                }
            }

            if !self.taken.remove(&index) {
                for abandon in abandons {
                    self.abandoned(abandon);
                }
            }
        }

        self.schedule(tasks);
    }

    fn abandoned(&mut self, abandon: Abandon<M::Resource>) {
        if abandon.snapshot {
            self.applier.diverge(vec![]);
        }

        if !abandon.resources.is_empty() {
            self.applier.diverge(abandon.resources);
        }
    }

    fn fetch(&mut self, from: u64, to: u64, room: u64) {
        self.fetching = true;
        let log = self.log.clone();
        let machine = self.machine.clone();
        let max = self.config.max_append_size.min(room);
        let report = Report::new(
            self.inbox.clone(),
            Event::Fetched(Err(StoreError::Storage("the fetch panicked".to_string()))),
        );
        self.tasks.spawn_blocking(move || {
            let entries = log.entries(from, to, max).and_then(|entries| {
                if entries.first().is_some_and(|entry| entry.index == from) {
                    Ok(Self::unsynced(&*machine, entries))
                } else {
                    Err(StoreError::Invalid(format!("the log has no entry {from}")))
                }
            });
            report.send(Event::Fetched(entries));
        });
    }

    fn unsynced(
        machine: &M,
        mut entries: Vec<Entry<T, M::Resource>>,
    ) -> Vec<Entry<T, M::Resource>> {
        for entry in &mut entries {
            let index = entry.index;

            for abandon in &mut entry.abandons {
                abandon
                    .resources
                    .retain(|r| !machine.stamp(r).is_ok_and(|stamp| stamp > index));
            }
        }

        entries
    }

    fn refetch(&mut self) {
        self.refetching = true;
        let sleep = self.clock.sleep(self.config.heartbeat_interval);
        let report = Report::new(self.inbox.clone(), Event::Refetch);
        self.tasks.spawn(async move {
            sleep.await;
            report.send(Event::Refetch);
        });
    }

    fn schedule(&mut self, tasks: Vec<Task<Arc<T>, M::Resource>>) {
        self.ready.extend(tasks);

        while self.running < self.parallelism
            && let Some(task) = self.ready.pop_front()
        {
            self.running += 1;

            match task {
                Task::Apply { index, data } => {
                    let _ = self.applies.send((index, data, Run::Apply));
                }
                Task::Abandon { index, data } => {
                    let _ = self.applies.send((index, data, Run::Abandon));
                }
                Task::Stage {
                    key,
                    resource,
                    admitted,
                } => {
                    let machine = self.machine.clone();
                    let report = Report::new(
                        self.inbox.clone(),
                        Event::ResourceStaged {
                            key,
                            resource: resource.clone(),
                            staged: None,
                        },
                    );
                    let id = self.stage_id();
                    let staging = self.staging.clone();
                    self.tasks.spawn_blocking(move || {
                        let staged = staging
                            .create(id)
                            .ok()
                            .and_then(|path| machine.snapshot_resource(&resource, &path).ok())
                            .and_then(|stamp| {
                                staging.size(id).ok().map(|size| StagedResource {
                                    id,
                                    stamp,
                                    size,
                                    admitted,
                                })
                            });
                        report.send(Event::ResourceStaged {
                            key,
                            resource,
                            staged,
                        });
                    });
                }
            }
        }
    }

    fn try_install(&mut self) {
        if self.log_held
            || self.installing
            || !self.applier.is_idle()
            || self.resource_installs > 0
            || self.fetching
        {
            return;
        }

        let Some(meta) = self.install.take() else {
            return;
        };
        self.installing = true;

        let (held, held_rx) = oneshot::channel();
        let (release, release_rx) = oneshot::channel::<()>();
        let _ = self.jobs.send(Job::Hold {
            held,
            release: release_rx,
        });
        let machine = self.machine.clone();
        let staging = self.staging.clone();
        let log = self.log.clone();
        let inbox = self.inbox.clone();

        let (id, last) = (meta.id, meta.last);

        self.tasks.spawn(async move {
            let ok = held_rx.await.is_ok()
                && tokio::task::spawn_blocking(move || {
                    staging.open(id).is_ok_and(|path| {
                        machine.install(&path).is_ok()
                            && log.write(&[LogOp::Reset { to: last }]).is_ok()
                    })
                })
                .await
                .unwrap_or(false);
            drop(release);
            let _ = inbox.send(Event::Installed { meta, ok });
        });
    }

    fn installed(&mut self, meta: SnapshotMeta, ok: bool) {
        self.installing = false;
        self.remove_staged(meta.id);

        if ok {
            let last = meta.last;
            self.committed = self.committed.max(last.index);
            self.accepted.apply(&[LogOp::Reset { to: last }]);
            self.reported = last.index;

            let dropped = self.applier.reset(last.index);
            self.reconciler.reset(last.index);
            self.taken = self.taken.split_off(&(last.index + 1));
            self.inputs.extend(dropped.into_iter().map(Self::unstaged));

            let resolved = self.waiters.split_off(&(last.index + 1));

            for (index, waiter) in std::mem::replace(&mut self.waiters, resolved) {
                let _ = waiter.send(Err(ClusterError::ResultUnknown { index }));
            }
        }

        let tasks = self.applier.resume();
        self.schedule(tasks);
        self.step(Input::Installed {
            last: ok.then_some(meta.last),
        });
    }

    fn unstaged(resource: M::Resource) -> Input<T, M::Resource> {
        Input::ResourceStaged {
            resource,
            staged: None,
        }
    }

    fn remove_staged(&mut self, id: u64) {
        let staging = self.staging.clone();
        self.tasks.spawn_blocking(move || {
            let _ = staging.remove(id);
        });
    }
}

/// Reports a node without a leader every `LEADERLESS_REPORT` once it has none for that long.
#[derive(Default)]
struct Leaderless {
    since: Option<Instant>,
    reported: Option<Instant>,
}

const LEADERLESS_REPORT: std::time::Duration = std::time::Duration::from_secs(10);

impl Leaderless {
    fn track<R>(&mut self, now: Instant, status: &Status<R>) {
        if status.leader.is_some() {
            *self = Self::default();
            return;
        }

        let since = *self.since.get_or_insert(now);
        let due = |at: Instant| now.saturating_duration_since(at) >= LEADERLESS_REPORT;

        if due(since) && self.reported.is_none_or(due) {
            self.reported = Some(now);
            crate::warn!(
                "Cluster node {}: no leader for {} s, {} of term {}, {}",
                status.index,
                now.saturating_duration_since(since).as_secs(),
                role_name(status.role),
                status.term,
                status
                    .vote
                    .map_or("no vote requests".to_string(), |vote| format!(
                        "last {}",
                        vote_text(vote)
                    ))
            );
        }
    }
}

/// Logs the changes of the role, term or leader of the node and each vote it answered.
fn log_change<R>(old: &Status<R>, new: &Status<R>) {
    if (old.role, old.term, old.leader) != (new.role, new.term, new.leader) {
        crate::info!(
            "Cluster node {}: {} of term {}{}",
            new.index,
            role_name(new.role),
            new.term,
            new.leader
                .map_or(String::new(), |leader| format!(", leader {leader}"))
        );
    }

    if let Some(vote) = new.vote.filter(|vote| old.vote != Some(*vote)) {
        crate::info!("Cluster node {}: {}", new.index, vote_text(vote));
    }
}

pub(crate) fn role_name(role: Role) -> &'static str {
    match role {
        Role::Follower => "follower",
        Role::PreCandidate => "pre-candidate",
        Role::Candidate => "candidate",
        Role::Leader => "leader",
    }
}

pub(crate) fn vote_text(vote: Vote) -> String {
    format!(
        "{} the {} of node {} for term {}{}",
        if vote.refused.is_some() {
            "refused"
        } else {
            "granted"
        },
        if vote.pre { "pre-vote" } else { "vote" },
        vote.from,
        vote.term,
        vote.refused
            .map_or(String::new(), |reason| format!(": {reason}"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::log_store::LogState;
    use crate::cluster::message::LogId;
    use crate::cluster::raft::Role;
    use crate::cluster::snapshot::FsStaging;
    use crate::cluster::snapshot::SnapshotError;
    use crate::cluster::snapshot::serve;
    use crate::cluster::testing::Gate;
    use crate::cluster::testing::TestLog;
    use crate::cluster::testing::TestMachine;
    use agplatform::ClockImpl;
    use agplatform::TestClock;
    use agplatform::test_platform::TestPlatform;
    use futures::StreamExt;
    use std::collections::BTreeMap;
    use std::collections::BTreeSet;
    use std::sync::Mutex;
    use std::time::Duration;

    type TestNode = Node<u64, u64, usize>;

    const MS: Duration = Duration::from_millis(1);

    #[derive(Clone, Default)]
    struct GatedLog {
        log: TestLog<u64, u64>,
        gate: Arc<Gate>,
        entries: Arc<Gate>,
        readable: Arc<Mutex<Option<usize>>>,
        failures: Arc<Mutex<Option<usize>>>,
        missing: Arc<Mutex<bool>>,
        reads: Arc<Mutex<usize>>,
    }

    impl GatedLog {
        fn readable(&self, reads: Option<usize>) {
            *self.readable.lock().unwrap() = reads;
        }

        fn flaky(&self, reads: usize, failures: usize) {
            *self.failures.lock().unwrap() = Some(failures);
            self.readable(Some(reads));
        }

        fn reads(&self) -> usize {
            *self.reads.lock().unwrap()
        }

        fn read(&self) -> Result<(), StoreError> {
            *self.reads.lock().unwrap() += 1;

            let mut readable = self.readable.lock().unwrap();

            match readable.as_mut() {
                Some(0) => {
                    let mut failures = self.failures.lock().unwrap();

                    if let Some(left) = failures.as_mut() {
                        *left -= 1;

                        if *left == 0 {
                            *failures = None;
                            *readable = None;
                        }
                    }

                    Err(StoreError::Storage("unreadable".to_string()))
                }
                Some(reads) => {
                    *reads -= 1;
                    Ok(())
                }
                None => Ok(()),
            }
        }
    }

    impl LogStore<u64, u64> for GatedLog {
        fn state(&self) -> Result<LogState, StoreError> {
            self.read()?;
            self.log.state()
        }

        fn entries(
            &self,
            from: u64,
            to: u64,
            max_size: u64,
        ) -> Result<Vec<Entry<u64, u64>>, StoreError> {
            self.entries.pass();
            self.read()?;

            if *self.missing.lock().unwrap() {
                return Ok(vec![]);
            }

            self.log.entries(from, to, max_size)
        }

        fn ids(
            &self,
            from: u64,
            to: u64,
        ) -> Result<Vec<crate::cluster::message::SizedId>, StoreError> {
            self.read()?;
            self.log.ids(from, to)
        }

        fn write(&self, ops: &[LogOp<u64, u64>]) -> Result<(), StoreError> {
            self.gate.pass();
            self.log.write(ops)
        }
    }

    struct TestStaging {
        staging: FsStaging<Arc<TestPlatform>>,
        fail_create: Mutex<bool>,
        fail_read: Mutex<bool>,
        fail_open: Mutex<bool>,
        removed: Mutex<Vec<u64>>,
    }

    impl TestStaging {
        fn new(platform: Arc<TestPlatform>) -> Self {
            Self {
                staging: FsStaging::new(platform, "/staging").unwrap(),
                fail_create: Mutex::default(),
                fail_read: Mutex::default(),
                fail_open: Mutex::default(),
                removed: Mutex::default(),
            }
        }

        fn fail(&self, create: bool, read: bool, open: bool) {
            *self.fail_create.lock().unwrap() = create;
            *self.fail_read.lock().unwrap() = read;
            *self.fail_open.lock().unwrap() = open;
        }

        fn check(fail: &Mutex<bool>) -> Result<(), SnapshotError> {
            if *fail.lock().unwrap() {
                return Err(SnapshotError("staging failed".to_string()));
            }

            Ok(())
        }
    }

    impl Staging for TestStaging {
        fn create(&self, id: u64) -> Result<std::path::PathBuf, SnapshotError> {
            Self::check(&self.fail_create)?;
            self.staging.create(id)
        }

        fn size(&self, id: u64) -> Result<u64, SnapshotError> {
            self.staging.size(id)
        }

        fn read(&self, id: u64, offset: u64, len: u64) -> Result<Vec<u8>, SnapshotError> {
            Self::check(&self.fail_read)?;
            self.staging.read(id, offset, len)
        }

        fn receive(&self, id: u64, offset: u64, data: &[u8]) -> Result<bool, SnapshotError> {
            self.staging.receive(id, offset, data)
        }

        fn open(&self, id: u64) -> Result<std::path::PathBuf, SnapshotError> {
            Self::check(&self.fail_open)?;
            self.staging.open(id)
        }

        fn remove(&self, id: u64) -> Result<(), SnapshotError> {
            self.removed.lock().unwrap().push(id);
            self.staging.remove(id)
        }
    }

    fn storage() -> (Arc<TestMachine>, Arc<TestStaging>) {
        let platform = Arc::new(TestPlatform::default());
        (
            Arc::new(TestMachine::new(platform.clone())),
            Arc::new(TestStaging::new(platform)),
        )
    }

    #[derive(Default)]
    struct Net {
        nodes: Mutex<Vec<Option<TestNode>>>,
        cut: Mutex<BTreeSet<(u64, u64)>>,
        blackholed: Mutex<BTreeSet<u64>>,
        oneway: Mutex<BTreeSet<(u64, u64)>>,
        mute: Mutex<BTreeSet<u64>>,
        panics: Mutex<BTreeSet<u64>>,
        slow: Mutex<BTreeMap<u64, (u64, TestClock)>>,
        stagings: Mutex<Vec<Arc<TestStaging>>>,
    }

    impl Net {
        fn node(&self, index: u64) -> Option<TestNode> {
            self.nodes.lock().unwrap()[index as usize].clone()
        }

        fn is_cut(&self, a: u64, b: u64) -> bool {
            self.cut.lock().unwrap().contains(&(a.min(b), a.max(b)))
        }

        fn is_blackholed(&self, a: u64, b: u64) -> bool {
            let blackholed = self.blackholed.lock().unwrap();
            blackholed.contains(&a) || blackholed.contains(&b)
        }
    }

    struct SimTransport {
        net: Arc<Net>,
        from: u64,
    }

    impl Transport<u64, u64> for SimTransport {
        fn send(
            &self,
            peer: u64,
            message: Message<u64, u64>,
        ) -> impl Future<Output = Result<Reply<u64>, StreamError>> + Send {
            let net = self.net.clone();
            let from = self.from;

            async move {
                let panic = net.panics.lock().unwrap().remove(&peer);
                assert!(!panic, "the transport panics");

                if net.is_cut(from, peer) {
                    return Err(StreamError::Unreachable("cut".to_string()));
                }

                if net.oneway.lock().unwrap().contains(&(from, peer)) {
                    return Err(StreamError::Unreachable("cut".to_string()));
                }

                if net.is_blackholed(from, peer) {
                    std::future::pending::<()>().await;
                }

                let slow = net.slow.lock().unwrap().get(&peer).cloned();

                if let Some((rate, clock)) = slow {
                    clock
                        .sleep(Duration::from_millis(
                            message.serialized_size() * 1000 / rate,
                        ))
                        .await;
                }

                let reply = match net.node(peer) {
                    Some(node) => node.handle(message).await,
                    None => None,
                };
                let reply = reply.ok_or_else(|| StreamError::Unreachable("down".to_string()))?;

                if net.mute.lock().unwrap().contains(&peer) {
                    std::future::pending::<()>().await;
                }

                Ok(reply)
            }
        }

        fn fetch(
            &self,
            peer: u64,
            id: u64,
            offset: u64,
            sink: mpsc::Sender<Vec<u8>>,
        ) -> impl Future<Output = Result<(), StreamError>> + Send {
            let net = self.net.clone();
            let from = self.from;

            async move {
                let reachable = || {
                    !net.is_cut(from, peer)
                        && !net.oneway.lock().unwrap().contains(&(peer, from))
                        && net.node(peer).is_some()
                };

                if !reachable() {
                    return Err(StreamError::Unreachable("cut".to_string()));
                }

                if net.is_blackholed(from, peer) {
                    std::future::pending::<()>().await;
                }

                let staging = net.stagings.lock().unwrap()[peer as usize].clone();
                let frames = serve(staging, id, offset, 64)
                    .await
                    .map_err(|e| StreamError::Unreachable(e.0))?;
                let mut frames = std::pin::pin!(frames);

                while let Some(frame) = frames.next().await {
                    let frame = frame.map_err(|e| StreamError::Unreachable(e.0))?;
                    let slow = net.slow.lock().unwrap().get(&from).cloned();

                    if let Some((rate, clock)) = slow {
                        clock
                            .sleep(Duration::from_millis(frame.len() as u64 * 1000 / rate))
                            .await;
                    }

                    if !reachable() {
                        return Err(StreamError::Unreachable("cut".to_string()));
                    }

                    if sink.send(frame).await.is_err() {
                        return Ok(());
                    }
                }

                Ok(())
            }
        }
    }

    #[derive(Clone, Copy)]
    struct Timings {
        heartbeat: Duration,
        term: Duration,
        factor: Duration,
        rpc: Duration,
    }

    const TEST_TIMINGS: Timings = Timings {
        heartbeat: Duration::from_millis(50),
        term: Duration::from_millis(300),
        factor: Duration::from_millis(50),
        rpc: Duration::from_millis(200),
    };

    struct Cluster {
        size: u64,
        timings: Timings,
        max_log_entries: u64,
        max_append_size: u64,
        max_log_bytes: u64,
        net: Arc<Net>,
        clock: TestClock,
        logs: Vec<GatedLog>,
        machines: Vec<Arc<TestMachine>>,
        stagings: Vec<Arc<TestStaging>>,
        runs: Mutex<Vec<Option<tokio::task::JoinHandle<()>>>>,
    }

    impl Cluster {
        fn new(size: u64) -> Self {
            Self::with_log_entries(size, 1000)
        }

        fn with_log_entries(size: u64, max_log_entries: u64) -> Self {
            Self::with_limits(size, max_log_entries, 4 * 1024 * 1024, 1 << 30)
        }

        fn with_limits(
            size: u64,
            max_log_entries: u64,
            max_append_size: u64,
            max_log_bytes: u64,
        ) -> Self {
            Self::with_timings(
                size,
                max_log_entries,
                max_append_size,
                max_log_bytes,
                TEST_TIMINGS,
            )
        }

        fn with_timings(
            size: u64,
            max_log_entries: u64,
            max_append_size: u64,
            max_log_bytes: u64,
            timings: Timings,
        ) -> Self {
            let (machines, stagings): (Vec<_>, Vec<_>) = (0..size).map(|_| storage()).unzip();
            let cluster = Self {
                size,
                timings,
                max_log_entries,
                max_append_size,
                max_log_bytes,
                net: Arc::new(Net {
                    nodes: Mutex::new(vec![None; size as usize]),
                    stagings: Mutex::new(stagings.clone()),
                    ..Default::default()
                }),
                clock: TestClock::new(),
                logs: (0..size).map(|_| GatedLog::default()).collect(),
                machines,
                stagings,
                runs: Mutex::new((0..size).map(|_| None).collect()),
            };

            for index in 0..size {
                cluster.start(index);
            }

            cluster
        }

        fn config(&self, index: u64) -> Config {
            let mut config = Config::new(index, self.size, 7);
            config.heartbeat_interval = self.timings.heartbeat;
            config.term_timeout = self.timings.term;
            config.election_factor = self.timings.factor;
            config.rpc_timeout = self.timings.rpc;
            config.min_throughput = 2000;
            config.hold_timeout = config.term_timeout;
            config.max_log_entries = self.max_log_entries;
            config.max_append_size = self.max_append_size;
            config.max_log_bytes = self.max_log_bytes;
            config.chunk_size = 64;
            config
        }

        fn start(&self, index: u64) {
            let parts = Parts {
                config: self.config(index),
                clock: self.clock.clone(),
                log: self.logs[index as usize].clone(),
                machine: self.machines[index as usize].clone(),
                staging: self.stagings[index as usize].clone(),
                transport: Arc::new(SimTransport {
                    net: self.net.clone(),
                    from: index,
                }),
                parallelism: 4,
            };
            let (node, run) = Node::start(parts).unwrap();
            self.runs.lock().unwrap()[index as usize] = Some(tokio::spawn(run));
            self.net.nodes.lock().unwrap()[index as usize] = Some(node);
        }

        fn stop(&self, index: u64) {
            self.net.nodes.lock().unwrap()[index as usize]
                .take()
                .expect("node is up")
                .shutdown();
        }

        fn wipe(&self, index: u64) {
            self.logs[index as usize].log.clear();
            self.machines[index as usize].clear();
        }

        fn node(&self, index: u64) -> TestNode {
            self.net.node(index).expect("node is up")
        }

        fn finished(&self, index: u64) -> bool {
            self.runs.lock().unwrap()[index as usize]
                .as_ref()
                .is_some_and(tokio::task::JoinHandle::is_finished)
        }

        fn up(&self) -> Vec<u64> {
            (0..self.size)
                .filter(|i| self.net.node(*i).is_some())
                .collect()
        }

        fn status(&self, index: u64) -> Status<u64> {
            self.node(index).status().borrow().clone()
        }

        fn leader(&self) -> Option<u64> {
            self.up()
                .into_iter()
                .filter(|i| self.status(*i).role == Role::Leader)
                .max_by_key(|i| self.status(*i).term)
        }

        fn cut(&self, a: u64, b: u64) {
            self.net.cut.lock().unwrap().insert((a.min(b), a.max(b)));
        }

        fn isolate(&self, index: u64) {
            for other in 0..self.size {
                if other != index {
                    self.cut(index, other);
                }
            }
        }

        async fn lag(&self, index: u64) {
            self.isolate(index);
            self.advance(self.config(index).term_timeout + 100 * MS)
                .await;
        }

        fn throttle(&self, peer: u64, bytes_per_second: u64) {
            self.net
                .slow
                .lock()
                .unwrap()
                .insert(peer, (bytes_per_second, self.clock.clone()));
        }

        fn heal(&self) {
            self.net.cut.lock().unwrap().clear();
            self.net.blackholed.lock().unwrap().clear();
            self.net.oneway.lock().unwrap().clear();
            self.net.mute.lock().unwrap().clear();
        }

        fn term(&self) -> u64 {
            self.up()
                .iter()
                .map(|i| self.status(*i).term)
                .max()
                .unwrap_or(0)
        }

        fn load(
            &self,
            data: impl IntoIterator<Item = u64>,
        ) -> Vec<tokio::task::JoinHandle<Proposal<usize>>> {
            let node = self.node(self.leader().expect("a leader"));

            data.into_iter()
                .map(|data| {
                    let node = node.clone();
                    tokio::spawn(async move { node.propose(data).await })
                })
                .collect()
        }

        async fn advance(&self, duration: Duration) {
            let steps = duration.as_millis() as u64;

            for step in 0..steps {
                self.clock.advance(MS);

                for _ in 0..30 {
                    tokio::task::yield_now().await;
                }

                if step % 10 == 0 {
                    ClockImpl.sleep(MS).await;
                }
            }
        }

        async fn until(&self, within: Duration, condition: impl Fn(&Self) -> bool) -> bool {
            let mut waited = Duration::ZERO;

            while !condition(self) && waited < within {
                self.advance(10 * MS).await;
                waited += 10 * MS;
            }

            condition(self)
        }

        async fn elect(&self) -> u64 {
            assert!(
                self.until(Duration::from_secs(5), |c| c.leader().is_some())
                    .await,
                "no leader"
            );
            self.leader().unwrap()
        }

        async fn propose(&self, index: u64, data: u64) -> Proposal<usize> {
            let node = self.node(index);
            let proposal = tokio::spawn(async move { node.propose(data).await });

            for _ in 0..1000 {
                if proposal.is_finished() {
                    break;
                }

                self.advance(MS).await;
            }

            assert!(proposal.is_finished(), "proposal of {data} is stuck");
            proposal.await.unwrap()
        }

        async fn propose_all(&self, data: impl IntoIterator<Item = u64>) {
            for data in data {
                let leader = self.elect().await;
                self.propose(leader, data).await.unwrap();
            }
        }

        fn converged(&self) -> bool {
            self.leader().is_some_and(|leader| {
                let expected = self.status(leader);
                let machine = self.machines[leader as usize].resources();

                self.up().iter().all(|i| {
                    let status = self.status(*i);
                    status.term == expected.term
                        && status.commit == expected.commit
                        && status.applied == expected.commit
                        && status.faults.is_empty()
                        && self.machines[*i as usize].resources() == machine
                })
            })
        }

        async fn converge(&self) {
            let converged = self.until(Duration::from_secs(10), |c| c.converged()).await;
            let nodes = self
                .up()
                .iter()
                .map(|i| (self.status(*i), self.machines[*i as usize].resources()))
                .collect::<Vec<_>>();
            assert!(converged, "not converged: {nodes:#?}");
        }

        fn applied(&self, index: u64) -> usize {
            self.machines[index as usize]
                .resources()
                .values()
                .map(|(_, entries)| entries.len())
                .sum()
        }
    }

    mod node {
        use super::*;

        mod start {
            use super::*;

            #[tokio::test]
            async fn start_of_an_invalid_config_should_fail() {
                // GIVEN
                let cluster = Cluster::new(1);
                let mut config = cluster.config(0);
                config.size = 0;
                let (machine, staging) = storage();
                let parts = Parts {
                    config,
                    clock: cluster.clock.clone(),
                    log: GatedLog::default(),
                    machine,
                    staging,
                    transport: Arc::new(SimTransport {
                        net: cluster.net.clone(),
                        from: 0,
                    }),
                    parallelism: 1,
                };

                // WHEN
                let result = TestNode::start(parts);

                // THEN
                assert_eq!(
                    result.err(),
                    Some(NodeError("size must be greater than 0".to_string()))
                );
            }

            #[tokio::test]
            async fn start_of_an_unreadable_log_should_fail() {
                // GIVEN
                let cluster = Cluster::new(1);
                cluster.stop(0);
                let mut results = vec![];

                for reads in 0..2 {
                    let log = GatedLog::default();
                    log.log
                        .write(&[LogOp::Append(crate::cluster::log_store::tests::entries(
                            1, 2, 1,
                        ))])
                        .unwrap();
                    log.readable(Some(reads));
                    let (machine, staging) = storage();
                    let parts = Parts {
                        config: cluster.config(0),
                        clock: cluster.clock.clone(),
                        log,
                        machine,
                        staging,
                        transport: Arc::new(SimTransport {
                            net: cluster.net.clone(),
                            from: 0,
                        }),
                        parallelism: 1,
                    };

                    // WHEN
                    results.push(TestNode::start(parts).err());
                }

                // THEN
                let error = NodeError("Storage(\"unreadable\")".to_string());
                assert_eq!(results, vec![Some(error.clone()), Some(error)]);
            }
        }

        mod shutdown {
            use super::*;

            #[tokio::test]
            async fn shutdown_should_interrupt_the_appended_proposals() {
                // GIVEN
                let cluster = Cluster::new(1);
                let leader = cluster.elect().await;
                cluster.logs[leader as usize].gate.hold(true);
                let node = cluster.node(leader);
                let proposal = tokio::spawn(async move { node.propose(1).await });
                cluster.advance(10 * MS).await;

                // WHEN
                cluster.stop(leader);
                let finished = cluster
                    .until(Duration::from_secs(1), |_| proposal.is_finished())
                    .await;
                cluster.logs[leader as usize].gate.hold(false);

                // THEN
                assert!(finished);
                assert_eq!(proposal.await.unwrap(), Err(ClusterError::Interrupted));
            }

            #[tokio::test]
            async fn shutdown_by_an_abort_should_interrupt_the_proposals() {
                // GIVEN
                let cluster = Cluster::new(1);
                let leader = cluster.elect().await;
                cluster.logs[leader as usize].gate.hold(true);
                let node = cluster.node(leader);
                let proposal = tokio::spawn(async move { node.propose(1).await });
                cluster.advance(10 * MS).await;

                // WHEN
                cluster.runs.lock().unwrap()[leader as usize]
                    .as_ref()
                    .expect("node runs")
                    .abort();
                let result = proposal.await.unwrap();
                cluster.logs[leader as usize].gate.hold(false);

                // THEN
                assert_eq!(result, Err(ClusterError::Interrupted));
            }

            #[tokio::test]
            async fn shutdown_should_report_the_committed_proposals_unknown() {
                // GIVEN
                let cluster = Cluster::new(1);
                let leader = cluster.elect().await;
                cluster.machines[leader as usize].applies.hold(true);
                let node = cluster.node(leader);
                let proposal = tokio::spawn(async move { node.propose(1).await });
                cluster.advance(10 * MS).await;

                // WHEN
                cluster.stop(leader);
                let finished = cluster
                    .until(Duration::from_secs(1), |_| proposal.is_finished())
                    .await;
                cluster.machines[leader as usize].applies.hold(false);

                // THEN
                assert!(finished);
                assert_eq!(
                    proposal.await.unwrap(),
                    Err(ClusterError::ResultUnknown { index: 2 })
                );
            }

            #[tokio::test]
            async fn shutdown_should_finish_the_run_after_the_log_writer() {
                // GIVEN
                let cluster = Cluster::new(1);
                let leader = cluster.elect().await;
                cluster.logs[leader as usize].gate.hold(true);
                let node = cluster.node(leader);
                let _proposal = tokio::spawn(async move { node.propose(1).await });
                cluster.advance(10 * MS).await;

                // WHEN
                cluster.stop(leader);
                cluster.advance(Duration::from_secs(1)).await;
                let early = cluster.finished(leader);
                cluster.logs[leader as usize].gate.hold(false);

                // THEN
                assert!(!early);
                assert!(
                    cluster
                        .until(Duration::from_secs(1), |c| c.finished(leader))
                        .await
                );
            }

            #[tokio::test]
            async fn shutdown_should_finish_the_run_after_the_applies() {
                // GIVEN
                let cluster = Cluster::new(1);
                let leader = cluster.elect().await;
                cluster.machines[leader as usize].applies.hold(true);
                let node = cluster.node(leader);
                let _proposal = tokio::spawn(async move { node.propose(1).await });
                cluster.advance(10 * MS).await;

                // WHEN
                cluster.stop(leader);
                cluster.advance(Duration::from_secs(1)).await;
                let early = cluster.finished(leader);
                cluster.machines[leader as usize].applies.hold(false);

                // THEN
                assert!(!early);
                assert!(
                    cluster
                        .until(Duration::from_secs(1), |c| c.finished(leader))
                        .await
                );
            }

            #[tokio::test]
            async fn shutdown_should_finish_the_run_after_an_install() {
                // GIVEN
                let cluster = Cluster::with_log_entries(3, 5);
                let leader = cluster.elect().await;
                let lagging = (leader + 1) % 3;
                cluster.lag(lagging).await;
                cluster.propose_all(0..30).await;
                cluster.machines[lagging as usize].installs.hold(true);
                cluster.heal();
                cluster.advance(Duration::from_secs(2)).await;

                // WHEN
                cluster.stop(lagging);
                cluster.advance(Duration::from_secs(1)).await;
                let early = cluster.finished(lagging);
                cluster.machines[lagging as usize].installs.hold(false);

                // THEN
                assert!(!early);
                assert!(
                    cluster
                        .until(Duration::from_secs(1), |c| c.finished(lagging))
                        .await
                );
            }
        }

        mod propose {
            use super::*;

            #[tokio::test]
            async fn propose_should_apply_on_every_node() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;

                // WHEN
                let first = cluster.propose(leader, 1).await;
                let second = cluster.propose(leader, 5).await;
                cluster.propose_all(2..20).await;

                // THEN
                assert!(matches!(first, Ok((_, 1))));
                assert!(matches!(second, Ok((_, 2))));
                cluster.converge().await;
                assert_eq!(cluster.applied(0), 20);
            }

            #[tokio::test]
            async fn propose_on_a_follower_should_name_the_leader() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;

                // WHEN
                let result = cluster.propose(follower, 1).await;

                // THEN
                assert_eq!(
                    result,
                    Err(ClusterError::NotLeader {
                        leader: Some(leader)
                    })
                );
            }

            #[tokio::test]
            async fn propose_after_shutdown_should_fail() {
                // GIVEN
                let cluster = Cluster::new(1);
                let node = cluster.node(0);
                cluster.stop(0);
                assert!(
                    cluster
                        .until(Duration::from_secs(1), |c| c.finished(0))
                        .await
                );

                // WHEN
                let result = node.propose(1).await;

                // THEN
                assert_eq!(result, Err(ClusterError::Shutdown));
            }

            #[tokio::test]
            async fn propose_of_an_isolated_leader_should_be_abandoned_when_it_steps_down() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                cluster.isolate(leader);
                let node = cluster.node(leader);
                let proposal = tokio::spawn(async move { node.propose(1).await });

                // WHEN
                assert!(
                    cluster
                        .until(Duration::from_secs(5), |c| c
                            .leader()
                            .is_some_and(|l| l != leader))
                        .await
                );
                cluster.heal();
                assert!(
                    cluster
                        .until(Duration::from_secs(5), |_| proposal.is_finished())
                        .await
                );

                // THEN
                assert_eq!(proposal.await.unwrap(), Err(ClusterError::LeadershipLost));
                cluster.converge().await;
                assert_eq!(cluster.applied(leader), 0);
            }
        }

        mod receiving {
            use super::*;

            #[tokio::test]
            async fn receiving_from_the_leader_should_keep_the_follower_following_it() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                let follower = (leader + 1) % 3;
                let term = cluster.status(follower).term;
                cluster.cut(leader, follower);

                // WHEN
                for _ in 0..20 {
                    cluster.node(follower).receiving(leader, term);
                    cluster.advance(50 * MS).await;
                }

                // THEN
                assert_eq!(cluster.status(follower).leader, Some(leader));
                assert_eq!(cluster.status(follower).term, term);
            }
        }

        mod handle {
            use super::*;

            #[tokio::test]
            async fn handle_after_shutdown_should_be_none() {
                // GIVEN
                let cluster = Cluster::new(1);
                let node = cluster.node(0);
                cluster.stop(0);
                cluster.advance(10 * MS).await;

                // WHEN
                let reply = node
                    .handle(Message {
                        hash: 7,
                        from: 1,
                        to: 0,
                        term: 1,
                        body: Body::PreVote {
                            last: LogId::default(),
                        },
                    })
                    .await;

                // THEN
                assert_eq!(reply, None);
            }
        }

        mod hold_log {
            use super::*;

            #[tokio::test]
            async fn hold_log_should_be_acknowledged_until_shutdown() {
                // GIVEN
                let cluster = Cluster::new(1);
                let node = cluster.node(0);

                // WHEN
                let held = node.hold_log(true).await;
                let released = node.hold_log(false).await;

                // THEN
                assert!(held);
                assert!(released);
                cluster.stop(0);
                cluster.advance(10 * MS).await;
                assert!(!node.hold_log(true).await);
            }
        }
    }

    mod fetch {
        use super::*;
        use crate::cluster::snapshot::frame;

        type TestEvent = Event<u64, u64, usize>;

        async fn scripted(frames: Vec<Vec<u8>>, hang: bool, sink: mpsc::Sender<Vec<u8>>) {
            for frame in frames {
                sink.send(frame).await.unwrap();
            }

            if hang {
                std::future::pending::<()>().await;
            }
        }

        fn chunk(offset: u64, data: &[u8]) -> Chunk {
            Chunk {
                offset,
                data: data.to_vec(),
                crc: checksum(data),
            }
        }

        fn reply(body: ReplyBody) -> Reply<u64> {
            Reply {
                hash: 7,
                from: 1,
                term: 1,
                body,
                applied: 0,
                faults: vec![],
                needs_snapshot: false,
                reconciled: 0,
            }
        }

        struct Fetch {
            events: mpsc::UnboundedReceiver<TestEvent>,
            cancel: oneshot::Sender<()>,
            task: tokio::task::JoinHandle<()>,
        }

        fn start(chunks: &[Chunk], hang: bool, max: u64, clock: &TestClock) -> Fetch {
            let frames = chunks.iter().map(frame).collect();
            let (inbox, events) = mpsc::unbounded_channel();
            let (cancel, cancelled) = oneshot::channel();
            let fetching = Fetching {
                fetch: 1,
                offset: 0,
                idle: 100 * MS,
                max,
            };
            let task = tokio::spawn(fetch(
                move |sink| scripted(frames, hang, sink),
                clock.clone(),
                inbox,
                fetching,
                cancelled,
            ));
            Fetch {
                events,
                cancel,
                task,
            }
        }

        #[tokio::test]
        async fn fetch_when_the_peer_has_evicted_the_snapshot_should_end_without_staging_data() {
            // GIVEN
            let cluster = Cluster::new(2);
            let transport = SimTransport {
                net: cluster.net.clone(),
                from: 1,
            };
            let (inbox, mut events) = mpsc::unbounded_channel::<TestEvent>();
            let (_cancel, cancelled) = oneshot::channel();
            let request = Fetching {
                fetch: 1,
                offset: 0,
                idle: 100 * MS,
                max: 1024,
            };

            // WHEN
            fetch(
                move |sink| async move { transport.fetch(0, 9, 0, sink).await },
                cluster.clock.clone(),
                inbox,
                request,
                cancelled,
            )
            .await;

            // THEN
            assert!(events.recv().await.is_none());
        }

        #[tokio::test]
        async fn fetch_with_a_disconnected_transport_or_receiver_should_stop_the_stream() {
            // GIVEN
            let cluster = Cluster::new(2);
            let transport = SimTransport {
                net: cluster.net.clone(),
                from: 1,
            };
            let id = 9;
            cluster.stagings[0].receive(id, 0, &[1; 128]).unwrap();
            let (sink, receiver) = mpsc::channel(1);
            drop(receiver);

            // WHEN
            transport.fetch(0, id, 0, sink).await.unwrap();
            cluster.cut(0, 1);
            let (sink, mut receiver) = mpsc::channel(1);
            let error = transport.fetch(0, id, 0, sink).await.unwrap_err();

            // THEN
            assert!(matches!(error, StreamError::Unreachable(_)));
            assert!(receiver.recv().await.is_none());
        }

        #[tokio::test]
        async fn fetch_when_a_link_is_cut_midstream_should_stop_before_delivering_another_frame() {
            // GIVEN
            let cluster = Cluster::new(2);
            cluster.throttle(1, 1000);
            let transport = SimTransport {
                net: cluster.net.clone(),
                from: 1,
            };
            let id = 9;
            cluster.stagings[0].receive(id, 0, &[1; 128]).unwrap();
            let (sink, mut receiver) = mpsc::channel(1);
            let task = tokio::spawn(async move { transport.fetch(0, id, 0, sink).await });
            crate::utilities::until(async || {
                assert!(
                    !task.is_finished(),
                    "the first frame should be delivered before the transfer ends"
                );
                cluster.clock.advance(5 * MS);
                receiver.try_recv().is_ok()
            })
            .await;

            // WHEN
            cluster.cut(0, 1);
            crate::utilities::until(async || {
                cluster.clock.advance(5 * MS);
                task.is_finished()
            })
            .await;

            // THEN
            let result = task.await.unwrap();
            assert!(matches!(result, Err(StreamError::Unreachable(_))));
            assert!(receiver.recv().await.is_none());
        }

        #[tokio::test]
        async fn fetch_from_a_blackholed_peer_should_wait_without_delivering_data() {
            // GIVEN
            let cluster = Cluster::new(2);
            cluster.net.blackholed.lock().unwrap().insert(0);
            let transport = SimTransport {
                net: cluster.net.clone(),
                from: 1,
            };
            let (sink, mut receiver) = mpsc::channel(1);

            // WHEN
            {
                let mut pending = std::pin::pin!(transport.fetch(0, 9, 0, sink));
                let first =
                    std::future::poll_fn(|cx| std::task::Poll::Ready(pending.as_mut().poll(cx)))
                        .await;

                // THEN
                assert!(first.is_pending());
                assert_eq!(receiver.try_recv(), Err(mpsc::error::TryRecvError::Empty));
            }
            assert!(receiver.recv().await.is_none());
        }

        #[tokio::test]
        async fn fetch_while_the_peer_sends_no_data_should_end_when_cancelled() {
            // GIVEN
            let clock = TestClock::new();
            let Fetch {
                cancel,
                mut events,
                task,
            } = start(&[], true, 1024, &clock);
            crate::utilities::until(async || clock.sleepers() > 0).await;

            // WHEN
            cancel.send(()).unwrap();

            // THEN
            assert!(ended(task).await);
            assert!(events.recv().await.is_none());
        }

        #[tokio::test]
        async fn fetch_when_the_receiver_stops_should_end_without_waiting_for_a_reply() {
            let Fetch {
                events,
                cancel,
                task,
            } = start(&[chunk(0, b"data")], true, 1024, &TestClock::new());
            drop(events);
            task.await.unwrap();
            drop(cancel);
        }

        async fn fetched(fetch: &mut Fetch) -> Option<(Chunk, oneshot::Sender<Reply<u64>>)> {
            match fetch.events.recv().await {
                Some(Event::FetchedChunk { chunk, reply, .. }) => Some((chunk, reply)),
                _ => None,
            }
        }

        async fn ended(task: tokio::task::JoinHandle<()>) -> bool {
            tokio::time::timeout(Duration::from_secs(10), task)
                .await
                .is_ok()
        }

        #[tokio::test]
        async fn fetch_should_step_the_chunks_in_order_until_the_stream_ends() {
            // GIVEN
            let clock = TestClock::new();
            let mut fetch = start(&[chunk(0, b"ab"), chunk(2, b"cd")], false, 1024, &clock);

            // WHEN
            let (first, reply) = fetched(&mut fetch).await.unwrap();
            reply
                .send(self::reply(ReplyBody::Received { offset: 2 }))
                .unwrap();
            let (second, reply) = fetched(&mut fetch).await.unwrap();
            reply
                .send(self::reply(ReplyBody::Received { offset: 4 }))
                .unwrap();

            // THEN
            assert_eq!((first, second), (chunk(0, b"ab"), chunk(2, b"cd")));
            assert!(fetched(&mut fetch).await.is_none());
            assert!(ended(fetch.task).await);
        }

        #[tokio::test]
        async fn fetch_of_a_chunk_not_taken_should_end() {
            // GIVEN
            let clock = TestClock::new();
            let mut fetch = start(&[chunk(0, b"ab"), chunk(2, b"cd")], true, 1024, &clock);

            // WHEN
            let (_, reply) = fetched(&mut fetch).await.unwrap();
            reply.send(self::reply(ReplyBody::StaleTerm)).unwrap();

            // THEN
            assert!(fetched(&mut fetch).await.is_none());
            assert!(ended(fetch.task).await);
        }

        #[tokio::test]
        async fn fetch_of_a_frame_past_the_bound_should_end() {
            // GIVEN
            let clock = TestClock::new();

            // WHEN
            let mut fetch = start(&[chunk(0, &[1; 100])], true, 64, &clock);

            // THEN
            assert!(fetched(&mut fetch).await.is_none());
            assert!(ended(fetch.task).await);
        }

        #[tokio::test]
        async fn fetch_without_data_within_the_idle_bound_should_end() {
            // GIVEN
            let clock = TestClock::new();
            let fetch = start(&[], true, 1024, &clock);

            // WHEN
            for _ in 0..150 {
                clock.advance(MS);

                for _ in 0..10 {
                    tokio::task::yield_now().await;
                }
            }

            // THEN
            assert!(ended(fetch.task).await);
        }

        #[tokio::test]
        async fn fetch_cancelled_while_a_chunk_is_stored_should_end() {
            // GIVEN
            let clock = TestClock::new();
            let mut fetch = start(&[chunk(0, b"ab")], true, 1024, &clock);
            let (_, _reply) = fetched(&mut fetch).await.unwrap();

            // WHEN
            drop(fetch.cancel);

            // THEN
            assert!(ended(fetch.task).await);
        }
    }

    mod report {
        use super::*;

        type TestReport = Report<u64, u64, usize>;

        mod send {
            use super::*;

            #[test]
            fn send_should_send_only_the_event() {
                // GIVEN
                let (inbox, mut events) = mpsc::unbounded_channel();
                let report = TestReport::new(inbox, Event::Shutdown);

                // WHEN
                report.send(Event::SnapshotStaged(None));

                // THEN
                assert!(matches!(events.try_recv(), Ok(Event::SnapshotStaged(None))));
                assert!(events.try_recv().is_err());
            }
        }

        mod drop {
            use super::*;

            #[test]
            fn drop_unsent_should_send_the_failure() {
                // GIVEN
                let (inbox, mut events) = mpsc::unbounded_channel();
                let report = TestReport::new(inbox, Event::Shutdown);

                // WHEN
                std::mem::drop(report);

                // THEN
                assert!(matches!(events.try_recv(), Ok(Event::Shutdown)));
            }
        }
    }

    fn status_of(role: Role, term: u64, leader: Option<u64>, vote: Option<Vote>) -> Status<u64> {
        let mut status = Raft::<u64, u64>::new(
            Config::new(0, 3, 7),
            Default::default(),
            &[],
            Instant::now(),
        )
        .status();
        status.role = role;
        status.term = term;
        status.leader = leader;
        status.vote = vote;
        status
    }

    fn refused(from: u64, term: u64) -> Vote {
        Vote {
            from,
            term,
            pre: true,
            refused: Some("its log is behind"),
        }
    }

    mod leaderless {
        use super::*;

        mod track {
            use super::*;

            #[test]
            fn track_should_warn_every_report_interval_without_a_leader() {
                // GIVEN
                let start = Instant::now();
                let leaderless = status_of(Role::Follower, 3, None, Some(refused(0, 4)));
                let led = status_of(Role::Follower, 4, Some(2), None);
                let silent = status_of(Role::PreCandidate, 4, None, None);
                let mut tracked = Leaderless::default();
                crate::logger::capture_start();

                // WHEN
                for (at, status) in [
                    (0, &leaderless),
                    (9, &leaderless),
                    (10, &leaderless),
                    (15, &leaderless),
                    (20, &leaderless),
                    (21, &led),
                    (22, &silent),
                    (32, &silent),
                ] {
                    tracked.track(start + Duration::from_secs(at), status);
                }

                // THEN
                let lines = crate::logger::capture_take();
                assert_eq!(lines.len(), 3, "{lines:?}");
                assert!(
                    lines[0].contains(
                        "Cluster node 0: no leader for 10 s, follower of term 3, last refused the pre-vote of node 0 for term 4: its log is behind"
                    ),
                    "{lines:?}"
                );
                assert!(lines[1].contains("no leader for 20 s"), "{lines:?}");
                assert!(
                    lines[2]
                        .contains("no leader for 10 s, pre-candidate of term 4, no vote requests"),
                    "{lines:?}"
                );
            }
        }
    }

    mod log_change {
        use super::*;

        #[test]
        fn log_change_should_log_the_role_term_and_leader_and_each_new_vote() {
            // GIVEN
            let follower = status_of(Role::Follower, 1, Some(0), None);
            let candidate = status_of(Role::Candidate, 2, None, None);
            let voted = status_of(Role::Candidate, 2, None, Some(refused(2, 2)));
            let granted = Vote {
                pre: false,
                refused: None,
                ..refused(2, 3)
            };
            let leader = status_of(Role::Leader, 3, Some(0), Some(granted));
            crate::logger::capture_start();

            // WHEN
            log_change(&follower, &candidate);
            log_change(&candidate, &voted);
            log_change(&voted, &voted);
            log_change(&voted, &leader);

            // THEN
            let lines = crate::logger::capture_take();
            let expected = [
                "Cluster node 0: candidate of term 2",
                "Cluster node 0: refused the pre-vote of node 2 for term 2: its log is behind",
                "Cluster node 0: leader of term 3, leader 0",
                "Cluster node 0: granted the vote of node 2 for term 3",
            ];
            assert_eq!(lines.len(), expected.len(), "{lines:?}");
            for (line, expected) in lines.iter().zip(expected) {
                assert!(line.trim_end().ends_with(expected), "{line}");
            }
        }
    }

    mod runner {
        use super::*;
        use crate::cluster::log_store::tests::entries;
        use crate::cluster::state_machine::Access;

        mod stage_id {
            use super::*;

            #[test]
            fn stage_id_should_hold_the_term_and_a_counter_of_32_bits() {
                // GIVEN
                let log = GatedLog::default();
                let hard = crate::cluster::log_store::HardState {
                    term: 3,
                    voted_for: None,
                };
                log.log.write(&[LogOp::Hard(hard)]).unwrap();
                let mut runner = runner(log);
                runner.next_stage = 0xFFFF_FFFE;

                // WHEN
                let ids = [runner.stage_id(), runner.stage_id()];

                // THEN
                assert_eq!(ids, [3 << 32 | 0xFFFF_FFFF, 3 << 32]);
            }
        }

        type TestRunner = Runner<u64, TestMachine, GatedLog, TestStaging, SimTransport, TestClock>;

        // WHY: the types of the cluster, the coverage of one instantiation counts.
        fn runner(log: GatedLog) -> TestRunner {
            let (inbox, _) = mpsc::unbounded_channel();
            let (jobs, _) = mpsc::unbounded_channel();
            let (applies, _) = std::sync::mpsc::channel();
            let (machine, staging) = storage();
            let parts = Parts {
                config: Config::new(0, 3, 7),
                clock: TestClock::new(),
                log,
                machine,
                staging,
                transport: Arc::new(SimTransport {
                    net: Arc::new(Net::default()),
                    from: 0,
                }),
                parallelism: 1,
            };
            Runner::new(parts, inbox, jobs, applies).unwrap()
        }

        mod effect {
            use super::*;

            #[tokio::test]
            async fn effect_cancel_fetch_should_drop_the_cancellation_sender() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                let (cancel, cancelled) = oneshot::channel();
                runner.fetches.insert(1, cancel);
                let (other, mut other_cancelled) = oneshot::channel();
                runner.fetches.insert(2, other);

                // WHEN
                runner.effect(Effect::CancelFetch { fetch: 1 });

                // THEN
                assert!(cancelled.await.is_err());
                assert_eq!(
                    other_cancelled.try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                );
                assert!(!runner.fetches.contains_key(&1));
            }

            #[tokio::test]
            async fn effect_store_chunk_of_a_corrupted_chunk_should_not_store_it() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                let (inbox, mut events) = mpsc::unbounded_channel();
                runner.inbox = inbox;
                let target = Target::Snapshot(SnapshotMeta {
                    id: 5,
                    last: LogId::default(),
                    size: 4,
                });
                let chunk = |crc| Chunk {
                    offset: 0,
                    data: vec![1, 2],
                    crc,
                };

                // WHEN
                runner.effect(Effect::StoreChunk {
                    id: 1,
                    target: target.clone(),
                    chunk: chunk(checksum(&[1, 2]) + 1),
                });
                let corrupted = events.recv().await;
                runner.effect(Effect::StoreChunk {
                    id: 2,
                    target,
                    chunk: chunk(checksum(&[1, 2])),
                });
                let intact = events.recv().await;

                // THEN
                assert!(matches!(
                    corrupted,
                    Some(Event::ChunkStored {
                        id: 1,
                        ok: false,
                        ..
                    })
                ));
                assert!(matches!(
                    intact,
                    Some(Event::ChunkStored {
                        id: 2,
                        ok: true,
                        ..
                    })
                ));
                assert_eq!(runner.staging.size(5), Ok(2));
            }

            #[tokio::test]
            async fn effect_stage_snapshot_should_stage_at_the_cut_or_the_watermark_below_it() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                let (inbox, mut events) = mpsc::unbounded_channel();
                runner.inbox = inbox;

                for index in 1..=3 {
                    runner.applier.admit(index, 1, None);
                }

                // WHEN
                runner.effect(Effect::StageSnapshot { upto: 1 });
                let cut = events.recv().await;
                runner.effect(Effect::StageSnapshot { upto: 9 });
                let watermark = events.recv().await;

                // THEN
                assert!(matches!(
                    cut,
                    Some(Event::SnapshotStaged(Some(StagedSnapshot { index: 1, .. })))
                ));
                assert!(matches!(
                    watermark,
                    Some(Event::SnapshotStaged(Some(StagedSnapshot { index: 3, .. })))
                ));
            }

            #[test]
            fn effect_abandon_faults_should_end_the_faults_of_the_resources() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                let access = Access::Resources {
                    read: vec![],
                    write: vec![2],
                };
                runner.applier.admit(1, 1, Some((access, Arc::new(2))));
                runner.applier.fault(1, Arc::new(2), vec![2]);

                // WHEN
                runner.effect(Effect::AbandonFaults {
                    index: 3,
                    resources: vec![2],
                    snapshot: false,
                });

                // THEN
                assert!(!runner.applier.is_faulted(&2));
            }

            #[test]
            fn effect_stage_resource_of_a_faulted_resource_should_answer_the_core_at_once() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                let access = Access::Resources {
                    read: vec![],
                    write: vec![2],
                };
                runner.applier.admit(1, 1, Some((access, Arc::new(2))));
                runner.applier.fault(1, Arc::new(2), vec![2]);

                // WHEN
                runner.effect(Effect::StageResource {
                    resource: 2,
                    since: 1,
                });

                // THEN
                assert!(matches!(
                    runner.inputs.pop_front(),
                    Some(Input::ResourceStaged {
                        resource: 2,
                        staged: None
                    })
                ));
            }
        }

        mod admit {
            use super::*;

            type Admitted = (u64, u64, Payload<Arc<u64>>, Vec<Abandon<u64>>);

            fn abandon(index: u64, origin: u64, resources: Vec<u64>, snapshot: bool) -> Admitted {
                (
                    index + 1,
                    1,
                    Payload::Noop,
                    vec![Abandon {
                        index,
                        origin,
                        resources,
                        snapshot,
                    }],
                )
            }

            #[test]
            fn admit_of_an_abandon_of_another_node_should_diverge_its_resources() {
                // GIVEN
                let mut runner = runner(GatedLog::default());

                // WHEN
                runner.admit(vec![
                    (1, 1, Payload::Data(Arc::new(2)), vec![]),
                    abandon(1, 1, vec![2], false),
                ]);

                // THEN
                assert!(runner.applier.is_faulted(&2));
                assert!(!runner.applier.is_faulted(&1));
            }

            #[test]
            fn admit_of_an_abandon_of_another_node_with_the_snapshot_should_need_a_snapshot() {
                // GIVEN
                let mut runner = runner(GatedLog::default());

                // WHEN
                runner.admit(vec![abandon(0, 1, vec![], true)]);

                // THEN
                assert!(runner.applier.take_needs_snapshot());
            }

            #[test]
            fn admit_of_its_own_abandon_it_took_should_not_diverge_again() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                runner.effect(Effect::AbandonFaults {
                    index: 2,
                    resources: vec![2],
                    snapshot: false,
                });

                // WHEN
                runner.admit(vec![abandon(1, 0, vec![2], false)]);

                // THEN
                assert!(!runner.applier.is_faulted(&2));
            }

            #[test]
            fn admit_of_its_own_abandon_it_did_not_take_should_diverge_its_resources() {
                // GIVEN
                let mut runner = runner(GatedLog::default());

                // WHEN
                runner.admit(vec![abandon(1, 0, vec![2], false)]);

                // THEN
                assert!(runner.applier.is_faulted(&2));
            }

            #[test]
            fn admit_of_an_abandon_already_admitted_should_not_diverge() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                runner.admit(vec![
                    (1, 1, Payload::Noop, vec![]),
                    (2, 1, Payload::Noop, vec![]),
                ]);

                // WHEN
                runner.admit(vec![abandon(1, 1, vec![2], false)]);

                // THEN
                assert!(!runner.applier.is_faulted(&2));
            }
        }

        mod unsynced {
            use super::*;

            fn carrier(index: u64, resources: Vec<u64>, snapshot: bool) -> Entry<u64, u64> {
                Entry {
                    index,
                    term: 1,
                    payload: Payload::Noop,
                    abandons: vec![Abandon {
                        index: 1,
                        origin: 1,
                        resources,
                        snapshot,
                    }],
                }
            }

            #[test]
            fn unsynced_should_drop_the_resources_stamped_past_the_abandon() {
                // GIVEN
                let runner = runner(GatedLog::default());
                runner.machine.apply(5, &2);
                runner.machine.apply(4, &1);

                // WHEN
                let entries =
                    TestRunner::unsynced(&*runner.machine, vec![carrier(4, vec![1, 2, 3], false)]);

                // THEN
                assert_eq!(entries[0].abandons[0].resources, vec![1, 3]);
            }

            #[test]
            fn unsynced_should_keep_the_snapshot_of_the_abandon() {
                // GIVEN
                let runner = runner(GatedLog::default());
                runner.machine.apply(5, &2);

                // WHEN
                let entries =
                    TestRunner::unsynced(&*runner.machine, vec![carrier(4, vec![2], true)]);

                // THEN
                assert!(entries[0].abandons[0].resources.is_empty());
                assert!(entries[0].abandons[0].snapshot);
            }
        }

        mod send {
            use super::*;

            #[tokio::test]
            async fn send_of_an_append_from_the_store_should_read_it_in_a_task_of_the_node() {
                // GIVEN
                let log = GatedLog::default();
                log.log.write(&[LogOp::Append(entries(1, 5, 1))]).unwrap();
                let mut runner = runner(log);

                // WHEN
                runner.send(
                    1,
                    Outbound::Append {
                        term: 1,
                        prev: LogId::default(),
                        from: 1,
                        to: 5,
                        commit: 0,
                        max: u64::MAX,
                    },
                );

                // THEN
                assert_eq!(runner.tasks.len(), 1);
                assert_eq!(runner.network.len(), 1);
            }

            #[test]
            fn send_of_an_append_of_pruned_entries_should_answer_compacted() {
                // GIVEN
                let log = GatedLog::default();
                log.log
                    .write(&[
                        LogOp::Append(entries(1, 5, 1)),
                        LogOp::Prune {
                            to: LogId { index: 3, term: 1 },
                        },
                    ])
                    .unwrap();
                let mut runner = runner(log);

                // WHEN
                runner.send(
                    1,
                    Outbound::Append {
                        term: 1,
                        prev: LogId { index: 1, term: 1 },
                        from: 2,
                        to: 5,
                        commit: 0,
                        max: u64::MAX,
                    },
                );

                // THEN
                assert!(matches!(
                    runner.inputs.pop_front(),
                    Some(Input::Replied {
                        peer: 1,
                        result: Err(StreamError::Compacted)
                    })
                ));
            }
        }

        mod event {
            use super::*;
            use crate::cluster::log_store::tests::entries;

            fn accept_three(runner: &mut TestRunner) {
                let message = Message {
                    hash: runner.config.hash,
                    from: 1,
                    to: 0,
                    term: 1,
                    body: Body::Append {
                        prev: LogId::default(),
                        entries: entries(1, 3, 1),
                        commit: 0,
                        outcomes: Outcomes::default(),
                        view: vec![],
                    },
                };
                runner.step(Input::Message { id: 1, message });
            }

            fn failed(
                recovered: Option<crate::cluster::writer::Recovered>,
            ) -> Event<u64, u64, usize> {
                Event::Written(Written::Failed {
                    epoch: 0,
                    error: StoreError::Storage("write failed".to_string()),
                    recovered,
                })
            }

            #[test]
            fn event_applied_barrier_should_record_its_outcome_without_individual_resources() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                runner.machine.mark_barrier(1);
                runner
                    .applier
                    .admit(1, 1, Some((Access::Barrier, Arc::new(1))));
                runner.running = 1;

                // WHEN
                runner.event(Event::Applied {
                    index: 1,
                    data: Arc::new(1),
                    outcome: Outcome::Done(0),
                });
                let leader = Outcomes {
                    from: 0,
                    through: 1,
                    failed: vec![1],
                    unknown: vec![],
                };

                // THEN
                assert_eq!(runner.reconciler.reconcile(&leader, 1), [(1, vec![])]);
            }

            #[test]
            fn event_fault_of_a_barrier_naming_no_resource_should_need_a_snapshot() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                runner
                    .applier
                    .admit(1, 1, Some((Access::Barrier, Arc::new(1))));
                runner.running = 1;

                // WHEN
                runner.event(Event::Applied {
                    index: 1,
                    data: Arc::new(1),
                    outcome: Outcome::Fault(vec![]),
                });

                // THEN
                assert!(runner.raft.status().needs_snapshot);
            }

            #[tokio::test]
            async fn event_resource_installed_below_a_later_hold_should_keep_the_fault() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                runner.applier.diverge(vec![2]);
                runner.applier.admit(1, 1, None);
                runner.applier.diverge(vec![2]);
                runner.report_faults();
                runner.resource_installs = 1;
                let meta = ResourceMeta {
                    id: 1,
                    resource: 2,
                    stamp: 0,
                    admitted: 0,
                    size: 0,
                };

                // WHEN
                runner.event(Event::ResourceInstalled { meta, ok: true });

                // THEN
                assert!(runner.applier.is_faulted(&2));
                assert_eq!(
                    runner.raft.status().faults,
                    vec![crate::cluster::message::Fault {
                        resource: 2,
                        since: 2
                    }]
                );
            }

            #[test]
            fn event_failed_write_it_cannot_read_back_should_truncate_the_accepted_log() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                accept_three(&mut runner);

                // WHEN
                runner.event(failed(None));

                // THEN
                assert_eq!(runner.accepted.range(1, 3, u64::MAX), Read::Memory(vec![]));
                assert_eq!(runner.raft.status().last, LogId::default());
            }

            #[test]
            fn event_failed_write_should_read_the_recovered_entries_from_the_store() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                accept_three(&mut runner);
                let state = LogState {
                    last: LogId { index: 2, term: 1 },
                    ..LogState::default()
                };

                // WHEN
                let ids = entries(1, 2, 1).iter().map(Entry::sized_id).collect();
                runner.event(failed(Some(crate::cluster::writer::Recovered {
                    state,
                    ids,
                })));

                // THEN
                assert_eq!(
                    runner.accepted.entries(1, 3, u64::MAX),
                    Read::Store { to: 2 }
                );
                assert_eq!(runner.raft.last(), LogId { index: 2, term: 1 });
            }
        }

        mod batch {
            use super::*;

            #[tokio::test]
            async fn batch_should_stop_at_the_limit_and_leave_the_rest_queued() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                let (inbox, mut events) = mpsc::unbounded_channel();
                let chunk = |id| Event::ChunkStored {
                    id,
                    target: Target::Snapshot(SnapshotMeta {
                        id,
                        last: LogId::default(),
                        size: 1,
                    }),
                    ok: true,
                };

                for id in 0..MAX_BATCH {
                    inbox.send(chunk(id as u64)).unwrap();
                }

                // WHEN
                let running = runner.batch(Some(chunk(MAX_BATCH as u64)), &mut events);

                // THEN
                assert!(running);
                assert_eq!(events.len(), 1);
            }
        }

        mod commit {
            use super::*;

            #[tokio::test]
            async fn commit_while_fetching_should_wait_for_the_fetch() {
                // GIVEN
                let log = GatedLog::default();
                log.log
                    .write(&[LogOp::Append(crate::cluster::log_store::tests::entries(
                        1, 3, 1,
                    ))])
                    .unwrap();
                let mut runner = runner(log);
                runner.committed = 3;
                runner.commit();

                // WHEN
                runner.commit();

                // THEN
                assert!(runner.fetching);
                assert_eq!(runner.tasks.len(), 1);
            }

            #[tokio::test]
            async fn commit_past_the_pending_bytes_should_leave_the_entries_in_the_store() {
                // GIVEN
                let log = GatedLog::default();
                log.log
                    .write(&[LogOp::Append(crate::cluster::log_store::tests::entries(
                        1, 3, 1,
                    ))])
                    .unwrap();
                let mut runner = runner(log);
                runner.config.max_pending_bytes = 1;
                runner
                    .applier
                    .admit(1, 1, Some((Access::Barrier, Arc::new(1))));
                runner.committed = 3;

                // WHEN
                runner.commit();

                // THEN
                assert!(!runner.fetching);
                assert_eq!(runner.applier.admitted(), 1);
            }
        }

        mod try_install {
            use super::*;

            #[tokio::test]
            async fn try_install_should_wait_until_the_log_is_released() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                let (done, held) = oneshot::channel();
                runner.event(Event::HoldLog { hold: true, done });
                assert!(held.await.unwrap());
                runner.effect(Effect::Install {
                    meta: SnapshotMeta {
                        id: 2,
                        last: LogId { index: 5, term: 1 },
                        size: 0,
                    },
                });

                // WHEN
                runner.try_install();
                let waiting = runner.install.is_some();
                let (done, released) = oneshot::channel();
                runner.event(Event::HoldLog { hold: false, done });
                let (done, held) = oneshot::channel();
                runner.event(Event::HoldLog { hold: true, done });

                // THEN
                assert!(waiting);
                assert!(released.await.unwrap());
                assert!(runner.installing);
                assert!(!held.await.unwrap());
            }

            #[tokio::test]
            async fn try_install_should_wait_for_the_running_resource_installs() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                let resource = ResourceMeta {
                    id: 1,
                    resource: 2,
                    stamp: 1,
                    admitted: 1,
                    size: 0,
                };
                runner.effect(Effect::InstallResource {
                    meta: resource.clone(),
                });
                runner.effect(Effect::Install {
                    meta: SnapshotMeta {
                        id: 2,
                        last: LogId { index: 5, term: 1 },
                        size: 0,
                    },
                });

                // WHEN
                runner.try_install();
                let waiting = runner.install.is_some();
                runner.event(Event::ResourceInstalled {
                    meta: resource,
                    ok: false,
                });

                // THEN
                assert!(waiting);
                assert!(runner.install.is_none());
            }
        }

        mod installed {
            use super::*;

            #[tokio::test]
            async fn installed_should_fail_the_covered_proposals_as_unknown() {
                // GIVEN
                let mut runner = runner(GatedLog::default());
                let (covered, covered_rx) = oneshot::channel();
                let (above, mut above_rx) = oneshot::channel();
                runner.waiters.insert(3, covered);
                runner.waiters.insert(7, above);
                runner.applier.stage(1, 9);
                runner.applier.pause();
                let meta = SnapshotMeta {
                    id: 1,
                    last: LogId { index: 5, term: 1 },
                    size: 0,
                };

                // WHEN
                runner.installed(meta, true);

                // THEN
                assert_eq!(
                    covered_rx.await,
                    Ok(Err(ClusterError::ResultUnknown { index: 3 }))
                );
                assert!(above_rx.try_recv().is_err());
                assert_eq!(runner.applier.watermark(), 5);
            }
        }

        mod run {
            use super::*;

            #[tokio::test]
            async fn run_should_replace_a_crashed_leader_and_catch_it_up() {
                // GIVEN
                let cluster = Cluster::new(3);
                cluster.propose_all(0..10).await;
                let leader = cluster.elect().await;
                cluster.stop(leader);

                // WHEN
                cluster.propose_all(10..20).await;
                cluster.start(leader);

                // THEN
                cluster.converge().await;
                assert_ne!(cluster.leader(), Some(leader));
                assert_eq!(cluster.applied(leader), 20);
            }

            #[tokio::test]
            async fn run_should_replay_by_the_stamps_after_a_restart() {
                // GIVEN
                let cluster = Cluster::new(3);
                cluster.propose_all(0..10).await;
                cluster.converge().await;

                // WHEN
                for index in 0..3 {
                    cluster.stop(index);
                }

                for index in 0..3 {
                    cluster.start(index);
                }

                cluster.propose_all(10..12).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(0), 12);
            }

            #[tokio::test]
            async fn run_should_install_a_snapshot_on_a_lagging_follower() {
                // GIVEN
                let cluster = Cluster::with_log_entries(3, 5);
                let leader = cluster.elect().await;
                let lagging = (leader + 1) % 3;
                cluster.lag(lagging).await;

                // WHEN
                cluster.propose_all(0..40).await;
                cluster.heal();

                // THEN
                cluster.converge().await;
                assert!(cluster.logs[lagging as usize].state().unwrap().first.index > 0);
                assert_eq!(cluster.applied(lagging), 40);
            }

            #[tokio::test]
            async fn run_should_install_a_snapshot_on_a_follower_on_a_link_slower_than_the_rpc_timeout()
             {
                // GIVEN
                let cluster = Cluster::with_log_entries(3, 5);
                let leader = cluster.elect().await;
                let slow = (leader + 1) % 3;
                cluster.lag(slow).await;
                cluster.propose_all(0..40).await;
                cluster.heal();

                // WHEN
                cluster.throttle(slow, 600);

                // THEN
                cluster.converge().await;
                assert!(cluster.logs[slow as usize].state().unwrap().first.index > 0);
                assert_eq!(cluster.applied(slow), 40);
            }

            #[tokio::test]
            async fn run_should_catch_up_a_lagging_follower_from_the_store() {
                // GIVEN
                let cluster = Cluster::with_limits(3, 1000, 128, 1 << 30);
                let leader = cluster.elect().await;
                let lagging = (leader + 1) % 3;
                cluster.lag(lagging).await;
                cluster.propose_all(0..40).await;
                let reads = cluster.logs[leader as usize].reads();

                // WHEN
                cluster.heal();

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(lagging), 40);
                assert!(cluster.logs[leader as usize].reads() > reads);
                assert_eq!(
                    cluster.logs[lagging as usize].state().unwrap().first.index,
                    0
                );
            }

            #[tokio::test]
            async fn run_should_catch_up_a_follower_on_a_link_slower_than_the_rpc_timeout() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                let slow = (leader + 1) % 3;
                cluster.isolate(slow);
                cluster.propose_all(0..100).await;
                cluster.heal();

                // WHEN
                cluster.throttle(slow, 5000);

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(slow), 100);
            }

            #[tokio::test]
            async fn run_should_commit_with_the_quorum_while_a_follower_is_on_a_link_slower_than_the_rpc_timeout()
             {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let slow = (leader + 1) % 3;
                let term = cluster.term();
                cluster.throttle(slow, 100);

                // WHEN
                let mut latencies = vec![];
                for data in 0..50 {
                    let start = cluster.clock.instant();
                    cluster.propose(leader, data).await.unwrap();
                    latencies.push(cluster.clock.instant() - start);
                }
                let behind = cluster.applied(slow);
                cluster.net.slow.lock().unwrap().clear();

                // THEN
                let worst = latencies.iter().max().unwrap();
                assert!(*worst <= TEST_TIMINGS.heartbeat, "{latencies:?}");
                assert!(behind < 50, "{behind}");
                assert_eq!((cluster.leader(), cluster.term()), (Some(leader), term));
                cluster.converge().await;
                assert_eq!(cluster.applied(slow), 50);
            }

            #[tokio::test]
            async fn run_should_keep_a_lagging_follower_hearing_the_leader_while_its_store_hangs() {
                // GIVEN
                let cluster = Cluster::with_limits(3, 1000, 128, 1 << 30);
                let leader = cluster.elect().await;
                let lagging = (leader + 1) % 3;
                cluster.stop(lagging);
                cluster.propose_all(0..40).await;
                let term = cluster.term();
                cluster.logs[leader as usize].entries.hold(true);

                // WHEN
                cluster.start(lagging);
                cluster.advance(Duration::from_secs(2)).await;
                let status = cluster.status(lagging);
                cluster.logs[leader as usize].entries.hold(false);

                // THEN
                assert_eq!((status.leader, status.term), (Some(leader), term));
                cluster.converge().await;
                assert_eq!(cluster.applied(lagging), 40);
            }

            #[tokio::test]
            async fn run_should_retry_a_lagging_follower_while_the_store_is_unreadable() {
                // GIVEN
                let cluster = Cluster::with_limits(3, 1000, 128, 1 << 30);
                let leader = cluster.elect().await;
                let lagging = (leader + 1) % 3;
                cluster.lag(lagging).await;
                cluster.propose_all(0..40).await;
                cluster.logs[leader as usize].readable(Some(0));

                // WHEN
                cluster.heal();
                cluster.advance(Duration::from_secs(1)).await;
                let behind = cluster.applied(lagging);
                cluster.logs[leader as usize].readable(None);

                // THEN
                assert!(behind < 40);
                cluster.converge().await;
                assert_eq!(cluster.applied(lagging), 40);
            }

            #[tokio::test]
            async fn run_should_resync_a_follower_that_cannot_read_its_log() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                let follower = (leader + 1) % 3;
                cluster.propose_all(0..10).await;
                cluster.converge().await;
                cluster.stop(follower);
                cluster.logs[follower as usize].readable(Some(2));

                // WHEN
                cluster.start(follower);
                cluster.propose_all(10..12).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 12);
                assert!(
                    cluster.logs[follower as usize]
                        .log
                        .state()
                        .unwrap()
                        .first
                        .index
                        > 0
                );
            }

            #[tokio::test]
            async fn run_should_resync_a_follower_whose_log_misses_entries() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                let follower = (leader + 1) % 3;
                cluster.propose_all(0..10).await;
                cluster.converge().await;
                cluster.stop(follower);
                *cluster.logs[follower as usize].missing.lock().unwrap() = true;

                // WHEN
                cluster.start(follower);
                cluster.propose_all(10..12).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 12);
                assert!(
                    cluster.logs[follower as usize]
                        .log
                        .state()
                        .unwrap()
                        .first
                        .index
                        > 0
                );
            }

            #[tokio::test]
            async fn run_should_retry_a_failing_log_read_before_resyncing() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                let follower = (leader + 1) % 3;
                cluster.propose_all(0..10).await;
                cluster.converge().await;
                cluster.stop(follower);
                cluster.logs[follower as usize].flaky(2, 3);

                // WHEN
                cluster.start(follower);
                cluster.propose_all(10..12).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 12);
                assert_eq!(
                    cluster.logs[follower as usize]
                        .log
                        .state()
                        .unwrap()
                        .first
                        .index,
                    0
                );
            }

            #[tokio::test]
            async fn run_should_retry_reading_the_log_of_a_single_node() {
                // GIVEN
                let cluster = Cluster::new(1);
                cluster.propose_all(0..3).await;
                cluster.stop(0);
                cluster.logs[0].readable(Some(2));
                cluster.start(0);

                // WHEN
                cluster.advance(Duration::from_secs(1)).await;
                let early = cluster.status(0);
                cluster.logs[0].readable(None);

                // THEN
                assert!(early.applied < early.commit);
                assert!(
                    cluster
                        .until(Duration::from_secs(5), |c| {
                            let status = c.status(0);
                            status.applied == status.commit
                        })
                        .await
                );
            }

            #[tokio::test]
            async fn run_should_keep_its_data_after_a_failed_install() {
                // GIVEN
                let cluster = Cluster::with_log_entries(3, 5);
                let leader = cluster.elect().await;
                let lagging = (leader + 1) % 3;
                cluster.propose_all(0..3).await;
                cluster.converge().await;
                cluster.lag(lagging).await;
                cluster.propose_all(3..40).await;
                cluster.machines[lagging as usize].fail_installs(true);

                // WHEN
                cluster.heal();
                cluster.advance(Duration::from_secs(2)).await;
                let kept = cluster.applied(lagging);
                cluster.machines[lagging as usize].fail_installs(false);

                // THEN
                assert_eq!(kept, 3);
                cluster.converge().await;
                assert_eq!(cluster.applied(lagging), 40);
            }

            #[tokio::test]
            async fn run_should_resync_a_faulted_resource_of_a_follower() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[follower as usize].fault_at(next + 2);

                // WHEN
                cluster.propose_all(0..12).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 12);
            }

            #[tokio::test]
            async fn run_should_resync_a_follower_whose_apply_panicked() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[follower as usize].panic_at(next + 2);

                // WHEN
                cluster.propose_all(0..12).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 12);
            }

            #[tokio::test]
            async fn run_should_abandon_a_fault_of_a_single_node_at_once() {
                // GIVEN
                let cluster = Cluster::new(1);
                let leader = cluster.elect().await;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[0].fault_at(next);

                // WHEN
                let result = cluster.propose(leader, 5).await;

                // THEN
                assert_eq!(result, Ok((next, 0)));
                assert!(cluster.status(leader).faults.is_empty());
            }

            #[tokio::test]
            async fn run_should_go_on_after_a_request_panicked() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                cluster.net.panics.lock().unwrap().insert(follower);

                // WHEN
                cluster.propose_all(0..4).await;

                // THEN
                cluster.converge().await;
                assert!(cluster.net.panics.lock().unwrap().is_empty());
                assert_eq!(cluster.applied(follower), 4);
            }

            #[tokio::test]
            async fn run_should_keep_a_faulted_leader_and_resync_its_followers() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[leader as usize].fault_at(next);
                let node = cluster.node(leader);

                // WHEN
                let abandoned = node.propose(1).await;
                cluster.propose_all(2..6).await;

                // THEN
                cluster.converge().await;
                assert_eq!(abandoned, Ok((next, 0)));
                assert_eq!(cluster.leader(), Some(leader));

                for node in 0..3 {
                    assert_eq!(cluster.applied(node), 4);
                }
            }

            #[tokio::test]
            async fn run_single_node_should_abandon_an_entry_that_keeps_faulting() {
                // GIVEN
                let cluster = Cluster::new(1);
                cluster.elect().await;
                cluster.converge().await;
                let next = cluster.status(0).last.index + 1;
                cluster.machines[0].stick_at(next);
                let node = cluster.node(0);
                let proposal = tokio::spawn(async move { node.propose(1).await });

                // WHEN
                let ended = cluster
                    .until(Duration::from_secs(60), |_| proposal.is_finished())
                    .await;
                let abandoned = proposal.await.unwrap();
                cluster.propose_all(2..4).await;

                // THEN
                cluster.converge().await;
                assert!(ended);
                assert_eq!(abandoned, Ok((next, 0)));
                assert_eq!(cluster.applied(0), 2);
                assert!(cluster.status(0).faults.is_empty());
            }

            #[tokio::test]
            async fn run_should_resync_the_followers_of_an_entry_that_failed_on_the_leader() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[leader as usize].fail_at(next);

                // WHEN
                let failed = cluster.propose(leader, 1).await;
                cluster.propose_all(2..4).await;

                // THEN
                cluster.converge().await;
                assert_eq!(failed, Ok((next, 0)));
                assert_eq!(cluster.applied(leader), 2);
            }

            #[tokio::test]
            async fn run_should_resync_a_follower_whose_entry_failed_alone() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[follower as usize].fail_at(next);

                // WHEN
                let done = cluster.propose(leader, 1).await;
                cluster.propose_all(2..4).await;

                // THEN
                cluster.converge().await;
                assert_eq!(done, Ok((next, 1)));
                assert_eq!(cluster.applied(follower), 3);
            }

            #[tokio::test]
            async fn run_should_recover_from_a_failed_write() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                cluster.logs[follower as usize].log.set_failing(true);

                // WHEN
                cluster.propose_all(0..3).await;
                cluster.logs[follower as usize].log.set_failing(false);
                cluster.propose_all(3..6).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 6);
            }

            #[tokio::test]
            async fn run_should_catch_up_a_blackholed_follower() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                cluster.net.blackholed.lock().unwrap().insert(follower);

                // WHEN
                cluster.propose_all(0..10).await;
                cluster.heal();

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.applied(follower), 10);
            }

            #[tokio::test]
            async fn run_should_recover_from_a_failed_write_it_cannot_read_back() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                cluster.logs[follower as usize].log.set_failing(true);
                cluster.logs[follower as usize].readable(Some(0));

                // WHEN
                cluster.propose_all(0..3).await;
                cluster.logs[follower as usize].log.set_failing(false);
                cluster.logs[follower as usize].readable(None);
                cluster.propose_all(3..6).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 6);
            }

            #[tokio::test]
            async fn run_should_replace_the_staged_snapshot_for_a_follower_lagging_again() {
                // GIVEN
                let cluster = Cluster::with_log_entries(3, 5);
                let leader = cluster.elect().await;
                let lagging = (leader + 1) % 3;
                cluster.lag(lagging).await;
                cluster.propose_all(0..30).await;
                cluster.heal();
                cluster.converge().await;
                let removed = cluster.stagings[leader as usize]
                    .removed
                    .lock()
                    .unwrap()
                    .len();

                // WHEN
                cluster.lag(lagging).await;
                cluster.propose_all(30..60).await;
                cluster.heal();

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(lagging), 60);
                assert!(
                    cluster.stagings[leader as usize]
                        .removed
                        .lock()
                        .unwrap()
                        .len()
                        > removed
                );
            }

            #[tokio::test]
            async fn run_should_replace_the_staged_resource_for_a_follower_faulting_again() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[follower as usize].fault_at(next + 2);
                cluster.propose_all(0..12).await;
                cluster.converge().await;
                let next = cluster.status(leader).last.index + 1;

                // WHEN
                cluster.machines[follower as usize].fault_at(next + 2);
                cluster.propose_all(12..24).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 24);
                assert!(
                    !cluster.stagings[leader as usize]
                        .removed
                        .lock()
                        .unwrap()
                        .is_empty()
                );
            }

            #[tokio::test]
            async fn run_should_retry_a_failed_resource_install() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[follower as usize].fault_at(next + 2);
                cluster.machines[follower as usize].fail_installs(true);

                // WHEN
                cluster.propose_all(0..12).await;
                cluster.advance(Duration::from_secs(2)).await;
                let faults = cluster.status(follower).faults.len();
                cluster.machines[follower as usize].fail_installs(false);

                // THEN
                assert_eq!(faults, 1);
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 12);
            }

            #[tokio::test]
            async fn run_follower_with_an_open_fault_should_need_a_snapshot_past_the_retained_bytes()
             {
                // GIVEN
                let cluster = Cluster::with_limits(3, 1000, 128, 512);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[follower as usize].fault_at(next);
                cluster.machines[follower as usize].fail_installs(true);

                // WHEN
                cluster.propose_all(0..60).await;
                cluster.advance(Duration::from_secs(2)).await;
                let needs_snapshot = cluster.status(follower).needs_snapshot;
                cluster.machines[follower as usize].fail_installs(false);

                // THEN
                assert!(needs_snapshot);
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 60);
            }

            #[tokio::test]
            async fn run_should_retry_a_resource_while_its_staging_fails() {
                // GIVEN
                let cluster = Cluster::new(3);
                let leader = cluster.elect().await;
                cluster.converge().await;
                let follower = (leader + 1) % 3;
                let next = cluster.status(leader).last.index + 1;
                cluster.machines[follower as usize].fault_at(next + 2);
                cluster.stagings[leader as usize].fail(true, false, false);

                // WHEN
                cluster.propose_all(0..12).await;
                cluster.advance(Duration::from_secs(2)).await;
                let faults = cluster.status(follower).faults.len();
                cluster.stagings[leader as usize].fail(false, false, false);

                // THEN
                assert_eq!(faults, 1);
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 12);
            }

            #[tokio::test]
            async fn run_should_retry_a_snapshot_while_its_staging_fails() {
                // GIVEN
                let cluster = Cluster::with_log_entries(3, 5);
                let leader = cluster.elect().await;
                let lagging = (leader + 1) % 3;
                cluster.propose_all(0..3).await;
                cluster.converge().await;
                cluster.lag(lagging).await;
                cluster.propose_all(3..40).await;
                let (sender, receiver) = (
                    &cluster.stagings[leader as usize],
                    &cluster.stagings[lagging as usize],
                );
                let mut kept = vec![];

                // WHEN
                cluster.heal();

                for (stage, read, load) in [
                    (true, false, false),
                    (false, true, false),
                    (false, false, true),
                ] {
                    sender.fail(stage, read, false);
                    receiver.fail(false, false, load);
                    cluster.advance(Duration::from_secs(1)).await;
                    kept.push(cluster.applied(lagging));
                }

                receiver.fail(false, false, false);

                // THEN
                assert_eq!(kept, vec![3, 3, 3]);
                cluster.converge().await;
                assert_eq!(cluster.applied(lagging), 40);
            }

            async fn settle(cluster: &Cluster) -> (u64, u64) {
                let leader = cluster.elect().await;
                cluster.converge().await;
                (leader, cluster.term())
            }

            async fn finish(
                cluster: &Cluster,
                proposals: Vec<tokio::task::JoinHandle<Proposal<usize>>>,
            ) {
                for proposal in proposals {
                    assert!(
                        cluster
                            .until(Duration::from_secs(5), |_| proposal.is_finished())
                            .await,
                        "proposal is stuck"
                    );
                    assert!(proposal.await.unwrap().is_ok());
                }
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_idle() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;

                // WHEN
                cluster.advance(Duration::from_secs(5)).await;

                // THEN
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_under_write_load() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;

                // WHEN
                let proposals = cluster.load(0..200);
                finish(&cluster, proposals).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
                assert_eq!(cluster.applied(0), 200);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_a_follower_log_is_held() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                let follower = (leader + 1) % 3;
                cluster.logs[follower as usize].gate.hold(true);

                // WHEN
                let proposals = cluster.load(0..20);
                finish(&cluster, proposals).await;
                cluster.advance(Duration::from_secs(2)).await;
                cluster.logs[follower as usize].gate.hold(false);

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_the_leader_log_is_held_briefly() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                cluster.logs[leader as usize].gate.hold(true);

                // WHEN
                let proposals = cluster.load(0..20);
                cluster.advance(500 * MS).await;
                let follower_commit = cluster.status((leader + 1) % 3).commit;
                cluster.logs[leader as usize].gate.hold(false);
                finish(&cluster, proposals).await;

                // THEN
                cluster.converge().await;
                assert!(follower_commit > 1);
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_hand_the_leadership_of_a_stalled_leader_over() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                cluster.logs[leader as usize].gate.hold(true);

                // WHEN
                let proposals = cluster.load(0..5);
                let handed = cluster
                    .until(Duration::from_secs(2), |c| {
                        c.leader().is_some_and(|l| l != leader)
                    })
                    .await;
                let next = cluster.leader().unwrap();
                let proposal = cluster.propose(next, 5).await;
                cluster.logs[leader as usize].gate.hold(false);

                for proposal in proposals {
                    assert!(
                        cluster
                            .until(Duration::from_secs(5), |_| proposal.is_finished())
                            .await
                    );
                }

                // THEN
                assert!(handed);
                assert!(proposal.is_ok());
                cluster.converge().await;
                assert!(cluster.term() > term);
            }

            #[tokio::test]
            async fn run_should_hand_the_leadership_over_on_shutdown() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, _) = settle(&cluster).await;

                // WHEN
                cluster.stop(leader);
                let handed = cluster
                    .until(100 * MS, |c| c.leader().is_some_and(|l| l != leader))
                    .await;

                // THEN
                assert!(handed);
                assert!(cluster.until(100 * MS, |c| c.finished(leader)).await);
            }

            #[tokio::test]
            async fn run_should_hand_the_leadership_over_on_shutdown_with_its_own_vote() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, _) = settle(&cluster).await;
                let target = (leader + 1) % 3;
                cluster.stop((leader + 2) % 3);

                // WHEN
                cluster.node(leader).shutdown();
                let handed = cluster
                    .until(100 * MS, |c| c.leader() == Some(target))
                    .await;

                // THEN
                assert!(handed);
                assert!(cluster.until(100 * MS, |c| c.finished(leader)).await);
            }

            #[tokio::test]
            async fn run_should_stop_a_leader_that_cannot_hand_over_after_a_term_timeout() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, _) = settle(&cluster).await;
                cluster.isolate(leader);

                // WHEN
                cluster.stop(leader);
                cluster.advance(100 * MS).await;
                let early = cluster.finished(leader);

                // THEN
                assert!(!early);
                assert!(
                    cluster
                        .until(Duration::from_secs(1), |c| c.finished(leader))
                        .await
                );
            }

            #[tokio::test]
            async fn run_should_stop_a_leader_without_a_handover_target_at_once() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, _) = settle(&cluster).await;
                cluster.isolate(leader);
                cluster
                    .advance(cluster.config(leader).term_timeout * 2)
                    .await;
                assert_eq!(cluster.status(leader).role, Role::Leader);

                // WHEN
                cluster.stop(leader);

                // THEN
                assert!(cluster.until(100 * MS, |c| c.finished(leader)).await);
            }

            #[tokio::test]
            async fn run_should_stop_a_leader_handing_over_when_shut_down_again() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, _) = settle(&cluster).await;
                cluster.isolate(leader);
                let node = cluster.node(leader);

                // WHEN
                cluster.stop(leader);
                node.shutdown();

                // THEN
                assert!(cluster.until(50 * MS, |c| c.finished(leader)).await);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_a_follower_restarts() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                let follower = (leader + 1) % 3;

                // WHEN
                cluster.stop(follower);
                cluster.propose_all(0..10).await;
                cluster.start(follower);
                cluster.propose_all(10..20).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_converge_after_a_follower_crashes_repeatedly_under_load() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, _) = settle(&cluster).await;
                let follower = (leader + 1) % 3;
                let mut proposals = vec![];

                // WHEN
                for round in 0..5 {
                    proposals.extend(cluster.load(round * 10..round * 10 + 10));
                    cluster.advance(20 * MS).await;
                    cluster.stop(follower);
                    cluster.advance(100 * MS).await;
                    cluster.start(follower);
                }

                finish(&cluster, proposals).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.applied(follower), 50);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_a_follower_is_partitioned() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                let follower = (leader + 1) % 3;
                cluster.isolate(follower);

                // WHEN
                cluster.propose_all(0..10).await;
                cluster.advance(Duration::from_secs(3)).await;
                cluster.heal();

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_it_cannot_reach_a_follower() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                let follower = (leader + 1) % 3;
                cluster
                    .net
                    .oneway
                    .lock()
                    .unwrap()
                    .insert((leader, follower));

                // WHEN
                cluster.propose_all(0..10).await;
                cluster.advance(Duration::from_secs(3)).await;
                cluster.heal();

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_a_follower_cannot_answer_it() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                let follower = (leader + 1) % 3;
                cluster.net.mute.lock().unwrap().insert(follower);

                // WHEN
                cluster.propose_all(0..10).await;
                cluster.advance(Duration::from_secs(3)).await;
                cluster.heal();

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_the_leader_applies_slowly() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                cluster.machines[leader as usize].applies.hold(true);

                // WHEN
                let proposals = cluster.load(0..10);
                cluster.advance(Duration::from_secs(2)).await;
                cluster.machines[leader as usize].applies.hold(false);
                finish(&cluster, proposals).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_a_follower_applies_slowly() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                let follower = (leader + 1) % 3;
                cluster.machines[follower as usize].applies.hold(true);

                // WHEN
                cluster.propose_all(0..10).await;
                cluster.advance(Duration::from_secs(2)).await;
                cluster.machines[follower as usize].applies.hold(false);

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_a_follower_resyncs_under_load() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                let follower = (leader + 1) % 3;
                let next = cluster.status(leader).last.index + 1;

                for index in (next..next + 40).step_by(7) {
                    cluster.machines[follower as usize].fault_at(index);
                }

                // WHEN
                let proposals = cluster.load(0..40);
                finish(&cluster, proposals).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
                assert_eq!(cluster.applied(follower), 40);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_a_follower_snapshot_install_is_held() {
                // GIVEN
                let cluster = Cluster::with_log_entries(3, 5);
                let (leader, term) = settle(&cluster).await;
                let lagging = (leader + 1) % 3;
                cluster.lag(lagging).await;
                cluster.propose_all(0..30).await;
                cluster.machines[lagging as usize].installs.hold(true);

                // WHEN
                cluster.heal();
                cluster.advance(Duration::from_secs(2)).await;
                cluster.propose_all(30..35).await;
                cluster.machines[lagging as usize].installs.hold(false);

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
                assert_eq!(cluster.applied(lagging), 35);
            }

            #[tokio::test]
            async fn run_should_elect_once_when_the_leader_stops_and_keep_it_when_it_returns() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;

                // WHEN
                cluster.stop(leader);
                let next = cluster.elect().await;
                cluster.start(leader);
                cluster.propose_all(0..5).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(next));
                assert_eq!(cluster.term(), term + 1);
            }

            #[tokio::test]
            async fn run_should_replace_an_isolated_leader_once() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                cluster.isolate(leader);

                // WHEN
                assert!(
                    cluster
                        .until(Duration::from_secs(5), |c| c
                            .leader()
                            .is_some_and(|l| l != leader))
                        .await
                );
                cluster.advance(Duration::from_secs(2)).await;
                cluster.heal();
                cluster.propose_all(0..5).await;

                // THEN
                cluster.converge().await;
                assert_ne!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term + 1);
            }

            #[tokio::test]
            async fn run_of_an_isolated_leader_should_refuse_writes_without_a_majority() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, _) = settle(&cluster).await;
                cluster.isolate(leader);
                cluster.advance(Duration::from_secs(1)).await;

                // WHEN
                let result = cluster.propose(leader, 1).await;

                // THEN
                assert!(matches!(
                    result,
                    Err(ClusterError::NoMajority | ClusterError::NotLeader { .. })
                ));
            }

            #[tokio::test]
            async fn run_of_five_should_keep_their_leader_while_two_followers_are_partitioned() {
                // GIVEN
                let cluster = Cluster::new(5);
                let (leader, term) = settle(&cluster).await;
                let (a, b) = ((leader + 1) % 5, (leader + 2) % 5);
                cluster.isolate(a);
                cluster.isolate(b);

                // WHEN
                cluster.propose_all(0..10).await;
                cluster.advance(Duration::from_secs(3)).await;
                cluster.heal();

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_send_the_catch_up_to_a_blackholed_follower_within_a_term_after_the_heal()
             {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, _) = settle(&cluster).await;
                let follower = (leader + 1) % 3;
                cluster.net.blackholed.lock().unwrap().insert(follower);
                cluster.propose_all(0..10).await;

                // WHEN
                cluster.heal();
                let caught_up = cluster
                    .until(cluster.config(0).term_timeout, |c| {
                        c.status(follower).applied == c.status(leader).commit
                    })
                    .await;

                // THEN
                assert!(caught_up);
            }

            #[tokio::test]
            async fn run_should_keep_its_leader_while_both_followers_restart() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (leader, term) = settle(&cluster).await;
                cluster.propose_all(0..5).await;

                // WHEN
                for follower in [(leader + 1) % 3, (leader + 2) % 3] {
                    cluster.stop(follower);
                    cluster.advance(100 * MS).await;
                    cluster.start(follower);
                    cluster.converge().await;
                }

                cluster.propose_all(5..10).await;

                // THEN
                cluster.converge().await;
                assert_eq!(cluster.leader(), Some(leader));
                assert_eq!(cluster.term(), term);
            }

            #[tokio::test]
            async fn run_should_elect_once_per_stopped_leader_in_a_rolling_restart() {
                // GIVEN
                let cluster = Cluster::new(3);
                let (_, term) = settle(&cluster).await;

                // WHEN
                let mut terms = vec![];

                for index in 0..3 {
                    let before = cluster.term();
                    let leader = cluster.leader() == Some(index);
                    cluster.stop(index);
                    cluster.advance(100 * MS).await;
                    cluster.start(index);
                    cluster.elect().await;
                    cluster.converge().await;
                    cluster.propose_all(index * 3..index * 3 + 3).await;
                    terms.push((leader, cluster.term() - before));
                }

                // THEN
                cluster.converge().await;
                assert!(
                    terms
                        .iter()
                        .all(|(leader, elections)| *elections == u64::from(*leader)),
                    "{terms:?} after {term}"
                );
                assert_eq!(cluster.applied(0), 9);
            }

            #[tokio::test]
            async fn run_with_the_production_timings_should_elect_without_the_first_node_and_resync_it_wiped()
             {
                // GIVEN
                let timings = Timings {
                    heartbeat: 1000 * MS,
                    term: 3000 * MS,
                    factor: 5000 * MS,
                    rpc: 2000 * MS,
                };
                let cluster = Cluster::with_timings(3, 1000, 4 * 1024 * 1024, 1 << 30, timings);
                assert_eq!(cluster.elect().await, 0);
                cluster.propose_all(0..10).await;
                cluster.converge().await;
                let longest_election_delay = timings.term + timings.factor * 2;

                // WHEN
                cluster.stop(0);
                let elected = cluster
                    .until(longest_election_delay, |c| c.leader().is_some())
                    .await;
                cluster.propose_all(10..20).await;
                let term = cluster.term();
                cluster.wipe(0);
                cluster.start(0);
                cluster.converge().await;
                let resynced_term = cluster.term();
                let handed_back = cluster
                    .until(crate::cluster::raft::PREFERRED_AFTER * 2, |c| {
                        c.leader() == Some(0)
                    })
                    .await;

                // THEN
                assert!(elected, "no leader within {longest_election_delay:?}");
                assert_eq!(resynced_term, term);
                assert_eq!(cluster.applied(0), 20);
                assert!(handed_back, "{:?}", cluster.status(0));
                cluster.converge().await;
            }

            #[cfg(not(coverage))]
            fn bench_config(index: u64, size: u64) -> Config {
                let mut config = Config::new(index, size, 7);
                config.heartbeat_interval = 50 * MS;
                config.term_timeout = 1000 * MS;
                config.election_factor = 200 * MS;
                config.rpc_timeout = 500 * MS;
                config.max_log_entries = 10_000;
                config.chunk_size = 1 << 20;
                config
            }

            #[cfg(not(coverage))]
            fn percentile(sorted: &[Duration], p: usize) -> Duration {
                sorted[(sorted.len() * p / 100).min(sorted.len() - 1)]
            }

            #[cfg(not(coverage))]
            async fn bench<L: LogStore<u64, u64>>(name: &str, logs: Vec<L>) {
                let size = logs.len() as u64;
                let net = Arc::new(Net {
                    nodes: Mutex::new(vec![None; size as usize]),
                    ..Default::default()
                });

                for (index, log) in (0..size).zip(logs) {
                    let (machine, staging) = storage();
                    let parts = Parts {
                        config: bench_config(index, size),
                        clock: ClockImpl,
                        log,
                        machine,
                        staging,
                        transport: Arc::new(SimTransport {
                            net: net.clone(),
                            from: index,
                        }),
                        parallelism: 4,
                    };
                    let (node, run) = Node::start(parts).unwrap();
                    tokio::spawn(run);
                    net.nodes.lock().unwrap()[index as usize] = Some(node);
                }

                let leader = loop {
                    if let Some(leader) = (0..size)
                        .filter_map(|i| net.node(i))
                        .find(|n| n.status().borrow().role == Role::Leader)
                    {
                        break leader;
                    }

                    ClockImpl.sleep(10 * MS).await;
                };

                for data in 0..200 {
                    leader.propose(data).await.unwrap();
                }

                let mut latencies = vec![];

                for data in 0..2000 {
                    let start = ClockImpl.instant();
                    leader.propose(data).await.unwrap();
                    latencies.push(ClockImpl.instant().duration_since(start));
                }

                latencies.sort();
                let mut throughput = vec![];

                for clients in [16_u64, 128] {
                    let per_client = 20_000 / clients;
                    let start = ClockImpl.instant();
                    let tasks: Vec<_> = (0..clients)
                        .map(|client| {
                            let leader = leader.clone();
                            tokio::spawn(async move {
                                for data in 0..per_client {
                                    leader.propose(client * per_client + data).await.unwrap();
                                }
                            })
                        })
                        .collect();

                    for task in tasks {
                        task.await.unwrap();
                    }

                    let elapsed = ClockImpl.instant().duration_since(start);
                    throughput.push((
                        clients,
                        (clients * per_client) as f64 / elapsed.as_secs_f64(),
                    ));
                }

                println!(
                    "{name}: sequential p50 {:?} p99 {:?} max {:?}; throughput {}",
                    percentile(&latencies, 50),
                    percentile(&latencies, 99),
                    latencies[latencies.len() - 1],
                    throughput
                        .iter()
                        .map(|(clients, ops)| format!("{clients} clients {ops:.0}/s"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );

                for index in 0..size {
                    if let Some(node) = net.node(index) {
                        node.shutdown();
                    }
                }
            }

            #[cfg(not(coverage))]
            fn file_logs(
                platform: &Arc<agplatform::PlatformImpl>,
                dir: &std::path::Path,
                sync: agdb::SyncMode,
            ) -> Vec<
                crate::cluster::agdb_log::AgdbLog<
                    u64,
                    u64,
                    agdb::FileStorageImpl<agplatform::PlatformImpl>,
                >,
            > {
                (0..3)
                    .map(|index| {
                        let path = dir.join(format!("{sync}_{index}.agdb"));
                        let db = agdb::DbImpl::with_data(
                            agdb::FileStorageImpl::with_platform(
                                platform.clone(),
                                path.to_string_lossy().as_ref(),
                            )
                            .unwrap(),
                        )
                        .unwrap();
                        db.set_sync_mode(sync);
                        crate::cluster::agdb_log::AgdbLog::new(db).unwrap()
                    })
                    .collect()
            }

            // WHY: ignored tests do not run under coverage.
            #[cfg(not(coverage))]
            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            #[ignore = "benchmark: cargo test -p agdb_server --release -- --ignored --nocapture"]
            async fn run_should_report_the_latency_and_throughput_of_proposals() {
                use agplatform::Env;
                use agplatform::Fs;
                use agplatform::Platform;

                // GIVEN
                let platform = Arc::new(agplatform::platform());
                let dir = platform
                    .env()
                    .tmp_dir()
                    .join(format!("agcluster_bench_{}", platform.env().process_id()));
                platform.fs().create_dir_all(&dir).unwrap();

                // WHEN
                bench(
                    "TestLog",
                    (0..3).map(|_| TestLog::<u64, u64>::default()).collect(),
                )
                .await;
                bench(
                    "AgdbLog file, sync none",
                    file_logs(&platform, &dir, agdb::SyncMode::None),
                )
                .await;
                bench(
                    "AgdbLog file, sync commit",
                    file_logs(&platform, &dir, agdb::SyncMode::Commit),
                )
                .await;

                // THEN
                platform.fs().remove_dir_all(&dir).unwrap();
            }

            #[cfg(not(coverage))]
            struct BigMachine {
                machine: TestMachine,
                platform: Arc<agplatform::PlatformImpl>,
                size: u64,
                cold: bool,
            }

            #[cfg(not(coverage))]
            impl StateMachine<u64> for BigMachine {
                type Resource = u64;
                type Output = usize;

                fn access(&self, data: &u64) -> crate::cluster::state_machine::Access<u64> {
                    self.machine.access(data)
                }

                fn apply(&self, index: u64, data: &u64) -> Outcome<u64, usize> {
                    self.machine.apply(index, data)
                }

                fn abandon(&self, index: u64, data: &u64) -> Outcome<u64, usize> {
                    self.machine.abandon(index, data)
                }

                fn stamp(
                    &self,
                    resource: &u64,
                ) -> Result<u64, crate::cluster::state_machine::MachineError> {
                    self.machine.stamp(resource)
                }

                fn snapshot(
                    &self,
                    path: &std::path::Path,
                ) -> Result<(), crate::cluster::state_machine::MachineError> {
                    use agplatform::Fs;
                    use agplatform::Platform;
                    use agplatform::WriteFile;

                    let fs = self.platform.fs();
                    let block: Vec<u8> = (0..4 << 20).map(|i: u32| (i * 31) as u8).collect();
                    fs.write(path, b"").unwrap();
                    let file = fs
                        .open_write_options(path, agplatform::OpenWriteOptions::new())
                        .unwrap();

                    for offset in (0..self.size).step_by(block.len()) {
                        file.write_all_at(&block, offset).unwrap();
                    }

                    file.sync_all().unwrap();

                    if self.cold {
                        fs.write("/proc/sys/vm/drop_caches", "1").unwrap();
                    }

                    Ok(())
                }

                fn install(
                    &self,
                    _: &std::path::Path,
                ) -> Result<(), crate::cluster::state_machine::MachineError> {
                    Ok(())
                }

                fn snapshot_resource(
                    &self,
                    _: &u64,
                    _: &std::path::Path,
                ) -> Result<u64, crate::cluster::state_machine::MachineError> {
                    Err(crate::cluster::state_machine::MachineError(
                        "no resources".to_string(),
                    ))
                }

                fn install_resource(
                    &self,
                    _: &u64,
                    _: &std::path::Path,
                ) -> Result<(), crate::cluster::state_machine::MachineError> {
                    Err(crate::cluster::state_machine::MachineError(
                        "no resources".to_string(),
                    ))
                }
            }

            #[cfg(not(coverage))]
            struct TimedStaging {
                staging: FsStaging<Arc<agplatform::PlatformImpl>>,
                started: Mutex<Option<std::time::Instant>>,
                finished: Mutex<Option<std::time::Instant>>,
            }

            #[cfg(not(coverage))]
            impl Staging for TimedStaging {
                fn create(&self, id: u64) -> Result<std::path::PathBuf, SnapshotError> {
                    self.staging.create(id)
                }

                fn size(&self, id: u64) -> Result<u64, SnapshotError> {
                    self.staging.size(id)
                }

                fn read(&self, id: u64, offset: u64, len: u64) -> Result<Vec<u8>, SnapshotError> {
                    self.staging.read(id, offset, len)
                }

                fn receive(
                    &self,
                    id: u64,
                    offset: u64,
                    data: &[u8],
                ) -> Result<bool, SnapshotError> {
                    if offset == 0 {
                        *self.started.lock().unwrap() = Some(ClockImpl.instant());
                    }

                    self.staging.receive(id, offset, data)
                }

                fn open(&self, id: u64) -> Result<std::path::PathBuf, SnapshotError> {
                    *self.finished.lock().unwrap() = Some(ClockImpl.instant());
                    self.staging.open(id)
                }

                fn remove(&self, id: u64) -> Result<(), SnapshotError> {
                    self.staging.remove(id)
                }
            }

            #[cfg(not(coverage))]
            struct LinkTransport {
                net: Arc<Net>,
                stagings: Vec<Arc<TimedStaging>>,
                bandwidth: Option<f64>,
            }

            #[cfg(not(coverage))]
            impl Transport<u64, u64> for LinkTransport {
                fn send(
                    &self,
                    peer: u64,
                    message: Message<u64, u64>,
                ) -> impl Future<Output = Result<Reply<u64>, StreamError>> + Send {
                    let net = self.net.clone();
                    let bandwidth = self.bandwidth;

                    async move {
                        let bytes = crate::cluster::message::encode(&message);

                        if let Some(bandwidth) = bandwidth {
                            ClockImpl
                                .sleep(Duration::from_secs_f64(bytes.len() as f64 / bandwidth))
                                .await;
                        }

                        let message = crate::cluster::message::decode(&bytes).unwrap();
                        let node = net.node(peer);
                        let reply = match node {
                            Some(node) => node.handle(message).await,
                            None => None,
                        };
                        reply.ok_or_else(|| StreamError::Unreachable("down".to_string()))
                    }
                }

                fn fetch(
                    &self,
                    peer: u64,
                    id: u64,
                    offset: u64,
                    sink: mpsc::Sender<Vec<u8>>,
                ) -> impl Future<Output = Result<(), StreamError>> + Send {
                    let staging = self.stagings[peer as usize].clone();
                    let bandwidth = self.bandwidth;

                    async move {
                        let frames = serve(staging, id, offset, 4 << 20)
                            .await
                            .map_err(|e| StreamError::Unreachable(e.0))?;
                        let mut frames = std::pin::pin!(frames);

                        while let Some(frame) = frames.next().await {
                            let frame = frame.map_err(|e| StreamError::Unreachable(e.0))?;

                            if let Some(bandwidth) = bandwidth {
                                ClockImpl
                                    .sleep(Duration::from_secs_f64(frame.len() as f64 / bandwidth))
                                    .await;
                            }

                            if sink.send(frame).await.is_err() {
                                return Ok(());
                            }
                        }

                        Ok(())
                    }
                }
            }

            #[cfg(not(coverage))]
            async fn snapshot_bench(
                platform: &Arc<agplatform::PlatformImpl>,
                dir: &std::path::Path,
                link: (&str, Option<f64>),
                cold: bool,
            ) {
                let (size, snapshot) = (3_u64, 1_u64 << 30);
                let net = Arc::new(Net {
                    nodes: Mutex::new(vec![None; size as usize]),
                    ..Default::default()
                });
                let stagings: Vec<_> = (0..size)
                    .map(|index| {
                        Arc::new(TimedStaging {
                            staging: FsStaging::new(platform.clone(), dir.join(index.to_string()))
                                .unwrap(),
                            started: Mutex::default(),
                            finished: Mutex::default(),
                        })
                    })
                    .collect();
                let start = |index: u64| {
                    let mut config = bench_config(index, size);
                    config.max_log_entries = 100;
                    config.hold_timeout = config.term_timeout;
                    config.chunk_size = 4 << 20;
                    let parts = Parts {
                        config,
                        clock: ClockImpl,
                        log: TestLog::<u64, u64>::default(),
                        machine: Arc::new(BigMachine {
                            machine: TestMachine::new(Arc::new(TestPlatform::default())),
                            platform: platform.clone(),
                            size: snapshot,
                            cold,
                        }),
                        staging: stagings[index as usize].clone(),
                        transport: Arc::new(LinkTransport {
                            net: net.clone(),
                            stagings: stagings.clone(),
                            bandwidth: link.1,
                        }),
                        parallelism: 4,
                    };
                    let (node, run) = Node::start(parts).unwrap();
                    tokio::spawn(run);
                    net.nodes.lock().unwrap()[index as usize] = Some(node);
                };
                start(0);
                start(1);
                let leader = loop {
                    if let Some(leader) = (0..2)
                        .filter_map(|i| net.node(i))
                        .find(|n| n.status().borrow().role == Role::Leader)
                    {
                        break leader;
                    }

                    ClockImpl.sleep(10 * MS).await;
                };

                for data in 0..1000 {
                    leader.propose(data).await.unwrap();
                }

                for data in 1000.. {
                    if leader.status().borrow().first.index > 0 {
                        break;
                    }

                    leader.propose(data).await.unwrap();
                    ClockImpl.sleep(10 * MS).await;
                }

                start(2);
                let follower = &stagings[2];

                let finished = loop {
                    if let Some(finished) = *follower.finished.lock().unwrap() {
                        break finished;
                    }

                    ClockImpl.sleep(MS).await;
                };

                let elapsed = finished.duration_since(follower.started.lock().unwrap().unwrap());
                println!(
                    "snapshot {} MiB, link {}, {}: {:?}, {:.0} MiB/s",
                    snapshot >> 20,
                    link.0,
                    if cold { "cold" } else { "warm" },
                    elapsed,
                    (snapshot >> 20) as f64 / elapsed.as_secs_f64()
                );

                for index in 0..size {
                    if let Some(node) = net.node(index) {
                        node.shutdown();
                    }
                }
            }

            // WHY: ignored tests do not run under coverage.
            #[cfg(not(coverage))]
            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            #[ignore = "benchmark: cargo test -p agdb_server --release -- --ignored --nocapture"]
            async fn run_should_report_the_throughput_of_a_snapshot_transfer() {
                use agplatform::Env;
                use agplatform::Fs;
                use agplatform::Platform;

                // GIVEN
                let platform = Arc::new(agplatform::platform());
                let dir = platform.env().tmp_dir().join(format!(
                    "agcluster_snapshot_bench_{}",
                    platform.env().process_id()
                ));
                let links = [
                    ("in-process", None),
                    ("10 Gbit/s", Some(1.25e9)),
                    ("1 Gbit/s", Some(1.25e8)),
                ];

                // WHEN
                for cold in [false] {
                    for link in links {
                        snapshot_bench(&platform, &dir, link, cold).await;
                        platform.fs().remove_dir_all(&dir).unwrap();
                    }
                }

                // THEN
                assert!(!platform.fs().exists(&dir).unwrap());
            }
        }
    }
}
