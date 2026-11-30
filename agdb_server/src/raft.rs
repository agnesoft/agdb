use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use agdb::AgdbSerialize;
use agdb::DbId;
use agdb::DbSerialize;
use agplatform::Clock;
use axum::http::StatusCode;
use serde::Deserialize;
use serde::Serialize;
use std::marker::PhantomData;
use std::time::Duration;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Log<T> {
    #[serde(skip)]
    pub(crate) db_id: Option<DbId>,
    pub(crate) index: u64,
    pub(crate) term: u64,
    pub(crate) data: T,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, DbSerialize)]
pub(crate) struct MismatchedValues {
    local: Option<u64>,
    requested: Option<u64>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, DbSerialize)]
pub(crate) struct LogMismatch {
    index: MismatchedValues,
    term: MismatchedValues,
    commit: MismatchedValues,
}

#[derive(Debug, Serialize, Deserialize, DbSerialize)]
pub(crate) enum RequestType<T> {
    Append(Vec<Log<T>>),
    Heartbeat,
    Resync,
    ResyncDbs(Vec<(String, String)>),
    PreVote,
    Vote,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, DbSerialize)]
pub(crate) enum ResponseType {
    Ok,
    OkReport(Vec<u64>),
    CommitError(String),
    Resyncing,
    ClusterMismatch(MismatchedValues),
    LeaderMismatch(MismatchedValues),
    TermMismatch(MismatchedValues),
    LogMismatch(LogMismatch),
    AlreadyVoted(MismatchedValues),
    // WHY: produced by the leader's transport when no reply came, never sent over the wire.
    Unreachable,
    // WHY: produced by the leader's transport on HTTP 413, never sent over the wire.
    PayloadTooLarge,
}

#[derive(Debug)]
enum ClusterState {
    Candidate,
    Election,
    Follower(u64),
    Leader,
    Voted(u64),
}

#[derive(Debug, Serialize, Deserialize, DbSerialize)]
pub(crate) struct Request<T> {
    hash: u64,
    pub(crate) index: u64,
    pub(crate) target: u64,
    term: u64,
    log_index: u64,
    log_term: u64,
    log_commit: u64,
    prune_index: u64,
    #[serde(default)]
    pub(crate) exec_reconciled: u64,
    data: RequestType<T>,
}

impl<T> Request<T> {
    pub(crate) fn is_append(&self) -> bool {
        matches!(self.data, RequestType::Append(_))
    }

    pub(crate) fn is_heartbeat(&self) -> bool {
        matches!(self.data, RequestType::Heartbeat)
    }

    pub(crate) fn resync_dbs(&self) -> Option<&Vec<(String, String)>> {
        match &self.data {
            RequestType::ResyncDbs(dbs) => Some(dbs),
            _ => None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, DbSerialize)]
pub(crate) struct Response {
    pub(crate) target: u64,
    pub(crate) result: ResponseType,
    pub(crate) executed_index: u64,
}

impl Response {
    pub(crate) fn new(target: u64, result: ResponseType) -> Self {
        Self {
            target,
            result,
            executed_index: 0,
        }
    }
}

// WHY: db_id is local to each node's log storage and must not go on the wire.
impl<T: AgdbSerialize> AgdbSerialize for Log<T> {
    fn serialize(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(AgdbSerialize::serialized_size(self) as usize);
        bytes.extend(AgdbSerialize::serialize(&self.index));
        bytes.extend(AgdbSerialize::serialize(&self.term));
        bytes.extend(AgdbSerialize::serialize(&self.data));
        bytes
    }

    fn deserialize(bytes: &[u8]) -> Result<Self, agdb::DbError> {
        let index = <u64 as AgdbSerialize>::deserialize(bytes)?;
        let term = <u64 as AgdbSerialize>::deserialize(&bytes[8..])?;
        let data = <T as AgdbSerialize>::deserialize(&bytes[16..])?;

        Ok(Self {
            db_id: None,
            index,
            term,
            data,
        })
    }

    fn serialized_size(&self) -> u64 {
        16 + AgdbSerialize::serialized_size(&self.data)
    }
}

const APPEND_FAILURE_THRESHOLD: u32 = 3;
// WHY: a leader under load or briefly cut off must not flap, only a sustained silence is isolation.
const STEP_DOWN_TERMS: u32 = 3;
pub(crate) const NOT_READY: &str = "cluster is not ready yet";

struct Node {
    index: u64,
    log_index: u64,
    log_term: u64,
    log_commit: u64,
    timer: Instant,
    voted: bool,
    append_failures: u32,
    force_resync: bool,
    in_flight: Option<Instant>,
    pending_resync_dbs: Vec<(String, String)>,
    sent_resync_dbs: Vec<(String, String)>,
    exec_reconciled: u64,
    resynced_through: u64,
    resync_floor: u64,
    resync_retry: Option<Instant>,
    heard: Instant,
}

pub(crate) trait Storage<T, N> {
    async fn append(&mut self, log: Log<T>, notifier: Option<N>) -> ServerResult<()>;
    async fn commit(&mut self, index: u64) -> ServerResult<()>;
    async fn prune(&mut self, up_to_index: u64) -> ServerResult<()>;
    fn log_index(&self) -> u64;
    fn log_term(&self) -> u64;
    fn log_commit(&self) -> u64;
    fn prune_index(&self) -> u64;
    /// The highest index up to which all logs were executed.
    fn executed_index(&self) -> u64;
    async fn logs(&self, from_index: u64) -> ServerResult<Vec<Log<T>>>;
    fn local_failed_indices(&self) -> Vec<u64>;
    async fn resolve_resync_targets(&self, _indices: &[u64]) -> Vec<(String, String)>;
    async fn clear_failed_up_to(&mut self, _up_to: u64);
    /// The highest term this node took part in, kept across restarts.
    fn current_term(&self) -> u64;
    async fn set_current_term(&mut self, term: u64) -> ServerResult<()>;
    /// The entry a new leader appends to commit the earlier-term entries.
    fn noop(&self) -> T;
    /// Fails the waiters of the entries that are not committed yet, the leader lost its leadership.
    fn abandon_pending(&mut self);
}

pub(crate) struct Cluster<T, N, S: Storage<T, N>, C: Clock> {
    pub(crate) storage: S,
    clock: C,
    nodes: Vec<Node>,
    state: ClusterState,
    hash: u64,
    size: u64,
    index: u64,
    term: u64,
    first_election_timeout: Duration,
    election_timeout: Duration,
    heartbeat_timeout: Duration,
    term_timeout: Duration,
    max_log_entries: u64,
    max_append_size: u64,
    in_flight_timeout: Duration,
    needs_resync: bool,
    phantom_data: PhantomData<(T, N)>,
}

pub(crate) struct ClusterSettings {
    pub(crate) index: u64,
    pub(crate) size: u64,
    pub(crate) hash: u64,
    pub(crate) election_factor_ms: u64,
    pub(crate) heartbeat_timeout: Duration,
    pub(crate) term_timeout: Duration,
    pub(crate) max_log_entries: u64,
    pub(crate) max_append_size: u64,
    pub(crate) in_flight_timeout: Duration,
}

impl<T: Clone + AgdbSerialize, N, S: Storage<T, N>, C: Clock> Cluster<T, N, S, C> {
    pub(crate) fn new(storage: S, settings: ClusterSettings, clock: C) -> Self {
        let now = clock.instant();

        Self {
            state: if settings.size == 1 {
                ClusterState::Leader
            } else {
                ClusterState::Election
            },
            nodes: (0..settings.size)
                .map(|i| Node {
                    index: i,
                    log_index: if i == settings.index {
                        storage.log_index()
                    } else {
                        0
                    },
                    log_term: if i == settings.index {
                        storage.log_term()
                    } else {
                        0
                    },
                    log_commit: if i == settings.index {
                        storage.log_commit()
                    } else {
                        0
                    },
                    timer: now,
                    voted: i == settings.index,
                    append_failures: 0,
                    force_resync: false,
                    in_flight: None,
                    pending_resync_dbs: vec![],
                    sent_resync_dbs: vec![],
                    exec_reconciled: 0,
                    resynced_through: 0,
                    resync_floor: 0,
                    resync_retry: None,
                    heard: now,
                })
                .collect(),
            hash: settings.hash,
            size: settings.size,
            index: settings.index,
            term: if settings.size == 1 {
                1
            } else {
                storage.log_term().max(storage.current_term())
            },
            first_election_timeout: Duration::from_millis(
                settings.election_factor_ms.saturating_mul(settings.index),
            ),
            election_timeout: Duration::from_millis(
                settings.election_factor_ms.saturating_mul(settings.index),
            ),
            heartbeat_timeout: settings.heartbeat_timeout,
            term_timeout: settings.term_timeout,
            max_log_entries: settings.max_log_entries,
            max_append_size: settings.max_append_size,
            in_flight_timeout: settings.in_flight_timeout,
            needs_resync: false,
            storage,
            clock,
            phantom_data: PhantomData {},
        }
    }

    pub(crate) async fn append(
        &mut self,
        data: T,
        notifier: Option<N>,
    ) -> ServerResult<Vec<Request<T>>> {
        if !matches!(self.state, ClusterState::Leader) {
            return Err(ServerError::new(StatusCode::SERVICE_UNAVAILABLE, NOT_READY));
        }

        let previous = (self.local().log_index, self.local().log_term);
        let log = Log {
            db_id: None,
            index: previous.0 + 1,
            term: self.term,
            data,
        };

        self.storage.append(log.clone(), notifier).await?;
        self.local_mut().log_index = log.index;
        self.local_mut().log_term = log.term;

        let prune_index = self.storage.prune_index();
        let requests: Vec<Request<T>> = self
            .nodes
            .iter()
            .filter(|node| {
                self.index != node.index
                    && !self.is_in_flight(node)
                    && (node.log_index, node.log_term) == previous
            })
            .map(|node| Request {
                hash: self.hash,
                index: self.index,
                target: node.index,
                term: self.term,
                log_index: self.local().log_index,
                log_term: self.local().log_term,
                log_commit: self.local().log_commit,
                prune_index,
                exec_reconciled: node.exec_reconciled,
                data: RequestType::Append(vec![log.clone()]),
            })
            .collect();
        requests.iter().for_each(|request| {
            self.node_mut(request.target).in_flight = Some(self.clock.instant());
        });

        if self.size == 1 {
            self.commit_storage(self.local().log_index).await?;
        }

        Ok(requests)
    }

    pub(crate) fn needs_resync(&self) -> bool {
        self.needs_resync
    }

    pub(crate) fn clear_needs_resync(&mut self) {
        self.needs_resync = false;
    }

    pub(crate) fn refresh_local_from_storage(&mut self) {
        self.local_mut().log_index = self.storage.log_index();
        self.local_mut().log_term = self.storage.log_term();
        self.local_mut().log_commit = self.storage.log_commit();
    }

    pub(crate) fn leader(&self) -> Option<u64> {
        if let ClusterState::Leader = self.state {
            return Some(self.index);
        }

        if let ClusterState::Follower(leader) = self.state {
            return Some(leader);
        }

        None
    }

    /// A request of the node `from` of this cluster in the next term, e.g.
    /// to make this node its follower.
    #[cfg(test)]
    pub(crate) fn request_from(&self, from: u64, data: RequestType<T>) -> Request<T> {
        Request {
            hash: self.hash,
            index: from,
            target: self.index,
            term: self.term + 1,
            log_index: 0,
            log_term: 0,
            log_commit: 0,
            prune_index: 0,
            exec_reconciled: 0,
            data,
        }
    }

    pub(crate) fn process(&mut self) -> Option<Vec<Request<T>>> {
        if let ClusterState::Leader = self.state
            && !self.has_quorum()
        {
            crate::warn!(
                "[{}] Leader of term {} heard no quorum within {:?}, stepping down",
                self.index,
                self.term,
                self.step_down_window(),
            );
            self.step_down();
        }

        if let ClusterState::Leader = self.state {
            let requests = self.heartbeat();

            if requests.is_empty() {
                return None;
            }

            return Some(requests);
        } else {
            if let ClusterState::Election = self.state
                && self.clock.instant().duration_since(self.local().timer) >= self.election_timeout
            {
                let requests = self.pre_election();
                self.local_mut().timer = self.clock.instant();
                self.election_timeout = self.heartbeat_timeout;
                return Some(requests);
            }

            // WHY: re-arming an election that waits longer than the term timeout keeps it from ever starting.
            if !matches!(self.state, ClusterState::Election)
                && self.clock.instant().duration_since(self.local().timer) > self.term_timeout
            {
                self.state = ClusterState::Election;
                self.local_mut().timer = self.clock.instant();
                self.election_timeout = self.first_election_timeout;
            }
        }

        None
    }

    pub(crate) async fn request(&mut self, request: &Request<T>) -> Response {
        let response = match request.data {
            RequestType::Append(ref logs) => self.append_request(request, logs).await,
            RequestType::Heartbeat => self.heartbeat_request(request).await,
            RequestType::Resync => self.resync_request(request).await,
            RequestType::ResyncDbs(_) => self.resync_dbs_request(request).await,
            RequestType::PreVote => self.pre_vote_request(request),
            RequestType::Vote => self.vote_request(request).await,
        };

        if !matches!(request.data, RequestType::PreVote) {
            self.local_mut().timer = self.clock.instant();
        }

        let mut response = match response {
            Ok(response) => response,
            Err(response) => response,
        };

        if matches!(
            request.data,
            RequestType::Heartbeat | RequestType::Append(_)
        ) && request.exec_reconciled > 0
        {
            self.storage
                .clear_failed_up_to(request.exec_reconciled)
                .await;
        }

        if response.result == ResponseType::Ok
            && matches!(
                request.data,
                RequestType::Heartbeat | RequestType::Append(_)
            )
        {
            response.result = ResponseType::OkReport(self.storage.local_failed_indices());
        }

        response
    }

    pub(crate) async fn response(
        &mut self,
        request: &Request<T>,
        response: &Response,
    ) -> ServerResult<Option<Vec<Request<T>>>> {
        use ClusterState::*;
        use RequestType::*;
        use ResponseType::CommitError;
        use ResponseType::LogMismatch;
        use ResponseType::Ok as OK;
        use ResponseType::OkReport;
        use ResponseType::PayloadTooLarge;
        use ResponseType::TermMismatch;
        use ResponseType::Unreachable;

        // WHY: a reply to a request of an earlier state (term) must not count for the current one.
        let current_term = if matches!(request.data, PreVote) {
            self.term + 1
        } else {
            self.term
        };
        if request.term != current_term && !matches!(response.result, TermMismatch(_)) {
            return Ok(None);
        }

        if let Leader = self.state
            && matches!(request.data, Heartbeat | Append(_))
        {
            let now = self.clock.instant();
            let node = self.node_mut(request.target);
            node.in_flight = None;

            // WHY: an answer proves the follower is reachable in this term, a transport failure does not.
            if !matches!(
                response.result,
                Unreachable | ResponseType::ClusterMismatch(_)
            ) {
                node.heard = now;
            }
        }

        match (&self.state, &request.data, &response.result) {
            (Election, PreVote, OK) => Ok(self.pre_vote_received(request).await),
            (Candidate, Vote, OK) => self.vote_received(request).await,
            (Leader, Heartbeat | Append(_), OkReport(follower_failed)) => {
                self.node_mut(request.target).append_failures = 0;

                let leader_failed = self.storage.local_failed_indices();
                let node_reconciled = self.node(request.target).exec_reconciled;
                // WHY: logs complete out of order, so one is compared only once both nodes executed it and all before it.
                let reconciled = self
                    .node(request.target)
                    .log_commit
                    .min(response.executed_index)
                    .min(self.storage.executed_index());

                let need_resync: Vec<u64> = follower_failed
                    .iter()
                    .filter(|idx| {
                        **idx > node_reconciled
                            && **idx <= reconciled
                            && !leader_failed.contains(idx)
                    })
                    .copied()
                    .collect();

                if !need_resync.is_empty() {
                    let dbs = self.storage.resolve_resync_targets(&need_resync).await;
                    let node = self.node_mut(request.target);
                    let mut new_dbs = false;
                    for db in dbs {
                        if !node.pending_resync_dbs.contains(&db)
                            && !node.sent_resync_dbs.contains(&db)
                        {
                            node.pending_resync_dbs.push(db);
                            new_dbs = true;
                        }
                    }
                    if new_dbs {
                        for &idx in &need_resync {
                            crate::warn!(
                                "[{}] Node {} follower-failed at log {}",
                                self.index,
                                request.target,
                                idx,
                            );
                        }
                    }
                }

                let follower_set: std::collections::HashSet<u64> =
                    follower_failed.iter().copied().collect();
                let node = self.node(request.target);
                let resynced_through = node.resynced_through;
                let backing_off = node
                    .resync_retry
                    .is_some_and(|at| self.clock.instant().duration_since(at) < self.term_timeout);
                // WHY: a failure already handed to a resync is not forced again on every heartbeat.
                let need_force = !backing_off
                    && leader_failed.iter().any(|&idx| {
                        idx > node_reconciled
                            && idx > resynced_through
                            && idx <= reconciled
                            && !follower_set.contains(&idx)
                    });

                if need_force {
                    crate::warn!(
                        "[{}] Node {} leader-failed divergence detected, forcing resync",
                        self.index,
                        request.target,
                    );
                    let node = self.node_mut(request.target);
                    node.force_resync = true;
                    node.resynced_through = reconciled;
                    node.resync_floor = node_reconciled;
                }

                {
                    let node = self.node(request.target);
                    if node.pending_resync_dbs.is_empty() && !node.force_resync && !backing_off {
                        self.node_mut(request.target).exec_reconciled =
                            node_reconciled.max(reconciled);
                    }
                }

                self.commit_and_catch_up(request).await
            }
            // WHY: followers of an older version answer a plain Ok.
            (Leader, Heartbeat | Append(_), OK) => {
                self.node_mut(request.target).append_failures = 0;
                self.commit_and_catch_up(request).await
            }
            (
                Leader,
                Resync | ResyncDbs(_),
                OK | CommitError(_) | Unreachable | PayloadTooLarge,
            ) => {
                if let RequestType::ResyncDbs(dbs) = &request.data {
                    self.node_mut(request.target)
                        .sent_resync_dbs
                        .retain(|db| !dbs.contains(db));
                }

                // WHY: an unanswered resync is retried, but only after a term timeout.
                if matches!(request.data, Resync) && !matches!(response.result, OK) {
                    let now = self.clock.instant();
                    let node = self.node_mut(request.target);
                    node.resynced_through = 0;
                    node.exec_reconciled = node.exec_reconciled.min(node.resync_floor);
                    node.resync_retry = Some(now);
                }
                Ok(None)
            }
            (Leader, Heartbeat | Append(_), LogMismatch(mismatch)) => {
                self.reconcile(request, mismatch).await
            }
            (_, _, TermMismatch(mismatch)) => {
                if let Some(remote_term) = mismatch.local
                    && remote_term > self.term
                {
                    if let Err(e) = self.save_term(remote_term).await {
                        crate::warn!(
                            "[{}] Failed to persist term {remote_term}: {}",
                            self.index,
                            e.description
                        );
                    }

                    self.abandon_leadership();
                    self.term = remote_term;
                    self.state = ClusterState::Election;
                    self.local_mut().timer = self.clock.instant();
                    self.election_timeout = self.first_election_timeout;
                }
                Ok(None)
            }
            (Leader, Heartbeat | Append(_), ResponseType::Resyncing) => {
                crate::info!(
                    "[{}] Node {} is resyncing, skipping append failure count",
                    self.index,
                    request.target,
                );
                self.node_mut(request.target).append_failures = 0;
                Ok(None)
            }
            // WHY: a node that is down is not diverged, it catches up via LogMismatch.
            (Leader, Heartbeat | Append(_), Unreachable) => Ok(None),
            // WHY: retrying an Append the path cannot carry loops forever, the Resync goes out alone
            // because a Heartbeat would trigger the same Append again.
            (Leader, Append(_), PayloadTooLarge) => {
                crate::warn!(
                    "[{}] Node {} rejected append as too large, forcing resync",
                    self.index,
                    request.target,
                );
                let exec_reconciled = self.node(request.target).exec_reconciled;
                let mut requests = vec![];
                self.push_resync_requests(
                    &mut requests,
                    request.target,
                    exec_reconciled,
                    true,
                    vec![],
                );
                Ok(Some(requests))
            }
            (Leader, Heartbeat, PayloadTooLarge) => Ok(None),
            (Leader, Append(_), ResponseType::CommitError(e)) => {
                self.node_mut(request.target).append_failures += 1;
                let failures = self.node(request.target).append_failures;
                crate::info!(
                    "[{}] Node {} append failed ({}/{}): {}",
                    self.index,
                    request.target,
                    failures,
                    APPEND_FAILURE_THRESHOLD,
                    e
                );
                if failures >= APPEND_FAILURE_THRESHOLD {
                    self.node_mut(request.target).force_resync = true;
                    self.node_mut(request.target).append_failures = 0;
                    crate::warn!(
                        "[{}] Node {} exceeded append failure threshold, forcing resync",
                        self.index,
                        request.target,
                    );
                }
                Ok(None)
            }
            (_, _, ResponseType::CommitError(e)) => {
                crate::info!(
                    "[{}] Node {} commit error: {}",
                    self.index,
                    request.target,
                    e
                );
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    async fn reconcile(
        &mut self,
        request: &Request<T>,
        mismatch: &LogMismatch,
    ) -> ServerResult<Option<Vec<Request<T>>>> {
        let target = request.target;
        let commit = mismatch
            .commit
            .local
            .unwrap_or(self.node(target).log_commit);
        let mut logs = self.storage.logs(commit).await?;

        // WHY: an entry the follower got through resync (e.g. too large to append) is not resent.
        if let (Some(index), Some(term)) = (mismatch.index.local, mismatch.term.local)
            && index > commit
            && logs
                .iter()
                .any(|log| log.index == index && log.term == term)
        {
            logs.retain(|log| log.index > index);
            return self.send_logs(target, index, logs).await;
        }

        self.send_logs(target, commit, logs).await
    }

    async fn commit_and_catch_up(
        &mut self,
        request: &Request<T>,
    ) -> ServerResult<Option<Vec<Request<T>>>> {
        let target = request.target;
        let mut requests = self.commit(request).await?.unwrap_or_default();

        let node = self.node(target);
        if node.log_index < self.local().log_index {
            let from_index = node.log_index;
            if let Some(append) = self.append_from(target, from_index).await? {
                requests.extend(append);
            }
        } else if node.log_commit < self.local().log_commit {
            requests.extend(self.heartbeat_to(target));
        }

        Ok((!requests.is_empty()).then_some(requests))
    }

    async fn append_from(
        &mut self,
        target: u64,
        from_index: u64,
    ) -> ServerResult<Option<Vec<Request<T>>>> {
        let logs = self.storage.logs(from_index).await?;
        self.send_logs(target, from_index, logs).await
    }

    async fn send_logs(
        &mut self,
        target: u64,
        from_index: u64,
        logs: Vec<Log<T>>,
    ) -> ServerResult<Option<Vec<Request<T>>>> {
        if (logs.is_empty() && self.local().log_index > from_index)
            || (!logs.is_empty() && logs[0].index > from_index + 1)
        {
            let earliest = logs.first().map(|l| l.index).unwrap_or(0);
            crate::warn!(
                "[{}] Node {} is too far behind (needs index {}, earliest available is {}). Forcing resync.",
                self.index,
                target,
                from_index,
                earliest
            );
            self.node_mut(target).force_resync = true;
            return Ok(None);
        }

        let exec_reconciled = self.node(target).exec_reconciled;
        let mut request = Request {
            hash: self.hash,
            index: self.index,
            target,
            term: self.term,
            log_index: self.local().log_index,
            log_term: self.local().log_term,
            log_commit: self.local().log_commit,
            prune_index: self.storage.prune_index(),
            exec_reconciled,
            data: RequestType::Append(vec![]),
        };
        let overhead = request.serialized_size();
        let logs = self.within_append_budget(target, logs, overhead);

        // WHY: the leader records the header as the follower's state on success.
        if let Some(last) = logs.last() {
            request.log_index = last.index;
            request.log_term = last.term;
            request.log_commit = request.log_commit.min(last.index);
        }
        request.data = RequestType::Append(logs);

        let now = self.clock.instant();
        let node = self.node_mut(target);
        node.timer = now;
        node.in_flight = Some(node.timer);
        let resync_dbs = std::mem::take(&mut node.pending_resync_dbs);
        let force_resync = node.force_resync;
        node.force_resync = false;

        let mut requests = vec![request];

        self.push_resync_requests(
            &mut requests,
            target,
            exec_reconciled,
            force_resync,
            resync_dbs,
        );

        Ok(Some(requests))
    }

    // WHY: at least one entry is kept so an oversized entry gets a chance and a 413 falls back to resync.
    fn within_append_budget(
        &self,
        target: u64,
        mut logs: Vec<Log<T>>,
        overhead: u64,
    ) -> Vec<Log<T>> {
        let mut size = overhead;
        let mut count = 0;

        for log in &logs {
            let log_size = log.serialized_size();

            if size + log_size > self.max_append_size {
                if count > 0 {
                    break;
                }

                crate::warn!(
                    "[{}] Log {} for node {} needs a {} byte append, over cluster_max_append_size ({})",
                    self.index,
                    log.index,
                    target,
                    size + log_size,
                    self.max_append_size,
                );
            }

            size += log_size;
            count += 1;
        }

        logs.truncate(count);
        logs
    }

    fn pre_election(&mut self) -> Vec<Request<T>> {
        self.nodes
            .iter_mut()
            .filter(|node| self.index != node.index)
            .for_each(|node| {
                node.voted = false;
            });
        self.nodes
            .iter()
            .filter(|node| self.index != node.index)
            .map(|node| Request {
                hash: self.hash,
                index: self.index,
                target: node.index,
                term: self.term + 1,
                log_index: self.local().log_index,
                log_term: self.local().log_term,
                log_commit: self.local().log_commit,
                prune_index: 0,
                exec_reconciled: 0,
                data: RequestType::PreVote,
            })
            .collect()
    }

    fn pre_vote_request(&self, request: &Request<T>) -> Result<Response, Response> {
        self.validate_hash(request)?;

        match self.state {
            ClusterState::Leader => Err(Response::new(
                request.index,
                ResponseType::LeaderMismatch(MismatchedValues {
                    local: Some(self.index),
                    requested: None,
                }),
            )),
            ClusterState::Follower(leader)
                if self.clock.instant().duration_since(self.local().timer) <= self.term_timeout =>
            {
                Err(Response::new(
                    request.index,
                    ResponseType::LeaderMismatch(MismatchedValues {
                        local: Some(leader),
                        requested: None,
                    }),
                ))
            }
            _ => {
                self.validate_log_for_vote(request)?;
                Self::ok(request)
            }
        }
    }

    async fn pre_vote_received(&mut self, request: &Request<T>) -> Option<Vec<Request<T>>> {
        self.node_mut(request.target).voted = true;

        let votes = self.nodes.iter().filter(|node| node.voted).count() as u64;
        let quorum = self.size / 2;

        if votes > quorum {
            self.local_mut().timer = self.clock.instant();

            return match self.election().await {
                Ok(requests) => Some(requests),
                Err(e) => {
                    crate::warn!(
                        "[{}] Failed to persist the term of the election: {}",
                        self.index,
                        e.description
                    );
                    None
                }
            };
        }

        None
    }

    // WHY: the node votes for itself, a restart must not let it vote again in the term.
    async fn election(&mut self) -> ServerResult<Vec<Request<T>>> {
        self.save_term(self.term + 1).await?;
        self.term += 1;
        self.state = ClusterState::Candidate;
        self.nodes
            .iter_mut()
            .filter(|node| self.index != node.index)
            .for_each(|node| {
                node.voted = false;
            });
        let requests = self
            .nodes
            .iter()
            .filter(|node| self.index != node.index)
            .map(|node| Request {
                hash: self.hash,
                index: self.index,
                target: node.index,
                term: self.term,
                log_index: self.local().log_index,
                log_term: self.local().log_term,
                log_commit: self.local().log_commit,
                prune_index: 0,
                exec_reconciled: 0,
                data: RequestType::Vote,
            })
            .collect();

        Ok(requests)
    }

    async fn save_term(&mut self, term: u64) -> ServerResult<()> {
        if term > self.storage.current_term() {
            self.storage.set_current_term(term).await?;
        }

        Ok(())
    }

    async fn append_request(
        &mut self,
        request: &Request<T>,
        logs: &[Log<T>],
    ) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_term(request)?;
        self.become_follower(request).await?;
        self.update_node(
            request.index,
            request.log_index,
            request.log_term,
            request.log_commit,
        );

        for log in logs {
            if self.validate_log_append(request, log).await? {
                self.append_storage(log)
                    .await
                    .map_err(|e| self.commit_error(request, e.description))?;
            }

            if log.index <= request.log_commit && self.local().log_commit < log.index {
                self.commit_storage(log.index)
                    .await
                    .map_err(|e| self.commit_error(request, e.description))?;
            }
        }

        if request.prune_index > 0
            && let Err(e) = self.storage.prune(request.prune_index).await
        {
            crate::warn!("Failed to prune cluster log: {:?}", e);
        }

        Self::ok(request)
    }

    async fn append_storage(&mut self, log: &Log<T>) -> ServerResult<()> {
        self.storage.append(log.clone(), None).await?;
        self.local_mut().log_index = log.index;
        self.local_mut().log_term = log.term;
        Ok(())
    }

    async fn commit_storage(&mut self, index: u64) -> ServerResult<()> {
        self.storage.commit(index).await?;
        self.local_mut().log_commit = index;
        Ok(())
    }

    async fn commit(&mut self, request: &Request<T>) -> ServerResult<Option<Vec<Request<T>>>> {
        self.node_mut(request.target).log_index = request.log_index;
        self.node_mut(request.target).log_term = request.log_term;
        self.node_mut(request.target).log_commit = request.log_commit;

        let quorum = self.size / 2 + 1;
        let mut heartbeats = None;

        // WHY: counting replicas commits only an entry of the current term (Raft paper, figure 8).
        if self.local().log_commit < request.log_index
            && request.log_term == self.term
            && self
                .nodes
                .iter()
                .filter(|node| node.log_index >= request.log_index)
                .count() as u64
                >= quorum
        {
            self.commit_storage(request.log_index).await?;
            heartbeats = Some(self.heartbeat_no_timer(Some(request.target)));
        }

        let min_commit = self.nodes.iter().map(|n| n.log_commit).min().unwrap_or(0);
        let safety_cap = self.local().log_commit.saturating_sub(self.max_log_entries);
        let prune_to = min_commit.max(safety_cap).saturating_sub(1);

        if prune_to > self.storage.prune_index()
            && let Err(e) = self.storage.prune(prune_to).await
        {
            crate::warn!("Failed to prune cluster log: {:?}", e);
        }

        Ok(heartbeats)
    }

    fn heartbeat(&mut self) -> Vec<Request<T>> {
        let targets: Vec<u64> = self
            .nodes
            .iter()
            .filter(|node| {
                self.index != node.index
                    && !self.is_in_flight(node)
                    && self.clock.instant().duration_since(node.timer) > self.heartbeat_timeout
            })
            .map(|node| node.index)
            .collect();

        for &target in &targets {
            if self.node(target).in_flight.is_some() {
                crate::warn!(
                    "[{}] Node {} request got no response within {:?}, resending",
                    self.index,
                    target,
                    self.in_flight_timeout,
                );
            }
        }

        targets
            .into_iter()
            .flat_map(|target| self.heartbeat_to(target))
            .collect()
    }

    fn heartbeat_no_timer(&mut self, skip: Option<u64>) -> Vec<Request<T>> {
        let targets: Vec<u64> = self
            .nodes
            .iter()
            .filter(|node| {
                self.index != node.index && Some(node.index) != skip && !self.is_in_flight(node)
            })
            .map(|node| node.index)
            .collect();

        targets
            .into_iter()
            .flat_map(|target| self.heartbeat_to(target))
            .collect()
    }

    fn heartbeat_to(&mut self, target: u64) -> Vec<Request<T>> {
        let node = &mut self.nodes[target as usize];
        let resync_dbs = std::mem::take(&mut node.pending_resync_dbs);
        let force_resync = node.force_resync;
        let exec_reconciled = node.exec_reconciled;
        node.force_resync = false;
        node.timer = self.clock.instant();
        node.in_flight = Some(node.timer);

        let mut requests = vec![Request {
            hash: self.hash,
            index: self.index,
            target,
            term: self.term,
            log_index: self.local().log_index,
            log_term: self.local().log_term,
            log_commit: self.local().log_commit,
            prune_index: self.storage.prune_index(),
            exec_reconciled,
            data: RequestType::Heartbeat,
        }];

        self.push_resync_requests(
            &mut requests,
            target,
            exec_reconciled,
            force_resync,
            resync_dbs,
        );

        requests
    }

    fn push_resync_requests(
        &mut self,
        requests: &mut Vec<Request<T>>,
        target: u64,
        exec_reconciled: u64,
        force_resync: bool,
        resync_dbs: Vec<(String, String)>,
    ) {
        if force_resync {
            requests.push(Request {
                hash: self.hash,
                index: self.index,
                target,
                term: self.term,
                log_index: self.local().log_index,
                log_term: self.local().log_term,
                log_commit: self.local().log_commit,
                prune_index: 0,
                exec_reconciled,
                data: RequestType::Resync,
            });
        }

        if !resync_dbs.is_empty() {
            let sent = &mut self.node_mut(target).sent_resync_dbs;
            for db in &resync_dbs {
                if !sent.contains(db) {
                    sent.push(db.clone());
                }
            }
            requests.push(Request {
                hash: self.hash,
                index: self.index,
                target,
                term: self.term,
                log_index: self.local().log_index,
                log_term: self.local().log_term,
                log_commit: self.local().log_commit,
                prune_index: 0,
                exec_reconciled,
                data: RequestType::ResyncDbs(resync_dbs),
            });
        }
    }

    async fn heartbeat_request(&mut self, request: &Request<T>) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_term(request)?;
        self.become_follower(request).await?;
        self.validate_log(request)?;
        self.update_node(
            request.index,
            request.log_index,
            request.log_term,
            request.log_commit,
        );

        if self.local().log_commit < request.log_commit {
            self.commit_storage(request.log_commit)
                .await
                .map_err(|e| self.commit_error(request, e.description))?;
        }

        if request.prune_index > 0
            && let Err(e) = self.storage.prune(request.prune_index).await
        {
            crate::warn!("Failed to prune cluster log: {:?}", e);
        }

        Self::ok(request)
    }

    async fn resync_request(&mut self, request: &Request<T>) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_term(request)?;
        self.become_follower(request).await?;

        if self.local().log_index != request.log_index || self.local().log_term != request.log_term
        {
            self.needs_resync = true;
        }

        Self::ok(request)
    }

    async fn resync_dbs_request(&mut self, request: &Request<T>) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_term(request)?;
        self.become_follower(request).await?;
        Self::ok(request)
    }

    fn commit_error(&mut self, request: &Request<T>, error: String) -> Response {
        Response::new(request.index, ResponseType::CommitError(error))
    }

    async fn become_follower(&mut self, request: &Request<T>) -> Result<(), Response> {
        self.save_term(request.term)
            .await
            .map_err(|e| self.commit_error(request, e.description))?;
        self.abandon_leadership();
        self.term = request.term;
        self.state = ClusterState::Follower(request.index);
        Ok(())
    }

    async fn vote_received(
        &mut self,
        request: &Request<T>,
    ) -> ServerResult<Option<Vec<Request<T>>>> {
        self.node_mut(request.target).voted = true;

        let votes = self.nodes.iter().filter(|node| node.voted).count() as u64;
        let quorum = self.size / 2;

        if votes > quorum {
            self.state = ClusterState::Leader;
            self.term = request.term;
            let local = self.index;
            self.nodes
                .iter_mut()
                .filter(|node| node.index != local)
                .for_each(|node| {
                    node.in_flight = None;
                    node.log_index = 0;
                    node.log_term = 0;
                    node.log_commit = 0;
                    node.resynced_through = 0;
                    node.resync_retry = None;
                    node.heard = self.clock.instant();
                });

            // WHY: an entry of the new term is the only one that can commit the earlier-term entries.
            let noop = self.storage.noop();
            let mut requests = match self.append(noop, None).await {
                Ok(requests) => requests,
                Err(e) => {
                    crate::warn!(
                        "[{}] Failed to append the entry of the new term: {}",
                        self.index,
                        e.description
                    );
                    self.step_down();
                    return Ok(None);
                }
            };
            requests.extend(self.heartbeat_no_timer(None));
            return Ok(Some(requests));
        }

        Ok(None)
    }

    fn step_down_window(&self) -> Duration {
        #[cfg(test)]
        return self.term_timeout * rule::step_terms();

        #[cfg(not(test))]
        return self.term_timeout * STEP_DOWN_TERMS;
    }

    fn has_quorum(&self) -> bool {
        let heard = self
            .nodes
            .iter()
            .filter(|node| {
                node.index == self.index
                    || self.clock.instant().duration_since(node.heard) <= self.step_down_window()
            })
            .count() as u64;

        heard > self.size / 2
    }

    fn step_down(&mut self) {
        #[cfg(test)]
        rule::count_step_down();

        self.abandon_leadership();
        self.state = ClusterState::Election;
        self.local_mut().timer = self.clock.instant();
        self.election_timeout = self.first_election_timeout;
    }

    fn abandon_leadership(&mut self) {
        if let ClusterState::Leader = self.state {
            self.storage.abandon_pending();
        }
    }

    async fn vote_request(&mut self, request: &Request<T>) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_vote_state(request)?;
        self.validate_term_for_vote(request)?;
        self.validate_log_for_vote(request)?;
        // WHY: the vote must not leave the node before the term is stored, or a restart could vote again.
        self.save_term(request.term)
            .await
            .map_err(|e| self.commit_error(request, e.description))?;
        self.term = request.term;
        self.state = ClusterState::Voted(request.term);
        Self::ok(request)
    }

    fn validate_hash(&self, request: &Request<T>) -> Result<(), Response> {
        if self.hash != request.hash {
            return Err(Response::new(
                request.index,
                ResponseType::ClusterMismatch(MismatchedValues {
                    local: Some(self.hash),
                    requested: Some(request.hash),
                }),
            ));
        }

        Ok(())
    }

    fn validate_vote_state(&self, request: &Request<T>) -> Result<(), Response> {
        match self.state {
            ClusterState::Candidate if request.term > self.term => Ok(()),
            ClusterState::Leader | ClusterState::Candidate => Err(Response::new(
                request.index,
                ResponseType::LeaderMismatch(MismatchedValues {
                    local: Some(self.index),
                    requested: None,
                }),
            )),
            ClusterState::Follower(leader) => Err(Response::new(
                request.index,
                ResponseType::LeaderMismatch(MismatchedValues {
                    local: Some(leader),
                    requested: None,
                }),
            )),
            ClusterState::Voted(term) if request.term <= term => Err(Response::new(
                request.index,
                ResponseType::AlreadyVoted(MismatchedValues {
                    local: Some(term),
                    requested: Some(request.term),
                }),
            )),
            _ => Ok(()),
        }
    }

    fn validate_log(&self, request: &Request<T>) -> Result<(), Response> {
        if self.local().log_index != request.log_index || self.local().log_term != request.log_term
        {
            return Err(Response::new(
                request.index,
                ResponseType::LogMismatch(LogMismatch {
                    index: MismatchedValues {
                        local: Some(self.local().log_index),
                        requested: Some(request.log_index),
                    },
                    term: MismatchedValues {
                        local: Some(self.local().log_term),
                        requested: Some(request.log_term),
                    },
                    commit: MismatchedValues {
                        local: Some(self.local().log_commit),
                        requested: Some(request.log_commit),
                    },
                }),
            ));
        }

        Ok(())
    }

    async fn validate_log_append(
        &self,
        request: &Request<T>,
        log: &Log<T>,
    ) -> Result<bool, Response> {
        let local = self.local();

        if log.index == local.log_index + 1 {
            if log.term >= local.log_term && local.log_commit < log.index {
                return Ok(true);
            }
        } else if log.index <= local.log_index {
            // WHY: an entry of another term at the same index conflicts and replaces the uncommitted tail.
            match self.stored_term(log.index).await {
                Some(term) if term == log.term => return Ok(false),
                Some(_) if local.log_commit < log.index => return Ok(true),
                None if log.index <= local.log_commit => return Ok(false),
                _ => {}
            }
        }

        Err(Response::new(
            request.index,
            ResponseType::LogMismatch(LogMismatch {
                index: MismatchedValues {
                    local: Some(local.log_index),
                    requested: Some(log.index),
                },
                term: MismatchedValues {
                    local: Some(local.log_term),
                    requested: Some(log.term),
                },
                commit: MismatchedValues {
                    local: Some(local.log_commit),
                    requested: Some(log.index),
                },
            }),
        ))
    }

    async fn stored_term(&self, index: u64) -> Option<u64> {
        self.storage
            .logs(index - 1)
            .await
            .ok()?
            .first()
            .filter(|log| log.index == index)
            .map(|log| log.term)
    }

    // WHY: the candidate must hold every committed entry, that is the later last term or the same one and not a shorter log.
    fn candidate_up_to_date(&self, request: &Request<T>) -> bool {
        let local = self.local();

        #[cfg(test)]
        if rule::legacy() {
            return local.log_index <= request.log_index
                && local.log_term <= request.log_term
                && local.log_commit <= request.log_commit;
        }

        request.log_term > local.log_term
            || (request.log_term == local.log_term && request.log_index >= local.log_index)
    }

    fn validate_log_for_vote(&self, request: &Request<T>) -> Result<(), Response> {
        if !self.candidate_up_to_date(request) {
            return Err(Response::new(
                request.index,
                ResponseType::LogMismatch(LogMismatch {
                    index: MismatchedValues {
                        local: Some(self.local().log_index),
                        requested: Some(request.log_index),
                    },
                    term: MismatchedValues {
                        local: Some(self.local().log_term),
                        requested: Some(request.log_term),
                    },
                    commit: MismatchedValues {
                        local: Some(self.local().log_commit),
                        requested: Some(request.log_commit),
                    },
                }),
            ));
        }

        Ok(())
    }

    fn validate_term_for_vote(&self, request: &Request<T>) -> Result<(), Response> {
        if self.term >= request.term {
            return Err(Response::new(
                request.index,
                ResponseType::TermMismatch(MismatchedValues {
                    local: Some(self.term),
                    requested: Some(request.term),
                }),
            ));
        }

        Ok(())
    }

    fn validate_term(&self, request: &Request<T>) -> Result<(), Response> {
        if self.term > request.term {
            return Err(Response::new(
                request.index,
                ResponseType::TermMismatch(MismatchedValues {
                    local: Some(self.term),
                    requested: Some(request.term),
                }),
            ));
        }

        Ok(())
    }

    fn ok(request: &Request<T>) -> Result<Response, Response> {
        Ok(Response::new(request.index, ResponseType::Ok))
    }

    fn update_node(&mut self, index: u64, log_index: u64, log_term: u64, log_commit: u64) {
        self.node_mut(index).log_index = log_index;
        self.node_mut(index).log_term = log_term;
        self.node_mut(index).log_commit = log_commit;
    }

    fn is_in_flight(&self, node: &Node) -> bool {
        node.in_flight
            .is_some_and(|sent| self.clock.instant().duration_since(sent) < self.in_flight_timeout)
    }

    fn node(&self, index: u64) -> &Node {
        &self.nodes[index as usize]
    }

    fn node_mut(&mut self, index: u64) -> &mut Node {
        &mut self.nodes[index as usize]
    }

    fn local(&self) -> &Node {
        self.node(self.index)
    }

    fn local_mut(&mut self) -> &mut Node {
        self.node_mut(self.index)
    }
}

// WHY: the simulator compares the rule used before the standard Raft one with it.
#[cfg(test)]
pub(crate) mod rule {
    use std::cell::Cell;

    thread_local! {
        static LEGACY: Cell<bool> = const { Cell::new(false) };
        static STEP_TERMS: Cell<u32> = const { Cell::new(super::STEP_DOWN_TERMS) };
        static STEP_DOWNS: Cell<u64> = const { Cell::new(0) };
    }

    pub(crate) fn step_terms() -> u32 {
        STEP_TERMS.get()
    }

    pub(crate) fn set_step_terms(terms: u32) {
        STEP_TERMS.set(terms);
    }

    pub(crate) fn count_step_down() {
        STEP_DOWNS.set(STEP_DOWNS.get() + 1);
    }

    pub(crate) fn step_downs() -> u64 {
        STEP_DOWNS.get()
    }

    pub(crate) fn legacy() -> bool {
        LEGACY.get()
    }

    pub(crate) fn set_legacy(legacy: bool) {
        LEGACY.set(legacy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::TestClock;
    use std::collections::BTreeMap;
    use std::future::Future;
    use std::task::Context;
    use std::task::Poll;
    use std::task::Waker;

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);

        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("test storage must not suspend"),
        }
    }

    fn failure(what: &str) -> crate::server_error::ServerError {
        crate::server_error::ServerError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, what)
    }

    #[derive(Default, Clone)]
    struct MemStorage {
        logs: Vec<Log<u64>>,
        commit: u64,
        prune_index: u64,
        applied: Vec<(u64, u64, u64)>,
        failed: Vec<u64>,
        resolve_result: Vec<(String, String)>,
        cleared_up_to: u64,
        executed: Option<u64>,
        fail_append: bool,
        fail_commit: bool,
        fail_prune: bool,
        fail_logs: bool,
        pending: Vec<u64>,
        abandoned: u64,
        term: u64,
        fail_term: bool,
        volatile_term: bool,
        dynamic: bool,
        term_writes: u64,
    }

    impl MemStorage {
        // WHY: a resynced database carries the state of its logs, their failures are resolved with it.
        fn clear_db(&mut self, name: &str) {
            let logs = &self.logs;
            self.failed.retain(|idx| {
                !logs
                    .iter()
                    .any(|l| l.index == *idx && format!("db{}", l.data % 3) == name)
            });
        }
    }

    impl Storage<u64, ()> for MemStorage {
        async fn append(&mut self, log: Log<u64>, notifier: Option<()>) -> ServerResult<()> {
            if self.fail_append {
                return Err(failure("append failed"));
            }

            if notifier.is_some() {
                self.pending.push(log.index);
            }

            let commit = self.commit;
            self.logs
                .retain(|l| l.index < log.index || l.index <= commit);
            self.logs.push(log);
            Ok(())
        }

        async fn commit(&mut self, index: u64) -> ServerResult<()> {
            if self.fail_commit {
                return Err(failure("commit failed"));
            }

            for log in self
                .logs
                .iter()
                .filter(|l| l.index > self.commit && l.index <= index)
            {
                self.applied.push((log.index, log.term, log.data));
            }

            self.commit = index;
            self.pending.retain(|i| *i > index);
            Ok(())
        }

        async fn prune(&mut self, up_to_index: u64) -> ServerResult<()> {
            if self.fail_prune {
                return Err(failure("prune failed"));
            }

            let ceiling = up_to_index
                .min(self.log_index().saturating_sub(1))
                .min(self.executed_index())
                .max(self.prune_index);
            self.logs.retain(|log| log.index > ceiling);
            self.prune_index = ceiling;
            Ok(())
        }

        fn log_index(&self) -> u64 {
            self.logs
                .last()
                .map(|log| log.index)
                .unwrap_or(self.prune_index)
        }

        fn log_term(&self) -> u64 {
            self.logs.last().map(|log| log.term).unwrap_or(0)
        }

        fn log_commit(&self) -> u64 {
            self.commit
        }

        fn prune_index(&self) -> u64 {
            self.prune_index
        }

        fn executed_index(&self) -> u64 {
            self.executed.unwrap_or(self.commit)
        }

        async fn logs(&self, index: u64) -> ServerResult<Vec<Log<u64>>> {
            if self.fail_logs {
                return Err(failure("logs failed"));
            }

            Ok(self
                .logs
                .iter()
                .filter(|l| l.index > index)
                .cloned()
                .collect())
        }

        fn local_failed_indices(&self) -> Vec<u64> {
            self.failed.clone()
        }

        async fn resolve_resync_targets(&self, indices: &[u64]) -> Vec<(String, String)> {
            if !self.dynamic {
                return self.resolve_result.clone();
            }

            let mut dbs: Vec<(String, String)> = vec![];

            for log in self
                .logs
                .iter()
                .filter(|l| indices.contains(&l.index) && l.data != 0)
            {
                let pair = ("owner".to_string(), format!("db{}", log.data % 3));

                if !dbs.contains(&pair) {
                    dbs.push(pair);
                }
            }

            dbs
        }

        async fn clear_failed_up_to(&mut self, up_to: u64) {
            self.cleared_up_to = up_to;
            self.failed.retain(|&idx| idx > up_to);
        }

        fn current_term(&self) -> u64 {
            self.term
        }

        async fn set_current_term(&mut self, term: u64) -> ServerResult<()> {
            if self.fail_term {
                return Err(failure("term failed"));
            }

            self.term_writes += 1;

            if !self.volatile_term {
                self.term = term;
            }

            Ok(())
        }

        fn noop(&self) -> u64 {
            0
        }

        fn abandon_pending(&mut self) {
            self.abandoned += self.pending.len() as u64;
            self.pending.clear();
        }
    }

    type TestCluster = Cluster<u64, (), MemStorage, TestClock>;

    thread_local! {
        // WHY: the nodes of a test or a simulation run share one time, which only the test moves.
        static CLOCK: TestClock = TestClock::new();
    }

    fn clock() -> TestClock {
        CLOCK.with(TestClock::clone)
    }

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    fn settings_with(index: u64, size: u64, max_log_entries: u64) -> ClusterSettings {
        ClusterSettings {
            index,
            size,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: ms(100),
            term_timeout: ms(300),
            max_log_entries,
            max_append_size: u64::MAX,
            in_flight_timeout: Duration::from_secs(2),
        }
    }

    fn settings(index: u64, size: u64) -> ClusterSettings {
        settings_with(index, size, 1000)
    }

    fn log(index: u64, term: u64) -> Log<u64> {
        Log {
            db_id: None,
            index,
            term,
            data: index,
        }
    }

    fn storage(entries: &[(u64, u64)], commit: u64) -> MemStorage {
        MemStorage {
            logs: entries.iter().map(|(i, t)| log(*i, *t)).collect(),
            commit,
            ..Default::default()
        }
    }

    fn node(index: u64, size: u64, storage: MemStorage) -> TestCluster {
        Cluster::new(storage, settings(index, size), clock())
    }

    fn leader(index: u64, size: u64, term: u64, storage: MemStorage) -> TestCluster {
        let mut cluster = node(index, size, storage);
        cluster.state = ClusterState::Leader;
        cluster.term = term;
        cluster
    }

    fn follower(index: u64, size: u64, term: u64, leader: u64, storage: MemStorage) -> TestCluster {
        let mut cluster = node(index, size, storage);
        cluster.state = ClusterState::Follower(leader);
        cluster.term = term;
        cluster
    }

    fn request(
        from: u64,
        to: u64,
        term: u64,
        last: (u64, u64),
        commit: u64,
        data: RequestType<u64>,
    ) -> Request<u64> {
        Request {
            hash: 123,
            index: from,
            target: to,
            term,
            log_index: last.0,
            log_term: last.1,
            log_commit: commit,
            prune_index: 0,
            exec_reconciled: 0,
            data,
        }
    }

    fn heartbeat(from: u64, to: u64, term: u64, last: (u64, u64), commit: u64) -> Request<u64> {
        request(from, to, term, last, commit, RequestType::Heartbeat)
    }

    fn append_of(
        from: u64,
        to: u64,
        term: u64,
        entries: &[(u64, u64)],
        commit: u64,
    ) -> Request<u64> {
        let last = entries.last().copied().unwrap_or((0, 0));
        request(
            from,
            to,
            term,
            last,
            commit,
            RequestType::Append(entries.iter().map(|(i, t)| log(*i, *t)).collect()),
        )
    }

    fn vote(from: u64, to: u64, term: u64, last: (u64, u64), commit: u64) -> Request<u64> {
        request(from, to, term, last, commit, RequestType::Vote)
    }

    fn pre_vote(from: u64, to: u64, term: u64, last: (u64, u64), commit: u64) -> Request<u64> {
        request(from, to, term, last, commit, RequestType::PreVote)
    }

    fn reply(result: ResponseType) -> Response {
        Response::new(0, result)
    }

    fn sent_indices(request: &Request<u64>) -> Vec<u64> {
        match &request.data {
            RequestType::Append(logs) => logs.iter().map(|log| log.index).collect(),
            _ => vec![],
        }
    }

    fn mismatch_of(index: (u64, u64), term: (u64, u64), commit: (u64, u64)) -> ResponseType {
        let values = |(local, requested): (u64, u64)| MismatchedValues {
            local: Some(local),
            requested: Some(requested),
        };

        ResponseType::LogMismatch(LogMismatch {
            index: values(index),
            term: values(term),
            commit: values(commit),
        })
    }

    fn term_mismatch(local: u64, requested: u64) -> ResponseType {
        ResponseType::TermMismatch(MismatchedValues {
            local: Some(local),
            requested: Some(requested),
        })
    }

    fn committed_data(cluster: &TestCluster) -> Vec<u64> {
        cluster.storage.applied.iter().map(|a| a.2).collect()
    }

    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }

        fn chance(&mut self, per_mille: u64) -> bool {
            self.below(1000) < per_mille
        }
    }

    fn copy_request(request: &Request<u64>) -> Request<u64> {
        crate::wire::decode(&crate::wire::encode(request)).unwrap()
    }

    fn copy_response(response: &Response) -> Response {
        crate::wire::decode(&crate::wire::encode(response)).unwrap()
    }

    #[derive(Clone, Copy)]
    struct Faults {
        drop: u64,
        duplicate: u64,
        unreachable: u64,
        max_delay_ms: u64,
        partition: u64,
        crash: u64,
        write: u64,
        flaky: u64,
        cut: u64,
        hold: u64,
        down_hold: u64,
        churn: u64,
        slow: u64,
        exec: bool,
        exec_lag: u64,
        exec_fail: u64,
        small_appends: bool,
    }

    const QUIET: Faults = Faults {
        drop: 0,
        duplicate: 0,
        unreachable: 0,
        max_delay_ms: 0,
        partition: 0,
        crash: 0,
        write: 0,
        flaky: 0,
        cut: 0,
        hold: 0,
        down_hold: 0,
        churn: 0,
        slow: 0,
        exec: false,
        exec_lag: 0,
        exec_fail: 0,
        small_appends: false,
    };

    const CALM: Faults = Faults { write: 20, ..QUIET };

    const NETWORK: Faults = Faults {
        drop: 100,
        duplicate: 80,
        unreachable: 500,
        max_delay_ms: 300,
        partition: 5,
        ..CALM
    };

    const CRASHES: Faults = Faults {
        crash: 5,
        ..NETWORK
    };

    const HEAVY: Faults = Faults {
        drop: 300,
        duplicate: 250,
        unreachable: 300,
        max_delay_ms: 1500,
        partition: 20,
        crash: 10,
        write: 30,
        ..CALM
    };

    const BUSY: Faults = Faults {
        drop: 50,
        duplicate: 50,
        partition: 10,
        crash: 8,
        write: 60,
        ..NETWORK
    };

    // WHY: each directed link drops its own share of the packets and some links are cut one way only.
    const FLAKY_LINKS: Faults = Faults {
        flaky: 400,
        cut: 400,
        partition: 15,
        crash: 4,
        write: 40,
        ..NETWORK
    };

    const LONG_PARTITIONS: Faults = Faults {
        partition: 8,
        hold: 800,
        crash: 3,
        write: 40,
        ..NETWORK
    };

    const LEADER_CHURN: Faults = Faults {
        churn: 12,
        crash: 25,
        down_hold: 150,
        write: 40,
        ..NETWORK
    };

    const LAGGING_PRUNE: Faults = Faults {
        crash: 4,
        down_hold: 1500,
        write: 80,
        partition: 4,
        hold: 400,
        ..NETWORK
    };

    const SLOW_FOLLOWER: Faults = Faults {
        slow: 1200,
        write: 60,
        crash: 3,
        ..NETWORK
    };

    const EXEC_FAILURES: Faults = Faults {
        exec: true,
        exec_lag: 700,
        exec_fail: 150,
        write: 60,
        crash: 4,
        ..NETWORK
    };

    // WHY: one entry per append makes the leader acknowledge a catch-up at an entry of an earlier term.
    const CHOPPY: Faults = Faults {
        small_appends: true,
        churn: 10,
        crash: 15,
        down_hold: 100,
        write: 80,
        partition: 10,
        ..NETWORK
    };

    const EVERYTHING: Faults = Faults {
        flaky: 300,
        cut: 300,
        hold: 400,
        down_hold: 400,
        churn: 6,
        slow: 800,
        exec: true,
        exec_lag: 600,
        exec_fail: 100,
        write: 60,
        crash: 8,
        partition: 12,
        ..HEAVY
    };

    #[derive(Debug)]
    enum Failure {
        Safety(String),
        Liveness(String),
    }

    impl std::fmt::Display for Failure {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Failure::Safety(message) | Failure::Liveness(message) => f.write_str(message),
            }
        }
    }

    macro_rules! ensure {
        ($condition:expr, $($message:tt)+) => {
            if !$condition {
                return Err(Failure::Safety(format!($($message)+)));
            }
        };
    }

    #[derive(Default, Clone, Debug)]
    struct Stats {
        steps: u64,
        leaderless_steps: u64,
        elections: u64,
        committed: u64,
        resync_requests: u64,
        db_resync_requests: u64,
        snapshots: u64,
        rounds_to_leader: u64,
        rounds_to_converge: u64,
        quiet_resync_requests: u64,
        max_db_repeat: u64,
    }

    enum Kind {
        Request(Request<u64>),
        Response(Request<u64>, Response),
    }

    struct Packet {
        ready_at: u64,
        kind: Kind,
    }

    struct SimNode {
        cluster: TestCluster,
        up: bool,
        max_commit: u64,
    }

    struct Sim {
        seed: u64,
        rng: Rng,
        size: u64,
        max_log_entries: u64,
        nodes: Vec<SimNode>,
        packets: Vec<Packet>,
        group: Vec<u64>,
        cuts: Vec<(u64, u64)>,
        link_drop: Vec<Vec<u64>>,
        down_until: Vec<u64>,
        partition_until: u64,
        append_budget: u64,
        db_resyncs: BTreeMap<(u64, String), u64>,
        slow_node: usize,
        flaky_node: usize,
        faults: Faults,
        committed: BTreeMap<u64, (u64, u64)>,
        commit_term: BTreeMap<u64, u64>,
        leaders: BTreeMap<u64, u64>,
        now_ms: u64,
        next_value: u64,
        steps: u64,
        stats: Stats,
    }

    impl Sim {
        fn new(seed: u64, size: u64, faults: Faults, max_log_entries: u64) -> Self {
            let mut rng = Rng::new(seed);
            let count = size as usize;
            let link_drop = (0..count)
                .map(|a| {
                    (0..count)
                        .map(|b| {
                            if a != b && faults.flaky > 0 {
                                rng.below(faults.flaky + 1)
                            } else {
                                0
                            }
                        })
                        .collect()
                })
                .collect();
            let slow_node = rng.below(size) as usize;
            let flaky_node = rng.below(size) as usize;
            let append_budget = if faults.small_appends {
                request(0, 1, 1, (0, 0), 0, RequestType::Append(vec![])).serialized_size()
                    + log(1, 1).serialized_size()
            } else {
                u64::MAX
            };

            let mut sim = Self {
                seed,
                rng,
                size,
                max_log_entries,
                nodes: vec![],
                packets: vec![],
                group: vec![0; count],
                cuts: vec![],
                link_drop,
                down_until: vec![0; count],
                partition_until: 0,
                append_budget,
                db_resyncs: BTreeMap::new(),
                slow_node,
                flaky_node,
                faults,
                committed: BTreeMap::new(),
                commit_term: BTreeMap::new(),
                leaders: BTreeMap::new(),
                now_ms: 0,
                next_value: 1,
                steps: 0,
                stats: Stats::default(),
            };

            for i in 0..count {
                let storage = MemStorage {
                    executed: faults.exec.then_some(0),
                    dynamic: faults.exec,
                    ..Default::default()
                };
                sim.nodes.push(SimNode {
                    cluster: sim.cluster(i, storage),
                    up: true,
                    max_commit: 0,
                });
            }

            sim
        }

        fn cluster(&self, i: usize, storage: MemStorage) -> TestCluster {
            let mut cluster = Cluster::new(
                storage,
                settings_with(i as u64, self.size, self.max_log_entries),
                clock(),
            );
            cluster.max_append_size = self.append_budget;
            cluster
        }

        // WHY: the term is only kept in memory, the control that proves the simulator sees a double vote.
        fn volatile(mut self) -> Self {
            for node in &mut self.nodes {
                node.cluster.storage.volatile_term = true;
            }

            self
        }

        fn enqueue(&mut self, kind: Kind) {
            let mut delay = self.rng.below(self.faults.max_delay_ms + 1);

            if self.faults.slow > 0 {
                let destination = match &kind {
                    Kind::Request(request) => request.target,
                    Kind::Response(request, _) => request.index,
                };

                if destination as usize == self.slow_node {
                    delay += self.rng.below(self.faults.slow + 1);
                }
            }

            self.packets.push(Packet {
                ready_at: self.now_ms + delay,
                kind,
            });
        }

        fn send(&mut self, requests: Vec<Request<u64>>) {
            for request in requests {
                match request.data {
                    RequestType::Resync => self.stats.resync_requests += 1,
                    RequestType::ResyncDbs(ref dbs) => {
                        self.stats.db_resync_requests += 1;

                        for (_, name) in dbs {
                            *self
                                .db_resyncs
                                .entry((request.target, name.clone()))
                                .or_default() += 1;
                        }
                    }
                    _ => {}
                }

                self.enqueue(Kind::Request(request));
            }
        }

        fn linked(&self, from: u64, to: u64) -> bool {
            self.group[from as usize] == self.group[to as usize] && !self.cuts.contains(&(from, to))
        }

        fn lossy(&mut self, from: u64, to: u64) -> bool {
            let per_mille = self.link_drop[from as usize][to as usize];
            per_mille > 0 && self.rng.chance(per_mille)
        }

        fn tick(&mut self) {
            self.now_ms += 10;
            clock().advance(ms(10));

            for i in 0..self.nodes.len() {
                if self.nodes[i].up
                    && let Some(requests) = self.nodes[i].cluster.process()
                {
                    self.send(requests);
                }
            }
        }

        fn deliver(&mut self, position: usize) {
            match self.packets.swap_remove(position).kind {
                Kind::Request(request) => self.deliver_request(request),
                Kind::Response(request, response) => self.deliver_response(request, response),
            }
        }

        fn deliver_request(&mut self, request: Request<u64>) {
            let target = request.target as usize;

            if !self.nodes[target].up
                || !self.linked(request.index, request.target)
                || self.lossy(request.index, request.target)
            {
                if (request.is_append() || request.is_heartbeat() || request.resync_dbs().is_some())
                    && self.rng.chance(self.faults.unreachable)
                {
                    let response = Response::new(request.index, ResponseType::Unreachable);
                    self.enqueue(Kind::Response(request, response));
                }

                return;
            }

            if self.rng.chance(self.faults.duplicate) {
                self.enqueue(Kind::Request(copy_request(&request)));
            }

            let node = &mut self.nodes[target];
            let mut response = block_on(node.cluster.request(&request));
            response.executed_index = node.cluster.storage.executed_index();

            if let Some(dbs) = request.resync_dbs() {
                for (_, name) in dbs {
                    node.cluster.storage.clear_db(name);
                }
            }

            if node.cluster.needs_resync() {
                self.resync(target);
            }

            if self.rng.chance(self.faults.drop) || self.lossy(request.target, request.index) {
                return;
            }

            if self.rng.chance(self.faults.duplicate) {
                self.enqueue(Kind::Response(
                    copy_request(&request),
                    copy_response(&response),
                ));
            }

            self.enqueue(Kind::Response(request, response));
        }

        fn deliver_response(&mut self, request: Request<u64>, response: Response) {
            let from = request.index as usize;
            let reachable = response.result == ResponseType::Unreachable
                || self.linked(request.target, request.index);

            if self.nodes[from].up && reachable {
                let node = &mut self.nodes[from];

                if let Some(requests) =
                    block_on(node.cluster.response(&request, &response)).unwrap()
                {
                    self.send(requests);
                }
            }
        }

        fn resync(&mut self, target: usize) {
            self.stats.snapshots += 1;
            let source = (0..self.nodes.len()).find(|i| {
                self.nodes[*i].up && matches!(self.nodes[*i].cluster.state, ClusterState::Leader)
            });

            if let Some(source) = source {
                let mut storage = self.nodes[source].cluster.storage.clone();
                let node = &mut self.nodes[target].cluster;
                storage.pending.clear();
                storage.term = storage.term.max(node.storage.term);
                node.storage = storage;
                node.refresh_local_from_storage();
            }

            self.nodes[target].cluster.clear_needs_resync();
        }

        fn write(&mut self) {
            let leaders: Vec<usize> = (0..self.nodes.len())
                .filter(|i| self.nodes[*i].up && self.nodes[*i].cluster.leader() == Some(*i as u64))
                .collect();

            if leaders.is_empty() {
                return;
            }

            let i = leaders[self.rng.below(leaders.len() as u64) as usize];
            let value = self.next_value;
            self.next_value += 1;
            let requests = block_on(self.nodes[i].cluster.append(value, Some(()))).unwrap();
            self.send(requests);
        }

        fn exec_node(&mut self, i: usize) {
            if !self.nodes[i].up {
                return;
            }

            let fail = if i == self.flaky_node {
                self.faults.exec_fail
            } else {
                self.faults.exec_fail / 10
            };

            loop {
                let storage = &self.nodes[i].cluster.storage;
                let next = storage.executed.unwrap_or(storage.commit) + 1;

                if next > storage.commit || self.rng.chance(self.faults.exec_lag) {
                    break;
                }

                let data = storage
                    .logs
                    .iter()
                    .find(|log| log.index == next)
                    .map(|log| log.data);
                // WHY: some logs fail on every node (a rejected query), the others only on the flaky one.
                let failed = data.is_some_and(|data| data % 13 == 7 || self.rng.chance(fail));
                let storage = &mut self.nodes[i].cluster.storage;

                if failed {
                    storage.failed.push(next);
                }

                storage.executed = Some(next);
            }
        }

        fn restart(&mut self, i: usize) {
            let storage = self.nodes[i].cluster.storage.clone();
            self.nodes[i].cluster = self.cluster(i, storage);
            self.nodes[i].up = true;
        }

        fn crash(&mut self, i: usize) {
            self.nodes[i].up = false;
            self.nodes[i].cluster.storage.pending.clear();

            if self.faults.down_hold > 0 {
                self.down_until[i] = self.steps + self.rng.below(self.faults.down_hold + 1);
            }
        }

        fn crash_or_restart(&mut self) {
            let i = self.rng.below(self.size) as usize;

            if !self.nodes[i].up {
                if self.steps >= self.down_until[i] {
                    self.restart(i);
                }
            } else {
                self.crash(i);
            }
        }

        fn crash_leader(&mut self) {
            let leader = (0..self.nodes.len()).find(|i| {
                self.nodes[*i].up && matches!(self.nodes[*i].cluster.state, ClusterState::Leader)
            });

            if let Some(leader) = leader {
                self.crash(leader);
            }
        }

        fn repartition(&mut self) {
            if self.steps < self.partition_until {
                return;
            }

            self.cuts.clear();
            self.group = if self.rng.chance(400) {
                vec![0; self.nodes.len()]
            } else {
                self.partition_until = self.steps + self.rng.below(self.faults.hold + 1);
                (0..self.size).map(|_| self.rng.below(2)).collect()
            };

            if self.faults.cut > 0 && self.rng.chance(self.faults.cut) {
                let from = self.rng.below(self.size);
                let to = self.rng.below(self.size);
                self.cuts.push((from, to));
            }
        }

        fn leaderless(&self) -> bool {
            let quorum = self.size / 2 + 1;

            (0..2).any(|group| {
                let members: Vec<&SimNode> = (0..self.nodes.len())
                    .filter(|i| self.nodes[*i].up && self.group[*i] == group)
                    .map(|i| &self.nodes[i])
                    .collect();

                members.len() as u64 >= quorum
                    && !members
                        .iter()
                        .any(|node| matches!(node.cluster.state, ClusterState::Leader))
            })
        }

        fn step(&mut self) -> Result<(), Failure> {
            self.steps += 1;
            let now = self.now_ms;
            let ready: Vec<usize> = (0..self.packets.len())
                .filter(|i| self.packets[*i].ready_at <= now)
                .collect();

            if ready.is_empty() || self.rng.chance(350) {
                self.tick();
            } else {
                let pick = ready[self.rng.below(ready.len() as u64) as usize];
                self.deliver(pick);
            }

            if self.rng.chance(self.faults.write) {
                self.write();
            }

            if self.rng.chance(self.faults.crash) {
                self.crash_or_restart();
            }

            if self.rng.chance(self.faults.churn) {
                self.crash_leader();
            }

            if self.rng.chance(self.faults.partition) {
                self.repartition();
            }

            if self.faults.exec {
                let i = self.rng.below(self.size) as usize;
                self.exec_node(i);
            }

            if self.leaderless() {
                self.stats.leaderless_steps += 1;
            }

            self.check()
        }

        fn check(&mut self) -> Result<(), Failure> {
            let seed = self.seed;

            for i in 0..self.nodes.len() {
                let node = &mut self.nodes[i];
                let storage = &node.cluster.storage;
                ensure!(
                    storage.commit >= node.max_commit,
                    "seed {seed}: commit of node {i} went back from {} to {}",
                    node.max_commit,
                    storage.commit
                );
                node.max_commit = storage.commit;
                ensure!(
                    storage.commit <= storage.log_index(),
                    "seed {seed}: commit of node {i} is beyond its log"
                );
                ensure!(
                    storage.executed_index() <= storage.commit,
                    "seed {seed}: node {i} executed beyond its commit"
                );

                if node.up {
                    let leading = matches!(node.cluster.state, ClusterState::Leader);
                    ensure!(
                        leading || storage.pending.is_empty(),
                        "seed {seed}: stuck notifiers, node {i} left the leadership with {:?} pending",
                        storage.pending
                    );
                    ensure!(
                        storage
                            .pending
                            .iter()
                            .all(|p| *p > storage.commit && *p <= storage.log_index()),
                        "seed {seed}: node {i} waits for a committed or missing log {:?}",
                        storage.pending
                    );
                }

                let mut previous = 0;

                for (index, term, data) in &storage.applied {
                    ensure!(
                        *index > previous,
                        "seed {seed}: node {i} applied {index} after {previous}"
                    );
                    previous = *index;
                    let known = *self.committed.entry(*index).or_insert((*term, *data));
                    ensure!(
                        known == (*term, *data),
                        "seed {seed}: state machine safety at index {index}, node {i}"
                    );
                    self.commit_term.entry(*index).or_insert(node.cluster.term);
                }

                for log in storage.logs.iter().filter(|l| l.index <= storage.commit) {
                    ensure!(
                        self.committed.get(&log.index) == Some(&(log.term, log.data)),
                        "seed {seed}: committed log {} of node {i} is not the applied one",
                        log.index
                    );
                }
            }

            for i in 0..self.nodes.len() {
                let node = &self.nodes[i];

                if !node.up || !matches!(node.cluster.state, ClusterState::Leader) {
                    continue;
                }

                let term = node.cluster.term;
                let other = *self.leaders.entry(term).or_insert(i as u64);
                ensure!(
                    other == i as u64,
                    "seed {seed}: election safety, term {term} has two leaders"
                );

                for (index, entry) in &self.committed {
                    if self.commit_term[index] >= term || *index <= node.cluster.storage.prune_index
                    {
                        continue;
                    }

                    let found = node
                        .cluster
                        .storage
                        .logs
                        .iter()
                        .find(|log| log.index == *index)
                        .map(|log| (log.term, log.data));
                    ensure!(
                        found == Some(*entry),
                        "seed {seed}: leader completeness, leader {i} of term {term} lacks {index}"
                    );
                }
            }

            for a in 0..self.nodes.len() {
                for b in (a + 1)..self.nodes.len() {
                    let left = &self.nodes[a].cluster.storage.logs;
                    let right = &self.nodes[b].cluster.storage.logs;

                    for l in left {
                        let Some(r) = right
                            .iter()
                            .find(|r| r.index == l.index && r.term == l.term)
                        else {
                            continue;
                        };
                        ensure!(
                            r.data == l.data,
                            "seed {seed}: log matching, nodes {a} and {b} at ({}, {})",
                            l.index,
                            l.term
                        );

                        for earlier in left.iter().filter(|e| e.index < l.index) {
                            if let Some(other) = right.iter().find(|o| o.index == earlier.index) {
                                ensure!(
                                    (other.term, other.data) == (earlier.term, earlier.data),
                                    "seed {seed}: log matching, nodes {a} and {b} agree at ({}, {}) but not at {}",
                                    l.index,
                                    l.term,
                                    earlier.index
                                );
                            }
                        }
                    }
                }
            }

            Ok(())
        }

        fn drain(&mut self) -> Result<(), Failure> {
            let mut delivered = 0;

            while !self.packets.is_empty() {
                self.deliver(0);
                self.check()?;
                delivered += 1;
                ensure!(
                    delivered < 5000,
                    "seed {}: messages never drain after a tick",
                    self.seed
                );
            }

            Ok(())
        }

        fn leader_count(&self) -> usize {
            self.nodes
                .iter()
                .filter(|n| matches!(n.cluster.state, ClusterState::Leader))
                .count()
        }

        fn converged(&self, sentinels: &[u64]) -> bool {
            let first = &self.nodes[0].cluster.storage;
            let position = (first.log_index(), first.log_term(), first.commit);

            self.nodes.iter().all(|n| {
                let storage = &n.cluster.storage;

                n.up && (storage.log_index(), storage.log_term(), storage.commit) == position
                    && storage.executed_index() == storage.commit
                    && storage.pending.is_empty()
                    && storage.applied.iter().any(|a| sentinels.contains(&a.2))
            })
        }

        fn settle(&mut self) -> Result<(), Failure> {
            self.faults = Faults {
                unreachable: 1000,
                exec: self.faults.exec,
                ..QUIET
            };
            self.group = vec![0; self.nodes.len()];
            self.cuts.clear();
            self.link_drop = vec![vec![0; self.nodes.len()]; self.nodes.len()];
            self.down_until = vec![0; self.nodes.len()];
            self.packets.clear();

            for i in 0..self.nodes.len() {
                if !self.nodes[i].up {
                    self.restart(i);
                }
            }

            let mut sentinels = vec![];
            let mut elected = None;

            for round in 0..4000 {
                self.tick();
                self.drain()?;

                if self.faults.exec {
                    for i in 0..self.nodes.len() {
                        self.exec_node(i);
                    }
                }

                let leaders = self.leader_count();

                if leaders == 1 && elected.is_none() {
                    elected = Some(round);
                }

                if round % 50 == 49 && leaders == 1 {
                    sentinels.push(self.next_value);
                    self.write();
                }

                if self.converged(&sentinels) {
                    self.stats.rounds_to_leader = elected.unwrap_or(round);
                    self.stats.rounds_to_converge = round;
                    return self.stay_quiet();
                }
            }

            Err(Failure::Liveness(format!(
                "seed {}: the cluster did not converge",
                self.seed
            )))
        }

        // WHY: a healed and converged cluster must neither change its leader nor keep asking for resyncs.
        fn stay_quiet(&mut self) -> Result<(), Failure> {
            let leader = self
                .nodes
                .iter()
                .position(|n| matches!(n.cluster.state, ClusterState::Leader));
            let term = leader.map(|i| self.nodes[i].cluster.term);
            let before = self.stats.resync_requests + self.stats.db_resync_requests;

            for _ in 0..300 {
                self.tick();
                self.drain()?;

                if self.faults.exec {
                    for i in 0..self.nodes.len() {
                        self.exec_node(i);
                    }
                }

                let now = self
                    .nodes
                    .iter()
                    .position(|n| matches!(n.cluster.state, ClusterState::Leader));

                if now != leader || now.map(|i| self.nodes[i].cluster.term) != term {
                    return Err(Failure::Liveness(format!(
                        "seed {}: the leader changed after the cluster converged",
                        self.seed
                    )));
                }
            }

            self.stats.quiet_resync_requests =
                self.stats.resync_requests + self.stats.db_resync_requests - before;

            Ok(())
        }

        fn scripted(size: u64) -> Self {
            Self::scripted_with(1, size, false)
        }

        fn scripted_with(seed: u64, size: u64, small_appends: bool) -> Self {
            Self::new(
                seed,
                size,
                Faults {
                    unreachable: 1000,
                    small_appends,
                    ..QUIET
                },
                1000,
            )
        }

        // WHY: every node starts with the same committed log of the term, node 0 leads it.
        fn preload(&mut self, count: u64, term: u64) {
            let entries: Vec<(u64, u64)> = (1..=count).map(|i| (i, term)).collect();

            for i in 0..self.nodes.len() {
                let mut cluster = self.cluster(i, storage(&entries, count));
                cluster.term = term;
                cluster.state = if i == 0 {
                    ClusterState::Leader
                } else {
                    ClusterState::Follower(0)
                };
                self.nodes[i].cluster = cluster;
                self.nodes[i].max_commit = count;
            }

            for index in 1..=count {
                self.committed.insert(index, (term, index));
                self.commit_term.insert(index, term);
            }
        }

        fn is_leader(&self, i: usize) -> bool {
            self.nodes[i].up && matches!(self.nodes[i].cluster.state, ClusterState::Leader)
        }

        fn wait<F: Fn(&Sim) -> bool>(&mut self, rounds: u64, done: F) -> Result<(), Failure> {
            for _ in 0..rounds {
                self.tick();
                self.drain()?;
                self.check()?;

                if done(self) {
                    return Ok(());
                }
            }

            Err(Failure::Liveness(format!(
                "seed {}: the cluster did not converge",
                self.seed
            )))
        }

        // WHY: the stale leader A holds two uncommitted entries of term 2 and is longer than B, whose last entry is of term 3.
        fn crossed_logs(&mut self) -> Result<(), Failure> {
            self.preload(10, 2);
            self.group = vec![1, 0, 0];
            self.write();
            self.write();
            self.wait(500, |s| {
                s.is_leader(1) && s.nodes[1].cluster.storage.commit >= 11
            })?;
            self.crash(2);
            self.wait(500, |s| !s.is_leader(1))?;
            self.group = vec![0, 0, 0];
            self.wait(1000, |s| {
                s.is_leader(1) && s.nodes[0].cluster.storage.commit >= 12
            })?;
            self.restart(2);
            self.wait(1000, |s| {
                let logs = &s.nodes[0].cluster.storage.logs;
                s.nodes
                    .iter()
                    .all(|n| n.cluster.storage.logs == *logs && n.cluster.storage.commit >= 12)
            })
        }

        // WHY: figure 8 of the Raft paper, node 0 leads term 4 over an entry of term 2 it must not commit by counting copies.
        fn figure_eight(&mut self) -> Result<(), Failure> {
            let logs: [&[(u64, u64)]; 5] = [
                &[(1, 1), (2, 2)],
                &[(1, 1), (2, 2)],
                &[(1, 1)],
                &[(1, 1)],
                &[(1, 1), (2, 3)],
            ];

            for (i, entries) in logs.iter().enumerate() {
                let mut stored = storage(entries, 1);
                stored.term = if i == 4 { 4 } else { 3 };
                let cluster = self.cluster(i, stored);
                self.nodes[i].cluster = cluster;
                self.nodes[i].max_commit = 1;
            }

            self.committed.insert(1, (1, 1));
            self.commit_term.insert(1, 1);
            self.crash(4);

            for _ in 0..1000 {
                // WHY: the entry of the new term is still on its way when the leader commits the old one and crashes.
                let ready: Vec<usize> = (0..self.packets.len())
                    .filter(|i| match &self.packets[*i].kind {
                        Kind::Request(request) => sent_indices(request).iter().all(|i| *i < 3),
                        Kind::Response(..) => true,
                    })
                    .collect();

                if ready.is_empty() {
                    self.tick();
                } else {
                    let pick = ready[self.rng.below(ready.len() as u64) as usize];
                    self.deliver(pick);
                }

                self.check()?;

                if self.nodes[0].cluster.storage.commit >= 2 {
                    break;
                }
            }

            self.crash(0);
            self.crash(1);
            self.packets.clear();
            self.restart(4);

            for _ in 0..300 {
                self.tick();
                self.drain()?;
            }

            self.settle()
        }

        fn run(&mut self, steps: u64) -> Result<Stats, Failure> {
            for _ in 0..steps {
                self.step()?;
            }

            self.stats.steps = steps;
            self.settle()?;
            self.stats.elections = self.leaders.len() as u64;
            self.stats.committed = self.committed.len() as u64;
            self.stats.max_db_repeat = self.db_resyncs.values().copied().max().unwrap_or(0);

            Ok(self.stats.clone())
        }
    }

    fn le(values: &[u64]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    fn header_request(data: RequestType<u64>) -> Request<u64> {
        Request {
            hash: 1,
            index: 2,
            target: 3,
            term: 4,
            log_index: 5,
            log_term: 6,
            log_commit: 7,
            prune_index: 8,
            exec_reconciled: 9,
            data,
        }
    }

    mod log {
        use super::*;

        #[test]
        fn log_should_compare_debug_and_clone() {
            let first = log(1, 2);
            let second = first.clone();

            assert_eq!(first, second);
            assert_ne!(first, Log { term: 3, ..second });
            assert!(format!("{first:?}").contains("index: 1"));
        }

        mod agdb_serialize {
            use super::*;

            mod serialize {
                use super::*;

                #[test]
                fn serialize_should_skip_db_id() {
                    let with_id = Log {
                        db_id: Some(DbId(99)),
                        ..log(10, 11)
                    };

                    assert_eq!(
                        AgdbSerialize::serialize(&with_id),
                        AgdbSerialize::serialize(&log(10, 11))
                    );
                }
            }

            mod deserialize {
                use super::*;

                #[test]
                fn deserialize_should_roundtrip() {
                    let bytes = AgdbSerialize::serialize(&log(7, 3));
                    let decoded: Log<u64> = AgdbSerialize::deserialize(&bytes).unwrap();

                    assert_eq!(decoded, log(7, 3));
                }

                #[test]
                fn deserialize_truncated_should_fail() {
                    let bytes = AgdbSerialize::serialize(&log(7, 3));

                    assert!(
                        <Log<u64> as AgdbSerialize>::deserialize(&bytes[..bytes.len() - 1])
                            .is_err()
                    );
                }
            }

            mod serialized_size {
                use super::*;

                #[test]
                fn serialized_size_should_match_bytes() {
                    let entry = log(7, 3);

                    assert_eq!(
                        AgdbSerialize::serialized_size(&entry),
                        AgdbSerialize::serialize(&entry).len() as u64
                    );
                }
            }
        }
    }

    mod request {
        use super::*;

        #[test]
        fn request_should_keep_wire_format_stable() {
            let header = le(&[1, 2, 3, 4, 5, 6, 7, 8, 9]);
            let payloads: Vec<(RequestType<u64>, Vec<u8>)> = vec![
                (
                    RequestType::Append(vec![Log {
                        db_id: Some(DbId(99)),
                        index: 10,
                        term: 11,
                        data: 12,
                    }]),
                    [vec![0], le(&[1, 10, 11, 12])].concat(),
                ),
                (RequestType::Heartbeat, vec![1]),
                (RequestType::Resync, vec![2]),
                (
                    RequestType::ResyncDbs(vec![("o".into(), "d".into())]),
                    [vec![3], le(&[1, 1]), b"o".to_vec(), le(&[1]), b"d".to_vec()].concat(),
                ),
                (RequestType::PreVote, vec![4]),
                (RequestType::Vote, vec![5]),
            ];

            for (data, payload) in payloads {
                let request = header_request(data);

                assert_eq!(
                    crate::wire::encode(&request),
                    [header.clone(), payload].concat(),
                    "{request:?}"
                );
            }
        }

        #[test]
        fn request_should_roundtrip_on_the_wire() {
            let kinds = [
                RequestType::Append((1..=3).map(|i| log(i, 2)).collect()),
                RequestType::ResyncDbs(vec![("owner".into(), "db".into())]),
                RequestType::Heartbeat,
                RequestType::Resync,
                RequestType::PreVote,
                RequestType::Vote,
            ];

            for data in kinds {
                let request = header_request(data);
                let bytes = crate::wire::encode(&request);

                assert_eq!(bytes.len() as u64, request.serialized_size());
                assert_eq!(
                    format!("{:?}", copy_request(&request)),
                    format!("{request:?}")
                );
            }
        }

        #[test]
        fn request_should_decode_without_exec_reconciled_from_json() {
            let request = header_request(RequestType::Heartbeat);
            let mut json = serde_json::to_value(&request).unwrap();
            json.as_object_mut().unwrap().remove("exec_reconciled");
            let decoded: Request<u64> = serde_json::from_value(json).unwrap();

            assert_eq!(decoded.exec_reconciled, 0);
            assert_eq!(decoded.term, 4);
        }

        mod is_append {
            use super::*;

            #[test]
            fn is_append_should_be_true_only_for_append() {
                assert!(append_of(0, 1, 1, &[(1, 1)], 0).is_append());
                assert!(!heartbeat(0, 1, 1, (0, 0), 0).is_append());
            }
        }

        mod is_heartbeat {
            use super::*;

            #[test]
            fn is_heartbeat_should_be_true_only_for_heartbeat() {
                assert!(heartbeat(0, 1, 1, (0, 0), 0).is_heartbeat());
                assert!(!append_of(0, 1, 1, &[(1, 1)], 0).is_heartbeat());
            }
        }

        mod resync_dbs {
            use super::*;

            #[test]
            fn resync_dbs_should_return_databases_only_for_resync_dbs() {
                let dbs = vec![("o".to_string(), "d".to_string())];
                let resync = request(0, 1, 1, (0, 0), 0, RequestType::ResyncDbs(dbs.clone()));

                assert_eq!(resync.resync_dbs(), Some(&dbs));
                assert_eq!(heartbeat(0, 1, 1, (0, 0), 0).resync_dbs(), None);
            }
        }
    }

    mod response {
        use super::*;

        #[test]
        fn response_should_keep_wire_format_stable() {
            let values = |local: Option<u64>| MismatchedValues {
                local,
                requested: None,
            };
            let values_bytes = [vec![1], le(&[3]), vec![0]].concat();
            let results = vec![
                (ResponseType::Ok, vec![0]),
                (
                    ResponseType::OkReport(vec![5]),
                    [vec![1], le(&[1, 5])].concat(),
                ),
                (
                    ResponseType::CommitError("e".into()),
                    [vec![2], le(&[1]), b"e".to_vec()].concat(),
                ),
                (ResponseType::Resyncing, vec![3]),
                (
                    ResponseType::ClusterMismatch(values(Some(3))),
                    [vec![4], values_bytes.clone()].concat(),
                ),
                (
                    ResponseType::LeaderMismatch(values(Some(3))),
                    [vec![5], values_bytes.clone()].concat(),
                ),
                (
                    ResponseType::TermMismatch(values(Some(3))),
                    [vec![6], values_bytes.clone()].concat(),
                ),
                (
                    ResponseType::LogMismatch(LogMismatch {
                        index: values(Some(3)),
                        term: values(Some(3)),
                        commit: values(None),
                    }),
                    [
                        vec![7],
                        values_bytes.clone(),
                        values_bytes.clone(),
                        vec![0, 0],
                    ]
                    .concat(),
                ),
                (
                    ResponseType::AlreadyVoted(values(Some(3))),
                    [vec![8], values_bytes.clone()].concat(),
                ),
                (ResponseType::Unreachable, vec![9]),
                (ResponseType::PayloadTooLarge, vec![10]),
            ];

            for (result, payload) in results {
                let response = Response {
                    target: 1,
                    result,
                    executed_index: 2,
                };

                assert_eq!(
                    crate::wire::encode(&response),
                    [le(&[1]), payload, le(&[2])].concat(),
                    "{:?}",
                    response.result
                );
            }
        }

        #[test]
        fn response_should_roundtrip_on_the_wire() {
            let results = [
                ResponseType::Ok,
                ResponseType::OkReport(vec![3, 5]),
                ResponseType::CommitError("failed".into()),
                ResponseType::Resyncing,
                term_mismatch(2, 1),
                mismatch_of((7, 8), (1, 2), (3, 4)),
            ];

            for result in results {
                let response = Response {
                    target: 1,
                    result,
                    executed_index: 42,
                };
                let bytes = crate::wire::encode(&response);

                assert_eq!(bytes.len() as u64, response.serialized_size());
                let decoded = copy_response(&response);
                assert_eq!(decoded.result, response.result);
                assert_eq!(decoded.executed_index, 42);
                assert!(format!("{decoded:?}").contains("executed_index: 42"));
            }
        }

        #[test]
        fn response_should_deserialize_directly() {
            let bytes = crate::wire::encode(&Response::new(1, term_mismatch(1, 2)));
            let decoded = <Response as AgdbSerialize>::deserialize(&bytes).unwrap();

            assert_eq!(decoded.result, term_mismatch(1, 2));
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_start_with_zero_executed_index() {
                let response = Response::new(3, ResponseType::Resyncing);

                assert_eq!(response.target, 3);
                assert_eq!(response.result, ResponseType::Resyncing);
                assert_eq!(response.executed_index, 0);
            }
        }
    }

    fn explore<F: Fn() -> Faults>(faults: F, size: u64, seeds: u64, steps: u64, max_log: u64) {
        for seed in 0..seeds {
            if let Err(failure) = Sim::new(seed, size, faults(), max_log).run(steps) {
                panic!("{failure}");
            }
        }
    }

    fn full_log(count: u64) -> MemStorage {
        let entries: Vec<(u64, u64)> = (1..=count).map(|i| (i, 1)).collect();
        storage(&entries, count)
    }

    fn synced_leader() -> TestCluster {
        let mut cluster = leader(0, 3, 1, full_log(5));
        cluster.storage.executed = Some(5);
        cluster.node_mut(1).log_index = 5;
        cluster.node_mut(1).log_term = 1;
        cluster.node_mut(1).log_commit = 5;
        cluster.node_mut(2).log_index = 5;
        cluster.node_mut(2).log_term = 1;
        cluster.node_mut(2).log_commit = 5;
        cluster
    }

    fn report(failed: Vec<u64>, executed_index: u64) -> Response {
        Response {
            target: 1,
            result: ResponseType::OkReport(failed),
            executed_index,
        }
    }

    fn db(name: &str) -> (String, String) {
        ("owner".to_string(), name.to_string())
    }

    fn respond(
        cluster: &mut TestCluster,
        request: &Request<u64>,
        response: &Response,
    ) -> Option<Vec<Request<u64>>> {
        block_on(cluster.response(request, response)).unwrap()
    }

    fn serve(cluster: &mut TestCluster, request: &Request<u64>) -> ResponseType {
        block_on(cluster.request(request)).result
    }

    mod cluster {
        use super::*;

        fn env_var(key: &str) -> Option<String> {
            use agplatform::Env;
            use agplatform::Platform;

            agplatform::platform()
                .env()
                .var(key)
                .and_then(|value| value.into_string().ok())
        }

        #[test]
        fn cluster_calm_network_should_hold_invariants() {
            explore(|| CALM, 3, 20, 3000, 1000);
        }

        #[test]
        fn cluster_lossy_network_should_hold_invariants() {
            explore(|| NETWORK, 3, 40, 4000, 1000);
        }

        #[test]
        fn cluster_crashes_should_hold_invariants() {
            explore(|| CRASHES, 3, 40, 4000, 1000);
        }

        #[test]
        fn cluster_of_five_should_hold_invariants() {
            explore(|| CRASHES, 5, 20, 4000, 1000);
        }

        #[test]
        fn cluster_heavy_faults_should_hold_invariants() {
            explore(|| HEAVY, 3, 30, 4000, 1000);
        }

        #[test]
        fn cluster_pruning_under_load_should_hold_invariants() {
            explore(|| BUSY, 3, 30, 4000, 8);
        }

        #[test]
        #[should_panic(expected = "did not converge")]
        fn cluster_with_a_foreign_node_should_not_converge() {
            let mut sim = Sim::new(1, 3, CALM, 1000);
            sim.nodes[2].cluster.hash = 999;

            if let Err(failure) = sim.settle() {
                panic!("{failure}");
            }
        }

        #[test]
        #[should_panic(expected = "must not suspend")]
        fn cluster_suspending_storage_should_panic_the_test_driver() {
            block_on(std::future::pending::<()>());
        }

        #[test]
        fn cluster_crash_anywhere_should_keep_election_safety() {
            explore(|| CRASHES, 3, 200, 5000, 1000);
        }

        #[test]
        fn cluster_single_node_should_lead_and_commit_alone() {
            let mut cluster = node(0, 1, MemStorage::default());

            assert!(matches!(cluster.state, ClusterState::Leader));
            assert_eq!(cluster.term, 1);
            assert!(block_on(cluster.append(9, None)).unwrap().is_empty());
            assert_eq!(cluster.storage.commit, 1);
            assert_eq!(committed_data(&cluster), vec![9]);
        }

        #[test]
        fn cluster_elected_leader_should_replicate_commit_and_apply() {
            let mut leader = leader(0, 3, 1, MemStorage::default());
            let requests = block_on(leader.append(5, None)).unwrap();
            assert_eq!(requests.len(), 2);

            let mut follower = node(1, 3, MemStorage::default());
            let response = block_on(follower.request(&requests[0]));
            assert_eq!(response.result, ResponseType::OkReport(vec![]));

            let more = respond(&mut leader, &requests[0], &response).unwrap();
            assert_eq!(leader.storage.commit, 1);
            assert!(!more.is_empty());
            assert_eq!(follower.storage.commit, 0);

            let response = block_on(follower.request(&more[0]));
            assert_eq!(response.result, ResponseType::OkReport(vec![]));
            assert_eq!(follower.storage.commit, 1);
            assert_eq!(committed_data(&follower), vec![5]);
        }

        #[test]
        fn cluster_leader_should_not_commit_earlier_term_entry_by_counting_replicas() {
            let mut leader = leader(0, 3, 3, storage(&[(1, 1), (2, 2)], 0));
            let sent = append_of(0, 1, 3, &[(2, 2)], 0);

            respond(&mut leader, &sent, &report(vec![], 0));

            assert_eq!(leader.storage.commit, 0);
        }

        #[test]
        fn cluster_restarted_voter_should_not_vote_twice_in_one_term() {
            let mut voter = node(2, 3, storage(&[(1, 1)], 1));
            assert_eq!(
                serve(&mut voter, &vote(0, 2, 5, (1, 1), 1)),
                ResponseType::Ok
            );

            let mut restarted = node(2, 3, voter.storage.clone());

            assert_ne!(
                serve(&mut restarted, &vote(1, 2, 5, (1, 1), 1)),
                ResponseType::Ok
            );
        }

        #[test]
        fn cluster_vote_should_not_deadlock_two_nodes_with_crossed_logs() {
            let mut a = node(0, 3, storage(&[(10, 2), (11, 2), (12, 2)], 10));
            let mut b = node(1, 3, storage(&[(10, 2), (11, 3)], 10));

            let a_asks_b = serve(&mut b, &pre_vote(0, 1, 4, (12, 2), 10));
            let b_asks_a = serve(&mut a, &pre_vote(1, 0, 4, (11, 3), 10));

            assert!(matches!(a_asks_b, ResponseType::LogMismatch(_)));
            assert_eq!(b_asks_a, ResponseType::Ok);
        }

        #[test]
        fn cluster_vote_should_ignore_the_commit_of_the_candidate() {
            let mut voter = node(0, 3, storage(&[(1, 1), (2, 1), (3, 1)], 3));

            assert_eq!(
                serve(&mut voter, &pre_vote(1, 0, 2, (3, 1), 0)),
                ResponseType::Ok
            );
            assert_eq!(
                serve(&mut voter, &pre_vote(1, 0, 2, (2, 1), 3)),
                mismatch_of((3, 2), (1, 1), (3, 3))
            );
            assert_eq!(
                serve(&mut voter, &pre_vote(1, 0, 2, (1, 2), 0)),
                ResponseType::Ok
            );
        }

        #[test]
        fn cluster_crossed_logs_should_elect_the_node_of_the_later_term() {
            let mut sim = Sim::scripted(3);

            sim.crossed_logs().unwrap();

            assert!(sim.is_leader(1));
            assert!(
                sim.nodes[0]
                    .cluster
                    .storage
                    .logs
                    .iter()
                    .all(|log| log.index <= 10 || log.term >= 3)
            );
            let applied = &sim.nodes[1].cluster.storage.applied;
            assert_eq!(applied.len(), 2);
            assert!(
                sim.nodes
                    .iter()
                    .all(|n| n.cluster.storage.applied == *applied)
            );
        }

        #[test]
        fn cluster_isolated_leader_should_fail_its_pending_writes_and_recover() {
            let mut sim = Sim::scripted(3);
            sim.preload(3, 1);
            sim.group = vec![1, 0, 0];

            sim.write();
            sim.write();
            assert_eq!(sim.nodes[0].cluster.storage.pending, vec![4, 5]);
            sim.wait(100, |s| !s.is_leader(0)).unwrap();
            sim.wait(500, |s| s.is_leader(1)).unwrap();

            assert_eq!(sim.nodes[0].cluster.storage.abandoned, 2);
            assert!(sim.nodes[0].cluster.storage.pending.is_empty());

            sim.group = vec![0, 0, 0];
            sim.settle().unwrap();

            assert!(
                sim.nodes
                    .iter()
                    .all(|n| n.cluster.storage.pending.is_empty())
            );
        }

        #[test]
        fn cluster_a_double_vote_after_a_restart_should_break_election_safety() {
            let broken = (0..300).any(|seed| {
                matches!(
                    Sim::new(seed, 3, CRASHES, 1000).volatile().run(5000),
                    Err(Failure::Safety(message)) if message.contains("election safety")
                )
            });

            assert!(broken);
        }

        // WHY: the table that compared the step-down windows, run with `-- --ignored --nocapture`.
        #[test]
        #[ignore = "compares the step-down windows over thousands of simulated runs"]
        fn cluster_step_down_windows_should_be_compared() {
            let seeds: u64 = env_var("RAFT_SEEDS")
                .and_then(|seeds| seeds.parse().ok())
                .unwrap_or(100);
            let profiles: [(&str, Faults, u64, u64, u64); 9] = [
                ("network", NETWORK, 3, 4000, 1000),
                ("crashes", CRASHES, 3, 4000, 1000),
                ("heavy", HEAVY, 3, 4000, 1000),
                ("flaky links", FLAKY_LINKS, 3, 4000, 1000),
                ("long partitions", LONG_PARTITIONS, 3, 6000, 1000),
                ("leader churn", LEADER_CHURN, 3, 4000, 1000),
                ("choppy", CHOPPY, 3, 4000, 1000),
                ("slow follower", SLOW_FOLLOWER, 3, 4000, 1000),
                ("everything", EVERYTHING, 3, 6000, 16),
            ];

            println!(
                "{:<16} {:>6} {:>7} {:>7} {:>9} {:>8}",
                "profile", "window", "safety", "stuck", "stepdowns", "elected"
            );

            for (name, faults, size, steps, max_log) in profiles {
                for terms in [1, STEP_DOWN_TERMS] {
                    rule::set_step_terms(terms);
                    let before = rule::step_downs();
                    let (mut safety, mut stuck, mut elections) = (0, 0, 0);

                    for seed in 0..seeds {
                        match Sim::new(seed, size, faults, max_log).run(steps) {
                            Ok(stats) => elections += stats.elections,
                            Err(Failure::Safety(_)) => safety += 1,
                            Err(Failure::Liveness(_)) => stuck += 1,
                        }
                    }

                    println!(
                        "{:<16} {:>5}x {:>7} {:>7} {:>9} {:>8}",
                        name,
                        terms,
                        safety,
                        stuck,
                        rule::step_downs() - before,
                        elections
                    );
                    assert_eq!(safety, 0, "{name}: safety failures with {terms} terms");
                }
            }

            rule::set_step_terms(STEP_DOWN_TERMS);
        }

        // WHY: the table that compared the vote rules, run with `-- --ignored --nocapture`.
        #[test]
        #[ignore = "compares the vote rules over thousands of simulated runs"]
        fn cluster_vote_rules_should_be_compared() {
            let seeds: u64 = env_var("RAFT_SEEDS")
                .and_then(|seeds| seeds.parse().ok())
                .unwrap_or(100);
            let profiles: [(&str, Faults, u64, u64, u64); 12] = [
                ("network", NETWORK, 3, 4000, 1000),
                ("crashes", CRASHES, 3, 4000, 1000),
                ("crashes x5", CRASHES, 5, 4000, 1000),
                ("heavy", HEAVY, 3, 4000, 1000),
                ("busy prune", BUSY, 3, 4000, 8),
                ("flaky links", FLAKY_LINKS, 3, 4000, 1000),
                ("long partitions", LONG_PARTITIONS, 3, 6000, 1000),
                ("leader churn", LEADER_CHURN, 3, 4000, 1000),
                ("lagging prune", LAGGING_PRUNE, 3, 6000, 8),
                ("slow follower", SLOW_FOLLOWER, 3, 4000, 1000),
                ("exec failures", EXEC_FAILURES, 3, 5000, 16),
                ("everything", EVERYTHING, 3, 6000, 16),
            ];
            let mut worst_safety = 0;

            println!(
                "{:<16} {:<7} {:>6} {:>6} {:>6} {:>7} {:>7} {:>8} {:>7} {:>7} {:>6} {:>6} {:>6} {:>6} {:>6}",
                "profile",
                "rule",
                "safety",
                "stuck",
                "other",
                "leader",
                "slowest",
                "leaderl",
                "elected",
                "resync",
                "dbs",
                "snaps",
                "dbmax",
                "loops",
                "quiet"
            );

            for (name, faults, size, steps, max_log) in profiles {
                if env_var("RAFT_PROFILE").is_some_and(|only| only != name) {
                    continue;
                }

                for legacy in [true, false] {
                    rule::set_legacy(legacy);
                    let (mut safety, mut stuck, mut other, mut loops) = (0, 0, 0, 0);
                    let mut total = Stats::default();
                    let mut ok = 0;
                    let mut slowest = 0;
                    let mut first = String::new();

                    for seed in 0..seeds {
                        match Sim::new(seed, size, faults, max_log).run(steps) {
                            Ok(stats) => {
                                ok += 1;
                                total.rounds_to_leader += stats.rounds_to_leader;
                                slowest = slowest.max(stats.rounds_to_converge);
                                total.leaderless_steps += stats.leaderless_steps;
                                total.elections += stats.elections;
                                total.resync_requests += stats.resync_requests;
                                total.db_resync_requests += stats.db_resync_requests;
                                total.snapshots += stats.snapshots;
                                total.quiet_resync_requests += stats.quiet_resync_requests;
                                total.max_db_repeat = total.max_db_repeat.max(stats.max_db_repeat);
                                loops += u64::from(stats.quiet_resync_requests >= 10);
                            }
                            Err(Failure::Safety(message)) => {
                                safety += 1;
                                first = message;
                            }
                            Err(Failure::Liveness(message)) if message.contains("converge") => {
                                stuck += 1;
                            }
                            Err(Failure::Liveness(message)) => {
                                other += 1;
                                first = message;
                            }
                        }
                    }

                    let n = ok.max(1) as f64;
                    println!(
                        "{:<16} {:<7} {:>6} {:>6} {:>6} {:>7.1} {:>7} {:>8.0} {:>7.1} {:>7.1} {:>6.1} {:>6.1} {:>6} {:>6} {:>6.1} {}",
                        name,
                        if legacy { "legacy" } else { "raft" },
                        safety,
                        stuck,
                        other,
                        total.rounds_to_leader as f64 / n,
                        slowest,
                        total.leaderless_steps as f64 / n,
                        total.elections as f64 / n,
                        total.resync_requests as f64 / n,
                        total.db_resync_requests as f64 / n,
                        total.snapshots as f64 / n,
                        total.max_db_repeat,
                        loops,
                        total.quiet_resync_requests as f64 / n,
                        first
                    );

                    if !legacy {
                        worst_safety += safety;
                        assert_eq!(
                            stuck + other,
                            0,
                            "{name}: liveness failures with the raft rule"
                        );
                    }
                }
            }

            rule::set_legacy(true);
            let legacy = Sim::scripted(3).crossed_logs();
            rule::set_legacy(false);
            let standard = Sim::scripted(3).crossed_logs();
            println!(
                "crossed logs scenario: legacy {:?}, raft {:?}",
                legacy.err().map(|e| e.to_string()),
                standard.err().map(|e| e.to_string())
            );

            assert_eq!(worst_safety, 0);
        }

        #[test]
        fn cluster_flaky_links_should_hold_invariants() {
            explore(|| FLAKY_LINKS, 3, 40, 4000, 1000);
        }

        #[test]
        fn cluster_long_partitions_should_hold_invariants() {
            explore(|| LONG_PARTITIONS, 3, 30, 6000, 1000);
        }

        #[test]
        fn cluster_leader_churn_should_hold_invariants() {
            explore(|| LEADER_CHURN, 3, 40, 4000, 1000);
            explore(|| LEADER_CHURN, 5, 15, 4000, 1000);
        }

        #[test]
        fn cluster_lagging_nodes_with_pruning_should_hold_invariants() {
            explore(|| LAGGING_PRUNE, 3, 30, 6000, 8);
        }

        #[test]
        fn cluster_figure_eight_should_not_lose_a_committed_entry() {
            for seed in 0..30 {
                if let Err(failure) = Sim::scripted_with(seed, 5, true).figure_eight() {
                    panic!("{failure}");
                }
            }
        }

        #[test]
        fn cluster_catch_up_in_single_entries_should_hold_invariants() {
            explore(|| CHOPPY, 3, 60, 5000, 1000);
            explore(|| CHOPPY, 5, 15, 5000, 1000);
        }

        #[test]
        fn cluster_slow_follower_should_hold_invariants() {
            explore(|| SLOW_FOLLOWER, 3, 30, 4000, 1000);
        }

        #[test]
        fn cluster_failing_executions_should_hold_invariants() {
            explore(|| EXEC_FAILURES, 3, 30, 5000, 16);
        }

        #[test]
        fn cluster_everything_at_once_should_hold_invariants() {
            explore(|| EVERYTHING, 3, 30, 6000, 16);
            explore(|| EVERYTHING, 5, 10, 6000, 16);
        }

        #[test]
        fn cluster_isolated_leader_should_step_down() {
            let mut leader = leader(0, 3, 1, full_log(1));

            for _ in 0..100 {
                clock().advance(ms(100));
                leader.process();
            }

            assert!(!matches!(leader.state, ClusterState::Leader));
        }

        #[test]
        fn cluster_follower_should_reject_append() {
            let mut follower = follower(1, 3, 2, 0, full_log(1));

            assert!(block_on(follower.append(7, None)).is_err());
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_start_election_at_the_stored_term() {
                let cluster = node(1, 3, storage(&[(4, 7)], 2));

                assert!(matches!(cluster.state, ClusterState::Election));
                assert_eq!(cluster.term, 7);
                assert_eq!(cluster.local().log_index, 4);
                assert_eq!(cluster.local().log_commit, 2);
                assert_eq!(cluster.node(0).log_index, 0);
            }

            #[test]
            fn new_should_start_at_the_persisted_term_when_it_is_higher_than_the_log() {
                let mut storage = storage(&[(4, 7)], 2);
                storage.term = 9;

                let cluster = node(1, 3, storage);

                assert_eq!(cluster.term, 9);
            }
        }

        mod append {
            use super::*;

            #[test]
            fn append_should_send_only_to_synced_idle_nodes() {
                let mut cluster = leader(0, 4, 2, storage(&[(1, 1), (2, 1)], 0));
                cluster.node_mut(1).log_index = 2;
                cluster.node_mut(1).log_term = 1;
                cluster.node_mut(2).log_index = 1;
                cluster.node_mut(2).log_term = 1;
                cluster.node_mut(3).log_index = 2;
                cluster.node_mut(3).log_term = 1;
                cluster.node_mut(3).in_flight = Some(clock().instant());

                let requests = block_on(cluster.append(3, None)).unwrap();

                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0].target, 1);
                assert_eq!(sent_indices(&requests[0]), vec![3]);
                assert_eq!(requests[0].term, 2);
            }

            #[test]
            fn append_storage_failure_should_leave_the_local_state_untouched() {
                let mut cluster = leader(0, 3, 1, full_log(2));
                cluster.storage.fail_append = true;

                assert!(block_on(cluster.append(3, None)).is_err());
                assert_eq!(cluster.local().log_index, 2);
                assert!(cluster.node(1).in_flight.is_none());
            }

            #[test]
            fn append_single_node_commit_failure_should_fail() {
                let mut cluster = node(0, 1, MemStorage::default());
                cluster.storage.fail_commit = true;

                assert!(block_on(cluster.append(1, None)).is_err());
            }

            #[test]
            fn append_on_a_node_that_is_not_the_leader_should_report_the_cluster_not_ready() {
                let mut cluster = follower(1, 3, 2, 0, full_log(1));

                let error = block_on(cluster.append(7, Some(()))).unwrap_err();

                assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(error.description, NOT_READY);
                assert_eq!(cluster.storage.log_index(), 1);
                assert!(cluster.storage.pending.is_empty());
                assert!(block_on(node(0, 3, MemStorage::default()).append(7, None)).is_err());
                assert!(
                    block_on(
                        {
                            let mut candidate = node(0, 3, MemStorage::default());
                            candidate.state = ClusterState::Candidate;
                            candidate
                        }
                        .append(7, None)
                    )
                    .is_err()
                );
            }
        }

        mod needs_resync {
            use super::*;

            #[test]
            fn needs_resync_should_follow_resync_requests_until_cleared() {
                let mut cluster = follower(1, 3, 1, 0, full_log(1));
                assert!(!cluster.needs_resync());

                serve(
                    &mut cluster,
                    &request(0, 1, 1, (9, 1), 1, RequestType::Resync),
                );
                assert!(cluster.needs_resync());

                cluster.clear_needs_resync();
                assert!(!cluster.needs_resync());
            }
        }

        mod refresh_local_from_storage {
            use super::*;

            #[test]
            fn refresh_local_from_storage_should_adopt_the_storage_state() {
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                cluster.storage = storage(&[(1, 1), (2, 2)], 1);

                cluster.refresh_local_from_storage();

                assert_eq!(cluster.local().log_index, 2);
                assert_eq!(cluster.local().log_term, 2);
                assert_eq!(cluster.local().log_commit, 1);
            }
        }

        mod leader {
            use super::*;

            #[test]
            fn leader_should_report_the_leader_for_each_state() {
                assert_eq!(leader(2, 3, 1, MemStorage::default()).leader(), Some(2));
                assert_eq!(
                    follower(1, 3, 1, 0, MemStorage::default()).leader(),
                    Some(0)
                );
                assert_eq!(node(1, 3, MemStorage::default()).leader(), None);
            }
        }

        mod process {
            use super::*;

            #[test]
            fn process_leader_should_heartbeat_only_when_due() {
                let mut cluster = leader(0, 3, 1, full_log(1));
                cluster.node_mut(1).in_flight = Some(clock().instant());
                cluster.node_mut(2).in_flight = Some(clock().instant());
                assert!(cluster.process().is_none());

                clock().advance(ms(150));
                cluster.node_mut(1).in_flight = None;
                cluster.node_mut(2).in_flight = None;
                let requests = cluster.process().unwrap();

                assert_eq!(requests.len(), 2);
                assert!(requests.iter().all(|r| r.is_heartbeat()));
                assert!(sent_indices(&requests[0]).is_empty());
            }

            #[test]
            fn process_election_should_pre_vote_once_the_timeout_passed() {
                let mut cluster = node(0, 3, MemStorage::default());
                let requests = cluster.process().unwrap();

                assert_eq!(requests.len(), 2);
                assert!(matches!(requests[0].data, RequestType::PreVote));
                assert_eq!(requests[0].term, 1);
                assert!(cluster.process().is_none());
            }

            #[test]
            fn process_follower_should_fall_back_to_election_after_term_timeout() {
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                clock().advance(ms(301));

                assert!(cluster.process().is_none());
                assert!(matches!(cluster.state, ClusterState::Election));
            }

            #[test]
            fn process_election_should_campaign_when_the_election_timeout_exceeds_the_term_timeout()
            {
                // GIVEN
                let mut cluster = node(4, 5, MemStorage::default());

                // WHEN
                clock().advance(ms(310));
                let early = cluster.process();
                clock().advance(ms(90));
                let due = cluster.process();

                // THEN
                assert!(early.is_none());
                assert!(
                    due.unwrap()
                        .iter()
                        .all(|r| matches!(r.data, RequestType::PreVote))
                );

                // AND
                // WHY: falling back to election every term timeout re-armed the timer forever.
                assert!(matches!(cluster.state, ClusterState::Election));
            }

            #[test]
            fn process_leader_should_step_down_only_after_three_term_timeouts_without_a_quorum() {
                // GIVEN
                let mut at_the_boundary = leader(0, 3, 1, full_log(1));
                let mut beyond = leader(0, 3, 1, full_log(1));

                // WHEN
                clock().advance(ms(900));
                at_the_boundary.process();
                clock().advance(ms(1));
                beyond.process();

                // THEN
                assert!(matches!(at_the_boundary.state, ClusterState::Leader));

                // AND
                assert!(!matches!(beyond.state, ClusterState::Leader));
            }

            #[test]
            fn process_leader_hearing_a_quorum_every_two_term_timeouts_should_stay_leader() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, full_log(1));

                // WHEN
                for _ in 0..10 {
                    clock().advance(ms(600));
                    cluster.process();
                    cluster.node_mut(1).heard = clock().instant();
                }

                // THEN
                assert!(matches!(cluster.state, ClusterState::Leader));
            }

            #[test]
            fn process_leader_hearing_a_quorum_should_stay_leader() {
                let mut cluster = leader(0, 3, 1, full_log(1));
                cluster.storage.pending = vec![2];

                for _ in 0..20 {
                    clock().advance(ms(100));

                    for request in cluster.process().unwrap_or_default() {
                        if request.target == 1 {
                            respond(&mut cluster, &request, &report(vec![], 1));
                        }
                    }
                }

                assert!(matches!(cluster.state, ClusterState::Leader));
                assert_eq!(cluster.storage.abandoned, 0);
            }

            #[test]
            fn process_leader_hearing_nobody_should_step_down_and_abandon_pending() {
                let mut cluster = leader(0, 3, 1, full_log(1));
                cluster.storage.pending = vec![2, 3];

                for _ in 0..10 {
                    clock().advance(ms(100));

                    for request in cluster.process().unwrap_or_default() {
                        respond(&mut cluster, &request, &reply(ResponseType::Unreachable));
                    }
                }

                assert!(matches!(cluster.state, ClusterState::Election));
                assert_eq!(cluster.storage.abandoned, 2);
                assert!(cluster.storage.pending.is_empty());
            }

            #[test]
            fn process_leader_should_not_count_foreign_nodes_as_heard() {
                let mut cluster = leader(0, 3, 1, full_log(1));

                for _ in 0..10 {
                    clock().advance(ms(100));

                    for request in cluster.process().unwrap_or_default() {
                        let answer = ResponseType::ClusterMismatch(MismatchedValues {
                            local: Some(1),
                            requested: Some(2),
                        });
                        respond(&mut cluster, &request, &reply(answer));
                    }
                }

                assert!(matches!(cluster.state, ClusterState::Election));
            }

            #[test]
            fn process_leader_of_five_should_need_three_nodes_to_stay() {
                let mut cluster = leader(0, 5, 1, full_log(1));

                for _ in 0..10 {
                    clock().advance(ms(100));

                    for request in cluster.process().unwrap_or_default() {
                        if request.target == 1 {
                            respond(&mut cluster, &request, &report(vec![], 1));
                        }
                    }
                }

                assert!(matches!(cluster.state, ClusterState::Election));

                let mut cluster = leader(0, 5, 1, full_log(1));

                for _ in 0..10 {
                    clock().advance(ms(100));

                    for request in cluster.process().unwrap_or_default() {
                        if request.target <= 2 {
                            respond(&mut cluster, &request, &report(vec![], 1));
                        }
                    }
                }

                assert!(matches!(cluster.state, ClusterState::Leader));
            }
        }

        mod request {
            use super::*;

            #[test]
            fn request_wrong_hash_should_report_cluster_mismatch() {
                let mut cluster = node(1, 3, MemStorage::default());
                let mut foreign = heartbeat(0, 1, 1, (0, 0), 0);
                foreign.hash = 5;

                assert_eq!(
                    serve(&mut cluster, &foreign),
                    ResponseType::ClusterMismatch(MismatchedValues {
                        local: Some(123),
                        requested: Some(5),
                    })
                );
            }

            #[test]
            fn request_resync_dbs_should_follow_the_leader() {
                let mut cluster = node(1, 3, MemStorage::default());
                let dbs = request(0, 1, 2, (0, 0), 0, RequestType::ResyncDbs(vec![db("a")]));

                assert_eq!(serve(&mut cluster, &dbs), ResponseType::Ok);
                assert_eq!(cluster.leader(), Some(0));
            }

            #[test]
            fn request_resync_matching_log_should_not_need_resync() {
                let mut cluster = node(1, 3, full_log(2));
                serve(
                    &mut cluster,
                    &request(0, 1, 1, (2, 1), 2, RequestType::Resync),
                );

                assert!(!cluster.needs_resync());
            }

            #[test]
            fn request_stale_term_should_report_term_mismatch() {
                let mut cluster = follower(1, 3, 5, 0, MemStorage::default());

                assert_eq!(
                    serve(&mut cluster, &heartbeat(0, 1, 4, (0, 0), 0)),
                    term_mismatch(5, 4)
                );
                assert_eq!(
                    serve(&mut cluster, &append_of(0, 1, 4, &[(1, 4)], 0)),
                    term_mismatch(5, 4)
                );
            }

            #[test]
            fn request_clear_failed_should_use_exec_reconciled_of_heartbeats() {
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                cluster.storage.failed = vec![1, 5];
                let mut beat = heartbeat(0, 1, 1, (0, 0), 0);
                beat.exec_reconciled = 3;

                assert_eq!(serve(&mut cluster, &beat), ResponseType::OkReport(vec![5]));
                assert_eq!(cluster.storage.cleared_up_to, 3);
            }

            #[test]
            fn request_heartbeat_should_commit_prune_and_report_ok() {
                let mut cluster = follower(1, 3, 1, 0, full_log(0));
                cluster.storage = storage(&[(1, 1), (2, 1), (3, 1)], 0);
                cluster.refresh_local_from_storage();
                cluster.storage.executed = Some(3);
                let mut beat = heartbeat(0, 1, 1, (3, 1), 2);
                beat.prune_index = 1;

                assert_eq!(serve(&mut cluster, &beat), ResponseType::OkReport(vec![]));
                assert_eq!(cluster.storage.commit, 2);
                assert_eq!(cluster.storage.prune_index, 1);
            }

            #[test]
            fn request_heartbeat_commit_failure_should_report_commit_error() {
                let mut cluster = follower(1, 3, 1, 0, full_log(0));
                cluster.storage = storage(&[(1, 1)], 0);
                cluster.refresh_local_from_storage();
                cluster.storage.fail_commit = true;

                assert!(matches!(
                    serve(&mut cluster, &heartbeat(0, 1, 1, (1, 1), 1)),
                    ResponseType::CommitError(_)
                ));
            }

            #[test]
            fn request_heartbeat_prune_failure_should_still_succeed() {
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                cluster.storage.fail_prune = true;
                let mut beat = heartbeat(0, 1, 1, (0, 0), 0);
                beat.prune_index = 4;

                assert_eq!(serve(&mut cluster, &beat), ResponseType::OkReport(vec![]));
            }

            #[test]
            fn request_heartbeat_diverged_log_should_report_log_mismatch() {
                let mut cluster = follower(1, 3, 1, 0, full_log(2));

                assert_eq!(
                    serve(&mut cluster, &heartbeat(0, 1, 1, (3, 1), 2)),
                    mismatch_of((2, 3), (1, 1), (2, 2))
                );
            }

            #[test]
            fn request_append_should_store_commit_and_prune() {
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                cluster.storage.executed = Some(2);
                let mut append = append_of(0, 1, 1, &[(1, 1), (2, 1)], 2);
                append.prune_index = 1;

                assert_eq!(serve(&mut cluster, &append), ResponseType::OkReport(vec![]));
                assert_eq!(committed_data(&cluster), vec![1, 2]);
                assert_eq!(cluster.storage.prune_index, 1);
            }

            #[test]
            fn request_append_storage_failure_should_report_commit_error() {
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                cluster.storage.fail_append = true;

                assert!(matches!(
                    serve(&mut cluster, &append_of(0, 1, 1, &[(1, 1)], 0)),
                    ResponseType::CommitError(_)
                ));
                assert_eq!(cluster.local().log_index, 0);
            }

            #[test]
            fn request_append_commit_failure_should_report_commit_error() {
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                cluster.storage.fail_commit = true;

                assert!(matches!(
                    serve(&mut cluster, &append_of(0, 1, 1, &[(1, 1)], 1)),
                    ResponseType::CommitError(_)
                ));
            }

            #[test]
            fn request_append_prune_failure_should_still_succeed() {
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                cluster.storage.fail_prune = true;
                let mut append = append_of(0, 1, 1, &[(1, 1)], 0);
                append.prune_index = 1;

                assert_eq!(serve(&mut cluster, &append), ResponseType::OkReport(vec![]));
            }

            #[test]
            fn request_append_with_a_gap_should_report_log_mismatch() {
                let mut cluster = follower(1, 3, 1, 0, full_log(1));

                assert_eq!(
                    serve(&mut cluster, &append_of(0, 1, 1, &[(3, 1)], 0)),
                    mismatch_of((1, 3), (1, 1), (1, 3))
                );
            }

            #[test]
            fn request_append_of_another_term_should_replace_the_uncommitted_tail() {
                let mut cluster = follower(1, 3, 2, 0, storage(&[(1, 1), (2, 1), (3, 1)], 1));

                let result = serve(&mut cluster, &append_of(0, 1, 2, &[(2, 2)], 1));

                assert_eq!(result, ResponseType::OkReport(vec![]));
                let stored: Vec<(u64, u64)> = cluster
                    .storage
                    .logs
                    .iter()
                    .map(|l| (l.index, l.term))
                    .collect();
                assert_eq!(stored, vec![(1, 1), (2, 2)]);
                assert_eq!(cluster.local().log_index, 2);
                assert_eq!(cluster.local().log_term, 2);
            }

            #[test]
            fn request_append_of_another_term_over_a_committed_entry_should_mismatch() {
                let mut cluster = follower(1, 3, 2, 0, storage(&[(1, 1), (2, 1)], 2));

                assert!(matches!(
                    serve(&mut cluster, &append_of(0, 1, 2, &[(2, 2)], 2)),
                    ResponseType::LogMismatch(_)
                ));
                assert_eq!(cluster.storage.logs[1].term, 1);
            }

            #[test]
            fn request_append_of_a_known_entry_should_be_idempotent() {
                let mut cluster = follower(1, 3, 1, 0, full_log(3));
                let before = cluster.storage.clone().logs;

                let result = serve(&mut cluster, &append_of(0, 1, 1, &[(2, 1), (3, 1)], 3));

                assert_eq!(result, ResponseType::OkReport(vec![]));
                assert_eq!(cluster.storage.logs, before);
            }

            #[test]
            fn request_append_of_a_pruned_committed_entry_should_be_idempotent() {
                let mut cluster = follower(1, 3, 1, 0, storage(&[(3, 1)], 3));
                cluster.storage.prune_index = 2;

                assert_eq!(
                    serve(&mut cluster, &append_of(0, 1, 1, &[(2, 1)], 3)),
                    ResponseType::OkReport(vec![])
                );
                assert_eq!(cluster.storage.logs.len(), 1);
            }

            #[test]
            fn request_append_of_a_missing_uncommitted_entry_should_mismatch() {
                let mut cluster = follower(1, 3, 1, 0, storage(&[(3, 1)], 0));
                cluster.storage.prune_index = 2;

                assert!(matches!(
                    serve(&mut cluster, &append_of(0, 1, 1, &[(2, 1)], 0)),
                    ResponseType::LogMismatch(_)
                ));
            }

            #[test]
            fn request_append_with_unreadable_storage_should_mismatch() {
                let mut cluster = follower(1, 3, 1, 0, storage(&[(1, 1), (2, 1)], 0));
                cluster.storage.fail_logs = true;

                assert!(matches!(
                    serve(&mut cluster, &append_of(0, 1, 1, &[(2, 1)], 0)),
                    ResponseType::LogMismatch(_)
                ));
            }

            #[test]
            fn request_append_of_an_older_term_after_the_tail_should_mismatch() {
                let mut cluster = follower(1, 3, 3, 0, storage(&[(1, 2)], 0));

                assert!(matches!(
                    serve(&mut cluster, &append_of(0, 1, 3, &[(2, 1)], 0)),
                    ResponseType::LogMismatch(_)
                ));
            }

            #[test]
            fn request_vote_should_store_the_term_before_granting_and_only_when_it_changes() {
                let mut voter = node(2, 3, storage(&[(1, 1)], 1));

                assert_eq!(
                    serve(&mut voter, &vote(0, 2, 5, (1, 1), 1)),
                    ResponseType::Ok
                );
                assert_eq!(voter.storage.term, 5);
                assert_eq!(voter.storage.term_writes, 1);

                serve(&mut voter, &heartbeat(0, 2, 5, (1, 1), 1));
                assert_eq!(voter.storage.term_writes, 1);
            }

            #[test]
            fn request_vote_with_a_failing_term_store_should_not_be_granted() {
                let mut voter = node(2, 3, storage(&[(1, 1)], 1));
                voter.storage.fail_term = true;

                assert!(matches!(
                    serve(&mut voter, &vote(0, 2, 5, (1, 1), 1)),
                    ResponseType::CommitError(_)
                ));
                assert!(matches!(voter.state, ClusterState::Election));
                assert_eq!(voter.term, 1);
            }

            #[test]
            fn request_of_a_new_term_should_store_it_once() {
                let mut cluster = node(1, 3, MemStorage::default());

                serve(&mut cluster, &heartbeat(0, 1, 4, (0, 0), 0));
                serve(&mut cluster, &heartbeat(0, 1, 4, (0, 0), 0));

                assert_eq!(cluster.storage.term, 4);
                assert_eq!(cluster.storage.term_writes, 1);
            }

            #[test]
            fn request_of_a_new_term_with_a_failing_term_store_should_report_commit_error() {
                let mut cluster = node(1, 3, MemStorage::default());
                cluster.storage.fail_term = true;

                assert!(matches!(
                    serve(&mut cluster, &heartbeat(0, 1, 4, (0, 0), 0)),
                    ResponseType::CommitError(_)
                ));
                assert!(matches!(cluster.state, ClusterState::Election));
                assert_eq!(cluster.term, 0);
            }

            #[test]
            fn request_of_a_higher_term_should_make_a_leader_abandon_its_pending_writes() {
                let mut cluster = leader(1, 3, 2, full_log(1));
                cluster.storage.pending = vec![2];

                serve(&mut cluster, &heartbeat(0, 1, 3, (1, 1), 1));

                assert_eq!(cluster.leader(), Some(0));
                assert_eq!(cluster.storage.abandoned, 1);
            }

            #[test]
            fn request_of_the_same_term_should_keep_the_pending_writes_of_a_follower() {
                let mut cluster = follower(1, 3, 2, 0, full_log(1));
                cluster.storage.pending = vec![2];

                serve(&mut cluster, &heartbeat(0, 1, 2, (1, 1), 1));

                assert_eq!(cluster.storage.abandoned, 0);
            }

            #[test]
            fn request_pre_vote_should_be_refused_by_a_leader_and_a_live_follower() {
                let mut leading = leader(1, 3, 1, MemStorage::default());
                assert!(matches!(
                    serve(&mut leading, &pre_vote(0, 1, 2, (0, 0), 0)),
                    ResponseType::LeaderMismatch(_)
                ));

                let mut following = follower(1, 3, 1, 0, MemStorage::default());
                assert!(matches!(
                    serve(&mut following, &pre_vote(2, 1, 2, (0, 0), 0)),
                    ResponseType::LeaderMismatch(_)
                ));

                clock().advance(ms(400));
                assert_eq!(
                    serve(&mut following, &pre_vote(2, 1, 2, (0, 0), 0)),
                    ResponseType::Ok
                );
            }

            #[test]
            fn request_pre_vote_with_a_shorter_log_should_mismatch() {
                let mut cluster = node(1, 3, full_log(3));

                assert!(matches!(
                    serve(&mut cluster, &pre_vote(0, 1, 2, (2, 1), 2)),
                    ResponseType::LogMismatch(_)
                ));
            }

            #[test]
            fn request_vote_should_adopt_the_candidate_term_and_vote_once() {
                let mut cluster = node(2, 3, full_log(1));

                assert_eq!(
                    serve(&mut cluster, &vote(0, 2, 5, (1, 1), 1)),
                    ResponseType::Ok
                );
                assert_eq!(cluster.term, 5);
                assert_eq!(
                    serve(&mut cluster, &vote(1, 2, 5, (1, 1), 1)),
                    ResponseType::AlreadyVoted(MismatchedValues {
                        local: Some(5),
                        requested: Some(5),
                    })
                );
                assert_eq!(
                    serve(&mut cluster, &vote(1, 2, 6, (1, 1), 1)),
                    ResponseType::Ok
                );
            }

            #[test]
            fn request_vote_should_be_refused_by_a_leader_follower_and_stale_term() {
                let mut leading = leader(2, 3, 5, MemStorage::default());
                assert!(matches!(
                    serve(&mut leading, &vote(0, 2, 9, (0, 0), 0)),
                    ResponseType::LeaderMismatch(_)
                ));

                let mut following = follower(2, 3, 5, 1, MemStorage::default());
                assert!(matches!(
                    serve(&mut following, &vote(0, 2, 9, (0, 0), 0)),
                    ResponseType::LeaderMismatch(_)
                ));

                let mut waiting = node(2, 3, MemStorage::default());
                waiting.term = 5;
                assert_eq!(
                    serve(&mut waiting, &vote(0, 2, 4, (0, 0), 0)),
                    term_mismatch(5, 4)
                );
            }

            #[test]
            fn request_vote_should_let_a_candidate_yield_to_a_higher_term() {
                let mut candidate = node(1, 3, MemStorage::default());
                block_on(candidate.election()).unwrap();
                assert_eq!(candidate.term, 1);

                assert!(matches!(
                    serve(&mut candidate, &vote(0, 1, 1, (0, 0), 0)),
                    ResponseType::LeaderMismatch(_)
                ));
                assert_eq!(
                    serve(&mut candidate, &vote(0, 1, 2, (0, 0), 0)),
                    ResponseType::Ok
                );
                assert_eq!(candidate.term, 2);
            }
        }

        mod response {
            use super::*;

            #[test]
            fn response_stale_term_should_be_ignored() {
                let mut cluster = leader(0, 3, 4, full_log(1));
                let old = vote(0, 1, 2, (1, 1), 1);

                assert!(respond(&mut cluster, &old, &reply(ResponseType::Ok)).is_none());
                assert!(matches!(cluster.state, ClusterState::Leader));
                assert_eq!(cluster.term, 4);
            }

            #[test]
            fn response_stale_vote_should_not_move_the_term_back() {
                let mut candidate = node(0, 3, MemStorage::default());
                block_on(candidate.election()).unwrap();
                block_on(candidate.election()).unwrap();
                assert_eq!(candidate.term, 2);

                let old = vote(0, 1, 1, (0, 0), 0);
                let ok = Response::new(0, ResponseType::Ok);

                assert!(respond(&mut candidate, &old, &ok).is_none());
                assert!(matches!(candidate.state, ClusterState::Candidate));
                assert_eq!(candidate.term, 2);
            }

            #[test]
            fn response_pre_vote_majority_should_start_the_election() {
                let mut cluster = node(0, 3, MemStorage::default());
                let pre = cluster.pre_election();
                let ok = Response::new(1, ResponseType::Ok);

                let votes = respond(&mut cluster, &pre[0], &ok).unwrap();

                assert!(matches!(cluster.state, ClusterState::Candidate));
                assert_eq!(votes.len(), 2);
                assert!(matches!(votes[0].data, RequestType::Vote));
                assert_eq!(votes[0].term, 1);
            }

            #[test]
            fn response_pre_vote_majority_should_store_the_term_of_the_election() {
                let mut cluster = node(0, 3, MemStorage::default());
                let pre = cluster.pre_election();

                respond(&mut cluster, &pre[0], &Response::new(1, ResponseType::Ok)).unwrap();

                assert_eq!(cluster.storage.term, 1);
                assert_eq!(cluster.storage.term_writes, 1);
            }

            #[test]
            fn response_pre_vote_majority_with_a_failing_term_store_should_not_start_the_election()
            {
                let mut cluster = node(0, 3, MemStorage::default());
                cluster.storage.fail_term = true;
                let pre = cluster.pre_election();

                let votes = respond(&mut cluster, &pre[0], &Response::new(1, ResponseType::Ok));

                assert!(votes.is_none());
                assert!(matches!(cluster.state, ClusterState::Election));
                assert_eq!(cluster.term, 0);
            }

            #[test]
            fn response_vote_majority_should_append_a_noop_that_commits_the_earlier_terms() {
                let mut cluster = node(0, 3, storage(&[(1, 1), (2, 1)], 0));
                let votes = block_on(cluster.election()).unwrap();

                let heartbeats =
                    respond(&mut cluster, &votes[0], &Response::new(1, ResponseType::Ok)).unwrap();

                assert_eq!(
                    cluster
                        .storage
                        .logs
                        .last()
                        .map(|l| (l.index, l.term, l.data)),
                    Some((3, 2, 0))
                );
                assert_eq!(cluster.storage.commit, 0);
                assert!(
                    heartbeats
                        .iter()
                        .all(|h| h.log_index == 3 && h.log_term == 2)
                );

                respond(&mut cluster, &heartbeats[0], &report(vec![], 0));

                assert_eq!(cluster.storage.commit, 3);
            }

            #[test]
            fn response_vote_majority_on_an_empty_log_should_send_the_noop_to_everyone() {
                let mut cluster = node(0, 3, MemStorage::default());
                let votes = block_on(cluster.election()).unwrap();

                let requests =
                    respond(&mut cluster, &votes[0], &Response::new(1, ResponseType::Ok)).unwrap();

                assert_eq!(requests.len(), 2);
                assert!(
                    requests
                        .iter()
                        .all(|r| r.is_append() && sent_indices(r) == vec![1])
                );
            }

            #[test]
            fn response_vote_majority_with_a_failing_append_should_step_down() {
                let mut cluster = node(0, 3, full_log(1));
                cluster.storage.fail_append = true;
                let votes = block_on(cluster.election()).unwrap();

                let requests =
                    respond(&mut cluster, &votes[0], &Response::new(1, ResponseType::Ok));

                assert!(requests.is_none());
                assert!(matches!(cluster.state, ClusterState::Election));
            }

            #[test]
            fn response_higher_term_should_make_a_leader_abandon_its_pending_writes() {
                let mut cluster = synced_leader();
                cluster.storage.pending = vec![6];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                respond(&mut cluster, &sent, &reply(term_mismatch(7, 1)));

                assert_eq!(cluster.storage.abandoned, 1);
            }

            #[test]
            fn response_higher_term_with_a_failing_term_store_should_still_step_down() {
                let mut cluster = synced_leader();
                cluster.storage.fail_term = true;
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                respond(&mut cluster, &sent, &reply(term_mismatch(7, 1)));

                assert!(matches!(cluster.state, ClusterState::Election));
                assert_eq!(cluster.term, 7);
            }

            #[test]
            fn response_leader_failure_should_not_force_the_resync_on_every_heartbeat() {
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                let mut resyncs = 0;

                for _ in 0..5 {
                    let sent = heartbeat(0, 1, 1, (5, 1), 5);
                    respond(&mut cluster, &sent, &report(vec![], 5));
                    resyncs += cluster
                        .heartbeat_to(1)
                        .iter()
                        .filter(|r| matches!(r.data, RequestType::Resync))
                        .count();
                }

                assert!(resyncs <= 1);
            }

            #[test]
            fn response_leader_failure_should_let_the_watermark_advance_after_the_resync() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                respond(&mut cluster, &sent, &report(vec![], 5));
                let resyncs = cluster.heartbeat_to(1);

                // WHEN
                respond(&mut cluster, &sent, &report(vec![], 5));

                // THEN
                assert!(matches!(resyncs[1].data, RequestType::Resync));
                assert!(!cluster.node(1).force_resync);
                assert_eq!(cluster.node(1).exec_reconciled, 5);
            }

            #[test]
            fn response_second_leader_failure_after_a_resync_should_force_it_again() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                respond(&mut cluster, &sent, &report(vec![], 5));
                cluster.heartbeat_to(1);
                respond(&mut cluster, &sent, &report(vec![], 5));
                cluster.storage.failed = vec![4, 7];
                cluster.storage.executed = Some(8);
                cluster.node_mut(1).log_commit = 8;

                // WHEN
                let sent = heartbeat(0, 1, 1, (5, 1), 8);
                respond(&mut cluster, &sent, &report(vec![], 8));

                // THEN
                assert!(cluster.node(1).force_resync);
            }

            #[test]
            fn response_failed_resync_should_be_retried_only_after_a_term_timeout() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                respond(&mut cluster, &sent, &report(vec![], 5));
                let resync = cluster.heartbeat_to(1).remove(1);
                respond(
                    &mut cluster,
                    &resync,
                    &Response::new(1, ResponseType::Unreachable),
                );

                // WHEN
                respond(&mut cluster, &sent, &report(vec![], 5));
                let immediately = cluster.node(1).force_resync;
                clock().advance(ms(301));
                respond(&mut cluster, &sent, &report(vec![], 5));

                // THEN
                assert!(!immediately);

                // AND
                assert!(cluster.node(1).force_resync);
            }

            #[test]
            fn response_answered_resync_should_not_back_off() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                respond(&mut cluster, &sent, &report(vec![], 5));
                let resync = cluster.heartbeat_to(1).remove(1);

                // WHEN
                respond(&mut cluster, &resync, &Response::new(1, ResponseType::Ok));

                // THEN
                assert!(cluster.node(1).resync_retry.is_none());
            }

            #[test]
            fn response_pre_vote_without_majority_should_wait() {
                let mut cluster = node(0, 5, MemStorage::default());
                let pre = cluster.pre_election();
                let ok = Response::new(1, ResponseType::Ok);

                assert!(respond(&mut cluster, &pre[0], &ok).is_none());
                assert!(matches!(cluster.state, ClusterState::Election));
            }

            #[test]
            fn response_vote_majority_should_win_and_reset_follower_progress() {
                let mut cluster = node(0, 3, full_log(2));
                cluster.node_mut(1).log_index = 2;
                cluster.node_mut(1).log_term = 1;
                cluster.node_mut(1).in_flight = Some(clock().instant());
                let votes = block_on(cluster.election()).unwrap();
                let ok = Response::new(1, ResponseType::Ok);

                let heartbeats = respond(&mut cluster, &votes[0], &ok).unwrap();

                assert!(matches!(cluster.state, ClusterState::Leader));
                assert_eq!(cluster.term, 2);
                assert_eq!(heartbeats.len(), 2);
                assert_eq!(cluster.node(1).log_index, 0);
                assert!(heartbeats.iter().all(|h| h.is_heartbeat()));
            }

            #[test]
            fn response_vote_without_majority_should_stay_candidate() {
                let mut cluster = node(0, 5, MemStorage::default());
                let votes = block_on(cluster.election()).unwrap();
                let ok = Response::new(1, ResponseType::Ok);

                assert!(respond(&mut cluster, &votes[0], &ok).is_none());
                assert!(matches!(cluster.state, ClusterState::Candidate));
            }

            #[test]
            fn response_follower_failure_should_queue_resync_dbs_once() {
                let mut cluster = synced_leader();
                cluster.storage.resolve_result = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                respond(&mut cluster, &sent, &report(vec![3], 5));
                respond(&mut cluster, &sent, &report(vec![3], 5));

                assert_eq!(cluster.node(1).pending_resync_dbs, vec![db("a")]);
                assert_eq!(cluster.node(1).exec_reconciled, 0);
            }

            #[test]
            fn response_follower_failure_already_sent_should_not_queue_again() {
                let mut cluster = synced_leader();
                cluster.storage.resolve_result = vec![db("a")];
                cluster.node_mut(1).sent_resync_dbs = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                respond(&mut cluster, &sent, &report(vec![3], 5));

                assert!(cluster.node(1).pending_resync_dbs.is_empty());
            }

            #[test]
            fn response_leader_failure_should_force_resync() {
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                respond(&mut cluster, &sent, &report(vec![], 5));

                assert!(cluster.node(1).force_resync);
                assert_eq!(cluster.node(1).exec_reconciled, 0);
            }

            #[test]
            fn response_failures_outside_the_reconciled_window_should_be_ignored() {
                let mut cluster = synced_leader();
                cluster.node_mut(1).exec_reconciled = 2;
                cluster.storage.failed = vec![2, 4, 9];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                respond(&mut cluster, &sent, &report(vec![1, 4, 9], 5));

                assert!(cluster.node(1).pending_resync_dbs.is_empty());
                assert!(!cluster.node(1).force_resync);
                assert_eq!(cluster.node(1).exec_reconciled, 5);
            }

            #[test]
            fn response_clean_report_should_advance_the_watermark() {
                let mut cluster = synced_leader();
                let sent = append_of(0, 1, 1, &[(5, 1)], 5);
                cluster.node_mut(1).append_failures = 2;

                respond(&mut cluster, &sent, &report(vec![], 4));

                assert_eq!(cluster.node(1).exec_reconciled, 4);
                assert_eq!(cluster.node(1).append_failures, 0);
            }

            #[test]
            fn response_plain_ok_should_reset_failures_and_catch_up() {
                let mut cluster = synced_leader();
                cluster.node_mut(1).append_failures = 2;
                let sent = heartbeat(0, 1, 1, (3, 1), 3);

                let requests = respond(&mut cluster, &sent, &Response::new(1, ResponseType::Ok));

                assert_eq!(cluster.node(1).append_failures, 0);
                let requests = requests.unwrap();
                assert_eq!(sent_indices(&requests[0]), vec![4, 5]);
            }

            #[test]
            fn response_ok_of_a_node_behind_the_pruned_log_should_force_resync() {
                let mut cluster = synced_leader();
                cluster.storage.logs.retain(|l| l.index > 3);
                cluster.storage.prune_index = 3;
                let sent = heartbeat(0, 1, 1, (0, 0), 0);

                let requests = respond(&mut cluster, &sent, &Response::new(1, ResponseType::Ok));

                assert!(requests.is_none());
                assert!(cluster.node(1).force_resync);
            }

            #[test]
            fn response_ok_with_lagging_commit_should_send_a_heartbeat() {
                let mut cluster = synced_leader();
                let sent = heartbeat(0, 1, 1, (5, 1), 2);

                let requests = respond(&mut cluster, &sent, &Response::new(1, ResponseType::Ok));

                let requests = requests.unwrap();
                assert!(requests[0].is_heartbeat());
            }

            #[test]
            fn response_commit_error_of_the_commit_should_fail() {
                let mut cluster = leader(0, 3, 1, full_log(0));
                cluster.storage = storage(&[(1, 1)], 0);
                cluster.refresh_local_from_storage();
                cluster.storage.fail_commit = true;
                let sent = append_of(0, 1, 1, &[(1, 1)], 0);

                assert!(
                    block_on(cluster.response(&sent, &Response::new(1, ResponseType::Ok))).is_err()
                );
            }

            #[test]
            fn response_quorum_ack_should_commit_and_prune() {
                let mut cluster = leader(0, 3, 1, storage(&[(1, 1), (2, 1), (3, 1)], 0));
                cluster.storage.executed = Some(3);
                cluster.node_mut(1).log_commit = 2;
                cluster.node_mut(2).log_commit = 2;
                let sent = append_of(0, 1, 1, &[(3, 1)], 2);

                let requests = respond(&mut cluster, &sent, &report(vec![], 3)).unwrap();

                assert_eq!(cluster.storage.commit, 3);
                assert_eq!(cluster.storage.prune_index, 1);
                assert!(requests.iter().any(|r| r.target == 2));
            }

            #[test]
            fn response_prune_failure_should_not_fail_the_commit() {
                let mut cluster = leader(0, 3, 1, storage(&[(1, 1), (2, 1), (3, 1)], 0));
                cluster.storage.fail_prune = true;
                cluster.node_mut(1).log_commit = 2;
                cluster.node_mut(2).log_commit = 2;
                let sent = append_of(0, 1, 1, &[(3, 1)], 2);

                respond(&mut cluster, &sent, &report(vec![], 3));

                assert_eq!(cluster.storage.commit, 3);
            }

            #[test]
            fn response_resync_replies_should_clear_the_sent_databases() {
                let mut cluster = synced_leader();
                cluster.node_mut(1).sent_resync_dbs = vec![db("a"), db("b")];
                let dbs = request(0, 1, 1, (5, 1), 5, RequestType::ResyncDbs(vec![db("a")]));
                let plain = request(0, 1, 1, (5, 1), 5, RequestType::Resync);

                for result in [
                    ResponseType::Ok,
                    ResponseType::CommitError("e".into()),
                    ResponseType::Unreachable,
                    ResponseType::PayloadTooLarge,
                ] {
                    assert!(respond(&mut cluster, &plain, &reply(result)).is_none());
                }
                assert!(respond(&mut cluster, &dbs, &reply(ResponseType::Ok)).is_none());

                assert_eq!(cluster.node(1).sent_resync_dbs, vec![db("b")]);
            }

            #[test]
            fn response_log_mismatch_should_resume_after_the_matching_entry() {
                let mut cluster = synced_leader();
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let mismatch = reply(mismatch_of((2, 5), (1, 1), (1, 5)));

                let requests = respond(&mut cluster, &sent, &mismatch).unwrap();

                assert_eq!(sent_indices(&requests[0]), vec![3, 4, 5]);
            }

            #[test]
            fn response_log_mismatch_should_restart_from_commit_on_a_diverged_entry() {
                let mut cluster = synced_leader();
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let mismatch = reply(mismatch_of((2, 5), (2, 5), (1, 5)));

                let requests = respond(&mut cluster, &sent, &mismatch).unwrap();

                assert_eq!(sent_indices(&requests[0]), vec![2, 3, 4, 5]);
            }

            #[test]
            fn response_log_mismatch_without_follower_commit_should_use_the_tracked_one() {
                let mut cluster = synced_leader();
                cluster.node_mut(1).log_commit = 3;
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let mismatch = reply(ResponseType::LogMismatch(LogMismatch {
                    index: MismatchedValues {
                        local: None,
                        requested: None,
                    },
                    term: MismatchedValues {
                        local: None,
                        requested: None,
                    },
                    commit: MismatchedValues {
                        local: None,
                        requested: None,
                    },
                }));

                let requests = respond(&mut cluster, &sent, &mismatch).unwrap();

                assert_eq!(sent_indices(&requests[0]), vec![4, 5]);
            }

            #[test]
            fn response_log_mismatch_beyond_the_pruned_log_should_force_resync() {
                let mut cluster = synced_leader();
                cluster.storage.logs.retain(|l| l.index > 3);
                cluster.storage.prune_index = 3;
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let mismatch = reply(mismatch_of((1, 5), (1, 1), (1, 5)));

                assert!(respond(&mut cluster, &sent, &mismatch).is_none());
                assert!(cluster.node(1).force_resync);
            }

            #[test]
            fn response_log_mismatch_with_nothing_to_send_should_force_resync() {
                let mut cluster = synced_leader();
                cluster.storage.logs.clear();
                cluster.storage.prune_index = 5;
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let mismatch = reply(mismatch_of((1, 5), (1, 1), (1, 5)));

                assert!(respond(&mut cluster, &sent, &mismatch).is_none());
                assert!(cluster.node(1).force_resync);
            }

            #[test]
            fn response_log_mismatch_storage_failure_should_fail() {
                let mut cluster = synced_leader();
                cluster.storage.fail_logs = true;
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let mismatch = reply(mismatch_of((1, 5), (1, 1), (1, 5)));

                assert!(block_on(cluster.response(&sent, &mismatch)).is_err());
            }

            #[test]
            fn response_term_mismatch_should_step_down_only_for_a_higher_term() {
                let mut cluster = synced_leader();
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                respond(&mut cluster, &sent, &reply(term_mismatch(1, 1)));
                assert!(matches!(cluster.state, ClusterState::Leader));

                respond(&mut cluster, &sent, &reply(term_mismatch(7, 1)));
                assert!(matches!(cluster.state, ClusterState::Election));
                assert_eq!(cluster.term, 7);

                let late = heartbeat(0, 1, 7, (5, 1), 5);
                respond(
                    &mut cluster,
                    &late,
                    &reply(ResponseType::TermMismatch(MismatchedValues {
                        local: None,
                        requested: None,
                    })),
                );
                assert_eq!(cluster.term, 7);
            }

            #[test]
            fn response_resyncing_should_reset_the_append_failures() {
                let mut cluster = synced_leader();
                cluster.node_mut(1).append_failures = 2;
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                assert!(respond(&mut cluster, &sent, &reply(ResponseType::Resyncing)).is_none());
                assert_eq!(cluster.node(1).append_failures, 0);
            }

            #[test]
            fn response_unreachable_should_neither_resync_nor_count() {
                let mut cluster = synced_leader();
                cluster.node_mut(1).append_failures = 1;
                let sent = append_of(0, 1, 1, &[(5, 1)], 5);

                assert!(respond(&mut cluster, &sent, &reply(ResponseType::Unreachable)).is_none());
                assert!(!cluster.node(1).force_resync);
                assert_eq!(cluster.node(1).append_failures, 1);
                assert!(cluster.node(1).in_flight.is_none());
            }

            #[test]
            fn response_payload_too_large_append_should_send_a_lone_resync() {
                let mut cluster = synced_leader();
                let sent = append_of(0, 1, 1, &[(5, 1)], 5);

                let requests =
                    respond(&mut cluster, &sent, &reply(ResponseType::PayloadTooLarge)).unwrap();

                assert_eq!(requests.len(), 1);
                assert!(matches!(requests[0].data, RequestType::Resync));
            }

            #[test]
            fn response_payload_too_large_heartbeat_should_be_ignored() {
                let mut cluster = synced_leader();
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                assert!(
                    respond(&mut cluster, &sent, &reply(ResponseType::PayloadTooLarge)).is_none()
                );
            }

            #[test]
            fn response_repeated_append_commit_errors_should_force_resync() {
                let mut cluster = synced_leader();
                let sent = append_of(0, 1, 1, &[(5, 1)], 5);
                let failed = reply(ResponseType::CommitError("disk".into()));

                for _ in 0..(APPEND_FAILURE_THRESHOLD - 1) {
                    respond(&mut cluster, &sent, &failed);
                    assert!(!cluster.node(1).force_resync);
                }
                respond(&mut cluster, &sent, &failed);

                assert!(cluster.node(1).force_resync);
                assert_eq!(cluster.node(1).append_failures, 0);
            }

            #[test]
            fn response_heartbeat_commit_error_should_only_be_logged() {
                let mut cluster = synced_leader();
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                assert!(
                    respond(
                        &mut cluster,
                        &sent,
                        &reply(ResponseType::CommitError("disk".into()))
                    )
                    .is_none()
                );
                assert!(!cluster.node(1).force_resync);
            }

            #[test]
            fn response_unexpected_combination_should_be_ignored() {
                let mut cluster = follower(1, 3, 1, 0, full_log(1));
                let sent = heartbeat(1, 0, 1, (1, 1), 1);

                assert!(respond(&mut cluster, &sent, &reply(ResponseType::Ok)).is_none());
                assert!(matches!(cluster.state, ClusterState::Follower(0)));
            }
        }

        mod send_logs {
            use super::*;

            #[test]
            fn send_logs_should_keep_the_budget_and_one_oversized_entry() {
                let mut cluster = synced_leader();
                cluster.max_append_size = 1;
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let mismatch = reply(mismatch_of((1, 5), (1, 1), (1, 5)));

                let requests = respond(&mut cluster, &sent, &mismatch).unwrap();

                assert_eq!(sent_indices(&requests[0]), vec![2]);
            }

            #[test]
            fn send_logs_should_fit_as_many_entries_as_the_budget_allows() {
                let mut cluster = synced_leader();
                let entry = log(2, 1).serialized_size();
                let overhead = append_of(0, 1, 1, &[], 5).serialized_size();
                cluster.max_append_size = overhead + 2 * entry;
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let mismatch = reply(mismatch_of((1, 5), (1, 1), (1, 5)));

                let requests = respond(&mut cluster, &sent, &mismatch).unwrap();

                assert_eq!(sent_indices(&requests[0]), vec![2, 3]);
                assert_eq!(requests[0].log_index, 3);
                assert_eq!(requests[0].log_commit, 3);
            }

            #[test]
            fn send_logs_should_attach_forced_resync_and_databases() {
                let mut cluster = synced_leader();
                cluster.node_mut(1).force_resync = true;
                cluster.node_mut(1).pending_resync_dbs = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let mismatch = reply(mismatch_of((1, 5), (1, 1), (1, 5)));

                let requests = respond(&mut cluster, &sent, &mismatch).unwrap();

                assert_eq!(requests.len(), 3);
                assert!(matches!(requests[1].data, RequestType::Resync));
                assert_eq!(requests[2].resync_dbs(), Some(&vec![db("a")]));
                assert_eq!(cluster.node(1).sent_resync_dbs, vec![db("a")]);
                assert!(!cluster.node(1).force_resync);
            }
        }

        mod heartbeat_to {
            use super::*;

            #[test]
            fn heartbeat_to_should_carry_pending_work_once() {
                let mut cluster = synced_leader();
                cluster.node_mut(1).force_resync = true;
                cluster.node_mut(1).pending_resync_dbs = vec![db("a")];
                cluster.node_mut(1).sent_resync_dbs = vec![db("a")];
                cluster.node_mut(1).exec_reconciled = 4;

                let first = cluster.heartbeat_to(1);
                let second = cluster.heartbeat_to(1);

                assert_eq!(first.len(), 3);
                assert_eq!(first[0].exec_reconciled, 4);
                assert_eq!(cluster.node(1).sent_resync_dbs, vec![db("a")]);
                assert_eq!(second.len(), 1);
            }
        }

        mod heartbeat {
            use super::*;

            #[test]
            fn heartbeat_should_resend_after_the_in_flight_timeout() {
                let mut cluster = synced_leader();
                clock().advance(ms(150));
                assert!(!cluster.heartbeat().is_empty());
                assert!(cluster.heartbeat().is_empty());

                clock().advance(Duration::from_secs(3));
                assert_eq!(cluster.heartbeat().len(), 2);
            }
        }
    }
}
