//! A two-step bundle against an in-memory ticket tracker: propose it, show
//! it, approve it, see that a second approval is refused and read the
//! audit.
//!
//! cargo run -p agdb_gate --example quickstart

use agdb_gate::Apply;
use agdb_gate::Approver;
use agdb_gate::BoxFuture;
use agdb_gate::BundleDraft;
use agdb_gate::EmbeddedStore;
use agdb_gate::ExecutionContext;
use agdb_gate::Gate;
use agdb_gate::Next;
use agdb_gate::Outcome;
use agdb_gate::Proposal;
use agdb_gate::Transition;
use agdb_gate::TypedAction;
use agdb_gate::Workflow;
use agdb_gate::placeholder;
use agplatform::test_platform::test_platform;
use serde::Deserialize;
use serde::Serialize;
use std::sync::Arc;
use std::sync::Mutex;

/// A ticket of the tracker.
struct Ticket {
    operation: String,
    key: String,
    summary: String,
    label: String,
    status: String,
}

/// The remote system the actions write to, kept in memory here.
#[derive(Default)]
struct Tracker {
    tickets: Mutex<Vec<Ticket>>,
}

/// The request of [`CreateTicket`]. The label is used for preflight,
/// the operation key for deduplication and recovery.
#[derive(Serialize, Deserialize)]
struct NewTicket {
    summary: String,
    label: String,
}

/// The output of [`CreateTicket`].
#[derive(Serialize, Deserialize)]
struct Created {
    key: String,
    url: String,
}

/// Creates a ticket. Its precondition is whether a ticket with the label
/// exists, so a duplicate created after the proposal was shown refuses the
/// apply.
struct CreateTicket(Arc<Tracker>);

impl TypedAction for CreateTicket {
    const NAME: &'static str = "create-ticket";
    type Input = NewTicket;
    type Request = NewTicket;
    type Current = bool;
    type Output = Created;

    fn render(&self, input: NewTicket) -> BoxFuture<'_, Result<NewTicket, String>> {
        Box::pin(async move {
            if input.summary.is_empty() {
                return Err("a ticket needs a summary".to_string());
            }
            Ok(input)
        })
    }

    fn precondition<'a>(&'a self, request: &'a NewTicket) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let tickets = self.0.tickets.lock().unwrap();
            Ok(tickets.iter().any(|t| t.label == request.label))
        })
    }

    fn execute<'a>(
        &'a self,
        context: &'a ExecutionContext,
        request: &'a NewTicket,
    ) -> BoxFuture<'a, Outcome<Created>> {
        Box::pin(async move {
            let mut tickets = self.0.tickets.lock().unwrap();
            if let Some(ticket) = tickets
                .iter()
                .find(|t| t.operation == context.idempotency_key)
            {
                return Outcome::Done(Created {
                    key: ticket.key.clone(),
                    url: format!("https://tracker.example/{}", ticket.key),
                });
            }
            let key = format!("T-{}", tickets.len() + 1);
            tickets.push(Ticket {
                operation: context.idempotency_key.clone(),
                key: key.clone(),
                summary: request.summary.clone(),
                label: request.label.clone(),
                status: "open".to_string(),
            });
            Outcome::Done(Created {
                url: format!("https://tracker.example/{key}"),
                key,
            })
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        context: &'a ExecutionContext,
        _request: &'a NewTicket,
    ) -> BoxFuture<'a, Result<Option<Created>, String>> {
        Box::pin(async move {
            let tickets = self.0.tickets.lock().unwrap();
            Ok(tickets
                .iter()
                .find(|t| t.operation == context.idempotency_key)
                .map(|t| Created {
                    key: t.key.clone(),
                    url: format!("https://tracker.example/{}", t.key),
                }))
        })
    }
}

/// The request of [`MoveTicket`].
#[derive(Serialize, Deserialize)]
struct StatusChange {
    key: String,
    status: String,
}

/// Moves a ticket to a status.
struct MoveTicket(Arc<Tracker>);

impl TypedAction for MoveTicket {
    const NAME: &'static str = "move-ticket";
    type Input = StatusChange;
    type Request = StatusChange;
    type Current = ();
    type Output = ();

    fn render(&self, input: StatusChange) -> BoxFuture<'_, Result<StatusChange, String>> {
        Box::pin(async move { Ok(input) })
    }

    fn precondition<'a>(&'a self, _request: &'a StatusChange) -> BoxFuture<'a, Result<(), String>> {
        // WHY: not called for this bundle: its key is a placeholder, as the
        // ticket does not exist yet when the bundle is proposed.
        Box::pin(async { Ok(()) })
    }

    fn execute<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        request: &'a StatusChange,
    ) -> BoxFuture<'a, Outcome<()>> {
        Box::pin(async move {
            let mut tickets = self.0.tickets.lock().unwrap();
            match tickets.iter_mut().find(|t| t.key == request.key) {
                Some(ticket) => {
                    ticket.status = request.status.clone();
                    Outcome::Done(())
                }
                None => Outcome::Failed(format!("no ticket {}", request.key)),
            }
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        _request: &'a StatusChange,
    ) -> BoxFuture<'a, Result<Option<()>, String>> {
        Box::pin(async { Ok(None) })
    }
}

/// Lets only the owner of the session approve.
struct Owner(String);

impl Approver for Owner {
    fn approve<'a>(
        &'a self,
        actor: &'a str,
        _proposal: &'a Proposal,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if actor == self.0 {
                Ok(())
            } else {
                Err(format!("{actor} is not the owner"))
            }
        })
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tracker = Arc::new(Tracker::default());
    let platform = Arc::new(test_platform());
    let store = Arc::new(EmbeddedStore::new(platform.clone(), "/gate.agdb"));
    let gate = Gate::new(store, platform.clock.clone())
        .with_typed_action(CreateTicket(tracker.clone()))
        .with_typed_action(MoveTicket(tracker.clone()))
        .with_workflow(
            Workflow::new("investigation", "draft").transition(Transition::new(
                "draft",
                "start",
                "investigating",
            )),
        );
    gate.migrate().await?;

    let session = gate
        .create_session(
            "investigation",
            "alice",
            serde_json::json!({"topic": "slow builds"}),
        )
        .await?;
    let bundle = BundleDraft::new("investigation-start", "tracker")
        .typed_step::<CreateTicket>(
            "create",
            &NewTicket {
                summary: "Investigate: slow builds".to_string(),
                label: format!("inv-{}-create", session.id),
            },
        )
        .typed_step::<MoveTicket>(
            "start",
            &StatusChange {
                key: placeholder("create", "key"),
                status: "in progress".to_string(),
            },
        )
        .with_transition("start");

    let proposal = gate.propose(session.id, &bundle).await?;
    println!("proposal {}", proposal.hash);
    for step in &gate.show(&proposal.hash).await?.steps {
        println!("  {} {}: {}", step.name, step.action, step.request);
    }

    let request = Apply {
        hash: &proposal.hash,
        op: "investigation-start",
        target: "tracker",
        actor: "alice",
        idempotency_key: "request-1",
        approver: &Owner(session.owner.clone()),
        confirm_not_sent_version: None,
    };
    let applied = gate.apply(&request).await;
    println!("applied: {:?}", Next::of(&applied));
    println!("created: {}", applied?.steps[0].output_as::<Created>()?.url);
    for t in tracker.tickets.lock().unwrap().iter() {
        println!("ticket: {} {} ({})", t.key, t.summary, t.status);
    }
    println!("session: {}", gate.session(session.id).await?.state);

    let again = gate
        .apply(&Apply {
            idempotency_key: "request-2",
            ..request
        })
        .await;
    // WHY: another request applied it already, so there is nothing left
    // to do.
    println!(
        "applied again with another key: {} -> {:?}",
        again.as_ref().unwrap_err(),
        Next::of(&again)
    );

    for entry in gate.audit(&proposal.hash).await? {
        println!(
            "audit: {} {} by {} {}",
            entry.step,
            entry.status.as_str(),
            entry.actor,
            entry.url
        );
    }

    Ok(())
}
