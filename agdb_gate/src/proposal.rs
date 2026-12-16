use crate::Gate;
use crate::GateError;
use crate::Refusal;
use crate::TypedAction;
use crate::canonical::hash;
use crate::gate::PROPOSAL_KEY;
use crate::gate::VERSION_KEY;
use crate::node::Node;
use crate::node::json;
use crate::template::referenced_steps;
use crate::workflow::session_alias;
use agdb::DbKeyValue;
use agdb::DbType;
use agdb::QueryBuilder;
use agdb::QueryType;
use agplatform::Clock;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::collections::HashSet;

/// One step of a [`BundleDraft`]: the action and its input.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StepDraft {
    /// The step's name, unique in the bundle. Later steps refer to its
    /// output with `{steps.<name>.<field>}`.
    pub name: String,
    /// The name of the [`Action`](crate::Action).
    pub action: String,
    /// The input the action renders its request from.
    pub input: Value,
}

/// A fixed, ordered sequence of writes to propose, built by the consumer's
/// code, e.g. "create the ticket, then move it to In Progress".
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BundleDraft {
    /// What the bundle does, e.g. `investigation-start`. Apply must name
    /// it.
    pub op: String,
    /// What the bundle writes to, e.g. a project or ticket key. Apply must
    /// name it.
    pub target: String,
    /// The steps, in order.
    pub steps: Vec<StepDraft>,
    /// The event of the session's workflow taken in the write that marks
    /// the proposal done, empty for none.
    pub event: String,
    /// Why a typed step's input could not be serialized; refuses the
    /// proposal.
    #[serde(skip)]
    invalid: Vec<String>,
}

impl BundleDraft {
    /// Creates the bundle `op` on the `target` without steps.
    pub fn new(op: &str, target: &str) -> Self {
        Self {
            op: op.to_string(),
            target: target.to_string(),
            steps: Vec::new(),
            event: String::new(),
            invalid: Vec::new(),
        }
    }

    /// Takes the `event` of the session's workflow in the same write that
    /// marks the bundle done, so the bundle is done exactly when the
    /// session moved.
    pub fn with_transition(mut self, event: &str) -> Self {
        self.event = event.to_string();
        self
    }

    /// Adds the step `name` running the typed action `A` on the `input`.
    /// An input that cannot be serialized refuses the proposal with
    /// [`GateError::Invalid`].
    pub fn typed_step<A: TypedAction>(self, name: &str, input: &A::Input) -> Self {
        self.serialized_step(name, A::NAME, serde_json::to_value(input))
    }

    fn serialized_step(
        mut self,
        name: &str,
        action: &str,
        input: Result<Value, serde_json::Error>,
    ) -> Self {
        let input = input.unwrap_or_else(|error| {
            self.invalid.push(format!(
                "the input of step '{name}' cannot be stored: {error}"
            ));
            Value::Null
        });
        self.step(name, action, input)
    }

    /// Adds the step `name` running the `action` on the `input`.
    pub fn step(mut self, name: &str, action: &str, input: Value) -> Self {
        self.steps.push(StepDraft {
            name: name.to_string(),
            action: action.to_string(),
            input,
        });
        self
    }
}

/// The state of a step of a proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    /// Not sent yet.
    Pending,
    /// Being sent. A step left in this state (e.g. by a crash) is treated
    /// as unknown.
    Sending,
    /// Done, with its output.
    Done,
    /// Failed without effect; sent again when the bundle is resumed.
    Failed,
    /// Sent, but whether it took effect is not known.
    Unknown,
}

impl StepState {
    /// The name the state is stored under.
    pub fn as_str(&self) -> &'static str {
        match self {
            StepState::Pending => "pending",
            StepState::Sending => "sending",
            StepState::Done => "done",
            StepState::Failed => "failed",
            StepState::Unknown => "unknown",
        }
    }

    pub(crate) fn parse(name: &str) -> Result<Self, GateError> {
        serde_json::from_value(Value::String(name.to_string()))
            .map_err(|_| GateError::Corrupt(format!("step state '{name}'")))
    }
}

/// The state of a proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    /// Waiting for approval.
    Pending,
    /// Claimed by an apply.
    Applying,
    /// Every step is done.
    Done,
    /// A step failed or is unknown; it can be resumed after a new
    /// approval.
    Stopped,
    /// Discarded without being applied.
    Discarded,
}

impl ProposalStatus {
    /// The name the status is stored under.
    pub fn as_str(&self) -> &'static str {
        match self {
            ProposalStatus::Pending => "pending",
            ProposalStatus::Applying => "applying",
            ProposalStatus::Done => "done",
            ProposalStatus::Stopped => "stopped",
            ProposalStatus::Discarded => "discarded",
        }
    }

    fn parse(name: &str) -> Result<Self, GateError> {
        serde_json::from_value(Value::String(name.to_string()))
            .map_err(|_| GateError::Corrupt(format!("proposal status '{name}'")))
    }
}

/// A step of a [`Proposal`]: the exact request and its progress.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProposedStep {
    /// The step's name.
    pub name: String,
    /// The name of its action.
    pub action: String,
    /// The rendered request, with placeholders of earlier steps.
    pub request: Value,
    /// The remote state when it was proposed (`null` for requests with
    /// placeholders), compared again before applying.
    pub current: Value,
    /// Its state.
    pub state: StepState,
    /// Its output once done.
    pub output: Value,
    /// Why it failed or is unknown.
    pub error: Option<String>,
    /// What the gate knows about why it stopped, beyond its `error`.
    #[serde(default)]
    pub issue: Option<StepIssue>,
}

/// Why the gate stopped at a step, so [`Next`](crate::Next) never reads the
/// step's error text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepIssue {
    /// It cannot be sent as it is: applying it again fails alike.
    NotSent,
    /// Its precondition changed since the proposal was shown.
    PreconditionChanged,
    /// It is unknown and cannot be found, but an apply that lost its claim
    /// audited it as done: only a person can repair it.
    AuditedDone,
}

/// A stored bundle of exact requests waiting for approval, or applied.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Proposal {
    /// The id given by the gate.
    pub id: u64,
    /// The session it belongs to.
    pub session: u64,
    /// The bundle's operation.
    pub op: String,
    /// The bundle's target.
    pub target: String,
    /// The SHA-256 of the canonical JSON of the session, the id, the
    /// nonce, the operation, the target, the event and the steps' names,
    /// actions, requests and current states. Proposing the same content
    /// again gives a new hash.
    pub hash: String,
    /// Random, so proposals of different databases with the same history
    /// never share a hash, nor the [`ExecutionContext::idempotency_key`](crate::ExecutionContext::idempotency_key)
    /// of their steps.
    pub nonce: String,
    /// The steps.
    pub steps: Vec<ProposedStep>,
    /// The event of the session's workflow taken when it is done, empty for
    /// none.
    pub event: String,
    /// Its status.
    pub status: ProposalStatus,
    /// When it was proposed.
    pub created_at: u64,
    /// Until when it can be applied while none of its steps took effect.
    pub expires_at: u64,
    /// Who claimed it last: kept when it is done or discarded, empty once it
    /// stopped or if it was never claimed.
    pub claimed_by: String,
    /// The idempotency key of the request that claimed it last, kept when it
    /// is done or stopped so that a repeated request sends nothing.
    pub idempotency_key: String,
    /// Until when the claim is held, 0 once it stopped or if it was never
    /// claimed.
    pub lease_until: u64,
    /// The id of the last claim, unique to the apply that took it: kept when
    /// it is done or discarded, 0 once it stopped or if it was never claimed.
    pub claim: u64,
    /// Incremented by every write, for compare-and-set updates.
    pub version: u64,
    /// The number of audit entries written while holding the claim; an
    /// apply that lost its claim while sending audits its step on its own.
    pub audits: u64,
}

impl ProposedStep {
    /// The step's output read as `T`, e.g. the output type of its
    /// [`TypedAction`].
    ///
    /// # Errors
    ///
    /// [`GateError::Invalid`] if the step is not done or its output is not
    /// a `T`.
    pub fn output_as<T: DeserializeOwned>(&self) -> Result<T, GateError> {
        if self.state != StepState::Done {
            return Err(GateError::Invalid(format!(
                "step '{}' is not done",
                self.name
            )));
        }

        T::deserialize(&self.output).map_err(|error| {
            GateError::Invalid(format!("the output of step '{}': {error}", self.name))
        })
    }
}

/// 16 bytes from the operating system's random source, in lower case hex.
/// Not a secret: it only keeps apart proposals that would otherwise hash
/// alike.
// WHY: agplatform has no random source; the nonce only needs to differ
// between databases, so it is read from the system directly.
fn nonce() -> Result<String, GateError> {
    hex(
        ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new())
            .map(|random| random.expose()),
    )
}

fn hex(random: Result<[u8; 16], ring::error::Unspecified>) -> Result<String, GateError> {
    let bytes = random.or(Err(GateError::Invalid(
        "the system has no random source".to_string(),
    )))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A [`Proposal`] as stored, with its steps as JSON.
#[derive(DbType)]
struct StoredProposal {
    // WHY: the key of the proposal index, `PROPOSAL_KEY`.
    #[agdb(rename = "gate_hash")]
    hash: String,
    nonce: String,
    id: u64,
    session: u64,
    op: String,
    target: String,
    steps: String,
    event: String,
    status: String,
    created_at: u64,
    expires_at: u64,
    claimed_by: String,
    idempotency_key: String,
    lease_until: u64,
    claim: u64,
    version: u64,
    audits: u64,
}

impl Proposal {
    fn values(&self) -> Vec<DbKeyValue> {
        StoredProposal {
            hash: self.hash.clone(),
            nonce: self.nonce.clone(),
            id: self.id,
            session: self.session,
            op: self.op.clone(),
            target: self.target.clone(),
            steps: json!(self.steps).to_string(),
            event: self.event.clone(),
            status: self.status.as_str().to_string(),
            created_at: self.created_at,
            expires_at: self.expires_at,
            claimed_by: self.claimed_by.clone(),
            idempotency_key: self.idempotency_key.clone(),
            lease_until: self.lease_until,
            claim: self.claim,
            version: self.version,
            audits: self.audits,
        }
        .to_db_values()
    }

    fn from_node(node: &Node) -> Result<Self, GateError> {
        let stored: StoredProposal = node.record()?;
        Ok(Self {
            id: stored.id,
            session: stored.session,
            op: stored.op,
            target: stored.target,
            hash: stored.hash,
            nonce: stored.nonce,
            steps: json("steps", &stored.steps)?,
            event: stored.event,
            status: ProposalStatus::parse(&stored.status)?,
            created_at: stored.created_at,
            expires_at: stored.expires_at,
            claimed_by: stored.claimed_by,
            idempotency_key: stored.idempotency_key,
            lease_until: stored.lease_until,
            claim: stored.claim,
            version: stored.version,
            audits: stored.audits,
        })
    }

    pub(crate) fn content_hash(&self) -> String {
        let steps: Vec<Value> = self
            .steps
            .iter()
            .map(|step| {
                json!({
                    "name": step.name,
                    "action": step.action,
                    "request": step.request,
                    "current": step.current,
                })
            })
            .collect();
        hash(&json!({
            "session": self.session,
            "proposal": self.id,
            "nonce": self.nonce,
            "op": self.op,
            "target": self.target,
            "event": self.event,
            "steps": steps,
        }))
    }

    pub(crate) fn has_possible_effects(&self) -> bool {
        self.steps.iter().any(|step| {
            matches!(
                step.state,
                StepState::Done | StepState::Unknown | StepState::Sending
            )
        })
    }

    pub(crate) fn outputs(&self) -> HashMap<String, Value> {
        self.steps
            .iter()
            .filter(|step| step.state == StepState::Done)
            .map(|step| (step.name.clone(), step.output.clone()))
            .collect()
    }

    pub(crate) fn release(&mut self, status: ProposalStatus) {
        self.status = status;
        self.claimed_by.clear();
        self.lease_until = 0;
        self.claim = 0;
    }
}

pub(crate) fn proposal_alias(id: u64) -> String {
    format!("gate:proposal:{id}")
}

impl<C: Clock> Gate<C> {
    /// Renders and stores the `bundle` for the session `session` as a
    /// proposal to approve. Nothing is sent: the actions only render their
    /// requests and read the current state.
    ///
    /// # Errors
    ///
    /// Fails if the session or an action does not exist, the bundle has no
    /// steps or repeats a name, a placeholder refers to a step that is not
    /// an earlier one, an action fails to render, or the session cannot take
    /// the bundle's event. Fails with [`GateError::Invalid`] if the system
    /// has no random source for the proposal's nonce.
    pub async fn propose(&self, session: u64, bundle: &BundleDraft) -> Result<Proposal, GateError> {
        let session = self.session(session).await?;

        if !bundle.event.is_empty() {
            self.next_session(&session, &bundle.event, None)?;
        }

        if bundle.steps.is_empty() {
            return Err(GateError::Invalid("the bundle has no steps".to_string()));
        }

        if let Some(invalid) = bundle.invalid.first() {
            return Err(GateError::Invalid(invalid.clone()));
        }

        let mut names = HashSet::new();
        let mut steps = Vec::new();

        for draft in &bundle.steps {
            let action = self.action(&draft.action)?.as_action();
            let step_error = |message| GateError::Action {
                step: draft.name.clone(),
                message,
            };
            let request = action.render(&draft.input).await.map_err(step_error)?;
            let referenced = referenced_steps(&request);

            if let Some(unknown) = referenced.iter().find(|name| !names.contains(*name)) {
                return Err(GateError::Invalid(format!(
                    "step '{}' refers to '{unknown}', which is not an earlier step",
                    draft.name
                )));
            }

            // WHY: a placeholder `{steps.<name>.<field>}` could not refer to
            // a name with these characters.
            if draft.name.is_empty() || draft.name.contains(['.', '{', '}']) {
                return Err(GateError::Invalid(format!(
                    "step '{}' must be a non-empty name without '.', '{{' or '}}'",
                    draft.name
                )));
            }

            if !names.insert(draft.name.clone()) {
                return Err(GateError::Invalid(format!(
                    "step '{}' is repeated",
                    draft.name
                )));
            }

            let current = if referenced.is_empty() {
                action.precondition(&request).await.map_err(step_error)?
            } else {
                Value::Null
            };

            steps.push(ProposedStep {
                name: draft.name.clone(),
                action: draft.action.clone(),
                request,
                current,
                state: StepState::Pending,
                output: Value::Null,
                error: None,
                issue: None,
            });
        }

        let random = nonce();
        let (id, nonce) = self
            .next_id()
            .await
            .and_then(|id| random.map(|nonce| (id, nonce)))?;
        let now = self.now();
        let mut proposal = Proposal {
            id,
            session: session.id,
            op: bundle.op.clone(),
            target: bundle.target.clone(),
            hash: String::new(),
            nonce,
            steps,
            event: bundle.event.clone(),
            status: ProposalStatus::Pending,
            created_at: now,
            expires_at: self.later(self.ttl),
            claimed_by: String::new(),
            idempotency_key: String::new(),
            lease_until: 0,
            claim: 0,
            version: 0,
            audits: 0,
        };
        proposal.hash = proposal.content_hash();

        self.store
            .exec_mut(&[
                QueryBuilder::insert()
                    .nodes()
                    .aliases(proposal_alias(id))
                    .values_uniform(proposal.values())
                    .query()
                    .into(),
                QueryBuilder::insert()
                    .edges()
                    .from(session_alias(session.id))
                    .to(proposal_alias(id))
                    .query()
                    .into(),
            ])
            .await?;

        Ok(proposal)
    }

    /// The proposal `hash`, e.g. to show it before it is applied.
    ///
    /// # Errors
    ///
    /// Fails if it does not exist or the store fails.
    pub async fn show(&self, hash: &str) -> Result<Proposal, GateError> {
        let node = self
            .find(PROPOSAL_KEY, hash.into())
            .await?
            .ok_or_else(|| GateError::NotFound(format!("proposal {hash}")))?;
        Proposal::from_node(&node)
    }

    /// Discards the proposal `hash` unless an apply holds its claim or it
    /// is done. A claim whose lease expired (e.g. its process died) does not
    /// hold it, so anyone can discard a proposal left applying; the states
    /// of its steps stay recorded, except the result of a step still being
    /// sent by that apply, which only its audit entry shows. Discarding a
    /// discarded proposal returns it unchanged. It takes no actor: who may
    /// discard is up to the caller.
    ///
    /// # Errors
    ///
    /// Refused if it is being applied, done or changed concurrently.
    pub async fn discard(&self, hash: &str) -> Result<Proposal, GateError> {
        let mut proposal = self.show(hash).await?;

        match proposal.status {
            ProposalStatus::Applying if self.now() <= proposal.lease_until => {
                return Err(Refusal::Claimed {
                    by: proposal.claimed_by,
                }
                .into());
            }
            ProposalStatus::Done => return Err(Refusal::AlreadyApplied.into()),
            ProposalStatus::Discarded => return Ok(proposal),
            _ => {}
        }

        proposal.status = ProposalStatus::Discarded;
        // WHY: the new version fences an apply that read the proposal before
        // the discard, or still runs after its lease expired, so it can
        // neither claim nor record over the discard.
        self.write(&mut proposal, vec![]).await?;
        Ok(proposal)
    }

    /// Writes the `proposal` at the next version if it is still at its
    /// version, so that every other holder of it is refused afterwards.
    pub(crate) async fn write(
        &self,
        proposal: &mut Proposal,
        extra: Vec<QueryType>,
    ) -> Result<(), GateError> {
        // WHY: an apply taking over after the lease, or a discard, may hold a
        // copy read before this write; at the same version it would pass the
        // compare-and-set and overwrite the steps recorded since.
        let expected = proposal.version;
        proposal.version += 1;
        self.write_at(proposal, expected, extra).await
    }

    /// Writes the `proposal` if the stored one is at the `expected` version.
    pub(crate) async fn write_at(
        &self,
        proposal: &Proposal,
        expected: u64,
        extra: Vec<QueryType>,
    ) -> Result<(), GateError> {
        if self
            .swap(
                PROPOSAL_KEY,
                proposal.hash.as_str().into(),
                VERSION_KEY,
                expected.into(),
                proposal.values(),
                extra,
            )
            .await?
        {
            Ok(())
        } else {
            Err(Refusal::Changed.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod hex {
        use super::*;

        #[test]
        fn hex_should_encode_the_bytes() {
            assert_eq!(hex(Ok([0xab; 16])).unwrap(), "ab".repeat(16));
        }

        #[test]
        fn hex_without_random_bytes_should_fail() {
            assert_eq!(
                hex(Err(ring::error::Unspecified)),
                Err(GateError::Invalid(
                    "the system has no random source".to_string()
                ))
            );
        }
    }
}
