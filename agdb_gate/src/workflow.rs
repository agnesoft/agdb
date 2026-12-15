use crate::Gate;
use crate::GateError;
use crate::Refusal;
use crate::gate::ROOT;
use crate::gate::SESSION_KEY;
use crate::gate::STATE_KEY;
use crate::gate::VERSION_KEY;
use crate::gate::WORKFLOW_KEY;
use crate::node::Node;
use crate::node::json;
use agdb::DbKeyValue;
use agdb::DbType;
use agdb::QueryBuilder;
use agdb::QueryType;
use agplatform::Clock;
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;

/// Checks a transition before it is taken, given the session and the data
/// it will have afterwards. Returns why it is refused.
pub type Guard = Arc<dyn Fn(&Session, &Value) -> Result<(), String> + Send + Sync>;

/// A transition of a [`Workflow`] from one state to another on an event.
#[derive(Clone)]
pub struct Transition {
    /// The state it leaves.
    pub from: String,
    /// The event that takes it.
    pub event: String,
    /// The state it enters.
    pub to: String,
    /// The optional check before it is taken.
    pub guard: Option<Guard>,
}

impl Transition {
    /// Creates the transition from the state `from` to `to` on the `event`.
    pub fn new(from: &str, event: &str, to: &str) -> Self {
        Self {
            from: from.to_string(),
            event: event.to_string(),
            to: to.to_string(),
            guard: None,
        }
    }

    /// Adds the `guard` checked before the transition is taken.
    pub fn with_guard(
        mut self,
        guard: impl Fn(&Session, &Value) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        self.guard = Some(Arc::new(guard));
        self
    }
}

/// A state machine defined in code: sessions of it start in its initial
/// state and move only along its transitions.
#[derive(Clone)]
pub struct Workflow {
    /// The name sessions refer to.
    pub name: String,
    /// The state of a new session.
    pub initial: String,
    /// The allowed transitions.
    pub transitions: Vec<Transition>,
}

impl Workflow {
    /// Creates the workflow `name` whose sessions start in `initial`.
    pub fn new(name: &str, initial: &str) -> Self {
        Self {
            name: name.to_string(),
            initial: initial.to_string(),
            transitions: Vec::new(),
        }
    }

    /// Adds the `transition`.
    pub fn transition(mut self, transition: Transition) -> Self {
        self.transitions.push(transition);
        self
    }

    /// The transition for the `event` in the `state`, if any.
    pub fn find(&self, state: &str, event: &str) -> Option<&Transition> {
        self.transitions
            .iter()
            .find(|t| t.from == state && t.event == event)
    }
}

/// One run of a [`Workflow`], e.g. one investigation.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Session {
    /// The id given by the gate.
    pub id: u64,
    /// The name of its workflow.
    pub workflow: String,
    /// Its current state.
    pub state: String,
    /// Who it belongs to, as the consumer identifies people.
    pub owner: String,
    /// The consumer's data, e.g. the question and the findings.
    pub data: Value,
    /// When it was created.
    pub created_at: u64,
    /// When it last changed.
    pub updated_at: u64,
    /// Incremented by every change, for compare-and-set updates.
    pub version: u64,
}

/// A [`Session`] as stored, with its data as JSON.
#[derive(DbType)]
struct StoredSession {
    // WHY: the key of the session index, `SESSION_KEY`.
    #[agdb(rename = "gate_session")]
    id: u64,
    workflow: String,
    state: String,
    owner: String,
    data: String,
    created_at: u64,
    updated_at: u64,
    version: u64,
}

impl Session {
    fn values(&self) -> Vec<DbKeyValue> {
        StoredSession {
            id: self.id,
            workflow: self.workflow.clone(),
            state: self.state.clone(),
            owner: self.owner.clone(),
            data: self.data.to_string(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            version: self.version,
        }
        .to_db_values()
    }

    fn from_node(node: &Node) -> Result<Self, GateError> {
        let stored: StoredSession = node.record()?;
        Ok(Self {
            id: stored.id,
            workflow: stored.workflow,
            state: stored.state,
            owner: stored.owner,
            data: json("data", &stored.data)?,
            created_at: stored.created_at,
            updated_at: stored.updated_at,
            version: stored.version,
        })
    }
}

pub(crate) fn session_alias(id: u64) -> String {
    format!("gate:session:{id}")
}

impl<C: Clock> Gate<C> {
    /// Creates a session of the `workflow` in its initial state.
    ///
    /// # Errors
    ///
    /// Fails if the workflow is not registered or the store fails.
    pub async fn create_session(
        &self,
        workflow: &str,
        owner: &str,
        data: Value,
    ) -> Result<Session, GateError> {
        let initial = self.workflow(workflow)?.initial.clone();
        let id = self.next_id().await?;
        let now = self.now();
        let session = Session {
            id,
            workflow: workflow.to_string(),
            state: initial,
            owner: owner.to_string(),
            data,
            created_at: now,
            updated_at: now,
            version: 1,
        };

        self.store
            .exec_mut(&[
                QueryBuilder::insert()
                    .nodes()
                    .aliases(session_alias(id))
                    .values_uniform(session.values())
                    .query()
                    .into(),
                QueryBuilder::insert()
                    .edges()
                    .from(ROOT)
                    .to(session_alias(id))
                    .query()
                    .into(),
            ])
            .await?;

        Ok(session)
    }

    /// The session `id`.
    ///
    /// # Errors
    ///
    /// Fails if it does not exist or the store fails.
    pub async fn session(&self, id: u64) -> Result<Session, GateError> {
        let node = self
            .find(SESSION_KEY, id.into())
            .await?
            .ok_or_else(|| GateError::NotFound(format!("session {id}")))?;
        Session::from_node(&node)
    }

    /// The sessions of the `workflow`, of the `state` only if given, e.g.
    /// for a poller of running sessions.
    ///
    /// # Errors
    ///
    /// Fails if the store fails or a record cannot be read.
    pub async fn sessions(
        &self,
        workflow: &str,
        state: Option<&str>,
    ) -> Result<Vec<Session>, GateError> {
        let search = QueryBuilder::select()
            .search()
            .from(ROOT)
            .where_()
            .distance(2)
            .and()
            .not_beyond()
            .distance(2)
            .and()
            .key(WORKFLOW_KEY)
            .value(workflow);
        let query = match state {
            Some(state) => search.and().key(STATE_KEY).value(state).query(),
            None => search.query(),
        };

        let mut sessions = self
            .select(query.into())
            .await?
            .iter()
            .map(Session::from_node)
            .collect::<Result<Vec<_>, _>>()?;
        sessions.sort_by_key(|session| session.id);
        Ok(sessions)
    }

    /// Takes the transition of the session `id` for the `event`, replacing
    /// its data with `data` if given. The guard of the transition sees the
    /// data the session will have.
    ///
    /// # Errors
    ///
    /// Refused if the workflow has no such transition, its guard refuses
    /// it, or the session changed concurrently.
    pub async fn transition(
        &self,
        id: u64,
        event: &str,
        data: Option<Value>,
    ) -> Result<Session, GateError> {
        let session = self.session(id).await?;
        let next = self.next_session(&session, event, data)?;
        self.update(&session, next).await
    }

    /// The `session` after the transition for the `event`, with its data
    /// replaced by `data` if given, checked against the workflow and the
    /// guard.
    pub(crate) fn next_session(
        &self,
        session: &Session,
        event: &str,
        data: Option<Value>,
    ) -> Result<Session, GateError> {
        let workflow = self.workflow(&session.workflow)?;
        let transition =
            workflow
                .find(&session.state, event)
                .ok_or_else(|| Refusal::Transition {
                    state: session.state.clone(),
                    event: event.to_string(),
                })?;
        let data = data.unwrap_or_else(|| session.data.clone());

        if let Some(guard) = &transition.guard {
            guard(session, &data).map_err(Refusal::Guard)?;
        }

        Ok(Session {
            state: transition.to.clone(),
            data,
            updated_at: self.now(),
            version: session.version + 1,
            ..session.clone()
        })
    }

    /// The compare-and-set of the `session` to `next`, to run in a batch with
    /// other writes: the batch fails if the session is no longer at its
    /// version.
    pub(crate) async fn session_swap(
        &self,
        session: &Session,
        next: &Session,
    ) -> Result<QueryType, GateError> {
        Ok(QueryBuilder::insert()
            .values(vec![self.unique(next.values()).await?])
            .search()
            .index(SESSION_KEY)
            .value(session.id)
            .where_()
            .key(VERSION_KEY)
            .value(session.version)
            .query()
            .into())
    }

    /// Replaces the data of the session `id` if it is still at `version`,
    /// without changing its state.
    ///
    /// # Errors
    ///
    /// Refused if the session changed since `version`.
    pub async fn update_session(
        &self,
        id: u64,
        version: u64,
        data: Value,
    ) -> Result<Session, GateError> {
        let session = self.session(id).await?;

        if session.version != version {
            return Err(Refusal::Changed.into());
        }

        let next = Session {
            data,
            updated_at: self.now(),
            version: version + 1,
            ..session.clone()
        };
        self.update(&session, next).await
    }

    async fn update(&self, session: &Session, next: Session) -> Result<Session, GateError> {
        let values = self.unique(next.values()).await?;

        if self
            .swap(
                SESSION_KEY,
                session.id.into(),
                VERSION_KEY,
                session.version.into(),
                values,
                vec![],
            )
            .await?
        {
            Ok(next)
        } else {
            Err(Refusal::Changed.into())
        }
    }
}
