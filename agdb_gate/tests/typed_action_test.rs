mod common;

use agdb_gate::BoxFuture;
use agdb_gate::BundleDraft;
use agdb_gate::ExecutionContext;
use agdb_gate::Gate;
use agdb_gate::GateError;
use agdb_gate::Outcome;
use agdb_gate::ProposalStatus;
use agdb_gate::TypedAction;
use agdb_gate::ValidationError;
use agdb_gate::literal;
use agdb_gate::placeholder;
use common::apply;
use common::fixture;
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;
use std::sync::Mutex;

#[derive(Serialize, Deserialize)]
struct NewTicket {
    summary: String,
}

#[derive(Serialize, Deserialize)]
struct Created {
    key: String,
}

#[derive(Serialize, Deserialize)]
struct MoveTicket {
    // WHY: a second deserialization would lose the validation marker.
    #[serde(skip)]
    validated: std::sync::atomic::AtomicBool,
    key: String,
    status: String,
}

/// Creates tickets numbered from 1.
#[derive(Default)]
struct Create(Mutex<u32>);

impl TypedAction for Create {
    const NAME: &'static str = "create-ticket";
    type Input = NewTicket;
    type Request = NewTicket;
    type Current = ();
    type Output = Created;

    fn render(&self, input: NewTicket) -> BoxFuture<'_, Result<NewTicket, String>> {
        Box::pin(async move { Ok(input) })
    }

    fn precondition<'a>(&'a self, _request: &'a NewTicket) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn execute<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        _request: &'a NewTicket,
    ) -> BoxFuture<'a, Outcome<Created>> {
        Box::pin(async move {
            let mut count = self.0.lock().unwrap();
            *count += 1;
            Outcome::Done(Created {
                key: format!("T-{count}"),
            })
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        _request: &'a NewTicket,
    ) -> BoxFuture<'a, Result<Option<Created>, String>> {
        Box::pin(async { Ok(None) })
    }
}

/// A service that commits the first request but loses its response.
#[derive(Default)]
struct Service {
    calls: Vec<ExecutionContext>,
    tickets: std::collections::HashMap<String, String>,
}

struct RemoteCreate(Arc<Mutex<Service>>);

impl TypedAction for RemoteCreate {
    const NAME: &'static str = "remote-create";
    type Input = NewTicket;
    type Request = NewTicket;
    type Current = ();
    type Output = Created;

    fn render(&self, input: NewTicket) -> BoxFuture<'_, Result<NewTicket, String>> {
        Box::pin(async move { Ok(input) })
    }

    fn precondition<'a>(&'a self, _: &'a NewTicket) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn execute<'a>(
        &'a self,
        context: &'a ExecutionContext,
        _: &'a NewTicket,
    ) -> BoxFuture<'a, Outcome<Created>> {
        Box::pin(async move {
            let mut service = self.0.lock().unwrap();
            service.calls.push(context.clone());
            if let Some(key) = service.tickets.get(&context.idempotency_key) {
                return Outcome::Done(Created { key: key.clone() });
            }
            service
                .tickets
                .insert(context.idempotency_key.clone(), "T-1".into());
            Outcome::Unknown("timeout".into())
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        context: &'a ExecutionContext,
        _: &'a NewTicket,
    ) -> BoxFuture<'a, Result<Option<Created>, String>> {
        Box::pin(async move {
            self.0.lock().unwrap().calls.push(context.clone());
            Ok(None)
        })
    }
}

/// Records the tickets it moves.
#[derive(Default)]
struct Move(Arc<Mutex<Vec<String>>>);

impl TypedAction for Move {
    const NAME: &'static str = "move-ticket";
    type Input = MoveTicket;
    type Request = MoveTicket;
    type Current = ();
    type Output = ();

    fn render(&self, input: MoveTicket) -> BoxFuture<'_, Result<MoveTicket, String>> {
        Box::pin(async move { Ok(input) })
    }

    fn precondition<'a>(&'a self, _request: &'a MoveTicket) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn validate<'a>(
        &'a self,
        request: &'a MoveTicket,
    ) -> BoxFuture<'a, Result<(), ValidationError>> {
        Box::pin(async move {
            if request.key == "T-1" {
                request
                    .validated
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            } else {
                Err(ValidationError::Refused("ticket outside scope".into()))
            }
        })
    }

    fn execute<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        request: &'a MoveTicket,
    ) -> BoxFuture<'a, Outcome<()>> {
        Box::pin(async move {
            assert!(request.validated.load(std::sync::atomic::Ordering::Relaxed));
            self.0
                .lock()
                .unwrap()
                .push(format!("{} {}", request.key, request.status));
            Outcome::Done(())
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        _request: &'a MoveTicket,
    ) -> BoxFuture<'a, Result<Option<()>, String>> {
        Box::pin(async { Ok(None) })
    }
}

fn bundle() -> BundleDraft {
    BundleDraft::new("start", "tracker")
        .typed_step::<Create>(
            "create",
            &NewTicket {
                summary: "Investigate".into(),
            },
        )
        .typed_step::<Move>(
            "move",
            &MoveTicket {
                validated: Default::default(),
                key: placeholder("create", "key"),
                status: "in progress".into(),
            },
        )
}

mod placeholder {
    use super::*;

    #[test]
    fn placeholder_should_name_the_field_of_the_step() {
        assert_eq!(placeholder("create", "key"), "{steps.create.key}");
    }
}

mod literal {
    use super::*;

    #[test]
    fn literal_should_not_be_read_as_a_placeholder() {
        // GIVEN a summary drafted elsewhere that looks like a placeholder
        let summary = literal("see {steps.create.key} and {steps.");

        // WHEN it is used in a typed input
        let bundle = BundleDraft::new("investigation-start", "PROJ")
            .typed_step::<Create>("create", &NewTicket { summary });

        // THEN it is kept as text
        assert_eq!(
            bundle.steps[0].input,
            json!({"summary": "see { steps.create.key} and { steps."})
        );
    }
}

mod bundle_draft {
    use super::*;

    mod typed_step {
        use super::*;

        #[test]
        fn typed_step_should_add_a_step_of_the_action_with_the_input_as_json() {
            let bundle = bundle();

            assert_eq!(bundle.steps[0].action, "create-ticket");
            assert_eq!(bundle.steps[0].input, json!({"summary": "Investigate"}));
            assert_eq!(
                bundle.steps[1].input,
                json!({"key": "{steps.create.key}", "status": "in progress"})
            );
        }
    }
}

mod gate {
    use super::*;

    mod apply {
        use super::*;

        #[tokio::test]
        async fn apply_confirmed_retry_should_let_the_service_deduplicate_the_write() {
            // GIVEN a lost response and a service whose lookup is stale
            let f = fixture().await;
            let service = Arc::new(Mutex::new(Service::default()));
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_typed_action(RemoteCreate(service.clone()))
                .with_workflow(common::workflow());
            let draft = BundleDraft::new("start", "tracker").typed_step::<RemoteCreate>(
                "create",
                &NewTicket {
                    summary: "Investigate".into(),
                },
            );
            let proposal = gate.propose(f.session().await, &draft).await.unwrap();
            let stopped = gate.apply(&apply(&proposal, "alice", "k1")).await.unwrap();
            assert_eq!(stopped.status, ProposalStatus::Stopped);

            // WHEN a person mistakenly confirms a retry
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version = Some(stopped.version);
            let done = gate.apply(&retry).await.unwrap();

            // THEN both lookups and sends used one key and only one ticket exists
            assert_eq!(done.status, ProposalStatus::Done);
            let service = service.lock().unwrap();
            assert_eq!(service.calls.len(), 4);
            assert!(service.calls.iter().all(|call| call == &service.calls[0]));
            assert_eq!(service.tickets.len(), 1);
            assert_eq!(done.steps[0].output_as::<Created>().unwrap().key, "T-1");
        }

        #[tokio::test]
        async fn apply_invalid_concrete_target_should_audit_the_refusal_before_any_send() {
            // GIVEN a later concrete request outside the permitted project
            let f = fixture().await;
            let moved = Arc::new(Mutex::new(Vec::new()));
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_action(f.create.clone())
                .with_typed_action(Move(moved.clone()))
                .with_workflow(common::workflow());
            let draft = BundleDraft::new("start", "tracker")
                .step("create", "create", json!({}))
                .step("move", "move-ticket", json!({"key":"X-1","status":"open"}));
            let proposal = gate.propose(f.session().await, &draft).await.unwrap();

            // WHEN the bundle is checked
            let stopped = gate.apply(&apply(&proposal, "alice", "k1")).await.unwrap();

            // THEN neither action ran and only the refusal was audited
            assert_eq!(stopped.status, ProposalStatus::Stopped);
            assert_eq!(stopped.steps[1].issue, Some(agdb_gate::StepIssue::NotSent));
            assert!(f.create.sent().is_empty());
            assert!(moved.lock().unwrap().is_empty());
            let audit = gate.audit(&proposal.hash).await.unwrap();
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].step, "move");
            assert_eq!(audit[0].status, agdb_gate::StepState::Failed);
            assert_eq!(audit[0].actor, "alice");
        }

        #[tokio::test]
        async fn apply_resumed_template_should_validate_before_retrying_an_earlier_write() {
            // GIVEN a completed create and a failed middle step
            let f = fixture().await;
            let moved = Arc::new(Mutex::new(Vec::new()));
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_typed_action(Create(Mutex::new(1)))
                .with_action(f.update.clone())
                .with_typed_action(Move(moved.clone()))
                .with_workflow(common::workflow());
            let draft = BundleDraft::new("start", "tracker")
                .step("create", "create-ticket", json!({"summary":"Investigate"}))
                .step("update", "update", json!({}))
                .step(
                    "move",
                    "move-ticket",
                    json!({"key":"{steps.create.key}","status":"open"}),
                );
            let proposal = gate.propose(f.session().await, &draft).await.unwrap();
            f.update
                .set(|s| s.outcomes.push_back(Outcome::Failed("offline".into())));
            gate.apply(&apply(&proposal, "alice", "k1")).await.unwrap();

            // WHEN recovery can resolve the last target to T-2
            let stopped = gate.apply(&apply(&proposal, "alice", "k2")).await.unwrap();

            // THEN preflight rejects the target without retrying the middle step
            assert_eq!(stopped.steps[2].issue, Some(agdb_gate::StepIssue::NotSent));
            assert_eq!(f.update.sent().len(), 1);
            assert!(moved.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn apply_numeric_ticket_key_should_reject_the_resolved_typed_request() {
            // GIVEN a create step that returns a number where the move expects a string
            let f = fixture().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Done(json!({"key":42}))));
            let moved = Arc::new(Mutex::new(Vec::new()));
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_action(f.create.clone())
                .with_typed_action(Move(moved.clone()))
                .with_workflow(common::workflow());
            let draft = BundleDraft::new("start", "tracker")
                .step("create", "create", json!({}))
                .step(
                    "move",
                    "move-ticket",
                    json!({"key":"{steps.create.key}","status":"open"}),
                );
            let proposal = gate.propose(f.session().await, &draft).await.unwrap();

            // WHEN the output fills the ticket key
            let stopped = gate.apply(&apply(&proposal, "alice", "k1")).await.unwrap();

            // THEN decoding fails before the move is sent
            assert_eq!(stopped.steps[1].issue, Some(agdb_gate::StepIssue::NotSent));
            assert!(
                stopped.steps[1]
                    .error
                    .as_ref()
                    .unwrap()
                    .contains("invalid request")
            );
            assert!(moved.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn apply_unauthorized_resolved_ticket_should_stop_without_moving_it() {
            // GIVEN a create action that returns T-2 outside the allowed scope
            let f = fixture().await;
            let moved = Arc::new(Mutex::new(Vec::new()));
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_typed_action(Create(Mutex::new(1)))
                .with_typed_action(Move(moved.clone()))
                .with_workflow(common::workflow());
            let proposal = gate.propose(f.session().await, &bundle()).await.unwrap();

            // WHEN the move target is filled from the create output
            let applied = gate.apply(&apply(&proposal, "alice", "k1")).await.unwrap();

            // THEN validation stops the move before execution
            assert_eq!(applied.status, ProposalStatus::Stopped);
            assert_eq!(applied.steps[1].issue, Some(agdb_gate::StepIssue::NotSent));
            assert!(moved.lock().unwrap().is_empty());
        }
    }
}

mod proposed_step {
    use super::*;

    mod output_as {
        use super::*;

        #[tokio::test]
        async fn output_as_should_read_the_output_of_a_done_step() {
            // GIVEN a proposal of typed actions
            let f = fixture().await;
            let moved = Arc::new(Mutex::new(Vec::new()));
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_typed_action(Create::default())
                .with_typed_action(Move(moved.clone()))
                .with_workflow(common::workflow());
            let session = f.session().await;
            let proposal = gate.propose(session, &bundle()).await.unwrap();

            // WHEN it is applied
            let applied = gate.apply(&apply(&proposal, "alice", "k1")).await.unwrap();

            // THEN the typed requests were sent with the placeholder filled
            // AND the typed output can be read
            assert_eq!(applied.status, ProposalStatus::Done);
            assert_eq!(*moved.lock().unwrap(), vec!["T-1 in progress"]);
            assert_eq!(applied.steps[0].output_as::<Created>().unwrap().key, "T-1");
        }

        #[tokio::test]
        async fn output_as_wrong_type_should_fail() {
            // GIVEN an applied proposal of typed actions
            let f = fixture().await;
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_typed_action(Create::default())
                .with_typed_action(Move::default())
                .with_workflow(common::workflow());
            let session = f.session().await;
            let proposal = gate.propose(session, &bundle()).await.unwrap();
            let applied = gate.apply(&apply(&proposal, "alice", "k1")).await.unwrap();

            // WHEN the output of the move step is read as a created ticket
            let output = applied.steps[1].output_as::<Created>();

            // THEN it is refused
            assert!(matches!(
                output,
                Err(GateError::Invalid(message)) if message.starts_with("the output of step 'move'")
            ));
        }

        #[tokio::test]
        async fn output_as_step_not_done_should_fail() {
            // GIVEN a proposal not applied yet
            let f = fixture().await;
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_typed_action(Create::default())
                .with_typed_action(Move::default())
                .with_workflow(common::workflow());
            let session = f.session().await;
            let proposal = gate.propose(session, &bundle()).await.unwrap();

            // WHEN the output of a step is read
            let output = proposal.steps[0].output_as::<Created>();

            // THEN it is not there yet
            assert!(matches!(output, Err(GateError::Invalid(_))));
        }
    }
}
