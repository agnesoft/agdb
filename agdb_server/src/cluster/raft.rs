//! The Raft protocol of one node as a pure state machine. The node runtime feeds it every event
//! as an `Input` through `Raft::step(now, input, out)` and carries out the `Effect`s it pushes:
//! writes to the log writer, requests to peers, replies, commits to apply, staging and installs.
//! It does no I/O and reads no clock; the runtime ticks it at `next_deadline` and publishes
//! `status` to readers. Every effect that expects an answer comes back as a matching input. A
//! follower hears its leader also while a message of it in its term is still arriving, and while
//! it holds a reply to an append of it until the append is durable, so a long append does not look
//! like silence. A message of the leader of its term arriving follows that leader again after the
//! follower stood for an election. The status of a follower holds the view of every node its
//! leader sent with the last append, until a term timeout passes without hearing it.
//!
//! Invariants:
//! - The log has two positions. Accepted entries were handed to the writer and are used for log
//!   matching and vote comparisons. Durable entries were confirmed by the writer. A reply that
//!   promises durability (an append ack or a vote grant) is held until the writer confirms the
//!   last write queued before it. The writer is FIFO, so a durable term or vote implies every
//!   earlier append is durable too.
//! - The leader counts itself towards a commit only with its own durable entries. Only entries of
//!   the current term commit by counting. A commit is emitted only up to the durable entries.
//! - The leader is the sole authority over followers. It keeps one stream per follower with at
//!   most one request in flight, so answers arrive in order. A stream outlives a leadership: a
//!   request of an earlier term still holds its slot until answered or timed out.
//! - Resync is a mode of the stream. The log mode streams entries from the next index the
//!   follower may lack and moves it back by the conflict hints until they match; after a failed
//!   request it sends no entries until the follower answers again. The snapshot mode offers a
//!   staged full snapshot at the heartbeat when the follower is behind the pruned log or reports
//!   that it needs one. A resource the follower reports faulted is offered on the same stream,
//!   interleaved with entries once they match, from a copy staged once the leader admitted
//!   everything before the fault. A fault reported again from a later index refuses the copy
//!   under way and the leader stages a later one.
//! - A follower offered a copy fetches it from the leader as one stream from the bytes it stored,
//!   at most one fetch per copy, and answers each offer with the bytes stored. It takes a fetched
//!   chunk only while it follows that leader in that term and replacing or dropping a copy cancels
//!   its fetch. An ended fetch resumes at the next offer.
//! - A follower receiving a snapshot refuses appends and pauses its election timer until the
//!   install ends. A failed install keeps its own data. A resource being installed answers
//!   `Installing` until its install ends, so it is never installed twice at once.
//! - A faulted leader, one with a faulted resource or needing a snapshot, stays the leader: no
//!   node can resync it, so a failure is final and nothing is retried. It records the outcome at
//!   once on a noop entry, the abandons naming the faulted entries and their resources, or the
//!   first entry of its term when it was elected faulted. It keeps its copy once that entry
//!   commits and every other node takes that copy when it admits it. A snapshot it stages stops
//!   below its earliest fault not yet abandoned.
//! - A failed write discards every queued write of its epoch, fails their held replies and
//!   steps down to the recovered durable state. A leader that cannot read its committed log
//!   steps down too: it cannot apply, so its state is no authority, it needs a snapshot.
//! - A node needing a snapshot stands for an election only after one more election delay than
//!   it and counts only the votes of nodes needing one too, so it leads only when no healthy
//!   node can. After that delay it votes for any candidate, also one with a shorter log.
//! - A leader whose oldest write has not finished within twice the term timeout is stalled: it
//!   refuses proposals as `Stalled` and hands its leadership over to the current node heard within
//!   the term timeout that matched the most of its log. A node is current while it matched the
//!   whole log or fell behind or advanced its match within the term timeout. It hands over also to
//!   a node of a lower index, the preferred leader, that replicated healthily and stayed current
//!   for a minute, and on `HandOver`. Handing over, it refuses proposals as `HandingOver`, tells
//!   the target to `TakeOver` once it matched the whole log and gives up after a term timeout or
//!   when the target refuses, and then hands over to a preferred leader no sooner than a minute
//!   later. The target stands at once and the other nodes grant its handover vote even while they
//!   hear the leader.
//! - The log is pruned only below the applied, committed and durable entries, to the configured
//!   entries and bytes, one prune of at most a batch of entries at a time, the next one after it
//!   is written. It keeps the entries of faulted resources for their replay and, on a leader,
//!   within the byte budget the entries followers heard within the hold timeout (or not heard
//!   since the election) lack, from the staged snapshot for a follower receiving or installing
//!   it. A follower accepting entries past the byte budget of its unapplied or faulted ones needs
//!   a snapshot.
//! - A snapshot is staged only for a follower heard within the term timeout. A partial transfer not
//!   being fetched expires after the hold timeout, a staged copy after the term timeout once no
//!   follower heard within the hold timeout streams it, and its file is removed. Failed stages back
//!   off, and so does a follower needing a snapshot again right after one.
//! - An append that times out halves the bytes of the next appends to that follower, down to a
//!   single entry. Every delivered append doubles them again, back to the full size at once when
//!   it reaches the end of the log.
//!
//! Proposals are refused unless this node leads and has heard a majority within the term
//! timeout. An entry larger than an append is refused as it could never be sent,
//! and an entry over the bytes pending apply is refused as busy. `Abandon` tells the runtime that
//! the proposals above the commit lost their leader and may or may not commit. An installed
//! snapshot moves the log past entries this node never applied; the runtime reports their
//! proposals as `ResultUnknown`.

use crate::cluster::config::Config;
use crate::cluster::log_store::Data;
use crate::cluster::log_store::HardState;
use crate::cluster::log_store::Key;
use crate::cluster::log_store::LogOp;
use crate::cluster::log_store::LogState;
use crate::cluster::log_view::LogView;
use crate::cluster::message::Abandon;
use crate::cluster::message::Body;
use crate::cluster::message::Chunk;
use crate::cluster::message::Entry;
use crate::cluster::message::Fault;
use crate::cluster::message::LogId;
use crate::cluster::message::Message;
use crate::cluster::message::NodeView;
use crate::cluster::message::Payload;
use crate::cluster::message::Reply;
use crate::cluster::message::ReplyBody;
use crate::cluster::message::ResourceMeta;
use crate::cluster::message::SizedId;
use crate::cluster::message::SnapshotMeta;
use crate::cluster::writer::Recovered;
use agdb::AgdbSerialize;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::collections::btree_map;
use std::time::Duration;
use std::time::Instant;

const MAX_PRUNE: u64 = 4096;
pub(crate) const PREFERRED_AFTER: Duration = Duration::from_secs(60);
const SNAPSHOT_BACKOFF_MAX: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Follower,
    PreCandidate,
    Candidate,
    Leader,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClusterError {
    NotLeader { leader: Option<u64> },
    NoMajority,
    LeadershipLost,
    Interrupted,
    ResultUnknown { index: u64 },
    TooLarge,
    Busy,
    Shutdown,
    Stalled,
    HandingOver { to: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamError {
    Unreachable(String),
    Timeout,
    Compacted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    PreVote,
    Vote,
    TakeOver,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StagedSnapshot {
    pub id: u64,
    pub index: u64,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StagedResource {
    pub id: u64,
    pub stamp: u64,
    pub size: u64,
    pub admitted: u64,
}

#[derive(Debug)]
pub enum Input<T, R> {
    Tick,
    Propose {
        id: u64,
        data: T,
    },
    Message {
        id: u64,
        message: Message<T, R>,
    },
    Receiving {
        from: u64,
        term: u64,
    },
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
    Persisted {
        job: u64,
    },
    WriteFailed {
        epoch: u64,
        recovered: Option<Recovered>,
    },
    Fetched {
        id: u64,
        fetch: u64,
        chunk: Chunk,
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
    },
    Faulted {
        fault: Fault<R>,
    },
    NeedsSnapshot,
    LogUnreadable,
    SnapshotStaged {
        staged: Option<StagedSnapshot>,
    },
    ResourceStaged {
        resource: R,
        staged: Option<StagedResource>,
    },
    Installed {
        last: Option<LogId>,
    },
    ResourceInstalled {
        resource: R,
        ok: bool,
    },
    HoldLog {
        hold: bool,
    },
    HandOver,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outbound<R> {
    Append {
        term: u64,
        prev: LogId,
        from: u64,
        to: u64,
        commit: u64,
        max: u64,
    },
    Offer {
        term: u64,
        target: Target<R>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target<R> {
    Snapshot(SnapshotMeta),
    Resource(ResourceMeta<R>),
}

impl<R> Target<R> {
    pub fn id(&self) -> u64 {
        match self {
            Target::Snapshot(meta) => meta.id,
            Target::Resource(meta) => meta.id,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect<T, R> {
    Write {
        job: u64,
        epoch: u64,
        ops: Vec<LogOp<T, R>>,
    },
    Send {
        peer: u64,
        outbound: Outbound<R>,
    },
    Control {
        peer: u64,
        kind: ControlKind,
        message: Message<T, R>,
    },
    Reply {
        id: u64,
        reply: Reply<R>,
    },
    Proposed {
        id: u64,
        index: u64,
    },
    Refused {
        id: u64,
        error: ClusterError,
    },
    Commit {
        index: u64,
    },
    Abandon {
        after: u64,
    },
    Fetch {
        fetch: u64,
        peer: u64,
        target: Target<R>,
        offset: u64,
    },
    CancelFetch {
        fetch: u64,
    },
    StoreChunk {
        id: u64,
        target: Target<R>,
        chunk: Chunk,
    },
    StageSnapshot {
        upto: u64,
    },
    AbandonFaults {
        index: u64,
        resources: Vec<R>,
        snapshot: bool,
    },
    StageResource {
        resource: R,
        since: u64,
    },
    Install {
        meta: SnapshotMeta,
    },
    InstallResource {
        meta: ResourceMeta<R>,
    },
    RemoveStaged {
        id: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerMode {
    Probe,
    Replicate,
    Snapshot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PeerStatus<R> {
    pub matched: u64,
    pub applied: u64,
    pub mode: PeerMode,
    pub resync: Option<R>,
    pub faults: Vec<Fault<R>>,
}

impl<R> From<&PeerStatus<R>> for NodeView {
    fn from(peer: &PeerStatus<R>) -> Self {
        NodeView {
            applied: peer.applied,
            live: peer.mode != PeerMode::Probe,
            resync: peer.mode == PeerMode::Snapshot
                || peer.resync.is_some()
                || !peer.faults.is_empty(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status<R> {
    pub index: u64,
    pub term: u64,
    pub role: Role,
    pub leader: Option<u64>,
    pub commit: u64,
    pub applied: u64,
    pub first: LogId,
    pub last: LogId,
    pub durable: u64,
    pub installing: bool,
    pub install_failures: u64,
    pub faults: Vec<Fault<R>>,
    pub needs_snapshot: bool,
    pub peers: Vec<PeerStatus<R>>,
    pub view: Vec<NodeView>,
    pub vote: Option<Vote>,
}

/// The last pre-vote or vote request this node answered and why it refused it, if it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vote {
    pub from: u64,
    pub term: u64,
    pub pre: bool,
    pub refused: Option<&'static str>,
}

const STALE_TERM: &str = "its term is not newer";
const LEADER: &str = "this node is the leader";
const HEARS_LEADER: &str = "this node hears the leader";
const BEHIND: &str = "its log is behind";
const UNINFORMED: &str = "this node restarted within the term timeout";
const CAMPAIGNING: &str = "this node is a candidate or the leader of the term";
const VOTED: &str = "this node voted for another in the term";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamMode {
    Log,
    Snapshot { offset: u64 },
}

#[derive(Clone, Debug)]
enum Rpc<R> {
    Append { commit: u64, to: Option<u64> },
    Snapshot { last: LogId },
    Resource { resource: R, size: u64 },
}

#[derive(Clone, Debug)]
struct InFlight<R> {
    term: u64,
    rpc: Rpc<R>,
}

#[derive(Clone, Debug)]
struct ResourceTransfer<R> {
    fault: Fault<R>,
    offered: Option<Instant>,
}

#[derive(Clone, Debug)]
struct ResyncQueue<R> {
    faults: Vec<Fault<R>>,
    current: Option<ResourceTransfer<R>>,
    done: Vec<(Fault<R>, Instant)>,
    turn: bool,
}

impl<R: Key> ResyncQueue<R> {
    fn new() -> Self {
        Self {
            faults: vec![],
            current: None,
            done: vec![],
            turn: false,
        }
    }

    fn reset(&mut self) {
        self.current = None;
        self.done.clear();
    }

    fn pick(&mut self, own: &[Fault<R>], now: Instant, expiry: Duration, streaming_snapshot: bool) {
        let healthy = |f: &Fault<R>| !own.iter().any(|o| o.resource == f.resource);
        self.done.retain(|(_, at)| now < *at + expiry);

        if let Some(current) = &self.current
            && (!self.faults.contains(&current.fault) || !healthy(&current.fault))
        {
            self.current = None;
        }

        if self.current.is_some() || streaming_snapshot {
            return;
        }

        let done = &self.done;
        self.current = self
            .faults
            .iter()
            .find(|f| healthy(f) && !done.iter().any(|(r, _)| r == *f))
            .map(|fault| ResourceTransfer {
                fault: fault.clone(),
                offered: None,
            });
    }

    fn received(&mut self, resource: &R, offset: u64, size: u64, now: Instant) {
        if let Some(current) = &mut self.current
            && current.fault.resource == *resource
            && offset >= size
        {
            self.done.push((current.fault.clone(), now));
            self.current = None;
        }
    }

    fn restart(&mut self) {
        if let Some(current) = &mut self.current {
            current.offered = None;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Backoff {
    delay: Duration,
}

impl Backoff {
    fn next(&mut self, config: &Config) -> Duration {
        self.next_up_to(config, config.backoff_max)
    }

    fn next_snapshot(&mut self, config: &Config) -> Duration {
        self.next_up_to(config, config.backoff_max.max(SNAPSHOT_BACKOFF_MAX))
    }

    fn next_up_to(&mut self, config: &Config, max: Duration) -> Duration {
        self.delay = if self.delay.is_zero() {
            config.backoff_min
        } else {
            (self.delay * 2).min(max)
        };
        self.delay
    }
}

#[derive(Clone, Debug)]
struct Peer<R> {
    matched: u64,
    next: u64,
    mode: StreamMode,
    in_flight: Option<InFlight<R>>,
    retry_at: Option<Instant>,
    last_sent: Option<Instant>,
    offered: Option<Instant>,
    heard: Option<Instant>,
    commit_sent: u64,
    applied: u64,
    resync: ResyncQueue<R>,
    needs_snapshot: bool,
    failing: bool,
    transferred: bool,
    snapshot_backoff: Backoff,
    healthy_since: Option<Instant>,
    matched_at: Option<Instant>,
    behind_since: Option<Instant>,
    shrink: u32,
}

impl<R: Key> Peer<R> {
    fn new(next: u64) -> Self {
        Self {
            matched: 0,
            next,
            mode: StreamMode::Log,
            in_flight: None,
            retry_at: None,
            last_sent: None,
            offered: None,
            heard: None,
            commit_sent: 0,
            applied: 0,
            resync: ResyncQueue::new(),
            needs_snapshot: false,
            failing: false,
            transferred: false,
            snapshot_backoff: Backoff::default(),
            healthy_since: None,
            matched_at: None,
            behind_since: None,
            shrink: 0,
        }
    }

    fn current(&self, now: Instant, config: &Config) -> bool {
        [self.matched_at, self.behind_since]
            .into_iter()
            .flatten()
            .any(|at| now < at + config.term_timeout)
            || self.behind_since.is_none()
    }

    fn replicating(&self) -> bool {
        self.mode == StreamMode::Log && self.matched + 1 == self.next && !self.failing
    }

    fn heard(&self, now: Instant, config: &Config) -> bool {
        let at = self.in_flight.as_ref().and(self.last_sent).unwrap_or(now);
        self.heard
            .is_some_and(|heard| at < heard + config.term_timeout)
    }

    fn held(&self, now: Instant, config: &Config, elected: Option<Instant>) -> bool {
        self.heard
            .max(elected)
            .is_some_and(|heard| now < heard + config.hold_timeout)
    }

    fn floor(&self, stage: &SnapshotStage) -> Option<u64> {
        match (self.mode, stage) {
            (StreamMode::Snapshot { .. }, SnapshotStage::Staged { meta, .. }) => {
                Some(meta.last.index)
            }
            (StreamMode::Snapshot { .. }, SnapshotStage::Staging { from }) => Some(*from),
            (StreamMode::Snapshot { .. }, SnapshotStage::None) => None,
            (StreamMode::Log, _) if self.transferred => Some(self.next - 1),
            (StreamMode::Log, _) => Some(self.matched),
        }
    }

    fn start_snapshot(&mut self, now: Instant, config: &Config) {
        self.mode = StreamMode::Snapshot { offset: 0 };
        self.offered = None;

        if std::mem::take(&mut self.transferred) {
            self.retry_at = Some(now + self.snapshot_backoff.next_snapshot(config));
        }
    }
}

#[derive(Clone, Debug)]
enum RoleState<R> {
    Follower,
    PreCandidate {
        votes: BTreeSet<u64>,
    },
    Candidate {
        votes: BTreeSet<u64>,
        campaign_job: Option<u64>,
        handover: bool,
    },
    Leader {
        abandoning: Option<(u64, Vec<Abandon<R>>)>,
    },
}

impl<R> RoleState<R> {
    fn kind(&self) -> Role {
        match self {
            RoleState::Follower => Role::Follower,
            RoleState::PreCandidate { .. } => Role::PreCandidate,
            RoleState::Candidate { .. } => Role::Candidate,
            RoleState::Leader { .. } => Role::Leader,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PendingJob {
    job: u64,
    last: u64,
    hard: Option<HardState>,
}

#[derive(Clone, Debug)]
struct Deferred {
    job: u64,
    id: u64,
    body: ReplyBody,
}

#[derive(Debug)]
struct Durability {
    epoch: u64,
    next_job: u64,
    jobs: VecDeque<PendingJob>,
    hard: HardState,
    deferred: VecDeque<Deferred>,
    emitted: u64,
    pruning: Option<u64>,
}

impl Durability {
    fn new(hard: HardState, emitted: u64) -> Self {
        Self {
            epoch: 0,
            next_job: 0,
            jobs: VecDeque::new(),
            hard,
            deferred: VecDeque::new(),
            emitted,
            pruning: None,
        }
    }

    fn write<T, R>(
        &mut self,
        ops: Vec<LogOp<T, R>>,
        last: u64,
        hard: Option<HardState>,
    ) -> Effect<T, R> {
        self.next_job += 1;
        self.jobs.push_back(PendingJob {
            job: self.next_job,
            last,
            hard,
        });
        Effect::Write {
            job: self.next_job,
            epoch: self.epoch,
            ops,
        }
    }

    fn truncate(&mut self, after: u64) {
        for job in &mut self.jobs {
            job.last = job.last.min(after);
        }
    }

    fn defer(
        &mut self,
        id: u64,
        body: ReplyBody,
        durable: u64,
        hard: HardState,
    ) -> Option<ReplyBody> {
        let needs_durable = match body {
            ReplyBody::Appended { matched } => matched > durable || self.hard != hard,
            ReplyBody::Granted => self.hard != hard,
            _ => false,
        };

        match self.jobs.back() {
            Some(job) if needs_durable => {
                self.deferred.push_back(Deferred {
                    job: job.job,
                    id,
                    body,
                });
                None
            }
            _ => Some(body),
        }
    }

    fn holds_append(&self) -> bool {
        self.deferred
            .iter()
            .any(|d| matches!(d.body, ReplyBody::Appended { .. }))
    }

    fn persisted(&mut self, job: u64, log: &mut LogView) -> Vec<(u64, ReplyBody)> {
        while let Some(front) = self.jobs.front().copied()
            && front.job <= job
        {
            self.jobs.pop_front();
            log.durable = log.durable.max(front.last).min(log.last.index);

            if let Some(hard) = front.hard {
                self.hard = hard;
            }
        }

        let mut released = vec![];

        while let Some(front) = self.deferred.front()
            && front.job <= job
        {
            let deferred = self.deferred.pop_front().expect("front exists");
            let body = match deferred.body {
                ReplyBody::Appended { matched } => ReplyBody::Appended {
                    matched: matched.min(log.durable),
                },
                body => body,
            };
            released.push((deferred.id, body));
        }

        released
    }

    fn fail(&mut self, epoch: u64, hard: Option<HardState>) -> Option<Vec<u64>> {
        if epoch != self.epoch {
            return None;
        }

        self.epoch += 1;
        self.jobs.clear();
        self.pruning = None;

        if let Some(hard) = hard {
            self.hard = hard;
        }

        Some(self.deferred.drain(..).map(|d| d.id).collect())
    }

    fn commit(&mut self, commit: u64, durable: u64) -> Option<u64> {
        let commit = commit.min(durable);
        (commit > self.emitted).then(|| {
            self.emitted = commit;
            commit
        })
    }

    fn reset(&mut self, index: u64) {
        self.truncate(index);
        self.emitted = index;
    }
}

#[derive(Clone, Copy, Debug)]
struct Handover {
    peer: u64,
    until: Instant,
    sent: bool,
}

#[derive(Debug)]
struct LeaderView {
    nodes: Vec<NodeView>,
    until: Instant,
}

#[derive(Debug)]
struct Timers {
    election_at: Instant,
    sit_out: Instant,
    heard: Option<Instant>,
    elected: Option<Instant>,
    uninformed_until: Option<Instant>,
    last_step: Instant,
}

#[derive(Clone, Debug)]
enum SnapshotStage {
    None,
    Staging { from: u64 },
    Staged { meta: SnapshotMeta, used: Instant },
}

#[derive(Clone, Debug)]
enum ResourceStage<R> {
    Staging {
        since: u64,
    },
    Staged {
        meta: ResourceMeta<R>,
        used: Instant,
    },
}

fn remove_staged<T, R>(id: Option<u64>) -> Option<Effect<T, R>> {
    id.map(|id| Effect::RemoveStaged { id })
}

impl SnapshotStage {
    fn staged(&self) -> Option<u64> {
        match self {
            SnapshotStage::Staged { meta, .. } => Some(meta.id),
            _ => None,
        }
    }
}

impl<R> ResourceStage<R> {
    fn staged(&self) -> Option<u64> {
        match self {
            ResourceStage::Staged { meta, .. } => Some(meta.id),
            ResourceStage::Staging { .. } => None,
        }
    }
}

#[derive(Debug)]
struct Stages<R> {
    snapshot: SnapshotStage,
    resources: BTreeMap<R, ResourceStage<R>>,
    snapshot_backoff: Backoff,
    resource_backoff: BTreeMap<R, (Backoff, Instant)>,
}

#[derive(Clone, Debug)]
struct PartialReceive<M> {
    meta: M,
    leader: u64,
    term: u64,
    offset: u64,
    storing: Option<u64>,
    fetch: Option<u64>,
    touched: Instant,
}

impl<M> PartialReceive<M> {
    fn new(meta: M, leader: u64, term: u64, now: Instant) -> Self {
        Self {
            meta,
            leader,
            term,
            offset: 0,
            storing: None,
            fetch: None,
            touched: now,
        }
    }

    fn offered<T, R>(
        &mut self,
        now: Instant,
        fetches: &mut u64,
        target: Target<R>,
        out: &mut Vec<Effect<T, R>>,
    ) {
        self.touched = now;

        if self.fetch.is_none() && self.storing.is_none() {
            *fetches += 1;
            self.fetch = Some(*fetches);
            out.push(Effect::Fetch {
                fetch: *fetches,
                peer: self.leader,
                target,
                offset: self.offset,
            });
        }
    }

    fn take(&mut self, now: Instant, chunk: &Chunk, size: u64) -> Option<ReplyBody> {
        self.touched = now;
        let end = chunk.offset + chunk.data.len() as u64;

        if chunk.offset != self.offset || self.storing.is_some() {
            return Some(ReplyBody::Received {
                offset: self.offset,
            });
        }

        if end > size {
            return Some(ReplyBody::Failed);
        }

        self.storing = Some(end);
        None
    }

    fn discard<T, R>(&self, id: u64, out: &mut Vec<Effect<T, R>>) {
        if let Some(fetch) = self.fetch {
            out.push(Effect::CancelFetch { fetch });
        }

        if self.storing.is_none() {
            out.push(Effect::RemoveStaged { id });
        }
    }
}

#[derive(Debug)]
struct Installs<R> {
    fetches: u64,
    installing: bool,
    failures: u64,
    snapshot: Option<PartialReceive<SnapshotMeta>>,
    resources: BTreeMap<R, PartialReceive<ResourceMeta<R>>>,
    resources_installing: BTreeSet<R>,
}

#[derive(Debug)]
pub struct Raft<T, R> {
    config: Config,
    role: RoleState<R>,
    hard: HardState,
    leader: Option<u64>,
    log: LogView,
    commit: u64,
    applied: u64,
    durability: Durability,
    timers: Timers,
    peers: Vec<Peer<R>>,
    stages: Stages<R>,
    installs: Installs<R>,
    faults: Vec<Fault<R>>,
    needs_snapshot: bool,
    log_unreadable: bool,
    view: Option<LeaderView>,
    hold: Option<u64>,
    stall: Option<(u64, Instant)>,
    handover: Option<Handover>,
    take_back_after: Option<Instant>,
    vote: Option<Vote>,
    _data: std::marker::PhantomData<T>,
}

impl<T: Data, R: Key> Raft<T, R> {
    pub fn new(config: Config, state: LogState, ids: &[SizedId], now: Instant) -> Self {
        let log = LogView::new(state.first, ids);
        let peers = (0..config.size)
            .map(|_| Peer::new(log.last.index + 1))
            .collect();
        let restarted = config.size > 1 && state.hard.term > 0;

        Self {
            timers: Timers {
                election_at: now + config.election_factor * config.index as u32,
                sit_out: now,
                heard: None,
                elected: None,
                uninformed_until: restarted.then(|| now + config.term_timeout),
                last_step: now,
            },
            commit: log.first.index,
            applied: log.first.index,
            durability: Durability::new(state.hard, log.first.index),
            role: RoleState::Follower,
            hard: state.hard,
            leader: None,
            log,
            peers,
            stages: Stages {
                snapshot: SnapshotStage::None,
                resources: BTreeMap::new(),
                snapshot_backoff: Backoff::default(),
                resource_backoff: BTreeMap::new(),
            },
            installs: Installs {
                fetches: 0,
                installing: false,
                failures: 0,
                snapshot: None,
                resources: BTreeMap::new(),
                resources_installing: BTreeSet::new(),
            },
            faults: vec![],
            needs_snapshot: false,
            log_unreadable: false,
            view: None,
            hold: None,
            stall: None,
            handover: None,
            take_back_after: None,
            vote: None,
            config,
            _data: std::marker::PhantomData,
        }
    }

    pub fn step(&mut self, now: Instant, input: Input<T, R>, out: &mut Vec<Effect<T, R>>) {
        match input {
            Input::Tick => self.tick(now, out),
            Input::Propose { id, data } => self.propose(now, id, data, out),
            Input::Message { id, message } => self.receive(now, id, message, out),
            Input::Receiving { from, term } => self.receiving(now, from, term, out),
            Input::Replied { peer, result } => self.replied(now, peer, result, out),
            Input::Answered {
                peer,
                kind,
                term,
                result,
            } => self.answered(now, peer, kind, term, result, out),
            Input::Persisted { job } => self.persisted(now, job, out),
            Input::WriteFailed { epoch, recovered } => {
                self.write_failed(now, epoch, recovered, out)
            }
            Input::Fetched { id, fetch, chunk } => self.fetched(now, id, fetch, chunk, out),
            Input::FetchEnded { fetch } => self.fetch_ended(fetch),
            Input::ChunkStored { id, target, ok } => self.chunk_stored(id, target, ok, out),
            Input::Applied { index } => {
                self.applied = self.applied.max(index);
                self.prune(now, out);
            }
            Input::Faulted { fault } => self.faulted(now, fault, out),
            Input::NeedsSnapshot => self.snapshot_needed(now, out),
            Input::LogUnreadable => {
                self.log_unreadable = true;
                self.snapshot_needed(now, out);
            }
            Input::SnapshotStaged { staged } => self.snapshot_staged(now, staged, out),
            Input::ResourceStaged { resource, staged } => {
                self.resource_staged(now, resource, staged, out)
            }
            Input::Installed { last } => self.installed(last, out),
            Input::ResourceInstalled { resource, ok } => {
                self.installs.resources_installing.remove(&resource);

                if ok {
                    self.faults.retain(|f| f.resource != resource);
                }
            }
            Input::HoldLog { hold } => self.hold = hold.then(|| self.prunable()),
            Input::HandOver => self.hand_over(now, self.handover_target(now), out),
        }

        self.track_stall(now);
        self.expire(now, out);
        self.timers.last_step = now;
    }

    fn expire(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        let partial = self.config.hold_timeout;
        let unused = self.config.term_timeout;

        if let Some(recv) = &self.installs.snapshot
            && !self.installs.installing
            && recv.storing.is_none()
            && recv.fetch.is_none()
            && now >= recv.touched + partial
        {
            out.push(Effect::RemoveStaged { id: recv.meta.id });
            self.installs.snapshot = None;
        }

        out.extend(
            self.installs
                .resources
                .extract_if(.., |_, recv| {
                    recv.storing.is_none() && recv.fetch.is_none() && now >= recv.touched + partial
                })
                .map(|(_, recv)| Effect::RemoveStaged { id: recv.meta.id }),
        );

        let leader = self.is_leader();
        let streaming = self.peers.iter().any(|p| {
            leader
                && matches!(p.mode, StreamMode::Snapshot { .. })
                && p.held(now, &self.config, self.timers.elected)
        });

        if let SnapshotStage::Staged { meta, used } = &self.stages.snapshot
            && !streaming
            && now >= *used + unused
        {
            out.push(Effect::RemoveStaged { id: meta.id });
            self.stages.snapshot = SnapshotStage::None;
        }

        let resyncing: BTreeSet<&R> = self
            .peers
            .iter()
            .filter(|p| leader && p.held(now, &self.config, self.timers.elected))
            .filter_map(|p| p.resync.current.as_ref())
            .map(|r| &r.fault.resource)
            .collect();
        self.stages
            .resource_backoff
            .retain(|resource, _| resyncing.contains(resource));
        out.extend(
            self.stages
                .resources
                .extract_if(.., |resource, stage| {
                    matches!(stage, ResourceStage::Staged { used, .. } if now >= *used + unused)
                        && !resyncing.contains(resource)
                })
                .filter_map(|(_, stage)| remove_staged(stage.staged())),
        );
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.timer_deadline()
            .into_iter()
            .chain(self.view.as_ref().map(|view| view.until))
            .min()
    }

    fn timer_deadline(&self) -> Option<Instant> {
        match &self.role {
            RoleState::Follower => (!self.installs.installing).then_some(self.stand_at()),
            RoleState::PreCandidate { .. } | RoleState::Candidate { .. } => {
                Some(self.timers.election_at)
            }
            RoleState::Leader { .. } => {
                let mut at: Option<Instant> = None;

                for (i, peer) in self.peers.iter().enumerate() {
                    if i as u64 == self.config.index || peer.in_flight.is_some() {
                        continue;
                    }

                    let due = peer.retry_at.unwrap_or_else(|| {
                        peer.last_sent.map_or(self.timers.last_step, |s| {
                            s + self.config.heartbeat_interval
                        })
                    });
                    at = Some(at.map_or(due, |at| at.min(due)));
                }

                at
            }
        }
    }

    pub fn view(&self) -> Vec<NodeView> {
        self.peer_statuses().iter().map(NodeView::from).collect()
    }

    pub fn status(&self) -> Status<R> {
        let peers = self.peer_statuses();
        let view = if self.is_leader() {
            peers.iter().map(NodeView::from).collect()
        } else {
            self.view
                .as_ref()
                .map(|view| view.nodes.clone())
                .unwrap_or_default()
        };

        Status {
            index: self.config.index,
            term: self.hard.term,
            role: self.role.kind(),
            leader: self.leader,
            commit: self.commit,
            applied: self.applied,
            first: self.log.first,
            last: self.log.last,
            durable: self.log.durable,
            installing: self.installs.installing,
            install_failures: self.installs.failures,
            faults: self.faults.clone(),
            needs_snapshot: self.needs_snapshot,
            peers,
            view,
            vote: self.vote,
        }
    }

    fn peer_statuses(&self) -> Vec<PeerStatus<R>> {
        if self.is_leader() {
            self.peers
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    if i as u64 == self.config.index {
                        return PeerStatus {
                            matched: self.log.durable,
                            applied: self.applied,
                            mode: PeerMode::Replicate,
                            resync: None,
                            faults: self.faults.clone(),
                        };
                    }

                    PeerStatus {
                        matched: p.matched,
                        applied: p.applied,
                        mode: match p.mode {
                            StreamMode::Snapshot { .. } => PeerMode::Snapshot,
                            StreamMode::Log if p.replicating() => PeerMode::Replicate,
                            StreamMode::Log => PeerMode::Probe,
                        },
                        resync: p.resync.current.as_ref().map(|r| r.fault.resource.clone()),
                        faults: p.resync.faults.clone(),
                    }
                })
                .collect()
        } else {
            vec![]
        }
    }

    pub fn term(&self) -> u64 {
        self.hard.term
    }

    pub fn last(&self) -> LogId {
        self.log.last
    }

    pub fn durable(&self) -> u64 {
        self.log.durable
    }

    pub fn is_leader(&self) -> bool {
        matches!(self.role, RoleState::Leader { .. })
    }

    fn is_follower(&self) -> bool {
        matches!(self.role, RoleState::Follower)
    }

    fn tick(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        if self.view.as_ref().is_some_and(|view| now >= view.until) {
            self.view = None;
        }

        if let Some(due) = self.timer_deadline() {
            let late = now.saturating_duration_since(due);

            if late > self.config.heartbeat_interval && self.is_follower() {
                self.timers.election_at = now + self.config.heartbeat_interval * 2;
            }
        }

        if self.holds_leader_request() {
            self.hear_leader(now);
        }

        match &mut self.role {
            RoleState::Follower => {
                if !self.installs.installing && now >= self.stand_at() {
                    self.start_pre_vote(now, out);
                }
            }
            RoleState::PreCandidate { .. } | RoleState::Candidate { .. } => {
                if now >= self.timers.election_at {
                    self.start_pre_vote(now, out);
                }
            }
            RoleState::Leader { .. } => {
                self.lead(now, out);
                self.pump_all(now, out);
            }
        }
    }

    fn track_stall(&mut self, now: Instant) {
        let front = self.durability.jobs.front().map(|job| job.job);

        if self.stall.map(|(job, _)| job) != front {
            self.stall = front.map(|job| (job, now));
        }
    }

    fn stalled(&self, now: Instant) -> bool {
        self.stall
            .is_some_and(|(_, since)| now >= since + self.config.term_timeout * 2)
    }

    pub fn is_handing_over(&self, now: Instant) -> bool {
        self.handing_over(now).is_some()
    }

    fn handing_over(&self, now: Instant) -> Option<u64> {
        self.handover
            .filter(|handover| now < handover.until)
            .map(|handover| handover.peer)
    }

    fn lead(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        for p in self.others() {
            let last = self.log.last.index;
            let peer = &mut self.peers[p as usize];

            if peer.matched == last {
                peer.behind_since = None;
            } else {
                peer.behind_since.get_or_insert(now);
            }

            let peer = &self.peers[p as usize];
            let healthy = peer.heard(now, &self.config)
                && peer.current(now, &self.config)
                && peer.replicating()
                && !peer.needs_snapshot
                && peer.resync.faults.is_empty();
            let peer = &mut self.peers[p as usize];

            if healthy {
                peer.healthy_since.get_or_insert(now);
            } else {
                peer.healthy_since = None;
            }
        }

        if self.handover.is_some_and(|handover| now >= handover.until) {
            self.take_back_after = Some(now + PREFERRED_AFTER);
        }

        if self.handing_over(now).is_none() {
            let target = if self.stalled(now) {
                self.handover_target(now)
            } else {
                self.preferred(now)
            };
            self.handover = None;
            self.hand_over(now, target, out);
        }
    }

    fn handover_target(&self, now: Instant) -> Option<u64> {
        self.others()
            .filter(|p| {
                let peer = &self.peers[*p as usize];
                peer.heard(now, &self.config)
                    && peer.current(now, &self.config)
                    && !peer.needs_snapshot
            })
            .max_by_key(|p| (self.peers[*p as usize].matched, std::cmp::Reverse(*p)))
    }

    fn preferred(&self, now: Instant) -> Option<u64> {
        if self.take_back_after.is_some_and(|after| now < after) {
            return None;
        }

        (0..self.config.index).find(|p| {
            self.peers[*p as usize]
                .healthy_since
                .is_some_and(|since| now >= since + PREFERRED_AFTER)
        })
    }

    fn hand_over(&mut self, now: Instant, target: Option<u64>, out: &mut Vec<Effect<T, R>>) {
        if let Some(peer) = target
            && self.is_leader()
        {
            self.handover = Some(Handover {
                peer,
                until: now + self.config.term_timeout,
                sent: false,
            });
            self.take_over(out);
        }
    }

    fn take_over(&mut self, out: &mut Vec<Effect<T, R>>) {
        let last = self.log.last.index;

        if let Some(handover) = &mut self.handover
            && !handover.sent
            && self.peers[handover.peer as usize].matched == last
        {
            handover.sent = true;
            let peer = handover.peer;
            let message = self.message(peer, self.hard.term, Body::TakeOver);
            out.push(Effect::Control {
                peer,
                kind: ControlKind::TakeOver,
                message,
            });
        }
    }

    fn propose(&mut self, now: Instant, id: u64, data: T, out: &mut Vec<Effect<T, R>>) {
        let entry: Entry<T, R> = Entry {
            index: self.log.last.index + 1,
            term: self.hard.term,
            payload: Payload::Data(data),
            abandons: vec![],
        };
        let size = entry.serialized_size();

        let error = if !self.is_leader() {
            Some(ClusterError::NotLeader {
                leader: self.leader,
            })
        } else if self.stalled(now) {
            Some(ClusterError::Stalled)
        } else if let Some(to) = self.handing_over(now) {
            Some(ClusterError::HandingOver { to })
        } else if !self.hears_majority(now) {
            Some(ClusterError::NoMajority)
        } else if size > self.config.max_append_size {
            Some(ClusterError::TooLarge)
        } else if self.log.bytes(self.applied, self.log.last.index) + size
            > self.config.max_pending_bytes
        {
            Some(ClusterError::Busy)
        } else {
            None
        };

        if let Some(error) = error {
            out.push(Effect::Refused { id, error });
            return;
        }

        let index = self.append_entry(entry, size, out);
        out.push(Effect::Proposed { id, index });
        self.pump_all(now, out);
    }

    fn append(
        &mut self,
        payload: Payload<T>,
        abandons: Vec<Abandon<R>>,
        out: &mut Vec<Effect<T, R>>,
    ) -> u64 {
        let entry = Entry {
            index: self.log.last.index + 1,
            term: self.hard.term,
            payload,
            abandons,
        };
        let size = entry.serialized_size();
        self.append_entry(entry, size, out)
    }

    fn append_entry(&mut self, entry: Entry<T, R>, size: u64, out: &mut Vec<Effect<T, R>>) -> u64 {
        self.log.push(entry.id(), size);
        self.write(vec![LogOp::Append(vec![entry])], None, out);
        self.log.last.index
    }

    fn write(
        &mut self,
        ops: Vec<LogOp<T, R>>,
        hard: Option<HardState>,
        out: &mut Vec<Effect<T, R>>,
    ) {
        out.push(self.durability.write(ops, self.log.last.index, hard));
    }

    fn write_hard(&mut self, out: &mut Vec<Effect<T, R>>) {
        let hard = self.hard;
        self.write(vec![LogOp::Hard(hard)], Some(hard), out);
    }

    fn hears_leader(&self, now: Instant) -> bool {
        self.holds_leader_request()
            || (self.is_follower()
                && self.leader.is_some()
                && self
                    .timers
                    .heard
                    .is_some_and(|heard| now < heard + self.config.term_timeout))
    }

    fn holds_leader_request(&self) -> bool {
        self.is_follower() && self.leader.is_some() && self.durability.holds_append()
    }

    fn hear_leader(&mut self, now: Instant) {
        self.timers.heard = Some(now);
        self.timers.election_at = now + self.config.election_delay();
        self.timers.sit_out = now + self.config.election_delay() * 2;
    }

    fn stand_at(&self) -> Instant {
        if self.needs_snapshot {
            self.timers.election_at.max(self.timers.sit_out)
        } else {
            self.timers.election_at
        }
    }

    fn sat_out(&self, now: Instant) -> bool {
        self.log_unreadable && now >= self.timers.sit_out
    }

    fn votable(&self, now: Instant, last: LogId) -> bool {
        self.up_to_date(last) || self.sat_out(now)
    }

    fn counts(&self, reply: &Reply<R>) -> bool {
        reply.body == ReplyBody::Granted && (!self.needs_snapshot || reply.needs_snapshot)
    }

    fn hears_majority(&self, now: Instant) -> bool {
        let heard = self
            .peers
            .iter()
            .enumerate()
            .filter(|(i, p)| *i as u64 != self.config.index && p.heard(now, &self.config))
            .count();
        heard + 1 >= self.config.quorum()
    }

    fn informed(&self, now: Instant) -> bool {
        self.timers
            .uninformed_until
            .is_none_or(|until| now >= until)
    }

    fn up_to_date(&self, last: LogId) -> bool {
        last.term > self.log.last.term
            || (last.term == self.log.last.term && last.index >= self.log.last.index)
    }

    fn others(&self) -> impl Iterator<Item = u64> + use<T, R> {
        let index = self.config.index;
        (0..self.config.size).filter(move |i| *i != index)
    }

    fn message(&self, to: u64, term: u64, body: Body<T, R>) -> Message<T, R> {
        Message {
            hash: self.config.hash,
            from: self.config.index,
            to,
            term,
            body,
        }
    }

    fn reply(&self, body: ReplyBody) -> Reply<R> {
        Reply {
            hash: self.config.hash,
            from: self.config.index,
            term: self.hard.term,
            body,
            applied: self.applied,
            faults: if self.needs_snapshot {
                vec![]
            } else {
                self.faults
                    .iter()
                    .filter(|f| !self.installs.resources_installing.contains(&f.resource))
                    .cloned()
                    .collect()
            },
            needs_snapshot: self.needs_snapshot && !self.installs.installing,
            reconciled: 0,
        }
    }

    fn respond(&mut self, id: u64, body: ReplyBody, out: &mut Vec<Effect<T, R>>) {
        if let Some(body) = self.durability.defer(id, body, self.log.durable, self.hard) {
            out.push(Effect::Reply {
                id,
                reply: self.reply(body),
            });
        }
    }

    fn emit_commit(&mut self, out: &mut Vec<Effect<T, R>>) {
        if let Some(index) = self.durability.commit(self.commit, self.log.durable) {
            out.push(Effect::Commit { index });
        }
    }

    fn follow(&mut self, term: u64, leader: Option<u64>, out: &mut Vec<Effect<T, R>>) {
        if term > self.hard.term {
            self.hard.term = term;
            self.hard.voted_for = None;
            self.write_hard(out);
        }

        if self.is_leader() {
            out.push(Effect::Abandon { after: self.commit });
        }

        self.role = RoleState::Follower;
        self.leader = leader;
        self.view = None;
        self.handover = None;
    }

    fn start_pre_vote(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        let votes = BTreeSet::from([self.config.index]);
        let won = votes.len() >= self.config.quorum();
        self.role = RoleState::PreCandidate { votes };
        self.leader = None;
        self.timers.election_at = now + self.config.retry_delay();

        for peer in self.others() {
            let message = self.message(
                peer,
                self.hard.term + 1,
                Body::PreVote {
                    last: self.log.last,
                },
            );
            out.push(Effect::Control {
                peer,
                kind: ControlKind::PreVote,
                message,
            });
        }

        if won {
            self.campaign(now, false, out);
        }
    }

    fn campaign(&mut self, now: Instant, handover: bool, out: &mut Vec<Effect<T, R>>) {
        self.hard.term += 1;
        self.hard.voted_for = Some(self.config.index);
        self.leader = None;
        self.timers.election_at = now + self.config.term_timeout;
        self.write_hard(out);
        self.role = RoleState::Candidate {
            votes: BTreeSet::from([self.config.index]),
            campaign_job: Some(self.durability.next_job),
            handover,
        };
    }

    fn request_votes(&mut self, out: &mut Vec<Effect<T, R>>) {
        let handover = matches!(self.role, RoleState::Candidate { handover: true, .. });

        for peer in self.others() {
            let message = self.message(
                peer,
                self.hard.term,
                Body::Vote {
                    last: self.log.last,
                    handover,
                },
            );
            out.push(Effect::Control {
                peer,
                kind: ControlKind::Vote,
                message,
            });
        }
    }

    fn become_leader(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        self.role = RoleState::Leader { abandoning: None };
        self.leader = Some(self.config.index);
        self.timers.uninformed_until = None;
        self.timers.elected = Some(now);
        self.handover = None;
        let next = self.log.last.index + 1;

        for peer in &mut self.peers {
            peer.healthy_since = None;
            peer.matched_at = None;
            peer.behind_since = None;
            peer.shrink = 0;
            peer.matched = 0;
            peer.next = next;
            peer.mode = StreamMode::Log;
            peer.failing = false;
            peer.retry_at = None;
            peer.commit_sent = 0;
            peer.applied = 0;
            peer.resync.reset();
        }

        if self.unhealthy() {
            self.settle_faults(now, out);
        } else {
            self.append(Payload::Noop, vec![], out);
        }

        self.advance_commit(now, out);
        self.pump_all(now, out);
    }

    fn receive(&mut self, now: Instant, id: u64, m: Message<T, R>, out: &mut Vec<Effect<T, R>>) {
        if m.hash != self.config.hash
            || m.to != self.config.index
            || m.from >= self.config.size
            || m.from == self.config.index
        {
            out.push(Effect::Reply {
                id,
                reply: self.reply(ReplyBody::ClusterMismatch),
            });
            return;
        }

        match m.body {
            Body::Append {
                prev,
                entries,
                commit,
                view,
                ..
            } => {
                let append = (prev, entries, commit, view);
                self.append_request(now, id, m.from, m.term, append, out);
            }
            Body::PreVote { last } => self.pre_vote_request(now, id, m.from, m.term, last, out),
            Body::Vote { last, handover } => {
                let vote = (last, handover);
                self.vote_request(now, id, m.from, m.term, vote, out);
            }
            Body::Snapshot { meta } => self.snapshot_request(now, id, m.from, m.term, meta, out),
            Body::Resource { meta } => self.resource_request(now, id, m.from, m.term, meta, out),
            Body::TakeOver => self.take_over_request(now, id, m.from, m.term, out),
        }
    }

    fn accept_leader(
        &mut self,
        now: Instant,
        from: u64,
        term: u64,
        out: &mut Vec<Effect<T, R>>,
    ) -> bool {
        if term < self.hard.term {
            return false;
        }

        if term > self.hard.term || !self.is_follower() || self.leader != Some(from) {
            self.follow(term, Some(from), out);
        }

        self.hear_leader(now);
        self.timers.uninformed_until = None;
        true
    }

    fn receiving(&mut self, now: Instant, from: u64, term: u64, out: &mut Vec<Effect<T, R>>) {
        if term != self.hard.term
            || self.is_leader()
            || from >= self.config.size
            || from == self.config.index
            || self.leader.is_some_and(|leader| leader != from)
        {
            return;
        }

        self.accept_leader(now, from, term, out);

        if let Some(view) = &mut self.view {
            view.until = now + self.config.term_timeout;
        }
    }

    fn append_request(
        &mut self,
        now: Instant,
        id: u64,
        from: u64,
        term: u64,
        (prev, entries, commit, view): (LogId, Vec<Entry<T, R>>, u64, Vec<NodeView>),
        out: &mut Vec<Effect<T, R>>,
    ) {
        if !self.accept_leader(now, from, term, out) {
            self.respond(id, ReplyBody::StaleTerm, out);
            return;
        }

        if view.len() as u64 == self.config.size {
            self.view = Some(LeaderView {
                nodes: view,
                until: now + self.config.term_timeout,
            });
        }

        if self.installs.installing {
            self.respond(id, ReplyBody::Installing, out);
            return;
        }

        let body = self.accept_entries(prev, entries, out);

        if let ReplyBody::Appended { matched } = body {
            self.commit = self.commit.max(commit.min(matched));
            self.emit_commit(out);
        }

        self.respond(id, body, out);
    }

    fn accept_entries(
        &mut self,
        mut prev: LogId,
        mut entries: Vec<Entry<T, R>>,
        out: &mut Vec<Effect<T, R>>,
    ) -> ReplyBody {
        if prev.index < self.log.first.index {
            let skip = (self.log.first.index - prev.index) as usize;

            if skip >= entries.len() {
                return ReplyBody::Appended {
                    matched: prev.index + entries.len() as u64,
                };
            }

            entries.drain(..skip);
            prev = self.log.first;
        }

        match self.log.term_at(prev.index) {
            None => {
                return ReplyBody::Conflict {
                    term: 0,
                    index: self.log.last.index + 1,
                };
            }
            Some(term) if term != prev.term => {
                return ReplyBody::Conflict {
                    term,
                    index: self.log.first_of_term_at(prev.index),
                };
            }
            Some(_) => {}
        }

        let matched = prev.index + entries.len() as u64;
        let new = entries
            .iter()
            .position(|e| self.log.term_at(e.index) != Some(e.term));

        if let Some(new) = new {
            let start = entries[new].index;
            let mut ops = vec![];

            if start <= self.log.last.index {
                if start <= self.commit {
                    return ReplyBody::Failed;
                }

                self.truncate(start - 1);
                ops.push(LogOp::Truncate { after: start - 1 });
            }

            let new = entries.split_off(new);

            for entry in &new {
                self.log.push(entry.id(), entry.serialized_size());
            }

            ops.push(LogOp::Append(new));
            self.write(ops, None, out);
            self.bound_log();
        }

        ReplyBody::Appended { matched }
    }

    fn truncate(&mut self, after: u64) {
        self.log.truncate(after);
        self.durability.truncate(after);
    }

    fn pre_vote_request(
        &mut self,
        now: Instant,
        id: u64,
        from: u64,
        term: u64,
        last: LogId,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let (body, refused) = if term <= self.hard.term {
            (ReplyBody::Refused, Some(STALE_TERM))
        } else if self.is_leader() {
            (ReplyBody::Refused, Some(LEADER))
        } else if self.hears_leader(now) {
            (ReplyBody::Refused, Some(HEARS_LEADER))
        } else if !self.votable(now, last) {
            (ReplyBody::Refused, Some(BEHIND))
        } else if !self.informed(now) {
            (ReplyBody::Uninformed, Some(UNINFORMED))
        } else {
            (ReplyBody::Granted, None)
        };

        self.vote = Some(Vote {
            from,
            term,
            pre: true,
            refused,
        });
        out.push(Effect::Reply {
            id,
            reply: self.reply(body),
        });
    }

    fn vote_request(
        &mut self,
        now: Instant,
        id: u64,
        from: u64,
        term: u64,
        (last, handover): (LogId, bool),
        out: &mut Vec<Effect<T, R>>,
    ) {
        let refused = if term < self.hard.term {
            Some(STALE_TERM)
        } else if !handover && self.is_leader() {
            Some(LEADER)
        } else if !handover && self.hears_leader(now) {
            Some(HEARS_LEADER)
        } else {
            if term > self.hard.term {
                self.follow(term, None, out);
            }

            if !self.is_follower() {
                Some(CAMPAIGNING)
            } else if self.hard.voted_for.is_some_and(|v| v != from) {
                Some(VOTED)
            } else if !self.votable(now, last) {
                Some(BEHIND)
            } else {
                if self.hard.voted_for.is_none() {
                    self.hard.voted_for = Some(from);
                    self.write_hard(out);
                }

                self.timers.election_at = now + self.config.election_delay();
                None
            }
        };

        self.vote = Some(Vote {
            from,
            term,
            pre: false,
            refused,
        });
        let body = if refused.is_some() {
            ReplyBody::Refused
        } else {
            ReplyBody::Granted
        };
        self.respond(id, body, out);
    }

    fn take_over_request(
        &mut self,
        now: Instant,
        id: u64,
        from: u64,
        term: u64,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let accepted = term == self.hard.term
            && self.is_follower()
            && self.leader == Some(from)
            && !self.installs.installing
            && !self.needs_snapshot;
        let body = if accepted {
            ReplyBody::Granted
        } else {
            ReplyBody::Refused
        };
        out.push(Effect::Reply {
            id,
            reply: self.reply(body),
        });

        if accepted {
            self.campaign(now, true, out);
        }
    }

    fn snapshot_request(
        &mut self,
        now: Instant,
        id: u64,
        from: u64,
        term: u64,
        meta: SnapshotMeta,
        out: &mut Vec<Effect<T, R>>,
    ) {
        if !self.accept_leader(now, from, term, out) {
            self.respond(id, ReplyBody::StaleTerm, out);
            return;
        }

        if self.installs.installing {
            self.respond(id, ReplyBody::Installing, out);
            return;
        }

        if !self.needs_snapshot && meta.last.index <= self.log.first.index {
            self.respond(
                id,
                ReplyBody::Appended {
                    matched: self.log.first.index,
                },
                out,
            );
            return;
        }

        if !self.needs_snapshot && self.log.term_at(meta.last.index) == Some(meta.last.term) {
            let matched = meta.last.index.min(self.log.durable);
            self.respond(id, ReplyBody::Appended { matched }, out);
            return;
        }

        let recv = match &mut self.installs.snapshot {
            Some(recv) if recv.meta.id == meta.id => recv,
            replaced => {
                if let Some(old) = replaced {
                    old.discard(old.meta.id, out);
                }

                replaced.insert(PartialReceive::new(meta.clone(), from, term, now))
            }
        };

        recv.offered(now, &mut self.installs.fetches, Target::Snapshot(meta), out);
        let offset = recv.offset;
        self.respond(id, ReplyBody::Received { offset }, out);
    }

    fn wants(&self, meta: &ResourceMeta<R>) -> bool {
        self.faults
            .iter()
            .any(|f| f.resource == meta.resource && meta.admitted + 1 >= f.since)
    }

    fn unwanted(&mut self, resource: &R, out: &mut Vec<Effect<T, R>>) {
        if let Some(old) = self.installs.resources.remove(resource) {
            old.discard(old.meta.id, out);
        }
    }

    fn resource_request(
        &mut self,
        now: Instant,
        id: u64,
        from: u64,
        term: u64,
        meta: ResourceMeta<R>,
        out: &mut Vec<Effect<T, R>>,
    ) {
        if !self.accept_leader(now, from, term, out) {
            self.respond(id, ReplyBody::StaleTerm, out);
            return;
        }

        if self.installs.installing {
            self.respond(id, ReplyBody::Installing, out);
            return;
        }

        if !self.wants(&meta) {
            self.unwanted(&meta.resource, out);
            self.respond(id, ReplyBody::Refused, out);
            return;
        }

        if self.installs.resources_installing.contains(&meta.resource) {
            self.respond(id, ReplyBody::Installing, out);
            return;
        }

        let recv = match self.installs.resources.entry(meta.resource.clone()) {
            btree_map::Entry::Occupied(entry) if entry.get().meta.id == meta.id => entry.into_mut(),
            btree_map::Entry::Occupied(mut entry) => {
                let old = entry.insert(PartialReceive::new(meta.clone(), from, term, now));
                old.discard(old.meta.id, out);
                entry.into_mut()
            }
            btree_map::Entry::Vacant(entry) => {
                entry.insert(PartialReceive::new(meta.clone(), from, term, now))
            }
        };

        recv.offered(now, &mut self.installs.fetches, Target::Resource(meta), out);
        let offset = recv.offset;
        self.respond(id, ReplyBody::Received { offset }, out);
    }

    fn fetching(&self, fetch: u64) -> Option<(u64, u64, Target<R>)> {
        let snapshot = self
            .installs
            .snapshot
            .iter()
            .find(|r| r.fetch == Some(fetch))
            .map(|r| (r.leader, r.term, Target::Snapshot(r.meta.clone())));
        let resource = || {
            self.installs
                .resources
                .values()
                .find(|r| r.fetch == Some(fetch))
                .map(|r| (r.leader, r.term, Target::Resource(r.meta.clone())))
        };
        snapshot.or_else(resource)
    }

    fn fetched(
        &mut self,
        now: Instant,
        id: u64,
        fetch: u64,
        chunk: Chunk,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let Some((leader, term, target)) = self.fetching(fetch) else {
            self.respond(id, ReplyBody::Failed, out);
            return;
        };

        if !self.is_follower() || self.leader != Some(leader) || self.hard.term != term {
            self.respond(id, ReplyBody::StaleTerm, out);
            return;
        }

        if self.installs.installing {
            self.respond(id, ReplyBody::Installing, out);
            return;
        }

        let refused = match &target {
            Target::Snapshot(meta) => self
                .installs
                .snapshot
                .as_mut()
                .and_then(|recv| recv.take(now, &chunk, meta.size)),
            Target::Resource(meta) if !self.wants(meta) => {
                self.unwanted(&meta.resource, out);
                Some(ReplyBody::Refused)
            }
            Target::Resource(meta) => self
                .installs
                .resources
                .get_mut(&meta.resource)
                .and_then(|recv| recv.take(now, &chunk, meta.size)),
        };

        match refused {
            None => out.push(Effect::StoreChunk { id, target, chunk }),
            Some(ReplyBody::Failed) => {
                match &target {
                    Target::Snapshot(_) => self.installs.snapshot = None,
                    Target::Resource(meta) => {
                        self.installs.resources.remove(&meta.resource);
                    }
                }

                out.push(Effect::RemoveStaged { id: target.id() });
                self.respond(id, ReplyBody::Failed, out);
            }
            Some(body) => self.respond(id, body, out),
        }
    }

    fn fetch_ended(&mut self, fetch: u64) {
        let snapshot = self.installs.snapshot.iter_mut();
        let resources = self.installs.resources.values_mut();

        for recv in snapshot
            .map(|r| &mut r.fetch)
            .chain(resources.map(|r| &mut r.fetch))
        {
            if *recv == Some(fetch) {
                *recv = None;
            }
        }
    }

    fn chunk_stored(&mut self, id: u64, target: Target<R>, ok: bool, out: &mut Vec<Effect<T, R>>) {
        let staged = target.id();
        let body = match target {
            Target::Snapshot(meta) => match &mut self.installs.snapshot {
                Some(recv) if recv.meta.id == meta.id && recv.storing.is_some() => {
                    let end = recv.storing.take().unwrap_or_default();

                    if !ok {
                        self.installs.snapshot = None;
                        ReplyBody::Failed
                    } else if end >= recv.meta.size {
                        recv.offset = end;
                        self.installs.installing = true;
                        out.push(Effect::Install {
                            meta: recv.meta.clone(),
                        });
                        ReplyBody::Installing
                    } else {
                        recv.offset = end;
                        ReplyBody::Received { offset: end }
                    }
                }
                _ => ReplyBody::Failed,
            },
            Target::Resource(meta) => match self.installs.resources.get_mut(&meta.resource) {
                Some(recv) if recv.meta.id == meta.id && recv.storing.is_some() => {
                    let end = recv.storing.take().unwrap_or_default();

                    if !ok {
                        self.installs.resources.remove(&meta.resource);
                        ReplyBody::Failed
                    } else if end >= recv.meta.size {
                        self.installs.resources.remove(&meta.resource);
                        self.installs
                            .resources_installing
                            .insert(meta.resource.clone());
                        out.push(Effect::InstallResource { meta });
                        ReplyBody::Received { offset: end }
                    } else {
                        recv.offset = end;
                        ReplyBody::Received { offset: end }
                    }
                }
                _ => ReplyBody::Failed,
            },
        };

        if body == ReplyBody::Failed && !self.receives(staged) {
            out.push(Effect::RemoveStaged { id: staged });
        }

        self.respond(id, body, out);
    }

    fn receives(&self, id: u64) -> bool {
        self.installs.snapshot.iter().any(|r| r.meta.id == id)
            || self.installs.resources.values().any(|r| r.meta.id == id)
    }

    fn installed(&mut self, last: Option<LogId>, out: &mut Vec<Effect<T, R>>) {
        self.installs.installing = false;
        self.installs.snapshot = None;

        let Some(last) = last else {
            self.installs.failures += 1;
            return;
        };

        self.installs.failures = 0;
        self.log.reset(last);
        self.durability.reset(last.index);
        self.commit = self.commit.max(last.index);
        self.applied = last.index;
        self.faults.clear();
        self.needs_snapshot = false;
        self.log_unreadable = false;

        for (_, recv) in std::mem::take(&mut self.installs.resources) {
            recv.discard(recv.meta.id, out);
        }

        self.emit_commit(out);
    }

    fn replied(
        &mut self,
        now: Instant,
        peer: u64,
        result: Result<Reply<R>, StreamError>,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let p = peer as usize;
        let Some(flight) = self.peers.get_mut(p).and_then(|p| p.in_flight.take()) else {
            return;
        };

        let current = self.is_leader() && flight.term == self.hard.term;
        let heartbeat = self.config.heartbeat_interval;
        let target = &mut self.peers[p];

        match result {
            Err(StreamError::Compacted) if current => target.start_snapshot(now, &self.config),
            Err(StreamError::Timeout) if matches!(flight.rpc, Rpc::Append { to: Some(_), .. }) => {
                target.shrink = (target.shrink + 1).min(self.config.max_append_size.ilog2());
                target.failing = true;
            }
            Err(StreamError::Compacted | StreamError::Timeout) => target.failing = true,
            Err(StreamError::Unreachable(_)) => {
                target.retry_at = Some(now + heartbeat);
                target.failing = true;
            }
            Ok(reply) if reply.hash != self.config.hash || reply.from != peer => {
                target.retry_at = Some(now + self.config.term_timeout);
            }
            Ok(reply) => {
                if reply.term > self.hard.term {
                    self.follow(reply.term, None, out);
                    return;
                }

                target.heard = Some(now);
                target.applied = reply.applied;
                target.resync.faults = reply.faults;
                target.needs_snapshot = reply.needs_snapshot;

                if current {
                    self.stream_reply(now, p, flight.rpc, reply.body, out);
                    let peer = &mut self.peers[p];

                    if peer.needs_snapshot && !matches!(peer.mode, StreamMode::Snapshot { .. }) {
                        peer.start_snapshot(now, &self.config);
                    } else if peer.replicating() {
                        peer.transferred = false;
                        peer.snapshot_backoff = Backoff::default();
                    }
                }
            }
        }

        if self.is_leader() {
            let peer = &mut self.peers[p];
            let snapshot = matches!(peer.mode, StreamMode::Snapshot { .. });
            peer.resync
                .pick(&self.faults, now, self.config.term_timeout * 2, snapshot);
            self.take_over(out);
            self.pump(p, now, out);
            self.settle_faults(now, out);
        }
    }

    fn stream_reply(
        &mut self,
        now: Instant,
        p: usize,
        rpc: Rpc<R>,
        body: ReplyBody,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let heartbeat = self.config.heartbeat_interval;
        let peer = &mut self.peers[p];

        match (rpc, body) {
            (
                rpc @ (Rpc::Append { .. } | Rpc::Snapshot { .. }),
                ReplyBody::Appended { matched },
            ) => {
                let commit = match rpc {
                    Rpc::Append { commit, to } => {
                        peer.shrink = match to {
                            Some(to) if matched >= to => 0,
                            Some(_) => peer.shrink.saturating_sub(1),
                            None => peer.shrink,
                        };

                        commit
                    }
                    _ => 0,
                };
                if matched > peer.matched {
                    peer.matched_at = Some(now);
                }

                peer.matched = matched;
                peer.next = matched + 1;
                peer.mode = StreamMode::Log;
                peer.failing = false;
                peer.commit_sent = peer.commit_sent.max(commit.min(matched));
                self.advance_commit(now, out);
            }
            (Rpc::Append { .. }, ReplyBody::Conflict { term, index }) => {
                if matches!(peer.mode, StreamMode::Snapshot { .. }) {
                    return;
                }

                let hint = if term == 0 {
                    index
                } else {
                    self.log.last_of_term(term).map_or(index, |i| i + 1)
                };
                let next = hint.min(peer.next.saturating_sub(1)).max(1);
                peer.next = next;
                peer.matched = peer.matched.min(next - 1);
                peer.failing = false;

                if next - 1 < self.log.first.index {
                    peer.start_snapshot(now, &self.config);
                }
            }
            (Rpc::Snapshot { .. }, ReplyBody::Received { offset }) => {
                peer.mode = StreamMode::Snapshot { offset };
            }
            (Rpc::Snapshot { last }, ReplyBody::Installing) => {
                peer.next = last.index + 1;
                peer.matched = peer.matched.min(last.index);
                peer.mode = StreamMode::Log;
                peer.failing = true;
                peer.transferred = true;
                peer.retry_at = Some(now + heartbeat);
            }
            (Rpc::Resource { resource, size }, ReplyBody::Installing) => {
                peer.resync.received(&resource, size, size, now);
            }
            (_, ReplyBody::Installing) => {
                peer.failing = true;
                peer.retry_at = Some(now + heartbeat);
            }
            (Rpc::Resource { resource, size }, ReplyBody::Received { offset }) => {
                peer.resync.received(&resource, offset, size, now);
            }
            (Rpc::Resource { .. }, ReplyBody::Refused) => peer.resync.current = None,
            (_, ReplyBody::Failed) => {
                peer.retry_at = Some(now + heartbeat);
                peer.resync.restart();
                peer.failing = true;
            }
            _ => {}
        }
    }

    fn staged_resource(
        &mut self,
        now: Instant,
        fault: &Fault<R>,
        out: &mut Vec<Effect<T, R>>,
    ) -> Option<ResourceMeta<R>> {
        match self.stages.resources.get_mut(&fault.resource) {
            Some(ResourceStage::Staged { meta, used }) if meta.admitted + 1 >= fault.since => {
                *used = now;
                return Some(meta.clone());
            }
            Some(ResourceStage::Staging { since }) if *since >= fault.since => return None,
            _ => {}
        }

        if self
            .stages
            .resource_backoff
            .get(&fault.resource)
            .is_some_and(|(_, until)| now < *until)
        {
            return None;
        }

        let old = self.stages.resources.insert(
            fault.resource.clone(),
            ResourceStage::Staging { since: fault.since },
        );
        out.extend(remove_staged(old.and_then(|old| old.staged())));
        out.push(Effect::StageResource {
            resource: fault.resource.clone(),
            since: fault.since,
        });
        None
    }

    fn pump_all(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        for peer in self.others() {
            self.pump(peer as usize, now, out);
        }
    }

    fn pump(&mut self, p: usize, now: Instant, out: &mut Vec<Effect<T, R>>) {
        if !self.is_leader() {
            return;
        }

        let heartbeat = self.config.heartbeat_interval;
        let upto = self.snapshot_cut();
        let peer = &mut self.peers[p];

        if peer.in_flight.is_some() || peer.retry_at.is_some_and(|at| now < at) {
            return;
        }

        peer.retry_at = None;
        let due = peer.last_sent.is_none_or(|at| now >= at + heartbeat);
        let heard = peer.heard(now, &self.config);
        let behind = peer.next - 1 < self.log.first.index;

        if !matches!(peer.mode, StreamMode::Snapshot { .. }) && behind && heard {
            peer.start_snapshot(now, &self.config);

            if peer.retry_at.is_some() {
                return;
            }
        }

        if peer.mode == StreamMode::Log && behind {
            if due {
                let first = self.log.first.index + 1;
                self.send_append(p, now, first, first - 1, out);
            }

            return;
        }

        match peer.mode {
            StreamMode::Snapshot { .. } => match &mut self.stages.snapshot {
                SnapshotStage::Staged { meta, used }
                    if heard && meta.last.index >= self.log.first.index =>
                {
                    *used = now;

                    if peer.offered.is_none_or(|at| now >= at + heartbeat) {
                        peer.offered = Some(now);
                        let meta = meta.clone();
                        let last = meta.last;
                        self.send(
                            p,
                            now,
                            Outbound::Offer {
                                term: self.hard.term,
                                target: Target::Snapshot(meta),
                            },
                            Rpc::Snapshot { last },
                            out,
                        );
                    }
                }
                stage => {
                    if heard && !matches!(stage, SnapshotStage::Staging { .. }) {
                        out.extend(remove_staged(stage.staged()));
                        *stage = SnapshotStage::Staging { from: upto };
                        out.push(Effect::StageSnapshot { upto });
                    }

                    if due {
                        let first = self.log.first.index + 1;
                        self.send_append(p, now, first, first - 1, out);
                    }
                }
            },
            StreamMode::Log => {
                let next = peer.next;
                let replicating = peer.replicating();
                let has_log = next <= self.log.last.index && !peer.failing;
                let turn = peer.resync.turn;
                let commit_due = peer.commit_sent < self.commit;
                let resync = peer.resync.current.clone();
                let resource = match &resync {
                    Some(resync)
                        if replicating
                            && (!has_log || turn)
                            && resync.offered.is_none_or(|at| now >= at + heartbeat) =>
                    {
                        self.staged_resource(now, &resync.fault, out)
                    }
                    _ => None,
                };

                if let Some(meta) = resource {
                    let resync = &mut self.peers[p].resync;
                    resync.turn = false;
                    resync
                        .current
                        .iter_mut()
                        .for_each(|c| c.offered = Some(now));
                    let resource = meta.resource.clone();
                    let size = meta.size;
                    self.send(
                        p,
                        now,
                        Outbound::Offer {
                            term: self.hard.term,
                            target: Target::Resource(meta),
                        },
                        Rpc::Resource { resource, size },
                        out,
                    );
                } else if has_log {
                    self.peers[p].resync.turn = true;
                    let last = self.log.last.index;
                    self.send_append(p, now, next, last, out);
                } else if !replicating || due || commit_due {
                    self.send_append(p, now, next, next - 1, out);
                }
            }
        }
    }

    fn send_append(
        &mut self,
        p: usize,
        now: Instant,
        from: u64,
        to: u64,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let prev = LogId {
            index: from - 1,
            term: self.log.term_at(from - 1).unwrap_or_default(),
        };
        let commit = self.commit;
        let max = (self.config.max_append_size >> self.peers[p].shrink).max(1);
        self.send(
            p,
            now,
            Outbound::Append {
                term: self.hard.term,
                prev,
                from,
                to,
                commit,
                max,
            },
            Rpc::Append {
                commit,
                to: (from <= to).then_some(to),
            },
            out,
        );
    }

    fn send(
        &mut self,
        p: usize,
        now: Instant,
        outbound: Outbound<R>,
        rpc: Rpc<R>,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let peer = &mut self.peers[p];
        peer.in_flight = Some(InFlight {
            term: self.hard.term,
            rpc,
        });
        peer.last_sent = Some(now);
        out.push(Effect::Send {
            peer: p as u64,
            outbound,
        });
    }

    fn advance_commit(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        let mut matched: Vec<u64> = self
            .peers
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if i as u64 == self.config.index {
                    self.log.durable
                } else {
                    p.matched
                }
            })
            .collect();
        matched.sort_unstable_by(|a, b| b.cmp(a));
        let candidate = matched[self.config.quorum() - 1];

        // WHY: only entries of the current term commit by counting (Raft figure 8).
        if candidate > self.commit && self.log.term_at(candidate) == Some(self.hard.term) {
            self.commit = candidate;
            self.emit_commit(out);
            self.pump_all(now, out);
            self.abandon_committed(now, out);
        }
    }

    fn answered(
        &mut self,
        now: Instant,
        peer: u64,
        kind: ControlKind,
        term: u64,
        result: Result<Reply<R>, StreamError>,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let Ok(reply) = result else {
            return;
        };

        if reply.hash != self.config.hash || reply.from != peer || peer >= self.config.size {
            return;
        }

        if reply.term > self.hard.term && reply.body != ReplyBody::Granted {
            self.follow(reply.term, None, out);
            return;
        }

        self.peers[peer as usize].heard = Some(now);

        match kind {
            ControlKind::PreVote => {
                let granted = self.counts(&reply)
                    || reply.body == ReplyBody::Uninformed && self.informed(now);

                if let RoleState::PreCandidate { votes } = &mut self.role
                    && term == self.hard.term + 1
                {
                    if granted {
                        votes.insert(peer);
                    }

                    if votes.len() >= self.config.quorum() {
                        self.campaign(now, false, out);
                    }
                }
            }
            ControlKind::Vote => {
                let granted = self.counts(&reply);

                if let RoleState::Candidate {
                    votes,
                    campaign_job: None,
                    ..
                } = &mut self.role
                    && term == self.hard.term
                    && granted
                {
                    votes.insert(peer);

                    if votes.len() >= self.config.quorum() {
                        self.become_leader(now, out);
                    }
                }
            }
            ControlKind::TakeOver => {
                if reply.body == ReplyBody::Refused
                    && self.handover.is_some_and(|handover| handover.peer == peer)
                {
                    self.handover = None;
                    self.take_back_after = Some(now + PREFERRED_AFTER);
                }
            }
        }
    }

    fn persisted(&mut self, now: Instant, job: u64, out: &mut Vec<Effect<T, R>>) {
        if self.holds_leader_request() {
            self.hear_leader(now);
        }

        for (id, body) in self.durability.persisted(job, &mut self.log) {
            out.push(Effect::Reply {
                id,
                reply: self.reply(body),
            });
        }

        if self
            .durability
            .pruning
            .is_some_and(|pruning| pruning <= job)
        {
            self.durability.pruning = None;
            self.prune(now, out);
        }

        if let RoleState::Candidate {
            votes,
            campaign_job,
            ..
        } = &mut self.role
            && campaign_job.is_some_and(|c| c <= job)
        {
            *campaign_job = None;
            let won = votes.len() >= self.config.quorum();
            self.request_votes(out);

            if won {
                self.become_leader(now, out);
            }
        }

        if self.is_leader() {
            self.advance_commit(now, out);
        }

        self.emit_commit(out);
        self.abandon_committed(now, out);
    }

    fn write_failed(
        &mut self,
        now: Instant,
        epoch: u64,
        recovered: Option<Recovered>,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let Some(failed) = self
            .durability
            .fail(epoch, recovered.as_ref().map(|r| r.state.hard))
        else {
            return;
        };

        match recovered {
            Some(recovered) => self.log = LogView::new(recovered.state.first, &recovered.ids),
            None => self.log.truncate(self.log.durable),
        }

        self.hard = self.durability.hard;

        for id in failed {
            out.push(Effect::Reply {
                id,
                reply: self.reply(ReplyBody::Failed),
            });
        }

        if self.is_leader() {
            out.push(Effect::Abandon { after: self.commit });
        }

        self.commit = self.durability.emitted;
        self.role = RoleState::Follower;
        self.leader = None;
        self.prune(now, out);
    }

    fn snapshot_needed(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        self.needs_snapshot = true;
        self.timers.sit_out = now + self.config.election_delay() * 2;

        if self.is_leader() {
            self.follow(self.hard.term, None, out);
        }
    }

    fn faulted(&mut self, now: Instant, fault: Fault<R>, out: &mut Vec<Effect<T, R>>) {
        match self
            .faults
            .iter_mut()
            .find(|f| f.resource == fault.resource)
        {
            Some(known) => known.since = known.since.max(fault.since),
            None => self.faults.push(fault),
        }

        if self.faults.len() as u64 > self.config.max_faults {
            self.needs_snapshot = true;
        }

        self.settle_faults(now, out);
    }

    fn unhealthy(&self) -> bool {
        self.needs_snapshot || !self.faults.is_empty()
    }

    fn settle_faults(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        if !self.unhealthy() || !matches!(self.role, RoleState::Leader { abandoning: None }) {
            return;
        }

        let abandons = self.abandons();
        let index = self.append(Payload::Noop, abandons.clone(), out);

        self.role = RoleState::Leader {
            abandoning: Some((index, abandons)),
        };

        self.pump_all(now, out);
    }

    fn abandons(&self) -> Vec<Abandon<R>> {
        let origin = self.config.index;

        if self.needs_snapshot {
            return vec![Abandon {
                index: self
                    .faults
                    .iter()
                    .map(|f| f.since)
                    .min()
                    .unwrap_or(self.applied + 1),
                origin,
                resources: self.faults.iter().map(|f| f.resource.clone()).collect(),
                snapshot: true,
            }];
        }

        let mut abandons: Vec<Abandon<R>> = vec![];

        for fault in &self.faults {
            match abandons.iter_mut().find(|a| a.index == fault.since) {
                Some(abandon) => abandon.resources.push(fault.resource.clone()),
                None => abandons.push(Abandon {
                    index: fault.since,
                    origin,
                    resources: vec![fault.resource.clone()],
                    snapshot: false,
                }),
            }
        }

        abandons.sort_by_key(|a| a.index);
        abandons
    }

    fn abandon_committed(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        let emitted = self.durability.emitted;
        let abandons = match &mut self.role {
            RoleState::Leader { abandoning }
                if abandoning.as_ref().is_some_and(|(at, _)| *at <= emitted) =>
            {
                abandoning.take()
            }
            _ => None,
        };

        let Some((index, abandons)) = abandons else {
            return;
        };

        let snapshot = abandons.iter().any(|a| a.snapshot);
        let resources: Vec<R> = abandons.into_iter().flat_map(|a| a.resources).collect();

        if snapshot {
            self.faults.clear();
            self.needs_snapshot = false;
            self.log_unreadable = false;
        } else {
            self.faults.retain(|f| !resources.contains(&f.resource));
        }

        let at = out
            .iter()
            .rposition(|e| matches!(e, Effect::Commit { .. }))
            .unwrap_or(out.len());
        out.insert(
            at,
            Effect::AbandonFaults {
                index,
                resources,
                snapshot,
            },
        );
        self.settle_faults(now, out);
    }

    fn snapshot_staged(
        &mut self,
        now: Instant,
        staged: Option<StagedSnapshot>,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let old = std::mem::replace(&mut self.stages.snapshot, SnapshotStage::None);
        out.extend(remove_staged(old.staged()));

        if let Some(staged) = staged {
            match self.log.term_at(staged.index) {
                Some(term) => {
                    self.stages.snapshot = SnapshotStage::Staged {
                        meta: SnapshotMeta {
                            id: staged.id,
                            last: LogId {
                                index: staged.index,
                                term,
                            },
                            size: staged.size,
                        },
                        used: now,
                    }
                }
                None => out.push(Effect::RemoveStaged { id: staged.id }),
            }
        }

        if let SnapshotStage::None = self.stages.snapshot {
            let retry = now + self.stages.snapshot_backoff.next_snapshot(&self.config);

            for peer in &mut self.peers {
                if matches!(peer.mode, StreamMode::Snapshot { .. }) {
                    peer.retry_at = Some(retry);
                }
            }
        } else {
            self.stages.snapshot_backoff = Backoff::default();
        }

        self.pump_all(now, out);
    }

    fn resource_staged(
        &mut self,
        now: Instant,
        resource: R,
        staged: Option<StagedResource>,
        out: &mut Vec<Effect<T, R>>,
    ) {
        let backoff = &mut self.stages.resource_backoff;

        if staged.is_some() {
            backoff.remove(&resource);
        } else {
            let (backoff, until) = backoff
                .entry(resource.clone())
                .or_insert((Backoff::default(), now));
            *until = now + backoff.next(&self.config);
        }

        let old = match staged {
            Some(staged) => self.stages.resources.insert(
                resource.clone(),
                ResourceStage::Staged {
                    meta: ResourceMeta {
                        id: staged.id,
                        resource,
                        stamp: staged.stamp,
                        admitted: staged.admitted,
                        size: staged.size,
                    },
                    used: now,
                },
            ),
            None => self.stages.resources.remove(&resource),
        };
        out.extend(remove_staged(old.and_then(|old| old.staged())));

        self.pump_all(now, out);
    }

    fn prunable(&self) -> u64 {
        self.applied.min(self.commit).min(self.log.durable)
    }

    fn applying(&self) -> u64 {
        let base = self.prunable();
        let since = self.faults.iter().map(|f| f.since.saturating_sub(1)).min();
        since.map_or(base, |since| since.min(base))
    }

    fn snapshot_cut(&self) -> u64 {
        let since = self.faults.iter().map(|f| f.since.saturating_sub(1)).min();
        since
            .map_or(self.applied, |since| since.min(self.applied))
            .max(self.log.first.index)
    }

    fn bound_log(&mut self) {
        if self.log.bytes(self.applying(), self.log.last.index) > self.config.max_log_bytes {
            self.needs_snapshot = true;
        }
    }

    fn prune(&mut self, now: Instant, out: &mut Vec<Effect<T, R>>) {
        if self.durability.pruning.is_some() {
            return;
        }

        let keep = self.config.max_log_entries;
        let budget = self.config.max_log_bytes;
        let slack = (keep / 4).max(1);
        let base = self.prunable();
        let applying = self.applying();
        let mut to = base
            .saturating_sub(keep)
            .max(self.log.boundary(base, budget));

        if self.is_leader() {
            for peer in self.others() {
                let peer = &self.peers[peer as usize];

                if peer.held(now, &self.config, self.timers.elected)
                    && let Some(floor) = peer
                        .floor(&self.stages.snapshot)
                        .filter(|floor| self.log.bytes(*floor, base) <= budget)
                {
                    to = to.min(floor);
                }
            }
        }

        to = to.min(applying);
        if let Some(hold) = self.hold {
            to = to.min(hold);
        }
        let first = self.log.first.index;
        to = to.min(first + MAX_PRUNE);
        let term = match self.log.term_at(to) {
            Some(term) if to >= first + slack || self.log.bytes(first, to) >= budget / 4 => term,
            _ => return,
        };

        let to = LogId { index: to, term };
        self.log.prune(to);
        self.write(vec![LogOp::Prune { to }], None, out);
        self.durability.pruning = Some(self.durability.next_job);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::log_store::tests::entries;
    use crate::cluster::message::Outcomes;
    use std::time::Duration;

    type TestRaft = Raft<u64, u64>;
    type TestEffect = Effect<u64, u64>;

    const HASH: u64 = 7;
    const MAX_APPEND: u64 = 4 * 1024 * 1024;

    mod partial_receive {
        use super::*;

        mod discard {
            use super::*;

            #[test]
            fn discard_should_cancel_the_fetch_and_remove_staged_data_when_no_write_is_pending() {
                let meta = SnapshotMeta {
                    id: 9,
                    last: id(10, 1),
                    size: 12,
                };
                let mut receive = PartialReceive::new(meta, 0, 1, Instant::now());
                receive.fetch = Some(2);
                let mut effects: Vec<TestEffect> = vec![];

                receive.discard(9, &mut effects);

                assert_eq!(
                    effects,
                    [
                        Effect::CancelFetch { fetch: 2 },
                        Effect::RemoveStaged { id: 9 }
                    ]
                );
            }

            #[test]
            fn discard_with_a_write_in_progress_should_leave_removal_to_the_writer() {
                let meta = SnapshotMeta {
                    id: 9,
                    last: id(10, 1),
                    size: 12,
                };
                let mut receive = PartialReceive::new(meta, 0, 1, Instant::now());
                receive.storing = Some(4);
                let mut effects: Vec<TestEffect> = vec![];

                receive.discard(9, &mut effects);

                assert!(effects.is_empty());
            }
        }
    }

    struct Harness {
        raft: TestRaft,
        now: Instant,
        next_id: u64,
    }

    impl Harness {
        fn new(index: u64, size: u64) -> Self {
            Self::with_log(index, size, LogState::default(), &[])
        }

        fn with_log(index: u64, size: u64, state: LogState, ids: &[LogId]) -> Self {
            let now = Instant::now();
            let ids: Vec<SizedId> = ids.iter().map(|id| SizedId { id: *id, size: 1 }).collect();
            Self {
                raft: Raft::new(Config::new(index, size, HASH), state, &ids, now),
                now,
                next_id: 100,
            }
        }

        fn config(&self) -> &Config {
            &self.raft.config
        }

        fn step(&mut self, input: Input<u64, u64>) -> Vec<TestEffect> {
            let mut out = vec![];
            self.raft.step(self.now, input, &mut out);
            out
        }

        fn advance(&mut self, duration: Duration) {
            self.now += duration;
        }

        fn tick_at_deadline(&mut self) -> Vec<TestEffect> {
            let deadline = self.raft.next_deadline().expect("deadline");
            self.now = self.now.max(deadline);
            self.step(Input::Tick)
        }

        fn persist(&mut self, effects: &[TestEffect]) -> Vec<TestEffect> {
            let job = last_job(effects).expect("a write");
            self.step(Input::Persisted { job })
        }

        fn message(
            &mut self,
            from: u64,
            term: u64,
            body: Body<u64, u64>,
        ) -> (u64, Vec<TestEffect>) {
            self.next_id += 1;
            let id = self.next_id;
            let message = Message {
                hash: HASH,
                from,
                to: self.raft.config.index,
                term,
                body,
            };
            (id, self.step(Input::Message { id, message }))
        }

        fn fetched(&mut self, fetch: u64, chunk: Chunk) -> (u64, Vec<TestEffect>) {
            self.next_id += 1;
            let id = self.next_id;
            (id, self.step(Input::Fetched { id, fetch, chunk }))
        }

        fn answer(
            &mut self,
            peer: u64,
            kind: ControlKind,
            term: u64,
            body: ReplyBody,
        ) -> Vec<TestEffect> {
            let reply_term = if body == ReplyBody::Granted {
                term
            } else {
                self.raft.hard.term
            };
            self.step(Input::Answered {
                peer,
                kind,
                term,
                result: Ok(reply(peer, reply_term, body)),
            })
        }

        fn stream(&mut self, peer: u64, body: ReplyBody) -> Vec<TestEffect> {
            let term = self.raft.hard.term;
            self.step(Input::Replied {
                peer,
                result: Ok(reply(peer, term, body)),
            })
        }

        fn report(&mut self, peer: u64, applied: u64, faults: Vec<Fault<u64>>) -> Vec<TestEffect> {
            let mut reply = reply(
                peer,
                self.raft.hard.term,
                ReplyBody::Appended {
                    matched: self.raft.log.last.index,
                },
            );
            reply.applied = applied;
            reply.faults = faults;
            self.step(Input::Replied {
                peer,
                result: Ok(reply),
            })
        }

        fn leader(size: u64) -> (Self, Vec<TestEffect>) {
            Self::leader_at(0, size)
        }

        fn leader_at(index: u64, size: u64) -> (Self, Vec<TestEffect>) {
            let mut h = Self::new(index, size);
            let mut all = h.tick_at_deadline();

            for peer in h.raft.others() {
                all.extend(h.answer(peer, ControlKind::PreVote, 1, ReplyBody::Granted));
            }

            let persisted = h.persist(&all);
            all.extend(persisted);

            for peer in h.raft.others() {
                all.extend(h.answer(peer, ControlKind::Vote, 1, ReplyBody::Granted));
            }

            let persisted = h.persist(&all);
            all.extend(persisted);
            assert_eq!(h.raft.role.kind(), Role::Leader);
            (h, all)
        }

        fn replicating(size: u64) -> Self {
            let (mut h, _) = Self::leader(size);

            for peer in 1..size {
                h.stream(peer, ReplyBody::Appended { matched: 0 });
            }

            h.settle();
            h
        }

        fn settle(&mut self) {
            while let Some(peer) = (1..self.raft.config.size)
                .find(|p| self.raft.peers[*p as usize].in_flight.is_some())
            {
                let last = self.raft.log.last.index;
                self.stream(peer, ReplyBody::Appended { matched: last });
            }
        }

        fn follower(index: u64, size: u64, term: u64, count: u64) -> Self {
            let mut h = Self::new(index, size);
            let (_, effects) = h.message(
                0,
                term,
                Body::Append {
                    prev: LogId::default(),
                    entries: entries(1, count, term),
                    commit: 0,
                    outcomes: Outcomes::default(),
                    view: vec![],
                },
            );
            h.persist(&effects);
            h
        }
    }

    fn reply(from: u64, term: u64, body: ReplyBody) -> Reply<u64> {
        Reply {
            hash: HASH,
            from,
            term,
            body,
            applied: 0,
            faults: vec![],
            needs_snapshot: false,
            reconciled: 0,
        }
    }

    fn last_job(effects: &[TestEffect]) -> Option<u64> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Write { job, .. } => Some(*job),
                _ => None,
            })
            .max()
    }

    fn writes(effects: &[TestEffect]) -> Vec<Vec<LogOp<u64, u64>>> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Write { ops, .. } => Some(ops.clone()),
                _ => None,
            })
            .collect()
    }

    fn replies(effects: &[TestEffect]) -> Vec<(u64, ReplyBody)> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Reply { id, reply } => Some((*id, reply.body.clone())),
                _ => None,
            })
            .collect()
    }

    fn reply_bodies(effects: &[TestEffect]) -> Vec<ReplyBody> {
        replies(effects).into_iter().map(|(_, b)| b).collect()
    }

    fn sends(effects: &[TestEffect]) -> Vec<(u64, Outbound<u64>)> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Send { peer, outbound } => Some((*peer, outbound.clone())),
                _ => None,
            })
            .collect()
    }

    fn fetches(effects: &[TestEffect]) -> Vec<(u64, u64, Target<u64>, u64)> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Fetch {
                    fetch,
                    peer,
                    target,
                    offset,
                } => Some((*fetch, *peer, target.clone(), *offset)),
                _ => None,
            })
            .collect()
    }

    fn chunk(offset: u64, len: usize) -> Chunk {
        Chunk {
            offset,
            data: vec![1; len],
            crc: 0,
        }
    }

    fn controls(effects: &[TestEffect]) -> Vec<(u64, ControlKind, u64, Body<u64, u64>)> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Control {
                    peer,
                    kind,
                    message,
                } => Some((*peer, *kind, message.term, message.body.clone())),
                _ => None,
            })
            .collect()
    }

    fn commits(effects: &[TestEffect]) -> Vec<u64> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Commit { index } => Some(*index),
                _ => None,
            })
            .collect()
    }

    fn id(index: u64, term: u64) -> LogId {
        LogId { index, term }
    }

    fn append(prev: LogId, entries: Vec<Entry<u64, u64>>, commit: u64) -> Body<u64, u64> {
        Body::Append {
            prev,
            entries,
            commit,
            outcomes: Outcomes::default(),
            view: vec![],
        }
    }

    fn viewed(prev: LogId, view: Vec<NodeView>) -> Body<u64, u64> {
        Body::Append {
            prev,
            entries: vec![],
            commit: 0,
            outcomes: Outcomes::default(),
            view,
        }
    }

    fn node(applied: u64, live: bool, resync: bool) -> NodeView {
        NodeView {
            applied,
            live,
            resync,
        }
    }

    fn heartbeat(term: u64, prev: LogId, commit: u64) -> Outbound<u64> {
        Outbound::Append {
            term,
            prev,
            from: prev.index + 1,
            to: prev.index,
            commit,
            max: MAX_APPEND,
        }
    }

    fn restarted(index: u64, size: u64, term: u64, last: u64) -> Harness {
        let ids: Vec<LogId> = (1..=last).map(|i| id(i, term)).collect();
        Harness::with_log(
            index,
            size,
            LogState {
                hard: HardState {
                    term,
                    voted_for: None,
                },
                first: LogId::default(),
                last: id(last, term),
            },
            &ids,
        )
    }

    fn holding_follower() -> (Harness, Vec<TestEffect>) {
        let mut h = Harness::follower(1, 3, 1, 1);
        let (_, effects) = h.message(0, 1, append(id(1, 1), entries(2, 2, 1), 0));
        assert!(replies(&effects).is_empty());
        (h, effects)
    }

    fn fault(resource: u64, since: u64) -> Fault<u64> {
        Fault { resource, since }
    }

    fn abandons(effects: &[TestEffect]) -> Vec<Abandon<u64>> {
        writes(effects)
            .into_iter()
            .flatten()
            .filter_map(|op| match op {
                LogOp::Append(entries) => Some(entries),
                _ => None,
            })
            .flatten()
            .flat_map(|entry| entry.abandons)
            .collect()
    }

    fn abandon(index: u64, resources: Vec<u64>, snapshot: bool) -> Abandon<u64> {
        Abandon {
            index,
            origin: 0,
            resources,
            snapshot,
        }
    }

    fn append_sizes(effects: &[TestEffect]) -> Vec<u64> {
        sends(effects)
            .into_iter()
            .filter_map(|(_, send)| {
                let Outbound::Append { max, .. } = send else {
                    return None;
                };
                Some(max)
            })
            .collect()
    }

    fn answer_streams(h: &mut Harness) -> Vec<TestEffect> {
        let mut all = vec![];

        while let Some(peer) = h
            .raft
            .others()
            .find(|p| h.raft.peers[*p as usize].in_flight.is_some())
        {
            let matched = h.raft.log.last.index;
            all.extend(h.stream(peer, ReplyBody::Appended { matched }));
        }

        all
    }

    fn heartbeats(h: &mut Harness, duration: Duration) -> Vec<TestEffect> {
        let until = h.now + duration;
        let mut all = vec![];

        while h.now < until {
            h.advance(h.config().heartbeat_interval);
            all.extend(h.step(Input::Tick));
            all.extend(answer_streams(h));
        }

        all
    }

    fn take_overs(effects: &[TestEffect]) -> Vec<u64> {
        controls(effects)
            .into_iter()
            .filter(|(_, kind, _, body)| *kind == ControlKind::TakeOver && *body == Body::TakeOver)
            .map(|(peer, ..)| peer)
            .collect()
    }

    fn proposed(effects: &[TestEffect]) -> bool {
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Proposed { .. }))
    }

    fn refused(effects: &[TestEffect]) -> Vec<ClusterError> {
        effects
            .iter()
            .filter_map(|effect| {
                let Effect::Refused { error, .. } = effect else {
                    return None;
                };
                Some(error.clone())
            })
            .collect()
    }

    fn stalled() -> Harness {
        let mut h = Harness::replicating(3);
        h.step(Input::Propose { id: 1, data: 5 });
        answer_streams(&mut h);
        h
    }

    mod raft {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_start_as_follower_with_the_election_staggered_by_index() {
                // GIVEN
                let h0 = Harness::new(0, 3);
                let h2 = Harness::new(2, 3);

                // WHEN
                let deadlines = [h0.raft.next_deadline(), h2.raft.next_deadline()];

                // THEN
                assert_eq!(h0.raft.status().role, Role::Follower);
                assert_eq!(deadlines[0], Some(h0.now));
                assert_eq!(deadlines[1], Some(h2.now + h2.config().election_factor * 2));
            }

            #[test]
            fn new_should_restore_the_log_and_the_hard_state() {
                // GIVEN
                let h = restarted(1, 3, 4, 5);

                // WHEN
                let status = h.raft.status();

                // THEN
                assert_eq!(status.term, 4);
                assert_eq!(status.last, id(5, 4));
                assert_eq!(status.durable, 5);
                assert_eq!(status.commit, 0);
            }
        }

        mod tick {
            use super::*;

            fn lagging_unheard() -> Harness {
                let mut h = Harness::replicating(2);
                h.raft.config.max_log_entries = 1;

                for i in 0..10 {
                    let proposed = h.step(Input::Propose { id: i, data: i });
                    h.persist(&proposed);
                }

                h.settle();
                h.step(Input::Applied { index: 11 });
                h.raft.peers[1].next = 2;
                h.raft.peers[1].matched = 1;
                h.advance(h.config().term_timeout);
                h
            }

            fn lagging_heartbeat() -> Vec<(u64, Outbound<u64>)> {
                vec![(
                    1,
                    Outbound::Append {
                        term: 1,
                        prev: id(10, 1),
                        from: 11,
                        to: 10,
                        commit: 11,
                        max: MAX_APPEND,
                    },
                )]
            }

            #[test]
            fn tick_of_an_unheard_follower_behind_the_log_should_send_it_only_heartbeats() {
                // GIVEN
                let mut h = lagging_unheard();

                // WHEN
                let effects = h.tick_at_deadline();

                // THEN
                assert!(
                    !effects
                        .iter()
                        .any(|e| matches!(e, Effect::StageSnapshot { .. }))
                );
                assert_eq!(h.raft.peers[1].mode, StreamMode::Log);
                assert_eq!(sends(&effects), lagging_heartbeat());
            }

            #[test]
            fn tick_of_an_unheard_follower_behind_the_log_should_not_send_a_heartbeat_before_due() {
                // GIVEN
                let mut h = lagging_unheard();
                h.raft.peers[1].last_sent = Some(h.now);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(sends(&effects), vec![]);
            }

            #[test]
            fn tick_of_a_heard_follower_behind_the_log_should_stage_a_snapshot() {
                // GIVEN
                let mut h = lagging_unheard();
                h.raft.peers[1].heard = Some(h.now);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert!(effects.contains(&Effect::StageSnapshot { upto: 11 }));
                assert_eq!(h.raft.peers[1].mode, StreamMode::Snapshot { offset: 0 });
            }

            #[test]
            fn tick_of_a_heard_follower_behind_the_log_on_a_faulted_leader_should_stage_below_the_fault()
             {
                // GIVEN
                let mut h = lagging_unheard();
                h.raft.peers[1].heard = Some(h.now);
                h.raft.faults = vec![fault(3, 12), fault(4, 11)];

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert!(effects.contains(&Effect::StageSnapshot { upto: 10 }));
                assert!(matches!(
                    h.raft.stages.snapshot,
                    SnapshotStage::Staging { from: 10 }
                ));
            }

            #[test]
            fn tick_of_a_heard_follower_behind_the_log_on_a_leader_faulted_below_its_log_should_stage_at_the_log()
             {
                // GIVEN
                let mut h = lagging_unheard();
                h.raft.peers[1].heard = Some(h.now);
                h.raft.faults = vec![fault(3, 1)];
                let first = h.raft.log.first.index;

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert!(effects.contains(&Effect::StageSnapshot { upto: first }));
            }

            #[test]
            fn tick_of_a_heard_follower_behind_after_a_transfer_should_back_off_the_snapshot() {
                // GIVEN
                let mut h = lagging_unheard();
                h.raft.peers[1].heard = Some(h.now);
                h.raft.peers[1].transferred = true;

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert!(effects.is_empty());
                assert_eq!(
                    h.raft.peers[1].retry_at,
                    Some(h.now + h.config().backoff_min)
                );
            }

            #[test]
            fn tick_of_a_heard_follower_in_the_snapshot_mode_should_offer_the_staged_snapshot() {
                // GIVEN
                let mut h = lagging_unheard();
                h.raft.peers[1].mode = StreamMode::Snapshot { offset: 4 };
                h.raft.peers[1].heard = Some(h.now);
                let used = h.now;
                let meta = SnapshotMeta {
                    id: 3,
                    last: id(10, 1),
                    size: 10,
                };
                h.raft.stages.snapshot = SnapshotStage::Staged {
                    meta: meta.clone(),
                    used,
                };

                // WHEN
                let effects = h.tick_at_deadline();
                h.stream(1, ReplyBody::Appended { matched: 10 });

                // THEN
                assert_eq!(
                    sends(&effects),
                    vec![(
                        1,
                        Outbound::Offer {
                            term: 1,
                            target: Target::Snapshot(meta),
                        }
                    )]
                );
                let peer = &h.raft.peers[1];
                assert_eq!(
                    (peer.matched, peer.next, peer.mode),
                    (10, 11, StreamMode::Log)
                );
            }

            #[test]
            fn tick_of_an_unheard_follower_in_the_snapshot_mode_should_send_it_no_offer() {
                // GIVEN
                let mut h = lagging_unheard();
                h.raft.peers[1].mode = StreamMode::Snapshot { offset: 0 };
                let used = h.now;
                h.raft.stages.snapshot = SnapshotStage::Staged {
                    meta: SnapshotMeta {
                        id: 3,
                        last: id(10, 1),
                        size: 10,
                    },
                    used,
                };

                // WHEN
                let effects = h.tick_at_deadline();

                // THEN
                assert!(
                    !effects
                        .iter()
                        .any(|e| matches!(e, Effect::StageSnapshot { .. }))
                );
                assert_eq!(sends(&effects), lagging_heartbeat());
            }

            #[test]
            fn tick_of_a_pre_candidate_before_its_election_timeout_should_do_nothing() {
                // GIVEN
                let mut h = Harness::new(0, 3);
                h.tick_at_deadline();

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert!(effects.is_empty());
                assert_eq!(h.raft.status().role, Role::PreCandidate);
            }

            #[test]
            fn tick_should_pre_vote_for_the_next_term_without_changing_it() {
                // GIVEN
                let mut h = Harness::new(0, 3);

                // WHEN
                let effects = h.tick_at_deadline();

                // THEN
                assert_eq!(h.raft.status().role, Role::PreCandidate);
                assert_eq!(h.raft.status().term, 0);
                assert_eq!(
                    controls(&effects),
                    vec![
                        (1, ControlKind::PreVote, 1, Body::PreVote { last: id(0, 0) }),
                        (2, ControlKind::PreVote, 1, Body::PreVote { last: id(0, 0) })
                    ]
                );
                assert!(writes(&effects).is_empty());
            }

            #[test]
            fn tick_follower_with_a_stagger_beyond_the_term_timeout_should_stand_after_it() {
                // GIVEN
                let mut h = Harness::new(2, 3);
                h.raft.config.election_factor = h.config().term_timeout * 2;
                let (_, effects) = h.message(
                    0,
                    1,
                    Body::Append {
                        prev: LogId::default(),
                        entries: entries(1, 1, 1),
                        commit: 0,
                        outcomes: Outcomes::default(),
                        view: vec![],
                    },
                );
                h.persist(&effects);
                let deadline = h.now + h.config().election_delay();
                assert!(deadline > h.now + h.config().term_timeout * 4);

                // WHEN
                while h.now + h.config().heartbeat_interval < deadline {
                    h.advance(h.config().heartbeat_interval);
                    assert!(controls(&h.step(Input::Tick)).is_empty());
                }
                let effects = h.tick_at_deadline();

                // THEN
                assert_eq!(h.now, deadline);
                assert_eq!(h.raft.status().role, Role::PreCandidate);
                assert_eq!(controls(&effects).len(), 2);
            }

            #[test]
            fn tick_faulted_follower_unheard_for_the_election_delay_should_stand() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.step(Input::Faulted { fault: fault(1, 1) });
                let deadline = h.now + h.config().election_delay();

                // WHEN
                let effects = h.tick_at_deadline();

                // THEN
                assert_eq!(h.now, deadline);
                assert_eq!(h.raft.status().role, Role::PreCandidate);
                assert_eq!(controls(&effects).len(), 2);
            }

            #[test]
            fn tick_single_node_should_elect_itself() {
                // GIVEN
                let mut h = Harness::new(0, 1);

                // WHEN
                let effects = h.tick_at_deadline();
                let effects = h.persist(&effects);
                let committed = h.persist(&effects);

                // THEN
                assert_eq!(h.raft.status().role, Role::Leader);
                assert_eq!(h.raft.status().term, 1);
                assert_eq!(commits(&committed), vec![1]);
            }

            #[test]
            fn tick_failed_pre_vote_round_should_retry_after_the_retry_delay() {
                // GIVEN
                let mut h = Harness::new(1, 3);
                h.tick_at_deadline();
                let start = h.now;

                // WHEN
                let effects = h.tick_at_deadline();

                // THEN
                assert_eq!(h.now, start + h.config().retry_delay());
                assert_eq!(controls(&effects).len(), 2);
            }

            #[test]
            fn tick_late_after_a_stall_should_shift_the_election() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let deadline = h.raft.next_deadline().unwrap();
                let late = h.config().term_timeout * 2;
                h.now = deadline + late;

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert!(controls(&effects).is_empty());
                assert_eq!(h.raft.status().role, Role::Follower);
                assert_eq!(
                    h.raft.next_deadline(),
                    Some(h.now + h.config().heartbeat_interval * 2)
                );
            }

            #[test]
            fn tick_of_a_leader_stepped_down_for_an_unreadable_log_should_sit_out_an_extra_election_delay()
             {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.step(Input::LogUnreadable);
                let deadline = h.now + h.config().election_delay() * 2;

                // WHEN
                let effects = h.tick_at_deadline();

                // THEN
                assert_eq!(h.now, deadline);
                assert_eq!(h.raft.status().role, Role::PreCandidate);
                assert_eq!(controls(&effects).len(), 2);
            }

            #[test]
            fn tick_single_node_needing_a_snapshot_should_elect_itself_after_sitting_out() {
                // GIVEN
                let mut h = Harness::new(0, 1);
                h.step(Input::NeedsSnapshot);
                let deadline = h.now + h.config().election_delay() * 2;

                // WHEN
                let effects = h.tick_at_deadline();
                h.persist(&effects);

                // THEN
                assert_eq!(h.now, deadline);
                assert_eq!(h.raft.status().role, Role::Leader);
            }

            #[test]
            fn tick_installing_follower_should_not_campaign() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.raft.installs.installing = true;

                // WHEN
                let deadline = h.raft.next_deadline();

                // THEN
                assert_eq!(deadline, None);
            }

            #[test]
            fn tick_leader_should_send_a_heartbeat_to_an_idle_follower() {
                // GIVEN
                let mut h = Harness::replicating(2);
                let start = h.now;

                // WHEN
                let deadline = h.raft.next_deadline().unwrap();
                let effects = h.tick_at_deadline();

                // THEN
                assert_eq!(deadline, start + h.config().heartbeat_interval);
                assert_eq!(sends(&effects), vec![(1, heartbeat(1, id(1, 1), 1))]);
            }

            #[test]
            fn tick_while_holding_a_reply_to_the_leader_should_delay_the_election() {
                // GIVEN
                let (mut h, _) = holding_follower();
                h.advance(h.config().election_delay() + Duration::from_millis(1));

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert!(controls(&effects).is_empty());
                assert_eq!(h.raft.status().leader, Some(0));
            }

            #[test]
            fn tick_of_a_leader_with_a_write_pending_for_twice_the_term_timeout_should_refuse_proposals_and_hand_over()
             {
                // GIVEN
                let mut h = stalled();
                let (term, heartbeat) = (h.config().term_timeout, h.config().heartbeat_interval);

                // WHEN
                let early = heartbeats(&mut h, term * 2 - heartbeat);
                let accepted = h.step(Input::Propose { id: 2, data: 6 });
                answer_streams(&mut h);
                let late = heartbeats(&mut h, heartbeat);
                let stalled = h.step(Input::Propose { id: 3, data: 7 });

                // THEN
                assert!(take_overs(&early).is_empty());
                assert!(proposed(&accepted));
                assert!(refused(&accepted).is_empty());
                assert_eq!(take_overs(&late), [1]);
                assert_eq!(refused(&stalled), [ClusterError::Stalled]);
            }

            #[test]
            fn tick_of_a_stalled_leader_should_tell_the_target_to_take_over_once_it_matched_the_log()
             {
                // GIVEN
                let mut h = stalled();
                let (term, heartbeat) = (h.config().term_timeout, h.config().heartbeat_interval);
                heartbeats(&mut h, term * 2 - heartbeat);
                h.step(Input::Propose { id: 2, data: 6 });
                let last = h.raft.log.last.index;
                h.stream(1, ReplyBody::Appended { matched: last - 1 });
                h.stream(2, ReplyBody::Appended { matched: last - 1 });

                // WHEN
                h.advance(heartbeat);
                let waiting = h.step(Input::Tick);
                let behind = h.stream(2, ReplyBody::Appended { matched: last });
                let caught_up = h.stream(1, ReplyBody::Appended { matched: last });

                // THEN
                assert!(take_overs(&waiting).is_empty());
                assert!(take_overs(&behind).is_empty());
                assert_eq!(take_overs(&caught_up), [1]);
            }

            #[test]
            fn tick_of_a_leader_should_not_hand_over_to_a_lower_peer_whose_log_stopped_advancing() {
                // GIVEN
                let (mut h, _) = Harness::leader_at(1, 3);
                answer_streams(&mut h);
                let stuck = h.raft.peers[0].matched;
                let until = h.now + PREFERRED_AFTER + Duration::from_secs(2);
                let mut effects = vec![];

                // WHEN
                for id in 10.. {
                    if h.now >= until {
                        break;
                    }

                    h.advance(h.config().heartbeat_interval);
                    let proposed = h.step(Input::Propose { id, data: 1 });
                    h.persist(&proposed);
                    effects.extend(h.step(Input::Tick));
                    let last = h.raft.log.last.index;
                    effects.extend(h.stream(2, ReplyBody::Appended { matched: last }));
                    effects.extend(h.stream(0, ReplyBody::Appended { matched: stuck }));
                }

                // THEN
                assert!(h.raft.peers[0].heard(h.now, h.config()));
                assert!(h.raft.peers[0].matched < h.raft.log.last.index);
                assert!(take_overs(&effects).is_empty());
            }

            #[test]
            fn tick_of_a_leader_after_an_expired_take_back_should_wait_a_minute_for_the_next() {
                // GIVEN
                let (mut h, _) = Harness::leader_at(1, 3);
                answer_streams(&mut h);
                let first = heartbeats(&mut h, PREFERRED_AFTER + Duration::from_secs(1));

                // WHEN
                let term_timeout = h.config().term_timeout;
                let window = heartbeats(&mut h, term_timeout + Duration::from_secs(1));
                let backed_off = heartbeats(&mut h, PREFERRED_AFTER - Duration::from_secs(5));
                let again = heartbeats(&mut h, Duration::from_secs(10));

                // THEN
                assert_eq!(take_overs(&first), [0]);
                assert!(take_overs(&window).is_empty());
                assert!(take_overs(&backed_off).is_empty());
                assert_eq!(take_overs(&again), [0]);
            }

            #[test]
            fn tick_of_a_leader_should_hand_over_to_a_lower_peer_replicating_healthily_for_a_minute()
             {
                // GIVEN
                let (mut h, _) = Harness::leader_at(1, 3);
                answer_streams(&mut h);

                // WHEN
                let early = heartbeats(&mut h, PREFERRED_AFTER - Duration::from_secs(1));
                let late = heartbeats(&mut h, Duration::from_secs(2));

                // THEN
                assert!(take_overs(&early).is_empty());
                assert_eq!(take_overs(&late), [0]);
            }
        }

        mod answered {
            use super::*;

            #[test]
            fn answered_refused_take_over_should_end_the_handover() {
                // GIVEN
                let (mut h, _) = Harness::leader_at(1, 3);
                answer_streams(&mut h);
                let handing_over = heartbeats(&mut h, PREFERRED_AFTER + Duration::from_secs(1));
                let term = h.raft.hard.term;

                // WHEN
                h.answer(0, ControlKind::TakeOver, term, ReplyBody::Refused);
                let accepted = h.step(Input::Propose { id: 9, data: 1 });
                h.persist(&accepted);
                let later = heartbeats(&mut h, Duration::from_secs(10));

                // THEN
                assert_eq!(take_overs(&handing_over), [0]);
                assert!(proposed(&accepted));
                assert!(take_overs(&later).is_empty());
            }

            #[test]
            fn answered_pre_vote_majority_should_persist_the_vote_before_requesting_votes() {
                // GIVEN
                let mut h = Harness::new(0, 3);
                h.tick_at_deadline();

                // WHEN
                let campaign = h.answer(1, ControlKind::PreVote, 1, ReplyBody::Granted);
                let persisted = h.persist(&campaign);

                // THEN
                assert_eq!(h.raft.status().role, Role::Candidate);
                assert_eq!(
                    writes(&campaign),
                    vec![vec![LogOp::Hard(HardState {
                        term: 1,
                        voted_for: Some(0)
                    })]]
                );
                assert!(controls(&campaign).is_empty());
                assert_eq!(
                    controls(&persisted),
                    vec![
                        (
                            1,
                            ControlKind::Vote,
                            1,
                            Body::Vote {
                                last: id(0, 0),
                                handover: false
                            }
                        ),
                        (
                            2,
                            ControlKind::Vote,
                            1,
                            Body::Vote {
                                last: id(0, 0),
                                handover: false
                            }
                        )
                    ]
                );
            }

            fn answer_needing_a_snapshot(
                h: &mut Harness,
                peer: u64,
                kind: ControlKind,
                term: u64,
            ) -> Vec<TestEffect> {
                let mut reply = reply(peer, term, ReplyBody::Granted);
                reply.needs_snapshot = true;
                h.step(Input::Answered {
                    peer,
                    kind,
                    term,
                    result: Ok(reply),
                })
            }

            #[test]
            fn answered_pre_vote_of_a_node_needing_a_snapshot_should_count_only_peers_needing_one()
            {
                // GIVEN
                let mut h = Harness::new(0, 3);
                h.step(Input::NeedsSnapshot);
                h.tick_at_deadline();

                // WHEN
                h.answer(1, ControlKind::PreVote, 1, ReplyBody::Granted);
                let healthy = h.raft.status().role;
                answer_needing_a_snapshot(&mut h, 2, ControlKind::PreVote, 1);

                // THEN
                assert_eq!(healthy, Role::PreCandidate);
                assert_eq!(h.raft.status().role, Role::Candidate);
            }

            #[test]
            fn answered_vote_of_a_node_needing_a_snapshot_should_count_only_peers_needing_one() {
                // GIVEN
                let mut h = Harness::new(0, 3);
                h.step(Input::NeedsSnapshot);
                h.tick_at_deadline();
                let campaign = answer_needing_a_snapshot(&mut h, 2, ControlKind::PreVote, 1);
                h.persist(&campaign);

                // WHEN
                h.answer(1, ControlKind::Vote, 1, ReplyBody::Granted);
                let healthy = h.raft.status().role;
                answer_needing_a_snapshot(&mut h, 2, ControlKind::Vote, 1);

                // THEN
                assert_eq!(healthy, Role::Candidate);
                assert_eq!(h.raft.status().role, Role::Leader);
            }

            #[test]
            fn answered_uninformed_should_count_only_when_the_candidate_is_informed() {
                // GIVEN
                let mut h = restarted(0, 3, 2, 1);
                h.tick_at_deadline();

                // WHEN
                let uninformed = h.answer(1, ControlKind::PreVote, 3, ReplyBody::Uninformed);
                h.advance(h.config().term_timeout);
                h.tick_at_deadline();
                let informed = h.answer(1, ControlKind::PreVote, 3, ReplyBody::Uninformed);

                // THEN
                assert!(writes(&uninformed).is_empty());
                assert_eq!(writes(&informed).len(), 1);
                assert_eq!(h.raft.status().role, Role::Candidate);
            }

            #[test]
            fn answered_vote_majority_should_lead_with_a_noop_and_send_it_to_the_followers() {
                // GIVEN
                let mut h = Harness::new(0, 3);
                let mut effects = h.tick_at_deadline();
                effects.extend(h.answer(1, ControlKind::PreVote, 1, ReplyBody::Granted));
                h.persist(&effects);

                // WHEN
                let effects = h.answer(2, ControlKind::Vote, 1, ReplyBody::Granted);

                // THEN
                assert_eq!(h.raft.status().role, Role::Leader);
                assert_eq!(h.raft.status().leader, Some(0));
                assert_eq!(
                    writes(&effects),
                    vec![vec![LogOp::Append(vec![Entry {
                        index: 1,
                        term: 1,
                        payload: Payload::Noop,
                        abandons: vec![],
                    }])]]
                );
                let noop = Outbound::Append {
                    term: 1,
                    prev: id(0, 0),
                    from: 1,
                    to: 1,
                    commit: 0,
                    max: MAX_APPEND,
                };
                assert_eq!(sends(&effects), vec![(1, noop.clone()), (2, noop)]);
            }

            #[test]
            fn answered_vote_before_the_own_vote_is_durable_should_be_ignored() {
                // GIVEN
                let mut h = Harness::new(0, 3);
                h.tick_at_deadline();
                h.answer(1, ControlKind::PreVote, 1, ReplyBody::Granted);

                // WHEN
                h.answer(2, ControlKind::Vote, 1, ReplyBody::Granted);

                // THEN
                assert_eq!(h.raft.status().role, Role::Candidate);
            }

            #[test]
            fn answered_refusal_with_a_higher_term_should_follow_it() {
                // GIVEN
                let mut h = Harness::new(0, 3);
                h.tick_at_deadline();

                // WHEN
                let effects = h.step(Input::Answered {
                    peer: 1,
                    kind: ControlKind::PreVote,
                    term: 1,
                    result: Ok(reply(1, 5, ReplyBody::Refused)),
                });

                // THEN
                assert_eq!(h.raft.status().role, Role::Follower);
                assert_eq!(h.raft.status().term, 5);
                assert_eq!(
                    writes(&effects),
                    vec![vec![LogOp::Hard(HardState {
                        term: 5,
                        voted_for: None
                    })]]
                );
            }

            #[test]
            fn answered_stale_round_or_failure_should_be_ignored() {
                // GIVEN
                let mut h = Harness::new(0, 3);
                h.tick_at_deadline();

                // WHEN
                let stale = h.answer(1, ControlKind::PreVote, 7, ReplyBody::Granted);
                let failed = h.step(Input::Answered {
                    peer: 2,
                    kind: ControlKind::PreVote,
                    term: 1,
                    result: Err(StreamError::Timeout),
                });
                let foreign = h.step(Input::Answered {
                    peer: 2,
                    kind: ControlKind::PreVote,
                    term: 1,
                    result: Ok(Reply {
                        hash: HASH + 1,
                        ..reply(2, 0, ReplyBody::Granted)
                    }),
                });

                // THEN
                assert!(stale.is_empty() && failed.is_empty() && foreign.is_empty());
                assert_eq!(h.raft.status().role, Role::PreCandidate);
            }

            #[test]
            fn answered_take_over_should_only_hear_the_peer() {
                // GIVEN
                let mut h = Harness::replicating(3);
                let term = h.raft.hard.term;

                // WHEN
                let effects = h.answer(1, ControlKind::TakeOver, term, ReplyBody::Granted);

                // THEN
                assert!(effects.is_empty());
                assert_eq!(h.raft.peers[1].heard, Some(h.now));
            }
        }

        mod receiving {
            use super::*;

            const MS: Duration = Duration::from_millis(1);

            fn viewed_follower() -> Harness {
                let mut h = Harness::new(1, 3);
                let (_, effects) = h.message(
                    0,
                    1,
                    Body::Append {
                        prev: LogId::default(),
                        entries: entries(1, 1, 1),
                        commit: 0,
                        outcomes: Outcomes::default(),
                        view: vec![node(1, true, false); 3],
                    },
                );
                h.persist(&effects);
                h
            }

            #[test]
            fn receiving_from_the_leader_should_keep_hearing_it() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.advance(h.config().term_timeout);

                // WHEN
                h.step(Input::Receiving { from: 0, term: 1 });
                h.advance(h.config().term_timeout - MS);
                let (_, effects) = h.message(2, 2, Body::PreVote { last: id(1, 1) });

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
            }

            #[test]
            fn receiving_from_the_leader_should_delay_the_election() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.advance(h.config().election_delay() - Duration::from_millis(1));

                // WHEN
                h.step(Input::Receiving { from: 0, term: 1 });
                h.advance(Duration::from_millis(2));
                let effects = h.step(Input::Tick);

                // THEN
                assert!(controls(&effects).is_empty());
                assert_eq!(h.raft.status().leader, Some(0));
            }

            #[test]
            fn receiving_from_the_leader_should_keep_its_view() {
                // GIVEN
                let mut h = viewed_follower();
                h.advance(h.config().term_timeout - MS);

                // WHEN
                h.step(Input::Receiving { from: 0, term: 1 });
                h.advance(Duration::from_millis(2));
                h.step(Input::Tick);

                // THEN
                assert_eq!(h.raft.status().view, vec![node(1, true, false); 3]);
            }

            #[test]
            fn receiving_from_another_node_or_term_should_not_delay_the_election() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 2, 1);
                h.advance(h.config().election_delay() - Duration::from_millis(1));

                // WHEN
                h.step(Input::Receiving { from: 2, term: 2 });
                h.step(Input::Receiving { from: 0, term: 1 });
                h.advance(Duration::from_millis(2));
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(controls(&effects).len(), 2);
                assert_eq!(h.raft.status().leader, None);
            }

            #[test]
            fn receiving_from_the_leader_of_the_term_after_its_pre_vote_should_follow_it() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.advance(h.config().election_delay());
                h.step(Input::Tick);

                // WHEN
                h.step(Input::Receiving { from: 0, term: 1 });
                h.advance(h.config().election_delay() - Duration::from_millis(1));
                let effects = h.step(Input::Tick);

                // THEN
                assert!(controls(&effects).is_empty());
                assert_eq!(h.raft.status().role, Role::Follower);
                assert_eq!(h.raft.status().leader, Some(0));
            }

            #[test]
            fn receiving_from_a_node_of_an_older_term_after_its_pre_vote_should_not_follow_it() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 2, 1);
                h.advance(h.config().election_delay());
                h.step(Input::Tick);

                // WHEN
                h.step(Input::Receiving { from: 0, term: 1 });

                // THEN
                assert_eq!(h.raft.status().role, Role::PreCandidate);
                assert_eq!(h.raft.status().leader, None);
            }
        }

        mod pre_vote_request {
            use super::*;

            #[test]
            fn pre_vote_request_should_be_granted_to_an_up_to_date_candidate() {
                // GIVEN
                let mut h = Harness::new(1, 3);

                // WHEN
                let (_, effects) = h.message(0, 1, Body::PreVote { last: id(0, 0) });

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Granted]);
                assert!(writes(&effects).is_empty());
                assert_eq!(h.raft.status().term, 0);
                assert_eq!(
                    h.raft.status().vote,
                    Some(Vote {
                        from: 0,
                        term: 1,
                        pre: true,
                        refused: None
                    })
                );
            }

            #[test]
            fn pre_vote_request_should_be_answered_before_a_pending_vote_is_durable() {
                // GIVEN
                let mut h = Harness::new(1, 3);
                let (_, voted) = h.message(
                    2,
                    1,
                    Body::Vote {
                        last: id(0, 0),
                        handover: false,
                    },
                );

                // WHEN
                let (_, effects) = h.message(0, 2, Body::PreVote { last: id(0, 0) });

                // THEN
                assert!(replies(&voted).is_empty());
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Granted]);
            }

            #[test]
            fn pre_vote_request_should_be_refused_while_hearing_a_leader() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);

                // WHEN
                let (_, heard) = h.message(2, 2, Body::PreVote { last: id(1, 1) });
                let heard_vote = h.raft.status().vote.and_then(|vote| vote.refused);
                h.advance(h.config().term_timeout);
                let (_, silent) = h.message(2, 2, Body::PreVote { last: id(1, 1) });

                // THEN
                assert_eq!(reply_bodies(&heard), vec![ReplyBody::Refused]);
                assert_eq!(reply_bodies(&silent), vec![ReplyBody::Granted]);
                assert_eq!(heard_vote, Some(HEARS_LEADER));
            }

            #[test]
            fn pre_vote_request_should_be_refused_to_a_candidate_behind() {
                // GIVEN
                let mut h = restarted(1, 3, 2, 3);
                h.advance(h.config().term_timeout);

                // WHEN
                let (_, shorter) = h.message(0, 3, Body::PreVote { last: id(2, 2) });
                let shorter_vote = h.raft.status().vote.and_then(|vote| vote.refused);
                let (_, older) = h.message(0, 3, Body::PreVote { last: id(9, 1) });
                let (_, same_term) = h.message(0, 2, Body::PreVote { last: id(9, 9) });

                // THEN
                assert_eq!(reply_bodies(&shorter), vec![ReplyBody::Refused]);
                assert_eq!(reply_bodies(&older), vec![ReplyBody::Refused]);
                assert_eq!(reply_bodies(&same_term), vec![ReplyBody::Refused]);
                assert_eq!(shorter_vote, Some(BEHIND));
                assert_eq!(
                    h.raft.status().vote.and_then(|vote| vote.refused),
                    Some(STALE_TERM)
                );
            }

            #[test]
            fn pre_vote_request_to_a_node_with_an_unreadable_log_should_grant_a_shorter_log_only_after_sitting_out()
             {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 3);
                h.step(Input::LogUnreadable);
                h.advance(h.config().election_delay());

                // WHEN
                let (_, early) = h.message(2, 2, Body::PreVote { last: id(1, 1) });
                h.advance(h.config().election_delay());
                let (_, late) = h.message(2, 2, Body::PreVote { last: id(1, 1) });

                // THEN
                assert_eq!(reply_bodies(&early), vec![ReplyBody::Refused]);
                assert_eq!(reply_bodies(&late), vec![ReplyBody::Granted]);
            }

            #[test]
            fn pre_vote_request_to_a_node_needing_a_snapshot_with_a_readable_log_should_refuse_a_shorter_log()
             {
                for faults in [false, true] {
                    // GIVEN
                    let mut h = Harness::follower(1, 3, 1, 3);

                    if faults {
                        h.raft.config.max_faults = 0;
                        h.step(Input::Faulted { fault: fault(1, 1) });
                    } else {
                        h.step(Input::NeedsSnapshot);
                    }

                    assert!(h.raft.status().needs_snapshot);
                    h.advance(h.config().election_delay() * 3);

                    // WHEN
                    let (_, effects) = h.message(2, 2, Body::PreVote { last: id(1, 1) });

                    // THEN
                    assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
                }
            }

            #[test]
            fn pre_vote_request_restarted_node_should_be_uninformed_until_the_term_timeout() {
                // GIVEN
                let mut h = restarted(1, 3, 2, 1);

                // WHEN
                let (_, early) = h.message(0, 3, Body::PreVote { last: id(1, 2) });
                let early_vote = h.raft.status().vote.and_then(|vote| vote.refused);
                h.advance(h.config().term_timeout);
                let (_, late) = h.message(0, 3, Body::PreVote { last: id(1, 2) });

                // THEN
                assert_eq!(reply_bodies(&early), vec![ReplyBody::Uninformed]);
                assert_eq!(early_vote, Some(UNINFORMED));
                assert_eq!(reply_bodies(&late), vec![ReplyBody::Granted]);
            }

            #[test]
            fn pre_vote_request_leader_should_refuse() {
                // GIVEN
                let (mut h, _) = Harness::leader(3);

                // WHEN
                let (_, effects) = h.message(1, 2, Body::PreVote { last: id(5, 1) });

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
                assert_eq!(
                    h.raft.status().vote.and_then(|vote| vote.refused),
                    Some(LEADER)
                );
            }

            #[test]
            fn pre_vote_request_while_holding_a_reply_to_the_leader_should_be_refused() {
                // GIVEN
                let (mut h, _) = holding_follower();
                h.advance(h.config().election_delay() + Duration::from_millis(1));

                // WHEN
                let (_, effects) = h.message(2, 2, Body::PreVote { last: id(2, 1) });

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
            }
        }

        mod vote_request {
            use super::*;

            #[test]
            fn vote_request_should_reply_only_after_the_vote_is_durable() {
                // GIVEN
                let mut h = Harness::new(1, 3);

                // WHEN
                let (id, effects) = h.message(
                    0,
                    1,
                    Body::Vote {
                        last: id(0, 0),
                        handover: false,
                    },
                );
                let persisted = h.persist(&effects);

                // THEN
                assert!(replies(&effects).is_empty());
                assert_eq!(
                    writes(&effects),
                    vec![
                        vec![LogOp::Hard(HardState {
                            term: 1,
                            voted_for: None
                        })],
                        vec![LogOp::Hard(HardState {
                            term: 1,
                            voted_for: Some(0)
                        })]
                    ]
                );
                assert_eq!(replies(&persisted), vec![(id, ReplyBody::Granted)]);
            }

            #[test]
            fn vote_request_to_a_node_with_an_unreadable_log_should_grant_a_shorter_log_only_after_sitting_out()
             {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 3);
                h.step(Input::LogUnreadable);
                h.advance(h.config().election_delay());

                // WHEN
                let (_, early) = h.message(
                    2,
                    2,
                    Body::Vote {
                        last: id(1, 1),
                        handover: false,
                    },
                );
                h.persist(&early);
                h.advance(h.config().election_delay());
                let (_, late) = h.message(
                    2,
                    3,
                    Body::Vote {
                        last: id(1, 1),
                        handover: false,
                    },
                );
                let granted = h.persist(&late);

                // THEN
                assert_eq!(h.raft.hard.voted_for, Some(2));
                assert_eq!(reply_bodies(&granted), vec![ReplyBody::Granted]);
            }

            #[test]
            fn vote_request_should_wait_for_the_earlier_writes_too() {
                // GIVEN
                let mut h = Harness::new(1, 3);
                let (_, first) = h.message(
                    0,
                    1,
                    Body::Vote {
                        last: id(0, 0),
                        handover: false,
                    },
                );
                h.advance(h.config().term_timeout);

                // WHEN
                let (_, voted) = h.message(
                    2,
                    2,
                    Body::Vote {
                        last: id(0, 0),
                        handover: false,
                    },
                );
                let early = h.step(Input::Persisted {
                    job: last_job(&first).unwrap(),
                });
                let late = h.persist(&voted);

                // THEN
                assert!(reply_bodies(&voted).is_empty());
                assert_eq!(reply_bodies(&early), vec![ReplyBody::Granted]);
                assert_eq!(reply_bodies(&late), vec![ReplyBody::Granted]);
            }

            #[test]
            fn vote_request_while_holding_a_reply_to_the_leader_should_be_refused() {
                // GIVEN
                let mut h = Harness::new(1, 3);
                let (_, appended) = h.message(0, 1, append(id(0, 0), entries(1, 2, 1), 0));
                h.advance(h.config().term_timeout);

                // WHEN
                let (_, voted) = h.message(
                    2,
                    2,
                    Body::Vote {
                        last: id(2, 1),
                        handover: false,
                    },
                );
                let released = h.persist(&appended);

                // THEN
                assert_eq!(reply_bodies(&voted), vec![ReplyBody::Refused]);
                assert_eq!(
                    reply_bodies(&released),
                    vec![ReplyBody::Appended { matched: 2 }]
                );
            }

            #[test]
            fn vote_request_should_be_refused_after_voting_for_another() {
                // GIVEN
                let mut h = Harness::new(1, 3);
                let vote = Body::Vote {
                    last: id(0, 0),
                    handover: false,
                };
                let (_, effects) = h.message(0, 1, vote.clone());
                h.persist(&effects);

                // WHEN
                let (_, other) = h.message(2, 1, vote.clone());
                let other_vote = h.raft.status().vote;
                let (_, again) = h.message(0, 1, vote);

                // THEN
                assert_eq!(reply_bodies(&other), vec![ReplyBody::Refused]);
                assert_eq!(reply_bodies(&again), vec![ReplyBody::Granted]);
                assert_eq!(other_vote.and_then(|vote| vote.refused), Some(VOTED));
                assert_eq!(
                    h.raft.status().vote,
                    Some(Vote {
                        from: 0,
                        term: 1,
                        pre: false,
                        refused: None
                    })
                );
            }

            #[test]
            fn vote_request_should_be_refused_while_hearing_a_leader() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);

                // WHEN
                let (_, effects) = h.message(
                    2,
                    2,
                    Body::Vote {
                        last: id(1, 1),
                        handover: false,
                    },
                );

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
                assert_eq!(h.raft.status().leader, Some(0));
                assert_eq!(h.raft.status().term, 1);
                assert_eq!(
                    h.raft.status().vote.and_then(|vote| vote.refused),
                    Some(HEARS_LEADER)
                );
            }

            #[test]
            fn vote_request_should_be_refused_to_a_stale_term_or_a_log_behind() {
                // GIVEN
                let mut h = restarted(1, 3, 3, 2);
                h.advance(h.config().term_timeout);

                // WHEN
                let (_, stale) = h.message(
                    0,
                    2,
                    Body::Vote {
                        last: id(9, 9),
                        handover: false,
                    },
                );
                let stale_vote = h.raft.status().vote.and_then(|vote| vote.refused);
                let (_, behind) = h.message(
                    0,
                    4,
                    Body::Vote {
                        last: id(1, 3),
                        handover: false,
                    },
                );

                // THEN
                assert_eq!(reply_bodies(&stale), vec![ReplyBody::Refused]);
                assert_eq!(reply_bodies(&behind), vec![ReplyBody::Refused]);
                assert_eq!(h.raft.status().term, 4);
                assert_eq!(stale_vote, Some(STALE_TERM));
                assert_eq!(
                    h.raft.status().vote.and_then(|vote| vote.refused),
                    Some(BEHIND)
                );
            }

            #[test]
            fn vote_request_with_a_higher_term_should_not_depose_a_leader() {
                // GIVEN
                let (mut h, _) = Harness::leader(3);

                // WHEN
                let (_, effects) = h.message(
                    1,
                    2,
                    Body::Vote {
                        last: id(1, 1),
                        handover: false,
                    },
                );

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
                assert_eq!(h.raft.status().role, Role::Leader);
            }

            #[test]
            fn vote_request_for_a_handover_of_the_term_of_the_leader_should_be_refused() {
                // GIVEN
                let (mut h, _) = Harness::leader(3);
                let (last, term) = (h.raft.log.last, h.raft.hard.term);

                // WHEN
                let (_, effects) = h.message(
                    1,
                    term,
                    Body::Vote {
                        last,
                        handover: true,
                    },
                );

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
                assert_eq!(
                    h.raft.status().vote.and_then(|vote| vote.refused),
                    Some(CAMPAIGNING)
                );
                assert_eq!(h.raft.status().role, Role::Leader);
            }

            #[test]
            fn vote_request_for_a_handover_should_be_granted_while_hearing_the_leader() {
                // GIVEN
                let mut h = Harness::follower(2, 3, 1, 1);
                let vote = |handover| Body::Vote {
                    last: id(1, 1),
                    handover,
                };

                // WHEN
                let (plain, refused) = h.message(1, 2, vote(false));
                let (request, effects) = h.message(1, 2, vote(true));
                let persisted = h.persist(&effects);

                // THEN
                assert_eq!(replies(&refused), [(plain, ReplyBody::Refused)]);
                assert_eq!(replies(&persisted), [(request, ReplyBody::Granted)]);
            }

            #[test]
            fn vote_request_for_a_handover_should_step_the_leader_down() {
                // GIVEN
                let mut h = Harness::replicating(3);
                let (last, term) = (h.raft.log.last, h.raft.hard.term);

                // WHEN
                let (request, effects) = h.message(
                    1,
                    term + 1,
                    Body::Vote {
                        last,
                        handover: true,
                    },
                );
                let persisted = h.persist(&effects);

                // THEN
                assert!(effects.contains(&Effect::Abandon {
                    after: h.raft.commit
                }));
                assert_eq!(h.raft.role.kind(), Role::Follower);
                assert_eq!(replies(&persisted), [(request, ReplyBody::Granted)]);
            }
        }

        mod take_over_request {
            use super::*;

            #[test]
            fn take_over_request_of_the_leader_should_be_granted_and_stand_with_a_handover_vote() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);

                // WHEN
                let (request, effects) = h.message(0, 1, Body::TakeOver);
                let persisted = h.persist(&effects);

                // THEN
                assert_eq!(replies(&effects), [(request, ReplyBody::Granted)]);
                assert_eq!(h.raft.role.kind(), Role::Candidate);
                let vote = Body::Vote {
                    last: id(1, 1),
                    handover: true,
                };
                assert_eq!(
                    controls(&persisted),
                    [
                        (0, ControlKind::Vote, 2, vote.clone()),
                        (2, ControlKind::Vote, 2, vote)
                    ]
                );
            }

            #[test]
            fn take_over_request_of_another_node_or_term_should_be_refused() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);

                // WHEN
                let (other, from_other) = h.message(2, 1, Body::TakeOver);
                let (later, from_later) = h.message(0, 2, Body::TakeOver);

                // THEN
                assert_eq!(replies(&from_other), [(other, ReplyBody::Refused)]);
                assert_eq!(replies(&from_later), [(later, ReplyBody::Refused)]);
                assert_eq!(h.raft.role.kind(), Role::Follower);
            }
        }

        mod append_request {
            use super::*;

            #[test]
            fn append_request_to_a_follower_held_by_a_fault_past_the_retained_bytes_should_need_a_snapshot()
             {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 0);
                let (_, effects) = h.message(0, 1, append(id(0, 0), entries(1, 10, 1), 10));
                h.persist(&effects);
                h.step(Input::Applied { index: 10 });
                h.step(Input::Faulted { fault: fault(7, 3) });
                let next = entries(11, 11, 1);
                h.raft.config.max_log_bytes = h.raft.log.bytes(2, 10) + next[0].serialized_size();

                // WHEN
                h.message(0, 1, append(id(10, 1), next, 10));
                let within = h.raft.status().needs_snapshot;
                h.message(0, 1, append(id(11, 1), entries(12, 12, 1), 10));

                // THEN
                assert!(!within);
                assert!(h.raft.status().needs_snapshot);
            }

            fn faults(effects: &[TestEffect]) -> Vec<Fault<u64>> {
                effects
                    .iter()
                    .find_map(|effect| match effect {
                        Effect::Reply { reply, .. } => Some(reply.faults.clone()),
                        _ => None,
                    })
                    .expect("a reply")
            }

            #[test]
            fn append_request_should_not_report_a_resource_being_installed_as_faulted() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.raft.faults = vec![fault(7, 1), fault(8, 1)];
                h.raft.installs.resources_installing.insert(7);

                // WHEN
                let (_, effects) = h.message(0, 1, append(id(1, 1), vec![], 1));

                // THEN
                assert_eq!(faults(&effects), vec![fault(8, 1)]);
            }

            #[test]
            fn append_request_of_a_node_needing_a_snapshot_should_report_no_faults() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.raft.faults = vec![fault(7, 1)];
                h.raft.needs_snapshot = true;

                // WHEN
                let (_, effects) = h.message(0, 1, append(id(1, 1), vec![], 1));

                // THEN
                assert_eq!(faults(&effects), vec![]);
            }

            #[test]
            fn append_request_should_write_and_reply_once_durable() {
                // GIVEN
                let mut h = Harness::new(1, 3);

                // WHEN
                let (id, effects) = h.message(0, 1, append(id(0, 0), entries(1, 3, 1), 0));
                let persisted = h.persist(&effects);

                // THEN
                assert!(replies(&effects).is_empty());
                assert_eq!(writes(&effects)[1], vec![LogOp::Append(entries(1, 3, 1))]);
                assert_eq!(
                    replies(&persisted),
                    vec![(id, ReplyBody::Appended { matched: 3 })]
                );
                assert_eq!(h.raft.status().leader, Some(0));
                assert_eq!(h.raft.status().durable, 3);
            }

            #[test]
            fn append_request_held_entries_should_reply_at_once() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 3);

                // WHEN
                let (_, effects) = h.message(0, 1, append(id(1, 1), entries(2, 3, 1), 0));

                // THEN
                assert!(writes(&effects).is_empty());
                assert_eq!(
                    reply_bodies(&effects),
                    vec![ReplyBody::Appended { matched: 3 }]
                );
            }

            #[test]
            fn append_request_after_the_last_should_hint_the_next_index() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 2);

                // WHEN
                let (_, effects) = h.message(0, 1, append(id(5, 1), entries(6, 6, 1), 0));

                // THEN
                assert_eq!(
                    reply_bodies(&effects),
                    vec![ReplyBody::Conflict { term: 0, index: 3 }]
                );
            }

            #[test]
            fn append_request_with_a_conflicting_prev_should_hint_the_start_of_its_term() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 2);
                let (_, effects) = h.message(0, 2, append(id(2, 1), entries(3, 5, 2), 0));
                h.persist(&effects);

                // WHEN
                let (_, effects) = h.message(0, 3, append(id(4, 3), vec![], 0));

                // THEN
                assert_eq!(
                    reply_bodies(&effects),
                    vec![ReplyBody::Conflict { term: 2, index: 3 }]
                );
            }

            #[test]
            fn append_request_conflicting_entries_should_truncate_and_append_in_one_write() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 4);

                // WHEN
                let (_, effects) = h.message(0, 2, append(id(2, 1), entries(3, 3, 2), 2));

                // THEN
                assert_eq!(
                    writes(&effects)[1],
                    vec![
                        LogOp::Truncate { after: 2 },
                        LogOp::Append(entries(3, 3, 2))
                    ]
                );
                assert_eq!(h.raft.status().last, id(3, 2));
                assert_eq!(h.raft.status().durable, 2);
            }

            #[test]
            fn append_request_conflicting_with_a_committed_entry_should_fail() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 4);
                h.message(0, 1, append(id(4, 1), vec![], 3));

                // WHEN
                let (_, effects) = h.message(0, 2, append(id(2, 1), entries(3, 3, 2), 3));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Failed]);
                assert_eq!(h.raft.status().last, id(4, 1));
            }

            #[test]
            fn append_request_should_commit_only_the_matched_and_durable_entries() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 2);

                // WHEN
                let (_, matched) = h.message(0, 1, append(id(1, 1), vec![], 5));
                let (_, appended) = h.message(0, 1, append(id(2, 1), entries(3, 4, 1), 5));
                let persisted = h.persist(&appended);

                // THEN
                assert_eq!(commits(&matched), vec![1]);
                assert_eq!(commits(&appended), vec![2]);
                assert_eq!(commits(&persisted), vec![4]);
                assert_eq!(h.raft.status().commit, 4);
            }

            #[test]
            fn append_request_before_the_first_should_skip_the_pruned_entries() {
                // GIVEN
                let mut h = Harness::with_log(
                    1,
                    3,
                    LogState {
                        hard: HardState {
                            term: 1,
                            voted_for: None,
                        },
                        first: id(3, 1),
                        last: id(3, 1),
                    },
                    &[],
                );

                // WHEN
                let (_, covered) = h.message(0, 1, append(id(0, 0), entries(1, 2, 1), 0));
                let (_, effects) = h.message(0, 1, append(id(1, 1), entries(2, 5, 1), 0));

                // THEN
                assert_eq!(
                    reply_bodies(&covered),
                    vec![ReplyBody::Appended { matched: 2 }]
                );
                assert_eq!(
                    writes(&effects),
                    vec![vec![LogOp::Append(entries(4, 5, 1))]]
                );
            }

            #[test]
            fn append_request_of_a_stale_term_should_be_refused_without_a_change() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 2, 1);

                // WHEN
                let (_, effects) = h.message(2, 1, append(id(1, 1), entries(2, 2, 1), 0));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::StaleTerm]);
                assert_eq!(h.raft.status().leader, Some(0));
                assert!(writes(&effects).is_empty());
            }

            #[test]
            fn append_request_should_depose_a_candidate_of_the_same_term() {
                // GIVEN
                let mut h = Harness::new(1, 3);
                let effects = h.tick_at_deadline();
                let effects = [
                    effects,
                    h.answer(0, ControlKind::PreVote, 1, ReplyBody::Granted),
                ]
                .concat();
                h.persist(&effects);

                // WHEN
                h.message(2, 1, append(id(0, 0), vec![], 0));

                // THEN
                assert_eq!(h.raft.status().role, Role::Follower);
                assert_eq!(h.raft.status().leader, Some(2));
            }

            #[test]
            fn append_request_while_installing_should_answer_installing() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.raft.installs.installing = true;

                // WHEN
                let (_, effects) = h.message(0, 1, append(id(1, 1), entries(2, 2, 1), 0));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Installing]);
            }

            #[test]
            fn append_request_of_another_cluster_should_be_refused() {
                // GIVEN
                let mut h = Harness::new(1, 3);

                // WHEN
                let effects = h.step(Input::Message {
                    id: 1,
                    message: Message {
                        hash: HASH + 1,
                        from: 0,
                        to: 1,
                        term: 1,
                        body: append(id(0, 0), vec![], 0),
                    },
                });
                let wrong_to = h.step(Input::Message {
                    id: 2,
                    message: Message {
                        hash: HASH,
                        from: 0,
                        to: 2,
                        term: 1,
                        body: append(id(0, 0), vec![], 0),
                    },
                });

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::ClusterMismatch]);
                assert_eq!(reply_bodies(&wrong_to), vec![ReplyBody::ClusterMismatch]);
                assert_eq!(h.raft.status().term, 0);
            }
        }

        mod snapshot_request {
            use super::*;

            fn meta(size: u64) -> SnapshotMeta {
                SnapshotMeta {
                    id: 9,
                    last: id(10, 1),
                    size,
                }
            }

            fn offer(h: &mut Harness, meta: SnapshotMeta) -> Vec<TestEffect> {
                h.message(0, 1, Body::Snapshot { meta }).1
            }

            #[test]
            fn snapshot_request_should_fetch_the_snapshot_from_the_leader_once() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);

                // WHEN
                let first = offer(&mut h, meta(6));
                let again = offer(&mut h, meta(6));

                // THEN
                assert_eq!(fetches(&first), vec![(1, 0, Target::Snapshot(meta(6)), 0)]);
                assert_eq!(
                    reply_bodies(&first),
                    vec![ReplyBody::Received { offset: 0 }]
                );
                assert_eq!(again.len(), 1);
                assert_eq!(
                    reply_bodies(&again),
                    vec![ReplyBody::Received { offset: 0 }]
                );
            }

            #[test]
            fn snapshot_request_of_a_node_needing_a_snapshot_should_fetch_it_despite_its_log() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.step(Input::NeedsSnapshot);
                let meta = SnapshotMeta {
                    id: 9,
                    last: id(1, 1),
                    size: 4,
                };

                // WHEN
                let effects = offer(&mut h, meta.clone());

                // THEN
                assert_eq!(fetches(&effects), vec![(1, 0, Target::Snapshot(meta), 0)]);
            }

            #[test]
            fn snapshot_request_after_the_fetch_ended_should_resume_it_from_the_stored_offset() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = fetches(&offer(&mut h, meta(6)))[0].0;
                let (id, _) = h.fetched(fetch, chunk(0, 4));
                h.step(Input::ChunkStored {
                    id,
                    target: Target::Snapshot(meta(6)),
                    ok: true,
                });
                h.step(Input::FetchEnded { fetch });

                // WHEN
                let effects = offer(&mut h, meta(6));

                // THEN
                assert_eq!(
                    fetches(&effects),
                    vec![(2, 0, Target::Snapshot(meta(6)), 4)]
                );
                assert_eq!(
                    reply_bodies(&effects),
                    vec![ReplyBody::Received { offset: 4 }]
                );
            }

            #[test]
            fn snapshot_request_while_installing_should_answer_installing() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.raft.installs.installing = true;

                // WHEN
                let effects = offer(&mut h, meta(6));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Installing]);
                assert!(fetches(&effects).is_empty());
            }

            #[test]
            fn snapshot_request_of_a_stale_term_should_answer_stale_term() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 2, 1);

                // WHEN
                let effects = offer(&mut h, meta(6));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::StaleTerm]);
                assert!(fetches(&effects).is_empty());
            }

            #[test]
            fn snapshot_request_below_the_pruned_log_should_answer_appended_at_its_first() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 12);
                h.raft.log.prune(id(11, 1));

                // WHEN
                let effects = offer(&mut h, meta(6));

                // THEN
                assert_eq!(
                    reply_bodies(&effects),
                    vec![ReplyBody::Appended { matched: 11 }]
                );
            }

            #[test]
            fn snapshot_request_already_held_should_answer_appended() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 10);

                // WHEN
                let effects = offer(&mut h, meta(6));

                // THEN
                assert_eq!(
                    reply_bodies(&effects),
                    vec![ReplyBody::Appended { matched: 10 }]
                );
            }

            #[test]
            fn snapshot_request_of_a_new_transfer_should_cancel_and_remove_the_replaced_one() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                offer(&mut h, meta(6));
                let replacing = SnapshotMeta { id: 10, ..meta(6) };

                // WHEN
                let effects = offer(&mut h, replacing.clone());

                // THEN
                assert!(effects.contains(&Effect::CancelFetch { fetch: 1 }));
                assert!(effects.contains(&Effect::RemoveStaged { id: 9 }));
                assert_eq!(
                    fetches(&effects),
                    vec![(2, 0, Target::Snapshot(replacing), 0)]
                );
            }

            #[test]
            fn snapshot_request_of_a_new_transfer_while_a_chunk_is_stored_should_keep_its_file() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = fetches(&offer(&mut h, meta(6)))[0].0;
                let (old, _) = h.fetched(fetch, chunk(0, 4));

                // WHEN
                let effects = offer(&mut h, SnapshotMeta { id: 10, ..meta(6) });
                let failed = h.step(Input::ChunkStored {
                    id: old,
                    target: Target::Snapshot(meta(6)),
                    ok: true,
                });

                // THEN
                assert!(effects.contains(&Effect::CancelFetch { fetch }));
                assert!(!effects.contains(&Effect::RemoveStaged { id: 9 }));
                assert_eq!(replies(&failed), vec![(old, ReplyBody::Failed)]);
                assert!(failed.contains(&Effect::RemoveStaged { id: 9 }));
            }
        }

        mod resource_request {
            use super::*;

            fn meta() -> ResourceMeta<u64> {
                ResourceMeta {
                    id: 4,
                    resource: 7,
                    stamp: 3,
                    admitted: 4,
                    size: 2,
                }
            }

            fn offer(h: &mut Harness, meta: ResourceMeta<u64>) -> Vec<TestEffect> {
                h.message(0, 1, Body::Resource { meta }).1
            }

            fn faulted() -> Harness {
                let mut h = Harness::follower(1, 3, 1, 1);
                h.step(Input::Faulted { fault: fault(7, 5) });
                h
            }

            fn stored(h: &mut Harness, len: usize) -> u64 {
                let fetch = fetches(&offer(h, meta()))[0].0;
                let (id, _) = h.fetched(fetch, chunk(0, len));
                h.step(Input::ChunkStored {
                    id,
                    target: Target::Resource(meta()),
                    ok: true,
                });
                fetch
            }

            #[test]
            fn resource_request_from_a_stale_term_should_be_rejected() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 2, 1);
                h.step(Input::Faulted { fault: fault(7, 5) });

                // WHEN
                let effects = offer(&mut h, meta());

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::StaleTerm]);
                assert_eq!(h.raft.status().faults, vec![fault(7, 5)]);
            }

            #[test]
            fn resource_request_while_installing_a_snapshot_should_answer_installing() {
                // GIVEN
                let mut h = faulted();
                let snapshot = SnapshotMeta {
                    id: 9,
                    last: id(10, 1),
                    size: 1,
                };
                let offered = h
                    .message(
                        0,
                        1,
                        Body::Snapshot {
                            meta: snapshot.clone(),
                        },
                    )
                    .1;
                let (id, _) = h.fetched(fetches(&offered)[0].0, chunk(0, 1));
                h.step(Input::ChunkStored {
                    id,
                    target: Target::Snapshot(snapshot),
                    ok: true,
                });

                // WHEN
                let effects = offer(&mut h, meta());

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Installing]);
            }

            #[test]
            fn resource_request_of_a_faulted_resource_should_fetch_it_once() {
                // GIVEN
                let mut h = faulted();

                // WHEN
                let first = offer(&mut h, meta());
                let again = offer(&mut h, meta());

                // THEN
                assert_eq!(fetches(&first), vec![(1, 0, Target::Resource(meta()), 0)]);
                assert_eq!(
                    reply_bodies(&first),
                    vec![ReplyBody::Received { offset: 0 }]
                );
                assert_eq!(again.len(), 1);
            }

            #[test]
            fn resource_request_of_a_new_transfer_should_cancel_and_remove_the_replaced_one() {
                // GIVEN
                let mut h = faulted();
                offer(&mut h, meta());
                let replacing = ResourceMeta { id: 5, ..meta() };

                // WHEN
                let effects = offer(&mut h, replacing.clone());

                // THEN
                assert!(effects.contains(&Effect::CancelFetch { fetch: 1 }));
                assert!(effects.contains(&Effect::RemoveStaged { id: 4 }));
                assert_eq!(
                    fetches(&effects),
                    vec![(2, 0, Target::Resource(replacing), 0)]
                );
            }

            #[test]
            fn resource_request_no_longer_faulted_should_cancel_and_remove_the_transfer() {
                // GIVEN
                let mut h = faulted();
                let fetch = stored(&mut h, 1);
                h.raft.faults.clear();

                // WHEN
                let effects = offer(&mut h, meta());

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
                assert!(effects.contains(&Effect::CancelFetch { fetch }));
                assert!(effects.contains(&Effect::RemoveStaged { id: 4 }));
            }

            #[test]
            fn resource_request_of_a_copy_from_before_the_fault_should_refuse_and_remove_it() {
                // GIVEN
                let mut h = faulted();
                stored(&mut h, 1);
                h.step(Input::Faulted { fault: fault(7, 6) });

                // WHEN
                let effects = offer(&mut h, meta());

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
                assert!(effects.contains(&Effect::RemoveStaged { id: 4 }));
            }

            #[test]
            fn resource_request_install_failed_should_keep_the_fault() {
                // GIVEN
                let mut h = faulted();
                stored(&mut h, 2);

                // WHEN
                h.step(Input::ResourceInstalled {
                    resource: 7,
                    ok: false,
                });

                // THEN
                assert_eq!(h.raft.status().faults, vec![fault(7, 5)]);
            }

            #[test]
            fn resource_request_while_the_resource_installs_should_answer_installing() {
                // GIVEN
                let mut h = faulted();
                stored(&mut h, 2);

                // WHEN
                let installing = offer(&mut h, meta());
                h.step(Input::ResourceInstalled {
                    resource: 7,
                    ok: true,
                });
                let installed = offer(&mut h, meta());

                // THEN
                assert_eq!(installing.len(), 1);
                assert_eq!(reply_bodies(&installing), vec![ReplyBody::Installing]);
                assert_eq!(reply_bodies(&installed), vec![ReplyBody::Refused]);
            }

            #[test]
            fn resource_request_after_a_failed_install_should_restart_the_transfer() {
                // GIVEN
                let mut h = faulted();
                stored(&mut h, 2);
                h.step(Input::ResourceInstalled {
                    resource: 7,
                    ok: false,
                });

                // WHEN
                let effects = offer(&mut h, meta());

                // THEN
                assert_eq!(fetches(&effects), vec![(2, 0, Target::Resource(meta()), 0)]);
            }

            #[test]
            fn resource_request_should_be_refused_when_not_faulted() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);

                // WHEN
                let effects = offer(&mut h, meta());

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
                assert!(fetches(&effects).is_empty());
            }

            #[test]
            fn resource_request_faults_should_be_reported_in_every_reply() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.step(Input::Faulted { fault: fault(7, 5) });

                // WHEN
                let (id, effects) = h.message(0, 1, append(id(1, 1), vec![], 0));

                // THEN
                let mut expected = reply(1, 1, ReplyBody::Appended { matched: 1 });
                expected.faults = vec![fault(7, 5)];
                assert_eq!(
                    effects,
                    vec![Effect::Reply {
                        id,
                        reply: expected
                    }]
                );
            }
        }

        mod fetched {
            use super::*;

            fn meta(size: u64) -> SnapshotMeta {
                SnapshotMeta {
                    id: 9,
                    last: id(10, 1),
                    size,
                }
            }

            fn resource() -> ResourceMeta<u64> {
                ResourceMeta {
                    id: 4,
                    resource: 7,
                    stamp: 3,
                    admitted: 4,
                    size: 2,
                }
            }

            fn fetching(h: &mut Harness, body: Body<u64, u64>) -> u64 {
                fetches(&h.message(0, 1, body).1)[0].0
            }

            fn snapshot(h: &mut Harness, size: u64) -> u64 {
                fetching(h, Body::Snapshot { meta: meta(size) })
            }

            fn faulted() -> (Harness, u64) {
                let mut h = Harness::follower(1, 3, 1, 1);
                h.step(Input::Faulted { fault: fault(7, 5) });
                let fetch = fetching(&mut h, Body::Resource { meta: resource() });
                (h, fetch)
            }

            #[test]
            fn fetched_chunks_should_be_stored_in_order_and_installed() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = snapshot(&mut h, 6);

                // WHEN
                let (first, stored) = h.fetched(fetch, chunk(0, 4));
                let received = h.step(Input::ChunkStored {
                    id: first,
                    target: Target::Snapshot(meta(6)),
                    ok: true,
                });
                let (last, _) = h.fetched(fetch, chunk(4, 2));
                let installing = h.step(Input::ChunkStored {
                    id: last,
                    target: Target::Snapshot(meta(6)),
                    ok: true,
                });
                let installed = h.step(Input::Installed {
                    last: Some(id(10, 1)),
                });

                // THEN
                assert_eq!(
                    stored,
                    vec![Effect::StoreChunk {
                        id: first,
                        target: Target::Snapshot(meta(6)),
                        chunk: chunk(0, 4),
                    }]
                );
                assert_eq!(
                    reply_bodies(&received),
                    vec![ReplyBody::Received { offset: 4 }]
                );
                assert!(installing.contains(&Effect::Install { meta: meta(6) }));
                assert_eq!(reply_bodies(&installing), vec![ReplyBody::Installing]);
                assert_eq!(commits(&installed), Vec::<u64>::new());
                let status = h.raft.status();
                assert_eq!(
                    (status.first, status.last, status.commit),
                    (id(10, 1), id(10, 1), 10)
                );
                assert!(!status.installing);
            }

            #[test]
            fn fetched_chunk_out_of_order_should_answer_the_stored_offset() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = snapshot(&mut h, 6);
                let (first, _) = h.fetched(fetch, chunk(0, 4));
                h.step(Input::ChunkStored {
                    id: first,
                    target: Target::Snapshot(meta(6)),
                    ok: true,
                });

                // WHEN
                let (skipped_id, skipped) = h.fetched(fetch, chunk(5, 1));

                // THEN
                assert_eq!(
                    skipped,
                    vec![Effect::Reply {
                        id: skipped_id,
                        reply: reply(1, 1, ReplyBody::Received { offset: 4 }),
                    }]
                );
            }

            #[test]
            fn fetched_chunk_while_one_is_stored_should_answer_the_offset() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = snapshot(&mut h, 6);
                h.fetched(fetch, chunk(0, 4));

                // WHEN
                let (_, effects) = h.fetched(fetch, chunk(0, 4));

                // THEN
                assert_eq!(
                    reply_bodies(&effects),
                    vec![ReplyBody::Received { offset: 0 }]
                );
            }

            #[test]
            fn fetched_chunk_of_an_unknown_fetch_should_fail() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = snapshot(&mut h, 6);

                // WHEN
                let (_, effects) = h.fetched(fetch + 1, chunk(0, 4));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Failed]);
            }

            #[test]
            fn fetched_chunk_failed_to_store_should_restart_the_transfer() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = snapshot(&mut h, 6);
                let (first, _) = h.fetched(fetch, chunk(0, 4));

                // WHEN
                let failed = h.step(Input::ChunkStored {
                    id: first,
                    target: Target::Snapshot(meta(6)),
                    ok: false,
                });
                h.step(Input::FetchEnded { fetch });
                let restarted = h.message(0, 1, Body::Snapshot { meta: meta(6) }).1;

                // THEN
                assert_eq!(reply_bodies(&failed), vec![ReplyBody::Failed]);
                assert!(failed.contains(&Effect::RemoveStaged { id: 9 }));
                assert_eq!(
                    fetches(&restarted),
                    vec![(2, 0, Target::Snapshot(meta(6)), 0)]
                );
            }

            #[test]
            fn fetched_chunk_past_the_size_should_fail() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = snapshot(&mut h, 2);

                // WHEN
                let (_, effects) = h.fetched(fetch, chunk(0, 4));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Failed]);
                assert!(effects.contains(&Effect::RemoveStaged { id: 9 }));
                assert!(h.raft.installs.snapshot.is_none());
            }

            #[test]
            fn fetched_chunk_after_the_leader_changed_should_answer_stale_term() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = snapshot(&mut h, 6);
                h.message(2, 2, append(id(1, 1), vec![], 0));

                // WHEN
                let (_, effects) = h.fetched(fetch, chunk(0, 4));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::StaleTerm]);
            }

            #[test]
            fn fetched_chunk_of_a_pre_candidate_should_answer_stale_term() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = snapshot(&mut h, 6);
                h.tick_at_deadline();

                // WHEN
                let (_, effects) = h.fetched(fetch, chunk(0, 4));

                // THEN
                assert_eq!(h.raft.status().role, Role::PreCandidate);
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::StaleTerm]);
            }

            #[test]
            fn fetched_while_installing_should_answer_installing() {
                // GIVEN
                let (mut h, fetch) = faulted();
                h.raft.installs.installing = true;

                // WHEN
                let (_, effects) = h.fetched(fetch, chunk(0, 2));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Installing]);
            }

            #[test]
            fn fetched_installed_should_cancel_and_remove_the_resource_transfers() {
                // GIVEN
                let (mut h, resource_fetch) = faulted();
                let fetch = snapshot(&mut h, 2);
                let (whole, _) = h.fetched(fetch, chunk(0, 2));
                h.step(Input::ChunkStored {
                    id: whole,
                    target: Target::Snapshot(meta(2)),
                    ok: true,
                });

                // WHEN
                let effects = h.step(Input::Installed {
                    last: Some(id(10, 1)),
                });

                // THEN
                assert!(effects.contains(&Effect::CancelFetch {
                    fetch: resource_fetch
                }));
                assert!(effects.contains(&Effect::RemoveStaged { id: 4 }));
                assert!(h.raft.installs.resources.is_empty());
            }

            #[test]
            fn fetched_install_failed_should_keep_the_own_log() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let fetch = snapshot(&mut h, 1);
                let (first, _) = h.fetched(fetch, chunk(0, 1));
                h.step(Input::ChunkStored {
                    id: first,
                    target: Target::Snapshot(meta(1)),
                    ok: true,
                });

                // WHEN
                h.step(Input::Installed { last: None });

                // THEN
                let status = h.raft.status();
                assert!(!status.installing);
                assert_eq!(status.last, id(1, 1));
            }

            #[test]
            fn fetched_install_failed_should_be_counted_until_an_install_succeeds() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let install = |h: &mut Harness, last| {
                    let fetch = snapshot(h, 1);
                    let (first, _) = h.fetched(fetch, chunk(0, 1));
                    h.step(Input::ChunkStored {
                        id: first,
                        target: Target::Snapshot(meta(1)),
                        ok: true,
                    });
                    h.step(Input::Installed { last });
                    h.raft.status().install_failures
                };

                // WHEN
                let failed = [install(&mut h, None), install(&mut h, None)];
                let succeeded = install(&mut h, Some(id(1, 1)));

                // THEN
                assert_eq!(failed, [1, 2]);
                assert_eq!(succeeded, 0);
            }

            #[test]
            fn fetched_resource_should_be_stored_and_installed() {
                // GIVEN
                let (mut h, fetch) = faulted();

                // WHEN
                let (id, effects) = h.fetched(fetch, chunk(0, 2));
                let stored = h.step(Input::ChunkStored {
                    id,
                    target: Target::Resource(resource()),
                    ok: true,
                });
                let faults = h.raft.status().faults;
                h.step(Input::ResourceInstalled {
                    resource: 7,
                    ok: true,
                });

                // THEN
                assert_eq!(
                    effects,
                    vec![Effect::StoreChunk {
                        id,
                        target: Target::Resource(resource()),
                        chunk: chunk(0, 2),
                    }]
                );
                assert!(stored.contains(&Effect::InstallResource { meta: resource() }));
                assert_eq!(
                    reply_bodies(&stored),
                    vec![ReplyBody::Received { offset: 2 }]
                );
                assert_eq!(faults, vec![fault(7, 5)]);
                assert!(h.raft.status().faults.is_empty());
            }

            #[test]
            fn fetched_resource_past_the_size_should_fail() {
                // GIVEN
                let (mut h, fetch) = faulted();

                // WHEN
                let (_, effects) = h.fetched(fetch, chunk(0, 3));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Failed]);
                assert!(effects.contains(&Effect::RemoveStaged { id: 4 }));
                assert!(h.raft.installs.resources.is_empty());
            }

            #[test]
            fn fetched_resource_with_a_failed_store_should_discard_it_and_restart_from_zero() {
                // GIVEN
                let (mut h, fetch) = faulted();
                let (id, _) = h.fetched(fetch, chunk(0, 1));
                let meta = resource();

                // WHEN
                let failed = h.step(Input::ChunkStored {
                    id,
                    target: Target::Resource(meta.clone()),
                    ok: false,
                });
                let (_, offered) = h.message(
                    0,
                    h.raft.status().term,
                    Body::Resource { meta: meta.clone() },
                );

                // THEN
                assert_eq!(reply_bodies(&failed), vec![ReplyBody::Failed]);
                assert!(failed.contains(&Effect::RemoveStaged { id: meta.id }));
                assert!(
                    offered
                        .iter()
                        .any(|effect| matches!(effect, Effect::Fetch { offset: 0, .. }))
                );
            }

            #[test]
            fn fetched_duplicate_store_completion_should_keep_the_resource_transfer() {
                // GIVEN
                let (mut h, fetch) = faulted();
                let (first, _) = h.fetched(fetch, chunk(0, 1));
                let meta = resource();
                let stored = || Input::ChunkStored {
                    id: first,
                    target: Target::Resource(meta.clone()),
                    ok: true,
                };
                assert_eq!(
                    reply_bodies(&h.step(stored())),
                    vec![ReplyBody::Received { offset: 1 }],
                );

                // WHEN
                let duplicate = h.step(stored());
                let (last, _) = h.fetched(fetch, chunk(1, 1));
                let complete = h.step(Input::ChunkStored {
                    id: last,
                    target: Target::Resource(meta.clone()),
                    ok: true,
                });

                // THEN
                assert_eq!(reply_bodies(&duplicate), vec![ReplyBody::Failed]);
                assert!(!duplicate.contains(&Effect::RemoveStaged { id: meta.id }));
                assert!(complete.contains(&Effect::InstallResource { meta }));
            }

            #[test]
            fn fetched_resource_no_longer_faulted_should_refuse_and_remove_it() {
                // GIVEN
                let (mut h, fetch) = faulted();
                h.raft.faults.clear();

                // WHEN
                let (_, effects) = h.fetched(fetch, chunk(0, 2));

                // THEN
                assert_eq!(reply_bodies(&effects), vec![ReplyBody::Refused]);
                assert!(effects.contains(&Effect::CancelFetch { fetch }));
                assert!(effects.contains(&Effect::RemoveStaged { id: 4 }));
            }
        }

        mod fetch_ended {
            use super::*;

            #[test]
            fn fetch_ended_of_a_replaced_fetch_should_keep_the_current_one() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let meta = SnapshotMeta {
                    id: 9,
                    last: id(10, 1),
                    size: 6,
                };
                let body = || Body::Snapshot { meta: meta.clone() };
                h.message(0, 1, body());
                h.step(Input::FetchEnded { fetch: 1 });
                let resumed = h.message(0, 1, body()).1;

                // WHEN
                h.step(Input::FetchEnded { fetch: 1 });
                let offered = h.message(0, 1, body()).1;

                // THEN
                assert_eq!(fetches(&resumed)[0].0, 2);
                assert!(fetches(&offered).is_empty());
            }
        }

        mod receives {
            use super::*;

            #[test]
            fn receives_should_recognize_an_active_resource_snapshot() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let meta = ResourceMeta {
                    id: 8,
                    resource: 2,
                    stamp: 5,
                    admitted: 6,
                    size: 12,
                };
                h.raft
                    .installs
                    .resources
                    .insert(2, PartialReceive::new(meta, 0, 1, h.now));

                // WHEN
                let active = h.raft.receives(8);
                let unknown = h.raft.receives(9);

                // THEN
                assert!(active);
                assert!(!unknown);
            }
        }

        mod chunk_stored {
            use super::*;

            #[test]
            fn chunk_stored_of_a_replaced_transfer_should_fail_and_keep_the_new_one() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let snapshot = |transfer| SnapshotMeta {
                    id: transfer,
                    last: id(10, 1),
                    size: 4,
                };
                let offer = |h: &mut Harness, transfer| {
                    let offered = h.message(
                        0,
                        1,
                        Body::Snapshot {
                            meta: snapshot(transfer),
                        },
                    );
                    fetches(&offered.1)[0].0
                };
                let old_fetch = offer(&mut h, 8);
                let (old, _) = h.fetched(old_fetch, chunk(0, 2));
                let new_fetch = offer(&mut h, 9);
                let (new, storing) = h.fetched(new_fetch, chunk(0, 2));

                // WHEN
                let failed = h.step(Input::ChunkStored {
                    id: old,
                    target: Target::Snapshot(snapshot(8)),
                    ok: true,
                });
                let stored = h.step(Input::ChunkStored {
                    id: new,
                    target: Target::Snapshot(snapshot(9)),
                    ok: true,
                });

                // THEN
                assert!(matches!(storing[..], [Effect::StoreChunk { .. }]));
                assert_eq!(replies(&failed), vec![(old, ReplyBody::Failed)]);
                assert!(failed.contains(&Effect::RemoveStaged { id: 8 }));
                assert!(!stored.contains(&Effect::RemoveStaged { id: 9 }));
                assert_eq!(
                    replies(&stored),
                    vec![(new, ReplyBody::Received { offset: 2 })]
                );
            }
        }

        mod hand_over {
            use super::*;

            #[test]
            fn hand_over_should_tell_the_most_caught_up_peer_to_take_over_and_refuse_proposals_until_the_term_timeout()
             {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.step(Input::Propose { id: 1, data: 5 });
                let last = h.raft.log.last.index;
                h.stream(1, ReplyBody::Appended { matched: last - 1 });
                h.stream(2, ReplyBody::Appended { matched: last });
                let term = h.config().term_timeout;

                // WHEN
                let handed = h.step(Input::HandOver);
                let handing = h.step(Input::Propose { id: 2, data: 6 });
                heartbeats(&mut h, term);
                let after = h.step(Input::Propose { id: 3, data: 7 });

                // THEN
                assert_eq!(take_overs(&handed), [2]);
                assert_eq!(refused(&handing), [ClusterError::HandingOver { to: 2 }]);
                assert!(proposed(&after));
            }

            #[test]
            fn hand_over_on_a_follower_should_do_nothing() {
                let mut h = Harness::follower(1, 3, 1, 1);
                assert!(h.step(Input::HandOver).is_empty());
            }
        }

        mod propose {
            use super::*;

            #[test]
            fn propose_on_a_follower_should_be_refused_with_the_leader() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);

                // WHEN
                let effects = h.step(Input::Propose { id: 1, data: 5 });

                // THEN
                assert_eq!(
                    effects,
                    vec![Effect::Refused {
                        id: 1,
                        error: ClusterError::NotLeader { leader: Some(0) }
                    }]
                );
            }

            #[test]
            fn propose_of_an_entry_larger_than_an_append_should_be_refused() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.raft.config.max_append_size = 24;
                let last = h.raft.log.last;

                // WHEN
                let effects = h.step(Input::Propose { id: 1, data: 5 });

                // THEN
                assert_eq!(
                    effects,
                    vec![Effect::Refused {
                        id: 1,
                        error: ClusterError::TooLarge
                    }]
                );
                assert_eq!(h.raft.log.last, last);
            }

            #[test]
            fn propose_of_an_entry_as_large_as_an_append_should_be_accepted() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.raft.config.max_append_size = Entry::<u64, u64> {
                    index: 2,
                    term: 1,
                    payload: Payload::Data(5),
                    abandons: vec![],
                }
                .serialized_size();

                // WHEN
                let effects = h.step(Input::Propose { id: 1, data: 5 });

                // THEN
                assert!(effects.contains(&Effect::Proposed { id: 1, index: 2 }));
            }

            #[test]
            fn propose_past_the_pending_bytes_should_be_busy_until_applied() {
                // GIVEN
                let mut h = Harness::replicating(3);
                let pending = h.raft.log.bytes(h.raft.applied, h.raft.log.last.index);
                let size = Entry::<u64, u64> {
                    index: 2,
                    term: 1,
                    payload: Payload::Data(5),
                    abandons: vec![],
                }
                .serialized_size();
                h.raft.config.max_pending_bytes = pending + size * 2;
                let first = h.step(Input::Propose { id: 1, data: 5 });
                let second = h.step(Input::Propose { id: 2, data: 5 });

                // WHEN
                let busy = h.step(Input::Propose { id: 3, data: 5 });
                h.step(Input::Applied { index: 2 });
                let accepted = h.step(Input::Propose { id: 4, data: 5 });

                // THEN
                assert!(first.contains(&Effect::Proposed { id: 1, index: 2 }));
                assert!(second.contains(&Effect::Proposed { id: 2, index: 3 }));
                assert_eq!(
                    busy,
                    vec![Effect::Refused {
                        id: 3,
                        error: ClusterError::Busy
                    }]
                );
                assert!(accepted.contains(&Effect::Proposed { id: 4, index: 4 }));
            }

            #[test]
            fn propose_without_a_majority_heard_should_be_refused() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.advance(h.config().term_timeout);

                // WHEN
                let effects = h.step(Input::Propose { id: 1, data: 5 });

                // THEN
                assert_eq!(
                    effects,
                    vec![Effect::Refused {
                        id: 1,
                        error: ClusterError::NoMajority
                    }]
                );
                assert_eq!(h.raft.status().role, Role::Leader);
            }

            #[test]
            fn propose_with_a_majority_heard_when_its_requests_in_flight_were_sent_should_be_accepted()
             {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.step(Input::Propose { id: 1, data: 5 });
                h.step(Input::Replied {
                    peer: 2,
                    result: Err(StreamError::Unreachable("down".to_string())),
                });
                h.advance(h.config().term_timeout);

                // WHEN
                let effects = h.step(Input::Propose { id: 2, data: 6 });

                // THEN
                assert!(effects.contains(&Effect::Proposed { id: 2, index: 3 }));
            }

            #[test]
            fn propose_after_a_request_in_flight_timed_out_without_a_majority_heard_should_be_refused()
             {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.step(Input::Propose { id: 1, data: 5 });
                h.step(Input::Replied {
                    peer: 2,
                    result: Err(StreamError::Unreachable("down".to_string())),
                });
                h.advance(h.config().term_timeout);
                h.step(Input::Replied {
                    peer: 1,
                    result: Err(StreamError::Timeout),
                });

                // WHEN
                let effects = h.step(Input::Propose { id: 2, data: 6 });

                // THEN
                assert_eq!(
                    effects,
                    vec![Effect::Refused {
                        id: 2,
                        error: ClusterError::NoMajority
                    }]
                );
            }

            #[test]
            fn propose_should_append_and_send_to_idle_followers_only() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.step(Input::Propose { id: 1, data: 5 });

                // WHEN
                let effects = h.step(Input::Propose { id: 2, data: 6 });
                h.stream(1, ReplyBody::Appended { matched: 2 });
                let batched = h.step(Input::Tick);

                // THEN
                assert!(effects.contains(&Effect::Proposed { id: 2, index: 3 }));
                assert!(sends(&effects).is_empty());
                assert!(sends(&batched).is_empty());
                assert_eq!(h.raft.peers[1].matched, 2);
            }

            #[test]
            fn propose_should_commit_on_a_durable_majority_with_the_leader() {
                // GIVEN
                let mut h = Harness::replicating(3);
                let proposed = h.step(Input::Propose { id: 1, data: 5 });

                // WHEN
                let follower = h.stream(1, ReplyBody::Appended { matched: 2 });
                let leader = h.persist(&proposed);

                // THEN
                assert!(commits(&follower).is_empty());
                assert_eq!(commits(&leader), vec![2]);
            }

            #[test]
            fn propose_should_notify_the_commit_to_idle_followers() {
                // GIVEN
                let mut h = Harness::replicating(3);
                let proposed = h.step(Input::Propose { id: 1, data: 5 });
                h.persist(&proposed);

                // WHEN
                let committed = h.stream(2, ReplyBody::Appended { matched: 2 });
                let lagging = h.stream(1, ReplyBody::Appended { matched: 2 });

                // THEN
                assert_eq!(commits(&committed), vec![2]);
                assert_eq!(sends(&committed), vec![(2, heartbeat(1, id(2, 1), 2))]);
                assert!(commits(&lagging).is_empty());
                assert_eq!(sends(&lagging), vec![(1, heartbeat(1, id(2, 1), 2))]);
            }
        }

        mod replied {
            use super::*;

            #[test]
            fn replied_matching_the_abandon_on_a_majority_should_abandon_the_faults() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.raft.peers[1].resync.faults = vec![fault(1, 2)];
                h.raft.peers[2].resync.faults = vec![fault(1, 2)];
                let faulted = h.step(Input::Faulted { fault: fault(1, 2) });
                h.persist(&faulted);

                // WHEN
                let effects = h.report(1, 1, vec![fault(1, 2)]);

                // THEN
                assert!(effects.contains(&Effect::AbandonFaults {
                    index: 2,
                    resources: vec![1],
                    snapshot: false
                }));
                assert_eq!(h.raft.status().faults, vec![]);
            }

            #[test]
            fn replied_without_a_request_in_flight_should_be_ignored() {
                // GIVEN
                let mut h = Harness::replicating(2);
                let before = h.raft.status();

                // WHEN
                let effects = h.stream(1, ReplyBody::Appended { matched: 5 });

                // THEN
                assert!(effects.is_empty());
                assert_eq!(h.raft.status(), before);
            }

            #[test]
            fn replied_of_another_cluster_should_retry_after_the_term_timeout() {
                // GIVEN
                let (mut h, _) = Harness::leader(2);

                // WHEN
                let effects = h.step(Input::Replied {
                    peer: 1,
                    result: Ok(Reply {
                        hash: HASH + 1,
                        ..reply(1, 1, ReplyBody::Appended { matched: 1 })
                    }),
                });

                // THEN
                assert!(sends(&effects).is_empty());
                assert_eq!(
                    h.raft.peers[1].retry_at,
                    Some(h.now + h.config().term_timeout)
                );
                assert_eq!(h.raft.peers[1].matched, 0);
            }

            #[test]
            fn replied_failed_resource_should_restart_it_after_a_heartbeat() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.peers[1].resync.faults = vec![fault(7, 2)];
                h.raft.peers[1].resync.current = Some(ResourceTransfer {
                    fault: fault(7, 2),
                    offered: None,
                });
                h.raft.peers[1].in_flight = Some(InFlight {
                    term: 1,
                    rpc: Rpc::Resource {
                        resource: 7,
                        size: 9,
                    },
                });

                // WHEN
                let effects = h.step(Input::Replied {
                    peer: 1,
                    result: Ok(Reply {
                        faults: vec![fault(7, 2)],
                        ..reply(1, 1, ReplyBody::Failed)
                    }),
                });

                // THEN
                assert!(sends(&effects).is_empty());
                assert_eq!(
                    h.raft.peers[1].resync.current.as_ref().map(|r| r.offered),
                    Some(None)
                );
                assert_eq!(
                    h.raft.peers[1].retry_at,
                    Some(h.now + h.config().heartbeat_interval)
                );
            }

            #[test]
            fn replied_refused_resource_should_drop_the_transfer() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.peers[1].resync.current = Some(ResourceTransfer {
                    fault: fault(7, 2),
                    offered: None,
                });
                h.raft.peers[1].in_flight = Some(InFlight {
                    term: 1,
                    rpc: Rpc::Resource {
                        resource: 7,
                        size: 9,
                    },
                });

                // WHEN
                h.step(Input::Replied {
                    peer: 1,
                    result: Ok(reply(1, 1, ReplyBody::Refused)),
                });

                // THEN
                assert!(h.raft.peers[1].resync.current.is_none());
                assert!(h.raft.peers[1].resync.done.is_empty());
            }

            #[test]
            fn replied_installing_resource_should_mark_it_done() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.peers[1].resync.faults = vec![fault(7, 2)];
                h.raft.peers[1].resync.current = Some(ResourceTransfer {
                    fault: fault(7, 2),
                    offered: None,
                });
                h.raft.peers[1].in_flight = Some(InFlight {
                    term: 1,
                    rpc: Rpc::Resource {
                        resource: 7,
                        size: 9,
                    },
                });

                // WHEN
                h.step(Input::Replied {
                    peer: 1,
                    result: Ok(Reply {
                        faults: vec![fault(7, 2)],
                        ..reply(1, 1, ReplyBody::Installing)
                    }),
                });

                // THEN
                assert!(h.raft.peers[1].resync.current.is_none());
                assert_eq!(h.raft.peers[1].resync.done.len(), 1);
                assert_eq!(h.raft.status().peers[1].mode, PeerMode::Replicate);
            }

            #[test]
            fn replied_needing_a_snapshot_again_after_a_transfer_should_back_off() {
                // GIVEN
                let mut h = Harness::replicating(2);
                let min = h.config().backoff_min;
                let again = |h: &mut Harness| {
                    h.raft.peers[1].mode = StreamMode::Log;
                    h.raft.peers[1].transferred = true;
                    h.raft.peers[1].retry_at = None;
                    h.raft.peers[1].in_flight = Some(InFlight {
                        term: 1,
                        rpc: Rpc::Append {
                            commit: 1,
                            to: None,
                        },
                    });
                    h.step(Input::Replied {
                        peer: 1,
                        result: Ok(Reply {
                            needs_snapshot: true,
                            ..reply(1, 1, ReplyBody::Appended { matched: 1 })
                        }),
                    });
                    h.raft.peers[1].retry_at
                };

                // WHEN
                let first = again(&mut h);
                let second = again(&mut h);

                // THEN
                assert_eq!(first, Some(h.now + min));
                assert_eq!(second, Some(h.now + min * 2));
            }

            #[test]
            fn replied_replicating_after_a_transfer_should_reset_the_backoff() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.peers[1].transferred = true;
                h.raft.peers[1].snapshot_backoff.next(&h.raft.config);
                h.raft.peers[1].in_flight = Some(InFlight {
                    term: 1,
                    rpc: Rpc::Append {
                        commit: 1,
                        to: None,
                    },
                });

                // WHEN
                h.stream(1, ReplyBody::Appended { matched: 1 });

                // THEN
                assert!(!h.raft.peers[1].transferred);
                assert!(h.raft.peers[1].snapshot_backoff.delay.is_zero());
            }

            #[test]
            fn replied_needing_a_snapshot_should_send_one() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });

                // WHEN
                let effects = h.step(Input::Replied {
                    peer: 1,
                    result: Ok(Reply {
                        needs_snapshot: true,
                        ..reply(1, 1, ReplyBody::Appended { matched: 2 })
                    }),
                });

                // THEN
                assert!(effects.contains(&Effect::StageSnapshot { upto: 0 }));
                assert_eq!(h.raft.peers[1].mode, StreamMode::Snapshot { offset: 0 });
            }

            #[test]
            fn replied_with_an_unexpected_answer_should_keep_the_stream() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });
                let (next, matched) = (h.raft.peers[1].next, h.raft.peers[1].matched);

                // WHEN
                h.stream(1, ReplyBody::Refused);

                // THEN
                assert_eq!(h.raft.status().peers[1].mode, PeerMode::Replicate);
                assert_eq!(
                    (h.raft.peers[1].next, h.raft.peers[1].matched),
                    (next, matched)
                );
            }

            #[test]
            fn replied_conflict_should_backtrack_by_the_hint() {
                // GIVEN
                let mut h = restarted(0, 2, 1, 5);
                let mut effects = h.tick_at_deadline();
                effects.extend(h.answer(1, ControlKind::PreVote, 2, ReplyBody::Granted));
                let effects = h.persist(&effects);
                let effects = [
                    effects.clone(),
                    h.answer(1, ControlKind::Vote, 2, ReplyBody::Granted),
                ]
                .concat();
                h.persist(&effects);

                // WHEN
                let behind = h.stream(1, ReplyBody::Conflict { term: 0, index: 3 });
                let other_term = h.stream(1, ReplyBody::Conflict { term: 9, index: 2 });
                let known_term = h.stream(1, ReplyBody::Conflict { term: 1, index: 1 });

                // THEN
                let from = |prev: LogId| Outbound::Append {
                    term: 2,
                    prev,
                    from: prev.index + 1,
                    to: 6,
                    commit: 0,
                    max: MAX_APPEND,
                };
                assert_eq!(sends(&behind), vec![(1, from(id(2, 1)))]);
                assert_eq!(sends(&other_term), vec![(1, from(id(1, 1)))]);
                assert_eq!(sends(&known_term), vec![(1, from(id(0, 0)))]);
            }

            #[test]
            fn replied_of_a_follower_behind_on_applying_should_send_it_the_entries() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Applied { index: 1 });
                h.raft.config.max_pending_bytes = Entry::<u64, u64> {
                    index: 2,
                    term: 1,
                    payload: Payload::<u64>::Data(5),
                    abandons: vec![],
                }
                .serialized_size();
                let proposed = h.step(Input::Propose { id: 1, data: 5 });
                h.persist(&proposed);
                h.stream(1, ReplyBody::Appended { matched: 2 });
                h.step(Input::Applied { index: 2 });
                h.step(Input::Propose { id: 2, data: 5 });

                // WHEN
                let effects = h.stream(1, ReplyBody::Appended { matched: 2 });

                // THEN
                assert_eq!(
                    sends(&effects),
                    vec![(
                        1,
                        Outbound::Append {
                            term: 1,
                            prev: id(2, 1),
                            from: 3,
                            to: 3,
                            commit: 2,
                            max: MAX_APPEND,
                        }
                    )]
                );
            }

            #[test]
            fn replied_appended_of_a_follower_applied_up_to_the_commit_should_get_the_uncommitted_entries()
             {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Applied { index: 1 });
                let size = Entry::<u64, u64> {
                    index: 2,
                    term: 1,
                    payload: Payload::<u64>::Data(5),
                    abandons: vec![],
                }
                .serialized_size();
                h.raft.config.max_pending_bytes = size * 2;
                h.step(Input::Propose { id: 1, data: 5 });
                h.step(Input::Propose { id: 2, data: 5 });
                h.raft.config.max_pending_bytes = size;

                // WHEN
                let effects = h.step(Input::Replied {
                    peer: 1,
                    result: Ok(Reply {
                        applied: 1,
                        ..reply(1, 1, ReplyBody::Appended { matched: 2 })
                    }),
                });

                // THEN
                assert_eq!(
                    sends(&effects),
                    vec![(
                        1,
                        Outbound::Append {
                            term: 1,
                            prev: id(2, 1),
                            from: 3,
                            to: 3,
                            commit: 1,
                            max: MAX_APPEND,
                        }
                    )]
                );
            }

            #[test]
            fn replied_appended_should_replicate_the_rest() {
                // GIVEN
                let (mut h, _) = Harness::leader(2);

                // WHEN
                let effects = h.stream(1, ReplyBody::Appended { matched: 0 });

                // THEN
                assert_eq!(
                    sends(&effects),
                    vec![(
                        1,
                        Outbound::Append {
                            term: 1,
                            prev: id(0, 0),
                            from: 1,
                            to: 1,
                            commit: 0,
                            max: MAX_APPEND,
                        }
                    )]
                );
                assert_eq!(h.raft.status().peers[1].mode, PeerMode::Replicate);
            }

            #[test]
            fn replied_unreachable_should_retry_after_a_heartbeat() {
                // GIVEN
                let (mut h, _) = Harness::leader(2);

                // WHEN
                let effects = h.step(Input::Replied {
                    peer: 1,
                    result: Err(StreamError::Unreachable("down".to_string())),
                });
                let deadline = h.raft.next_deadline();
                let retried = h.tick_at_deadline();

                // THEN
                assert!(sends(&effects).is_empty());
                assert_eq!(deadline, Some(h.now));
                assert_eq!(sends(&retried), vec![(1, heartbeat(1, id(0, 0), 0))]);
            }

            #[test]
            fn replied_timeout_should_probe_again() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });

                // WHEN
                let effects = h.step(Input::Replied {
                    peer: 1,
                    result: Err(StreamError::Timeout),
                });

                // THEN
                assert_eq!(
                    sends(&effects),
                    vec![(
                        1,
                        Outbound::Append {
                            term: 1,
                            prev: id(1, 1),
                            from: 2,
                            to: 1,
                            commit: 1,
                            max: MAX_APPEND / 2,
                        }
                    )]
                );
                assert_eq!(h.raft.status().peers[1].mode, PeerMode::Probe);
            }

            #[test]
            fn replied_after_a_timeout_should_send_the_entries_again_in_half_the_bytes() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });
                h.step(Input::Replied {
                    peer: 1,
                    result: Err(StreamError::Timeout),
                });

                // WHEN
                let effects = h.stream(1, ReplyBody::Appended { matched: 1 });

                // THEN
                assert_eq!(
                    sends(&effects),
                    vec![(
                        1,
                        Outbound::Append {
                            term: 1,
                            prev: id(1, 1),
                            from: 2,
                            to: 2,
                            commit: 1,
                            max: MAX_APPEND / 2,
                        }
                    )]
                );
                assert_eq!(h.raft.status().peers[1].mode, PeerMode::Replicate);
            }

            #[test]
            fn replied_timeouts_should_shrink_the_appends_down_to_a_single_entry() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });
                let mut max = vec![];

                // WHEN
                for _ in 0..u64::BITS + 1 {
                    h.step(Input::Replied {
                        peer: 1,
                        result: Err(StreamError::Timeout),
                    });
                    max.extend(append_sizes(
                        &h.stream(1, ReplyBody::Appended { matched: 1 }),
                    ));
                }

                // THEN
                assert_eq!(max[..2], [MAX_APPEND / 2, MAX_APPEND / 4]);
                assert_eq!(max[max.len() - 2..], [1, 1]);
            }

            #[test]
            fn replied_appended_entries_should_double_the_append_size_again() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });
                h.step(Input::Propose { id: 2, data: 6 });

                for _ in 0..2 {
                    h.step(Input::Replied {
                        peer: 1,
                        result: Err(StreamError::Timeout),
                    });
                    h.stream(1, ReplyBody::Appended { matched: 1 });
                }

                h.step(Input::Propose { id: 3, data: 7 });

                // WHEN
                let first = h.stream(1, ReplyBody::Appended { matched: 2 });
                let second = h.stream(1, ReplyBody::Appended { matched: 3 });

                // THEN
                assert_eq!(append_sizes(&first), [MAX_APPEND / 2]);
                assert_eq!(append_sizes(&second), [MAX_APPEND]);
            }

            #[test]
            fn replied_appended_up_to_the_end_of_the_log_should_restore_the_append_size() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });
                h.raft.peers[1].shrink = 5;

                // WHEN
                h.stream(1, ReplyBody::Appended { matched: 2 });
                let effects = h.step(Input::Propose { id: 2, data: 6 });

                // THEN
                assert_eq!(h.raft.peers[1].shrink, 0);
                assert_eq!(append_sizes(&effects), [MAX_APPEND]);
            }

            #[test]
            fn replied_higher_term_should_step_down_and_abandon() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });

                // WHEN
                let effects = h.step(Input::Replied {
                    peer: 1,
                    result: Ok(reply(1, 4, ReplyBody::StaleTerm)),
                });

                // THEN
                assert!(effects.contains(&Effect::Abandon { after: 1 }));
                assert_eq!(h.raft.status().role, Role::Follower);
                assert_eq!(h.raft.status().term, 4);
            }

            #[test]
            fn replied_of_an_older_term_should_only_free_the_stream() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.peers[1].in_flight = Some(InFlight {
                    term: 0,
                    rpc: Rpc::Append {
                        commit: 0,
                        to: None,
                    },
                });

                // WHEN
                let effects = h.stream(1, ReplyBody::Appended { matched: 7 });

                // THEN
                assert_eq!(h.raft.peers[1].matched, 1);
                assert_eq!(sends(&effects), vec![]);
                assert!(h.raft.peers[1].in_flight.is_none());
            }

            #[test]
            fn replied_compacted_should_stage_and_offer_a_snapshot_at_the_heartbeat() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });
                let meta = SnapshotMeta {
                    id: 3,
                    last: id(1, 1),
                    size: 10,
                };

                // WHEN
                let staging = h.step(Input::Replied {
                    peer: 1,
                    result: Err(StreamError::Compacted),
                });
                let staged = h.step(Input::SnapshotStaged {
                    staged: Some(StagedSnapshot {
                        id: 3,
                        index: 1,
                        size: 10,
                    }),
                });
                let received = h.stream(1, ReplyBody::Received { offset: 4 });
                h.advance(h.config().heartbeat_interval);
                let offered = h.step(Input::Tick);

                // THEN
                assert!(
                    staging
                        .iter()
                        .any(|e| matches!(e, Effect::StageSnapshot { .. }))
                );
                assert!(sends(&staging).is_empty());
                assert_eq!(h.raft.status().peers[1].mode, PeerMode::Snapshot);
                assert_eq!(
                    sends(&staged),
                    vec![(
                        1,
                        Outbound::Offer {
                            term: 1,
                            target: Target::Snapshot(meta.clone()),
                        }
                    )]
                );
                assert!(append_sizes(&staged).is_empty());
                assert!(sends(&received).is_empty());
                assert_eq!(h.raft.peers[1].mode, StreamMode::Snapshot { offset: 4 });
                assert_eq!(
                    sends(&offered),
                    vec![(
                        1,
                        Outbound::Offer {
                            term: 1,
                            target: Target::Snapshot(meta),
                        }
                    )]
                );
            }

            #[test]
            fn replied_snapshot_staging_should_keep_heartbeating() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.peers[1].mode = StreamMode::Snapshot { offset: 0 };
                h.raft.stages.snapshot = SnapshotStage::Staging { from: 0 };

                // WHEN
                h.advance(h.config().heartbeat_interval);
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(sends(&effects), vec![(1, heartbeat(1, id(0, 0), 1))]);
            }

            #[test]
            fn replied_installing_should_probe_after_the_snapshot_once_installed() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.peers[1].mode = StreamMode::Snapshot { offset: 0 };
                h.raft.stages.snapshot = SnapshotStage::Staged {
                    meta: SnapshotMeta {
                        id: 3,
                        last: id(1, 1),
                        size: 10,
                    },
                    used: h.now,
                };
                h.raft.peers[1].in_flight = Some(InFlight {
                    term: 1,
                    rpc: Rpc::Snapshot { last: id(1, 1) },
                });

                // WHEN
                let installing = h.stream(1, ReplyBody::Installing);
                h.advance(h.config().heartbeat_interval);
                let probe = h.step(Input::Tick);

                // THEN
                assert!(sends(&installing).is_empty());
                assert_eq!(sends(&probe), vec![(1, heartbeat(1, id(1, 1), 1))]);
                assert_eq!(h.raft.status().peers[1].mode, PeerMode::Probe);
            }

            #[test]
            fn replied_with_faults_should_stage_and_offer_the_resource() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });
                let meta = ResourceMeta {
                    id: 5,
                    resource: 7,
                    stamp: 1,
                    admitted: 1,
                    size: 3,
                };
                let faulted = |body| Reply {
                    faults: vec![fault(7, 2)],
                    ..reply(1, 1, body)
                };

                // WHEN
                let staging = h.step(Input::Replied {
                    peer: 1,
                    result: Ok(faulted(ReplyBody::Appended { matched: 2 })),
                });
                let staged = h.step(Input::ResourceStaged {
                    resource: 7,
                    staged: Some(StagedResource {
                        id: 5,
                        stamp: 1,
                        size: 3,
                        admitted: 1,
                    }),
                });
                let resync = h.raft.status().peers[1].resync;
                h.step(Input::Replied {
                    peer: 1,
                    result: Ok(faulted(ReplyBody::Received { offset: 3 })),
                });

                // THEN
                assert!(staging.contains(&Effect::StageResource {
                    resource: 7,
                    since: 2
                }));
                assert!(sends(&staging).is_empty());
                assert_eq!(
                    sends(&staged),
                    vec![(
                        1,
                        Outbound::Offer {
                            term: 1,
                            target: Target::Resource(meta),
                        }
                    )]
                );
                assert_eq!(resync, Some(7));
                assert_eq!(h.raft.status().peers[1].resync, None);
                assert_eq!(h.raft.peers[1].resync.done.len(), 1);
            }

            #[test]
            fn replied_with_a_stale_staged_resource_should_restage_it() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.stages.resources.insert(
                    7,
                    ResourceStage::Staged {
                        meta: ResourceMeta {
                            id: 5,
                            resource: 7,
                            stamp: 1,
                            admitted: 1,
                            size: 3,
                        },
                        used: h.now,
                    },
                );
                h.step(Input::Propose { id: 1, data: 5 });

                // WHEN
                let effects = h.step(Input::Replied {
                    peer: 1,
                    result: Ok(Reply {
                        faults: vec![fault(7, 4)],
                        ..reply(1, 1, ReplyBody::Appended { matched: 2 })
                    }),
                });

                // THEN
                assert!(effects.contains(&Effect::StageResource {
                    resource: 7,
                    since: 4
                }));
                assert!(effects.contains(&Effect::RemoveStaged { id: 5 }));
            }

            #[test]
            fn replied_resource_should_alternate_with_the_log() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.stages.resources.insert(
                    7,
                    ResourceStage::Staged {
                        meta: ResourceMeta {
                            id: 5,
                            resource: 7,
                            stamp: 1,
                            admitted: 1,
                            size: 9,
                        },
                        used: h.now,
                    },
                );
                h.raft.peers[1].resync.faults = vec![fault(7, 2)];
                h.raft.peers[1].resync.current = Some(ResourceTransfer {
                    fault: fault(7, 2),
                    offered: None,
                });
                h.step(Input::Propose { id: 1, data: 5 });
                h.step(Input::Propose { id: 2, data: 6 });

                // WHEN
                let mut kinds = vec![];

                for _ in 0..4 {
                    h.advance(h.config().heartbeat_interval);
                    let mut r = reply(1, 1, ReplyBody::Received { offset: 1 });
                    r.faults = vec![fault(7, 2)];

                    if let Some(InFlight {
                        rpc: Rpc::Append { .. },
                        ..
                    }) = h.raft.peers[1].in_flight
                    {
                        r.body = ReplyBody::Appended {
                            matched: h.raft.peers[1].next,
                        };
                    }

                    let effects = h.step(Input::Replied {
                        peer: 1,
                        result: Ok(r),
                    });
                    kinds.extend(sends(&effects).into_iter().map(|(_, o)| {
                        if matches!(
                            o,
                            Outbound::Offer {
                                target: Target::Resource(_),
                                ..
                            }
                        ) {
                            "resource"
                        } else {
                            "append"
                        }
                    }));
                }

                // THEN
                assert_eq!(kinds, vec!["append", "resource", "append", "resource"]);
            }
        }

        mod snapshot_staged {
            use super::*;

            #[test]
            fn snapshot_staged_failed_should_retry_the_snapshot_after_a_growing_backoff() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.raft.peers[1].mode = StreamMode::Snapshot { offset: 0 };
                h.raft.stages.snapshot = SnapshotStage::Staging { from: 0 };
                let min = h.config().backoff_min;

                // WHEN
                let effects = h.step(Input::SnapshotStaged { staged: None });
                let first = h.raft.peers[1].retry_at;
                h.step(Input::SnapshotStaged { staged: None });
                let second = h.raft.peers[1].retry_at;
                h.step(Input::SnapshotStaged {
                    staged: Some(StagedSnapshot {
                        id: 3,
                        index: 1,
                        size: 10,
                    }),
                });
                h.raft.stages.snapshot = SnapshotStage::Staging { from: 0 };
                h.step(Input::SnapshotStaged { staged: None });
                let reset = h.raft.peers[1].retry_at;

                // THEN
                assert!(effects.is_empty());
                assert_eq!(first, Some(h.now + min));
                assert_eq!(second, Some(h.now + min * 2));
                assert_eq!(reset, Some(h.now + min));
                assert_eq!(h.raft.peers[2].retry_at, None);
            }

            #[test]
            fn snapshot_staged_behind_the_pruned_log_should_be_dropped() {
                // GIVEN
                let mut h = Harness::replicating(2);

                for i in 0..3 {
                    let proposed = h.step(Input::Propose { id: i, data: i });
                    h.persist(&proposed);
                }

                h.raft.log.prune(id(3, 1));
                h.raft.peers[1].mode = StreamMode::Snapshot { offset: 0 };
                h.raft.stages.snapshot = SnapshotStage::Staging { from: 0 };

                // WHEN
                let effects = h.step(Input::SnapshotStaged {
                    staged: Some(StagedSnapshot {
                        id: 3,
                        index: 1,
                        size: 10,
                    }),
                });

                // THEN
                assert!(sends(&effects).is_empty());
                assert!(effects.contains(&Effect::RemoveStaged { id: 3 }));
                assert!(matches!(h.raft.stages.snapshot, SnapshotStage::None));
                assert_eq!(
                    h.raft.peers[1].retry_at,
                    Some(h.now + h.config().backoff_min)
                );
            }
        }

        mod resource_staged {
            use super::*;

            #[test]
            fn resource_staged_failed_should_restage_only_after_a_backoff() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.step(Input::Propose { id: 1, data: 5 });
                let faulted = Reply {
                    faults: vec![fault(7, 2)],
                    ..reply(1, 1, ReplyBody::Appended { matched: 2 })
                };
                h.step(Input::Replied {
                    peer: 1,
                    result: Ok(faulted.clone()),
                });
                let stage = Effect::StageResource {
                    resource: 7,
                    since: 2,
                };
                let append = InFlight {
                    term: 1,
                    rpc: Rpc::Append {
                        commit: 2,
                        to: None,
                    },
                };

                // WHEN
                let failed = h.step(Input::ResourceStaged {
                    resource: 7,
                    staged: None,
                });
                h.raft.peers[1].in_flight = Some(append.clone());
                let early = h.step(Input::Replied {
                    peer: 1,
                    result: Ok(faulted.clone()),
                });
                h.advance(h.config().backoff_min);
                h.raft.peers[1].in_flight = Some(append);
                let retried = h.step(Input::Replied {
                    peer: 1,
                    result: Ok(faulted),
                });

                // THEN
                assert!(!failed.contains(&stage));
                assert!(!early.contains(&stage));
                assert!(retried.contains(&stage));
            }

            #[test]
            fn resource_staged_again_should_remove_the_replaced_copy() {
                // GIVEN
                let mut h = Harness::replicating(2);
                let staged = |id| StagedResource {
                    id,
                    stamp: 1,
                    size: 3,
                    admitted: 1,
                };
                h.step(Input::ResourceStaged {
                    resource: 7,
                    staged: Some(staged(5)),
                });

                // WHEN
                let effects = h.step(Input::ResourceStaged {
                    resource: 7,
                    staged: Some(staged(6)),
                });

                // THEN
                assert!(effects.contains(&Effect::RemoveStaged { id: 5 }));
            }
        }

        mod expire {
            use super::*;

            fn snapshot(h: &mut Harness) {
                let meta = SnapshotMeta {
                    id: 9,
                    last: id(10, 1),
                    size: 6,
                };
                let offered = h.message(0, 1, Body::Snapshot { meta }).1;
                h.fetched(fetches(&offered)[0].0, chunk(0, 2));
            }

            fn resource(h: &mut Harness) {
                h.step(Input::Faulted { fault: fault(7, 1) });
                let meta = ResourceMeta {
                    id: 4,
                    resource: 7,
                    stamp: 3,
                    admitted: 3,
                    size: 2,
                };
                let offered = h.message(0, 1, Body::Resource { meta }).1;
                h.fetched(fetches(&offered)[0].0, chunk(0, 1));
            }

            fn ended(h: &mut Harness) {
                for fetch in 1..=2 {
                    h.step(Input::FetchEnded { fetch });
                }
            }

            fn stored(h: &mut Harness) {
                ended(h);
                let snapshot = h.raft.installs.snapshot.iter_mut();
                let resources = h.raft.installs.resources.values_mut();

                for storing in snapshot
                    .map(|r| &mut r.storing)
                    .chain(resources.map(|r| &mut r.storing))
                {
                    *storing = None;
                }
            }

            fn staged(h: &mut Harness) {
                let used = h.now;
                h.raft.stages.snapshot = SnapshotStage::Staged {
                    meta: SnapshotMeta {
                        id: 3,
                        last: id(1, 1),
                        size: 10,
                    },
                    used,
                };
                h.raft.stages.resources.insert(
                    7,
                    ResourceStage::Staged {
                        meta: ResourceMeta {
                            id: 5,
                            resource: 7,
                            stamp: 1,
                            admitted: 1,
                            size: 3,
                        },
                        used,
                    },
                );
            }

            fn removed(effects: &[TestEffect]) -> Vec<u64> {
                effects
                    .iter()
                    .filter_map(|e| match e {
                        Effect::RemoveStaged { id } => Some(*id),
                        _ => None,
                    })
                    .collect()
            }

            #[test]
            fn expire_of_abandoned_transfers_should_remove_them() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                snapshot(&mut h);
                resource(&mut h);
                stored(&mut h);
                h.advance(h.config().hold_timeout);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), vec![9, 4]);
                assert!(h.raft.installs.snapshot.is_none());
                assert!(h.raft.installs.resources.is_empty());
            }

            #[test]
            fn expire_of_transfers_being_stored_should_keep_them() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                snapshot(&mut h);
                resource(&mut h);
                h.advance(h.config().term_timeout * 2);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), Vec::<u64>::new());
            }

            #[test]
            fn expire_of_transfers_being_fetched_should_keep_them() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                snapshot(&mut h);
                resource(&mut h);
                let snapshot = h.raft.installs.snapshot.iter_mut();
                let resources = h.raft.installs.resources.values_mut();

                for storing in snapshot
                    .map(|r| &mut r.storing)
                    .chain(resources.map(|r| &mut r.storing))
                {
                    *storing = None;
                }

                h.advance(h.config().hold_timeout);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), Vec::<u64>::new());
            }

            #[test]
            fn expire_of_transfers_touched_within_the_hold_should_keep_them() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                snapshot(&mut h);
                resource(&mut h);
                stored(&mut h);
                h.advance(h.config().term_timeout * 2);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), Vec::<u64>::new());
            }

            #[test]
            fn expire_of_a_snapshot_being_installed_should_keep_it() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                snapshot(&mut h);
                stored(&mut h);
                h.raft.installs.installing = true;
                h.advance(h.config().term_timeout * 2);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), Vec::<u64>::new());
            }

            #[test]
            fn expire_of_unused_stages_should_remove_them() {
                // GIVEN
                let mut h = Harness::replicating(2);
                staged(&mut h);
                h.advance(h.config().term_timeout);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), vec![3, 5]);
                assert!(matches!(h.raft.stages.snapshot, SnapshotStage::None));
                assert!(h.raft.stages.resources.is_empty());
            }

            #[test]
            fn expire_of_recently_used_stages_should_keep_them() {
                // GIVEN
                let mut h = Harness::replicating(2);
                staged(&mut h);
                h.raft
                    .stages
                    .resources
                    .insert(8, ResourceStage::Staging { since: 1 });
                h.advance(h.config().term_timeout / 2);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), Vec::<u64>::new());
            }

            #[test]
            fn expire_of_stages_streamed_should_keep_them() {
                // GIVEN
                let mut h = Harness::replicating(3);
                staged(&mut h);
                h.raft.peers[1].mode = StreamMode::Snapshot { offset: 0 };
                h.raft.peers[1].retry_at = Some(h.now + h.config().term_timeout * 2);
                h.raft.peers[2].resync.current = Some(ResourceTransfer {
                    fault: fault(7, 1),
                    offered: None,
                });
                h.raft.peers[2].retry_at = Some(h.now + h.config().term_timeout * 2);
                h.advance(h.config().term_timeout);
                h.raft.peers[1].heard = Some(h.now);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), Vec::<u64>::new());
            }

            #[test]
            fn expire_of_stages_streamed_to_followers_unheard_within_the_hold_should_keep_them() {
                // GIVEN
                let mut h = Harness::replicating(3);
                staged(&mut h);
                h.raft.peers[1].mode = StreamMode::Snapshot { offset: 0 };
                h.raft.peers[1].retry_at = Some(h.now + h.config().hold_timeout);
                h.raft.peers[2].resync.current = Some(ResourceTransfer {
                    fault: fault(7, 1),
                    offered: None,
                });
                h.raft.peers[2].retry_at = Some(h.now + h.config().hold_timeout);
                h.advance(h.config().term_timeout * 2);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), Vec::<u64>::new());
            }

            #[test]
            fn expire_of_a_resource_stage_streamed_to_a_follower_unheard_past_the_hold_should_remove_it()
             {
                // GIVEN
                let mut h = Harness::replicating(3);
                staged(&mut h);
                h.raft.peers[2].resync.current = Some(ResourceTransfer {
                    fault: fault(7, 1),
                    offered: None,
                });
                h.raft.peers[2].retry_at = Some(h.now + h.config().hold_timeout * 2);
                h.advance(h.config().hold_timeout);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), vec![3, 5]);
            }

            #[test]
            fn expire_of_a_stage_streamed_to_a_follower_unheard_past_the_hold_should_remove_it() {
                // GIVEN
                let mut h = Harness::replicating(3);
                staged(&mut h);
                h.raft.peers[1].mode = StreamMode::Snapshot { offset: 0 };
                h.raft.peers[1].retry_at = Some(h.now + h.config().hold_timeout * 2);
                h.advance(h.config().hold_timeout);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), vec![3, 5]);
            }

            #[test]
            fn expire_of_stages_on_a_follower_should_remove_them() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                staged(&mut h);
                h.raft.peers[2].mode = StreamMode::Snapshot { offset: 0 };
                h.raft.peers[2].resync.current = Some(ResourceTransfer {
                    fault: fault(7, 1),
                    offered: None,
                });
                h.advance(h.config().term_timeout);

                // WHEN
                let effects = h.step(Input::Tick);

                // THEN
                assert_eq!(removed(&effects), vec![3, 5]);
            }
        }

        mod faulted {
            use super::*;

            #[test]
            fn faulted_leader_should_record_the_abandon_on_the_faulted_index_at_once() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.raft.peers[1].failing = true;

                // WHEN
                let effects = h.step(Input::Faulted { fault: fault(1, 2) });

                // THEN
                assert_eq!(abandons(&effects), vec![abandon(2, vec![1], false)]);
                assert_eq!(h.raft.status().role, Role::Leader);
                assert_eq!(h.raft.status().faults, vec![fault(1, 2)]);
            }

            #[test]
            fn faulted_leader_should_carry_the_abandon_on_a_noop() {
                // GIVEN
                let mut h = Harness::replicating(3);

                // WHEN
                let effects = h.step(Input::Faulted { fault: fault(1, 2) });

                // THEN
                assert_eq!(
                    writes(&effects),
                    vec![vec![LogOp::Append(vec![Entry {
                        index: 2,
                        term: 1,
                        payload: Payload::Noop,
                        abandons: vec![abandon(2, vec![1], false)],
                    }])]]
                );
            }

            #[test]
            fn faulted_single_node_should_abandon_the_faults_at_once() {
                // GIVEN
                let (mut h, _) = Harness::leader(1);

                // WHEN
                let effects = h.step(Input::Faulted { fault: fault(1, 2) });

                // THEN
                assert_eq!(abandons(&effects), vec![abandon(2, vec![1], false)]);
                assert_eq!(h.raft.status().faults, vec![fault(1, 2)]);
            }

            #[test]
            fn faulted_leader_abandoning_should_not_abandon_again() {
                // GIVEN
                let (mut h, _) = Harness::leader(1);
                h.step(Input::Faulted { fault: fault(1, 2) });

                // WHEN
                let mut effects = h.step(Input::Faulted { fault: fault(2, 3) });
                effects.extend(h.step(Input::Tick));

                // THEN
                assert!(abandons(&effects).is_empty());
                assert_eq!(h.raft.status().faults, vec![fault(1, 2), fault(2, 3)]);
            }

            #[test]
            fn faulted_leader_hearing_a_follower_that_applied_the_entry_should_not_step_down() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.raft.peers[2].applied = 2;

                // WHEN
                let faulted = h.step(Input::Faulted { fault: fault(1, 2) });
                let reported = h.report(2, 3, vec![]);

                // THEN
                assert!(controls(&faulted).is_empty());
                assert!(controls(&reported).is_empty());
                assert_eq!(abandons(&faulted), vec![abandon(2, vec![1], false)]);
                assert_eq!(h.raft.status().role, Role::Leader);
            }

            #[test]
            fn faulted_leader_should_accept_proposals_while_abandoning() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.step(Input::Faulted { fault: fault(1, 2) });

                // WHEN
                let effects = h.step(Input::Propose { id: 1, data: 5 });

                // THEN
                assert!(effects.contains(&Effect::Proposed { id: 1, index: 3 }));
            }

            #[test]
            fn faulted_candidate_elected_should_record_the_abandon_on_its_first_entry() {
                // GIVEN
                let mut h = Harness::new(0, 3);
                h.step(Input::Faulted { fault: fault(4, 1) });
                let mut all = h.tick_at_deadline();
                all.extend(h.answer(1, ControlKind::PreVote, 1, ReplyBody::Granted));
                let persisted = h.persist(&all);
                all.extend(persisted);
                assert!(abandons(&all).is_empty());

                // WHEN
                let effects = h.answer(1, ControlKind::Vote, 1, ReplyBody::Granted);

                // THEN
                assert_eq!(h.raft.status().role, Role::Leader);
                assert_eq!(
                    writes(&effects),
                    vec![vec![LogOp::Append(vec![Entry {
                        index: 1,
                        term: 1,
                        payload: Payload::Noop,
                        abandons: vec![abandon(1, vec![4], false)],
                    }])]]
                );
            }

            #[test]
            fn faulted_follower_should_keep_the_faults_for_the_leader_to_resync() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);

                // WHEN
                let effects = h.step(Input::Faulted { fault: fault(1, 1) });

                // THEN
                assert!(abandons(&effects).is_empty());
                assert_eq!(h.raft.status().faults, vec![fault(1, 1)]);
            }

            #[test]
            fn faulted_follower_again_from_a_later_index_should_keep_the_later_since() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.step(Input::Faulted { fault: fault(1, 2) });

                // WHEN
                h.step(Input::Faulted { fault: fault(1, 4) });
                h.step(Input::Faulted { fault: fault(1, 3) });

                // THEN
                assert_eq!(h.raft.status().faults, vec![fault(1, 4)]);
            }

            #[test]
            fn faulted_follower_should_not_defer_its_election() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);

                // WHEN
                h.step(Input::Faulted { fault: fault(1, 1) });
                let (_, _) = h.message(0, 1, append(id(1, 1), vec![], 0));

                // THEN
                assert_eq!(
                    h.raft.next_deadline(),
                    Some(h.now + h.config().election_delay())
                );
            }

            #[test]
            fn faulted_beyond_the_maximum_should_need_a_snapshot() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                h.raft.config.max_faults = 2;
                h.step(Input::Faulted { fault: fault(1, 1) });
                h.step(Input::Faulted { fault: fault(2, 1) });
                let within = h.raft.status().needs_snapshot;

                // WHEN
                h.step(Input::Faulted { fault: fault(3, 1) });

                // THEN
                assert!(!within);
                assert!(h.raft.status().needs_snapshot);
            }
        }

        mod abandons {
            use super::*;

            #[test]
            fn abandons_should_group_resources_by_the_index_that_faulted() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                for fault in [fault(7, 5), fault(8, 3), fault(9, 5)] {
                    h.step(Input::Faulted { fault });
                }

                // WHEN
                let abandons = h.raft.abandons();

                // THEN
                assert_eq!(
                    abandons,
                    vec![
                        Abandon {
                            index: 3,
                            origin: 1,
                            resources: vec![8],
                            snapshot: false,
                        },
                        Abandon {
                            index: 5,
                            origin: 1,
                            resources: vec![7, 9],
                            snapshot: false,
                        },
                    ]
                );
            }
        }

        mod persisted {
            use super::*;

            #[test]
            fn persisted_abandon_of_a_single_node_should_abandon_the_faults() {
                // GIVEN
                let (mut h, _) = Harness::leader(1);
                let faulted = h.step(Input::Faulted { fault: fault(1, 2) });

                // WHEN
                let effects = h.persist(&faulted);

                // THEN
                assert!(effects.contains(&Effect::AbandonFaults {
                    index: 2,
                    resources: vec![1],
                    snapshot: false
                }));
                assert_eq!(h.raft.status().faults, vec![]);
            }

            #[test]
            fn persisted_abandon_should_be_taken_before_the_commit_of_the_carrier() {
                // GIVEN
                let (mut h, _) = Harness::leader(1);
                let faulted = h.step(Input::Faulted { fault: fault(1, 2) });

                // WHEN
                let effects = h.persist(&faulted);

                // THEN
                let abandon = effects
                    .iter()
                    .position(|e| matches!(e, Effect::AbandonFaults { index: 2, .. }));
                let commit = effects
                    .iter()
                    .position(|e| matches!(e, Effect::Commit { index: 2 }));
                assert!(abandon.is_some() && abandon < commit);
            }

            #[test]
            fn persisted_abandon_should_abandon_the_faults_reported_after_it_next() {
                // GIVEN
                let (mut h, _) = Harness::leader(1);
                let faulted = h.step(Input::Faulted { fault: fault(1, 2) });
                h.step(Input::Faulted { fault: fault(2, 3) });

                // WHEN
                let effects = h.persist(&faulted);

                // THEN
                assert!(effects.contains(&Effect::AbandonFaults {
                    index: 2,
                    resources: vec![1],
                    snapshot: false
                }));
                assert_eq!(abandons(&effects), vec![abandon(3, vec![2], false)]);
                assert_eq!(h.raft.status().faults, vec![fault(2, 3)]);
            }

            #[test]
            fn persisted_abandon_with_the_snapshot_should_clear_every_fault() {
                // GIVEN
                let (mut h, _) = Harness::leader(1);
                h.raft.config.max_faults = 0;
                let needed = h.step(Input::Faulted { fault: fault(1, 2) });
                h.step(Input::Faulted { fault: fault(2, 3) });

                // WHEN
                let effects = h.persist(&needed);

                // THEN
                assert!(effects.contains(&Effect::AbandonFaults {
                    index: 2,
                    resources: vec![1],
                    snapshot: true
                }));
                assert_eq!(h.raft.status().faults, vec![]);
                assert!(!h.raft.status().needs_snapshot);
            }

            #[test]
            fn persisted_abandon_without_a_majority_should_keep_the_faults() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.raft.peers[1].resync.faults = vec![fault(1, 2)];
                h.raft.peers[2].resync.faults = vec![fault(1, 2)];
                let faulted = h.step(Input::Faulted { fault: fault(1, 2) });

                // WHEN
                let effects = h.persist(&faulted);

                // THEN
                assert!(effects.is_empty());
                assert_eq!(h.raft.status().faults, vec![fault(1, 2)]);
            }

            #[test]
            fn persisted_of_a_held_reply_should_delay_the_election_from_the_release() {
                // GIVEN
                let (mut h, held) = holding_follower();
                h.advance(h.config().election_delay() + Duration::from_millis(1));
                h.step(Input::Tick);

                // WHEN
                h.persist(&held);
                h.advance(h.config().election_delay() - Duration::from_millis(1));
                let held = h.step(Input::Tick);
                h.advance(Duration::from_millis(2));
                let unheard = h.step(Input::Tick);

                // THEN
                assert!(controls(&held).is_empty());
                assert_eq!(controls(&unheard).len(), 2);
            }
        }

        mod snapshot_needed {
            use super::*;

            fn needs(effects: &[TestEffect]) -> Option<bool> {
                effects.iter().find_map(|effect| match effect {
                    Effect::Reply { reply, .. } => Some(reply.needs_snapshot),
                    _ => None,
                })
            }

            #[test]
            fn snapshot_needed_should_be_reported_until_a_snapshot_is_installed() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 1);
                let meta = SnapshotMeta {
                    id: 9,
                    last: id(1, 1),
                    size: 2,
                };

                // WHEN
                h.step(Input::NeedsSnapshot);
                let (_, needed) = h.message(0, 1, append(id(1, 1), vec![], 0));
                let offered = h.message(0, 1, Body::Snapshot { meta: meta.clone() }).1;
                let (stored, _) = h.fetched(fetches(&offered)[0].0, chunk(0, 2));
                let installing = h.step(Input::ChunkStored {
                    id: stored,
                    target: Target::Snapshot(meta),
                    ok: true,
                });
                h.step(Input::Installed {
                    last: Some(id(1, 1)),
                });
                let (_, installed) = h.message(0, 1, append(id(1, 1), vec![], 0));

                // THEN
                assert_eq!(needs(&needed), Some(true));
                assert_eq!(needs(&installing), Some(false));
                assert_eq!(needs(&installed), Some(false));
            }

            #[test]
            fn snapshot_needed_on_a_leader_should_step_down_without_an_abandon() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.faults = vec![fault(3, 2)];

                // WHEN
                let effects = h.step(Input::NeedsSnapshot);

                // THEN
                assert!(effects.contains(&Effect::Abandon { after: 1 }));
                assert!(abandons(&effects).is_empty());
                let status = h.raft.status();
                assert_eq!(status.role, Role::Follower);
                assert_eq!(status.leader, None);
                assert_eq!(status.term, 1);
                assert!(status.needs_snapshot);
                assert_eq!(status.faults, vec![fault(3, 2)]);
            }
        }

        mod write_failed {
            use super::*;

            #[test]
            fn write_failed_should_step_down_and_recover_the_log() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.step(Input::Propose { id: 1, data: 5 });
                let epoch = h.raft.durability.epoch;

                // WHEN
                let effects = h.step(Input::WriteFailed {
                    epoch,
                    recovered: Some(Recovered {
                        state: LogState {
                            hard: HardState {
                                term: 1,
                                voted_for: Some(0),
                            },
                            first: LogId::default(),
                            last: id(1, 1),
                        },
                        ids: vec![SizedId {
                            id: id(1, 1),
                            size: 1,
                        }],
                    }),
                });
                let stale = h.step(Input::WriteFailed {
                    epoch,
                    recovered: None,
                });

                // THEN
                assert!(effects.contains(&Effect::Abandon { after: 1 }));
                assert!(stale.is_empty());
                let status = h.raft.status();
                assert_eq!(status.role, Role::Follower);
                assert_eq!((status.last, status.durable), (id(1, 1), 1));
                assert_eq!(h.raft.durability.epoch, epoch + 1);
            }

            #[test]
            fn write_failed_should_forget_the_commit_of_the_failed_entries() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 4);
                let (_, effects) = h.message(0, 2, append(id(2, 1), entries(3, 4, 2), 4));
                let recovered = Recovered {
                    state: LogState {
                        hard: HardState {
                            term: 1,
                            voted_for: None,
                        },
                        first: LogId::default(),
                        last: id(4, 1),
                    },
                    ids: (1..=4)
                        .map(|i| SizedId {
                            id: id(i, 1),
                            size: 1,
                        })
                        .collect(),
                };

                // WHEN
                let failed = h.step(Input::WriteFailed {
                    epoch: 0,
                    recovered: Some(recovered),
                });
                let (_, heartbeat) = h.message(0, 2, append(id(1, 1), vec![], 4));

                // THEN
                assert_eq!(commits(&effects), vec![2]);
                assert!(commits(&failed).is_empty());
                assert!(commits(&heartbeat).is_empty());
                assert_eq!(h.raft.status().commit, 2);
            }

            #[test]
            fn write_failed_should_fail_the_deferred_replies() {
                // GIVEN
                let mut h = Harness::new(1, 3);
                let (id, _) = h.message(0, 1, append(id(0, 0), entries(1, 2, 1), 0));

                // WHEN
                let effects = h.step(Input::WriteFailed {
                    epoch: 0,
                    recovered: None,
                });

                // THEN
                assert_eq!(replies(&effects), vec![(id, ReplyBody::Failed)]);
                let status = h.raft.status();
                assert_eq!((status.term, status.last), (0, LogId::default()));
            }

            #[test]
            fn write_failed_of_a_prune_should_prune_again() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 0);
                h.raft.config.max_log_entries = 1;
                let (_, effects) = h.message(0, 1, append(id(0, 0), entries(1, 10, 1), 10));
                h.persist(&effects);
                let hard = h.raft.hard;
                h.step(Input::Applied { index: 9 });
                let epoch = h.raft.durability.epoch;
                let recovered = Recovered {
                    state: LogState {
                        hard,
                        first: LogId::default(),
                        last: id(10, 1),
                    },
                    ids: (1..=10)
                        .map(|i| SizedId {
                            id: id(i, 1),
                            size: 1,
                        })
                        .collect(),
                };

                // WHEN
                let effects = h.step(Input::WriteFailed {
                    epoch,
                    recovered: Some(recovered),
                });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(8, 1) }]]);
            }
        }

        mod prune {
            use super::*;

            fn lagging_follower() -> Harness {
                let mut h = Harness::replicating(3);
                h.raft.config.max_log_entries = 1;

                for i in 0..10 {
                    let proposed = h.step(Input::Propose { id: i, data: i });
                    h.persist(&proposed);
                }

                while h.raft.peers[1].in_flight.is_some() {
                    let last = h.raft.log.last.index;
                    h.stream(1, ReplyBody::Appended { matched: last });
                }

                assert_eq!(h.raft.status().commit, 11);
                h
            }

            fn staged(h: &mut Harness, index: u64) {
                h.raft.stages.snapshot = SnapshotStage::Staged {
                    meta: SnapshotMeta {
                        id: 1,
                        last: id(index, 1),
                        size: 1,
                    },
                    used: h.now,
                };
            }

            #[test]
            fn prune_should_keep_at_most_the_retained_bytes() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 0);
                h.raft.config.max_log_entries = 100;
                let (_, effects) = h.message(0, 1, append(id(0, 0), entries(1, 10, 1), 10));
                h.persist(&effects);
                h.raft.config.max_log_bytes = h.raft.log.bytes(0, 8);

                // WHEN
                let few = h.step(Input::Applied { index: 9 });
                let enough = h.step(Input::Applied { index: 10 });

                // THEN
                assert!(writes(&few).is_empty());
                assert_eq!(writes(&enough), vec![vec![LogOp::Prune { to: id(2, 1) }]]);
            }

            #[test]
            fn prune_leader_should_keep_the_entries_of_a_live_follower_within_the_retained_bytes() {
                // GIVEN
                let mut h = lagging_follower();

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(1, 1) }]]);
            }

            #[test]
            fn prune_leader_should_keep_the_entries_of_a_follower_unheard_within_the_hold() {
                // GIVEN
                let mut h = lagging_follower();
                h.advance(h.config().term_timeout * 2);

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(1, 1) }]]);
            }

            fn unheard_follower() -> Harness {
                let mut h = Harness::new(0, 3);
                let ticked = h.tick_at_deadline();
                let pre_voted = h.answer(1, ControlKind::PreVote, 1, ReplyBody::Granted);
                h.persist(&[ticked, pre_voted].concat());
                let voted = h.answer(1, ControlKind::Vote, 1, ReplyBody::Granted);
                h.persist(&voted);
                assert_eq!(h.raft.role.kind(), Role::Leader);
                h.raft.config.max_log_entries = 1;
                h.stream(1, ReplyBody::Appended { matched: 0 });

                for i in 0..10 {
                    let proposed = h.step(Input::Propose { id: i, data: i });
                    h.persist(&proposed);
                }

                while h.raft.peers[1].in_flight.is_some() {
                    let last = h.raft.log.last.index;
                    h.stream(1, ReplyBody::Appended { matched: last });
                }

                assert_eq!(h.raft.status().commit, 11);
                h
            }

            #[test]
            fn prune_new_leader_should_keep_the_entries_of_a_follower_unheard_since_the_election() {
                // GIVEN
                let mut h = unheard_follower();

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert!(writes(&effects).is_empty());
            }

            #[test]
            fn prune_new_leader_should_drop_the_entries_of_a_follower_unheard_past_the_hold() {
                // GIVEN
                let mut h = unheard_follower();
                h.advance(h.config().hold_timeout);

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(10, 1) }]]);
            }

            #[test]
            fn prune_leader_should_drop_the_entries_of_a_follower_unheard_past_the_hold() {
                // GIVEN
                let mut h = lagging_follower();
                h.advance(h.config().hold_timeout);

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(10, 1) }]]);
            }

            #[test]
            fn prune_should_remove_at_most_a_batch_of_entries() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 0);
                h.raft.config.max_log_entries = 1;
                let last = MAX_PRUNE * 2 + 2;
                let (_, effects) = h.message(0, 1, append(id(0, 0), entries(1, last, 1), last));
                h.persist(&effects);

                // WHEN
                let first = h.step(Input::Applied { index: last });

                // THEN
                assert_eq!(
                    writes(&first),
                    vec![vec![LogOp::Prune {
                        to: id(MAX_PRUNE, 1)
                    }]]
                );
            }

            #[test]
            fn prune_should_wait_for_the_written_prune() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 0);
                h.raft.config.max_log_entries = 1;
                let last = MAX_PRUNE * 2 + 2;
                let (_, effects) = h.message(0, 1, append(id(0, 0), entries(1, last, 1), last));
                h.persist(&effects);
                let first = h.step(Input::Applied { index: last });

                // WHEN
                let waiting = h.step(Input::Applied { index: last });
                let persisted = h.persist(&first);

                // THEN
                assert!(writes(&waiting).is_empty());
                assert_eq!(
                    writes(&persisted),
                    vec![vec![LogOp::Prune {
                        to: id(MAX_PRUNE * 2, 1)
                    }]]
                );
            }

            #[test]
            fn prune_after_a_failed_prune_write_should_prune_again() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 0);
                h.raft.config.max_log_entries = 1;
                let (_, effects) = h.message(0, 1, append(id(0, 0), entries(1, 10, 1), 10));
                h.persist(&effects);
                h.step(Input::Applied { index: 9 });
                let epoch = h.raft.durability.epoch;
                h.step(Input::WriteFailed {
                    epoch,
                    recovered: None,
                });

                // WHEN
                let effects = h.step(Input::Applied { index: 10 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(9, 1) }]]);
            }

            #[test]
            fn prune_leader_should_drop_the_entries_of_a_live_follower_past_the_retained_bytes() {
                // GIVEN
                let mut h = lagging_follower();
                h.raft.config.max_log_bytes = h.raft.log.bytes(1, 5);

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(10, 1) }]]);
            }

            #[test]
            fn prune_leader_should_keep_the_log_from_the_snapshot_a_live_follower_receives() {
                // GIVEN
                let mut h = lagging_follower();
                h.raft.peers[2].mode = StreamMode::Snapshot { offset: 0 };
                staged(&mut h, 5);

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(5, 1) }]]);
            }

            #[test]
            fn prune_leader_should_keep_the_log_from_the_snapshot_a_live_follower_installs() {
                // GIVEN
                let mut h = lagging_follower();
                h.raft.peers[2].transferred = true;
                h.raft.peers[2].next = 6;

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(5, 1) }]]);
            }

            #[test]
            fn prune_leader_should_keep_the_log_from_a_snapshot_being_staged() {
                // GIVEN
                let mut h = lagging_follower();
                h.raft.peers[2].mode = StreamMode::Snapshot { offset: 0 };
                h.raft.stages.snapshot = SnapshotStage::Staging { from: 5 };

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(5, 1) }]]);
            }

            #[test]
            fn prune_leader_should_not_hold_for_a_snapshot_without_a_stage() {
                // GIVEN
                let mut h = lagging_follower();
                h.raft.peers[2].mode = StreamMode::Snapshot { offset: 0 };

                // WHEN
                let effects = h.step(Input::Applied { index: 11 });

                // THEN
                assert_eq!(writes(&effects), vec![vec![LogOp::Prune { to: id(10, 1) }]]);
            }

            #[test]
            fn prune_should_prune_past_the_kept_entries() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 0);
                h.raft.config.max_log_entries = 4;
                let (_, effects) = h.message(0, 1, append(id(0, 0), entries(1, 10, 1), 10));
                h.persist(&effects);

                // WHEN
                let few = h.step(Input::Applied { index: 4 });
                let enough = h.step(Input::Applied { index: 10 });

                // THEN
                assert!(writes(&few).is_empty());
                assert_eq!(writes(&enough), vec![vec![LogOp::Prune { to: id(6, 1) }]]);
                assert_eq!(h.raft.status().first, id(6, 1));
            }

            #[test]
            fn prune_while_the_log_is_held_should_keep_the_entries_past_the_hold_until_released() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 0);
                h.raft.config.max_log_entries = 4;
                let (_, effects) = h.message(0, 1, append(id(0, 0), entries(1, 10, 1), 10));
                h.persist(&effects);
                h.step(Input::Applied { index: 4 });
                h.step(Input::HoldLog { hold: true });

                // WHEN
                let held = h.step(Input::Applied { index: 10 });
                h.persist(&held);
                h.step(Input::HoldLog { hold: false });
                let released = h.step(Input::Applied { index: 10 });

                // THEN
                assert_eq!(writes(&held), vec![vec![LogOp::Prune { to: id(4, 1) }]]);
                assert_eq!(writes(&released), vec![vec![LogOp::Prune { to: id(6, 1) }]]);
            }

            #[test]
            fn prune_leader_should_keep_the_entries_of_live_followers() {
                // GIVEN
                let mut h = Harness::replicating(2);
                h.raft.config.max_log_entries = 1;

                for i in 0..6 {
                    let proposed = h.step(Input::Propose { id: i, data: i });
                    h.persist(&proposed);
                }

                // WHEN
                let effects = h.step(Input::Applied { index: 7 });

                // THEN
                assert!(writes(&effects).is_empty());
                assert_eq!(h.raft.status().commit, 1);
            }
        }

        mod status {
            use super::*;

            #[test]
            fn status_of_a_leader_should_list_the_followers() {
                // GIVEN
                let h = Harness::replicating(3);

                // WHEN
                let status = h.raft.status();

                // THEN
                assert_eq!(status.peers.len(), 3);
                assert_eq!(status.peers[0].matched, 1);
                assert_eq!(status.peers[1].mode, PeerMode::Replicate);
                assert_eq!(status.peers[2].matched, 1);
            }

            #[test]
            fn status_of_a_leader_should_view_every_node() {
                // GIVEN
                let mut h = Harness::replicating(3);
                h.raft.peers[1].applied = 1;
                h.raft.peers[1].resync.faults = vec![fault(9, 1)];
                h.raft.peers[2].failing = true;

                // WHEN
                let status = h.raft.status();

                // THEN
                assert_eq!(
                    status.view,
                    vec![
                        node(0, true, false),
                        node(1, true, true),
                        node(0, false, false)
                    ]
                );
                assert_eq!(h.raft.view(), status.view);
            }

            #[test]
            fn status_of_a_follower_should_be_the_view_of_its_leader() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 2);
                let view = vec![
                    node(2, true, false),
                    node(1, true, false),
                    node(0, false, true),
                ];

                // WHEN
                h.message(0, 1, viewed(id(2, 1), view.clone()));

                // THEN
                assert_eq!(h.raft.status().view, view);
                assert!(h.raft.view().is_empty());
            }

            #[test]
            fn status_of_a_follower_with_a_view_of_another_size_should_not_view_the_nodes() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 2);

                // WHEN
                h.message(0, 1, viewed(id(2, 1), vec![node(2, true, false)]));

                // THEN
                assert!(h.raft.status().view.is_empty());
            }

            #[test]
            fn status_of_a_follower_should_drop_the_view_after_the_term_timeout() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 2);
                h.raft.installs.installing = true;
                h.message(0, 1, viewed(id(2, 1), vec![node(2, true, false); 3]));
                let expires = h.now + h.config().term_timeout;

                // WHEN
                let deadline = h.raft.next_deadline();
                h.tick_at_deadline();

                // THEN
                assert_eq!(deadline, Some(expires));
                assert!(h.raft.status().view.is_empty());
                assert_eq!(h.raft.next_deadline(), None);
            }

            #[test]
            fn status_of_a_follower_should_keep_the_view_refreshed_within_the_term_timeout() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 2);
                let view = vec![node(2, true, false); 3];
                h.message(0, 1, viewed(id(2, 1), view.clone()));
                h.advance(h.config().term_timeout / 2);
                h.message(0, 1, viewed(id(2, 1), view.clone()));

                // WHEN
                h.advance(h.config().term_timeout / 2);
                h.step(Input::Tick);

                // THEN
                assert_eq!(h.raft.status().view, view);
            }

            #[test]
            fn status_of_a_follower_should_not_view_the_nodes_by_a_former_leader() {
                // GIVEN
                let mut h = Harness::follower(1, 3, 1, 2);
                h.message(0, 1, viewed(id(2, 1), vec![node(2, true, false); 3]));

                // WHEN
                h.message(2, 2, append(id(2, 1), vec![], 0));

                // THEN
                assert_eq!(h.raft.status().leader, Some(2));
                assert!(h.raft.status().view.is_empty());
            }
        }
    }
    mod backoff {
        use super::*;

        mod next {
            use super::*;

            #[test]
            fn next_should_double_up_to_the_maximum() {
                // GIVEN
                let mut config = Config::new(0, 1, HASH);
                config.backoff_min = Duration::from_millis(100);
                config.backoff_max = Duration::from_millis(300);
                let mut backoff = Backoff::default();

                // WHEN
                let delays: Vec<u64> = (0..4)
                    .map(|_| backoff.next(&config).as_millis() as u64)
                    .collect();

                // THEN
                assert_eq!(delays, vec![100, 200, 300, 300]);
            }
        }

        mod next_snapshot {
            use super::*;

            #[test]
            fn next_snapshot_should_double_up_to_five_minutes() {
                // GIVEN
                let config = Config::new(0, 1, HASH);
                let mut backoff = Backoff::default();

                // WHEN
                let delays: Vec<Duration> =
                    (0..14).map(|_| backoff.next_snapshot(&config)).collect();

                // THEN
                assert_eq!(delays[0], config.backoff_min);
                assert!(delays[9] > config.backoff_max);
                assert_eq!(delays[12..], [SNAPSHOT_BACKOFF_MAX; 2]);
            }
        }
    }

    mod durability {
        use super::*;

        const VOTED: HardState = HardState {
            term: 1,
            voted_for: Some(0),
        };

        fn log(last: u64) -> LogView {
            let ids: Vec<SizedId> = (1..=last)
                .map(|i| SizedId {
                    id: id(i, 1),
                    size: 1,
                })
                .collect();
            let mut log = LogView::new(LogId::default(), &ids);
            log.durable = 0;
            log
        }

        fn write(d: &mut Durability, last: u64, hard: Option<HardState>) -> TestEffect {
            d.write(vec![], last, hard)
        }

        mod write {
            use super::*;

            #[test]
            fn write_should_number_the_jobs_in_the_current_epoch() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);

                // WHEN
                let effects = [write(&mut d, 1, None), write(&mut d, 2, None)];

                // THEN
                assert_eq!(
                    effects,
                    [
                        Effect::Write {
                            job: 1,
                            epoch: 0,
                            ops: vec![]
                        },
                        Effect::Write {
                            job: 2,
                            epoch: 0,
                            ops: vec![]
                        }
                    ]
                );
            }
        }

        mod truncate {
            use super::*;

            #[test]
            fn truncate_should_cap_the_pending_jobs_at_the_kept_entries() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                let mut log = log(10);
                write(&mut d, 7, None);

                // WHEN
                d.truncate(4);

                // THEN
                d.persisted(1, &mut log);
                assert_eq!(log.durable, 4);
            }
        }

        mod defer {
            use super::*;

            #[test]
            fn defer_of_a_durable_append_should_answer_now() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                write(&mut d, 5, None);
                let body = ReplyBody::Appended { matched: 5 };

                // WHEN
                let now = d.defer(1, body.clone(), 5, HardState::default());

                // THEN
                assert_eq!(now, Some(body));
            }

            #[test]
            fn defer_of_an_append_past_the_durable_entries_should_wait() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                write(&mut d, 6, None);

                // WHEN
                let now = d.defer(
                    1,
                    ReplyBody::Appended { matched: 6 },
                    5,
                    HardState::default(),
                );

                // THEN
                assert_eq!(now, None);
            }

            #[test]
            fn defer_of_a_grant_with_the_vote_not_durable_should_wait() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                write(&mut d, 0, Some(VOTED));

                // WHEN
                let now = d.defer(1, ReplyBody::Granted, 0, VOTED);

                // THEN
                assert_eq!(now, None);
            }

            #[test]
            fn defer_of_an_append_with_the_vote_not_durable_should_wait() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                write(&mut d, 0, Some(VOTED));

                // WHEN
                let now = d.defer(1, ReplyBody::Appended { matched: 0 }, 0, VOTED);

                // THEN
                assert_eq!(now, None);
            }

            #[test]
            fn defer_without_a_pending_job_should_answer_now() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);

                // WHEN
                let now = d.defer(1, ReplyBody::Granted, 0, VOTED);

                // THEN
                assert_eq!(now, Some(ReplyBody::Granted));
            }

            #[test]
            fn defer_of_a_refusal_should_answer_now() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                write(&mut d, 0, Some(VOTED));

                // WHEN
                let now = d.defer(1, ReplyBody::Refused, 0, VOTED);

                // THEN
                assert_eq!(now, Some(ReplyBody::Refused));
            }
        }

        mod persisted {
            use super::*;

            #[test]
            fn persisted_should_release_the_replies_of_the_durable_jobs_in_order() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                let mut log = log(10);
                write(&mut d, 6, None);
                d.defer(
                    1,
                    ReplyBody::Appended { matched: 6 },
                    0,
                    HardState::default(),
                );
                write(&mut d, 8, Some(VOTED));
                d.defer(2, ReplyBody::Granted, 6, VOTED);

                // WHEN
                let first = d.persisted(1, &mut log);
                let durable = log.durable;
                let second = d.persisted(2, &mut log);

                // THEN
                assert_eq!(first, [(1, ReplyBody::Appended { matched: 6 })]);
                assert_eq!(durable, 6);
                assert_eq!(second, [(2, ReplyBody::Granted)]);
                assert_eq!(log.durable, 8);
                assert_eq!(d.hard, VOTED);
            }

            #[test]
            fn persisted_should_cap_a_released_append_at_the_durable_entries() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                let mut log = log(10);
                write(&mut d, 6, None);
                d.defer(
                    1,
                    ReplyBody::Appended { matched: 9 },
                    0,
                    HardState::default(),
                );

                // WHEN
                let released = d.persisted(1, &mut log);

                // THEN
                assert_eq!(released, [(1, ReplyBody::Appended { matched: 6 })]);
            }

            #[test]
            fn persisted_should_not_pass_the_last_entry_of_the_log() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                let mut log = log(4);
                write(&mut d, 6, None);

                // WHEN
                d.persisted(1, &mut log);

                // THEN
                assert_eq!(log.durable, 4);
            }
        }

        mod fail {
            use super::*;

            #[test]
            fn fail_of_another_epoch_should_be_ignored() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                write(&mut d, 1, None);

                // WHEN
                let failed = d.fail(1, Some(VOTED));

                // THEN
                assert_eq!(failed, None);
                assert_eq!(d.hard, HardState::default());
            }

            #[test]
            fn fail_should_drop_the_jobs_and_fail_the_deferred_replies() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                let mut log = log(10);
                write(&mut d, 6, None);
                d.defer(
                    1,
                    ReplyBody::Appended { matched: 6 },
                    0,
                    HardState::default(),
                );

                // WHEN
                let failed = d.fail(0, Some(VOTED));

                // THEN
                assert_eq!(failed, Some(vec![1]));
                assert_eq!(d.hard, VOTED);
                assert_eq!(d.persisted(1, &mut log), []);
                assert_eq!(log.durable, 0);
                assert_eq!(
                    write(&mut d, 7, None),
                    Effect::Write {
                        job: 2,
                        epoch: 1,
                        ops: vec![]
                    }
                );
            }

            #[test]
            fn fail_without_a_recovered_state_should_keep_the_durable_vote() {
                // GIVEN
                let mut d = Durability::new(VOTED, 0);

                // WHEN
                let failed = d.fail(0, None);

                // THEN
                assert_eq!(failed, Some(vec![]));
                assert_eq!(d.hard, VOTED);
            }
        }

        mod commit {
            use super::*;

            #[test]
            fn commit_should_emit_the_durable_part_once() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 2);

                // WHEN
                let commits = [d.commit(8, 5), d.commit(8, 5), d.commit(1, 9)];

                // THEN
                assert_eq!(commits, [Some(5), None, None]);
            }
        }

        mod reset {
            use super::*;

            #[test]
            fn reset_should_move_the_emitted_commit_and_cap_the_jobs() {
                // GIVEN
                let mut d = Durability::new(HardState::default(), 0);
                let mut log = log(10);
                write(&mut d, 10, None);

                // WHEN
                d.reset(4);

                // THEN
                assert_eq!([d.commit(4, 10), d.commit(6, 10)], [None, Some(6)]);
                d.persisted(1, &mut log);
                assert_eq!(log.durable, 4);
            }
        }
    }
}
