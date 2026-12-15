mod common;

use agdb_gate::BoxFuture;
use agdb_gate::BundleDraft;
use agdb_gate::Gate;
use agdb_gate::GateError;
use agdb_gate::Outcome;
use agdb_gate::ProposalStatus;
use agdb_gate::TypedAction;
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

    fn execute<'a>(&'a self, _request: &'a NewTicket) -> BoxFuture<'a, Outcome<Created>> {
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
        _request: &'a NewTicket,
    ) -> BoxFuture<'a, Result<Option<Created>, String>> {
        Box::pin(async { Ok(None) })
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

    fn execute<'a>(&'a self, request: &'a MoveTicket) -> BoxFuture<'a, Outcome<()>> {
        Box::pin(async move {
            self.0
                .lock()
                .unwrap()
                .push(format!("{} {}", request.key, request.status));
            Outcome::Done(())
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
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
