//! A deterministic simulator of a whole cluster of raft instances, for tests.
//!
//! It runs the pure raft of every node with a model of the rest of a node, a FIFO disk writer, a
//! staging area, an applier over a stamped state machine and the reconciliation of the outcomes
//! the leader sends with its appends, on a virtual clock and network driven
//! by one seeded random generator: a run is reproducible from its profile and seed. A profile sets
//! the load and the faults: delayed, dropped and duplicated messages, partitions and blackholes,
//! crashes of the followers and of the leader, slow and failing disks, stalls, a short log that
//! forces snapshots, local apply faults that force resource resyncs and entries faulting on every
//! node that the leader gives up on.
//!
//! After every event it checks the safety invariants: one leader per term, log matching, leader
//! completeness, committed entries never change, state machine safety, the commit never goes back,
//! a proposal is never overwritten without being abandoned, and snapshots and chunks land at their
//! positions only. After the chaos it heals everything and checks that the cluster converges: one
//! leader, every follower caught up and applied, no fault left, identical state machines and no
//! proposal waiting.

use crate::cluster::applier::Applier;
use crate::cluster::applier::Task;
use crate::cluster::config::Config;
use crate::cluster::log_store::LogOp;
use crate::cluster::log_store::LogStore;
use crate::cluster::message::Body;
use crate::cluster::message::Chunk;
use crate::cluster::message::Entry;
use crate::cluster::message::LogId;
use crate::cluster::message::Message;
use crate::cluster::message::Outcomes;
use crate::cluster::message::Payload;
use crate::cluster::message::Reply;
use crate::cluster::message::ReplyBody;
use crate::cluster::message::SizedId;
use crate::cluster::raft::ControlKind;
use crate::cluster::raft::Effect;
use crate::cluster::raft::Input;
use crate::cluster::raft::Outbound;
use crate::cluster::raft::Raft;
use crate::cluster::raft::Role;
use crate::cluster::raft::StagedResource;
use crate::cluster::raft::StagedSnapshot;
use crate::cluster::raft::StreamError;
use crate::cluster::raft::Target;
use crate::cluster::reconciler::Kind;
use crate::cluster::reconciler::Reconciler;
use crate::cluster::state_machine::Access;
use crate::cluster::testing::TestLog;
use crate::cluster::writer::Recovered;
use agdb::AgdbSerialize;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::BinaryHeap;
use std::collections::VecDeque;
use std::time::Duration;
use std::time::Instant;

const MS: Duration = Duration::from_millis(1);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
const RESOURCES: u64 = 4;
const MAX_ENTRY: u64 = 64;

#[derive(Clone, Debug)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    pub(crate) fn chance(&mut self, p: f64) -> bool {
        p > 0.0 && (self.next() as f64 / u64::MAX as f64) < p
    }

    pub(crate) fn range(&mut self, (min, max): (u64, u64)) -> u64 {
        min + self.below(max - min + 1)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Profile {
    pub(crate) name: &'static str,
    pub(crate) nodes: u64,
    pub(crate) chaos: Duration,
    pub(crate) propose_every: (u64, u64),
    pub(crate) delay: (u64, u64),
    pub(crate) drop: f64,
    pub(crate) duplicate: f64,
    pub(crate) partition_every: Option<(u64, u64)>,
    pub(crate) partition_len: (u64, u64),
    pub(crate) blackhole: bool,
    pub(crate) crash_every: Option<(u64, u64)>,
    pub(crate) down_len: (u64, u64),
    pub(crate) crash_leader: bool,
    pub(crate) disk: (u64, u64),
    pub(crate) slow_disk: Option<(u64, (u64, u64))>,
    pub(crate) disk_fail: f64,
    pub(crate) max_log_entries: u64,
    pub(crate) stall_every: Option<(u64, u64)>,
    pub(crate) faults: f64,
    pub(crate) poison: f64,
    pub(crate) stage: (u64, u64),
    pub(crate) install: Option<(u64, u64)>,
    pub(crate) apply: (u64, u64),
    pub(crate) slow_apply: Option<(u64, (u64, u64))>,
    pub(crate) max_pending_bytes: u64,
}

impl Profile {
    pub(crate) const QUIET: Self = Self {
        name: "quiet",
        nodes: 3,
        chaos: Duration::from_secs(20),
        propose_every: (5, 20),
        delay: (1, 2),
        drop: 0.0,
        duplicate: 0.0,
        partition_every: None,
        partition_len: (0, 0),
        blackhole: false,
        crash_every: None,
        down_len: (0, 0),
        crash_leader: false,
        disk: (1, 2),
        slow_disk: None,
        disk_fail: 0.0,
        max_log_entries: 1000,
        stall_every: None,
        faults: 0.0,
        poison: 0.0,
        stage: (5, 30),
        install: None,
        apply: (0, 3),
        slow_apply: None,
        max_pending_bytes: 64 * 1024 * 1024,
    };

    pub(crate) const CALM: Self = Self {
        name: "calm",
        delay: (1, 10),
        drop: 0.005,
        disk: (1, 5),
        ..Self::QUIET
    };

    pub(crate) const NETWORK: Self = Self {
        name: "network",
        delay: (1, 60),
        drop: 0.05,
        duplicate: 0.05,
        ..Self::QUIET
    };

    pub(crate) const PARTITIONS: Self = Self {
        name: "partitions",
        partition_every: Some((500, 2000)),
        partition_len: (100, 800),
        ..Self::QUIET
    };

    pub(crate) const LONG_PARTITIONS: Self = Self {
        name: "long_partitions",
        partition_every: Some((1000, 3000)),
        partition_len: (1000, 4000),
        blackhole: true,
        ..Self::QUIET
    };

    pub(crate) const CRASHES: Self = Self {
        name: "crashes",
        crash_every: Some((500, 2000)),
        down_len: (100, 1500),
        ..Self::QUIET
    };

    pub(crate) const LEADER_CHURN: Self = Self {
        name: "leader_churn",
        crash_every: Some((400, 1200)),
        down_len: (50, 600),
        crash_leader: true,
        ..Self::QUIET
    };

    pub(crate) const LAGGING_PRUNE: Self = Self {
        name: "lagging_prune",
        max_log_entries: 8,
        crash_every: Some((800, 2000)),
        down_len: (500, 2500),
        partition_every: Some((1000, 3000)),
        partition_len: (500, 2000),
        ..Self::QUIET
    };

    pub(crate) const SLOW_FOLLOWER: Self = Self {
        name: "slow_follower",
        slow_disk: Some((2, (50, 250))),
        ..Self::QUIET
    };

    pub(crate) const FLAKY_LINKS: Self = Self {
        name: "flaky_links",
        delay: (1, 30),
        drop: 0.2,
        duplicate: 0.1,
        ..Self::QUIET
    };

    pub(crate) const DISK_FAILURES: Self = Self {
        name: "disk_failures",
        disk_fail: 0.02,
        ..Self::QUIET
    };

    pub(crate) const STALLS: Self = Self {
        name: "stalls",
        stall_every: Some((800, 3000)),
        ..Self::QUIET
    };

    pub(crate) const BUSY: Self = Self {
        name: "busy",
        propose_every: (0, 2),
        delay: (1, 10),
        disk: (1, 8),
        ..Self::QUIET
    };

    pub(crate) const EXEC_FAULTS: Self = Self {
        name: "exec_faults",
        faults: 0.01,
        ..Self::QUIET
    };

    pub(crate) const LONE_FAULTS: Self = Self {
        name: "lone_faults",
        nodes: 1,
        faults: 0.5,
        ..Self::QUIET
    };

    pub(crate) const SHARED_FAULTS: Self = Self {
        name: "shared_faults",
        poison: 0.003,
        ..Self::QUIET
    };

    pub(crate) const RESYNC_UNDER_LOAD: Self = Self {
        name: "resync_under_load",
        faults: 0.02,
        max_log_entries: 8,
        propose_every: (1, 4),
        crash_every: Some((1000, 3000)),
        down_len: (200, 1500),
        ..Self::QUIET
    };

    pub(crate) const SLOW_STAGING: Self = Self {
        name: "slow_staging",
        max_log_entries: 8,
        propose_every: (1, 4),
        crash_every: Some((3000, 6000)),
        down_len: (3500, 4500),
        stage: (1000, 2000),
        ..Self::QUIET
    };

    pub(crate) const LONG_DOWN: Self = Self {
        name: "long_down",
        max_log_entries: 8,
        crash_every: Some((3000, 5000)),
        down_len: (8000, 12000),
        ..Self::QUIET
    };

    pub(crate) const SLOW_INSTALL: Self = Self {
        name: "slow_install",
        faults: 0.01,
        install: Some((700, 1200)),
        ..Self::QUIET
    };

    pub(crate) const SLOW_APPLY: Self = Self {
        name: "slow_apply",
        propose_every: (1, 4),
        slow_apply: Some((2, (5, 15))),
        max_pending_bytes: 256,
        ..Self::QUIET
    };

    pub(crate) const FIVE_NODES: Self = Self {
        name: "five_nodes",
        nodes: 5,
        delay: (1, 30),
        drop: 0.02,
        crash_every: Some((800, 2500)),
        down_len: (100, 1500),
        partition_every: Some((1000, 3000)),
        partition_len: (200, 1500),
        ..Self::QUIET
    };

    pub(crate) const EVERYTHING: Self = Self {
        name: "everything",
        nodes: 5,
        delay: (1, 50),
        drop: 0.05,
        duplicate: 0.05,
        partition_every: Some((800, 2500)),
        partition_len: (100, 2000),
        crash_every: Some((800, 2500)),
        down_len: (100, 2000),
        disk: (1, 20),
        slow_disk: Some((4, (20, 200))),
        disk_fail: 0.005,
        max_log_entries: 16,
        stall_every: Some((2000, 5000)),
        faults: 0.005,
        ..Self::QUIET
    };
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Event {
    Deliver {
        to: u64,
        from: u64,
        incarnation: u64,
        request: u64,
    },
    Answer {
        to: u64,
        incarnation: u64,
        request: u64,
    },
    StreamTimeout {
        node: u64,
        incarnation: u64,
        peer: u64,
        request: u64,
    },
    Tick {
        node: u64,
        incarnation: u64,
        generation: u64,
    },
    Disk {
        node: u64,
        incarnation: u64,
    },
    Staged {
        node: u64,
        incarnation: u64,
    },
    Task {
        node: u64,
        incarnation: u64,
        task: u64,
    },
    Fetch {
        node: u64,
        incarnation: u64,
        fetch: u64,
    },
    FetchEnded {
        node: u64,
        incarnation: u64,
        fetch: u64,
    },
    Propose,
    Crash,
    Restart {
        node: u64,
    },
    Partition,
    Heal,
    Stall,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Scheduled {
    at: Duration,
    seq: u64,
    event: Event,
}

#[derive(Clone, Debug)]
enum NetworkRequest {
    Stream {
        message: Message<u64, u64>,
    },
    Control {
        kind: ControlKind,
        message: Message<u64, u64>,
    },
}

#[derive(Clone, Debug)]
struct InFlightRequest {
    from: u64,
    from_incarnation: u64,
    to: u64,
    request: NetworkRequest,
    reply: Option<Result<Reply<u64>, StreamError>>,
}

#[derive(Clone, Debug)]
struct SimulatedFetch {
    peer: u64,
    target: Target<u64>,
    offset: u64,
    sent: Option<u64>,
}

#[derive(Debug)]
enum DiskItem {
    Job {
        job: u64,
        epoch: u64,
        ops: Vec<LogOp<u64, u64>>,
    },
    Install {
        snapshot: u64,
        last: LogId,
    },
    InstallResource {
        transfer: u64,
        resource: u64,
        admitted: u64,
    },
}

#[derive(Debug)]
enum StageItem {
    Snapshot { at: u64 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SimulatedMachine {
    pub(crate) resources: BTreeMap<u64, (u64, Vec<(u64, u64)>)>,
}

impl SimulatedMachine {
    fn stamp(&self, resource: u64) -> u64 {
        self.resources.get(&resource).map_or(0, |r| r.0)
    }
}

struct SimulatedNode {
    raft: Option<Raft<u64, u64>>,
    log: TestLog<u64, u64>,
    accepted: BTreeMap<u64, Entry<u64, u64>>,
    accepted_first: LogId,
    disk: VecDeque<DiskItem>,
    disk_busy: bool,
    stage: VecDeque<StageItem>,
    stage_busy: bool,
    machine: SimulatedMachine,
    applier: Applier<u64, u64>,
    taken: BTreeSet<u64>,
    reconciler: Reconciler<u64>,
    tasks: BTreeMap<u64, Task<u64, u64>>,
    next_task: u64,
    commit: u64,
    pending: BTreeMap<u64, u64>,
    incarnation: u64,
    generation: u64,
    deadline: Option<Duration>,
    streams: BTreeMap<u64, u64>,
    stall_until: Duration,
    chunks: BTreeMap<u64, Vec<u8>>,
    files: BTreeSet<u64>,
    fetches: BTreeMap<u64, SimulatedFetch>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Metrics {
    pub(crate) elections: u64,
    pub(crate) terms: u64,
    pub(crate) appends: u64,
    pub(crate) timeouts: u64,
    pub(crate) snapshots: u64,
    pub(crate) resyncs: u64,
    pub(crate) proposed: u64,
    pub(crate) applied: u64,
    pub(crate) refused: u64,
    pub(crate) abandoned: u64,
    pub(crate) given_up: u64,
    pub(crate) events: u64,
    pub(crate) faults: u64,
    pub(crate) stages: u64,
    pub(crate) wasted: u64,
}

#[derive(Clone, Debug)]
struct Proposal {
    node: u64,
    incarnation: u64,
    index: Option<u64>,
    data: u64,
}

pub(crate) struct RaftSimulator {
    profile: Profile,
    rng: Rng,
    base: Instant,
    now: Duration,
    seq: u64,
    queue: BinaryHeap<Reverse<Scheduled>>,
    nodes: Vec<SimulatedNode>,
    requests: BTreeMap<u64, InFlightRequest>,
    fetched: BTreeMap<u64, (u64, u64)>,
    next_request: u64,
    cut: BTreeSet<(u64, u64)>,
    leaders: BTreeMap<u64, u64>,
    committed: BTreeMap<u64, (u64, u64)>,
    commit_terms: BTreeMap<u64, u64>,
    applied: BTreeMap<u64, u64>,
    poisoned: BTreeMap<u64, bool>,
    proposals: BTreeMap<u64, Proposal>,
    next_data: u64,
    snapshots: BTreeMap<u64, (u64, SimulatedMachine)>,
    staged_resources: BTreeMap<u64, (u64, Vec<(u64, u64)>)>,
    next_snapshot: u64,
    chaos_until: Duration,
    pub(crate) metrics: Metrics,
    trace: VecDeque<String>,
}

impl RaftSimulator {
    pub(crate) fn new(profile: Profile, seed: u64) -> Self {
        let base = Instant::now();
        let mut sim = Self {
            rng: Rng::new(seed),
            base,
            now: Duration::ZERO,
            seq: 0,
            queue: BinaryHeap::new(),
            nodes: vec![],
            requests: BTreeMap::new(),
            fetched: BTreeMap::new(),
            next_request: 0,
            cut: BTreeSet::new(),
            leaders: BTreeMap::new(),
            committed: BTreeMap::new(),
            commit_terms: BTreeMap::new(),
            applied: BTreeMap::new(),
            poisoned: BTreeMap::new(),
            proposals: BTreeMap::new(),
            next_data: 0,
            snapshots: BTreeMap::new(),
            staged_resources: BTreeMap::new(),
            next_snapshot: 0,
            chaos_until: profile.chaos,
            metrics: Metrics::default(),
            trace: VecDeque::new(),
            profile,
        };

        for index in 0..sim.profile.nodes {
            let log = TestLog::new();
            sim.nodes.push(SimulatedNode {
                raft: None,
                log,
                accepted: BTreeMap::new(),
                accepted_first: LogId::default(),
                disk: VecDeque::new(),
                disk_busy: false,
                stage: VecDeque::new(),
                stage_busy: false,
                machine: SimulatedMachine::default(),
                applier: Applier::new(0),
                taken: BTreeSet::new(),
                reconciler: Reconciler::new(0, 1),
                tasks: BTreeMap::new(),
                next_task: 0,
                commit: 0,
                pending: BTreeMap::new(),
                incarnation: 0,
                generation: 0,
                deadline: None,
                streams: BTreeMap::new(),
                stall_until: Duration::ZERO,
                chunks: BTreeMap::new(),
                files: BTreeSet::new(),
                fetches: BTreeMap::new(),
            });
            sim.start(index);
        }

        sim.schedule_in(sim.profile.propose_every, Event::Propose);

        if let Some(every) = sim.profile.crash_every {
            sim.schedule_in(every, Event::Crash);
        }

        if let Some(every) = sim.profile.partition_every {
            sim.schedule_in(every, Event::Partition);
        }

        if let Some(every) = sim.profile.stall_every {
            sim.schedule_in(every, Event::Stall);
        }

        sim
    }

    fn config(&self, index: u64) -> Config {
        let mut config = Config::new(index, self.profile.nodes, 7);
        config.heartbeat_interval = 100 * MS;
        config.term_timeout = 300 * MS;
        config.election_factor = 100 * MS;
        config.rpc_timeout = 200 * MS;
        config.hold_timeout = 3000 * MS;
        config.max_log_entries = self.profile.max_log_entries;
        config.max_pending_bytes = self.profile.max_pending_bytes;
        config.chunk_size = 4;
        config
    }

    fn chaotic(&self) -> bool {
        self.now < self.chaos_until
    }

    fn instant(&self) -> Instant {
        self.base + self.now
    }

    fn log(&mut self, line: String) {
        if self.trace.len() == 400 {
            self.trace.pop_front();
        }

        self.trace.push_back(format!("{:>8?} {line}", self.now));
    }

    fn fail(&self, what: String) -> ! {
        let trace: Vec<&String> = self.trace.iter().collect();
        panic!(
            "{} (profile {}, at {:?})\n{}",
            what,
            self.profile.name,
            self.now,
            trace
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    fn schedule(&mut self, at: Duration, event: Event) {
        self.seq += 1;
        self.queue.push(Reverse(Scheduled {
            at,
            seq: self.seq,
            event,
        }));
    }

    fn schedule_in(&mut self, range: (u64, u64), event: Event) {
        let at = self.now + ms(self.rng.range(range));
        self.schedule(at, event);
    }

    fn start(&mut self, index: u64) {
        let config = self.config(index);
        let node = &mut self.nodes[index as usize];
        let state = node.log.state().expect("state");
        let entries = node
            .log
            .entries(state.first.index + 1, u64::MAX, u64::MAX)
            .unwrap_or_default();
        let ids: Vec<SizedId> = entries.iter().map(Entry::sized_id).collect();
        node.accepted = entries.into_iter().map(|e| (e.index, e)).collect();
        node.accepted_first = state.first;
        node.disk.clear();
        node.disk_busy = false;
        node.stage.clear();
        node.stage_busy = false;
        node.applier = Applier::new(state.first.index);
        node.taken.clear();
        node.reconciler = Reconciler::new(state.first.index, config.max_log_entries as usize);
        node.tasks.clear();
        node.commit = 0;
        node.pending.clear();
        node.streams.clear();
        node.chunks.clear();
        node.files.clear();
        node.fetches.clear();
        node.deadline = None;
        node.incarnation += 1;
        let now = self.base + self.now;
        node.raft = Some(Raft::new(config, state, &ids, now));
        self.reschedule(index);
    }

    fn up(&self, index: u64) -> bool {
        self.nodes[index as usize].raft.is_some()
    }

    fn reachable(&self, from: u64, to: u64) -> bool {
        self.up(to) && !self.cut.contains(&(from.min(to), from.max(to)))
    }

    fn raft(&self, index: u64) -> &Raft<u64, u64> {
        self.nodes[index as usize].raft.as_ref().expect("up")
    }

    fn reschedule(&mut self, index: u64) {
        let deadline = self
            .raft(index)
            .next_deadline()
            .map(|d| d.saturating_duration_since(self.base).max(self.now + MS));
        let node = &mut self.nodes[index as usize];

        if deadline != node.deadline {
            node.deadline = deadline;
            node.generation += 1;

            if let Some(at) = deadline {
                let event = Event::Tick {
                    node: index,
                    incarnation: node.incarnation,
                    generation: node.generation,
                };
                self.schedule(at, event);
            }
        }
    }

    fn step(&mut self, index: u64, input: Input<u64, u64>) {
        let now = self.instant();
        let mut out = vec![];
        let raft = self.nodes[index as usize].raft.as_mut().expect("up");
        let before = (raft.status().role, raft.status().term);
        raft.step(now, input, &mut out);
        let after = (raft.status().role, raft.status().term);

        if before != after {
            self.log(format!("n{index} {:?} -> {:?}", before, after));

            if after.0 == Role::Leader {
                self.metrics.elections += 1;
                self.became_leader(index);
            }
        }

        for effect in out {
            self.effect(index, effect);
        }

        self.check_node(index);
        self.reschedule(index);
    }

    fn became_leader(&mut self, index: u64) {
        let term = self.raft(index).status().term;

        if let Some(other) = self.leaders.insert(term, index)
            && other != index
        {
            self.fail(format!(
                "election safety: n{other} and n{index} lead term {term}"
            ));
        }

        self.metrics.terms = self.metrics.terms.max(term);
        let node = &self.nodes[index as usize];

        for (i, (entry_term, _)) in &self.committed {
            if *i <= node.accepted_first.index || self.commit_terms[i] >= term {
                continue;
            }

            if node.accepted.get(i).map(|e| e.term) != Some(*entry_term) {
                self.fail(format!("leader completeness: n{index} lacks committed {i}"));
            }
        }
    }

    fn effect(&mut self, index: u64, effect: Effect<u64, u64>) {
        let incarnation = self.nodes[index as usize].incarnation;

        match effect {
            Effect::Write { job, epoch, ops } => {
                let node = &mut self.nodes[index as usize];

                for op in &ops {
                    match op {
                        LogOp::Hard(_) | LogOp::Reset { .. } => {}
                        LogOp::Truncate { after } => {
                            node.accepted.split_off(&(after + 1));
                        }
                        LogOp::Append(entries) => {
                            for e in entries {
                                node.accepted.insert(e.index, e.clone());
                            }
                        }
                        LogOp::Prune { to } => {
                            node.accepted = node.accepted.split_off(&(to.index + 1));
                            node.accepted_first = *to;
                        }
                    }
                }

                match node.disk.back_mut() {
                    Some(DiskItem::Job {
                        job: last,
                        epoch: queued,
                        ops: batch,
                    }) if *queued == epoch => {
                        batch.extend(ops);
                        *last = job;
                    }
                    _ => node.disk.push_back(DiskItem::Job { job, epoch, ops }),
                }

                self.kick_disk(index);
            }
            Effect::Send { peer, outbound } => self.send_stream(index, peer, outbound),
            Effect::Control {
                peer,
                kind,
                message,
            } => {
                self.next_request += 1;
                let request = self.next_request;
                self.requests.insert(
                    request,
                    InFlightRequest {
                        from: index,
                        from_incarnation: incarnation,
                        to: peer,
                        request: NetworkRequest::Control { kind, message },
                        reply: None,
                    },
                );
                self.transmit(index, peer, request);
            }
            Effect::Reply { id, mut reply } => {
                reply.reconciled = self.nodes[index as usize].reconciler.reconciled();

                if let Some((node, fetch)) = self.fetched.remove(&id) {
                    self.fetch_replied(node, fetch, &reply.body);
                    return;
                }

                if let Some(request) = self.requests.get_mut(&id) {
                    request.reply = Some(Ok(reply));
                    let (to, from) = (request.from, request.to);

                    if self.reachable(from, to)
                        && !(self.chaotic() && self.rng.chance(self.profile.drop))
                    {
                        let to_incarnation = self.nodes[to as usize].incarnation;
                        let delay = self.rng.range(self.profile.delay);
                        self.schedule(
                            self.now + ms(delay),
                            Event::Answer {
                                to,
                                incarnation: to_incarnation,
                                request: id,
                            },
                        );
                    }
                }
            }
            Effect::Proposed { id, index: at } => {
                self.proposals.get_mut(&id).expect("proposal").index = Some(at);
                self.nodes[index as usize].pending.insert(at, id);
            }
            Effect::Refused { id, .. } => {
                self.metrics.refused += 1;
                self.proposals.remove(&id);
            }
            Effect::Commit { index: commit } => self.commit(index, commit),
            Effect::Abandon { after } => {
                let node = &mut self.nodes[index as usize];
                let abandoned = node.pending.split_off(&(after + 1));

                for id in abandoned.values() {
                    self.metrics.abandoned += 1;
                    self.proposals.remove(id);
                }
            }
            Effect::StoreChunk { id, target, chunk } => {
                let Chunk { offset, data, .. } = chunk;
                let node = &mut self.nodes[index as usize];
                node.files.insert(target.id());
                let file = node.chunks.entry(target.id()).or_default();

                if offset == 0 {
                    file.clear();
                }

                let stored = file.len() as u64;
                file.extend(data);

                if stored != offset {
                    self.fail(format!(
                        "n{index} stores a chunk at {offset} of {stored} stored bytes"
                    ));
                }

                self.step(
                    index,
                    Input::ChunkStored {
                        id,
                        target,
                        ok: true,
                    },
                );
            }
            Effect::StageSnapshot { upto } => {
                self.metrics.stages += 1;
                let node = &mut self.nodes[index as usize];
                let at = node.applier.watermark().min(upto);
                node.stage.push_back(StageItem::Snapshot { at });
                self.kick_stage(index);
            }
            Effect::StageResource { resource, since } => {
                match self.nodes[index as usize].applier.stage(resource, since) {
                    Some(tasks) => self.run_tasks(index, tasks),
                    None => self.step(
                        index,
                        Input::ResourceStaged {
                            resource,
                            staged: None,
                        },
                    ),
                }
            }
            Effect::Install { meta } => {
                let node = &mut self.nodes[index as usize];
                node.applier.pause();
                node.disk.push_back(DiskItem::Install {
                    snapshot: meta.id,
                    last: meta.last,
                });
                self.kick_disk(index);
            }
            Effect::InstallResource { meta } => {
                let node = &mut self.nodes[index as usize];
                node.disk.push_back(DiskItem::InstallResource {
                    transfer: meta.id,
                    resource: meta.resource,
                    admitted: meta.admitted,
                });
                self.kick_disk(index);
            }
            Effect::RemoveStaged { id } => self.remove_file(index, id),
            Effect::Fetch {
                fetch,
                peer,
                target,
                offset,
            } => {
                self.nodes[index as usize].fetches.insert(
                    fetch,
                    SimulatedFetch {
                        peer,
                        target,
                        offset,
                        sent: None,
                    },
                );
                self.schedule_in(
                    self.profile.delay,
                    Event::Fetch {
                        node: index,
                        incarnation,
                        fetch,
                    },
                );
            }
            Effect::CancelFetch { fetch } => {
                if self.nodes[index as usize].fetches.remove(&fetch).is_some() {
                    self.end_fetch(index, fetch);
                }
            }
            Effect::AbandonFaults {
                index: at,
                resources,
                snapshot,
            } => {
                self.nodes[index as usize].taken.insert(at);
                let tasks = self.nodes[index as usize]
                    .applier
                    .abandon(&resources, snapshot);
                self.run_tasks(index, tasks);
                self.admit(index);
            }
        }
    }

    fn remove_file(&mut self, index: u64, id: u64) {
        let node = &mut self.nodes[index as usize];
        node.files.remove(&id);
        node.chunks.remove(&id);
    }

    fn send_stream(&mut self, index: u64, peer: u64, outbound: Outbound<u64>) {
        let node = &self.nodes[index as usize];
        let incarnation = node.incarnation;
        let (term, body) = match outbound {
            Outbound::Append {
                term,
                prev,
                from,
                to,
                commit,
                max,
            } => {
                if from <= node.accepted_first.index && from <= to {
                    self.fail(format!(
                        "n{index} streams {from}..={to} pruned to {:?}",
                        node.accepted_first
                    ));
                }

                let mut size = 0;
                let entries: Vec<Entry<u64, u64>> = node
                    .accepted
                    .range(from..(to + 1).max(from))
                    .take(64)
                    .enumerate()
                    .take_while(|(i, (_, e))| {
                        size += e.serialized_size();
                        *i == 0 || size <= max
                    })
                    .map(|(_, (_, e))| e.clone())
                    .collect();
                let view = self.raft(index).view();
                let node = &mut self.nodes[index as usize];
                let outcomes = node.reconciler.report(peer, node.applier.watermark());
                self.metrics.appends += 1;
                (
                    term,
                    Body::Append {
                        prev,
                        entries,
                        commit,
                        outcomes,
                        view,
                    },
                )
            }
            Outbound::Offer { term, target } => match target {
                Target::Snapshot(meta) => (term, Body::Snapshot { meta }),
                Target::Resource(meta) => (term, Body::Resource { meta }),
            },
        };

        self.next_request += 1;
        let request = self.next_request;
        let message = Message {
            hash: 7,
            from: index,
            to: peer,
            term,
            body,
        };
        self.requests.insert(
            request,
            InFlightRequest {
                from: index,
                from_incarnation: incarnation,
                to: peer,
                request: NetworkRequest::Stream { message },
                reply: None,
            },
        );
        self.nodes[index as usize].streams.insert(peer, request);
        let timeout = self.config(index).rpc_timeout;
        self.schedule(
            self.now + timeout,
            Event::StreamTimeout {
                node: index,
                incarnation,
                peer,
                request,
            },
        );
        self.transmit(index, peer, request);
    }

    fn end_fetch(&mut self, index: u64, fetch: u64) {
        let incarnation = self.nodes[index as usize].incarnation;
        self.schedule_in(
            self.profile.delay,
            Event::FetchEnded {
                node: index,
                incarnation,
                fetch,
            },
        );
    }

    fn fetch_chunk(&mut self, index: u64, fetch: u64) {
        let Some(state) = self.nodes[index as usize].fetches.get(&fetch).cloned() else {
            return;
        };
        let peer = &self.nodes[state.peer as usize];
        let stalled = peer.stall_until.saturating_sub(self.now);
        let idle = self.config(index).rpc_timeout;

        if stalled > Duration::ZERO && stalled <= idle {
            let at = peer.stall_until;
            let incarnation = self.nodes[index as usize].incarnation;
            self.schedule(
                at,
                Event::Fetch {
                    node: index,
                    incarnation,
                    fetch,
                },
            );
            return;
        }

        let size = match &state.target {
            Target::Snapshot(meta) => meta.size,
            Target::Resource(meta) => meta.size,
        };
        let lost = stalled > idle
            || !self.reachable(index, state.peer)
            || !self.nodes[state.peer as usize]
                .files
                .contains(&state.target.id())
            || state.offset >= size
            || (self.chaotic() && self.rng.chance(self.profile.drop));

        if lost {
            self.nodes[index as usize].fetches.remove(&fetch);
            self.end_fetch(index, fetch);
            return;
        }

        let (byte, snapshot) = match &state.target {
            Target::Snapshot(_) => (7, true),
            Target::Resource(_) => (3, false),
        };

        if state.offset == 0 {
            if snapshot {
                self.metrics.snapshots += 1;
            } else {
                self.metrics.resyncs += 1;
            }
        }

        let len = 4.min(size - state.offset);
        self.nodes[index as usize]
            .fetches
            .get_mut(&fetch)
            .expect("fetch")
            .sent = Some(state.offset + len);
        self.next_request += 1;
        let id = self.next_request;
        self.fetched.insert(id, (index, fetch));
        self.log(format!(
            "fetch {fetch} n{index}<-n{} {}+{len}",
            state.peer, state.offset
        ));
        self.step(
            index,
            Input::Fetched {
                id,
                fetch,
                chunk: Chunk {
                    offset: state.offset,
                    data: vec![byte; len as usize],
                    crc: 0,
                },
            },
        );
    }

    fn fetch_replied(&mut self, index: u64, fetch: u64, body: &ReplyBody) {
        let node = &mut self.nodes[index as usize];
        let incarnation = node.incarnation;
        let Some(state) = node.fetches.get_mut(&fetch) else {
            return;
        };

        match (body, state.sent) {
            (ReplyBody::Received { offset }, Some(end)) if *offset == end => {
                state.offset = end;
                state.sent = None;
                self.schedule_in(
                    self.profile.delay,
                    Event::Fetch {
                        node: index,
                        incarnation,
                        fetch,
                    },
                );
            }
            _ => {
                node.fetches.remove(&fetch);
                self.end_fetch(index, fetch);
            }
        }
    }

    fn transmit(&mut self, from: u64, to: u64, request: u64) {
        let delay = self.rng.range(self.profile.delay);

        if !self.reachable(from, to) {
            if !self.profile.blackhole {
                let incarnation = self.nodes[from as usize].incarnation;
                self.requests.get_mut(&request).expect("request").reply =
                    Some(Err(StreamError::Unreachable("cut".to_string())));
                self.schedule(
                    self.now + ms(delay),
                    Event::Answer {
                        to: from,
                        incarnation,
                        request,
                    },
                );
            }

            return;
        }

        if self.chaotic() && self.rng.chance(self.profile.drop) {
            return;
        }

        let incarnation = self.nodes[to as usize].incarnation;
        self.schedule(
            self.now + ms(delay),
            Event::Deliver {
                to,
                from,
                incarnation,
                request,
            },
        );

        if self.chaotic() && self.rng.chance(self.profile.duplicate) {
            let extra = self.rng.range(self.profile.delay) * 3;
            self.schedule(
                self.now + ms(extra),
                Event::Deliver {
                    to,
                    from,
                    incarnation,
                    request,
                },
            );
        }
    }

    fn kick_disk(&mut self, index: u64) {
        let node = &mut self.nodes[index as usize];

        if node.disk_busy || node.disk.is_empty() {
            return;
        }

        node.disk_busy = true;
        let incarnation = node.incarnation;
        let install = matches!(
            node.disk.front(),
            Some(DiskItem::Install { .. } | DiskItem::InstallResource { .. })
        );
        let range = match (self.profile.install, self.profile.slow_disk) {
            (Some(range), _) if install => range,
            (_, Some((slow, range))) if slow == index && self.chaotic() => range,
            _ => self.profile.disk,
        };
        self.schedule_in(
            range,
            Event::Disk {
                node: index,
                incarnation,
            },
        );
    }

    fn disk(&mut self, index: u64) {
        self.nodes[index as usize].disk_busy = false;
        let item = self.nodes[index as usize].disk.pop_front().expect("queued");

        match item {
            DiskItem::Job {
                job: last,
                epoch,
                ops,
            } => {
                let fail = self.now < self.chaos_until && self.rng.chance(self.profile.disk_fail);
                let node = &mut self.nodes[index as usize];
                node.log.set_failing(fail);
                let result = node.log.write(&ops);
                node.log.set_failing(false);

                match result {
                    Ok(()) => self.step(index, Input::Persisted { job: last }),
                    Err(error) => {
                        self.log(format!("n{index} write failed {error:?}"));
                        let node = &mut self.nodes[index as usize];
                        node.disk.retain(
                            |item| !matches!(item, DiskItem::Job { epoch: e, .. } if *e == epoch),
                        );
                        let state = node.log.state().expect("state");
                        let entries = node
                            .log
                            .entries(state.first.index + 1, u64::MAX, u64::MAX)
                            .unwrap_or_default();
                        let ids: Vec<SizedId> = entries.iter().map(Entry::sized_id).collect();
                        node.accepted = entries.into_iter().map(|e| (e.index, e)).collect();
                        node.accepted_first = state.first;
                        self.step(
                            index,
                            Input::WriteFailed {
                                epoch,
                                recovered: Some(Recovered { state, ids }),
                            },
                        );
                    }
                }
            }
            DiskItem::Install { snapshot, last } => {
                if !self.nodes[index as usize].applier.is_idle() {
                    let node = &mut self.nodes[index as usize];
                    node.disk.push_front(DiskItem::Install { snapshot, last });
                    self.kick_disk(index);
                    return;
                }

                let (at, machine) = self.snapshots[&snapshot].clone();
                let node = &mut self.nodes[index as usize];

                if at != last.index {
                    self.fail(format!("snapshot {snapshot} at {at} installed as {last:?}"));
                }

                node.log.write(&[LogOp::Reset { to: last }]).expect("reset");
                node.files.remove(&snapshot);
                node.chunks.remove(&snapshot);
                node.accepted.clear();
                node.accepted_first = last;
                node.machine = machine;
                let dropped_stages = node.applier.reset(last.index);
                node.reconciler.reset(last.index);
                node.taken = node.taken.split_off(&(last.index + 1));
                let resumed = node.applier.resume();
                let resolved = node.pending.split_off(&(last.index + 1));
                let dropped = std::mem::replace(&mut node.pending, resolved);

                for id in dropped.values() {
                    self.proposals.remove(id);
                }

                let node = &mut self.nodes[index as usize];
                node.commit = node.commit.max(last.index);
                self.log(format!("n{index} installed {last:?}"));

                for resource in dropped_stages {
                    self.step(
                        index,
                        Input::ResourceStaged {
                            resource,
                            staged: None,
                        },
                    );
                }

                self.run_tasks(index, resumed);
                self.step(index, Input::Installed { last: Some(last) });
                self.admit(index);
            }
            DiskItem::InstallResource {
                transfer,
                resource,
                admitted,
            } => {
                let (stamp, entries) = self.staged_resources[&transfer].clone();
                self.remove_file(index, transfer);
                let node = &mut self.nodes[index as usize];
                node.machine.resources.insert(resource, (stamp, entries));
                node.machine
                    .resources
                    .retain(|_, (stamp, entries)| *stamp != 0 || !entries.is_empty());
                let tasks = node.applier.installed(&resource, admitted, stamp);
                let ok = !node.applier.is_faulted(&resource);
                self.log(format!(
                    "n{index} installed r{resource} at {stamp} admitted {admitted} (resolved {ok})"
                ));
                self.step(index, Input::ResourceInstalled { resource, ok });
                self.run_tasks(index, tasks);
                self.admit(index);
            }
        }

        self.kick_disk(index);
    }

    fn kick_stage(&mut self, index: u64) {
        let node = &mut self.nodes[index as usize];

        if node.stage_busy || node.stage.is_empty() {
            return;
        }

        node.stage_busy = true;
        let incarnation = node.incarnation;
        self.schedule_in(
            self.profile.stage,
            Event::Staged {
                node: index,
                incarnation,
            },
        );
    }

    fn staged(&mut self, index: u64) {
        self.nodes[index as usize].stage_busy = false;
        let StageItem::Snapshot { at } = self.nodes[index as usize]
            .stage
            .pop_front()
            .expect("queued");

        self.next_snapshot += 1;
        let id = self.next_snapshot;
        let node = &mut self.nodes[index as usize];
        node.files.insert(id);
        self.snapshots.insert(id, (at, node.machine.clone()));
        self.step(
            index,
            Input::SnapshotStaged {
                staged: Some(StagedSnapshot {
                    id,
                    index: at,
                    size: 10,
                }),
            },
        );

        self.metrics.wasted += u64::from(!self.nodes[index as usize].files.contains(&id));

        self.kick_stage(index);
    }

    fn commit(&mut self, index: u64, commit: u64) {
        let previous = self.nodes[index as usize].commit;

        if commit < previous {
            self.fail(format!(
                "commit went back on n{index}: {previous} -> {commit}"
            ));
        }

        self.nodes[index as usize].commit = commit;
        self.admit(index);
    }

    fn admit(&mut self, index: u64) {
        let term = self.raft(index).status().term;
        let node = &mut self.nodes[index as usize];
        let room = self
            .profile
            .max_pending_bytes
            .saturating_sub(node.applier.held());

        if room == 0 {
            return;
        }

        let entries = node
            .log
            .entries(node.applier.admitted() + 1, node.commit, room)
            .unwrap_or_default();
        let mut tasks = vec![];

        for entry in entries {
            let base = match &entry.payload {
                Payload::Noop => u64::MAX,
                Payload::Data(d) => *d,
            };
            let payload = entry.abandons.iter().fold(base, |key, a| {
                a.resources.iter().fold(
                    key.wrapping_mul(31)
                        .wrapping_add(a.index << 2 | a.origin << 1 | u64::from(a.snapshot)),
                    |key, r| key.wrapping_mul(31).wrapping_add(*r),
                )
            });

            match self.committed.get(&entry.index) {
                Some(&(term, data)) if (term, data) != (entry.term, payload) => self.fail(format!(
                    "committed {} differs on n{index}: {:?} vs {:?}",
                    entry.index,
                    (term, data),
                    (entry.term, payload)
                )),
                _ => {
                    self.committed.insert(entry.index, (entry.term, payload));
                }
            }

            let known = self.commit_terms.entry(entry.index).or_insert(term);
            *known = (*known).min(term);
            let size = entry.serialized_size();
            let admitted = match entry.payload {
                Payload::Noop => None,
                Payload::Data(d) => Some((
                    Access::Resources {
                        read: vec![],
                        write: vec![d % RESOURCES],
                    },
                    d,
                )),
            };
            let applier = &mut self.nodes[index as usize].applier;
            tasks.extend(applier.admit(entry.index, size, admitted));

            let taken = self.nodes[index as usize].taken.remove(&entry.index);

            for a in entry.abandons.iter().filter(|_| !taken) {
                let node = &mut self.nodes[index as usize];
                let resources: Vec<u64> = a
                    .resources
                    .iter()
                    .copied()
                    .filter(|r| node.machine.stamp(*r) <= entry.index)
                    .collect();

                if a.snapshot {
                    node.applier.diverge(vec![]);
                }

                if !resources.is_empty() {
                    node.applier.diverge(resources);
                }

                self.log(format!(
                    "n{index} takes the abandon of {:?} at {} (snapshot {}) from n{}",
                    a.resources, a.index, a.snapshot, a.origin
                ));
            }
        }

        self.run_tasks(index, tasks);

        self.report_faults(index);
        self.report_applied(index);
        let held = self.nodes[index as usize].applier.held();

        if held > self.profile.max_pending_bytes + MAX_ENTRY {
            self.fail(format!("n{index} holds {held} bytes to apply"));
        }
    }

    fn run_tasks(&mut self, index: u64, tasks: Vec<Task<u64, u64>>) {
        for task in tasks {
            let range = match (&task, self.profile.slow_apply) {
                (Task::Apply { .. }, Some((slow, range))) if slow == index => range,
                (Task::Apply { .. } | Task::Abandon { .. }, _) => self.profile.apply,
                (Task::Stage { .. }, _) => self.profile.stage,
            };
            let node = &mut self.nodes[index as usize];
            node.next_task += 1;
            let id = node.next_task;
            node.tasks.insert(id, task);
            let incarnation = node.incarnation;
            self.schedule_in(
                range,
                Event::Task {
                    node: index,
                    incarnation,
                    task: id,
                },
            );
        }
    }

    fn run_task(&mut self, index: u64, id: u64) {
        let task = self.nodes[index as usize].tasks.remove(&id).expect("task");

        match task {
            Task::Apply { index: at, data } => {
                let tasks = match self.apply_entry(index, at, data) {
                    Some(resource) => {
                        self.nodes[index as usize]
                            .applier
                            .fault(at, data, vec![resource]);
                        self.report_faults(index);
                        vec![]
                    }
                    None => self.nodes[index as usize].applier.complete(at),
                };
                self.run_tasks(index, tasks);
                self.report_applied(index);
                self.admit(index);
            }
            Task::Abandon { index: at, data } => {
                self.metrics.given_up += 1;
                self.log(format!("n{index} gives up at {at}"));
                let node = &mut self.nodes[index as usize];
                let state = node.machine.resources.entry(data % RESOURCES).or_default();
                state.0 = state.0.max(at);
                node.reconciler
                    .record(at, Kind::Failed, vec![data % RESOURCES]);

                if let Some(id) = node.pending.remove(&at) {
                    self.proposals.remove(&id);
                }

                let tasks = self.nodes[index as usize].applier.complete(at);
                self.run_tasks(index, tasks);
                self.report_applied(index);
                self.admit(index);
            }
            Task::Stage {
                key,
                resource,
                admitted,
            } => {
                self.next_snapshot += 1;
                let transfer = self.next_snapshot;
                let node = &mut self.nodes[index as usize];
                node.files.insert(transfer);
                let (stamp, entries) = node
                    .machine
                    .resources
                    .get(&resource)
                    .cloned()
                    .unwrap_or_default();
                self.staged_resources.insert(transfer, (stamp, entries));
                self.step(
                    index,
                    Input::ResourceStaged {
                        resource,
                        staged: Some(StagedResource {
                            id: transfer,
                            stamp,
                            size: 6,
                            admitted,
                        }),
                    },
                );
                let tasks = self.nodes[index as usize].applier.staged(key);
                self.run_tasks(index, tasks);
            }
        }
    }

    fn report_faults(&mut self, index: u64) {
        for fault in self.nodes[index as usize].applier.take_faults() {
            self.step(index, Input::Faulted { fault });
        }

        if self.nodes[index as usize].applier.take_needs_snapshot() {
            self.step(index, Input::NeedsSnapshot);
        }
    }

    fn reconcile(&mut self, index: u64, outcomes: &Outcomes) {
        let node = &mut self.nodes[index as usize];
        let applied = node.applier.watermark();
        let diverged = node.reconciler.reconcile(outcomes, applied);

        for (at, writes) in diverged {
            self.log(format!("n{index} diverged at {at} on {writes:?}"));
            self.nodes[index as usize].applier.diverge(writes);
        }

        self.report_faults(index);
    }

    fn report_applied(&mut self, index: u64) {
        let applied = self.nodes[index as usize].applier.watermark();
        self.step(index, Input::Applied { index: applied });
    }

    fn apply_entry(&mut self, index: u64, at: u64, data: u64) -> Option<u64> {
        let resource = data % RESOURCES;
        let node = &mut self.nodes[index as usize];

        if node.machine.stamp(resource) >= at {
            node.reconciler.record(at, Kind::Unknown, vec![resource]);

            if let Some(id) = node.pending.remove(&at) {
                self.proposals.remove(&id);
            }

            return None;
        }

        let recoverable = self.profile.nodes == 1
            || (0..self.profile.nodes)
                .any(|i| i != index && !self.nodes[i as usize].applier.is_faulted(&resource));

        let poisoned = self.profile.poison > 0.0
            && *self.poisoned.entry(at).or_insert_with(|| {
                self.now < self.chaos_until && self.rng.chance(self.profile.poison)
            });

        if poisoned
            || recoverable
                && self.profile.faults > 0.0
                && self.now < self.chaos_until
                && self.rng.chance(self.profile.faults)
        {
            self.metrics.faults += 1;
            self.log(format!("n{index} fault r{resource} at {at}"));
            return Some(resource);
        }

        let node = &mut self.nodes[index as usize];
        let state = node.machine.resources.entry(resource).or_default();
        state.0 = at;
        state.1.push((at, data));
        node.reconciler.record(at, Kind::Done, vec![resource]);

        match self.applied.get(&at) {
            Some(&other) if other != data => self.fail(format!(
                "state machine safety: {at} applied {data} on n{index}, {other} elsewhere"
            )),
            _ => {
                self.applied.insert(at, data);
            }
        }

        let node = &mut self.nodes[index as usize];

        if let Some(id) = node.pending.remove(&at) {
            if let Some(p) = self.proposals.remove(&id)
                && p.data != data
            {
                self.fail(format!(
                    "proposal {id} at {at} overwritten by {data} without abandon"
                ));
            }

            self.metrics.applied += 1;
        }

        None
    }

    fn check_node(&mut self, index: u64) {
        let status = self.raft(index).status();

        if status.role == Role::Leader
            && let Some(other) = self.leaders.get(&status.term)
            && *other != index
        {
            self.fail(format!(
                "election safety: n{other} and n{index} lead term {}",
                status.term
            ));
        }
    }

    fn check_logs(&self) {
        let logs: Vec<BTreeMap<u64, Entry<u64, u64>>> = self
            .nodes
            .iter()
            .map(|n| {
                let state = n.log.state().expect("state");
                n.log
                    .entries(state.first.index + 1, u64::MAX, u64::MAX)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|e| (e.index, e))
                    .collect()
            })
            .collect();

        for (a, log_a) in logs.iter().enumerate() {
            for log_b in logs.iter().skip(a + 1) {
                let mut matched = false;

                for (i, entry) in log_a.iter().rev() {
                    let Some(other) = log_b.get(i) else {
                        continue;
                    };

                    if matched || other.term == entry.term {
                        matched = true;

                        if other != entry {
                            self.fail(format!("log matching: {i} differs: {entry:?} vs {other:?}"));
                        }
                    }
                }
            }
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Deliver {
                to,
                from,
                incarnation,
                request,
            } => {
                if self.nodes[to as usize].incarnation != incarnation || !self.up(to) {
                    return;
                }

                if self.now < self.nodes[to as usize].stall_until {
                    let at = self.nodes[to as usize].stall_until;
                    self.schedule(
                        at,
                        Event::Deliver {
                            to,
                            from,
                            incarnation,
                            request,
                        },
                    );
                    return;
                }

                let Some(r) = self.requests.get(&request) else {
                    return;
                };
                let message = match &r.request {
                    NetworkRequest::Stream { message }
                    | NetworkRequest::Control { message, .. } => message.clone(),
                };
                self.log(format!(
                    "deliver {request} {from}->{to} {}",
                    summary(&message.body)
                ));

                if let Body::Append { outcomes, .. } = &message.body
                    && message.term >= self.raft(to).status().term
                {
                    self.reconcile(to, outcomes);
                }

                self.step(
                    to,
                    Input::Message {
                        id: request,
                        message,
                    },
                );
            }
            Event::Answer {
                to,
                incarnation,
                request,
            } => {
                if self.nodes[to as usize].incarnation != incarnation || !self.up(to) {
                    return;
                }

                if self.now < self.nodes[to as usize].stall_until {
                    let at = self.nodes[to as usize].stall_until;
                    self.schedule(
                        at,
                        Event::Answer {
                            to,
                            incarnation,
                            request,
                        },
                    );
                    return;
                }

                let Some(r) = self.requests.get(&request).cloned() else {
                    return;
                };

                if r.from_incarnation != incarnation {
                    return;
                }

                let result = r.reply.expect("replied");
                self.log(format!(
                    "answer {request} {}->{to} {:?}",
                    r.to,
                    result.as_ref().map(|r| (&r.body, r.term))
                ));

                match r.request {
                    NetworkRequest::Stream { .. } => {
                        if self.nodes[to as usize].streams.get(&r.to) != Some(&request) {
                            return;
                        }

                        self.nodes[to as usize].streams.remove(&r.to);
                        self.requests.remove(&request);

                        if let Ok(reply) = &result {
                            let reconciler = &mut self.nodes[to as usize].reconciler;
                            reconciler.acked(r.to, reply.reconciled);
                        }

                        self.step(to, Input::Replied { peer: r.to, result });
                    }
                    NetworkRequest::Control { kind, message } => {
                        self.requests.remove(&request);
                        self.step(
                            to,
                            Input::Answered {
                                peer: r.to,
                                kind,
                                term: message.term,
                                result,
                            },
                        );
                    }
                }
            }
            Event::Fetch {
                node,
                incarnation,
                fetch,
            } => {
                if self.nodes[node as usize].incarnation != incarnation || !self.up(node) {
                    return;
                }

                if self.now < self.nodes[node as usize].stall_until {
                    let at = self.nodes[node as usize].stall_until;
                    self.schedule(
                        at,
                        Event::Fetch {
                            node,
                            incarnation,
                            fetch,
                        },
                    );
                    return;
                }

                self.fetch_chunk(node, fetch);
            }
            Event::FetchEnded {
                node,
                incarnation,
                fetch,
            } => {
                if self.nodes[node as usize].incarnation == incarnation && self.up(node) {
                    self.step(node, Input::FetchEnded { fetch });
                }
            }
            Event::StreamTimeout {
                node,
                incarnation,
                peer,
                request,
            } => {
                if self.nodes[node as usize].incarnation != incarnation
                    || self.nodes[node as usize].streams.get(&peer) != Some(&request)
                {
                    return;
                }

                self.metrics.timeouts += 1;
                self.nodes[node as usize].streams.remove(&peer);
                self.step(
                    node,
                    Input::Replied {
                        peer,
                        result: Err(StreamError::Timeout),
                    },
                );
            }
            Event::Tick {
                node,
                incarnation,
                generation,
            } => {
                let n = &self.nodes[node as usize];

                if n.incarnation != incarnation || n.generation != generation {
                    return;
                }

                if self.now < n.stall_until {
                    let at = n.stall_until;
                    self.schedule(
                        at,
                        Event::Tick {
                            node,
                            incarnation,
                            generation,
                        },
                    );
                    return;
                }

                self.nodes[node as usize].deadline = None;
                self.step(node, Input::Tick);
            }
            Event::Disk { node, incarnation } => {
                if self.nodes[node as usize].incarnation == incarnation {
                    self.disk(node);
                }
            }
            Event::Staged { node, incarnation } => {
                if self.nodes[node as usize].incarnation == incarnation {
                    self.staged(node);
                }
            }
            Event::Task {
                node,
                incarnation,
                task,
            } => {
                if self.nodes[node as usize].incarnation == incarnation {
                    self.run_task(node, task);
                }
            }
            Event::Propose => {
                let leader = (0..self.profile.nodes)
                    .filter(|i| self.up(*i))
                    .filter(|i| self.raft(*i).status().role == Role::Leader)
                    .max_by_key(|i| self.raft(*i).status().term);
                let target = leader.unwrap_or_else(|| self.rng.below(self.profile.nodes));

                if self.up(target) {
                    self.next_data += 1;
                    let data = self.next_data;
                    let id = data;
                    self.metrics.proposed += 1;
                    self.proposals.insert(
                        id,
                        Proposal {
                            node: target,
                            incarnation: self.nodes[target as usize].incarnation,
                            index: None,
                            data,
                        },
                    );
                    self.step(target, Input::Propose { id, data });
                }

                if self.now < self.chaos_until + Duration::from_secs(2) {
                    let every = self.profile.propose_every;
                    self.schedule_in(every, Event::Propose);
                }
            }
            Event::Crash => {
                if self.now >= self.chaos_until {
                    return;
                }

                let up: Vec<u64> = (0..self.profile.nodes).filter(|i| self.up(*i)).collect();
                let leader = up
                    .iter()
                    .copied()
                    .find(|i| self.raft(*i).status().role == Role::Leader);
                let victim = match leader {
                    Some(leader) if self.profile.crash_leader => Some(leader),
                    _ if up.len() as u64 * 2 > self.profile.nodes + 1 => {
                        Some(up[self.rng.below(up.len() as u64) as usize])
                    }
                    _ => None,
                };

                if let Some(victim) = victim {
                    self.log(format!("crash n{victim}"));
                    let node = &mut self.nodes[victim as usize];
                    node.raft = None;
                    node.incarnation += 1;

                    self.proposals.retain(|_, p| p.node != victim);
                    let down = self.profile.down_len;
                    self.schedule_in(down, Event::Restart { node: victim });
                }

                let every = self.profile.crash_every.expect("crashes");
                self.schedule_in(every, Event::Crash);
            }
            Event::Restart { node } => {
                if !self.up(node) {
                    self.log(format!("restart n{node}"));
                    self.start(node);
                }
            }
            Event::Partition => {
                if self.now >= self.chaos_until {
                    return;
                }

                let a = self.rng.below(self.profile.nodes);
                let isolated = self.rng.chance(0.5);

                for b in 0..self.profile.nodes {
                    if b != a && (isolated || self.rng.chance(0.5)) {
                        self.cut.insert((a.min(b), a.max(b)));
                    }
                }

                self.log(format!("partition {:?}", self.cut));
                let len = self.profile.partition_len;
                self.schedule_in(len, Event::Heal);

                let every = self.profile.partition_every.expect("partitions");
                self.schedule_in(every, Event::Partition);
            }
            Event::Heal => {
                self.log("heal".to_string());
                self.cut.clear();
            }
            Event::Stall => {
                if self.now >= self.chaos_until {
                    return;
                }

                let node = self.rng.below(self.profile.nodes);
                let len = self.rng.range((200, 1500));
                self.log(format!("stall n{node} for {len}ms"));
                self.nodes[node as usize].stall_until = self.now + ms(len);

                let every = self.profile.stall_every.expect("stalls");
                self.schedule_in(every, Event::Stall);
            }
        }
    }

    pub(crate) fn run(mut self) -> Metrics {
        let end = self.end();
        self.run_until(end);
        self.check_logs();
        self.check_converged();
        self.metrics
    }

    fn end(&self) -> Duration {
        self.chaos_until + Duration::from_secs(8)
    }

    fn run_until(&mut self, end: Duration) {
        while self
            .queue
            .peek()
            .is_some_and(|Reverse(next)| next.at <= end)
        {
            let Reverse(next) = self.queue.pop().expect("peeked");
            self.now = next.at;
            self.metrics.events += 1;

            if self.metrics.events.is_multiple_of(2000) {
                self.check_logs();
            }

            let healing = self.now >= self.chaos_until;
            self.handle(next.event);

            if healing {
                self.cut.clear();

                for node in 0..self.profile.nodes {
                    if !self.up(node) {
                        self.start(node);
                    }
                }
            }
        }

        self.now = end;
    }

    fn check_converged(&self) {
        let statuses: Vec<_> = (0..self.profile.nodes)
            .map(|i| self.raft(i).status())
            .collect();
        let leaders: Vec<_> = statuses.iter().filter(|s| s.role == Role::Leader).collect();

        if leaders.len() != 1 {
            self.fail(format!("not converged to one leader: {statuses:#?}"));
        }

        let leader = leaders[0];

        for (i, status) in statuses.iter().enumerate() {
            if status.term != leader.term || status.commit != leader.commit {
                self.fail(format!(
                    "n{i} not converged: {status:#?} vs {leader:#?}\nleader raft: {:#?}\nstreams {:?} next request {} queue {:?} base {:?}",
                    self.raft(leader.index).status().peers,
                    self.nodes[leader.index as usize].streams,
                    self.next_request,
                    self.queue.iter().map(|Reverse(e)| (e.at, e.event.clone())).collect::<Vec<_>>(),
                    self.base
                ));
            }

            let node = &self.nodes[i];

            if node.applier.watermark() != leader.commit || !node.applier.is_idle() {
                self.fail(format!(
                    "n{i} applied {} of {}",
                    node.applier.watermark(),
                    leader.commit
                ));
            }

            if !node.applier.faults().is_empty() || !status.faults.is_empty() {
                self.fail(format!(
                    "n{i} still faulted: {:?}, all {:?}, leader n{} peers {:?}",
                    node.applier.faults(),
                    self.nodes
                        .iter()
                        .map(|n| n.applier.faults().clone())
                        .collect::<Vec<_>>(),
                    leader.index,
                    self.raft(leader.index).status().peers
                ));
            }

            if !node.files.is_empty() {
                self.fail(format!("n{i} keeps staged files {:?}", node.files));
            }

            if node.machine != self.nodes[leader.index as usize].machine {
                self.fail(format!(
                    "n{i} machine differs: {:?} vs {:?}",
                    node.machine, self.nodes[leader.index as usize].machine
                ));
            }
        }

        let stuck: Vec<_> = self
            .proposals
            .iter()
            .filter(|(_, p)| {
                p.index.is_some() && self.nodes[p.node as usize].incarnation == p.incarnation
            })
            .collect();

        if !stuck.is_empty() {
            self.fail(format!("stuck proposals: {stuck:?}"));
        }
    }
}

fn summary(body: &Body<u64, u64>) -> String {
    match body {
        Body::Append {
            prev,
            entries,
            commit,
            ..
        } => format!(
            "append prev {prev:?} {:?} commit {commit}",
            entries
                .first()
                .zip(entries.last())
                .map(|(a, b)| (a.index, b.index))
        ),
        other => format!("{other:?}"),
    }
}

const SEEDS: u64 = 6;

fn run(profile: Profile) -> Vec<Metrics> {
    (0..SEEDS)
        .map(|seed| RaftSimulator::new(profile.clone(), seed).run())
        .collect()
}

fn total(metrics: &[Metrics], f: impl Fn(&Metrics) -> u64) -> u64 {
    metrics.iter().map(f).sum()
}

fn leader_of(sim: &RaftSimulator) -> u64 {
    (0..sim.profile.nodes)
        .filter(|i| sim.up(*i))
        .find(|i| sim.raft(*i).status().role == Role::Leader)
        .expect("leader")
}

fn follower_of(sim: &RaftSimulator) -> u64 {
    (leader_of(sim) + 1) % sim.profile.nodes
}

fn commit_of(sim: &RaftSimulator) -> u64 {
    (0..sim.profile.nodes)
        .map(|i| sim.raft(i).status().commit)
        .max()
        .unwrap_or_default()
}

fn quiet_at(at: u64) -> RaftSimulator {
    let mut sim = RaftSimulator::new(Profile::QUIET, 1);
    sim.run_until(ms(at));
    sim
}

fn converged() -> RaftSimulator {
    let mut sim = RaftSimulator::new(Profile::QUIET, 1);
    let end = sim.end();
    sim.run_until(end);
    sim.check_logs();
    sim.check_converged();
    sim
}

fn crash(sim: &mut RaftSimulator, index: u64) {
    let node = &mut sim.nodes[index as usize];
    node.raft = None;
    node.incarnation += 1;
}

#[cfg(not(coverage))]
const PROFILES: [Profile; 22] = [
    Profile::QUIET,
    Profile::CALM,
    Profile::NETWORK,
    Profile::PARTITIONS,
    Profile::LONG_PARTITIONS,
    Profile::CRASHES,
    Profile::LEADER_CHURN,
    Profile::LAGGING_PRUNE,
    Profile::SLOW_FOLLOWER,
    Profile::FLAKY_LINKS,
    Profile::DISK_FAILURES,
    Profile::STALLS,
    Profile::BUSY,
    Profile::EXEC_FAULTS,
    Profile::SHARED_FAULTS,
    Profile::RESYNC_UNDER_LOAD,
    Profile::SLOW_STAGING,
    Profile::LONG_DOWN,
    Profile::SLOW_INSTALL,
    Profile::SLOW_APPLY,
    Profile::FIVE_NODES,
    Profile::EVERYTHING,
];

mod raft {
    use super::*;

    mod step {
        use super::*;

        #[test]
        fn step_quiet_should_elect_once_and_apply_everything() {
            // WHEN
            let metrics = run(Profile::QUIET);

            // THEN
            for m in &metrics {
                assert_eq!((m.elections, m.terms), (1, 1), "{m:?}");
                assert_eq!(m.applied + m.refused, m.proposed, "{m:?}");
                assert_eq!(m.timeouts, 0, "{m:?}");
            }
        }

        #[test]
        fn step_calm_should_rarely_change_the_leader() {
            // WHEN
            let metrics = run(Profile::CALM);

            // THEN
            assert!(total(&metrics, |m| m.elections) <= SEEDS * 2, "{metrics:?}");
        }

        #[test]
        fn step_network_should_keep_the_invariants() {
            // WHEN
            let metrics = run(Profile::NETWORK);

            // THEN
            assert!(total(&metrics, |m| m.applied) > 0, "{metrics:?}");
        }

        #[test]
        fn step_partitions_should_keep_the_invariants() {
            // WHEN
            let metrics = run(Profile::PARTITIONS);

            // THEN
            assert!(total(&metrics, |m| m.applied) > 0, "{metrics:?}");
        }

        #[test]
        fn step_long_partitions_should_keep_the_invariants() {
            // WHEN
            let metrics = run(Profile::LONG_PARTITIONS);

            // THEN
            assert!(total(&metrics, |m| m.applied) > 0, "{metrics:?}");
        }

        #[test]
        fn step_crashes_should_keep_the_invariants() {
            // WHEN
            let metrics = run(Profile::CRASHES);

            // THEN
            assert!(total(&metrics, |m| m.applied) > 0, "{metrics:?}");
        }

        #[test]
        fn step_leader_churn_should_elect_a_new_leader_per_crash() {
            // WHEN
            let metrics = run(Profile::LEADER_CHURN);

            // THEN
            assert!(total(&metrics, |m| m.elections) > SEEDS * 5, "{metrics:?}");
        }

        #[test]
        fn step_lagging_prune_should_resync_by_snapshots() {
            // WHEN
            let metrics = run(Profile::LAGGING_PRUNE);

            // THEN
            assert!(total(&metrics, |m| m.snapshots) > 0, "{metrics:?}");
        }

        #[test]
        fn step_slow_follower_should_not_change_the_leader() {
            // WHEN
            let metrics = run(Profile::SLOW_FOLLOWER);

            // THEN
            for m in &metrics {
                assert_eq!(m.terms, 1, "{m:?}");
            }
        }

        #[test]
        fn step_stalled_leader_should_hand_the_leadership_over() {
            for seed in 0..SEEDS {
                // GIVEN
                let mut sim = RaftSimulator::new(Profile::QUIET, seed);
                sim.run_until(Duration::from_secs(2));
                let stalled = leader_of(&sim);
                sim.profile.slow_disk = Some((stalled, (700, 1500)));

                // WHEN
                sim.run_until(sim.chaos_until);

                // THEN
                assert_ne!(leader_of(&sim), stalled, "{:?}", sim.metrics);
                let end = sim.end();
                sim.run_until(end);
                sim.check_logs();
                sim.check_converged();
            }
        }

        #[test]
        fn step_flaky_links_should_keep_the_invariants() {
            // WHEN
            let metrics = run(Profile::FLAKY_LINKS);

            // THEN
            assert!(total(&metrics, |m| m.timeouts) > 0, "{metrics:?}");
        }

        #[test]
        fn step_disk_failures_should_keep_the_invariants() {
            // WHEN
            let metrics = run(Profile::DISK_FAILURES);

            // THEN
            assert!(total(&metrics, |m| m.applied) > 0, "{metrics:?}");
        }

        #[test]
        fn step_stalls_should_keep_the_invariants() {
            // WHEN
            let metrics = run(Profile::STALLS);

            // THEN
            assert!(total(&metrics, |m| m.applied) > 0, "{metrics:?}");
        }

        #[test]
        fn step_busy_should_batch_the_appends() {
            // WHEN
            let metrics = run(Profile::BUSY);

            // THEN
            for m in &metrics {
                assert_eq!(m.terms, 1, "{m:?}");
                assert!(m.appends < m.applied * 2, "{m:?}");
            }
        }

        #[test]
        fn step_exec_faults_should_resync_every_fault() {
            // WHEN
            let metrics = run(Profile::EXEC_FAULTS);

            // THEN
            assert!(total(&metrics, |m| m.faults) > 0, "{metrics:?}");
            assert!(total(&metrics, |m| m.resyncs) > 0, "{metrics:?}");
        }

        #[test]
        fn step_lone_faults_should_give_up_on_the_faults_it_cannot_repair() {
            // WHEN
            let metrics = run(Profile::LONE_FAULTS);

            // THEN
            assert!(total(&metrics, |m| m.given_up) > 0, "{metrics:?}");
            assert!(total(&metrics, |m| m.resyncs) == 0, "{metrics:?}");
        }

        #[test]
        fn step_shared_faults_should_give_up_on_the_faults_no_node_can_repair() {
            // WHEN
            let metrics = run(Profile::SHARED_FAULTS);

            // THEN
            assert!(total(&metrics, |m| m.given_up) > 0, "{metrics:?}");
        }

        #[test]
        fn step_resync_under_load_should_converge() {
            // WHEN
            let metrics = run(Profile::RESYNC_UNDER_LOAD);

            // THEN
            assert!(total(&metrics, |m| m.resyncs) > 0, "{metrics:?}");
        }

        #[test]
        fn step_slow_staging_should_not_waste_the_snapshots() {
            // WHEN
            let metrics = run(Profile::SLOW_STAGING);

            // THEN
            assert!(total(&metrics, |m| m.snapshots) > 0, "{metrics:?}");
            assert!(
                total(&metrics, |m| m.wasted) <= total(&metrics, |m| m.terms),
                "{metrics:?}"
            );
        }

        #[test]
        fn step_long_down_should_stage_only_for_a_heard_follower() {
            // WHEN
            let metrics = run(Profile::LONG_DOWN);

            // THEN
            assert!(total(&metrics, |m| m.snapshots) > 0, "{metrics:?}");
            assert!(
                total(&metrics, |m| m.stages) <= total(&metrics, |m| m.terms) * 3,
                "{metrics:?}"
            );
        }

        #[test]
        fn step_slow_install_should_resync_a_fault_once() {
            // WHEN
            let metrics = run(Profile::SLOW_INSTALL);

            // THEN
            let abandons = total(&metrics, |m| m.given_up) * Profile::SLOW_INSTALL.nodes;
            assert!(total(&metrics, |m| m.faults) > 0, "{metrics:?}");
            assert!(
                total(&metrics, |m| m.resyncs) <= total(&metrics, |m| m.faults) + abandons + SEEDS,
                "{metrics:?}"
            );
        }

        #[test]
        fn step_slow_apply_should_bound_the_entries_held_to_apply() {
            // WHEN
            let metrics = run(Profile::SLOW_APPLY);

            // THEN
            for m in &metrics {
                assert_eq!(m.terms, 1, "{m:?}");
            }
        }

        #[test]
        fn step_five_nodes_should_keep_the_invariants() {
            // WHEN
            let metrics = run(Profile::FIVE_NODES);

            // THEN
            assert!(total(&metrics, |m| m.applied) > 0, "{metrics:?}");
        }

        #[test]
        fn step_everything_should_keep_the_invariants() {
            // WHEN
            let metrics = run(Profile::EVERYTHING);

            // THEN
            assert!(total(&metrics, |m| m.applied) > 0, "{metrics:?}");
        }

        // WHY: ignored tests do not run under coverage.
        #[cfg(not(coverage))]
        #[test]
        #[ignore = "stress, run explicitly"]
        fn step_of_every_profile_with_many_seeds_should_keep_the_invariants() {
            for profile in PROFILES {
                for seed in 1000..1200 {
                    // WHEN
                    let result = std::panic::catch_unwind(|| {
                        RaftSimulator::new(profile.clone(), seed).run()
                    });

                    // THEN
                    assert!(result.is_ok(), "profile {} seed {seed}", profile.name);
                }
            }
        }

        #[test]
        #[should_panic(expected = "election safety")]
        fn step_of_a_second_leader_of_a_term_should_fail_the_election_safety() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let leader = leader_of(&sim);
            let term = sim.raft(leader).status().term;

            for later in term + 1..term + 50 {
                sim.leaders.insert(later, 99);
            }

            crash(&mut sim, leader);

            // WHEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "election safety")]
        fn step_of_a_leader_of_a_taken_term_should_fail_the_election_safety() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let leader = leader_of(&sim);
            let term = sim.raft(leader).status().term;
            sim.leaders.insert(term, 99);

            // WHEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "leader completeness")]
        fn step_of_a_leader_without_a_committed_entry_should_fail_the_leader_completeness() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let leader = leader_of(&sim);
            sim.committed.insert(1, (999, 1));
            sim.commit_terms.insert(1, 0);
            crash(&mut sim, leader);

            // WHEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "differs on")]
        fn step_of_another_committed_entry_should_fail_the_log_matching() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let commit = commit_of(&sim);

            for index in commit + 1..commit + 500 {
                sim.committed.insert(index, (999, 0));
            }

            // WHEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "state machine safety")]
        fn step_of_another_applied_entry_should_fail_the_state_machine_safety() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let commit = commit_of(&sim);

            for index in commit + 1..commit + 500 {
                sim.applied.insert(index, u64::MAX - 1);
            }

            // WHEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "without abandon")]
        fn step_of_an_overwritten_proposal_should_fail() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let follower = follower_of(&sim);
            let commit = commit_of(&sim);
            let incarnation = sim.nodes[follower as usize].incarnation;

            for index in commit + 1..commit + 500 {
                let id = 1_000_000 + index;
                sim.proposals.insert(
                    id,
                    Proposal {
                        node: follower,
                        incarnation,
                        index: Some(index),
                        data: u64::MAX - 1,
                    },
                );
                sim.nodes[follower as usize].pending.insert(index, id);
            }

            // WHEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "commit went back")]
        fn step_of_a_commit_going_back_should_fail() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let follower = follower_of(&sim);
            sim.nodes[follower as usize].commit = u64::MAX / 2;

            // WHEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "log matching")]
        fn step_of_a_rewritten_entry_should_fail_the_log_matching() {
            // GIVEN
            let sim = quiet_at(3000);
            let log = &sim.nodes[follower_of(&sim) as usize].log;
            let mut entries = log.entries(2, u64::MAX, u64::MAX).unwrap();
            entries[0].payload = Payload::Data(u64::MAX - 7);
            log.write(&[LogOp::Truncate { after: 1 }, LogOp::Append(entries)])
                .unwrap();

            // WHEN
            sim.check_logs();
        }

        #[test]
        #[should_panic(expected = "installed as")]
        fn step_of_a_snapshot_of_another_index_should_fail() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let follower = follower_of(&sim);
            sim.snapshots
                .insert(u64::MAX, (5, SimulatedMachine::default()));
            sim.nodes[follower as usize]
                .disk
                .push_back(DiskItem::Install {
                    snapshot: u64::MAX,
                    last: LogId { index: 6, term: 1 },
                });
            sim.kick_disk(follower);

            // WHEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "pruned to")]
        fn step_of_a_stream_of_pruned_entries_should_fail() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let leader = leader_of(&sim);
            sim.nodes[leader as usize].accepted_first.index = u64::MAX / 2;

            // WHEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "stored bytes")]
        fn step_of_a_chunk_out_of_order_should_fail() {
            // GIVEN
            let mut sim = RaftSimulator::new(Profile::LAGGING_PRUNE, 1);
            let end = sim.end();

            // WHEN
            while sim.now < end {
                let next = sim.now + MS;
                sim.run_until(next);

                for node in &mut sim.nodes {
                    for file in node.chunks.values_mut().filter(|f| !f.is_empty()) {
                        file.push(0);
                    }
                }
            }
        }

        #[test]
        fn step_of_a_reply_to_an_unknown_request_should_drop_it() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let leader = leader_of(&sim);
            let follower = follower_of(&sim);
            let message = Message {
                hash: 7,
                from: leader,
                to: follower,
                term: sim.raft(follower).status().term,
                body: Body::PreVote {
                    last: LogId::default(),
                },
            };

            // WHEN
            sim.step(
                follower,
                Input::Message {
                    id: u64::MAX,
                    message,
                },
            );

            // THEN
            assert!(!sim.requests.contains_key(&u64::MAX));
            sim.run();
        }

        #[test]
        fn step_of_a_failed_write_should_drop_the_queued_writes_of_its_epoch() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let follower = follower_of(&sim) as usize;

            let epoch = loop {
                let next = sim.now + MS;
                sim.run_until(next);

                if let Some(DiskItem::Job { epoch, .. }) = sim.nodes[follower].disk.front() {
                    break *epoch;
                }
            };

            sim.nodes[follower].disk.push_back(DiskItem::Job {
                job: u64::MAX,
                epoch,
                ops: vec![],
            });
            sim.profile.disk_fail = 1.0;

            // WHEN
            while sim.nodes[follower]
                .disk
                .iter()
                .any(|item| matches!(item, DiskItem::Job { epoch: e, .. } if *e == epoch))
            {
                let next = sim.now + MS;
                sim.run_until(next);
            }

            // THEN
            sim.profile.disk_fail = 0.0;
            sim.run();
        }

        #[test]
        fn step_of_an_answer_to_a_restarted_requester_should_drop_it() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let leader = leader_of(&sim);
            let follower = follower_of(&sim);
            let incarnation = sim.nodes[leader as usize].incarnation;
            let message = Message {
                hash: 7,
                from: leader,
                to: follower,
                term: sim.raft(leader).status().term,
                body: Body::PreVote {
                    last: LogId::default(),
                },
            };
            sim.requests.insert(
                u64::MAX,
                InFlightRequest {
                    from: leader,
                    from_incarnation: incarnation + 1,
                    to: follower,
                    request: NetworkRequest::Control {
                        kind: ControlKind::PreVote,
                        message,
                    },
                    reply: Some(Err(StreamError::Timeout)),
                },
            );

            // WHEN
            let now = sim.now;
            sim.schedule(
                now,
                Event::Answer {
                    to: leader,
                    incarnation,
                    request: u64::MAX,
                },
            );
            sim.run_until(now + MS);

            // THEN
            assert!(sim.requests.remove(&u64::MAX).is_some());
            sim.run();
        }

        #[test]
        fn step_of_an_install_should_wait_for_the_running_tasks_and_drop_the_proposals_it_covers() {
            // GIVEN
            let mut sim = RaftSimulator::new(Profile::LAGGING_PRUNE, 1);

            let installing =
                loop {
                    if let Some(index) = sim.nodes.iter().position(|node| {
                        matches!(node.disk.front(), Some(DiskItem::Install { .. }))
                    }) {
                        break index;
                    }

                    let next = sim.now + MS;
                    sim.run_until(next);
                };

            let applier = &mut sim.nodes[installing].applier;
            let mut tasks = applier.resume();
            tasks.extend(applier.stage(98, 0).unwrap());
            applier.pause();
            sim.run_tasks(installing as u64, tasks);
            sim.proposals.insert(
                u64::MAX,
                Proposal {
                    node: installing as u64,
                    incarnation: sim.nodes[installing].incarnation,
                    index: Some(1),
                    data: 0,
                },
            );
            sim.nodes[installing].pending.insert(1, u64::MAX);

            // WHEN
            while matches!(
                sim.nodes[installing].disk.front(),
                Some(DiskItem::Install { .. })
            ) {
                let next = sim.now + MS;
                sim.run_until(next);
            }

            // THEN
            assert!(!sim.proposals.contains_key(&u64::MAX));
            sim.run();
        }

        #[test]
        fn step_of_an_install_should_drop_the_waiting_stages() {
            // GIVEN
            let mut sim = RaftSimulator::new(Profile::LAGGING_PRUNE, 1);

            let installing =
                loop {
                    if let Some(index) = sim.nodes.iter().position(|node| {
                        matches!(node.disk.front(), Some(DiskItem::Install { .. }))
                    }) {
                        break index;
                    }

                    let next = sim.now + MS;
                    sim.run_until(next);
                };

            sim.nodes[installing].applier.stage(99, u64::MAX);

            // WHEN
            while matches!(
                sim.nodes[installing].disk.front(),
                Some(DiskItem::Install { .. })
            ) {
                let next = sim.now + MS;
                sim.run_until(next);
            }

            // THEN
            sim.run();
        }

        #[test]
        #[should_panic(expected = "not converged to one leader")]
        fn step_before_an_election_should_not_converge_to_one_leader() {
            // GIVEN
            let sim = RaftSimulator::new(Profile::QUIET, 1);

            // WHEN
            sim.check_converged();
        }

        #[test]
        #[should_panic(expected = "keeps staged files")]
        fn step_of_a_leaked_staged_file_should_not_converge() {
            // GIVEN
            let mut sim = quiet_at(3000);
            sim.nodes[0].files.insert(1);

            // WHEN
            sim.check_converged();
        }

        #[test]
        #[should_panic(expected = "not converged: Status")]
        fn step_of_a_lagging_follower_should_not_converge() {
            // GIVEN
            let sim = quiet_at(2917);
            assert!((0..3).all(|i| sim.raft(i).status().role != Role::Candidate));
            assert!((0..3).any(|i| sim.raft(i).status().commit != commit_of(&sim)));

            // WHEN
            sim.check_converged();
        }

        #[test]
        #[should_panic(expected = "applied 0 of")]
        fn step_of_an_unapplied_node_should_not_converge() {
            // GIVEN
            let mut sim = converged();
            sim.nodes[1].applier = Applier::new(0);

            // WHEN
            sim.check_converged();
        }

        #[test]
        #[should_panic(expected = "still faulted")]
        fn step_of_a_faulted_node_should_not_converge() {
            // GIVEN
            let mut sim = converged();
            let follower = follower_of(&sim);
            let since = sim.raft(follower).status().commit;
            sim.step(
                follower,
                Input::Faulted {
                    fault: crate::cluster::message::Fault { resource: 0, since },
                },
            );

            // WHEN
            sim.check_converged();
        }

        #[test]
        #[should_panic(expected = "machine differs")]
        fn step_of_a_diverged_machine_should_not_converge() {
            // GIVEN
            let mut sim = converged();
            sim.nodes[1].machine.resources.insert(99, (1, vec![]));

            // WHEN
            sim.check_converged();
        }

        #[test]
        #[should_panic(expected = "stuck proposals")]
        fn step_of_a_stuck_proposal_should_not_converge() {
            // GIVEN
            let mut sim = converged();
            let incarnation = sim.nodes[0].incarnation;
            sim.proposals.insert(
                u64::MAX,
                Proposal {
                    node: 0,
                    incarnation,
                    index: Some(1),
                    data: 0,
                },
            );

            // WHEN
            sim.check_converged();
        }

        #[test]
        fn step_of_an_installed_copy_without_entries_should_keep_its_stamp() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let node = follower_of(&sim);
            let resource = RESOURCES - 1;
            let transfer = u64::MAX;
            sim.staged_resources.insert(transfer, (5, vec![]));
            sim.nodes[node as usize].files.insert(transfer);
            sim.nodes[node as usize]
                .disk
                .push_front(DiskItem::InstallResource {
                    transfer,
                    resource,
                    admitted: 7,
                });

            // WHEN
            sim.disk(node);

            // THEN
            assert_eq!(sim.nodes[node as usize].machine.stamp(resource), 5);
        }

        #[test]
        fn step_of_an_installed_empty_copy_should_remove_the_resource() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let node = follower_of(&sim);
            let resource = RESOURCES - 1;
            let transfer = u64::MAX;
            sim.nodes[node as usize]
                .machine
                .resources
                .insert(resource, (3, vec![(3, resource)]));
            sim.staged_resources.insert(transfer, (0, vec![]));
            sim.nodes[node as usize].files.insert(transfer);
            sim.nodes[node as usize]
                .disk
                .push_front(DiskItem::InstallResource {
                    transfer,
                    resource,
                    admitted: 7,
                });

            // WHEN
            sim.disk(node);

            // THEN
            assert!(
                !sim.nodes[node as usize]
                    .machine
                    .resources
                    .contains_key(&resource)
            );
        }

        #[test]
        fn step_during_a_short_stall_should_reschedule_and_ignore_a_cancelled_fetch() {
            use crate::cluster::message::SnapshotMeta;

            // GIVEN
            let mut sim = quiet_at(3000);
            let peer = leader_of(&sim);
            let node = follower_of(&sim);
            let fetch = u64::MAX;
            let ready = sim.now + MS;
            sim.nodes[peer as usize].stall_until = ready;
            sim.effect(
                node,
                Effect::Fetch {
                    fetch,
                    peer,
                    offset: 0,
                    target: Target::Snapshot(SnapshotMeta {
                        id: u64::MAX,
                        last: LogId { index: 1, term: 1 },
                        size: 1,
                    }),
                },
            );

            // WHEN
            sim.fetch_chunk(node, fetch);

            // THEN
            let incarnation = sim.nodes[node as usize].incarnation;
            assert!(sim.queue.iter().any(|event| {
                event.0.at == ready
                    && event.0.event
                        == Event::Fetch {
                            node,
                            incarnation,
                            fetch,
                        }
            }));
            assert!(sim.nodes[node as usize].fetches[&fetch].sent.is_none());

            // WHEN
            sim.effect(node, Effect::CancelFetch { fetch });
            let scheduled = sim.queue.len();
            sim.effect(node, Effect::CancelFetch { fetch });
            sim.fetch_chunk(node, fetch);

            // THEN
            assert!(!sim.nodes[node as usize].fetches.contains_key(&fetch));
            assert_eq!(sim.queue.len(), scheduled);
        }
        #[test]
        fn step_of_a_leader_needing_a_snapshot_should_leave_the_leadership_to_a_healthy_node() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let stepped_down = leader_of(&sim);
            sim.step(stepped_down, Input::NeedsSnapshot);

            // WHEN
            let elected = (0..60_000)
                .find_map(|_| {
                    let next = sim.now + MS;
                    sim.run_until(next);
                    (0..3).find(|i| sim.raft(*i).status().role == Role::Leader)
                })
                .expect("a leader");

            // THEN
            assert_ne!(elected, stepped_down);
        }

        #[test]
        fn step_of_a_committed_barrier_abandon_should_request_a_snapshot() {
            use crate::cluster::message::Abandon;

            // GIVEN
            let mut sim = quiet_at(3000);
            let leader = leader_of(&sim);
            let follower = follower_of(&sim);
            let term = sim.raft(follower).status().term;
            let node = &sim.nodes[follower as usize];
            let previous = node.commit;
            let index = previous + 1;
            node.log
                .write(&[
                    LogOp::Truncate { after: previous },
                    LogOp::Append(vec![Entry {
                        index,
                        term,
                        payload: Payload::Noop,
                        abandons: vec![Abandon {
                            index: previous,
                            origin: leader,
                            resources: vec![],
                            snapshot: true,
                        }],
                    }]),
                ])
                .unwrap();

            // WHEN
            sim.commit(follower, index);

            // THEN
            assert!(sim.raft(follower).status().needs_snapshot);
        }

        #[test]
        fn step_with_an_existing_stamp_should_drop_the_pending_proposal_without_applying() {
            // GIVEN
            let mut sim = quiet_at(3000);
            let node = leader_of(&sim);
            let id = u64::MAX;
            let index = commit_of(&sim) + 1;
            let data = RESOURCES - 1;
            let state = &mut sim.nodes[node as usize];
            let existing = (index, vec![(index, 42)]);
            state.machine.resources.insert(data, existing.clone());
            state.pending.insert(index, id);
            sim.proposals.insert(
                id,
                Proposal {
                    node,
                    incarnation: state.incarnation,
                    index: Some(index),
                    data,
                },
            );

            // WHEN
            let result = sim.apply_entry(node, index, data);

            // THEN
            let state = &sim.nodes[node as usize];
            assert_eq!(result, None);
            assert_eq!(state.machine.resources[&data], existing);
            assert!(!state.pending.contains_key(&index));
            assert!(!sim.proposals.contains_key(&id));
        }
    }
}
