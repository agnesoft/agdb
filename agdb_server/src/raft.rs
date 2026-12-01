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
    // WHY: a pre-vote grant of a restarted node that has not heard a leader yet, it may have one.
    Uninformed,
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
    // WHY: the term of the entry before an append's first, the follower keeps the entries only on top of the same log.
    #[serde(default)]
    prev_log_term: u64,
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

    #[cfg(test)]
    pub(crate) fn summary(&self) -> String {
        let data = match &self.data {
            RequestType::Append(logs) => format!("Append({})", logs.len()),
            RequestType::Heartbeat => "Heartbeat".to_string(),
            RequestType::Resync => "Resync".to_string(),
            RequestType::ResyncDbs(dbs) => format!("ResyncDbs({})", dbs.len()),
            RequestType::PreVote => "PreVote".to_string(),
            RequestType::Vote => "Vote".to_string(),
        };

        format!(
            "{data} term {} log {}/{} commit {}",
            self.term, self.log_index, self.log_term, self.log_commit
        )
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

pub(crate) enum Write<T> {
    Term(u64),
    Append(Log<T>),
    Commit(u64),
    Prune(u64),
    ClearFailed(Vec<u64>),
}

impl<T> Write<T> {
    pub(crate) fn awaited(&self) -> bool {
        matches!(self, Write::Term(_) | Write::Append(_))
    }
}

pub(crate) struct Step<T> {
    pub(crate) writes: Vec<Write<T>>,
    // WHY: `None` asks the request again once the writes are durable.
    pub(crate) reply: Option<Response>,
}

impl Response {
    pub(crate) fn commit_error(request: &Request<impl Sized>, error: ServerError) -> Self {
        Self::new(request.index, ResponseType::CommitError(error.description))
    }
}

pub(crate) fn skipped_write() -> ServerError {
    ServerError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "skipped after a failed write of the cluster log",
    )
}

pub(crate) fn run_writes<T>(
    writes: &[Write<T>],
    mut run: impl FnMut(&Write<T>, bool) -> ServerResult<()>,
    release: impl FnOnce(Option<ServerError>),
) {
    let last_awaited = writes.iter().rposition(Write::awaited);
    let mut release = Some(release);
    let mut failure = None;
    let mut failed = false;

    if last_awaited.is_none()
        && let Some(release) = release.take()
    {
        release(None);
    }

    for (i, write) in writes.iter().enumerate() {
        if let Err(e) = run(write, !failed) {
            failed = true;

            if write.awaited() {
                failure = Some(e);
            } else {
                crate::warn!("Failed to write the cluster log: {}", e.description);
            }
        }

        if Some(i) == last_awaited
            && let Some(release) = release.take()
        {
            release(failure.take());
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
pub(crate) const NOT_READY: &str = "cluster is not ready yet";
const NO_MAJORITY: &str = "the leader has not heard from a majority of the cluster";

struct Node {
    index: u64,
    log_index: u64,
    log_term: u64,
    log_commit: u64,
    timer: Instant,
    heard: Instant,
    voted: bool,
    append_failures: u32,
    force_resync: bool,
    in_flight: Option<Instant>,
    append_patience: Duration,
    heartbeat_in_flight: Option<Instant>,
    pending_resync_dbs: Vec<(String, String)>,
    sent_resync_dbs: Vec<(String, String)>,
    exec_reconciled: u64,
    resynced_through: u64,
    resync_retry: Option<Instant>,
}

pub(crate) trait Storage<T, N> {
    fn log_index(&self) -> u64;
    fn log_term(&self) -> u64;
    fn log_commit(&self) -> u64;
    fn prune_index(&self) -> u64;
    /// The highest index up to which all logs were executed.
    fn executed_index(&self) -> u64;
    fn logs(&self, from_index: u64) -> ServerResult<Vec<Log<T>>>;
    fn local_failed_indices(&self) -> Vec<u64>;
    fn resolve_resync_targets(&self, _indices: &[u64]) -> Vec<(String, String)>;
    fn take_failed_up_to(&mut self, up_to: u64) -> Vec<u64>;
    fn term_at(&self, index: u64) -> Option<u64>;
    /// The highest term this node took part in, kept across restarts.
    fn current_term(&self) -> u64;
    /// The entry a new leader appends to commit the earlier-term entries.
    fn noop(&self) -> T;
    /// Whether a log was executing when the node stopped, its effect is unknown.
    fn interrupted(&self) -> bool;
    /// The given failed logs that failed because the node stopped while they were executing.
    fn interrupted_among(&self, indices: &[u64]) -> Vec<u64>;
    /// Fails the waiters of the entries that are not committed yet, the leader lost its leadership.
    fn abandon_pending(&mut self);
    fn register(&mut self, index: u64, notifier: N);
    fn fail_pending(&mut self, indices: std::ops::RangeInclusive<u64>, error: &ServerError);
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
    uninformed_until: Option<Instant>,
    election_timeout: Duration,
    heartbeat_timeout: Duration,
    term_timeout: Duration,
    max_log_entries: u64,
    max_append_size: u64,
    in_flight_timeout: Duration,
    needs_resync: bool,
    processed: Instant,
    term_stored: u64,
    commit_queued: u64,
    prune_queued: bool,
    reserved: u64,
    noop: Option<u64>,
    campaign: Option<u64>,
    writes: Vec<Write<T>>,
    pulls: Vec<(u64, Vec<(String, String)>)>,
    pull_retry: Option<Instant>,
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
                    heard: now,
                    voted: i == settings.index,
                    append_failures: 0,
                    force_resync: false,
                    in_flight: None,
                    // WHY: a loaded follower stores an append slower than a heartbeat, sending it again only adds to its load.
                    append_patience: settings.term_timeout,
                    heartbeat_in_flight: None,
                    pending_resync_dbs: vec![],
                    sent_resync_dbs: vec![],
                    exec_reconciled: 0,
                    resynced_through: 0,
                    resync_retry: None,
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
            // WHY: a leader forces its db state on the followers, one that may lack an exec lets a clean node lead first.
            election_timeout: Duration::from_millis(
                settings.election_factor_ms.saturating_mul(settings.index),
            ) + if storage.interrupted() {
                settings.term_timeout * 2
            } else {
                Duration::ZERO
            },
            // WHY: a restarted node may have a leader it did not hear yet, its grants could depose it.
            uninformed_until: (settings.size > 1
                && storage.log_term().max(storage.current_term()) > 0)
                .then(|| now + settings.term_timeout),
            heartbeat_timeout: settings.heartbeat_timeout,
            term_timeout: settings.term_timeout,
            max_log_entries: settings.max_log_entries,
            max_append_size: settings.max_append_size,
            in_flight_timeout: settings.in_flight_timeout,
            needs_resync: false,
            processed: now,
            term_stored: storage.current_term(),
            commit_queued: 0,
            prune_queued: false,
            reserved: 0,
            noop: None,
            campaign: None,
            writes: vec![],
            pulls: vec![],
            pull_retry: None,
            storage,
            clock,
            phantom_data: PhantomData {},
        }
    }

    pub(crate) fn append(&mut self, data: T, notifier: Option<N>) -> ServerResult<()> {
        if !matches!(self.state, ClusterState::Leader) {
            return Err(ServerError::new(StatusCode::SERVICE_UNAVAILABLE, NOT_READY));
        }

        // WHY: an isolated leader keeps its term, a write it took would wait for the heal and then fail anyway.
        if !self.hears_a_majority() {
            return Err(ServerError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                NO_MAJORITY,
            ));
        }

        let index = self.local().log_index.max(self.reserved) + 1;
        self.reserved = index;

        if let Some(notifier) = notifier {
            self.storage.register(index, notifier);
        }

        self.writes.push(Write::Append(Log {
            db_id: None,
            index,
            term: self.term,
            data,
        }));

        Ok(())
    }

    fn hears_a_majority(&self) -> bool {
        let now = self.clock.instant();
        let heard = self
            .nodes
            .iter()
            .filter(|node| {
                node.index == self.index || now.duration_since(node.heard) <= self.term_timeout
            })
            .count() as u64;

        heard > self.size / 2
    }

    pub(crate) fn take_writes(&mut self) -> Vec<Write<T>> {
        std::mem::take(&mut self.writes)
    }

    fn appended(&mut self, log: &Log<T>, result: &ServerResult<()>) -> Vec<Request<T>> {
        let previous = (self.local().log_index, self.local().log_term);
        self.sync_local();

        if !matches!(self.state, ClusterState::Leader) || log.term != self.term {
            return vec![];
        }

        let noop = self.noop == Some(log.index);

        if noop {
            self.noop = None;
        }

        if let Err(e) = result {
            self.reserved = self.reserved.min(log.index - 1);
            self.storage.fail_pending(log.index..=log.index, e);

            if noop {
                crate::warn!(
                    "[{}] Failed to append the entry of the new term: {}",
                    self.index,
                    e.description
                );
                self.step_down();
            }

            return vec![];
        }

        if self.size == 1 {
            self.writes.push(Write::Commit(log.index));
        }

        let mut requests = if previous.0 + 1 == log.index {
            self.replicate(log, previous)
        } else {
            vec![]
        };

        if noop {
            requests.extend(self.heartbeat_no_timer());
        }

        requests
    }

    fn replicate(&mut self, log: &Log<T>, previous: (u64, u64)) -> Vec<Request<T>> {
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
                prev_log_term: previous.1,
                data: RequestType::Append(vec![log.clone()]),
            })
            .collect();
        requests.iter().for_each(|request| {
            self.node_mut(request.target).in_flight = Some(self.clock.instant());
        });
        requests
    }

    pub(crate) fn needs_resync(&self) -> bool {
        self.needs_resync
    }

    pub(crate) fn clear_needs_resync(&mut self) {
        self.needs_resync = false;
    }

    /// The dbs this leader resyncs from the follower that executed the logs it
    /// was executing when it stopped, with the follower.
    pub(crate) fn take_pulls(&mut self) -> Vec<(u64, Vec<(String, String)>)> {
        std::mem::take(&mut self.pulls)
    }

    pub(crate) fn refresh_local_from_storage(&mut self) {
        self.sync_local();
        self.term_stored = self.term_stored.max(self.storage.current_term());
        self.commit_queued = 0;
    }

    fn sync_local(&mut self) {
        self.local_mut().log_index = self.storage.log_index();
        self.local_mut().log_term = self.storage.log_term();
        self.local_mut().log_commit = self.storage.log_commit();
    }

    pub(crate) fn applied(
        &mut self,
        write: &Write<T>,
        result: &ServerResult<()>,
    ) -> Vec<Request<T>> {
        match write {
            Write::Term(term) => {
                if result.is_ok() {
                    self.term_stored = self.term_stored.max(*term);
                }

                return self.campaigned(*term, result);
            }
            Write::Append(log) => return self.appended(log, result),
            Write::Commit(index) => {
                let commit = self.local().log_commit;

                if let Err(e) = result {
                    self.commit_queued = self.storage.log_commit();

                    // WHY: a single node has no heartbeat that would retry the commit for the waiters.
                    if self.size == 1 && matches!(self.state, ClusterState::Leader) {
                        self.storage
                            .fail_pending(self.storage.log_commit() + 1..=*index, e);
                    }
                }

                self.sync_local();

                // WHY: the heartbeats carry the stored commit, so they go out once the writer stored it.
                if matches!(self.state, ClusterState::Leader) && self.local().log_commit > commit {
                    self.prune();
                    return self.heartbeat_no_timer();
                }
            }
            Write::Prune(_) => self.prune_queued = false,
            Write::ClearFailed(_) => {}
        }

        vec![]
    }

    #[cfg(test)]
    pub(crate) fn term(&self) -> u64 {
        self.term
    }

    #[cfg(test)]
    pub(crate) fn processed(&self) -> Instant {
        self.processed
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
            prev_log_term: 0,
            data,
        }
    }

    #[cfg(test)]
    pub(crate) fn request_in_term(
        &self,
        from: u64,
        last: (u64, u64),
        data: RequestType<T>,
    ) -> Request<T> {
        Request {
            term: self.term,
            log_index: last.0,
            log_term: last.1,
            ..self.request_from(from, data)
        }
    }

    pub(crate) fn process(&mut self) -> Option<Vec<Request<T>>> {
        let now = self.clock.instant();
        let stalled = now.duration_since(self.processed);
        self.processed = now;

        // WHY: time the node could not process is no evidence that its leader went silent.
        if stalled > self.heartbeat_timeout {
            let local = self.local_mut();
            local.timer = (local.timer + stalled).min(now);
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
                crate::warn!(
                    "[{}] No leader heard for {:?} in term {}, starting the pre-vote",
                    self.index,
                    self.clock.instant().duration_since(self.local().timer),
                    self.term
                );
                self.state = ClusterState::Election;
                self.local_mut().timer = self.clock.instant();
                self.election_timeout = self.first_election_timeout;
            }
        }

        None
    }

    pub(crate) fn request(&mut self, request: &Request<T>) -> Step<T> {
        // WHY: nothing may depend on a term before it is stored, or a restart could act in it again.
        if let Some(term) = self.term_to_store(request) {
            return Step {
                writes: vec![Write::Term(term)],
                reply: None,
            };
        }

        let mut writes = vec![];
        let response = match request.data {
            RequestType::Append(ref logs) => self.append_request(request, logs, &mut writes),
            RequestType::Heartbeat => self.heartbeat_request(request, &mut writes),
            RequestType::Resync => self.resync_request(request),
            RequestType::ResyncDbs(_) => self.resync_dbs_request(request),
            RequestType::PreVote => self.pre_vote_request(request),
            RequestType::Vote => self.vote_request(request),
        };

        if !matches!(request.data, RequestType::PreVote) {
            self.local_mut().timer = self.clock.instant();
        }

        if matches!(
            request.data,
            RequestType::Heartbeat | RequestType::Append(_)
        ) && !matches!(
            response,
            Err(Response {
                result: ResponseType::TermMismatch(_),
                ..
            })
        ) {
            self.uninformed_until = None;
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
            let cleared = self.storage.take_failed_up_to(request.exec_reconciled);

            if !cleared.is_empty() {
                writes.push(Write::ClearFailed(cleared));
            }
        }

        if response.result == ResponseType::Ok
            && matches!(
                request.data,
                RequestType::Heartbeat | RequestType::Append(_)
            )
        {
            response.result = ResponseType::OkReport(self.storage.local_failed_indices());
        }

        Step {
            writes,
            reply: Some(response),
        }
    }

    fn term_to_store(&self, request: &Request<T>) -> Option<u64> {
        if request.term <= self.term_stored {
            return None;
        }

        let valid = match request.data {
            RequestType::PreVote => false,
            RequestType::Vote => self
                .validate_hash(request)
                .and_then(|_| self.validate_vote_state(request))
                .and_then(|_| self.validate_term_for_vote(request))
                .and_then(|_| self.validate_log_for_vote(request))
                .is_ok(),
            _ => self
                .validate_hash(request)
                .and_then(|_| self.validate_term(request))
                .is_ok(),
        };

        valid.then_some(request.term)
    }

    pub(crate) fn response(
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

        if let Leader = self.state {
            let term_timeout = self.term_timeout;
            let now = self.clock.instant();
            let node = self.node_mut(request.target);

            if !matches!(response.result, Unreachable) {
                node.heard = now;
            }

            match request.data {
                Heartbeat => node.heartbeat_in_flight = None,
                Append(_) => {
                    node.in_flight = None;

                    if matches!(response.result, OK | OkReport(_)) {
                        node.append_patience = term_timeout;
                    }
                }
                _ => {}
            }
        }

        match (&self.state, &request.data, &response.result) {
            (Election, PreVote, OK) => {
                self.pre_vote_received(request);
                Ok(None)
            }
            (Election, PreVote, ResponseType::Uninformed) if self.informed() => {
                self.pre_vote_received(request);
                Ok(None)
            }
            (Candidate, Vote, OK) => self.vote_received(request),
            (Leader, Heartbeat | Append(_), OkReport(follower_failed)) => {
                self.node_mut(request.target).append_failures = 0;

                // WHY: a failure is recorded before the prefix passes it, so the prefix is read first.
                let leader_executed = self.storage.executed_index();
                let leader_failed = self.storage.local_failed_indices();
                let node_reconciled = self.node(request.target).exec_reconciled;
                // WHY: logs complete out of order, so one is compared only once both nodes executed it and all before it.
                let reconciled = self
                    .node(request.target)
                    .log_commit
                    .min(response.executed_index)
                    .min(leader_executed);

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
                    let dbs = self.storage.resolve_resync_targets(&need_resync);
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

                let diverged: Vec<u64> = leader_failed
                    .iter()
                    .filter(|idx| {
                        **idx > node_reconciled
                            && **idx <= reconciled
                            && !follower_failed.contains(idx)
                    })
                    .copied()
                    .collect();
                // WHY: no client got the result of an interrupted log, the follower that ran it holds the committed state.
                let interrupted = self.storage.interrupted_among(&diverged);
                let (pull, push): (Vec<u64>, Vec<u64>) =
                    diverged.iter().partition(|idx| interrupted.contains(idx));
                // WHY: the resync leaves the failure on the leader, it is handed to the follower only once.
                let resynced_through = self.node(request.target).resynced_through;
                let push: Vec<u64> = push
                    .into_iter()
                    .filter(|idx| *idx > resynced_through)
                    .collect();

                let mut push_waiting = false;
                if let Some(last) = push.iter().max().copied() {
                    let dbs = self.storage.resolve_resync_targets(&push);
                    let node = self.node_mut(request.target);
                    // WHY: a resync still in flight may predate these logs, they are handed over once it is answered.
                    push_waiting = dbs.iter().any(|db| node.sent_resync_dbs.contains(db));
                    if !push_waiting {
                        node.resynced_through = last;
                        for db in dbs {
                            if !node.pending_resync_dbs.contains(&db) {
                                node.pending_resync_dbs.push(db);
                            }
                        }
                        crate::warn!(
                            "[{}] Node {} ran the logs {:?} that failed on the leader, resyncing their dbs from the leader",
                            self.index,
                            request.target,
                            push,
                        );
                    }
                }

                let now = self.clock.instant();
                let pulling = self
                    .pull_retry
                    .is_some_and(|at| now.duration_since(at) < self.term_timeout);

                if !pull.is_empty() && !pulling {
                    crate::warn!(
                        "[{}] Node {} ran the logs {:?} interrupted on the leader, resyncing their dbs from it",
                        self.index,
                        request.target,
                        pull,
                    );
                    let dbs = self.storage.resolve_resync_targets(&pull);
                    self.pulls.push((request.target, dbs));
                    self.pull_retry = Some(now);
                }

                {
                    let node = self.node(request.target);
                    let backing_off = node
                        .resync_retry
                        .is_some_and(|at| now.duration_since(at) < self.term_timeout);
                    if node.pending_resync_dbs.is_empty()
                        && !node.force_resync
                        && !backing_off
                        && pull.is_empty()
                        && !push_waiting
                    {
                        self.node_mut(request.target).exec_reconciled =
                            node_reconciled.max(reconciled);
                    }
                }

                self.commit_and_catch_up(request)
            }
            // WHY: followers of an older version answer a plain Ok.
            (Leader, Heartbeat | Append(_), OK) => {
                self.node_mut(request.target).append_failures = 0;
                self.commit_and_catch_up(request)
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
                    node.exec_reconciled = 0;
                    node.resync_retry = Some(now);
                }
                Ok(None)
            }
            // WHY: a heartbeat overtaking an append mismatches, the response to the append reconciles.
            (Leader, Heartbeat, LogMismatch(_)) if self.is_append_awaited(request.target) => {
                Ok(None)
            }
            // WHY: heartbeats get through but the append did not land, a hung connection holds it.
            (Leader, Heartbeat, LogMismatch(mismatch))
                if self.node(request.target).in_flight.is_some() =>
            {
                let in_flight_timeout = self.in_flight_timeout;
                let node = self.node_mut(request.target);
                node.in_flight = None;
                let patience = node.append_patience;
                node.append_patience = (patience * 2).min(in_flight_timeout);
                crate::warn!(
                    "[{}] Node {} did not store the append within {patience:?}, sending it again",
                    self.index,
                    request.target,
                );
                self.reconcile(request, mismatch)
            }
            (Leader, Heartbeat | Append(_), LogMismatch(mismatch)) => {
                self.reconcile(request, mismatch)
            }
            (_, _, TermMismatch(mismatch)) => {
                if let Some(remote_term) = mismatch.local
                    && remote_term > self.term
                {
                    crate::info!(
                        "[{}] Node {} is in term {remote_term}, leaving term {} as {:?}",
                        self.index,
                        request.target,
                        self.term,
                        self.state
                    );
                    self.queue_term(remote_term);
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

    fn reconcile(
        &mut self,
        request: &Request<T>,
        mismatch: &LogMismatch,
    ) -> ServerResult<Option<Vec<Request<T>>>> {
        let target = request.target;
        let commit = mismatch
            .commit
            .local
            .unwrap_or(self.node(target).log_commit);
        let mut logs = self.storage.logs(commit)?;

        // WHY: an entry the follower got through resync (e.g. too large to append) is not resent.
        if let (Some(index), Some(term)) = (mismatch.index.local, mismatch.term.local)
            && index > commit
            && logs
                .iter()
                .any(|log| log.index == index && log.term == term)
        {
            logs.retain(|log| log.index > index);
            return self.send_logs(target, index, logs);
        }

        self.send_logs(target, commit, logs)
    }

    fn commit_and_catch_up(
        &mut self,
        request: &Request<T>,
    ) -> ServerResult<Option<Vec<Request<T>>>> {
        let target = request.target;
        self.commit(request);
        let mut requests = vec![];

        let node = self.node(target);
        if node.log_index < self.local().log_index {
            if self.is_in_flight(node) {
                return Ok(None);
            }

            let from_index = node.log_index;
            if let Some(append) = self.append_from(target, from_index)? {
                requests.extend(append);
            }
        } else if node.log_commit < self.local().log_commit {
            requests.extend(self.heartbeat_to(target));
        }

        Ok((!requests.is_empty()).then_some(requests))
    }

    fn append_from(
        &mut self,
        target: u64,
        from_index: u64,
    ) -> ServerResult<Option<Vec<Request<T>>>> {
        let logs = self.storage.logs(from_index)?;
        self.send_logs(target, from_index, logs)
    }

    fn send_logs(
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
            prev_log_term: 0,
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
        request.prev_log_term = logs
            .first()
            .and_then(|first| self.storage.term_at(first.index.saturating_sub(1)))
            .unwrap_or(0);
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
                prev_log_term: 0,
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

                if self.informed() {
                    Self::ok(request)
                } else {
                    Ok(Response::new(request.index, ResponseType::Uninformed))
                }
            }
        }
    }

    fn informed(&self) -> bool {
        self.uninformed_until
            .is_none_or(|until| self.clock.instant() >= until)
    }

    fn pre_vote_received(&mut self, request: &Request<T>) {
        self.node_mut(request.target).voted = true;

        let votes = self.nodes.iter().filter(|node| node.voted).count() as u64;
        let quorum = self.size / 2;

        if votes > quorum && self.campaign != Some(self.term + 1) {
            self.local_mut().timer = self.clock.instant();
            // WHY: the node votes for itself, a restart must not let it vote again in the term.
            self.campaign = Some(self.term + 1);
            self.writes.push(Write::Term(self.term + 1));
        }
    }

    fn campaigned(&mut self, term: u64, result: &ServerResult<()>) -> Vec<Request<T>> {
        if self.campaign != Some(term) {
            return vec![];
        }

        self.campaign = None;

        if let Err(e) = result {
            crate::warn!(
                "[{}] Failed to persist the term of the election: {}",
                self.index,
                e.description
            );
            return vec![];
        }

        if !matches!(self.state, ClusterState::Election) || self.term + 1 != term {
            return vec![];
        }

        self.election()
    }

    fn election(&mut self) -> Vec<Request<T>> {
        self.term += 1;
        self.state = ClusterState::Candidate;
        crate::info!("[{}] Asking for votes in term {}", self.index, self.term);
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
                prev_log_term: 0,
                data: RequestType::Vote,
            })
            .collect()
    }

    fn queue_term(&mut self, term: u64) {
        if term > self.term_stored {
            self.writes.push(Write::Term(term));
        }
    }

    fn append_request(
        &mut self,
        request: &Request<T>,
        logs: &[Log<T>],
        writes: &mut Vec<Write<T>>,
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

        let local = self.local();
        let mut view = (
            local.log_index,
            local.log_term,
            local.log_commit.max(self.commit_queued),
        );
        let mut result = Self::ok(request);

        if let Some(first) = logs.first() {
            self.validate_prev_log(request, first, view)?;
        }

        for log in logs {
            match self.validate_log_append(request, log, view) {
                Ok(true) => {
                    writes.push(Write::Append(log.clone()));
                    view.0 = log.index;
                    view.1 = log.term;
                }
                Ok(false) => {}
                Err(response) => {
                    result = Err(response);
                    break;
                }
            }

            if log.index <= request.log_commit && view.2 < log.index {
                view.2 = log.index;
            }
        }

        writes.extend(self.queue_commit(view.2));

        if result.is_ok() {
            writes.extend(self.queue_prune(request.prune_index));
        }

        result
    }

    fn queue_commit(&mut self, index: u64) -> Option<Write<T>> {
        if self.local().log_commit.max(self.commit_queued) >= index {
            return None;
        }

        self.commit_queued = index;
        Some(Write::Commit(index))
    }

    fn queue_prune(&mut self, index: u64) -> Option<Write<T>> {
        if index == 0 || self.prune_queued {
            return None;
        }

        self.prune_queued = true;
        Some(Write::Prune(index))
    }

    fn commit(&mut self, request: &Request<T>) {
        // WHY: heartbeats and appends are answered out of order, an older answer must not move the node back.
        let node = self.node_mut(request.target);
        if request.log_index >= node.log_index {
            node.log_index = request.log_index;
            node.log_term = request.log_term;
        }
        node.log_commit = node.log_commit.max(request.log_commit);

        let quorum = self.size / 2 + 1;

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
            let commit = self.queue_commit(request.log_index);
            self.writes.extend(commit);
        }

        self.prune();
    }

    fn prune(&mut self) {
        let min_commit = self.nodes.iter().map(|n| n.log_commit).min().unwrap_or(0);
        // WHY: a pruned log loses its failure flag, so it is kept until every follower compared its execution.
        let min_reconciled = self
            .nodes
            .iter()
            .filter(|n| n.index != self.index)
            .map(|n| n.exec_reconciled)
            .min()
            .unwrap_or(u64::MAX);
        let safety_cap = self.local().log_commit.saturating_sub(self.max_log_entries);
        let prune_to = min_commit
            .min(min_reconciled)
            .max(safety_cap)
            .saturating_sub(1);

        if prune_to > self.storage.prune_index() {
            let prune = self.queue_prune(prune_to);
            self.writes.extend(prune);
        }
    }

    fn heartbeat(&mut self) -> Vec<Request<T>> {
        let targets: Vec<u64> = self
            .nodes
            .iter()
            .filter(|node| {
                self.index != node.index
                    && !self.is_heartbeat_in_flight(node)
                    && self.clock.instant().duration_since(node.timer) > self.heartbeat_timeout
            })
            .map(|node| node.index)
            .collect();

        for &target in &targets {
            if self.node(target).in_flight.is_some() && !self.is_in_flight(self.node(target)) {
                self.node_mut(target).in_flight = None;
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

    fn heartbeat_no_timer(&mut self) -> Vec<Request<T>> {
        let targets: Vec<u64> = self
            .nodes
            .iter()
            .filter(|node| {
                self.index != node.index
                    && !self.is_in_flight(node)
                    && !self.is_heartbeat_in_flight(node)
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
        node.heartbeat_in_flight = Some(node.timer);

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
            prev_log_term: 0,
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
                prev_log_term: 0,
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
                prev_log_term: 0,
                data: RequestType::ResyncDbs(resync_dbs),
            });
        }
    }

    fn heartbeat_request(
        &mut self,
        request: &Request<T>,
        writes: &mut Vec<Write<T>>,
    ) -> Result<Response, Response> {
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
        writes.extend(self.queue_commit(request.log_commit));
        writes.extend(self.queue_prune(request.prune_index));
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

    fn become_follower(&mut self, request: &Request<T>) {
        if !matches!(self.state, ClusterState::Follower(leader) if leader == request.index) {
            crate::info!(
                "[{}] Following node {} in term {}, was {:?} in term {}",
                self.index,
                request.index,
                request.term,
                self.state,
                self.term
            );
        }

        self.abandon_leadership();
        self.campaign = None;
        self.term = request.term;
        self.state = ClusterState::Follower(request.index);
    }

    fn vote_received(&mut self, request: &Request<T>) -> ServerResult<Option<Vec<Request<T>>>> {
        self.node_mut(request.target).voted = true;

        let votes = self.nodes.iter().filter(|node| node.voted).count() as u64;
        let quorum = self.size / 2;

        if votes > quorum {
            crate::info!("[{}] Leading in term {}", self.index, request.term);
            self.state = ClusterState::Leader;
            self.term = request.term;
            let local = self.index;
            let now = self.clock.instant();
            self.nodes
                .iter_mut()
                .filter(|node| node.index != local)
                .for_each(|node| {
                    node.heard = now;
                    node.in_flight = None;
                    node.heartbeat_in_flight = None;
                    node.log_index = 0;
                    node.log_term = 0;
                    node.log_commit = 0;
                    node.resynced_through = 0;
                    node.resync_retry = None;
                });

            // WHY: an entry of the new term is the only one that can commit the earlier-term entries.
            let noop = self.storage.noop();
            self.append(noop, None)?;
            self.noop = Some(self.reserved);
            return Ok(None);
        }

        Ok(None)
    }

    fn step_down(&mut self) {
        self.abandon_leadership();
        self.state = ClusterState::Election;
        self.local_mut().timer = self.clock.instant();
        self.election_timeout = self.first_election_timeout;
    }

    fn abandon_leadership(&mut self) {
        if let ClusterState::Leader = self.state {
            self.storage.abandon_pending();
            self.reserved = 0;
            self.noop = None;
        }
    }

    fn vote_request(&mut self, request: &Request<T>) -> Result<Response, Response> {
        self.validate_hash(request)?;
        self.validate_vote_state(request)?;
        self.validate_term_for_vote(request)?;
        self.validate_log_for_vote(request)?;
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
            // WHY: the same silence that granted the pre-vote, a follower whose timer did not fire yet would fail the election.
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

    // WHY: a committed entry is the same on every node, only an uncommitted one can be of another term.
    fn validate_prev_log(
        &self,
        request: &Request<T>,
        first: &Log<T>,
        (index, term, commit): (u64, u64, u64),
    ) -> Result<(), Response> {
        let prev = first.index.saturating_sub(1);

        if prev <= commit
            || prev > index
            || self.storage.term_at(prev) == Some(request.prev_log_term)
        {
            return Ok(());
        }

        Err(Response::new(
            request.index,
            ResponseType::LogMismatch(LogMismatch {
                index: MismatchedValues {
                    local: Some(index),
                    requested: Some(first.index),
                },
                term: MismatchedValues {
                    local: Some(term),
                    requested: Some(request.prev_log_term),
                },
                commit: MismatchedValues {
                    local: Some(commit),
                    requested: Some(first.index),
                },
            }),
        ))
    }

    fn validate_log_append(
        &self,
        request: &Request<T>,
        log: &Log<T>,
        (index, term, commit): (u64, u64, u64),
    ) -> Result<bool, Response> {
        if log.index == index + 1 {
            if log.term >= term && commit < log.index {
                return Ok(true);
            }
        } else if log.index <= index {
            // WHY: an entry of another term at the same index conflicts and replaces the uncommitted tail.
            match self.storage.term_at(log.index) {
                Some(stored) if stored == log.term => return Ok(false),
                Some(_) if commit < log.index => return Ok(true),
                None if log.index <= commit => return Ok(false),
                _ => {}
            }
        }

        Err(Response::new(
            request.index,
            ResponseType::LogMismatch(LogMismatch {
                index: MismatchedValues {
                    local: Some(index),
                    requested: Some(log.index),
                },
                term: MismatchedValues {
                    local: Some(term),
                    requested: Some(log.term),
                },
                commit: MismatchedValues {
                    local: Some(commit),
                    requested: Some(log.index),
                },
            }),
        ))
    }

    // WHY: the candidate must hold every committed entry, that is the later last term or the same one and not a shorter log.
    fn candidate_up_to_date(&self, request: &Request<T>) -> bool {
        let local = self.local();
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

    fn is_append_awaited(&self, target: u64) -> bool {
        let node = self.node(target);
        node.in_flight.is_some_and(|sent| {
            self.clock.instant().duration_since(sent)
                < node.append_patience.min(self.in_flight_timeout)
        })
    }

    // WHY: a lost or slow heartbeat must not delay the next one, the followers time out on silence.
    fn is_heartbeat_in_flight(&self, node: &Node) -> bool {
        node.heartbeat_in_flight
            .is_some_and(|sent| self.clock.instant().duration_since(sent) < self.heartbeat_timeout)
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
mod tests {
    use super::*;
    use agplatform::TestClock;
    use std::collections::BTreeMap;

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
        failed_pending: u64,
        term: u64,
        fail_term: bool,
        volatile_term: bool,
        dynamic: bool,
        term_writes: u64,
        interrupted: bool,
        // WHY: a log that fails and completes right after the first read of the execution state.
        late_failure: Option<u64>,
        late_failed: std::cell::Cell<bool>,
    }

    impl MemStorage {
        fn late(&self) -> Option<u64> {
            self.late_failure.filter(|_| self.late_failed.get())
        }

        fn read_execution(&self) {
            self.late_failed.set(self.late_failure.is_some());
        }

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

    impl MemStorage {
        fn write(&mut self, write: &Write<u64>) -> ServerResult<()> {
            match write {
                Write::Term(term) => {
                    if self.fail_term {
                        return Err(failure("term failed"));
                    }

                    self.term_writes += 1;

                    if !self.volatile_term {
                        self.term = *term;
                    }
                }
                Write::Append(log) => {
                    if self.fail_append {
                        return Err(failure("append failed"));
                    }

                    if log.index > self.log_index() + 1 {
                        return Err(failure("append leaves a gap"));
                    }

                    let commit = self.commit;
                    self.logs
                        .retain(|l| l.index < log.index || l.index <= commit);
                    self.logs.push(log.clone());
                }
                Write::Commit(index) => {
                    if self.fail_commit {
                        return Err(failure("commit failed"));
                    }

                    for log in self
                        .logs
                        .iter()
                        .filter(|l| l.index > self.commit && l.index <= *index)
                    {
                        self.applied.push((log.index, log.term, log.data));
                    }

                    self.commit = *index;
                    self.pending.retain(|i| *i > *index);
                }
                Write::Prune(up_to_index) => {
                    if self.fail_prune {
                        return Err(failure("prune failed"));
                    }

                    let ceiling = (*up_to_index)
                        .min(self.log_index().saturating_sub(1))
                        .min(self.executed_index())
                        .max(self.prune_index);
                    self.logs.retain(|log| log.index > ceiling);
                    self.prune_index = ceiling;
                }
                Write::ClearFailed(_) => {}
            }

            Ok(())
        }
    }

    impl Storage<u64, ()> for MemStorage {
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
            let executed = self
                .executed
                .unwrap_or(self.commit)
                .max(self.late().unwrap_or(0));
            self.read_execution();
            executed
        }

        fn logs(&self, index: u64) -> ServerResult<Vec<Log<u64>>> {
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
            let mut failed = self.failed.clone();
            failed.extend(self.late());
            self.read_execution();
            failed
        }

        fn resolve_resync_targets(&self, indices: &[u64]) -> Vec<(String, String)> {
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

        fn take_failed_up_to(&mut self, up_to: u64) -> Vec<u64> {
            self.cleared_up_to = up_to;
            let (cleared, kept) = self.failed.iter().partition(|&&idx| idx <= up_to);
            self.failed = kept;
            cleared
        }

        fn term_at(&self, index: u64) -> Option<u64> {
            if self.fail_logs {
                return None;
            }

            self.logs.iter().find(|l| l.index == index).map(|l| l.term)
        }

        fn current_term(&self) -> u64 {
            self.term
        }

        fn noop(&self) -> u64 {
            0
        }

        fn interrupted(&self) -> bool {
            self.interrupted
        }

        fn interrupted_among(&self, indices: &[u64]) -> Vec<u64> {
            if self.interrupted {
                indices.to_vec()
            } else {
                vec![]
            }
        }

        fn abandon_pending(&mut self) {
            self.abandoned += self.pending.len() as u64;
            self.pending.clear();
        }

        fn register(&mut self, index: u64, _notifier: ()) {
            self.pending.push(index);
        }

        fn fail_pending(&mut self, indices: std::ops::RangeInclusive<u64>, _error: &ServerError) {
            let before = self.pending.len();
            self.pending.retain(|index| !indices.contains(index));
            self.failed_pending += (before - self.pending.len()) as u64;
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
            prev_log_term: 0,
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
        Request {
            prev_log_term: entries.first().map_or(0, |(_, t)| *t),
            ..request(
                from,
                to,
                term,
                last,
                commit,
                RequestType::Append(entries.iter().map(|(i, t)| log(*i, *t)).collect()),
            )
        }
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
        refused: u64,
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
            let mut response = answer(&mut node.cluster, &request);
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

                let requests = node.cluster.response(&request, &response).unwrap();
                let more = drain(&mut node.cluster).unwrap_or_default();
                self.send(requests.into_iter().flatten().chain(more).collect());
            }
        }

        fn resync(&mut self, target: usize) {
            self.stats.snapshots += 1;
            // WHY: a node resyncs from its own leader like the server, an isolated old leader may still lead its term.
            let source = self.nodes[target]
                .cluster
                .leader()
                .map(|leader| leader as usize)
                .filter(|i| {
                    *i != target
                        && self.nodes[*i].up
                        && matches!(self.nodes[*i].cluster.state, ClusterState::Leader)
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

            match append(&mut self.nodes[i].cluster, value, Some(())) {
                Ok(requests) => {
                    self.next_value += 1;
                    self.send(requests);
                }
                Err(e) => {
                    assert_eq!(e.status, StatusCode::SERVICE_UNAVAILABLE);
                    self.stats.refused += 1;
                }
            }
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
            self.group = vec![0, 0, 0];
            self.wait(1000, |s| s.is_leader(1) && !s.is_leader(0))?;
            self.write();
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
            prev_log_term: 13,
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
            let header = le(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 13]);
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
                (ResponseType::Uninformed, vec![11]),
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
                ResponseType::Uninformed,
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
        let requests = cluster.response(request, response).unwrap();
        let more = drain(cluster).unwrap_or_default();

        match requests {
            None if more.is_empty() => None,
            requests => Some(requests.into_iter().flatten().chain(more).collect()),
        }
    }

    fn append(
        cluster: &mut TestCluster,
        data: u64,
        notifier: Option<()>,
    ) -> ServerResult<Vec<Request<u64>>> {
        cluster.append(data, notifier)?;
        drain(cluster)
    }

    // WHY: the writes left for the writer of the cluster, run in its order, with the requests that follow them.
    fn drain(cluster: &mut TestCluster) -> ServerResult<Vec<Request<u64>>> {
        let mut requests = vec![];
        let mut failure = None;

        loop {
            let writes = cluster.take_writes();

            if writes.is_empty() {
                return failure.map_or(Ok(requests), Err);
            }

            for write in writes {
                let result = cluster.storage.write(&write);
                requests.extend(cluster.applied(&write, &result));

                if let Err(e) = result
                    && failure.is_none()
                {
                    failure = Some(e);
                }
            }
        }
    }

    fn serve(cluster: &mut TestCluster, request: &Request<u64>) -> ResponseType {
        answer(cluster, request).result
    }

    // WHY: the same order of the writes and the reply as the writer of the cluster.
    fn answer(cluster: &mut TestCluster, request: &Request<u64>) -> Response {
        loop {
            let step = cluster.request(request);
            let mut failure = None;
            run_writes(
                &step.writes,
                |write, run| {
                    let result = if run {
                        cluster.storage.write(write)
                    } else {
                        Err(skipped_write())
                    };
                    cluster.applied(write, &result);
                    if run { result } else { Ok(()) }
                },
                |e| failure = e,
            );

            match (step.reply, failure) {
                (_, Some(e)) => return Response::commit_error(request, e),
                (Some(reply), None) => return reply,
                (None, None) => {}
            }
        }
    }

    mod cluster {
        use super::*;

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
        fn cluster_crash_anywhere_should_keep_election_safety() {
            explore(|| CRASHES, 3, 200, 5000, 1000);
        }

        #[test]
        fn cluster_single_node_should_lead_and_commit_alone() {
            let mut cluster = node(0, 1, MemStorage::default());

            assert!(matches!(cluster.state, ClusterState::Leader));
            assert_eq!(cluster.term, 1);
            assert!(append(&mut cluster, 9, None).unwrap().is_empty());
            assert_eq!(cluster.storage.commit, 1);
            assert_eq!(committed_data(&cluster), vec![9]);
        }

        #[test]
        fn cluster_elected_leader_should_replicate_commit_and_apply() {
            let mut leader = leader(0, 3, 1, MemStorage::default());
            let requests = append(&mut leader, 5, None).unwrap();
            assert_eq!(requests.len(), 2);

            let mut follower = node(1, 3, MemStorage::default());
            let response = answer(&mut follower, &requests[0]);
            assert_eq!(response.result, ResponseType::OkReport(vec![]));

            let more = respond(&mut leader, &requests[0], &response).unwrap();
            assert_eq!(leader.storage.commit, 1);
            assert!(!more.is_empty());
            assert_eq!(follower.storage.commit, 0);

            let response = answer(&mut follower, &more[0]);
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
            clock().advance(ms(301));

            let a_asks_b = serve(&mut b, &pre_vote(0, 1, 4, (12, 2), 10));
            let b_asks_a = serve(&mut a, &pre_vote(1, 0, 4, (11, 3), 10));

            assert!(matches!(a_asks_b, ResponseType::LogMismatch(_)));
            assert_eq!(b_asks_a, ResponseType::Ok);
        }

        #[test]
        fn cluster_vote_should_ignore_the_commit_of_the_candidate() {
            let mut voter = node(0, 3, storage(&[(1, 1), (2, 1), (3, 1)], 3));
            clock().advance(ms(301));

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
            sim.wait(500, |s| s.is_leader(1) || s.is_leader(2)).unwrap();

            assert!(sim.is_leader(0));
            assert_eq!(sim.nodes[0].cluster.storage.abandoned, 0);

            sim.group = vec![0, 0, 0];
            sim.wait(100, |s| !s.is_leader(0)).unwrap();

            assert_eq!(sim.nodes[0].cluster.storage.abandoned, 2);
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
        fn cluster_follower_should_reject_append() {
            let mut follower = follower(1, 3, 2, 0, full_log(1));

            assert!(append(&mut follower, 7, None).is_err());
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

            fn hear(cluster: &mut TestCluster, steps: u64, answering: &[u64]) {
                for _ in 0..steps {
                    clock().advance(ms(50));

                    for request in cluster.process().unwrap_or_default() {
                        let result = if answering.contains(&request.target) {
                            ResponseType::Ok
                        } else {
                            ResponseType::Unreachable
                        };
                        respond(cluster, &request, &reply(result));
                    }
                }
            }

            #[test]
            fn append_leader_hearing_no_majority_for_the_term_timeout_should_be_service_unavailable()
             {
                // GIVEN
                let mut cluster = leader(0, 3, 1, full_log(1));
                hear(&mut cluster, 8, &[]);
                // WHEN
                let result = append(&mut cluster, 2, Some(()));
                // THEN
                assert_eq!(
                    result.err().map(|e| e.status),
                    Some(StatusCode::SERVICE_UNAVAILABLE)
                );
                // AND
                assert!(matches!(cluster.state, ClusterState::Leader));
                assert_eq!(cluster.storage.logs.len(), 1);
                assert_eq!(cluster.storage.failed_pending, 0);
            }

            #[test]
            fn append_leader_hearing_one_follower_of_three_should_append() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, full_log(1));
                hear(&mut cluster, 8, &[1]);
                // WHEN
                let result = append(&mut cluster, 2, None);
                // THEN
                assert!(result.is_ok());
                assert_eq!(cluster.storage.logs.len(), 2);
            }

            #[test]
            fn append_leader_hearing_no_majority_within_the_term_timeout_should_append() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, full_log(1));
                hear(&mut cluster, 5, &[]);
                // WHEN
                let result = append(&mut cluster, 2, None);
                // THEN
                assert!(result.is_ok());
            }

            #[test]
            fn append_leader_hearing_a_majority_again_should_append() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, full_log(1));
                hear(&mut cluster, 8, &[]);
                assert!(append(&mut cluster, 2, None).is_err());
                // WHEN
                hear(&mut cluster, 3, &[2]);
                let result = append(&mut cluster, 2, None);
                // THEN
                assert!(result.is_ok());
            }

            #[test]
            fn append_single_node_hearing_nobody_should_append() {
                // GIVEN
                let mut cluster = node(0, 1, MemStorage::default());
                cluster.state = ClusterState::Leader;
                clock().advance(ms(1000));
                // WHEN
                let result = append(&mut cluster, 1, None);
                // THEN
                assert!(result.is_ok());
            }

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

                let requests = append(&mut cluster, 3, None).unwrap();

                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0].target, 1);
                assert_eq!(sent_indices(&requests[0]), vec![3]);
                assert_eq!(requests[0].term, 2);
            }

            #[test]
            fn append_should_send_the_term_of_the_previous_entry() {
                // GIVEN
                let mut cluster = leader(0, 3, 2, storage(&[(1, 1), (2, 1)], 0));
                cluster.node_mut(1).log_index = 2;
                cluster.node_mut(1).log_term = 1;

                // WHEN
                let requests = append(&mut cluster, 3, None).unwrap();

                // THEN
                assert_eq!(requests[0].prev_log_term, 1);
            }

            #[test]
            fn append_storage_failure_should_fail_its_waiter_and_leave_the_local_state_untouched() {
                // GIVEN: a leader whose log append fails
                let mut cluster = leader(0, 3, 1, full_log(2));
                cluster.storage.fail_append = true;

                // WHEN
                let result = append(&mut cluster, 3, Some(()));

                // THEN
                assert!(result.is_err());
                assert_eq!(cluster.local().log_index, 2);
                assert!(cluster.node(1).in_flight.is_none());
                assert_eq!(cluster.storage.failed_pending, 1);

                // AND: the next append takes the index again
                cluster.storage.fail_append = false;
                append(&mut cluster, 4, None).unwrap();
                assert_eq!(
                    cluster.storage.logs.last().map(|l| (l.index, l.data)),
                    Some((3, 4))
                );
            }

            #[test]
            fn append_single_node_commit_failure_should_fail_its_waiter() {
                // GIVEN: a single node whose commit fails
                let mut cluster = node(0, 1, MemStorage::default());
                cluster.storage.fail_commit = true;

                // WHEN
                let result = append(&mut cluster, 1, Some(()));

                // THEN
                assert!(result.is_err());
                assert_eq!(cluster.storage.failed_pending, 1);
            }

            #[test]
            fn append_should_send_only_once_the_log_is_stored() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, MemStorage::default());

                // WHEN
                cluster.append(5, None).unwrap();

                // THEN
                assert_eq!(cluster.local().log_index, 0);
                assert!(cluster.node(1).in_flight.is_none());

                // AND: the stored log goes to the synced nodes
                let requests = drain(&mut cluster).unwrap();
                assert_eq!(requests.len(), 2);
                assert!(requests.iter().all(|r| sent_indices(r) == vec![1]));
            }

            #[test]
            fn append_before_the_previous_is_stored_should_take_the_next_index() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, full_log(2));

                // WHEN
                cluster.append(3, None).unwrap();
                cluster.append(4, None).unwrap();
                drain(&mut cluster).unwrap();

                // THEN
                assert_eq!(
                    cluster
                        .storage
                        .logs
                        .iter()
                        .map(|l| (l.index, l.data))
                        .collect::<Vec<_>>()[2..],
                    [(3, 3), (4, 4)]
                );
                assert_eq!(cluster.local().log_index, 4);
            }

            #[test]
            fn append_after_a_failed_one_should_fail_too_and_take_its_index_again() {
                // GIVEN: two appends reserved, the first fails to store
                let mut cluster = leader(0, 3, 1, full_log(2));
                cluster.append(3, Some(())).unwrap();
                cluster.append(4, Some(())).unwrap();
                let writes = cluster.take_writes();
                cluster.storage.fail_append = true;
                let result = cluster.storage.write(&writes[0]);
                cluster.applied(&writes[0], &result);
                cluster.storage.fail_append = false;

                // WHEN
                let result = cluster.storage.write(&writes[1]);
                cluster.applied(&writes[1], &result);

                // THEN
                assert!(result.is_err());
                assert_eq!(cluster.storage.failed_pending, 2);

                // AND
                append(&mut cluster, 5, None).unwrap();
                assert_eq!(
                    cluster.storage.logs.last().map(|l| (l.index, l.data)),
                    Some((3, 5))
                );
            }

            #[test]
            fn append_on_a_node_that_is_not_the_leader_should_report_the_cluster_not_ready() {
                let mut cluster = follower(1, 3, 2, 0, full_log(1));

                let error = cluster.append(7, Some(())).unwrap_err();

                assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(error.description, NOT_READY);
                assert_eq!(cluster.storage.log_index(), 1);
                assert!(cluster.storage.pending.is_empty());
                assert!(node(0, 3, MemStorage::default()).append(7, None).is_err());
                let mut candidate = node(0, 3, MemStorage::default());
                candidate.state = ClusterState::Candidate;
                assert!(candidate.append(7, None).is_err());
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
            fn process_leader_with_an_append_in_flight_should_keep_sending_heartbeats() {
                // GIVEN: appends to both followers that got no response yet
                let mut cluster = synced_leader();
                cluster.node_mut(1).in_flight = Some(clock().instant());
                cluster.node_mut(2).in_flight = Some(clock().instant());

                // WHEN
                clock().advance(ms(100));
                cluster.process();
                clock().advance(ms(50));
                let requests = cluster.process().unwrap_or_default();

                // THEN: the followers keep hearing their leader
                assert_eq!(requests.len(), 2);
                assert!(requests.iter().all(|r| r.is_heartbeat()));
            }

            #[test]
            fn process_leader_with_an_unanswered_heartbeat_should_send_the_next_one() {
                // GIVEN: heartbeats lost on the way, e.g. a partition that dropped them
                let mut cluster = synced_leader();
                clock().advance(ms(100));
                cluster.process();
                clock().advance(ms(50));
                let lost = cluster.process().unwrap_or_default();

                // WHEN
                clock().advance(ms(100));
                cluster.process();
                clock().advance(ms(50));
                let requests = cluster.process().unwrap_or_default();

                // THEN
                assert_eq!(lost.len(), 2);
                assert_eq!(requests.len(), 2);
                assert!(requests.iter().all(|r| r.is_heartbeat()));
            }

            #[test]
            fn process_restarted_node_should_pre_vote_without_waiting_the_term_timeout() {
                // GIVEN: a node of a cluster that elected a leader before it restarted
                let mut cluster = node(1, 3, storage(&[(1, 1)], 1));
                let early = cluster.process();
                // WHEN
                clock().advance(ms(100));
                let due = cluster.process();
                // THEN: its pre-vote cannot disrupt a leader, the informed nodes answer it
                assert!(early.is_none());
                assert!(
                    due.is_some_and(|requests| matches!(requests[0].data, RequestType::PreVote))
                );
            }

            #[test]
            fn process_restarted_node_with_an_interrupted_exec_should_pre_vote_two_terms_later() {
                // GIVEN: a node whose db may lack a committed exec, a leader forces its db on the followers
                let mut cluster = node(
                    1,
                    3,
                    MemStorage {
                        interrupted: true,
                        ..storage(&[(1, 1)], 1)
                    },
                );
                // WHEN
                let mut early = vec![];
                for _ in 0..6 {
                    clock().advance(ms(100));
                    early.push(cluster.process());
                }
                clock().advance(ms(100));
                let due = cluster.process();
                // THEN
                assert!(early.iter().all(Option::is_none));
                assert!(
                    due.is_some_and(|requests| matches!(requests[0].data, RequestType::PreVote))
                );
            }

            #[test]
            fn process_follower_should_fall_back_to_election_after_term_timeout() {
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                for _ in 0..3 {
                    clock().advance(ms(100));
                    cluster.process();
                }
                clock().advance(ms(1));

                assert!(cluster.process().is_none());
                assert!(matches!(cluster.state, ClusterState::Election));
            }

            #[test]
            fn process_election_should_campaign_when_the_election_timeout_exceeds_the_term_timeout()
            {
                // GIVEN
                let mut cluster = node(4, 5, MemStorage::default());

                // WHEN
                for _ in 0..3 {
                    clock().advance(ms(100));
                    cluster.process();
                }
                clock().advance(ms(10));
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
            fn process_follower_after_a_stall_should_not_start_an_election() {
                // GIVEN
                let mut cluster = follower(1, 3, 1, 0, full_log(1));
                cluster.process();

                // WHEN
                clock().advance(ms(3000));
                cluster.process();

                // THEN
                assert!(matches!(cluster.state, ClusterState::Follower(0)));

                // AND
                for _ in 0..3 {
                    clock().advance(ms(100));
                    cluster.process();
                }
                clock().advance(ms(1));
                cluster.process();
                assert!(matches!(cluster.state, ClusterState::Election));
            }

            #[test]
            fn process_leader_hearing_nobody_should_stay_leader_and_keep_pending() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, full_log(1));
                cluster.storage.pending = vec![2, 3];

                // WHEN
                for _ in 0..30 {
                    clock().advance(ms(100));

                    for request in cluster.process().unwrap_or_default() {
                        respond(&mut cluster, &request, &reply(ResponseType::Unreachable));
                    }
                }

                // THEN
                // WHY: an isolated leader cannot commit anyway, a new leader of a higher term replaces it.
                assert!(matches!(cluster.state, ClusterState::Leader));
                clock().advance(ms(200));
                assert!(
                    cluster
                        .process()
                        .is_some_and(|requests| requests.len() == 2)
                );

                // AND
                assert_eq!(cluster.storage.abandoned, 0);
                assert_eq!(cluster.storage.pending, vec![2, 3]);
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
            fn request_heartbeat_commit_failure_should_be_retried_by_the_next_heartbeat() {
                // GIVEN: a follower of log 1 whose commit fails
                let mut cluster = follower(1, 3, 1, 0, full_log(0));
                cluster.storage = storage(&[(1, 1)], 0);
                cluster.refresh_local_from_storage();
                cluster.storage.fail_commit = true;

                // WHEN
                let result = serve(&mut cluster, &heartbeat(0, 1, 1, (1, 1), 1));

                // THEN
                assert_eq!(result, ResponseType::OkReport(vec![]));
                assert_eq!(cluster.local().log_commit, 0);

                // AND: the next heartbeat commits it once the storage recovers
                cluster.storage.fail_commit = false;
                serve(&mut cluster, &heartbeat(0, 1, 1, (1, 1), 1));
                assert_eq!(cluster.local().log_commit, 1);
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
            fn request_append_commit_failure_should_keep_the_log_and_retry_the_commit() {
                // GIVEN: a follower whose commit fails
                let mut cluster = follower(1, 3, 1, 0, MemStorage::default());
                cluster.storage.fail_commit = true;

                // WHEN
                let result = serve(&mut cluster, &append_of(0, 1, 1, &[(1, 1)], 1));

                // THEN
                assert_eq!(result, ResponseType::OkReport(vec![]));
                assert_eq!(
                    (cluster.local().log_index, cluster.local().log_commit),
                    (1, 0)
                );

                // AND: the next heartbeat commits it once the storage recovers
                cluster.storage.fail_commit = false;
                serve(&mut cluster, &heartbeat(0, 1, 1, (1, 1), 1));
                assert_eq!(cluster.local().log_commit, 1);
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
            fn request_append_on_an_entry_of_another_term_should_mismatch() {
                // GIVEN: the follower's uncommitted entry 2 is of term 1, the leader's of term 2
                let mut cluster = follower(1, 3, 2, 0, storage(&[(1, 1), (2, 1)], 1));
                let append = Request {
                    prev_log_term: 2,
                    ..append_of(0, 1, 2, &[(3, 2)], 1)
                };

                // WHEN
                let result = serve(&mut cluster, &append);

                // THEN
                assert_eq!(result, mismatch_of((2, 3), (1, 2), (1, 3)));
                let stored: Vec<(u64, u64)> = cluster
                    .storage
                    .logs
                    .iter()
                    .map(|l| (l.index, l.term))
                    .collect();
                assert_eq!(stored, vec![(1, 1), (2, 1)]);
            }

            #[test]
            fn request_append_on_a_committed_entry_should_not_check_its_term() {
                // GIVEN
                let mut cluster = follower(1, 3, 2, 0, storage(&[(1, 1), (2, 1)], 2));
                let append = Request {
                    prev_log_term: 0,
                    ..append_of(0, 1, 2, &[(3, 2)], 2)
                };

                // WHEN
                let result = serve(&mut cluster, &append);

                // THEN
                assert_eq!(result, ResponseType::OkReport(vec![]));
                assert_eq!(cluster.local().log_index, 3);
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
            fn request_pre_vote_on_a_restarted_node_that_has_not_heard_a_leader_should_answer_uninformed()
             {
                // GIVEN
                let mut restarted = node(1, 3, storage(&[(1, 1)], 1));
                // WHEN
                let result = serve(&mut restarted, &pre_vote(0, 1, 2, (1, 1), 1));
                // THEN
                assert_eq!(result, ResponseType::Uninformed);
            }

            #[test]
            fn request_pre_vote_on_a_restarted_node_past_the_term_timeout_should_be_granted() {
                // GIVEN
                let mut restarted = node(1, 3, storage(&[(1, 1)], 1));
                clock().advance(ms(301));
                // WHEN
                let result = serve(&mut restarted, &pre_vote(0, 1, 2, (1, 1), 1));
                // THEN
                assert_eq!(result, ResponseType::Ok);
            }

            #[test]
            fn request_pre_vote_on_a_restarted_node_that_heard_the_leader_should_be_refused() {
                // GIVEN
                let mut restarted = node(1, 3, storage(&[(1, 1)], 1));
                serve(&mut restarted, &heartbeat(0, 1, 1, (1, 1), 1));
                // WHEN
                let result = serve(&mut restarted, &pre_vote(2, 1, 2, (1, 1), 1));
                // THEN
                assert!(matches!(result, ResponseType::LeaderMismatch(_)));
            }

            #[test]
            fn request_pre_vote_on_a_new_node_should_be_granted() {
                // GIVEN
                let mut fresh = node(1, 3, MemStorage::default());
                // WHEN
                let result = serve(&mut fresh, &pre_vote(0, 1, 1, (0, 0), 0));
                // THEN
                assert_eq!(result, ResponseType::Ok);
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
            fn request_vote_follower_with_a_leader_silent_past_the_term_timeout_should_be_granted()
            {
                // GIVEN: a follower that granted the pre-vote before its own timer moved it to an election
                let mut following = follower(2, 3, 5, 1, MemStorage::default());
                clock().advance(ms(400));
                assert_eq!(
                    serve(&mut following, &pre_vote(0, 2, 6, (0, 0), 0)),
                    ResponseType::Ok
                );

                // WHEN
                let response = serve(&mut following, &vote(0, 2, 6, (0, 0), 0));

                // THEN
                assert_eq!(response, ResponseType::Ok);
                assert_eq!(following.term, 6);
            }

            #[test]
            fn request_vote_should_let_a_candidate_yield_to_a_higher_term() {
                let mut candidate = node(1, 3, MemStorage::default());
                candidate.election();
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
            fn response_heartbeat_log_mismatch_with_an_append_in_flight_should_wait_for_the_append()
            {
                // GIVEN: a heartbeat that overtook the append of the entry it announces
                let mut cluster = synced_leader();
                let appends = append(&mut cluster, 6, None).unwrap();
                let beat = heartbeat(0, 1, 1, (6, 1), 5);

                // WHEN
                let requests = respond(
                    &mut cluster,
                    &beat,
                    &reply(mismatch_of((5, 6), (1, 1), (5, 5))),
                );

                // THEN
                assert_eq!(appends.len(), 2);
                assert!(requests.is_none());
                assert!(cluster.node(1).in_flight.is_some());
            }

            #[test]
            fn response_heartbeat_log_mismatch_with_an_append_pending_within_the_term_timeout_should_wait_for_the_append()
             {
                // GIVEN: a follower slower to store the append than the heartbeat timeout
                let mut cluster = synced_leader();
                append(&mut cluster, 6, None).unwrap();
                clock().advance(ms(250));
                let beat = heartbeat(0, 1, 1, (6, 1), 5);

                // WHEN
                let requests = respond(
                    &mut cluster,
                    &beat,
                    &reply(mismatch_of((5, 6), (1, 1), (5, 5))),
                );

                // THEN
                assert!(requests.is_none());
                assert!(cluster.node(1).in_flight.is_some());
            }

            #[test]
            fn response_heartbeat_log_mismatch_with_an_append_pending_past_the_term_timeout_should_send_it_again()
             {
                // GIVEN: an append lost on the way, the heartbeats get through again
                let mut cluster = synced_leader();
                append(&mut cluster, 6, None).unwrap();
                clock().advance(ms(350));
                let beat = heartbeat(0, 1, 1, (6, 1), 5);

                // WHEN
                let requests = respond(
                    &mut cluster,
                    &beat,
                    &reply(mismatch_of((5, 6), (1, 1), (5, 5))),
                )
                .unwrap();

                // THEN
                assert!(
                    requests
                        .iter()
                        .any(|r| r.target == 1 && sent_indices(r) == vec![6])
                );
                assert_eq!(cluster.node(1).in_flight, Some(clock().instant()));
            }

            #[test]
            fn response_heartbeat_log_mismatch_after_a_sent_again_append_should_wait_twice_as_long()
            {
                // GIVEN: an append sent again after the first was lost
                let mut cluster = synced_leader();
                append(&mut cluster, 6, None).unwrap();
                clock().advance(ms(350));
                let beat = heartbeat(0, 1, 1, (6, 1), 5);
                let mismatch = reply(mismatch_of((5, 6), (1, 1), (5, 5)));
                respond(&mut cluster, &beat, &mismatch);
                clock().advance(ms(350));

                // WHEN
                let waited = respond(&mut cluster, &beat, &mismatch);
                clock().advance(ms(300));
                let sent = respond(&mut cluster, &beat, &mismatch).unwrap();

                // THEN
                assert!(waited.is_none());

                // AND: the third append goes out after twice the term timeout
                assert!(
                    sent.iter()
                        .any(|r| r.target == 1 && sent_indices(r) == vec![6])
                );
            }

            #[test]
            fn response_append_ok_after_a_sent_again_append_should_wait_the_term_timeout_again() {
                // GIVEN: an append sent again and then stored
                let mut cluster = synced_leader();
                append(&mut cluster, 6, None).unwrap();
                clock().advance(ms(350));
                let beat = heartbeat(0, 1, 1, (6, 1), 5);
                let mismatch = reply(mismatch_of((5, 6), (1, 1), (5, 5)));
                let again = respond(&mut cluster, &beat, &mismatch).unwrap();
                let stored = again
                    .into_iter()
                    .find(|r| r.target == 1 && sent_indices(r) == vec![6])
                    .unwrap();
                respond(&mut cluster, &stored, &reply(ResponseType::Ok));
                append(&mut cluster, 7, None).unwrap();
                clock().advance(ms(350));
                let beat = heartbeat(0, 1, 1, (7, 1), 6);

                // WHEN
                let requests = respond(
                    &mut cluster,
                    &beat,
                    &reply(mismatch_of((6, 7), (1, 1), (6, 6))),
                )
                .unwrap();

                // THEN
                assert!(
                    requests
                        .iter()
                        .any(|r| r.target == 1 && sent_indices(r) == vec![7])
                );
            }

            #[test]
            fn response_heartbeat_ok_with_an_append_in_flight_should_not_send_it_again() {
                // GIVEN: a heartbeat sent before the append of a new entry
                let mut cluster = synced_leader();
                let beat = heartbeat(0, 1, 1, (5, 1), 5);
                let appends = append(&mut cluster, 6, None).unwrap();

                // WHEN
                let requests = respond(&mut cluster, &beat, &reply(ResponseType::Ok));

                // THEN
                assert_eq!(appends.len(), 2);
                assert!(requests.is_none_or(|r| r.iter().all(|r| sent_indices(r).is_empty())));
            }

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
                candidate.election();
                candidate.election();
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
                let votes = cluster.election();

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
                let votes = cluster.election();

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
                let votes = cluster.election();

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

            fn resync_dbs_sent(cluster: &mut TestCluster) -> Vec<Vec<(String, String)>> {
                resync_dbs_requests(cluster)
                    .into_iter()
                    .filter_map(|r| match r.data {
                        RequestType::ResyncDbs(dbs) => Some(dbs),
                        _ => None,
                    })
                    .collect()
            }

            fn resync_dbs_requests(cluster: &mut TestCluster) -> Vec<Request<u64>> {
                cluster
                    .heartbeat_to(1)
                    .into_iter()
                    .filter(|r| matches!(r.data, RequestType::ResyncDbs(_)))
                    .collect()
            }

            fn answer_resync_dbs(cluster: &mut TestCluster) {
                for request in resync_dbs_requests(cluster) {
                    respond(cluster, &request, &Response::new(1, ResponseType::Ok));
                }
            }

            #[test]
            fn response_leader_failure_should_resync_its_dbs_on_the_follower_once() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                cluster.storage.resolve_result = vec![db("a")];
                let mut sent_dbs = Vec::new();

                // WHEN
                for _ in 0..5 {
                    let sent = heartbeat(0, 1, 1, (5, 1), 5);
                    respond(&mut cluster, &sent, &report(vec![], 5));
                    sent_dbs.extend(resync_dbs_sent(&mut cluster));
                }

                // THEN
                assert_eq!(sent_dbs, vec![vec![db("a")]]);
                assert!(!cluster.node(1).force_resync);
                assert!(cluster.take_pulls().is_empty());
            }

            #[test]
            fn response_leader_failure_should_let_the_watermark_advance_after_the_resync() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                cluster.storage.resolve_result = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                respond(&mut cluster, &sent, &report(vec![], 5));
                let before = cluster.node(1).exec_reconciled;
                resync_dbs_sent(&mut cluster);

                // WHEN
                respond(&mut cluster, &sent, &report(vec![], 5));

                // THEN
                assert_eq!(before, 0);
                assert_eq!(cluster.node(1).exec_reconciled, 5);
            }

            #[test]
            fn response_second_leader_failure_after_a_resync_should_resync_it_again() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                cluster.storage.resolve_result = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                respond(&mut cluster, &sent, &report(vec![], 5));
                answer_resync_dbs(&mut cluster);
                respond(&mut cluster, &sent, &report(vec![], 5));
                cluster.storage.failed = vec![4, 7];
                cluster.storage.executed = Some(8);
                cluster.node_mut(1).log_commit = 8;

                // WHEN
                let sent = heartbeat(0, 1, 1, (5, 1), 8);
                respond(&mut cluster, &sent, &report(vec![], 8));

                // THEN
                assert_eq!(resync_dbs_sent(&mut cluster), vec![vec![db("a")]]);
            }

            #[test]
            fn response_leader_failure_on_a_db_still_resyncing_should_wait_for_the_resync() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                cluster.storage.resolve_result = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                respond(&mut cluster, &sent, &report(vec![], 5));
                let in_flight = resync_dbs_requests(&mut cluster);
                respond(&mut cluster, &sent, &report(vec![], 5));
                cluster.storage.failed = vec![4, 7];
                cluster.storage.executed = Some(8);
                cluster.node_mut(1).log_commit = 8;
                let sent = heartbeat(0, 1, 1, (5, 1), 8);
                respond(&mut cluster, &sent, &report(vec![], 8));
                let while_in_flight = resync_dbs_sent(&mut cluster);
                let watermark = cluster.node(1).exec_reconciled;

                // WHEN
                for request in &in_flight {
                    respond(&mut cluster, request, &Response::new(1, ResponseType::Ok));
                }
                respond(&mut cluster, &sent, &report(vec![], 8));

                // THEN
                assert!(while_in_flight.is_empty());
                assert_eq!(watermark, 5);

                // AND
                assert_eq!(resync_dbs_sent(&mut cluster), vec![vec![db("a")]]);
            }

            #[test]
            fn response_leader_failure_completing_during_the_report_should_be_compared() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.executed = Some(4);
                cluster.storage.late_failure = Some(5);
                cluster.storage.resolve_result = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                // WHEN
                respond(&mut cluster, &sent, &report(vec![], 5));
                respond(&mut cluster, &sent, &report(vec![], 5));

                // THEN
                assert_eq!(resync_dbs_sent(&mut cluster), vec![vec![db("a")]]);
            }

            #[test]
            fn response_interrupted_leader_log_should_pull_its_dbs_from_the_follower() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                cluster.storage.interrupted = true;
                cluster.storage.resolve_result = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                // WHEN
                respond(&mut cluster, &sent, &report(vec![], 5));

                // THEN
                assert_eq!(cluster.take_pulls(), vec![(1, vec![db("a")])]);
                assert!(resync_dbs_sent(&mut cluster).is_empty());
                assert!(!cluster.node(1).force_resync);
                assert_eq!(cluster.node(1).exec_reconciled, 0);
            }

            #[test]
            fn response_interrupted_leader_log_should_be_pulled_again_only_after_a_term_timeout() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                cluster.storage.interrupted = true;
                cluster.storage.resolve_result = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                respond(&mut cluster, &sent, &report(vec![], 5));
                cluster.take_pulls();

                // WHEN
                respond(&mut cluster, &sent, &report(vec![], 5));
                let immediately = cluster.take_pulls();
                clock().advance(ms(301));
                respond(&mut cluster, &sent, &report(vec![], 5));

                // THEN
                assert!(immediately.is_empty());
                assert_eq!(cluster.take_pulls(), vec![(1, vec![db("a")])]);
            }

            #[test]
            fn response_interrupted_leader_log_pulled_should_let_the_watermark_advance() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.storage.failed = vec![4];
                cluster.storage.interrupted = true;
                cluster.storage.resolve_result = vec![db("a")];
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                respond(&mut cluster, &sent, &report(vec![], 5));
                cluster.storage.failed.clear();

                // WHEN
                respond(&mut cluster, &sent, &report(vec![], 5));

                // THEN
                assert_eq!(cluster.node(1).exec_reconciled, 5);
            }

            #[test]
            fn response_failed_resync_should_hold_the_watermark_for_a_term_timeout() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.node_mut(1).exec_reconciled = 3;
                cluster.node_mut(1).force_resync = true;
                let sent = heartbeat(0, 1, 1, (5, 1), 5);
                let resync = cluster.heartbeat_to(1).remove(1);
                respond(
                    &mut cluster,
                    &resync,
                    &Response::new(1, ResponseType::Unreachable),
                );

                // WHEN
                respond(&mut cluster, &sent, &report(vec![], 5));
                let immediately = cluster.node(1).exec_reconciled;
                clock().advance(ms(301));
                respond(&mut cluster, &sent, &report(vec![], 5));

                // THEN
                assert!(matches!(resync.data, RequestType::Resync));
                assert_eq!(immediately, 0);

                // AND
                assert_eq!(cluster.node(1).exec_reconciled, 5);
            }

            #[test]
            fn response_answered_resync_should_not_back_off() {
                // GIVEN
                let mut cluster = synced_leader();
                cluster.node_mut(1).force_resync = true;
                let resync = cluster.heartbeat_to(1).remove(1);

                // WHEN
                respond(&mut cluster, &resync, &Response::new(1, ResponseType::Ok));

                // THEN
                assert!(cluster.node(1).resync_retry.is_none());
            }

            #[test]
            fn response_pre_vote_uninformed_on_a_restarted_node_should_not_campaign() {
                // GIVEN: two nodes that restarted together, neither heard the leader yet
                let mut restarted = node(0, 3, storage(&[(1, 1)], 1));
                let pre = restarted.pre_election();
                // WHEN
                let votes = respond(
                    &mut restarted,
                    &pre[0],
                    &Response::new(1, ResponseType::Uninformed),
                );
                // THEN
                assert!(votes.is_none());
                assert!(matches!(restarted.state, ClusterState::Election));
                assert_eq!(restarted.storage.term_writes, 0);
            }

            #[test]
            fn response_pre_vote_ok_on_a_restarted_node_should_campaign() {
                // GIVEN
                let mut restarted = node(0, 3, storage(&[(1, 1)], 1));
                let pre = restarted.pre_election();
                // WHEN
                let votes = respond(&mut restarted, &pre[0], &Response::new(1, ResponseType::Ok));
                // THEN
                assert!(matches!(restarted.state, ClusterState::Candidate));
                assert!(votes.is_some_and(|votes| matches!(votes[0].data, RequestType::Vote)));
            }

            #[test]
            fn response_pre_vote_uninformed_on_a_node_past_the_term_timeout_should_campaign() {
                // GIVEN
                let mut restarted = node(0, 3, storage(&[(1, 1)], 1));
                clock().advance(ms(301));
                let pre = restarted.pre_election();
                // WHEN
                let votes = respond(
                    &mut restarted,
                    &pre[0],
                    &Response::new(1, ResponseType::Uninformed),
                );
                // THEN
                assert!(matches!(restarted.state, ClusterState::Candidate));
                assert!(votes.is_some_and(|votes| matches!(votes[0].data, RequestType::Vote)));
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
                let votes = cluster.election();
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
                let votes = cluster.election();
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
                cluster.node_mut(1).log_index = 3;
                cluster.node_mut(1).log_commit = 3;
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
                cluster.node_mut(1).log_index = 0;
                cluster.node_mut(1).log_term = 0;
                cluster.node_mut(1).log_commit = 0;
                let sent = heartbeat(0, 1, 1, (0, 0), 0);

                let requests = respond(&mut cluster, &sent, &Response::new(1, ResponseType::Ok));

                assert!(requests.is_none());
                assert!(cluster.node(1).force_resync);
            }

            #[test]
            fn response_ok_with_lagging_commit_should_send_a_heartbeat() {
                let mut cluster = synced_leader();
                cluster.node_mut(1).log_commit = 2;
                let sent = heartbeat(0, 1, 1, (5, 1), 2);

                let requests = respond(&mut cluster, &sent, &Response::new(1, ResponseType::Ok));

                let requests = requests.unwrap();
                assert!(requests[0].is_heartbeat());
            }

            #[test]
            fn response_ok_of_a_node_behind_should_send_the_term_of_the_entry_before_the_append() {
                // GIVEN
                let mut cluster = leader(0, 3, 2, storage(&[(1, 1), (2, 1), (3, 2)], 3));
                cluster.node_mut(1).log_index = 1;
                cluster.node_mut(1).log_term = 1;
                cluster.node_mut(1).log_commit = 1;
                let sent = heartbeat(0, 1, 2, (1, 1), 1);

                // WHEN
                let requests = respond(&mut cluster, &sent, &report(vec![], 1)).unwrap();

                // THEN
                let append = requests.iter().find(|r| r.is_append()).unwrap();
                assert_eq!(append.prev_log_term, 1);
                assert!(matches!(&append.data, RequestType::Append(logs) if logs[0].index == 2));
            }

            #[test]
            fn response_ok_of_an_older_heartbeat_should_not_move_the_node_back() {
                // GIVEN: the append of log 6 was answered before the heartbeat sent ahead of it
                let mut cluster = leader(0, 3, 1, full_log(6));
                cluster.node_mut(1).log_index = 6;
                cluster.node_mut(1).log_term = 1;
                cluster.node_mut(1).log_commit = 6;
                let older = heartbeat(0, 1, 1, (5, 1), 5);

                // WHEN
                let requests = respond(&mut cluster, &older, &report(vec![], 5));

                // THEN
                assert_eq!(cluster.node(1).log_index, 6);
                assert_eq!(cluster.node(1).log_commit, 6);
                assert!(requests.unwrap_or_default().iter().all(|r| !r.is_append()));
            }

            #[test]
            fn response_quorum_ack_should_commit_and_prune() {
                let mut cluster = leader(0, 3, 1, storage(&[(1, 1), (2, 1), (3, 1)], 0));
                cluster.storage.executed = Some(3);
                cluster.node_mut(1).log_commit = 2;
                cluster.node_mut(2).log_commit = 2;
                cluster.node_mut(2).exec_reconciled = 2;
                let sent = append_of(0, 1, 1, &[(3, 1)], 2);

                let requests = respond(&mut cluster, &sent, &report(vec![], 3)).unwrap();

                assert_eq!(cluster.storage.commit, 3);
                assert_eq!(cluster.storage.prune_index, 1);
                assert!(requests.iter().any(|r| r.target == 2));
            }

            #[test]
            fn response_quorum_ack_should_not_prune_a_log_whose_execution_is_not_compared() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, storage(&[(1, 1), (2, 1), (3, 1)], 0));
                cluster.storage.executed = Some(3);
                cluster.node_mut(1).log_commit = 2;
                cluster.node_mut(2).log_commit = 2;
                cluster.node_mut(2).exec_reconciled = 2;
                let sent = append_of(0, 1, 1, &[(3, 1)], 2);

                // WHEN
                respond(&mut cluster, &sent, &report(vec![], 1));

                // THEN
                assert_eq!(cluster.storage.commit, 3);
                assert_eq!(cluster.storage.prune_index, 0);
            }

            #[test]
            fn response_quorum_ack_should_commit_and_prune_only_once_stored() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, storage(&[(1, 1), (2, 1), (3, 1)], 0));
                cluster.storage.executed = Some(3);
                cluster.node_mut(1).log_commit = 2;
                cluster.node_mut(2).log_commit = 2;
                cluster.node_mut(2).exec_reconciled = 2;
                let sent = append_of(0, 1, 1, &[(3, 1)], 2);

                // WHEN
                let requests = cluster.response(&sent, &report(vec![], 3)).unwrap();

                // THEN
                assert_eq!(cluster.storage.commit, 0);
                assert_eq!(cluster.storage.prune_index, 0);
                assert!(
                    requests
                        .unwrap_or_default()
                        .iter()
                        .all(|r| r.log_commit < 3)
                );

                // AND: the commit goes out once the writer stored it
                let requests = drain(&mut cluster).unwrap();
                assert_eq!(cluster.storage.commit, 3);
                assert_eq!(cluster.storage.prune_index, 1);
                assert!(requests.iter().any(|r| r.target == 2 && r.log_commit == 3));
            }

            #[test]
            fn response_failed_commit_should_be_written_again_by_the_next_ack() {
                // GIVEN
                let mut cluster = leader(0, 3, 1, storage(&[(1, 1)], 0));
                cluster.storage.fail_commit = true;
                let sent = append_of(0, 1, 1, &[(1, 1)], 0);
                respond(&mut cluster, &sent, &Response::new(1, ResponseType::Ok));
                cluster.storage.fail_commit = false;

                // WHEN
                respond(&mut cluster, &sent, &Response::new(1, ResponseType::Ok));

                // THEN
                assert_eq!(cluster.storage.commit, 1);
                assert_eq!(cluster.local().log_commit, 1);
            }

            #[test]
            fn response_pre_vote_majority_should_ask_for_votes_only_once_the_term_is_stored() {
                // GIVEN
                let mut cluster = node(0, 3, MemStorage::default());
                let pre = cluster.pre_election();

                // WHEN
                let votes = cluster
                    .response(&pre[0], &Response::new(1, ResponseType::Ok))
                    .unwrap();

                // THEN
                assert!(votes.is_none());
                assert_eq!(cluster.storage.term_writes, 0);
                assert!(matches!(cluster.state, ClusterState::Election));

                // AND: the votes go out once the writer stored the term
                let votes = drain(&mut cluster).unwrap();
                assert_eq!(cluster.storage.term, 1);
                assert!(matches!(cluster.state, ClusterState::Candidate));
                assert_eq!(votes.len(), 2);
                assert!(votes.iter().all(|v| matches!(v.data, RequestType::Vote)));
            }

            #[test]
            fn response_higher_term_should_store_the_term_through_the_writer() {
                // GIVEN
                let mut cluster = synced_leader();
                let sent = heartbeat(0, 1, 1, (5, 1), 5);

                // WHEN
                cluster
                    .response(&sent, &reply(term_mismatch(7, 1)))
                    .unwrap();

                // THEN
                assert_eq!(cluster.storage.term_writes, 0);
                assert!(matches!(cluster.state, ClusterState::Election));

                // AND
                drain(&mut cluster).unwrap();
                assert_eq!(cluster.storage.term, 7);
            }

            #[test]
            fn response_pre_vote_majority_with_a_held_follower_append_should_campaign_with_it() {
                // GIVEN: a follower whose append of entry 5 waits for the writer
                let mut stored = full_log(4);
                stored.term = 1;
                let mut cluster = follower(0, 3, 1, 1, stored);
                let step = cluster.request(&append_of(1, 0, 1, &[(5, 1)], 4));
                let mut queue = step.writes;
                let pre = cluster.pre_election();
                cluster.state = ClusterState::Election;

                // WHEN: it wins the pre-vote before the writer stored the entry
                let votes = cluster
                    .response(&pre[0], &Response::new(1, ResponseType::Ok))
                    .unwrap()
                    .unwrap_or_default();
                queue.extend(cluster.take_writes());
                let mut requests = votes;
                for write in queue {
                    let result = cluster.storage.write(&write);
                    requests.extend(cluster.applied(&write, &result));
                }

                // THEN: the votes ask with the entry
                assert!(!requests.is_empty());
                assert!(
                    requests
                        .iter()
                        .all(|r| matches!(r.data, RequestType::Vote) && r.log_index == 5)
                );

                // AND: the entry of the new term follows it
                respond(
                    &mut cluster,
                    &requests[0],
                    &Response::new(1, ResponseType::Ok),
                );
                assert_eq!(
                    cluster
                        .storage
                        .logs
                        .iter()
                        .rev()
                        .take(2)
                        .map(|l| (l.index, l.term))
                        .collect::<Vec<_>>(),
                    vec![(6, 2), (5, 1)]
                );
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

                assert!(cluster.response(&sent, &mismatch).is_err());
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
