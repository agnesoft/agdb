#![allow(dead_code)]

use agdb::DbValue;
use agdb::QueryBuilder;
use agdb::QueryResult;
use agdb::QueryType;
use agdb_gate::Action;
use agdb_gate::Apply;
use agdb_gate::Approver;
use agdb_gate::BoxFuture;
use agdb_gate::BundleDraft;
use agdb_gate::EmbeddedStore;
use agdb_gate::ExecutionContext;
use agdb_gate::Gate;
use agdb_gate::GateError;
use agdb_gate::GateStore;
use agdb_gate::Outcome;
use agdb_gate::Proposal;
use agdb_gate::RunStatus;
use agdb_gate::Runner;
use agdb_gate::StoreError;
use agdb_gate::Transition;
use agdb_gate::ValidationError;
use agdb_gate::Workflow;
use agplatform::TestClock;
use agplatform::test_platform::TestPlatform;
use agplatform::test_platform::test_platform;
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use tokio::sync::Notify;

/// What the [`FlakyStore`] does on a given call.
#[derive(Clone)]
pub enum Fault {
    /// Fails without running the batch.
    Fail,
    /// Runs the batch, then reports a failure, as after a lost response.
    FailAfterCommit,
    /// Returns no results.
    Empty,
    /// Runs the queries first, as another process would, then the batch.
    Before(Vec<QueryType>),
    /// Delays a successful write response after the transaction commits.
    HoldCommit(Arc<Notify>, Arc<Notify>),
    /// Holds a completed read until another worker has changed the store.
    HoldRead(Arc<Notify>, Arc<Notify>),
    /// Signals the first, then waits for the second before the batch.
    Wait(Arc<Notify>, Arc<Notify>),
}

/// An embedded store that injects faults into chosen calls.
pub struct FlakyStore {
    pub inner: EmbeddedStore<TestPlatform>,
    calls: AtomicUsize,
    faults: Mutex<HashMap<usize, Fault>>,
}

impl FlakyStore {
    pub fn new(platform: Arc<TestPlatform>) -> Self {
        Self {
            inner: EmbeddedStore::new(platform, "/gate.agdb"),
            calls: AtomicUsize::new(0),
            faults: Mutex::new(HashMap::new()),
        }
    }

    /// The number of calls so far.
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// Injects the `fault` into the `nth` call from now (1 is the next).
    pub fn fault(&self, nth: usize, fault: Fault) {
        self.faults
            .lock()
            .unwrap()
            .insert(self.calls() + nth, fault);
    }

    async fn call(
        &self,
        queries: &[QueryType],
        mutable: bool,
    ) -> Result<Vec<QueryResult>, StoreError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let fault = self.faults.lock().unwrap().remove(&call);
        let run = async {
            if mutable {
                self.inner.exec_mut(queries).await
            } else {
                self.inner.exec(queries).await
            }
        };

        match fault {
            None => run.await,
            Some(Fault::Fail) => Err(StoreError::new("injected failure")),
            Some(Fault::FailAfterCommit) => {
                run.await?;
                Err(StoreError::new("injected failure after commit"))
            }
            Some(Fault::Empty) => Ok(vec![]),
            Some(Fault::Before(batch)) => {
                self.inner.exec_mut(&batch).await?;
                run.await
            }
            Some(Fault::HoldCommit(reached, resume)) => {
                assert!(mutable);
                let result = run.await?;
                reached.notify_one();
                resume.notified().await;
                Ok(result)
            }
            Some(Fault::HoldRead(reached, resume)) => {
                assert!(!mutable, "expected a read before the sending write");
                let snapshot = run.await?;
                reached.notify_one();
                resume.notified().await;
                Ok(snapshot)
            }
            Some(Fault::Wait(reached, resume)) => {
                reached.notify_one();
                resume.notified().await;
                run.await
            }
        }
    }
}

impl GateStore for FlakyStore {
    fn exec<'a>(
        &'a self,
        queries: &'a [QueryType],
    ) -> BoxFuture<'a, Result<Vec<QueryResult>, StoreError>> {
        Box::pin(self.call(queries, false))
    }

    fn exec_mut<'a>(
        &'a self,
        queries: &'a [QueryType],
    ) -> BoxFuture<'a, Result<Vec<QueryResult>, StoreError>> {
        Box::pin(self.call(queries, true))
    }
}

/// The configurable behaviour of a [`FakeAction`].
#[derive(Default)]
pub struct FakeState {
    pub render_error: Option<String>,
    pub current: Value,
    pub precondition_error: Option<String>,
    pub validation_error: Option<ValidationError>,
    pub outcomes: VecDeque<Outcome>,
    pub lookup: Option<Value>,
    pub lookup_error: bool,
    /// Never finishes sending, as a crashed process.
    pub hang: bool,
    /// Lets other tasks run before reading the precondition.
    pub yields: bool,
    /// Signals the first, then waits for the second, once, after sending.
    pub pause: Option<(Arc<Notify>, Arc<Notify>)>,
    pub contexts: Vec<ExecutionContext>,
    pub sent: Vec<Value>,
}

/// An action that records what it sends. Its request is
/// `{"action": <name>, "input": <input>}` and its default output
/// `{"key": "K-<n>", "url": "https://example.test/K-<n>"}`.
pub struct FakeAction {
    name: String,
    pub state: Mutex<FakeState>,
}

impl FakeAction {
    pub fn new(name: &str) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_string(),
            state: Mutex::new(FakeState::default()),
        })
    }

    pub fn sent(&self) -> Vec<Value> {
        self.state.lock().unwrap().sent.clone()
    }

    pub fn set(&self, f: impl FnOnce(&mut FakeState)) {
        f(&mut self.state.lock().unwrap());
    }
}

impl Action for FakeAction {
    fn name(&self) -> &str {
        &self.name
    }

    fn render<'a>(&'a self, input: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match &self.state.lock().unwrap().render_error {
                Some(error) => Err(error.clone()),
                None => Ok(json!({"action": self.name, "input": input})),
            }
        })
    }

    fn precondition<'a>(&'a self, _request: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let yields = self.state.lock().unwrap().yields;
            if yields {
                tokio::task::yield_now().await;
            }
            let state = self.state.lock().unwrap();
            match &state.precondition_error {
                Some(error) => Err(error.clone()),
                None => Ok(state.current.clone()),
            }
        })
    }

    fn validate<'a>(&'a self, _: &'a Value) -> BoxFuture<'a, Result<(), ValidationError>> {
        Box::pin(async move {
            match &self.state.lock().unwrap().validation_error {
                Some(message) => Err(message.clone()),
                None => Ok(()),
            }
        })
    }

    fn execute<'a>(
        &'a self,
        context: &'a ExecutionContext,
        request: &'a Value,
    ) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let outcome = {
                let mut state = self.state.lock().unwrap();
                state.contexts.push(context.clone());
                state.sent.push(request.clone());
                let n = state.sent.len();
                let outcome = state.outcomes.pop_front().unwrap_or_else(|| {
                    Outcome::Done(json!({
                        "key": format!("K-{n}"),
                        "url": format!("https://example.test/K-{n}"),
                    }))
                });
                ((!state.hang).then_some(outcome), state.pause.take())
            };

            if let (_, Some((sent, resume))) = &outcome {
                sent.notify_one();
                resume.notified().await;
            }

            match outcome.0 {
                Some(outcome) => outcome,
                None => std::future::pending().await,
            }
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        context: &'a ExecutionContext,
        _request: &'a Value,
    ) -> BoxFuture<'a, Result<Option<Value>, String>> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            state.contexts.push(context.clone());
            if state.lookup_error {
                Err("lookup failed".to_string())
            } else {
                Ok(state.lookup.clone())
            }
        })
    }
}

/// Approves everyone but `mallory`.
pub struct FakeApprover;

impl Approver for FakeApprover {
    fn approve<'a>(
        &'a self,
        actor: &'a str,
        _proposal: &'a Proposal,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if actor == "mallory" {
                Err("not the owner".to_string())
            } else {
                Ok(())
            }
        })
    }
}

/// A runner reporting the queued statuses, then running.
#[derive(Default)]
pub struct FakeRunner {
    pub start_error: Option<String>,
    pub statuses: Mutex<VecDeque<RunStatus>>,
    pub started: Mutex<Vec<(String, Value)>>,
}

impl FakeRunner {
    pub fn with(statuses: Vec<RunStatus>) -> Self {
        Self {
            statuses: Mutex::new(statuses.into()),
            ..Self::default()
        }
    }
}

impl Runner for FakeRunner {
    fn start<'a>(
        &'a self,
        prompt: &'a str,
        inputs: &'a Value,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            match &self.start_error {
                Some(error) => Err(error.clone()),
                None => {
                    let mut started = self.started.lock().unwrap();
                    started.push((prompt.to_string(), inputs.clone()));
                    Ok(format!("run-{}", started.len()))
                }
            }
        })
    }

    fn poll<'a>(&'a self, _run: &'a str) -> BoxFuture<'a, RunStatus> {
        Box::pin(async move {
            self.statuses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(RunStatus::Running)
        })
    }
}

pub struct Fixture {
    pub platform: Arc<TestPlatform>,
    pub store: Arc<FlakyStore>,
    pub clock: TestClock,
    pub gate: Gate<TestClock>,
    pub create: Arc<FakeAction>,
    pub update: Arc<FakeAction>,
}

pub fn workflow() -> Workflow {
    Workflow::new("investigation", "draft")
        .transition(Transition::new("draft", "start", "investigating"))
        .transition(
            Transition::new("investigating", "finish", "done").with_guard(|_session, data| {
                if data.get("findings").is_some() {
                    Ok(())
                } else {
                    Err("no findings".to_string())
                }
            }),
        )
}

/// A migrated gate with the actions `create` and `update` and the
/// workflow `investigation`.
pub async fn fixture() -> Fixture {
    let platform = Arc::new(test_platform());
    let store = Arc::new(FlakyStore::new(platform.clone()));
    let clock = TestClock::new();
    let create = FakeAction::new("create");
    let update = FakeAction::new("update");
    let gate = Gate::new(store.clone(), clock.clone())
        .with_action(create.clone())
        .with_action(update.clone())
        .with_workflow(workflow());
    gate.migrate().await.unwrap();

    Fixture {
        platform,
        store,
        clock,
        gate,
        create,
        update,
    }
}

/// Creates the ticket, then updates it with the created key.
pub fn bundle() -> BundleDraft {
    BundleDraft::new("investigation-start", "PROJ")
        .step("create", "create", json!({"summary": "Investigate"}))
        .step(
            "update",
            "update",
            json!({"key": "{steps.create.key}", "status": "In Progress"}),
        )
}

impl Fixture {
    pub async fn session(&self) -> u64 {
        self.gate
            .create_session("investigation", "alice", json!({"topic": "t"}))
            .await
            .unwrap()
            .id
    }

    pub async fn proposal(&self) -> Proposal {
        let session = self.session().await;
        self.gate.propose(session, &bundle()).await.unwrap()
    }

    /// Writes the `values` to the node whose `index` key has the `value`,
    /// as another process or a corruption would.
    pub async fn overwrite(&self, index: &str, value: DbValue, values: Vec<agdb::DbKeyValue>) {
        let batch: Vec<QueryType> = vec![
            QueryBuilder::insert()
                .values_uniform(values)
                .search()
                .index(index)
                .value(value)
                .query()
                .into(),
        ];
        self.store.inner.exec_mut(&batch).await.unwrap();
    }
}

/// Applies the `proposal` until a step hangs, then drops the apply, as a
/// process crashing while it sends.
pub async fn crash_while_sending(fixture: &Fixture, proposal: &Proposal, actor: &str, key: &str) {
    let request = apply(proposal, actor, key);
    tokio::select! {
        biased;
        _ = fixture.gate.apply(&request) => panic!("the apply should hang"),
        _ = async {} => {}
    }
}

pub fn apply<'a>(proposal: &'a Proposal, actor: &'a str, key: &'a str) -> Apply<'a> {
    Apply {
        hash: &proposal.hash,
        op: &proposal.op,
        target: &proposal.target,
        actor,
        idempotency_key: key,
        approver: &FakeApprover,
        confirm_not_sent_version: None,
    }
}

/// Runs the `scenario` once to count its store calls, then once more for
/// each call with that call failing, on a fresh fixture prepared by
/// `prepare` each time. Returns the errors of the failing runs.
pub async fn with_each_call_failing<T, P, S>(prepare: P, scenario: S) -> Vec<GateError>
where
    P: for<'a> Fn(&'a Fixture) -> BoxFuture<'a, Value>,
    S: for<'a> Fn(&'a Fixture, &'a Value) -> BoxFuture<'a, Result<T, GateError>>,
{
    let first = fixture().await;
    let state = prepare(&first).await;
    let before = first.store.calls();
    assert!(scenario(&first, &state).await.is_ok());
    let calls = first.store.calls() - before;
    let mut errors = Vec::new();

    for nth in 1..=calls {
        let fixture = fixture().await;
        let state = prepare(&fixture).await;
        fixture.store.fault(nth, Fault::Fail);
        match scenario(&fixture, &state).await {
            Ok(_) => panic!("call {nth} of {calls} failing should fail the scenario"),
            Err(error) => errors.push(error),
        }
    }

    errors
}
