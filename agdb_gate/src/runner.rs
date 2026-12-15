use crate::BoxFuture;
use crate::Gate;
use crate::GateError;
use crate::Refusal;
use crate::gate::RUN_KEY;
use crate::gate::STATE_KEY;
use crate::node::Node;
use crate::node::json;
use crate::workflow::session_alias;
use agdb::DbKeyValue;
use agdb::DbType;
use agdb::QueryBuilder;
use agplatform::Clock;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// The state of an agent run reported by a [`Runner`].
#[derive(Clone, Debug, PartialEq)]
pub enum RunStatus {
    /// Still running.
    Running,
    /// Finished with its JSON output.
    Done(Value),
    /// Failed, or lost by the runner.
    Failed(String),
}

/// Runs agents: anything that takes a prompt and inputs and eventually
/// returns JSON, e.g. a remote agent service, an agent CLI or a direct
/// model API call. The model is the runner's choice.
pub trait Runner: Send + Sync {
    /// Starts a run of the `prompt` with the `inputs`. Returns the runner's
    /// id of the run.
    fn start<'a>(
        &'a self,
        prompt: &'a str,
        inputs: &'a Value,
    ) -> BoxFuture<'a, Result<String, String>>;

    /// Reports the state of the run `run`.
    fn poll<'a>(&'a self, run: &'a str) -> BoxFuture<'a, RunStatus>;
}

/// The state of a stored [`Run`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// Not finished.
    Running,
    /// Finished with valid output.
    Done,
    /// Failed, lost or finished with invalid output.
    Failed,
}

impl RunState {
    /// The name the state is stored under.
    pub fn as_str(&self) -> &'static str {
        match self {
            RunState::Running => "running",
            RunState::Done => "done",
            RunState::Failed => "failed",
        }
    }

    fn parse(name: &str) -> Result<Self, GateError> {
        serde_json::from_value(Value::String(name.to_string()))
            .map_err(|_| GateError::Corrupt(format!("run state '{name}'")))
    }
}

/// An agent run of a session, as stored by the gate.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Run {
    /// The id given by the gate.
    pub id: u64,
    /// The session it belongs to.
    pub session: u64,
    /// The runner's id of the run.
    pub run: String,
    /// Its state.
    pub state: RunState,
    /// Its output once done.
    pub output: Value,
    /// Why it failed.
    pub error: String,
    /// When it started.
    pub started_at: u64,
    /// When it finished, 0 while running.
    pub finished_at: u64,
}

/// A [`Run`] as stored, with its output as JSON.
#[derive(DbType)]
struct StoredRun {
    // WHY: the key of the run index, `RUN_KEY`.
    #[agdb(rename = "gate_run")]
    id: u64,
    session: u64,
    run: String,
    state: String,
    output: String,
    error: String,
    started_at: u64,
    finished_at: u64,
}

impl Run {
    fn values(&self) -> Vec<DbKeyValue> {
        StoredRun {
            id: self.id,
            session: self.session,
            run: self.run.clone(),
            state: self.state.as_str().to_string(),
            output: self.output.to_string(),
            error: self.error.clone(),
            started_at: self.started_at,
            finished_at: self.finished_at,
        }
        .to_db_values()
    }

    fn from_node(node: &Node) -> Result<Self, GateError> {
        let stored: StoredRun = node.record()?;
        Ok(Self {
            id: stored.id,
            session: stored.session,
            run: stored.run,
            state: RunState::parse(&stored.state)?,
            output: json("output", &stored.output)?,
            error: stored.error,
            started_at: stored.started_at,
            finished_at: stored.finished_at,
        })
    }
}

/// Checks the output of a run is at most `max_bytes` of JSON and has the
/// shape of `T`, e.g. a consumer's findings type.
///
/// # Errors
///
/// Returns why the output is invalid.
pub fn validate_output<T: DeserializeOwned>(output: &Value, max_bytes: usize) -> Result<T, String> {
    let size = output.to_string().len();

    if size > max_bytes {
        return Err(format!(
            "the output has {size} bytes, more than {max_bytes}"
        ));
    }

    serde_json::from_value(output.clone()).map_err(|error| error.to_string())
}

fn run_alias(id: u64) -> String {
    format!("gate:run:{id}")
}

impl<C: Clock> Gate<C> {
    /// Starts a run of the `prompt` with the `inputs` on the `runner` for
    /// the session `session`, and stores it.
    ///
    /// # Errors
    ///
    /// Fails if the session does not exist, the runner fails to start or
    /// the store fails.
    pub async fn start_run(
        &self,
        session: u64,
        runner: &dyn Runner,
        prompt: &str,
        inputs: &Value,
    ) -> Result<Run, GateError> {
        let session = self.session(session).await?;
        // WHY: allocate before starting, so that a store that is already
        // failing does not start a costly run without a record. A store
        // failing later still can, and the run is then left unrecorded.
        let id = self.next_id().await?;
        let started = runner
            .start(prompt, inputs)
            .await
            .map_err(GateError::Runner)?;
        let run = Run {
            id,
            session: session.id,
            run: started,
            state: RunState::Running,
            output: Value::Null,
            error: String::new(),
            started_at: self.now(),
            finished_at: 0,
        };

        self.store
            .exec_mut(&[
                QueryBuilder::insert()
                    .nodes()
                    .aliases(run_alias(id))
                    .values_uniform(run.values())
                    .query()
                    .into(),
                QueryBuilder::insert()
                    .edges()
                    .from(session_alias(session.id))
                    .to(run_alias(id))
                    .query()
                    .into(),
            ])
            .await?;

        Ok(run)
    }

    /// The run `id`.
    ///
    /// # Errors
    ///
    /// Fails if it does not exist or the store fails.
    pub async fn run(&self, id: u64) -> Result<Run, GateError> {
        let node = self
            .find(RUN_KEY, id.into())
            .await?
            .ok_or_else(|| GateError::NotFound(format!("run {id}")))?;
        Run::from_node(&node)
    }

    /// The runs of the session `session`, oldest first.
    ///
    /// # Errors
    ///
    /// Fails if the store fails or a record cannot be read.
    pub async fn runs(&self, session: u64) -> Result<Vec<Run>, GateError> {
        let mut runs = self
            .select(
                QueryBuilder::select()
                    .search()
                    .from(session_alias(session))
                    .where_()
                    .distance(2)
                    .and()
                    .not_beyond()
                    .distance(2)
                    .and()
                    .keys([RUN_KEY])
                    .query()
                    .into(),
            )
            .await?
            .iter()
            .map(Run::from_node)
            .collect::<Result<Vec<_>, _>>()?;
        runs.sort_by_key(|run| run.id);
        Ok(runs)
    }

    /// Asks the `runner` for the state of the run `id` if it is still
    /// running, and stores the result. Output that the `check` refuses
    /// (e.g. [`validate_output`] of the consumer's type) fails the run.
    ///
    /// # Errors
    ///
    /// Fails if the run does not exist, it was finished concurrently or the
    /// store fails.
    pub async fn poll_run(
        &self,
        id: u64,
        runner: &dyn Runner,
        check: &(dyn Fn(&Value) -> Result<(), String> + Sync),
    ) -> Result<Run, GateError> {
        let run = self.run(id).await?;

        if run.state != RunState::Running {
            return Ok(run);
        }

        let (state, output, error) = match runner.poll(&run.run).await {
            RunStatus::Running => return Ok(run),
            RunStatus::Done(output) => match check(&output) {
                Ok(()) => (RunState::Done, output, String::new()),
                Err(error) => (
                    RunState::Failed,
                    Value::Null,
                    format!("invalid output: {error}"),
                ),
            },
            RunStatus::Failed(error) => (RunState::Failed, Value::Null, error),
        };
        let finished = Run {
            state,
            output,
            error,
            finished_at: self.now(),
            ..run
        };

        let values = self.unique(finished.values()).await?;

        if self
            .swap(
                RUN_KEY,
                id.into(),
                STATE_KEY,
                RunState::Running.as_str().into(),
                values,
                vec![],
            )
            .await?
        {
            Ok(finished)
        } else {
            Err(Refusal::Changed.into())
        }
    }
}
