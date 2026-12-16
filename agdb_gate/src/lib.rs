//! Human-approved agent workflows stored in an [`agdb`] database.
//!
//! The gate is the generic engine behind tools that let agents
//! investigate and draft while people approve every outward write:
//!
//! - **Workflows** ([`Workflow`], [`Session`]): state machines defined in
//!   code. Every state change is a compare-and-set in one transaction.
//! - **Approvals** ([`Gate::propose`], [`Gate::show`],
//!   [`Gate::apply`]): a fixed bundle of writes is rendered by the
//!   consumer's [`Action`]s (or [`TypedAction`]s, with their own serde
//!   types) into requests or templates, stored and hashed. Apply
//!   checks the hash, claims the proposal, re-checks the remote state
//!   and sends each pending step once, skipping those done, filling in `{steps.<name>.<field>}`
//!   placeholders from the outputs of earlier steps. Writes are never
//!   retried automatically; a write whose result was not seen is looked
//!   up. A bundle can move its session ([`BundleDraft::with_transition`])
//!   in the same write that marks it done, and [`Next::of`] sorts every
//!   result into what to do next.
//! - **Runs** ([`Runner`], [`Gate::start_run`], [`Gate::poll_run`]):
//!   agent runs that return JSON, validated before it is stored.
//! - **Audit** ([`AuditEntry`]): one record per step outcome, with hashes
//!   instead of bodies.
//! - **Stores** ([`GateStore`]): an embedded agdb file safe for several
//!   processes ([`EmbeddedStore`]), or any agdb server through the
//!   consumer's own client.
//!
//! The gate knows nothing about the systems written to: the consumer
//! supplies the actions, their scope checks and the approver.
//!
//! ```
//! use agdb_gate::*;
//! use agplatform::test_platform::test_platform;
//! use serde_json::{Value, json};
//! use std::sync::Arc;
//!
//! struct Note;
//!
//! impl Action for Note {
//!     fn name(&self) -> &str { "note" }
//!     fn render<'a>(&'a self, input: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
//!         Box::pin(async move { Ok(json!({"text": input["text"]})) })
//!     }
//!     fn precondition<'a>(&'a self, _: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
//!         Box::pin(async { Ok(json!({})) })
//!     }
//!     fn execute<'a>(&'a self, _context: &'a ExecutionContext, _: &'a Value) -> BoxFuture<'a, Outcome> {
//!         Box::pin(async { Outcome::Done(json!({"id": 1})) })
//!     }
//!     fn lookup_unknown<'a>(&'a self, _context: &'a ExecutionContext, _: &'a Value) -> BoxFuture<'a, Result<Option<Value>, String>> {
//!         Box::pin(async { Ok(None) })
//!     }
//! }
//!
//! struct Anyone;
//!
//! impl Approver for Anyone {
//!     fn approve<'a>(&'a self, _: &'a str, _: &'a Proposal) -> BoxFuture<'a, Result<(), String>> {
//!         Box::pin(async { Ok(()) })
//!     }
//! }
//!
//! # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
//! let platform = Arc::new(test_platform());
//! let store = Arc::new(EmbeddedStore::new(platform.clone(), "/gate.agdb"));
//! let gate = Gate::new(store, platform.clock.clone())
//!     .with_action(Arc::new(Note))
//!     .with_workflow(Workflow::new("notes", "open"));
//! gate.migrate().await.unwrap();
//!
//! let session = gate.create_session("notes", "alice", json!({})).await.unwrap();
//! let bundle = BundleDraft::new("add-note", "inbox").step("note", "note", json!({"text": "hi"}));
//! let proposal = gate.propose(session.id, &bundle).await.unwrap();
//!
//! let applied = gate
//!     .apply(&Apply {
//!         hash: &proposal.hash,
//!         op: "add-note",
//!         target: "inbox",
//!         actor: "alice",
//!         idempotency_key: "request-1",
//!         approver: &Anyone,
//!         confirm_not_sent_version: None,
//!     })
//!     .await
//!     .unwrap();
//!
//! assert_eq!(applied.status, ProposalStatus::Done);
//! # });
//! ```

mod action;
mod apply;
mod audit;
mod canonical;
mod error;
mod gate;
mod next;
mod node;
mod proposal;
mod runner;
mod store;
mod template;
mod workflow;

pub use action::Action;
pub use action::ExecutionContext;
pub use action::Outcome;
pub use action::TypedAction;
pub use action::ValidationError;
pub use apply::Apply;
pub use apply::Approver;
pub use audit::AuditEntry;
pub use error::GateError;
pub use error::Refusal;
pub use error::StoreError;
pub use gate::DEFAULT_LEASE;
pub use gate::DEFAULT_TTL;
pub use gate::Gate;
pub use gate::SCHEMA_VERSION;
pub use next::Next;
pub use proposal::BundleDraft;
pub use proposal::Proposal;
pub use proposal::ProposalStatus;
pub use proposal::ProposedStep;
pub use proposal::StepDraft;
pub use proposal::StepIssue;
pub use proposal::StepState;
pub use runner::Run;
pub use runner::RunState;
pub use runner::RunStatus;
pub use runner::Runner;
pub use runner::validate_output;
pub use store::EmbeddedStore;
pub use store::GateStore;
pub use template::literal;
pub use template::placeholder;
pub use workflow::Guard;
pub use workflow::Session;
pub use workflow::Transition;
pub use workflow::Workflow;

/// A boxed future that can be sent between threads, returned by the
/// gate's traits so that they can be used as trait objects.
pub use agplatform::BoxFuture;
