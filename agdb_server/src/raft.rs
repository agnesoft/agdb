use crate::server_error::ServerResult;
use agdb::AgdbSerialize;
use agdb::DbId;
use agdb::DbSerialize;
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
    // Produced locally by the leader's transport when a request never got a
    // reply (connection refused, proxy error, timeout). Never sent over the wire.
    Unreachable,
    // Produced locally when the follower (or a proxy in front of it) rejected
    // the request body as too large (HTTP 413). Never sent over the wire.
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

// Hand-written to leave out `db_id`: it is local to each node's log storage.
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
}

pub(crate) struct Cluster<T, N, S: Storage<T, N>> {
    pub(crate) storage: S,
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

impl<T: Clone + AgdbSerialize, N, S: Storage<T, N>> Cluster<T, N, S> {
    pub(crate) fn new(storage: S, settings: ClusterSettings) -> Self {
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
                    timer: Instant::now(),
                    voted: i == settings.index,
                    append_failures: 0,
                    force_resync: false,
                    in_flight: None,
                    pending_resync_dbs: vec![],
                    sent_resync_dbs: vec![],
                    exec_reconciled: 0,
                })
                .collect(),
            hash: settings.hash,
            size: settings.size,
            index: settings.index,
            term: if settings.size == 1 {
                1
            } else {
                storage.log_term()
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
            phantom_data: PhantomData {},
        }
    }

    pub(crate) async fn append(
        &mut self,
        data: T,
        notifier: Option<N>,
    ) -> ServerResult<Vec<Request<T>>> {
        self.local_mut().log_index += 1;
        self.local_mut().log_term = self.term;

        let log = Log {
            db_id: None,
            index: self.local().log_index,
            term: self.term,
            data,
        };

        let prune_index = self.storage.prune_index();
        let requests: Vec<Request<T>> = self
            .nodes
            .iter()
            .filter(|node| self.index != node.index && !self.is_in_flight(node))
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
            self.node_mut(request.target).in_flight = Some(Instant::now());
        });
        self.storage.append(log, notifier).await?;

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

    pub(crate) fn process(&mut self) -> Option<Vec<Request<T>>> {
        if let ClusterState::Leader = self.state {
            let requests = self.heartbeat();

            if requests.is_empty() {
                return None;
            }

            return Some(requests);
        } else {
            if let ClusterState::Election = self.state
                && self.local().timer.elapsed() >= self.election_timeout
            {
                let requests = self.pre_election();
                self.local_mut().timer = Instant::now();
                self.election_timeout = self.heartbeat_timeout;
                return Some(requests);
            }

            if self.local().timer.elapsed() > self.term_timeout {
                self.state = ClusterState::Election;
                self.local_mut().timer = Instant::now();
                self.election_timeout = self.first_election_timeout;
            }
        }

        None
    }

    pub(crate) async fn request(&mut self, request: &Request<T>) -> Response {
        let response = match request.data {
            RequestType::Append(ref logs) => self.append_request(request, logs).await,
            RequestType::Heartbeat => self.heartbeat_request(request).await,
            RequestType::Resync => self.resync_request(request),
            RequestType::ResyncDbs(_) => self.resync_dbs_request(request),
            RequestType::PreVote => self.pre_vote_request(request),
            RequestType::Vote => self.vote_request(request),
        };

        if !matches!(request.data, RequestType::PreVote) {
            self.local_mut().timer = Instant::now();
        }

        let mut response = match response {
            Ok(response) => response,
            Err(response) => response,
        };

        // Process watermark from leader (heartbeat/append only).
        // clear_failed_up_to is idempotent — no need to track the
        // last watermark; the storage is the source of truth.
        if matches!(
            request.data,
            RequestType::Heartbeat | RequestType::Append(_)
        ) && request.exec_reconciled > 0
        {
            self.storage
                .clear_failed_up_to(request.exec_reconciled)
                .await;
        }

        // Promote Ok → OkReport for heartbeat/append so the leader
        // gets the follower's failed indices in a dedicated variant.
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

        if let Leader = self.state
            && request.term == self.term
            && matches!(request.data, Heartbeat | Append(_))
        {
            self.node_mut(request.target).in_flight = None;
        }

        match (&self.state, &request.data, &response.result) {
            (Election, PreVote, OK) => Ok(self.pre_vote_received(request)),
            (Candidate, Vote, OK) => Ok(self.vote_received(request)),
            (Leader, Heartbeat | Append(_), OkReport(follower_failed)) => {
                self.node_mut(request.target).append_failures = 0;

                // Compare follower's reported failures against our own
                let leader_failed = self.storage.local_failed_indices();
                let node_reconciled = self.node(request.target).exec_reconciled;
                // WHY: independent logs complete out of order, a log is compared
                // only once both nodes executed it and all logs before it.
                let reconciled = self
                    .node(request.target)
                    .log_commit
                    .min(response.executed_index)
                    .min(self.storage.executed_index());

                // Follower-failed, leader-succeeded → per-DB resync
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

                // Leader-failed, follower-succeeded → force_resync
                let follower_set: std::collections::HashSet<u64> =
                    follower_failed.iter().copied().collect();
                let need_force = leader_failed.iter().any(|&idx| {
                    idx > node_reconciled && idx <= reconciled && !follower_set.contains(&idx)
                });

                if need_force {
                    crate::warn!(
                        "[{}] Node {} leader-failed divergence detected, forcing resync",
                        self.index,
                        request.target,
                    );
                    self.node_mut(request.target).force_resync = true;
                }

                // Advance watermark when no pending work for this node
                {
                    let node = self.node(request.target);
                    if node.pending_resync_dbs.is_empty() && !node.force_resync {
                        self.node_mut(request.target).exec_reconciled =
                            node_reconciled.max(reconciled);
                    }
                }

                self.commit_and_catch_up(request).await
            }
            // Backward compat: if a follower sends plain Ok (e.g. during
            // rolling upgrade), treat it as OkReport with no failures.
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
                Ok(None)
            }
            (Leader, Heartbeat | Append(_), LogMismatch(mismatch)) => {
                self.reconcile(request, mismatch).await
            }
            (_, _, TermMismatch(mismatch)) => {
                if let Some(remote_term) = mismatch.local
                    && remote_term > self.term
                {
                    self.term = remote_term;
                    self.state = ClusterState::Election;
                    self.local_mut().timer = Instant::now();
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
            // A node that is down or not started yet is not diverged: it is
            // retried on the next heartbeat and catches up via LogMismatch.
            (Leader, Heartbeat | Append(_), Unreachable) => Ok(None),
            // The path to the follower cannot carry this Append, so retrying
            // it would loop forever. The follower pulls the backlog itself
            // through the streamed resync instead. The Resync goes out alone:
            // a Heartbeat would be answered with a mismatch and trigger the
            // same oversized Append again before the resync starts.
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

        // Resume after the follower's last entry when we hold the same entry
        // (index and term): it would skip that prefix anyway, and an entry it
        // only got through resync (e.g. one too large to append) is not resent.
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
        // Gap detected: needed entries were pruned, follower must resync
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

        // The header must describe what is actually sent: the leader records
        // it as the follower's state on success (quorum, pruning, catch-up).
        if let Some(last) = logs.last() {
            request.log_index = last.index;
            request.log_term = last.term;
            request.log_commit = request.log_commit.min(last.index);
        }
        request.data = RequestType::Append(logs);

        let node = self.node_mut(target);
        node.timer = Instant::now();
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

    // Longest prefix for which the whole request body (`overhead` plus the
    // entries) fits `max_append_size`, but always at least one entry so an
    // oversized entry still gets a chance (and a 413 falls back to resync).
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
            ClusterState::Follower(leader) if self.local().timer.elapsed() <= self.term_timeout => {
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

    fn pre_vote_received(&mut self, request: &Request<T>) -> Option<Vec<Request<T>>> {
        self.node_mut(request.target).voted = true;

        let votes = self.nodes.iter().filter(|node| node.voted).count() as u64;
        let quorum = self.size / 2;

        if votes > quorum {
            self.local_mut().timer = Instant::now();
            return Some(self.election());
        }

        None
    }

    fn election(&mut self) -> Vec<Request<T>> {
        self.term += 1;
        self.state = ClusterState::Candidate;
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
                term: self.term,
                log_index: self.local().log_index,
                log_term: self.local().log_term,
                log_commit: self.local().log_commit,
                prune_index: 0,
                exec_reconciled: 0,
                data: RequestType::Vote,
            })
            .collect()
    }

    async fn append_request(
        &mut self,
        request: &Request<T>,
        logs: &[Log<T>],
    ) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_term(request)?;
        self.become_follower(request);
        self.update_node(
            request.index,
            request.log_index,
            request.log_term,
            request.log_commit,
        );

        for log in logs {
            if self.validate_log_append(request, log)? {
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

        if self.local().log_commit < request.log_index
            && self
                .nodes
                .iter()
                .filter(|node| node.log_index >= request.log_index)
                .count() as u64
                >= quorum
        {
            self.commit_storage(request.log_index).await?;
            // The responding node gets a tailored follow-up from the caller.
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
                    && node.timer.elapsed() > self.heartbeat_timeout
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
        node.timer = Instant::now();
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
        self.become_follower(request);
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

    fn resync_request(&mut self, request: &Request<T>) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_term(request)?;
        self.become_follower(request);

        if self.local().log_index != request.log_index || self.local().log_term != request.log_term
        {
            self.needs_resync = true;
        }

        Self::ok(request)
    }

    fn resync_dbs_request(&mut self, request: &Request<T>) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_term(request)?;
        self.become_follower(request);
        Self::ok(request)
    }

    fn commit_error(&mut self, request: &Request<T>, error: String) -> Response {
        Response::new(request.index, ResponseType::CommitError(error))
    }

    fn become_follower(&mut self, request: &Request<T>) {
        self.term = request.term;
        self.state = ClusterState::Follower(request.index);
    }

    fn vote_received(&mut self, request: &Request<T>) -> Option<Vec<Request<T>>> {
        self.node_mut(request.target).voted = true;

        let votes = self.nodes.iter().filter(|node| node.voted).count() as u64;
        let quorum = self.size / 2;

        if votes > quorum {
            self.state = ClusterState::Leader;
            self.term = request.term;
            self.nodes.iter_mut().for_each(|node| node.in_flight = None);
            return Some(self.heartbeat_no_timer(None));
        }

        None
    }

    fn vote_request(&mut self, request: &Request<T>) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_vote_state(request)?;
        self.validate_term_for_vote(request)?;
        self.validate_log_for_vote(request)?;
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

    fn validate_log_append(&self, request: &Request<T>, log: &Log<T>) -> Result<bool, Response> {
        if self.local().log_term == log.term {
            if self.local().log_index >= log.index {
                return Ok(false);
            } else if self.local().log_commit < log.index && self.local().log_index + 1 == log.index
            {
                return Ok(true);
            }
        } else if self.local().log_term < log.term
            && self.local().log_commit < log.index
            && self.local().log_index + 1 >= log.index
        {
            return Ok(true);
        }

        Err(Response::new(
            request.index,
            ResponseType::LogMismatch(LogMismatch {
                index: MismatchedValues {
                    local: Some(self.local().log_index),
                    requested: Some(log.index),
                },
                term: MismatchedValues {
                    local: Some(self.local().log_term),
                    requested: Some(log.term),
                },
                commit: MismatchedValues {
                    local: Some(self.local().log_commit),
                    requested: Some(log.index),
                },
            }),
        ))
    }

    fn validate_log_for_vote(&self, request: &Request<T>) -> Result<(), Response> {
        if self.local().log_index > request.log_index
            || self.local().log_term > request.log_term
            || self.local().log_commit > request.log_commit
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
            .is_some_and(|sent| sent.elapsed() < self.in_flight_timeout)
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

#[cfg(test)]
mod test {
    use super::*;
    use anyhow::anyhow;
    use std::sync::Arc;
    use std::sync::OnceLock;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering;
    use tokio::sync::RwLock;
    use tokio::sync::mpsc::Sender;

    const TIMEOUT: Duration = Duration::from_secs(3);

    #[derive(Debug, Default, Clone, PartialEq)]
    struct TestStorage {
        logs: Vec<Log<u64>>,
        commit: u64,
        prune_index: u64,
        failed: Vec<u64>,
        resolve_result: Vec<(String, String)>,
        cleared_up_to: u64,
        executed: Option<u64>,
    }

    struct TestNodeImpl {
        cluster: Cluster<u64, (), TestStorage>,
    }

    type TestNode = Arc<RwLock<TestNodeImpl>>;

    struct TestCluster {
        nodes: Arc<RwLock<Vec<TestNode>>>,
        shutdown: Arc<AtomicBool>,
        blocked: Arc<AtomicU64>,
        requests_channel: Option<Sender<Request<u64>>>,
    }

    impl Storage<u64, ()> for TestStorage {
        async fn append(&mut self, log: Log<u64>, _notifier: Option<()>) -> ServerResult<()> {
            self.logs.truncate((log.index - 1) as usize);
            self.logs.push(log);
            Ok(())
        }

        async fn commit(&mut self, index: u64) -> ServerResult<()> {
            self.commit = index;
            Ok(())
        }

        async fn prune(&mut self, up_to_index: u64) -> ServerResult<()> {
            self.logs.retain(|log| log.index > up_to_index);
            self.prune_index = up_to_index;
            Ok(())
        }

        fn log_index(&self) -> u64 {
            self.logs.last().map(|log| log.index).unwrap_or(0)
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

        async fn resolve_resync_targets(&self, _indices: &[u64]) -> Vec<(String, String)> {
            self.resolve_result.clone()
        }

        async fn clear_failed_up_to(&mut self, up_to: u64) {
            self.cleared_up_to = up_to;
            self.failed.retain(|&idx| idx > up_to);
        }
    }

    impl TestCluster {
        fn new(size: u64) -> Self {
            Self::with_max_log_entries(size, 1000)
        }

        fn with_max_log_entries(size: u64, max_log_entries: u64) -> Self {
            static LOGGER_INIT: OnceLock<()> = OnceLock::new();
            LOGGER_INIT.get_or_init(|| crate::logger::init(agdb_api::LogLevelFilter::Info));

            let nodes = (0..size)
                .map(|index| {
                    let storage = TestStorage::default();
                    let settings = ClusterSettings {
                        index,
                        size,
                        hash: 123,
                        election_factor_ms: 100,
                        heartbeat_timeout: Duration::from_millis(100),
                        term_timeout: Duration::from_millis(300),
                        max_log_entries,
                        in_flight_timeout: Duration::from_secs(120),
                        max_append_size: u64::MAX,
                    };
                    Arc::new(RwLock::new(TestNodeImpl {
                        cluster: Cluster::new(storage, settings),
                    }))
                })
                .collect();

            Self {
                nodes: Arc::new(RwLock::new(nodes)),
                shutdown: Arc::new(AtomicBool::new(false)),
                blocked: Arc::new(AtomicU64::new(99)),
                requests_channel: None,
            }
        }

        async fn start(&mut self) {
            let (requests_channel, mut requests_receiver) =
                tokio::sync::mpsc::channel::<Request<u64>>(100);
            self.requests_channel = Some(requests_channel.clone());
            let (responses_channel, mut responses_receiver) = tokio::sync::mpsc::channel(100);
            let shutdown = self.shutdown.clone();
            let nodes = self.nodes.clone();
            let blocked = self.blocked.clone();
            tokio::spawn(async move {
                while !shutdown.load(Ordering::Relaxed) {
                    if let Some(request) = requests_receiver.recv().await {
                        let blocked_node = blocked.load(Ordering::Relaxed);
                        if request.target != blocked_node && request.index != blocked_node {
                            let target = nodes.read().await[request.target as usize].clone();
                            let response = target.write().await.cluster.request(&request).await;
                            responses_channel.send((request, response)).await?;
                        } else {
                            crate::info!("Blocked: {:?}", request);
                            if request.is_append() || request.is_heartbeat() {
                                let response =
                                    Response::new(request.index, ResponseType::Unreachable);
                                responses_channel.send((request, response)).await?;
                            }
                        }
                    }
                }

                anyhow::Ok(())
            });

            let shutdown = self.shutdown.clone();
            let nodes = self.nodes.clone();
            let req_channel = requests_channel.clone();
            tokio::spawn(async move {
                while !shutdown.load(Ordering::Relaxed) {
                    if let Some((request, response)) = responses_receiver.recv().await {
                        crate::info!("{:?} -> {:?}", request, response);
                        let origin = nodes.read().await[response.target as usize].clone();
                        let new_requests = origin
                            .write()
                            .await
                            .cluster
                            .response(&request, &response)
                            .await
                            .map_err(|e| anyhow!(e.description))?;
                        if let Some(new_requests) = new_requests {
                            for req in new_requests {
                                req_channel.send(req).await?;
                            }
                        }
                    }
                }

                anyhow::Ok(())
            });

            for node in self.nodes.read().await.iter() {
                let node = node.clone();
                let shutdown = self.shutdown.clone();
                let req_channel = requests_channel.clone();
                tokio::spawn(async move {
                    while !shutdown.load(Ordering::Relaxed) {
                        if let Some(requests) = node.write().await.cluster.process() {
                            for request in requests {
                                req_channel.send(request).await?;
                            }
                        }

                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }

                    anyhow::Ok(())
                });
            }
        }

        async fn block(&self, index: u64) {
            self.blocked.store(index, Ordering::Relaxed);
        }

        async fn unblock(&self) {
            self.blocked.store(u64::MAX, Ordering::Relaxed);
        }

        async fn expect_leader(&self, node: u64) {
            let timer = Instant::now();
            while timer.elapsed() < TIMEOUT {
                tokio::time::sleep(Duration::from_millis(10)).await;

                if let ClusterState::Leader = self.nodes.read().await[node as usize]
                    .read()
                    .await
                    .cluster
                    .state
                {
                    return;
                }
            }

            panic!("Leader not found within {TIMEOUT:?}");
        }

        async fn expect_follower(&self, node: u64) {
            let timer = Instant::now();
            while timer.elapsed() < TIMEOUT {
                tokio::time::sleep(Duration::from_millis(10)).await;

                if let ClusterState::Follower(_) = self.nodes.read().await[node as usize]
                    .read()
                    .await
                    .cluster
                    .state
                {
                    return;
                }
            }

            panic!("{node} has not become a followerwithin {TIMEOUT:?}");
        }

        async fn expect_data(&self, node: u64, data: &[u64]) {
            let timer = Instant::now();
            let expected_max_index = data.len() as u64;

            while timer.elapsed() < TIMEOUT {
                tokio::time::sleep(Duration::from_millis(10)).await;
                let nodes = self.nodes.read().await;
                let node_guard = nodes[node as usize].read().await;
                let storage = &node_guard.cluster.storage;

                // Data is present if either:
                // - still in logs (not yet pruned), or
                // - already committed and pruned (commit >= expected max index)
                let log_max = storage.logs.last().map(|l| l.index).unwrap_or(0);
                let effective_max = log_max.max(storage.commit);

                if effective_max >= expected_max_index {
                    return;
                }
            }

            let nodes = self.nodes.read().await;
            let node_guard = nodes[node as usize].read().await;
            let storage = &node_guard.cluster.storage;
            let log_max = storage.logs.last().map(|l| l.index).unwrap_or(0);
            panic!(
                "node {node}: expected max index >= {expected_max_index}, got log_max={log_max}, commit={}",
                storage.commit
            );
        }

        async fn expect_storage_synced(&self, left_node: u64, right_node: u64) {
            let timer = Instant::now();
            let mut left_commit = 0u64;
            let mut right_commit = 0u64;

            while timer.elapsed() < TIMEOUT {
                tokio::time::sleep(Duration::from_millis(10)).await;
                let nodes = self.nodes.read().await;
                left_commit = nodes[left_node as usize]
                    .read()
                    .await
                    .cluster
                    .storage
                    .commit;
                right_commit = nodes[right_node as usize]
                    .read()
                    .await
                    .cluster
                    .storage
                    .commit;
                drop(nodes);

                if left_commit == right_commit && left_commit > 0 {
                    return;
                }
            }

            panic!(
                "{left_node} is not in sync with {right_node} in {TIMEOUT:?}: left_commit={left_commit}, right_commit={right_commit}"
            );
        }

        async fn append(&self, node: u64, log: u64) -> anyhow::Result<()> {
            let requests = self.nodes.read().await[node as usize]
                .write()
                .await
                .cluster
                .append(log, None)
                .await
                .map_err(|e| anyhow!(e.description))?;

            for request in requests {
                if let Some(channel) = &self.requests_channel {
                    channel.send(request).await?;
                }
            }

            Ok(())
        }

        async fn expect_needs_resync(&self, node: u64) {
            let timer = Instant::now();
            while timer.elapsed() < TIMEOUT {
                tokio::time::sleep(Duration::from_millis(10)).await;
                if self.nodes.read().await[node as usize]
                    .read()
                    .await
                    .cluster
                    .needs_resync()
                {
                    return;
                }
            }
            panic!("node {node} did not set needs_resync within {TIMEOUT:?}");
        }
    }

    impl Drop for TestCluster {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Relaxed);
        }
    }

    #[tokio::test]
    async fn cluster_of_one() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(1);
        cluster.start().await;
        cluster.expect_leader(0).await;
        Ok(())
    }

    #[tokio::test]
    async fn cluster_of_one_store_values() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(1);
        cluster.start().await;
        cluster.expect_leader(0).await;
        cluster.append(0, 1).await?;
        cluster.expect_data(0, &[1]).await;
        Ok(())
    }

    #[tokio::test]
    async fn rebalance() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(3);
        cluster.start().await;
        cluster.expect_leader(0).await;
        cluster.block(0).await;
        cluster.expect_leader(1).await;
        cluster.unblock().await;
        cluster.expect_follower(0).await;
        Ok(())
    }

    #[tokio::test]
    async fn isolated_leader_steps_down_on_reconnect() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(3);
        cluster.start().await;
        cluster.expect_leader(0).await;

        cluster.block(0).await;
        cluster.expect_leader(1).await;

        cluster.unblock().await;
        cluster.expect_follower(0).await;

        let term_0 = cluster.nodes.read().await[0].read().await.cluster.term;
        let term_1 = cluster.nodes.read().await[1].read().await.cluster.term;
        let term_2 = cluster.nodes.read().await[2].read().await.cluster.term;
        assert_eq!(term_0, term_1, "node 0 term should match leader term");
        assert_eq!(term_1, term_2, "all nodes should agree on term");

        Ok(())
    }

    #[tokio::test]
    async fn isolated_follower_does_not_disrupt_cluster() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(3);
        cluster.start().await;
        cluster.expect_leader(0).await;
        let leader_term = cluster.nodes.read().await[0].read().await.cluster.term;

        cluster.block(2).await;

        tokio::time::sleep(Duration::from_millis(400)).await;

        cluster.expect_leader(0).await;

        cluster.unblock().await;
        cluster.expect_follower(2).await;

        let follower_term = cluster.nodes.read().await[2].read().await.cluster.term;

        assert_eq!(
            leader_term, follower_term,
            "Isolated follower should rejoin at the same term, got leader={leader_term} follower={follower_term}"
        );

        Ok(())
    }

    #[tokio::test]
    async fn replication() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(3);
        cluster.start().await;
        cluster.expect_leader(0).await;
        cluster.append(0, 1).await?;
        cluster.expect_data(0, &[1]).await;
        cluster.expect_storage_synced(0, 1).await;
        cluster.expect_storage_synced(0, 2).await;
        Ok(())
    }

    #[tokio::test]
    async fn reconciliation() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(3);
        cluster.start().await;
        cluster.expect_leader(0).await;
        cluster.block(1).await;
        cluster.append(0, 1).await?;
        cluster.expect_data(0, &[1]).await;
        cluster.expect_storage_synced(0, 2).await;
        cluster.unblock().await;
        cluster.expect_storage_synced(0, 1).await;
        Ok(())
    }

    #[tokio::test]
    async fn reconciliation_multiple_values() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(3);
        cluster.start().await;
        cluster.expect_leader(0).await;
        cluster.append(0, 1).await?;
        cluster.expect_data(0, &[1]).await;
        cluster.expect_storage_synced(0, 1).await;
        cluster.expect_storage_synced(0, 2).await;
        cluster.block(2).await;
        cluster.append(0, 1).await?;
        cluster.append(0, 2).await?;
        cluster.expect_data(0, &[1, 1, 2]).await;
        cluster.expect_storage_synced(0, 1).await;
        cluster.unblock().await;
        cluster.expect_storage_synced(0, 2).await;
        Ok(())
    }

    #[tokio::test]
    async fn drop_uncommited_value() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(3);
        cluster.start().await;
        cluster.expect_leader(0).await;
        cluster.block(0).await;
        cluster.append(0, 1).await?;
        cluster.expect_data(0, &[1]).await;
        cluster.expect_leader(1).await;
        cluster.append(1, 2).await?;
        cluster.expect_data(1, &[2]).await;
        cluster.expect_storage_synced(1, 2).await;
        cluster.unblock().await;
        cluster.expect_storage_synced(0, 1).await;
        Ok(())
    }

    #[tokio::test]
    async fn cluster_of_5() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(5);
        cluster.start().await;
        cluster.expect_leader(0).await;
        cluster.append(0, 1).await?;
        cluster.expect_data(0, &[1]).await;
        cluster.expect_storage_synced(0, 1).await;
        cluster.expect_storage_synced(0, 2).await;
        cluster.expect_storage_synced(0, 3).await;
        cluster.expect_storage_synced(0, 4).await;
        cluster.block(0).await;
        cluster.expect_leader(1).await;
        cluster.append(1, 2).await?;
        cluster.expect_data(1, &[1, 2]).await;
        cluster.expect_storage_synced(1, 2).await;
        cluster.expect_storage_synced(1, 3).await;
        cluster.expect_storage_synced(1, 4).await;
        cluster.unblock().await;
        cluster.expect_data(0, &[1, 2]).await;
        cluster.expect_storage_synced(0, 1).await;
        Ok(())
    }

    #[tokio::test]
    async fn out_of_order_logs() -> anyhow::Result<()> {
        let mut cluster = TestCluster::new(3);
        cluster.start().await;
        cluster.expect_leader(0).await;

        let requests1 = cluster.nodes.read().await[0]
            .write()
            .await
            .cluster
            .append(1, None)
            .await
            .map_err(|e| anyhow!(e.description))?;

        let mut requests = cluster.nodes.read().await[0]
            .write()
            .await
            .cluster
            .append(2, None)
            .await
            .map_err(|e| anyhow!(e.description))?;

        requests.extend(requests1);

        for request in requests {
            if let Some(channel) = &cluster.requests_channel {
                channel.send(request).await?;
            }
        }

        cluster.expect_data(0, &[1, 2]).await;
        cluster.expect_storage_synced(0, 1).await;
        cluster.expect_storage_synced(0, 2).await;

        Ok(())
    }

    #[tokio::test]
    async fn prune_index_in_heartbeat() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=5)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 5,
            prune_index: 0,
            ..Default::default()
        };
        let settings = ClusterSettings {
            index: 0,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(0),
            term_timeout: Duration::from_secs(3),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut cluster: Cluster<u64, (), TestStorage> = Cluster::new(storage, settings);
        // Force leader state
        cluster.state = ClusterState::Leader;
        cluster.term = 1;

        let requests = cluster.heartbeat();

        // prune_index should be 0 since TestStorage.prune_index() returns 0
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].prune_index, 0);

        Ok(())
    }

    #[tokio::test]
    async fn follower_prunes_on_heartbeat() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            prune_index: 0,
            ..Default::default()
        };
        let settings = ClusterSettings {
            index: 1,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut cluster: Cluster<u64, (), TestStorage> = Cluster::new(storage, settings);
        cluster.state = ClusterState::Follower(0);
        cluster.term = 1;

        // Simulate heartbeat from leader with prune_index=5
        let request = Request {
            hash: 123,
            index: 0,
            target: 1,
            term: 1,
            log_index: 10,
            log_term: 1,
            log_commit: 10,
            prune_index: 5,
            exec_reconciled: 0,
            data: RequestType::Heartbeat,
        };

        let response = cluster.request(&request).await;
        assert_eq!(response.result, ResponseType::OkReport(vec![]));

        // Entries 1-5 should be pruned
        assert_eq!(cluster.storage.logs.len(), 5);
        assert_eq!(cluster.storage.logs[0].index, 6);

        Ok(())
    }

    #[tokio::test]
    async fn reconcile_returns_none_when_gap_detected() -> ServerResult<()> {
        // Simulate a leader that has pruned entries 1-5
        let storage = TestStorage {
            logs: (6..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            prune_index: 0,
            ..Default::default()
        };
        let settings = ClusterSettings {
            index: 0,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut cluster: Cluster<u64, (), TestStorage> = Cluster::new(storage, settings);
        cluster.state = ClusterState::Leader;
        cluster.term = 1;

        // Follower needs entries from index 3 (its commit is 3)
        let mismatch = LogMismatch {
            index: MismatchedValues {
                local: Some(3),
                requested: Some(10),
            },
            term: MismatchedValues {
                local: Some(1),
                requested: Some(1),
            },
            commit: MismatchedValues {
                local: Some(3),
                requested: Some(10),
            },
        };

        let request = Request {
            hash: 123,
            index: 0,
            target: 1,
            term: 1,
            log_index: 10,
            log_term: 1,
            log_commit: 10,
            prune_index: 5,
            exec_reconciled: 0,
            data: RequestType::Heartbeat,
        };

        let result = cluster.reconcile(&request, &mismatch).await?;
        // Should return None because entries 4-5 are not available (gap)
        assert!(result.is_none());
        // The leader must signal the follower to resync
        assert!(cluster.node(1).force_resync);

        Ok(())
    }

    #[tokio::test]
    async fn reconcile_gap_sets_force_resync() -> anyhow::Result<()> {
        // After a leader restart, reinit() resets prune_index to
        // commit - max_log_entries (stale) while actual logs reflect
        // heavier pruning from a previous session. The follower's
        // prune safety-net doesn't fire, so reconcile() must detect
        // the gap and set force_resync.
        let mut cluster = TestCluster::with_max_log_entries(3, 3);
        cluster.start().await;
        cluster.expect_leader(0).await;

        for i in 1..=7u64 {
            cluster.append(0, i).await?;
        }
        cluster.expect_storage_synced(0, 1).await;
        cluster.expect_storage_synced(0, 2).await;

        cluster.block(1).await;
        for i in 8..=10u64 {
            cluster.append(0, i).await?;
        }
        cluster
            .expect_data(0, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10])
            .await;
        cluster.expect_storage_synced(0, 2).await;

        // Simulate reinit: stale prune_index + logs from previous pruning.
        // prune_index=7 <= follower commit=7 (safety-net won't fire),
        // but earliest log=9 > 7+1 (gap exists).
        {
            let nodes = cluster.nodes.read().await;
            let mut leader = nodes[0].write().await;
            let commit = leader.cluster.storage.commit;
            leader.cluster.storage.prune_index = commit.saturating_sub(3);
            leader.cluster.storage.logs.retain(|l| l.index > 8);
        }

        cluster.unblock().await;
        cluster.expect_needs_resync(1).await;

        Ok(())
    }

    #[tokio::test]
    async fn needs_resync_set_when_too_far_behind() -> anyhow::Result<()> {
        // Leader-driven resync: follower is behind, leader's entries are pruned,
        // leader detects the gap via reconcile and tells the follower to resync.
        //
        // Leader: log_index=20, log_commit=20, entries 11-20 (1-10 pruned)
        // Follower: log_index=5, log_commit=5

        let leader_storage = TestStorage {
            logs: (11..=20)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 20,
            prune_index: 10,
            ..Default::default()
        };
        let leader_settings = ClusterSettings {
            index: 0,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut leader: Cluster<u64, (), TestStorage> =
            Cluster::new(leader_storage, leader_settings);
        leader.state = ClusterState::Leader;
        leader.term = 1;

        let follower_storage = TestStorage {
            logs: (1..=5)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 5,
            prune_index: 0,
            ..Default::default()
        };
        let follower_settings = ClusterSettings {
            index: 1,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut follower: Cluster<u64, (), TestStorage> =
            Cluster::new(follower_storage, follower_settings);
        follower.state = ClusterState::Follower(0);
        follower.term = 1;

        assert!(!follower.needs_resync());

        // Step 1: Leader sends heartbeat to follower
        let heartbeat = Request {
            hash: 123,
            index: 0,
            target: 1,
            term: 1,
            log_index: 20,
            log_term: 1,
            log_commit: 20,
            prune_index: 10,
            exec_reconciled: 0,
            data: RequestType::Heartbeat,
        };

        let response = follower.request(&heartbeat).await;
        // Follower's log_index=5 != leader's 20 → LogMismatch
        assert!(matches!(response.result, ResponseType::LogMismatch(_)));

        // Step 2: Leader processes the LogMismatch via reconcile
        let requests = leader
            .response(&heartbeat, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;
        // Reconcile detects gap (follower needs index 5, earliest is 11)
        // → sets force_resync, returns no requests (can't send entries)
        assert!(requests.is_none());
        assert!(leader.node(1).force_resync);

        // Step 3: Leader sends a Resync request (separate from heartbeat)
        let resync_request = Request {
            hash: 123,
            index: 0,
            target: 1,
            term: 1,
            log_index: 20,
            log_term: 1,
            log_commit: 20,
            prune_index: 0,
            exec_reconciled: 0,
            data: RequestType::Resync,
        };

        let response = follower.request(&resync_request).await;
        // Resync returns plain Ok, not OkReport
        assert_eq!(response.result, ResponseType::Ok);
        // NOW the follower sets needs_resync — because the leader told it to
        assert!(follower.needs_resync());

        Ok(())
    }

    #[tokio::test]
    async fn force_resync_flag_triggers_resync() -> anyhow::Result<()> {
        // Follower at log_index=10, log_commit=10
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            prune_index: 0,
            ..Default::default()
        };
        let settings = ClusterSettings {
            index: 1,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut cluster: Cluster<u64, (), TestStorage> = Cluster::new(storage, settings);
        cluster.state = ClusterState::Follower(0);
        cluster.term = 1;

        assert!(!cluster.needs_resync());

        // Resync request — follower's log_index (10) differs from leader's (20),
        // so the Resync triggers needs_resync.
        let request = Request {
            hash: 123,
            index: 0,
            target: 1,
            term: 1,
            log_index: 20,
            log_term: 1,
            log_commit: 20,
            prune_index: 0,
            exec_reconciled: 0,
            data: RequestType::Resync,
        };

        let response = cluster.request(&request).await;
        // Resync returns plain Ok, not OkReport
        assert_eq!(response.result, ResponseType::Ok);
        assert!(cluster.needs_resync());

        Ok(())
    }

    #[tokio::test]
    async fn force_resync_skipped_when_already_caught_up() -> anyhow::Result<()> {
        // Follower already at log_index=10, log_commit=10
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            prune_index: 0,
            ..Default::default()
        };
        let settings = ClusterSettings {
            index: 1,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut cluster: Cluster<u64, (), TestStorage> = Cluster::new(storage, settings);
        cluster.state = ClusterState::Follower(0);
        cluster.term = 1;

        assert!(!cluster.needs_resync());

        // Resync request, but follower's log state matches the leader's
        // (same log_index and log_term) — the follower caught up through
        // normal reconciliation before the Resync arrived.
        // Resync should NOT trigger.
        let request = Request {
            hash: 123,
            index: 0,
            target: 1,
            term: 1,
            log_index: 10,
            log_term: 1,
            log_commit: 10,
            prune_index: 0,
            exec_reconciled: 0,
            data: RequestType::Resync,
        };

        let response = cluster.request(&request).await;
        // Resync returns plain Ok, not OkReport
        assert_eq!(response.result, ResponseType::Ok);
        assert!(!cluster.needs_resync());

        Ok(())
    }

    #[tokio::test]
    async fn follower_does_not_lie_about_commit_when_prune_index_ahead() -> anyhow::Result<()> {
        // Reproduces the production incident: a follower that is a few entries
        // behind receives a heartbeat whose prune_index > its log_commit.
        // The old code returned Ok without committing, which caused the leader
        // to inflate the follower's tracked log_commit → premature pruning →
        // unrecoverable gap.  After the fix the follower returns LogMismatch
        // (its log_index doesn't match), letting reconcile catch up normally.

        let mut cluster = TestCluster::with_max_log_entries(3, 5);
        cluster.start().await;
        cluster.expect_leader(0).await;

        // All nodes in sync at commit=7
        for i in 1..=7u64 {
            cluster.append(0, i).await?;
        }
        cluster.expect_storage_synced(0, 1).await;
        cluster.expect_storage_synced(0, 2).await;

        // Block node 1, append more entries so the leader + node 2 advance
        cluster.block(1).await;
        for i in 8..=10u64 {
            cluster.append(0, i).await?;
        }
        cluster.expect_storage_synced(0, 2).await;

        // At this point:
        //   leader: commit=10, prune_index >= 7 (min_commit of synced nodes)
        //   node 1: commit=7 (blocked, missed entries 8-10)
        //   node 2: commit=10

        // Unblock and let the cluster reconcile naturally.
        // If the old bug existed, node 1 would return Ok to a heartbeat
        // with prune_index > 7, the leader would inflate node 1's tracked
        // commit to 10, prune up to 9, and node 1 (needing index 8, earliest 10)
        // would be forced into a full resync.
        // With the fix, node 1 returns LogMismatch, the leader sends the
        // missing entries via reconcile, and node 1 catches up normally.
        cluster.unblock().await;
        cluster.expect_storage_synced(0, 1).await;

        // Verify node 1 caught up via normal log replication, NOT resync
        let needs_resync = cluster.nodes.read().await[1]
            .read()
            .await
            .cluster
            .needs_resync();
        assert!(
            !needs_resync,
            "node 1 should catch up via log replication, not require a full resync"
        );

        Ok(())
    }

    #[tokio::test]
    async fn resyncing_commit_errors_do_not_retrigger_force_resync() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=20)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 20,
            prune_index: 0,
            ..Default::default()
        };
        let settings = ClusterSettings {
            index: 0,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut leader: Cluster<u64, (), TestStorage> = Cluster::new(storage, settings);
        leader.state = ClusterState::Leader;
        leader.term = 1;

        let append_request = Request {
            hash: 123,
            index: 0,
            target: 1,
            term: 1,
            log_index: 20,
            log_term: 1,
            log_commit: 20,
            prune_index: 0,
            exec_reconciled: 0,
            data: RequestType::Append(vec![Log {
                db_id: None,
                index: 21,
                term: 1,
                data: 21,
            }]),
        };

        let resyncing_response = Response::new(0, ResponseType::Resyncing);

        for _ in 0..APPEND_FAILURE_THRESHOLD + 1 {
            leader
                .response(&append_request, &resyncing_response)
                .await
                .map_err(|e| anyhow!(e.description))?;
        }

        assert!(
            !leader.node(1).force_resync,
            "force_resync must not be set from 'resyncing' commit errors"
        );
        assert_eq!(leader.node(1).append_failures, 0);

        let real_failure = Response::new(0, ResponseType::CommitError("commit failed".into()));

        for i in 1..APPEND_FAILURE_THRESHOLD {
            leader
                .response(&append_request, &real_failure)
                .await
                .map_err(|e| anyhow!(e.description))?;
            assert_eq!(leader.node(1).append_failures, i);
            assert!(!leader.node(1).force_resync);
        }

        leader
            .response(&append_request, &real_failure)
            .await
            .map_err(|e| anyhow!(e.description))?;
        assert!(
            leader.node(1).force_resync,
            "force_resync must be set from real failures"
        );

        // Reset force_resync and verify that stale append_failures are
        // cleared by a "resyncing" response so they don't carry over.
        leader.node_mut(1).force_resync = false;
        leader.node_mut(1).append_failures = 0;

        // Accumulate some real failures (but below threshold)
        for _ in 0..APPEND_FAILURE_THRESHOLD - 1 {
            leader
                .response(&append_request, &real_failure)
                .await
                .map_err(|e| anyhow!(e.description))?;
        }
        assert_eq!(leader.node(1).append_failures, APPEND_FAILURE_THRESHOLD - 1);

        // Resyncing response must reset the stale count
        leader
            .response(&append_request, &resyncing_response)
            .await
            .map_err(|e| anyhow!(e.description))?;
        assert_eq!(
            leader.node(1).append_failures,
            0,
            "resyncing must reset stale append_failures"
        );
        assert!(
            !leader.node(1).force_resync,
            "resyncing must not trigger force_resync"
        );

        Ok(())
    }

    #[tokio::test]
    async fn resync_loop_does_not_occur_after_snapshot_install() -> anyhow::Result<()> {
        let mut cluster = TestCluster::with_max_log_entries(3, 3);
        cluster.start().await;
        cluster.expect_leader(0).await;

        for i in 1..=6u64 {
            cluster.append(0, i).await?;
        }
        cluster.expect_storage_synced(0, 1).await;
        cluster.expect_storage_synced(0, 2).await;

        cluster.block(1).await;

        for i in 7..=12u64 {
            cluster.append(0, i).await?;
        }
        cluster.expect_storage_synced(0, 2).await;

        cluster.unblock().await;
        cluster.expect_needs_resync(1).await;

        {
            let nodes = cluster.nodes.read().await;
            let mut follower = nodes[1].write().await;
            let leader_commit = nodes[0].read().await.cluster.storage.commit;
            let leader_index = nodes[0].read().await.cluster.storage.log_index();
            let leader_term = nodes[0].read().await.cluster.storage.log_term();

            follower.cluster.storage.commit = leader_commit;
            follower.cluster.storage.logs = (leader_commit..=leader_index)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: leader_term,
                    data: i,
                })
                .collect();
            follower.cluster.refresh_local_from_storage();
            follower.cluster.clear_needs_resync();
        }

        // Wait for at least 2 heartbeat intervals (heartbeat_timeout = 100ms)
        // to ensure the follower survives multiple heartbeat/append cycles
        // without re-entering needs_resync.
        tokio::time::sleep(Duration::from_millis(250)).await;

        let still_needs_resync = cluster.nodes.read().await[1]
            .read()
            .await
            .cluster
            .needs_resync();

        assert!(
            !still_needs_resync,
            "follower must not re-enter needs_resync after simulated snapshot install"
        );

        Ok(())
    }

    // ── Divergence detection tests ──────────────────────────────────────

    fn leader_settings() -> ClusterSettings {
        ClusterSettings {
            index: 0,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(0),
            term_timeout: Duration::from_secs(3),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        }
    }

    fn heartbeat_request(exec_reconciled: u64) -> Request<u64> {
        Request {
            hash: 123,
            index: 0,
            target: 1,
            term: 1,
            log_index: 10,
            log_term: 1,
            log_commit: 10,
            prune_index: 0,
            exec_reconciled,
            data: RequestType::Heartbeat,
        }
    }

    fn ok_response_with_failed(failed: Vec<u64>) -> Response {
        Response {
            executed_index: u64::MAX,
            ..Response::new(0, ResponseType::OkReport(failed))
        }
    }

    fn test_leader(storage: TestStorage) -> Cluster<u64, (), TestStorage> {
        let mut cluster = Cluster::new(storage, leader_settings());
        cluster.state = ClusterState::Leader;
        cluster.term = 1;
        cluster
    }

    #[tokio::test]
    async fn leader_detects_follower_failed_and_resyncs() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            resolve_result: vec![("alice".into(), "mydb".into())],
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        // Set follower's tracked commit so divergence check window covers idx 5
        leader.node_mut(1).log_commit = 10;

        let request = heartbeat_request(0);
        // Follower reports failed=[5], leader has no failures → follower-failed
        let response = ok_response_with_failed(vec![5]);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert_eq!(
            leader.node(1).pending_resync_dbs,
            vec![("alice".into(), "mydb".into())]
        );
        assert!(
            !leader.node(1).force_resync,
            "follower-failed should not trigger force_resync"
        );
        Ok(())
    }

    #[tokio::test]
    async fn follower_failed_at_or_below_watermark_does_not_resync() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            resolve_result: vec![("should_not_appear".into(), "x".into())],
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).log_commit = 10;
        // Watermark already reconciled through 7.
        leader.node_mut(1).exec_reconciled = 7;

        let request = heartbeat_request(7);
        // Only stale follower failures at/below watermark.
        let response = ok_response_with_failed(vec![5, 7]);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert!(
            leader.node(1).pending_resync_dbs.is_empty(),
            "follower-failed at idx <= exec_reconciled must not queue per-DB resync"
        );
        assert!(!leader.node(1).force_resync);
        Ok(())
    }

    #[tokio::test]
    async fn ok_response_no_divergence() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            resolve_result: vec![("should_not_appear".into(), "x".into())],
            ..Default::default()
        };
        let mut leader = test_leader(storage);

        let request = heartbeat_request(0);
        let response = ok_response_with_failed(vec![]);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert!(
            leader.node(1).pending_resync_dbs.is_empty(),
            "OkReport with empty failures must not trigger resync"
        );
        assert!(!leader.node(1).force_resync);
        Ok(())
    }

    #[tokio::test]
    async fn plain_ok_response_backward_compat() -> anyhow::Result<()> {
        // A follower running an older binary might send plain Ok
        // instead of OkReport. The leader must still advance commits.
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            ..Default::default()
        };
        let mut leader = test_leader(storage);

        let request = heartbeat_request(0);
        let response = Response::new(0, ResponseType::Ok);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        // Must reset append failures (same as OkReport path)
        assert_eq!(leader.node(1).append_failures, 0);
        // Must not trigger any resync
        assert!(leader.node(1).pending_resync_dbs.is_empty());
        assert!(!leader.node(1).force_resync);
        Ok(())
    }

    #[tokio::test]
    async fn pending_resync_dbs_dedup() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            resolve_result: vec![("alice".into(), "db1".into())],
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).log_commit = 10;

        let request = heartbeat_request(0);
        let response = ok_response_with_failed(vec![2]);

        // Process twice — same resolve result
        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;
        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert_eq!(
            leader.node(1).pending_resync_dbs.len(),
            1,
            "duplicates must not accumulate"
        );
        Ok(())
    }

    #[tokio::test]
    async fn ok_with_failures_resets_append_failures() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).append_failures = 2;
        leader.node_mut(1).log_commit = 10;

        let request = heartbeat_request(0);
        let response = ok_response_with_failed(vec![3]);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert_eq!(
            leader.node(1).append_failures,
            0,
            "Ok response must reset append_failures"
        );
        Ok(())
    }

    #[tokio::test]
    async fn leader_failed_triggers_force_resync() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            failed: vec![5],
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        // Follower committed past index 5
        leader.node_mut(1).log_commit = 10;

        // Leader has failed=[5], follower reports [] → leader-failed
        let request = heartbeat_request(0);
        let response = ok_response_with_failed(vec![]);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert!(
            leader.node(1).force_resync,
            "leader-failed must trigger force_resync"
        );
        assert!(
            leader.node(1).pending_resync_dbs.is_empty(),
            "leader-failed should NOT queue per-DB resync"
        );
        Ok(())
    }

    #[tokio::test]
    async fn mixed_divergence_both_directions() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            failed: vec![5],
            resolve_result: vec![("alice".into(), "mydb".into())],
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).log_commit = 10;

        // Leader failed on 5, follower failed on 3
        let request = heartbeat_request(0);
        let response = ok_response_with_failed(vec![3]);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert!(
            leader.node(1).force_resync,
            "leader-failed must trigger force_resync"
        );
        assert_eq!(
            leader.node(1).pending_resync_dbs,
            vec![("alice".into(), "mydb".into())],
            "follower-failed must queue per-DB resync"
        );
        Ok(())
    }

    #[tokio::test]
    async fn heartbeat_carries_exec_reconciled() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=5)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 5,
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).exec_reconciled = 7;
        leader.node_mut(2).exec_reconciled = 12;

        let requests = leader.heartbeat();
        assert!(!requests.is_empty());
        let req_for_1 = requests
            .iter()
            .find(|r| r.target == 1)
            .expect("request for node 1");
        assert_eq!(req_for_1.exec_reconciled, 7);
        let req_for_2 = requests
            .iter()
            .find(|r| r.target == 2)
            .expect("request for node 2");
        assert_eq!(req_for_2.exec_reconciled, 12);
        Ok(())
    }

    #[tokio::test]
    async fn heartbeat_drains_pending_resync_dbs() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=5)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 5,
            ..Default::default()
        };
        let mut leader = test_leader(storage);

        // Manually queue resync_dbs for node 1
        leader.node_mut(1).pending_resync_dbs = vec![("alice".into(), "db1".into())];

        let requests = leader.heartbeat();
        // Should generate a Heartbeat + a ResyncDbs for node 1
        let resync_req = requests
            .iter()
            .find(|r| r.target == 1 && matches!(r.data, RequestType::ResyncDbs(_)))
            .expect("ResyncDbs request for node 1");
        assert_eq!(
            resync_req.resync_dbs(),
            Some(&vec![("alice".into(), "db1".into())])
        );

        // Pending should be drained
        assert!(leader.node(1).pending_resync_dbs.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn heartbeat_no_timer_drains_pending_resync_dbs() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=5)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 5,
            ..Default::default()
        };
        let mut leader = test_leader(storage);

        leader.node_mut(2).pending_resync_dbs = vec![("bob".into(), "db2".into())];

        let requests = leader.heartbeat_no_timer(None);
        let resync_req = requests
            .iter()
            .find(|r| r.target == 2 && matches!(r.data, RequestType::ResyncDbs(_)))
            .expect("ResyncDbs request for node 2");
        assert_eq!(
            resync_req.resync_dbs(),
            Some(&vec![("bob".into(), "db2".into())])
        );

        assert!(leader.node(2).pending_resync_dbs.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn heartbeat_no_timer_propagates_force_resync() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=5)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 5,
            ..Default::default()
        };
        let mut leader = test_leader(storage);

        leader.node_mut(2).force_resync = true;

        let requests = leader.heartbeat_no_timer(None);
        let resync_req = requests
            .iter()
            .find(|r| r.target == 2 && matches!(r.data, RequestType::Resync));
        assert!(
            resync_req.is_some(),
            "heartbeat_no_timer must generate a Resync request"
        );
        assert!(
            !leader.node(2).force_resync,
            "force_resync must be cleared after draining"
        );
        Ok(())
    }

    #[tokio::test]
    async fn follower_attaches_failed_to_response() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            failed: vec![7, 9],
            ..Default::default()
        };
        let settings = ClusterSettings {
            index: 1,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut follower: Cluster<u64, (), TestStorage> = Cluster::new(storage, settings);
        follower.state = ClusterState::Follower(0);
        follower.term = 1;

        let request = heartbeat_request(0);
        let response = follower.request(&request).await;

        assert_eq!(response.result, ResponseType::OkReport(vec![7, 9]));
        Ok(())
    }

    #[tokio::test]
    async fn follower_attaches_empty_failed_to_response() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            ..Default::default()
        };
        let settings = ClusterSettings {
            index: 1,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut follower: Cluster<u64, (), TestStorage> = Cluster::new(storage, settings);
        follower.state = ClusterState::Follower(0);
        follower.term = 1;

        let request = heartbeat_request(0);
        let response = follower.request(&request).await;

        assert_eq!(response.result, ResponseType::OkReport(vec![]));
        Ok(())
    }

    #[tokio::test]
    async fn log_mismatch_does_not_queue_resync_dbs() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            resolve_result: vec![("should_not_appear".into(), "x".into())],
            ..Default::default()
        };
        let mut leader = test_leader(storage);

        let request = heartbeat_request(0);
        let response = Response::new(
            0,
            ResponseType::LogMismatch(LogMismatch {
                index: MismatchedValues {
                    local: Some(5),
                    requested: Some(10),
                },
                term: MismatchedValues {
                    local: Some(1),
                    requested: Some(1),
                },
                commit: MismatchedValues {
                    local: Some(5),
                    requested: Some(10),
                },
            }),
        );

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert!(
            leader.node(1).pending_resync_dbs.is_empty(),
            "LogMismatch should not queue per-DB resyncs"
        );
        Ok(())
    }

    #[tokio::test]
    async fn reconcile_carries_exec_reconciled() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).exec_reconciled = 5;

        let request = heartbeat_request(5);
        let mismatch_response = Response::new(
            0,
            ResponseType::LogMismatch(LogMismatch {
                index: MismatchedValues {
                    local: Some(5),
                    requested: Some(10),
                },
                term: MismatchedValues {
                    local: Some(1),
                    requested: Some(1),
                },
                commit: MismatchedValues {
                    local: Some(5),
                    requested: Some(10),
                },
            }),
        );

        let reconcile_requests = leader
            .response(&request, &mismatch_response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        if let Some(requests) = reconcile_requests {
            for req in &requests {
                assert_eq!(
                    req.exec_reconciled, 5,
                    "reconcile must carry the node's exec_reconciled"
                );
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn watermark_advances_when_no_pending_work() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).log_commit = 10;

        let request = heartbeat_request(0);
        let response = ok_response_with_failed(vec![]);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert_eq!(
            leader.node(1).exec_reconciled,
            10,
            "watermark must advance to follower_commit when no pending work"
        );
        Ok(())
    }

    #[tokio::test]
    async fn watermark_held_when_pending_resync() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            resolve_result: vec![("alice".into(), "db1".into())],
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).log_commit = 10;

        // Follower reports a failure → queues pending resync
        let request = heartbeat_request(0);
        let response = ok_response_with_failed(vec![5]);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert!(
            !leader.node(1).pending_resync_dbs.is_empty(),
            "should have pending resync"
        );
        assert_eq!(
            leader.node(1).exec_reconciled,
            0,
            "watermark must NOT advance when pending work exists"
        );
        Ok(())
    }

    fn ten_logs() -> Vec<Log<u64>> {
        (1..=10)
            .map(|i| Log {
                db_id: None,
                index: i,
                term: 1,
                data: i,
            })
            .collect()
    }

    #[tokio::test]
    async fn follower_failed_not_executed_by_leader_waits() -> anyhow::Result<()> {
        // GIVEN
        let storage = TestStorage {
            logs: ten_logs(),
            commit: 10,
            executed: Some(7),
            resolve_result: vec![("alice".into(), "mydb".into())],
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).log_commit = 10;
        let response = ok_response_with_failed(vec![8]);

        // WHEN
        leader
            .response(&heartbeat_request(0), &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        // THEN
        assert!(
            leader.node(1).pending_resync_dbs.is_empty(),
            "the leader may still fail the log itself"
        );
        assert_eq!(leader.node(1).exec_reconciled, 7);
        Ok(())
    }

    #[tokio::test]
    async fn leader_failed_not_executed_by_follower_waits() -> anyhow::Result<()> {
        // GIVEN
        let storage = TestStorage {
            logs: ten_logs(),
            commit: 10,
            failed: vec![8],
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).log_commit = 10;
        let mut response = ok_response_with_failed(vec![]);
        response.executed_index = 7;

        // WHEN
        leader
            .response(&heartbeat_request(0), &response)
            .await
            .map_err(|e| anyhow!(e.description))?;
        let waited = leader.node(1).force_resync;
        let reconciled = leader.node(1).exec_reconciled;
        response.executed_index = 10;
        leader
            .response(&heartbeat_request(reconciled), &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        // THEN
        assert!(!waited, "the follower may still fail the log");
        assert_eq!(reconciled, 7);
        assert!(
            leader.node(1).force_resync,
            "the follower executed the log without failing it"
        );
        Ok(())
    }

    #[tokio::test]
    async fn watermark_prevents_leader_failed_retrigger() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            failed: vec![5],
            ..Default::default()
        };
        let mut leader = test_leader(storage);
        leader.node_mut(1).log_commit = 10;
        // Watermark already past index 5
        leader.node_mut(1).exec_reconciled = 7;

        let request = heartbeat_request(7);
        let response = ok_response_with_failed(vec![]);

        leader
            .response(&request, &response)
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert!(
            !leader.node(1).force_resync,
            "leader-failed at idx <= exec_reconciled must NOT re-trigger force_resync"
        );
        Ok(())
    }

    fn mismatch_response(follower_index: u64, follower_commit: u64) -> Response {
        Response::new(
            0,
            ResponseType::LogMismatch(LogMismatch {
                index: MismatchedValues {
                    local: Some(follower_index),
                    requested: None,
                },
                term: MismatchedValues {
                    local: Some(1),
                    requested: None,
                },
                commit: MismatchedValues {
                    local: Some(follower_commit),
                    requested: None,
                },
            }),
        )
    }

    #[tokio::test]
    async fn lagging_follower_has_single_request_in_flight() -> anyhow::Result<()> {
        let mut leader = test_leader(TestStorage::default());

        let mut first = leader
            .append(1, None)
            .await
            .map_err(|e| anyhow!(e.description))?;
        assert_eq!(first.len(), 2);
        let first_to_1 = first.remove(0);
        assert_eq!(first_to_1.target, 1);

        for i in 2..=10 {
            let requests = leader
                .append(i, None)
                .await
                .map_err(|e| anyhow!(e.description))?;
            assert!(requests.is_empty(), "append {i} sent while in flight");
        }
        assert!(leader.heartbeat().is_empty());
        assert!(leader.heartbeat_no_timer(None).is_empty());

        // Follower 1 had desynced and missed log 1.
        let reconcile = leader
            .response(&first_to_1, &mismatch_response(0, 0))
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("reconcile append");
        assert_eq!(reconcile.len(), 1);
        let RequestType::Append(logs) = &reconcile[0].data else {
            panic!("expected append, got {:?}", reconcile[0].data);
        };
        assert_eq!(logs.len(), 10);

        for i in 11..=20 {
            let requests = leader
                .append(i, None)
                .await
                .map_err(|e| anyhow!(e.description))?;
            assert!(
                requests.iter().all(|r| r.target != 1),
                "append {i} sent to node 1 while reconcile in flight"
            );
        }

        // Catch-up continues from what the follower acknowledged.
        let catch_up = leader
            .response(&reconcile[0], &ok_response_with_failed(vec![]))
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("catch-up append");
        let catch_up: Vec<_> = catch_up.into_iter().filter(|r| r.target == 1).collect();
        assert_eq!(catch_up.len(), 1);
        let RequestType::Append(logs) = &catch_up[0].data else {
            panic!("expected append, got {:?}", catch_up[0].data);
        };
        assert_eq!(
            logs.iter().map(|l| l.index).collect::<Vec<_>>(),
            (11..=20).collect::<Vec<_>>()
        );

        // Acknowledging log 20 commits it; the follower is told via a heartbeat.
        let commit = leader
            .response(&catch_up[0], &ok_response_with_failed(vec![]))
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("commit heartbeat");
        let commit: Vec<_> = commit.into_iter().filter(|r| r.target == 1).collect();
        assert_eq!(commit.len(), 1);
        assert!(commit[0].is_heartbeat());
        assert_eq!(commit[0].log_commit, 20);

        let done = leader
            .response(&commit[0], &ok_response_with_failed(vec![]))
            .await
            .map_err(|e| anyhow!(e.description))?;
        assert!(done.is_none());
        assert!(leader.node(1).in_flight.is_none());
        Ok(())
    }

    const SHORT_IN_FLIGHT_TIMEOUT: Duration = Duration::from_millis(50);

    fn short_in_flight_leader() -> Cluster<u64, (), TestStorage> {
        let mut leader = Cluster::new(
            TestStorage::default(),
            ClusterSettings {
                in_flight_timeout: SHORT_IN_FLIGHT_TIMEOUT,
                ..leader_settings()
            },
        );
        leader.state = ClusterState::Leader;
        leader.term = 1;
        leader
    }

    #[tokio::test]
    async fn lost_response_expires_in_flight() -> anyhow::Result<()> {
        let mut leader = short_in_flight_leader();

        assert_eq!(leader.heartbeat().len(), 2);
        assert!(leader.heartbeat().is_empty());

        // No response ever arrives.
        tokio::time::sleep(SHORT_IN_FLIGHT_TIMEOUT + Duration::from_millis(10)).await;

        assert_eq!(leader.heartbeat().len(), 2);
        assert!(leader.node(1).in_flight.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn late_response_after_expiry_frees_slot() -> anyhow::Result<()> {
        let mut leader = short_in_flight_leader();
        let stale = leader.heartbeat();
        let stale_to_1 = stale.iter().find(|r| r.target == 1).expect("stale");

        tokio::time::sleep(SHORT_IN_FLIGHT_TIMEOUT + Duration::from_millis(10)).await;
        let fresh = leader.heartbeat();
        let fresh_to_1 = fresh.iter().find(|r| r.target == 1).expect("fresh");
        assert!(leader.node(1).in_flight.is_some());

        // Requests carry no id, so the stale reply frees the fresh request's
        // slot early. Accepted: it needs a reply later than the expiry and
        // costs at most one extra outstanding request.
        let follow_up = leader
            .response(stale_to_1, &ok_response_with_failed(vec![]))
            .await
            .map_err(|e| anyhow!(e.description))?;
        assert!(follow_up.is_none());
        assert!(leader.node(1).in_flight.is_none());

        let follow_up = leader
            .response(fresh_to_1, &ok_response_with_failed(vec![]))
            .await
            .map_err(|e| anyhow!(e.description))?;
        assert!(follow_up.is_none());
        assert!(leader.node(1).in_flight.is_none());
        assert!(leader.heartbeat().iter().any(|r| r.target == 1));
        Ok(())
    }

    #[tokio::test]
    async fn failed_append_releases_in_flight_and_recovers() -> anyhow::Result<()> {
        let mut leader = test_leader(TestStorage::default());
        let append = leader
            .append(1, None)
            .await
            .map_err(|e| anyhow!(e.description))?;
        let append_to_1 = append.iter().find(|r| r.target == 1).expect("append");

        let follow_up = leader
            .response(
                append_to_1,
                &Response::new(0, ResponseType::CommitError("commit failed".into())),
            )
            .await
            .map_err(|e| anyhow!(e.description))?;
        assert!(follow_up.is_none());
        assert!(leader.node(1).in_flight.is_none());
        assert_eq!(leader.node(1).append_failures, 1);

        // Node 2 is still waiting on its append, so only node 1 is probed.
        let heartbeat = leader.heartbeat();
        assert_eq!(heartbeat.len(), 1);
        assert_eq!(heartbeat[0].target, 1);
        assert!(heartbeat[0].is_heartbeat());

        let reconcile = leader
            .response(&heartbeat[0], &mismatch_response(0, 0))
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("reconcile append");
        assert_eq!(reconcile.len(), 1);
        let RequestType::Append(logs) = &reconcile[0].data else {
            panic!("expected append, got {:?}", reconcile[0].data);
        };
        assert_eq!(logs.iter().map(|l| l.index).collect::<Vec<_>>(), vec![1]);
        assert!(leader.node(1).in_flight.is_some());

        leader
            .response(&reconcile[0], &ok_response_with_failed(vec![]))
            .await
            .map_err(|e| anyhow!(e.description))?;
        assert_eq!(leader.node(1).append_failures, 0);
        assert_eq!(leader.storage.commit, 1);
        Ok(())
    }

    #[tokio::test]
    async fn failed_send_releases_in_flight() -> anyhow::Result<()> {
        let mut leader = test_leader(TestStorage::default());
        let requests = leader.heartbeat();
        let to_1 = requests
            .iter()
            .find(|r| r.target == 1)
            .expect("heartbeat for node 1");
        assert!(leader.node(1).in_flight.is_some());

        leader
            .response(to_1, &Response::new(0, ResponseType::Unreachable))
            .await
            .map_err(|e| anyhow!(e.description))?;

        assert!(leader.node(1).in_flight.is_none());
        assert_eq!(leader.node(1).append_failures, 0);
        Ok(())
    }

    fn lagging_leader(entries: u64, max_append_size: u64) -> Cluster<u64, (), TestStorage> {
        let storage = TestStorage {
            logs: (1..=entries)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: entries,
            ..Default::default()
        };
        let mut leader = Cluster::new(
            storage,
            ClusterSettings {
                max_append_size,
                ..leader_settings()
            },
        );
        leader.state = ClusterState::Leader;
        leader.term = 1;
        leader
    }

    fn sent_indices(request: &Request<u64>) -> Vec<u64> {
        let RequestType::Append(logs) = &request.data else {
            panic!("expected append, got {:?}", request.data);
        };
        logs.iter().map(|l| l.index).collect()
    }

    #[tokio::test]
    async fn catch_up_requests_fit_append_size() -> anyhow::Result<()> {
        const MAX_APPEND_SIZE: u64 = 400;
        let mut leader = lagging_leader(50, MAX_APPEND_SIZE);
        let heartbeat = leader
            .heartbeat()
            .into_iter()
            .find(|r| r.target == 1)
            .expect("heartbeat");

        let mut request = leader
            .response(&heartbeat, &mismatch_response(0, 0))
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("reconcile append")
            .remove(0);
        let mut sent = vec![];

        loop {
            let indices = sent_indices(&request);
            let last = *indices.last().expect("non-empty chunk");
            // The header describes the chunk, not the leader's log.
            assert_eq!(request.log_index, last);
            assert_eq!(request.log_commit, last);

            let body = crate::wire::encode(&request).len() as u64;
            assert!(body <= MAX_APPEND_SIZE, "append body {body} over budget");
            if last < 50 {
                let next = Log {
                    db_id: None,
                    index: last + 1,
                    term: 1,
                    data: (last + 1) as u64,
                }
                .serialized_size();
                assert!(body + next > MAX_APPEND_SIZE, "chunk not full");
            }
            sent.extend(indices);

            let follow_up = leader
                .response(&request, &ok_response_with_failed(vec![]))
                .await
                .map_err(|e| anyhow!(e.description))?;
            assert_eq!(leader.node(1).log_index, last);

            match follow_up.and_then(|r| r.into_iter().find(|r| r.target == 1 && r.is_append())) {
                Some(next) => request = next,
                None => break,
            }
        }

        assert_eq!(sent, (1..=50).collect::<Vec<_>>());
        assert_eq!(leader.node(1).log_commit, 50);
        Ok(())
    }

    fn le(values: &[u64]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    // Golden bytes built by hand: variant indices and field order are the
    // cluster wire format. Reordering them breaks mixed-version clusters, so
    // new variants go last, and any other change needs a new
    // wire::CONTENT_TYPE version. Unreachable and PayloadTooLarge are never
    // sent but still hold their indices.
    #[test]
    fn wire_format_is_stable() {
        let header = le(&[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let requests: Vec<(RequestType<u64>, Vec<u8>)> = vec![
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

        for (data, payload) in requests {
            let request = Request {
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
            };
            assert_eq!(
                crate::wire::encode(&request),
                [header.clone(), payload].concat(),
                "{request:?}"
            );
        }

        let values = |local: Option<u64>| MismatchedValues {
            local,
            requested: None,
        };
        let values_bytes = [vec![1], le(&[3]), vec![0]].concat();
        let responses = vec![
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

        for (result, payload) in responses {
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
    fn wire_roundtrip_request_and_response() -> anyhow::Result<()> {
        let requests = [
            RequestType::Append(
                (1..=3)
                    .map(|i| Log {
                        db_id: None,
                        index: i,
                        term: 2,
                        data: i,
                    })
                    .collect(),
            ),
            RequestType::ResyncDbs(vec![("owner".into(), "db".into())]),
            RequestType::Heartbeat,
            RequestType::Resync,
            RequestType::PreVote,
            RequestType::Vote,
        ];

        for data in requests {
            let request = Request {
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
            };
            let bytes = crate::wire::encode(&request);
            assert_eq!(bytes.len() as u64, request.serialized_size());
            let decoded: Request<u64> =
                crate::wire::decode(&bytes).map_err(|e| anyhow!(e.description))?;
            assert_eq!(format!("{decoded:?}"), format!("{request:?}"));
        }

        let results = [
            ResponseType::Ok,
            ResponseType::OkReport(vec![3, 5]),
            ResponseType::CommitError("failed".into()),
            ResponseType::Resyncing,
            ResponseType::TermMismatch(MismatchedValues {
                local: Some(2),
                requested: None,
            }),
            mismatch_response(7, 3).result,
        ];

        for result in results {
            let response = Response {
                target: 1,
                result,
                executed_index: 42,
            };
            let bytes = crate::wire::encode(&response);
            assert_eq!(bytes.len() as u64, response.serialized_size());
            let decoded: Response =
                crate::wire::decode(&bytes).map_err(|e| anyhow!(e.description))?;
            assert_eq!(decoded.result, response.result);
            assert_eq!(decoded.executed_index, 42);
        }

        Ok(())
    }

    #[tokio::test]
    async fn oversized_entry_is_sent_alone() -> anyhow::Result<()> {
        let mut leader = lagging_leader(3, 1);
        let heartbeat = leader
            .heartbeat()
            .into_iter()
            .find(|r| r.target == 1)
            .expect("heartbeat");

        let append = leader
            .response(&heartbeat, &mismatch_response(0, 0))
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("reconcile append");
        assert_eq!(sent_indices(&append[0]), vec![1]);
        Ok(())
    }

    #[tokio::test]
    async fn reconcile_resumes_after_matching_entry() -> anyhow::Result<()> {
        let mut leader = lagging_leader(10, u64::MAX);
        let heartbeat = leader
            .heartbeat()
            .into_iter()
            .find(|r| r.target == 1)
            .expect("heartbeat");

        // Follower holds 1..=7 (term 1) but has only committed 3, e.g. after
        // pulling entry 7 through a resync.
        let append = leader
            .response(&heartbeat, &mismatch_response(7, 3))
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("append");
        assert_eq!(sent_indices(&append[0]), vec![8, 9, 10]);
        Ok(())
    }

    #[tokio::test]
    async fn reconcile_restarts_from_commit_on_diverged_entry() -> anyhow::Result<()> {
        let mut leader = lagging_leader(10, u64::MAX);
        let heartbeat = leader
            .heartbeat()
            .into_iter()
            .find(|r| r.target == 1)
            .expect("heartbeat");

        let mut mismatch = mismatch_response(7, 3);
        if let ResponseType::LogMismatch(m) = &mut mismatch.result {
            m.term.local = Some(2);
        }
        let append = leader
            .response(&heartbeat, &mismatch)
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("append");
        assert_eq!(sent_indices(&append[0]), (4..=10).collect::<Vec<_>>());
        Ok(())
    }

    #[tokio::test]
    async fn too_large_append_falls_back_to_resync() -> anyhow::Result<()> {
        let mut leader = lagging_leader(3, u64::MAX);
        let heartbeat = leader
            .heartbeat()
            .into_iter()
            .find(|r| r.target == 1)
            .expect("heartbeat");
        let append = leader
            .response(&heartbeat, &mismatch_response(0, 0))
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("reconcile append")
            .remove(0);

        let follow_up = leader
            .response(&append, &Response::new(0, ResponseType::PayloadTooLarge))
            .await
            .map_err(|e| anyhow!(e.description))?
            .expect("resync signal");

        assert_eq!(follow_up.len(), 1);
        assert_eq!(follow_up[0].target, 1);
        assert!(matches!(follow_up[0].data, RequestType::Resync));
        assert!(!leader.node(1).force_resync);
        assert!(leader.node(1).in_flight.is_none());
        assert_eq!(leader.node(1).append_failures, 0);
        Ok(())
    }

    #[tokio::test]
    async fn unreachable_follower_is_not_forced_to_resync() -> anyhow::Result<()> {
        let mut leader = test_leader(TestStorage::default());

        for i in 1..=APPEND_FAILURE_THRESHOLD as u64 + 2 {
            let requests = leader
                .append(i, None)
                .await
                .map_err(|e| anyhow!(e.description))?;
            let to_1 = requests.iter().find(|r| r.target == 1).expect("append");
            let follow_up = leader
                .response(to_1, &Response::new(0, ResponseType::Unreachable))
                .await
                .map_err(|e| anyhow!(e.description))?;
            assert!(follow_up.is_none());
            assert!(leader.node(1).in_flight.is_none());
        }

        assert_eq!(leader.node(1).append_failures, 0);
        assert!(!leader.node(1).force_resync);
        assert!(
            leader
                .heartbeat()
                .iter()
                .all(|r| !matches!(r.data, RequestType::Resync))
        );
        Ok(())
    }

    #[tokio::test]
    async fn follower_prunes_on_watermark() -> anyhow::Result<()> {
        let storage = TestStorage {
            logs: (1..=10)
                .map(|i| Log {
                    db_id: None,
                    index: i,
                    term: 1,
                    data: i,
                })
                .collect(),
            commit: 10,
            failed: vec![3, 5, 8],
            ..Default::default()
        };
        let settings = ClusterSettings {
            index: 1,
            size: 3,
            hash: 123,
            election_factor_ms: 100,
            heartbeat_timeout: Duration::from_millis(100),
            term_timeout: Duration::from_millis(300),
            max_log_entries: 1000,
            in_flight_timeout: Duration::from_secs(120),
            max_append_size: u64::MAX,
        };
        let mut follower: Cluster<u64, (), TestStorage> = Cluster::new(storage, settings);
        follower.state = ClusterState::Follower(0);
        follower.term = 1;

        // Heartbeat with exec_reconciled=6
        let request = Request {
            hash: 123,
            index: 0,
            target: 1,
            term: 1,
            log_index: 10,
            log_term: 1,
            log_commit: 10,
            prune_index: 0,
            exec_reconciled: 6,
            data: RequestType::Heartbeat,
        };

        let response = follower.request(&request).await;
        // cleared_up_to should be set to 6
        assert_eq!(follower.storage.cleared_up_to, 6);
        // failed should only contain indices > 6
        assert_eq!(follower.storage.failed, vec![8]);
        // Response should only report remaining failures via OkReport
        assert_eq!(response.result, ResponseType::OkReport(vec![8]));
        Ok(())
    }
}
