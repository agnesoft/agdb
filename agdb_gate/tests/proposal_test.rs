mod common;

use agdb_gate::BoxFuture;
use agdb_gate::BundleDraft;
use agdb_gate::DEFAULT_LEASE;
use agdb_gate::ExecutionContext;
use agdb_gate::GateError;
use agdb_gate::Outcome;
use agdb_gate::ProposalStatus;
use agdb_gate::Refusal;
use agdb_gate::StepState;
use agdb_gate::TypedAction;
use common::Fault;
use common::apply;
use common::bundle;
use common::fixture;
use common::with_each_call_failing;
use serde::Deserialize;
use serde::Serialize;
use serde::Serializer;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

const PROPOSAL: &str = "gate_hash";

/// An input that cannot be serialized.
#[derive(Deserialize)]
struct Unstorable;

impl Serialize for Unstorable {
    fn serialize<S: Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("unstorable"))
    }
}

/// A typed action named like the fixture's create action, taking an input
/// that cannot be serialized. It is never run.
struct CreateUnstorable;

impl TypedAction for CreateUnstorable {
    const NAME: &'static str = "create";
    type Input = Unstorable;
    type Request = Value;
    type Current = Value;
    type Output = Value;

    fn render(&self, _input: Unstorable) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("not run".to_string()) })
    }

    fn precondition<'a>(&'a self, _request: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async { Err("not run".to_string()) })
    }

    fn execute<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        _request: &'a Value,
    ) -> BoxFuture<'a, Outcome<Value>> {
        Box::pin(async { Outcome::Failed("not run".to_string()) })
    }

    fn lookup_unknown<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        _request: &'a Value,
    ) -> BoxFuture<'a, Result<Option<Value>, String>> {
        Box::pin(async { Ok(None) })
    }
}

mod bundle_draft {
    use super::*;

    mod with_transition {
        use super::*;

        #[test]
        fn with_transition_should_set_the_event() {
            let bundle = BundleDraft::new("op", "target").with_transition("start");

            assert_eq!(bundle.event, "start");
        }
    }

    mod step {
        use super::*;

        #[test]
        fn step_should_append_in_order() {
            let bundle = BundleDraft::new("op", "target")
                .step("a", "create", json!(1))
                .step("b", "update", json!(2));

            assert_eq!(bundle.op, "op");
            assert_eq!(bundle.target, "target");
            assert_eq!(
                bundle
                    .steps
                    .iter()
                    .map(|s| (s.name.as_str(), s.action.as_str()))
                    .collect::<Vec<_>>(),
                [("a", "create"), ("b", "update")]
            );
        }
    }
}

mod step_state {
    use super::*;

    mod as_str {
        use super::*;

        #[test]
        fn as_str_should_name_each_state() {
            let names = [
                StepState::Pending,
                StepState::Sending,
                StepState::Done,
                StepState::Failed,
                StepState::Unknown,
            ]
            .map(|s| s.as_str());

            assert_eq!(names, ["pending", "sending", "done", "failed", "unknown"]);
        }
    }
}

mod proposal_status {
    use super::*;

    mod as_str {
        use super::*;

        #[test]
        fn as_str_should_name_each_status() {
            let names = [
                ProposalStatus::Pending,
                ProposalStatus::Applying,
                ProposalStatus::Done,
                ProposalStatus::Stopped,
                ProposalStatus::Discarded,
            ]
            .map(|s| s.as_str());

            assert_eq!(
                names,
                ["pending", "applying", "done", "stopped", "discarded"]
            );
        }
    }
}

mod gate {
    use super::*;

    mod propose {
        use super::*;

        #[tokio::test]
        async fn propose_typed_input_that_cannot_be_stored_should_fail() {
            // GIVEN a typed step whose input cannot be serialized
            let f = fixture().await;
            let session = f.session().await;
            let draft = BundleDraft::new("investigation-start", "PROJ")
                .typed_step::<CreateUnstorable>("create", &Unstorable);

            // WHEN it is proposed
            let result = f.gate.propose(session, &draft).await;

            // THEN it is refused before anything is rendered or stored
            assert!(matches!(
                result,
                Err(GateError::Invalid(message))
                    if message.starts_with("the input of step 'create' cannot be stored")
            ));
        }

        #[tokio::test]
        async fn propose_step_name_a_placeholder_cannot_refer_to_should_fail() {
            for name in ["", "a.b", "a{", "a}"] {
                // GIVEN a step whose name a placeholder cannot refer to
                let f = fixture().await;
                let session = f.session().await;
                let bundle = BundleDraft::new("op", "PROJ").step(name, "create", json!({}));

                // WHEN it is proposed
                let result = f.gate.propose(session, &bundle).await;

                // THEN it is refused as invalid
                assert!(matches!(result, Err(GateError::Invalid(_))), "{name:?}");
            }
        }

        #[tokio::test]
        async fn propose_should_store_the_rendered_requests_and_send_nothing() {
            // GIVEN a create action whose precondition reads "no duplicate"
            let f = fixture().await;
            f.create.set(|s| s.current = json!({"duplicates": 0}));
            let session = f.session().await;

            // WHEN the bundle is proposed
            let proposal = f.gate.propose(session, &bundle()).await.unwrap();

            // THEN the exact requests are stored and nothing was sent
            assert!(f.create.sent().is_empty());
            assert!(f.update.sent().is_empty());
            assert_eq!(proposal.status, ProposalStatus::Pending);
            assert_eq!(proposal.expires_at, 30 * 60 * 1000);
            assert_eq!(
                proposal.steps[1].request,
                json!({"action": "update", "input": {"key": "{steps.create.key}", "status": "In Progress"}})
            );
            assert_eq!(proposal.steps[0].current, json!({"duplicates": 0}));
            assert_eq!(proposal.steps[1].current, Value::Null);
            assert_eq!(f.gate.show(&proposal.hash).await.unwrap(), proposal);
        }

        #[tokio::test]
        async fn propose_identical_history_in_separate_stores_should_give_different_hashes() {
            // GIVEN independent databases with the same initial state
            let first = fixture().await;
            let second = fixture().await;

            // WHEN each proposes the same first bundle
            let a = first.proposal().await;
            let b = second.proposal().await;

            // THEN the nonces keep the proposals and their steps' keys apart
            assert_eq!(a.id, b.id);
            assert_eq!(a.nonce.len(), 32);
            assert!(a.nonce.chars().all(|c| c.is_ascii_hexdigit()));
            assert_ne!(a.nonce, b.nonce);
            assert_ne!(a.hash, b.hash);
        }

        #[tokio::test]
        async fn propose_same_bundle_twice_should_give_new_hashes() {
            let f = fixture().await;
            let session = f.session().await;

            let first = f.gate.propose(session, &bundle()).await.unwrap();
            let second = f.gate.propose(session, &bundle()).await.unwrap();

            assert_ne!(first.hash, second.hash);
            assert_eq!(first.hash.len(), 64);
        }

        #[tokio::test]
        async fn propose_invalid_bundle_should_fail() {
            let f = fixture().await;
            let session = f.session().await;
            let cases = [
                (BundleDraft::new("op", "t"), "no steps"),
                (
                    BundleDraft::new("op", "t").step("a", "delete", json!({})),
                    "action 'delete'",
                ),
                (
                    BundleDraft::new("op", "t")
                        .step("a", "update", json!({"key": "{steps.b.key}"}))
                        .step("b", "create", json!({})),
                    "refers to 'b'",
                ),
                (
                    BundleDraft::new("op", "t")
                        .step("a", "create", json!({}))
                        .step("a", "create", json!({})),
                    "repeated",
                ),
            ];

            for (bundle, expected) in cases {
                let error = f.gate.propose(session, &bundle).await.unwrap_err();
                assert!(error.to_string().contains(expected), "{error}");
            }
        }

        #[tokio::test]
        async fn propose_failing_action_should_fail_with_the_step() {
            let f = fixture().await;
            let session = f.session().await;

            f.create.set(|s| s.render_error = Some("bad input".into()));
            let render = f.gate.propose(session, &bundle()).await.unwrap_err();
            f.create.set(|s| {
                s.render_error = None;
                s.precondition_error = Some("unreachable".into());
            });
            let precondition = f.gate.propose(session, &bundle()).await.unwrap_err();

            assert_eq!(
                render,
                GateError::Action {
                    step: "create".into(),
                    message: "bad input".into()
                }
            );
            assert_eq!(
                precondition,
                GateError::Action {
                    step: "create".into(),
                    message: "unreachable".into()
                }
            );
        }

        #[tokio::test]
        async fn propose_unknown_session_should_fail() {
            let f = fixture().await;

            assert!(matches!(
                f.gate.propose(42, &bundle()).await,
                Err(GateError::NotFound(_))
            ));
        }

        #[tokio::test]
        async fn propose_failing_store_should_fail() {
            let errors = with_each_call_failing(
                |f| Box::pin(async move { json!(f.session().await) }),
                |f, session| {
                    Box::pin(
                        async move { f.gate.propose(session.as_u64().unwrap(), &bundle()).await },
                    )
                },
            )
            .await;

            assert!(!errors.is_empty());
            assert!(errors.iter().all(|e| matches!(e, GateError::Store(_))));
        }

        #[tokio::test]
        async fn propose_with_a_transition_the_session_cannot_take_should_fail() {
            // GIVEN a session in its initial state
            let f = fixture().await;
            let session = f.session().await;

            // WHEN a bundle taking an event of another state is proposed
            let result = f
                .gate
                .propose(session, &bundle().with_transition("finish"))
                .await;

            // THEN it is refused
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::Transition {
                    state: "draft".into(),
                    event: "finish".into()
                }))
            );
        }
    }

    mod show {
        use super::*;

        #[tokio::test]
        async fn show_unknown_hash_should_fail() {
            let f = fixture().await;

            assert!(matches!(
                f.gate.show("nope").await,
                Err(GateError::NotFound(_))
            ));
        }

        #[tokio::test]
        async fn show_corrupt_record_should_fail() {
            for (key, value) in [
                ("id", json!("x")),
                ("session", json!("x")),
                ("op", json!(1)),
                ("target", json!(1)),
                ("steps", json!("not json")),
                ("status", json!("lost")),
                ("status", json!(1)),
                ("created_at", json!("x")),
                ("expires_at", json!("x")),
                ("claimed_by", json!(1)),
                ("idempotency_key", json!(1)),
                ("lease_until", json!("x")),
                ("claim", json!("x")),
                ("version", json!("x")),
                ("audits", json!("x")),
                ("event", json!(1)),
            ] {
                let f = fixture().await;
                let proposal = f.proposal().await;
                let value: agdb::DbValue = match value {
                    Value::String(s) => s.into(),
                    other => other.as_u64().unwrap().into(),
                };
                f.overwrite(
                    PROPOSAL,
                    proposal.hash.as_str().into(),
                    vec![(key, value).into()],
                )
                .await;

                assert!(
                    matches!(
                        f.gate.show(&proposal.hash).await,
                        Err(GateError::Corrupt(_))
                    ),
                    "{key}"
                );
            }
        }
    }

    mod discard {
        use super::*;

        #[tokio::test]
        async fn discard_discarded_should_return_it_unchanged() {
            // GIVEN a discarded proposal
            let f = fixture().await;
            let proposal = f.proposal().await;
            let discarded = f.gate.discard(&proposal.hash).await.unwrap();

            // WHEN it is discarded again
            let again = f.gate.discard(&proposal.hash).await.unwrap();

            // THEN it is returned as it was
            assert_eq!(again, discarded);
        }

        #[tokio::test]
        async fn discard_with_a_copy_read_before_the_last_write_should_refuse() {
            // GIVEN an apply sends the create step beyond its lease and a
            // discard reads the proposal meanwhile
            let f = fixture().await;
            let proposal = f.proposal().await;
            let (sent, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            let (read, write) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            let applied = Arc::new(Notify::new());
            f.create
                .set(|state| state.pause = Some((sent.clone(), resume.clone())));
            let request = apply(&proposal, "alice", "k1");

            // WHEN the apply finishes before the discard writes
            let (result, discarded) = tokio::join!(
                async {
                    let result = f.gate.apply(&request).await;
                    applied.notify_one();
                    result
                },
                async {
                    sent.notified().await;
                    f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                    // WHY: call 1 reads the proposal, call 2 writes it.
                    f.store.fault(2, Fault::Wait(read.clone(), write.clone()));
                    let (discarded, ()) = tokio::join!(f.gate.discard(&proposal.hash), async {
                        read.notified().await;
                        resume.notify_one();
                        applied.notified().await;
                        write.notify_one();
                    });
                    discarded
                }
            );

            // THEN the discard is refused and the steps stay done
            assert_eq!(result.unwrap().status, ProposalStatus::Done);
            assert_eq!(discarded, Err(GateError::Refused(Refusal::Changed)));
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.status, ProposalStatus::Done);
            assert!(shown.steps.iter().all(|step| step.state == StepState::Done));
        }

        #[tokio::test]
        async fn discard_applying_or_done_should_refuse() {
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            let done = f.gate.discard(&proposal.hash).await;
            f.overwrite(
                PROPOSAL,
                proposal.hash.as_str().into(),
                vec![("status", "applying").into(), ("claimed_by", "bob").into()],
            )
            .await;
            let applying = f.gate.discard(&proposal.hash).await;

            assert_eq!(done, Err(GateError::Refused(Refusal::AlreadyApplied)));
            assert_eq!(
                applying,
                Err(GateError::Refused(Refusal::Claimed { by: "bob".into() }))
            );
        }

        #[tokio::test]
        async fn discard_expired_claim_should_discard() {
            // GIVEN bob's apply crashed and his lease expired
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.overwrite(
                PROPOSAL,
                proposal.hash.as_str().into(),
                vec![
                    ("status", "applying").into(),
                    ("claimed_by", "bob").into(),
                    ("lease_until", 1_u64).into(),
                ],
            )
            .await;
            f.clock.advance(Duration::from_millis(2));

            // WHEN someone else discards it
            let discarded = f.gate.discard(&proposal.hash).await.unwrap();

            // THEN it is discarded at a new version
            assert_eq!(discarded.status, ProposalStatus::Discarded);
            // WHY: bob's apply, if it still runs, writes at the old version.
            assert_eq!(discarded.version, proposal.version + 1);
            assert_eq!(f.gate.show(&proposal.hash).await.unwrap(), discarded);
        }

        #[tokio::test]
        async fn discard_failing_store_should_fail() {
            let errors = with_each_call_failing(
                |f| Box::pin(async move { json!(f.proposal().await.hash) }),
                |f, hash| Box::pin(async move { f.gate.discard(hash.as_str().unwrap()).await }),
            )
            .await;

            assert_eq!(errors.len(), 2);
        }
    }
}
