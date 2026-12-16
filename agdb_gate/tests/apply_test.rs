mod common;

use agdb::QueryBuilder;
use agdb_gate::Action;
use agdb_gate::Apply;
use agdb_gate::Approver;
use agdb_gate::BoxFuture;
use agdb_gate::BundleDraft;
use agdb_gate::DEFAULT_LEASE;
use agdb_gate::DEFAULT_TTL;
use agdb_gate::ExecutionContext;
use agdb_gate::Gate;
use agdb_gate::GateError;
use agdb_gate::Next;
use agdb_gate::Outcome;
use agdb_gate::Proposal;
use agdb_gate::ProposalStatus;
use agdb_gate::Refusal;
use agdb_gate::StepIssue;
use agdb_gate::StepState;
use agdb_gate::ValidationError;
use common::FakeState;
use common::Fault;
use common::apply;
use common::bundle;
use common::fixture;
use common::with_each_call_failing;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

/// A JSON action relying on the default validation policy.
struct Echo;

impl Action for Echo {
    fn name(&self) -> &str {
        "echo"
    }

    fn render<'a>(&'a self, input: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { Ok(input.clone()) })
    }

    fn precondition<'a>(&'a self, _: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async { Ok(Value::Null) })
    }

    fn execute<'a>(
        &'a self,
        _: &'a ExecutionContext,
        request: &'a Value,
    ) -> BoxFuture<'a, Outcome> {
        Box::pin(async move { Outcome::Done(request.clone()) })
    }

    fn lookup_unknown<'a>(
        &'a self,
        _: &'a ExecutionContext,
        _: &'a Value,
    ) -> BoxFuture<'a, Result<Option<Value>, String>> {
        Box::pin(async { Ok(None) })
    }
}

const PROPOSAL: &str = "gate_hash";
const SESSION: &str = "gate_session";

/// Writes the `values` to the session `id`, as another process would.
fn change_session(id: u64, values: Vec<agdb::DbKeyValue>) -> Fault {
    Fault::Before(vec![
        QueryBuilder::insert()
            .values_uniform(values)
            .search()
            .index(SESSION)
            .value(id)
            .query()
            .into(),
    ])
}

/// Approves everyone and records who asked about which proposal.
#[derive(Default)]
struct RecordingApprover {
    asked: std::sync::Mutex<Vec<(String, String, String, String)>>,
}

impl Approver for RecordingApprover {
    fn approve<'a>(
        &'a self,
        actor: &'a str,
        proposal: &'a Proposal,
    ) -> BoxFuture<'a, Result<(), String>> {
        self.asked.lock().unwrap().push((
            actor.to_string(),
            proposal.hash.clone(),
            proposal.op.clone(),
            proposal.target.clone(),
        ));
        Box::pin(async { Ok(()) })
    }
}

/// Approves everyone after letting other tasks run, so that concurrent
/// applies interleave.
struct YieldingApprover;

impl Approver for YieldingApprover {
    fn approve<'a>(
        &'a self,
        _actor: &'a str,
        _proposal: &'a Proposal,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async {
            tokio::task::yield_now().await;
            Ok(())
        })
    }
}

/// Approves after discarding the proposal, as a concurrent discard would.
struct DiscardingApprover<'g> {
    gate: &'g Gate<agplatform::TestClock>,
}

impl Approver for DiscardingApprover<'_> {
    fn approve<'a>(
        &'a self,
        _actor: &'a str,
        proposal: &'a Proposal,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.gate
                .discard(&proposal.hash)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        })
    }
}

mod gate {
    use super::*;

    mod apply {
        use super::*;

        #[tokio::test]
        async fn apply_should_send_each_step_once_with_placeholders_filled() {
            let f = fixture().await;
            let proposal = f.proposal().await;

            let applied = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            assert_eq!(applied.status, ProposalStatus::Done);
            assert_eq!(f.create.sent().len(), 1);
            assert_eq!(
                f.update.sent(),
                [json!({"action": "update", "input": {"key": "K-1", "status": "In Progress"}})]
            );
            assert_eq!(applied.steps[1].output["key"], "K-1");
            assert_eq!(applied.claimed_by, "alice");
            assert_eq!(f.gate.show(&proposal.hash).await.unwrap(), applied);
        }

        #[tokio::test]
        async fn apply_same_request_again_should_return_the_result_without_sending() {
            let f = fixture().await;
            let proposal = f.proposal().await;
            let first = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            let again = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let other = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            assert_eq!(again, first);
            assert_eq!(other, Err(GateError::Refused(Refusal::AlreadyApplied)));
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_mismatched_request_should_refuse() {
            let f = fixture().await;
            let proposal = f.proposal().await;
            let mut wrong_op = apply(&proposal, "alice", "k1");
            wrong_op.op = "investigation-outcome";
            let mut wrong_target = apply(&proposal, "alice", "k1");
            wrong_target.target = "OTHER";

            assert_eq!(
                f.gate.apply(&wrong_op).await,
                Err(GateError::Refused(Refusal::OpMismatch))
            );
            assert_eq!(
                f.gate.apply(&wrong_target).await,
                Err(GateError::Refused(Refusal::TargetMismatch))
            );
            assert_eq!(
                f.gate.apply(&apply(&proposal, "mallory", "k1")).await,
                Err(GateError::Refused(Refusal::Approver(
                    "not the owner".into()
                )))
            );
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_tampered_proposal_should_refuse() {
            // GIVEN a stored request changed after it was shown
            let f = fixture().await;
            let proposal = f.proposal().await;
            let mut steps = proposal.steps.clone();
            steps[0].request = json!({"action": "create", "input": {"summary": "Other"}});
            f.overwrite(
                PROPOSAL,
                proposal.hash.as_str().into(),
                vec![("steps", json!(steps).to_string()).into()],
            )
            .await;

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN it is refused and nothing is sent
            assert_eq!(result, Err(GateError::Refused(Refusal::HashMismatch)));
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_after_ttl_should_refuse() {
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.clock.advance(Duration::from_secs(30 * 60 + 1));

            assert_eq!(
                f.gate.apply(&apply(&proposal, "alice", "k1")).await,
                Err(GateError::Refused(Refusal::Expired))
            );
        }

        #[tokio::test]
        async fn apply_claimed_proposal_should_refuse() {
            // GIVEN a proposal claimed by bob with request k1 for 5 minutes
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.overwrite(
                PROPOSAL,
                proposal.hash.as_str().into(),
                vec![
                    ("status", "applying").into(),
                    ("claimed_by", "bob").into(),
                    ("idempotency_key", "k1").into(),
                    ("lease_until", 5 * 60 * 1000_u64).into(),
                    ("version", 1_u64).into(),
                ],
            )
            .await;

            // WHEN it is applied by the same request, by alice, and by
            // alice after the lease
            let same = f.gate.apply(&apply(&proposal, "bob", "k1")).await;
            let other = f.gate.apply(&apply(&proposal, "alice", "k2")).await;
            f.clock.advance(Duration::from_secs(5 * 60 + 1));
            let expired = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            // THEN each is refused
            assert_eq!(same, Err(GateError::Refused(Refusal::InProgress)));
            assert_eq!(
                other,
                Err(GateError::Refused(Refusal::Claimed { by: "bob".into() }))
            );
            assert_eq!(
                expired,
                Err(GateError::Refused(Refusal::ClaimExpired {
                    by: "bob".into()
                }))
            );
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_own_expired_claim_should_resolve_the_step_in_flight() {
            // GIVEN alice's apply crashed while sending the create step
            let f = fixture().await;
            let proposal = f.proposal().await;
            let mut steps = proposal.steps.clone();
            steps[0].state = StepState::Sending;
            f.overwrite(
                PROPOSAL,
                proposal.hash.as_str().into(),
                vec![
                    ("status", "applying").into(),
                    ("claimed_by", "alice").into(),
                    ("idempotency_key", "k1").into(),
                    ("lease_until", 1_u64).into(),
                    ("version", 1_u64).into(),
                    ("steps", json!(steps).to_string()).into(),
                ],
            )
            .await;
            f.clock.advance(Duration::from_millis(2));
            f.create.set(|s| s.lookup = Some(json!({"key": "K-9"})));

            // WHEN she applies again
            let applied = f
                .gate
                .apply(&apply(&proposal, "alice", "k2"))
                .await
                .unwrap();

            // THEN the created ticket is found instead of created again
            assert_eq!(applied.status, ProposalStatus::Done);
            assert!(f.create.sent().is_empty());
            assert_eq!(f.update.sent()[0]["input"]["key"], "K-9");
            assert_eq!(f.gate.audit(&proposal.hash).await.unwrap().len(), 2);
        }

        /// Leaves the create step sending under alice's expired claim, as
        /// her apply crashing.
        async fn left_sending(f: &common::Fixture, proposal: &Proposal) {
            let mut steps = proposal.steps.clone();
            steps[0].state = StepState::Sending;
            f.overwrite(
                PROPOSAL,
                proposal.hash.as_str().into(),
                vec![
                    ("status", "applying").into(),
                    ("claimed_by", "alice").into(),
                    ("idempotency_key", "k1").into(),
                    ("lease_until", 1_u64).into(),
                    ("version", 1_u64).into(),
                    ("steps", json!(steps).to_string()).into(),
                ],
            )
            .await;
            f.clock.advance(Duration::from_millis(2));
        }

        #[tokio::test]
        async fn apply_own_expired_claim_with_the_step_in_flight_and_confirmation_should_mark_it_unknown()
         {
            // GIVEN alice's apply crashed while sending the create step, which
            // cannot be found
            let f = fixture().await;
            let proposal = f.proposal().await;
            left_sending(&f, &proposal).await;

            // WHEN she applies again confirming that unknown steps were not
            // sent
            let mut confirmed = apply(&proposal, "alice", "k2");
            confirmed.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let result = f.gate.apply(&confirmed).await;

            // THEN the step becomes unknown instead of being sent again
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::UnknownStep {
                    step: "create".into()
                }))
            );
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].state, StepState::Unknown);
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_own_expired_claim_with_the_step_in_flight_not_found_and_failing_store_should_fail()
         {
            // GIVEN alice's apply crashed while sending the create step, which
            // cannot be found, and the store fails recording it
            let f = fixture().await;
            let proposal = f.proposal().await;
            left_sending(&f, &proposal).await;
            // WHY: calls 1 to 3 show, allocate the claim and claim; call 4
            // records the step.
            f.store.fault(4, Fault::Fail);

            // WHEN she applies again
            let result = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            // THEN the store error is reported and nothing is sent
            assert!(matches!(result, Err(GateError::Store(_))));
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_own_expired_claim_with_the_step_in_flight_not_found_should_mark_it_unknown()
        {
            // GIVEN alice's apply crashed while sending the create step, which
            // cannot be found
            let f = fixture().await;
            let proposal = f.proposal().await;
            left_sending(&f, &proposal).await;

            // WHEN she applies again
            let result = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            // THEN the step is unknown, audited and not sent
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::UnknownStep {
                    step: "create".into()
                }))
            );
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.status, ProposalStatus::Stopped);
            assert_eq!(shown.steps[0].state, StepState::Unknown);
            assert_eq!(
                shown.steps[0].error.as_deref(),
                Some("left sending by an earlier apply; not found")
            );
            let audit = f.gate.audit(&proposal.hash).await.unwrap();
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].status, StepState::Unknown);
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_after_failed_step_should_resume_from_it() {
            // GIVEN the update step fails once
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.update
                .set(|s| s.outcomes.push_back(Outcome::Failed("409 conflict".into())));

            // WHEN the bundle is applied, then applied again
            let stopped = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let resumed = f
                .gate
                .apply(&apply(&proposal, "alice", "k2"))
                .await
                .unwrap();

            // THEN it stops at the failed step and resumes from it only
            assert_eq!(stopped.status, ProposalStatus::Stopped);
            assert_eq!(stopped.claimed_by, "");
            assert_eq!(stopped.steps[1].state, StepState::Failed);
            assert_eq!(stopped.steps[1].error.as_deref(), Some("409 conflict"));
            assert_eq!(resumed.status, ProposalStatus::Done);
            assert_eq!(f.create.sent().len(), 1);
            assert_eq!(f.update.sent().len(), 2);
        }

        #[tokio::test]
        async fn apply_should_reuse_the_operation_key_only_for_the_same_proposal_step() {
            // GIVEN a create that times out and an identical draft proposed separately
            let f = fixture().await;
            let first = f.proposal().await;
            let second = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));

            // WHEN immediate lookup and recovery miss and a person confirms a retry
            f.gate.apply(&apply(&first, "alice", "k1")).await.unwrap();
            let mut retry = apply(&first, "alice", "k2");
            retry.confirm_not_sent_version = Some(f.gate.show(&first.hash).await.unwrap().version);
            f.gate.apply(&retry).await.unwrap();
            f.gate.apply(&apply(&second, "alice", "k1")).await.unwrap();

            // THEN both sends and both lookups share the first operation's identity
            let create = &f.create.state.lock().unwrap().contexts;
            let update = &f.update.state.lock().unwrap().contexts;
            assert_eq!(create.len(), 5);
            assert_eq!(create[0].proposal_hash, first.hash);
            assert_eq!(create[0].step_name, "create");
            assert!(create[..4].iter().all(|context| context == &create[0]));
            assert_ne!(create[0].idempotency_key, create[4].idempotency_key);
            assert_ne!(create[0].idempotency_key, update[0].idempotency_key);
        }

        #[tokio::test]
        async fn apply_unknown_result_should_stop_until_confirmed_not_sent() {
            // GIVEN the create step times out and cannot be found
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));

            // WHEN applied, applied again, and applied with confirmation
            let stopped = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let refused = f.gate.apply(&apply(&proposal, "alice", "k2")).await;
            f.create.set(|s| s.lookup_error = true);
            let refused_again = f.gate.apply(&apply(&proposal, "alice", "k3")).await;
            let lookup_error = f.gate.show(&proposal.hash).await.unwrap().steps[0]
                .error
                .clone();
            let mut unchecked = apply(&proposal, "alice", "k4");
            unchecked.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let refused_unchecked = f.gate.apply(&unchecked).await;
            f.create.set(|s| s.lookup_error = false);
            let mut confirmed = apply(&proposal, "alice", "k5");
            confirmed.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let done = f.gate.apply(&confirmed).await.unwrap();

            // THEN it is resent only after a confirmation the lookup agrees
            // with
            assert_eq!(stopped.steps[0].state, StepState::Unknown);
            assert_eq!(stopped.status, ProposalStatus::Stopped);
            let unknown = Err(GateError::Refused(Refusal::UnknownStep {
                step: "create".into(),
            }));
            assert_eq!(refused, unknown);
            assert_eq!(refused_again, unknown);
            assert_eq!(refused_unchecked, unknown);
            assert_eq!(
                lookup_error.as_deref(),
                Some("lookup failed: lookup failed")
            );
            assert_eq!(done.status, ProposalStatus::Done);
            assert_eq!(f.create.sent().len(), 2);
        }

        #[tokio::test]
        async fn apply_repeated_confirmation_after_another_unknown_result_should_send_nothing() {
            // GIVEN a confirmed resend of an unknown step times out again
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| {
                s.outcomes.push_back(Outcome::Unknown("timeout".into()));
                s.outcomes.push_back(Outcome::Unknown("timeout".into()));
            });
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let mut confirmed = apply(&proposal, "alice", "k2");
            confirmed.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            f.gate.apply(&confirmed).await.unwrap();

            // WHEN the confirmed request is repeated
            let repeated = f.gate.apply(&confirmed).await.unwrap();

            // THEN the stopped proposal is returned and nothing is sent again
            assert_eq!(repeated.status, ProposalStatus::Stopped);
            assert_eq!(repeated.steps[0].state, StepState::Unknown);
            assert_eq!(f.create.sent().len(), 2);
        }

        #[tokio::test]
        async fn apply_repeated_after_a_failed_step_should_send_nothing() {
            // GIVEN the update step failed
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.update
                .set(|s| s.outcomes.push_back(Outcome::Failed("409".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            // WHEN the same request is repeated
            let repeated = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            // THEN the stopped proposal is returned and nothing is sent again
            assert_eq!(repeated.status, ProposalStatus::Stopped);
            assert_eq!(f.update.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_empty_idempotency_key_should_fail() {
            // GIVEN a proposal
            let f = fixture().await;
            let proposal = f.proposal().await;

            // WHEN it is applied without an idempotency key
            let result = f.gate.apply(&apply(&proposal, "alice", "")).await;

            // THEN it is refused as invalid and nothing is sent
            assert!(matches!(result, Err(GateError::Invalid(_))));
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_unknown_result_with_failing_lookup_should_record_both() {
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| {
                s.outcomes.push_back(Outcome::Unknown("timeout".into()));
                s.lookup_error = true;
            });

            let stopped = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            assert_eq!(stopped.steps[0].state, StepState::Unknown);
            assert_eq!(
                stopped.steps[0].error.as_deref(),
                Some("timeout; lookup failed: lookup failed")
            );
        }

        #[tokio::test]
        async fn apply_unknown_result_found_by_lookup_should_count_as_done() {
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| {
                s.outcomes.push_back(Outcome::Unknown("timeout".into()));
                s.lookup = Some(json!({"key": "K-7"}));
            });

            let applied = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            assert_eq!(applied.status, ProposalStatus::Done);
            assert_eq!(f.update.sent()[0]["input"]["key"], "K-7");
        }

        fn changed() -> GateError {
            GateError::Refused(Refusal::PreconditionChanged {
                step: "create".into(),
            })
        }

        async fn assert_stopped_before_sending(
            current: Value,
            change: impl FnOnce(&mut common::FakeState),
            expected: GateError,
        ) {
            // GIVEN the remote state changes after the proposal is shown
            let f = fixture().await;
            f.create.set(|s| s.current = current);
            let proposal = f.proposal().await;
            f.create.set(change);

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN nothing is sent and the claim is released
            assert_eq!(result, Err(expected));
            assert!(f.create.sent().is_empty());
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.status, ProposalStatus::Stopped);
            assert_eq!(shown.claimed_by, "");
        }

        #[tokio::test]
        async fn apply_changed_precondition_should_refuse_before_sending() {
            assert_stopped_before_sending(
                json!({"duplicates": 0}),
                |s| s.current = json!({"duplicates": 1}),
                changed(),
            )
            .await;
        }

        #[tokio::test]
        async fn apply_failing_precondition_should_stop_with_the_error_before_sending() {
            assert_stopped_before_sending(
                json!({"duplicates": 0}),
                |s| s.precondition_error = Some("unreachable".into()),
                GateError::Action {
                    step: "create".into(),
                    message: "unreachable".into(),
                },
            )
            .await;
        }

        #[tokio::test]
        async fn apply_changed_null_precondition_should_refuse_before_sending() {
            // WHY: "nothing there yet" is a state like any other.
            assert_stopped_before_sending(
                Value::Null,
                |s| s.current = json!({"key": "K-1"}),
                changed(),
            )
            .await;
        }

        #[tokio::test]
        async fn apply_after_failed_step_and_changed_precondition_should_record_why() {
            let f = fixture().await;
            f.create.set(|s| {
                s.current = json!(0);
                s.outcomes.push_back(Outcome::Failed("409".into()));
            });
            let proposal = f.proposal().await;
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            f.create.set(|s| s.current = json!(1));

            let result = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::PreconditionChanged {
                    step: "create".into()
                }))
            );
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].state, StepState::Pending);
            assert_eq!(
                shown.steps[0].error.as_deref(),
                Some("precondition changed")
            );
        }

        #[tokio::test]
        async fn apply_after_a_precondition_changed_back_should_clear_its_error() {
            // GIVEN two steps without placeholders, an apply refused because
            // the first step's precondition changed, which then changed back,
            // and the second step's precondition changed
            let f = fixture().await;
            f.create.set(|s| s.current = json!(0));
            f.update.set(|s| s.current = json!(0));
            let session = f.session().await;
            let draft = BundleDraft::new("investigation-start", "PROJ")
                .step("create", "create", json!({"summary": "Investigate"}))
                .step("update", "update", json!({"key": "K-1"}));
            let proposal = f.gate.propose(session, &draft).await.unwrap();
            f.create.set(|s| s.current = json!(1));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap_err();
            f.create.set(|s| s.current = json!(0));
            f.update.set(|s| s.current = json!(1));

            // WHEN it is applied again
            let result = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            // THEN only the second step keeps the reason
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::PreconditionChanged {
                    step: "update".into()
                }))
            );
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].error, None);
            assert_eq!(
                shown.steps[1].error.as_deref(),
                Some("precondition changed")
            );
        }

        #[tokio::test]
        async fn apply_unchanged_precondition_should_send() {
            let f = fixture().await;
            f.create.set(|s| s.current = json!({"duplicates": 0}));
            let proposal = f.proposal().await;

            let applied = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            assert_eq!(applied.status, ProposalStatus::Done);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_missing_placeholder_value_should_fail_the_step() {
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Done(json!({"id": 1}))));

            let applied = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            assert_eq!(applied.status, ProposalStatus::Stopped);
            assert_eq!(applied.steps[1].state, StepState::Failed);
            assert!(
                applied.steps[1]
                    .error
                    .as_ref()
                    .unwrap()
                    .starts_with("not sent: ")
            );
            assert!(
                applied.steps[1]
                    .error
                    .as_ref()
                    .unwrap()
                    .contains("has no value")
            );
            assert!(f.update.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_step_that_cannot_be_sent_should_fail_it_for_good() {
            // GIVEN an action that finds the filled request cannot be sent
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| {
                s.outcomes
                    .push_back(Outcome::NotSent("out of scope".into()))
            });

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN the step fails, nothing later is sent and applying again
            // cannot help
            assert_eq!(Next::of(&result), Next::Broken);
            let applied = result.unwrap();
            assert_eq!(applied.steps[0].state, StepState::Failed);
            assert_eq!(applied.steps[0].issue, Some(StepIssue::NotSent));
            assert_eq!(
                applied.steps[0].error.as_deref(),
                Some("not sent: out of scope")
            );
            assert!(f.update.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_without_the_action_should_fail_before_claiming() {
            let f = fixture().await;
            let proposal = f.proposal().await;
            let gate = Gate::new(f.store.clone(), f.clock.clone());

            let result = gate.apply(&apply(&proposal, "alice", "k1")).await;

            assert!(matches!(result, Err(GateError::NotFound(_))));
            assert_eq!(
                f.gate.show(&proposal.hash).await.unwrap().status,
                ProposalStatus::Pending
            );
        }

        #[tokio::test]
        async fn apply_concurrent_change_should_refuse() {
            for nth in [2, 3] {
                // GIVEN another apply bumps the version before the claim
                // (call 2) or before the first step is marked sending (3)
                let f = fixture().await;
                let proposal = f.proposal().await;
                f.store.fault(
                    nth,
                    Fault::Before(vec![
                        agdb::QueryBuilder::insert()
                            .values_uniform([("version", 7_u64).into()])
                            .search()
                            .index(PROPOSAL)
                            .value(proposal.hash.as_str())
                            .query()
                            .into(),
                    ]),
                );

                // WHEN it is applied
                let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

                // THEN it is refused and nothing is sent
                assert_eq!(result, Err(GateError::Refused(Refusal::Changed)), "{nth}");
                assert!(f.create.sent().is_empty());
            }
        }

        #[tokio::test]
        async fn apply_failing_store_should_fail() {
            let errors = with_each_call_failing(
                |f| Box::pin(async move { json!(f.proposal().await.hash) }),
                |f, hash| {
                    Box::pin(async move {
                        let proposal = f.gate.show(hash.as_str().unwrap()).await?;
                        f.gate.apply(&apply(&proposal, "alice", "k1")).await
                    })
                },
            )
            .await;

            assert_eq!(errors.len(), 9);
            assert!(errors.iter().all(|e| matches!(e, GateError::Store(_))));
        }

        /// Applies the proposal `hash`, which stops or is refused.
        fn apply_until_stopped<'a>(
            f: &'a common::Fixture,
            hash: &'a Value,
        ) -> agdb_gate::BoxFuture<'a, Result<(), GateError>> {
            Box::pin(async move {
                let proposal = f.gate.show(hash.as_str().unwrap()).await?;
                match f.gate.apply(&apply(&proposal, "alice", "k1")).await {
                    Err(GateError::Refused(_)) => Ok(()),
                    Ok(p) if p.status == ProposalStatus::Stopped => Ok(()),
                    Ok(_) => Err(GateError::Invalid("not stopped".into())),
                    Err(error) => Err(error),
                }
            })
        }

        fn all_store_errors(errors: &[GateError]) -> bool {
            !errors.is_empty() && errors.iter().all(|e| matches!(e, GateError::Store(_)))
        }

        #[tokio::test]
        async fn apply_failing_store_while_refusing_a_changed_precondition_should_fail() {
            let errors = with_each_call_failing(
                |f| {
                    Box::pin(async move {
                        f.create.set(|s| s.current = json!(0));
                        let proposal = f.proposal().await;
                        f.create.set(|s| s.current = json!(1));
                        json!(proposal.hash)
                    })
                },
                apply_until_stopped,
            )
            .await;

            assert!(all_store_errors(&errors), "{errors:?}");
        }

        #[tokio::test]
        async fn apply_failing_store_while_refusing_an_unknown_step_should_fail() {
            let errors = with_each_call_failing(
                |f| {
                    Box::pin(async move {
                        f.create
                            .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
                        let proposal = f.proposal().await;
                        f.gate
                            .apply(&apply(&proposal, "alice", "k0"))
                            .await
                            .unwrap();
                        json!(proposal.hash)
                    })
                },
                apply_until_stopped,
            )
            .await;

            assert!(all_store_errors(&errors), "{errors:?}");
        }

        #[tokio::test]
        async fn apply_failing_store_while_failing_a_placeholder_should_fail() {
            let errors = with_each_call_failing(
                |f| {
                    Box::pin(async move {
                        f.create
                            .set(|s| s.outcomes.push_back(Outcome::Done(json!({}))));
                        json!(f.proposal().await.hash)
                    })
                },
                apply_until_stopped,
            )
            .await;

            assert!(all_store_errors(&errors), "{errors:?}");
        }

        #[tokio::test]
        async fn apply_lost_response_of_the_claim_should_continue() {
            // GIVEN the claim commits but its response is lost
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.store.fault(3, Fault::FailAfterCommit);

            // WHEN it is applied
            let applied = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            // THEN the claim counts as taken and the bundle is sent once
            assert_eq!(applied.status, ProposalStatus::Done);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_same_request_twice_at_once_should_send_once() {
            // GIVEN two copies of one request in the same millisecond
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| s.yields = true);
            let request = Apply {
                approver: &YieldingApprover,
                ..apply(&proposal, "alice", "k1")
            };

            // WHEN both are applied concurrently
            let (first, second) = tokio::join!(f.gate.apply(&request), f.gate.apply(&request));

            // THEN one sends the bundle once and the other is refused
            let results = [first, second];
            let done = results
                .iter()
                .filter(|r| matches!(r, Ok(p) if p.status == ProposalStatus::Done))
                .count();
            assert_eq!(done, 1, "{results:?}");
            assert!(results.iter().any(|r| matches!(
                r,
                Err(GateError::Refused(Refusal::Changed | Refusal::InProgress))
            )));
            assert_eq!(f.create.sent().len(), 1);
            assert_eq!(f.gate.audit(&proposal.hash).await.unwrap().len(), 2);
        }

        #[tokio::test]
        async fn apply_claim_lost_while_sending_should_still_audit_the_step() {
            // GIVEN the claim is taken over while the first step is sent
            let f = fixture().await;
            let proposal = f.proposal().await;
            // WHY: calls 1 to 4 show, allocate the claim, claim and mark the
            // step sending; call 5 records it.
            f.store.fault(
                5,
                Fault::Before(vec![
                    QueryBuilder::insert()
                        .values([[("version", 99_u64).into()]])
                        .search()
                        .index(PROPOSAL)
                        .value(proposal.hash.as_str())
                        .query()
                        .into(),
                ]),
            );

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN it reports the lost claim and the sent step is audited
            assert_eq!(result, Err(GateError::Refused(Refusal::Changed)));
            assert_eq!(f.create.sent().len(), 1);
            let audit = f.gate.audit(&proposal.hash).await.unwrap();
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].status, StepState::Done);
        }

        /// Loses alice's claim while the create step is sent, so that only
        /// the audit records it done, then lets her take over after the
        /// lease, which marks the step unknown.
        async fn audited_done_but_unknown(f: &common::Fixture, proposal: &Proposal) {
            f.store.fault(
                5,
                Fault::Before(vec![
                    QueryBuilder::insert()
                        .values([[("version", 99_u64).into()]])
                        .search()
                        .index(PROPOSAL)
                        .value(proposal.hash.as_str())
                        .query()
                        .into(),
                ]),
            );
            f.gate
                .apply(&apply(proposal, "alice", "k1"))
                .await
                .unwrap_err();
            f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
            f.gate
                .apply(&apply(proposal, "alice", "k2"))
                .await
                .unwrap_err();
        }

        #[tokio::test]
        async fn apply_delayed_confirmation_after_intervening_attempt_should_refuse() {
            // GIVEN a confirmed resend that also timed out
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| {
                s.outcomes.extend([
                    Outcome::Unknown("first".into()),
                    Outcome::Unknown("second".into()),
                ])
            });
            let original = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let mut confirmation = apply(&proposal, "alice", "k2");
            confirmation.confirm_not_sent_version = Some(original.version);
            f.gate.apply(&confirmation).await.unwrap();

            // WHEN a different request intervenes before a delayed duplicate arrives
            f.gate
                .apply(&apply(&proposal, "alice", "k3"))
                .await
                .unwrap_err();
            let before = f.gate.show(&proposal.hash).await.unwrap();
            let result = f.gate.apply(&confirmation).await;

            // THEN the duplicate cannot claim the proposal or send a third request
            assert_eq!(result, Err(GateError::Refused(Refusal::StaleConfirmation)));
            assert_eq!(f.gate.show(&proposal.hash).await.unwrap(), before);
            assert_eq!(f.create.sent().len(), 2);
        }

        #[tokio::test]
        async fn apply_confirmation_with_wrong_version_should_require_fresh_review() {
            // GIVEN an unknown step and a confirmation for a future version
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("lost".into())));
            let stopped = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version = Some(stopped.version + 1);

            // WHEN it is applied
            let result = f.gate.apply(&retry).await;

            // THEN the caller must review the current proposal
            assert_eq!(result, Err(GateError::Refused(Refusal::StaleConfirmation)));
            assert_eq!(Next::of(&result), Next::Refused);
            assert_eq!(f.gate.show(&proposal.hash).await.unwrap(), stopped);
            assert_eq!(f.create.sent().len(), 1);
        }

        async fn audited_conflict() -> (common::Fixture, Proposal) {
            // GIVEN an audited success that confirmation could not reconcile
            let f = fixture().await;
            let proposal = f.proposal().await;
            audited_done_but_unknown(&f, &proposal).await;
            let mut confirmed = apply(&proposal, "alice", "k3");
            confirmed.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            assert_eq!(Next::of(&f.gate.apply(&confirmed).await), Next::Broken);
            (f, proposal)
        }

        #[tokio::test]
        async fn apply_audited_success_with_a_missing_lookup_should_remain_broken() {
            let (f, proposal) = audited_conflict().await;

            // WHEN the lookup finds nothing without another confirmation
            let result = f.gate.apply(&apply(&proposal, "alice", "k4")).await;

            // THEN the conflict stays for a person to resolve
            assert_eq!(Next::of(&result), Next::Broken);
            assert_eq!(Next::of(&f.gate.show(&proposal.hash).await), Next::Broken);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_audited_success_with_a_failing_lookup_should_remain_broken() {
            let (f, proposal) = audited_conflict().await;

            // WHEN the lookup fails without another confirmation
            f.create.set(|s| s.lookup_error = true);
            let result = f.gate.apply(&apply(&proposal, "alice", "k4")).await;

            // THEN the conflict stays for a person to resolve
            assert_eq!(Next::of(&result), Next::Broken);
            assert_eq!(Next::of(&f.gate.show(&proposal.hash).await), Next::Broken);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_audited_success_should_resolve_when_the_lookup_finds_it() {
            let (f, proposal) = audited_conflict().await;

            // WHEN the lookup finds the result
            f.create.set(|s| s.lookup = Some(json!({"key":"K-1"})));
            let done = f
                .gate
                .apply(&apply(&proposal, "alice", "k4"))
                .await
                .unwrap();

            // THEN the step is done without sending again
            assert_eq!(done.status, ProposalStatus::Done);
            assert_eq!(done.steps[0].issue, None);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_delayed_sending_commit_should_not_execute_after_lease_expiry() {
            // GIVEN the fourth call commits Sending but delays its response
            let f = fixture().await;
            let proposal = f.proposal().await;
            let (committed, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            f.store
                .fault(4, Fault::HoldCommit(committed.clone(), resume.clone()));
            let request = apply(&proposal, "alice", "k1");

            // WHEN the response arrives after lease expiry
            let (result, ()) = tokio::join!(f.gate.apply(&request), async {
                committed.notified().await;
                f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                resume.notify_one();
            });

            // THEN nothing is sent, the step is pending again and the next
            // apply sends it
            assert_eq!(result, Err(GateError::Refused(Refusal::LeaseElapsed)));
            assert_eq!(Next::of(&result), Next::Retry);
            assert!(f.create.sent().is_empty());
            let stopped = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(stopped.status, ProposalStatus::Stopped);
            assert_eq!(stopped.steps[0].state, StepState::Pending);
            let resumed = f.gate.apply(&apply(&proposal, "alice", "k2")).await;
            assert_eq!(Next::of(&resumed), Next::Done);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_confirmed_step_audited_as_done_should_refuse() {
            // GIVEN a step marked unknown that a lost apply audited as done
            let f = fixture().await;
            let proposal = f.proposal().await;
            audited_done_but_unknown(&f, &proposal).await;

            // WHEN a person confirms it was not sent
            let mut confirmed = apply(&proposal, "alice", "k3");
            confirmed.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let result = f.gate.apply(&confirmed).await;

            // THEN it is refused, not sent again and left to a person
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::AuditedDone {
                    step: "create".into()
                }))
            );
            assert_eq!(Next::of(&result), Next::Broken);
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(Next::of(&Ok(shown.clone())), Next::Broken);
            assert_eq!(
                shown.steps[0].error.as_deref(),
                Some("not found, but audited as done by an apply that lost its claim")
            );
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_confirmed_and_failing_audit_read_should_fail() {
            // GIVEN a step marked unknown and a store that fails reading the
            // audit
            let f = fixture().await;
            let proposal = f.proposal().await;
            audited_done_but_unknown(&f, &proposal).await;
            // WHY: calls 1 to 3 show, allocate the claim and claim; call 4
            // reads the audit.
            let version = f.gate.show(&proposal.hash).await.unwrap().version;
            f.store.fault(4, Fault::Fail);

            // WHEN a person confirms it was not sent
            let mut confirmed = apply(&proposal, "alice", "k3");
            confirmed.confirm_not_sent_version = Some(version);
            let result = f.gate.apply(&confirmed).await;

            // THEN the store error is reported and nothing is sent again
            assert!(matches!(result, Err(GateError::Store(_))));
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_failing_record_of_a_sent_step_should_still_audit_it() {
            // GIVEN the store fails recording the sent create step
            let f = fixture().await;
            let proposal = f.proposal().await;
            // WHY: calls 1 to 4 show, allocate the claim, claim and mark the
            // step sending; call 5 records it.
            f.store.fault(5, Fault::Fail);

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN the store error is reported and the sent step is audited
            assert!(matches!(result, Err(GateError::Store(_))));
            assert_eq!(f.create.sent().len(), 1);
            let audit = f.gate.audit(&proposal.hash).await.unwrap();
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].status, StepState::Done);
        }

        #[tokio::test]
        async fn apply_claim_lost_and_failing_audit_should_fail() {
            // GIVEN the claim is taken over while the first step is sent and
            // the store fails when the step is audited after that
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.store.fault(
                5,
                Fault::Before(vec![
                    QueryBuilder::insert()
                        .values([[("version", 99_u64).into()]])
                        .search()
                        .index(PROPOSAL)
                        .value(proposal.hash.as_str())
                        .query()
                        .into(),
                ]),
            );
            // WHY: call 6 reads the proposal back after the refused write,
            // call 7 inserts the audit entry.
            f.store.fault(7, Fault::Fail);

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN it reports the store error
            assert!(matches!(result, Err(GateError::Store(_))));
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_precondition_changed_during_send_should_stop_before_next_step() {
            // GIVEN two concrete requests and a slow first write
            let f = fixture().await;
            let draft = BundleDraft::new("start", "tracker")
                .step("create", "create", json!({}))
                .step("update", "update", json!({"key": "K-1"}));
            let proposal = f.gate.propose(f.session().await, &draft).await.unwrap();
            let (sent, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            f.create
                .set(|s| s.pause = Some((sent.clone(), resume.clone())));

            // WHEN the second request becomes stale after preflight
            let request = apply(&proposal, "alice", "k1");
            let (result, ()) = tokio::join!(f.gate.apply(&request), async {
                sent.notified().await;
                f.update.set(|s| s.current = json!(1));
                resume.notify_one();
            });

            // THEN the first write stays done and the second is refused
            assert_eq!(Next::of(&result), Next::Partial);
            assert_eq!(Next::of(&f.gate.show(&proposal.hash).await), Next::Partial);
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::Partial {
                    step: "update".into()
                }))
            );
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.status, ProposalStatus::Stopped);
            assert_eq!(shown.steps[0].state, StepState::Done);
            assert!(f.update.sent().is_empty());
        }

        async fn concrete_bundle(f: &common::Fixture) -> Proposal {
            let draft = BundleDraft::new("start", "tracker")
                .step("create", "create", json!({}))
                .step("update", "update", json!({"key":"K-1"}));
            f.gate.propose(f.session().await, &draft).await.unwrap()
        }

        async fn fail_confirmed_preflight(f: &common::Fixture, proposal: &Proposal) {
            f.update
                .set(|s| s.precondition_error = Some("offline".into()));
            let mut retry = apply(proposal, "alice", "confirmed");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let result = f.gate.apply(&retry).await;
            assert_eq!(Next::of(&result), Next::Check);
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].state, StepState::Unknown);
            assert_eq!(
                shown.steps[1].error.as_deref(),
                Some("precondition failed: offline")
            );
            assert_eq!(Next::of(&Ok(shown)), Next::Check);
            f.update.set(|s| s.precondition_error = None);
        }

        #[tokio::test]
        async fn apply_after_interrupted_confirmation_should_reconcile_before_sending() {
            // GIVEN a lost response and a confirmed retry stopped by a later precondition
            let f = fixture().await;
            let proposal = concrete_bundle(&f).await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            fail_confirmed_preflight(&f, &proposal).await;

            // WHEN another attempt misses the write and a later lookup finds it
            let missed = f.gate.apply(&apply(&proposal, "alice", "k2")).await;
            f.create.set(|s| s.lookup = Some(json!({"key":"K-1"})));
            let found = f
                .gate
                .apply(&apply(&proposal, "alice", "k3"))
                .await
                .unwrap();

            // THEN the earlier confirmation did not authorize another send
            assert_eq!(Next::of(&missed), Next::Check);
            assert_eq!(found.status, ProposalStatus::Done);
            assert_eq!(f.create.sent().len(), 1);
            assert_eq!(f.update.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_discard_after_interrupted_confirmation_should_require_review() {
            // GIVEN a confirmed retry stopped before sending
            let f = fixture().await;
            let proposal = concrete_bundle(&f).await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            fail_confirmed_preflight(&f, &proposal).await;

            // WHEN the proposal is discarded
            let discarded = f.gate.discard(&proposal.hash).await;

            // THEN the original operation still requires review
            assert_eq!(Next::of(&discarded), Next::Partial);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_late_success_after_failed_preflight_should_block_another_confirmation() {
            // GIVEN a slow worker whose write is still invisible to lookup
            let f = fixture().await;
            let proposal = concrete_bundle(&f).await;
            let first = apply(&proposal, "alice", "k1");
            let (sent, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            f.create
                .set(|s| s.pause = Some((sent.clone(), resume.clone())));

            // WHEN the worker succeeds after a confirmed retry failed preflight
            let (late, ()) = tokio::join!(f.gate.apply(&first), async {
                sent.notified().await;
                f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                f.gate
                    .apply(&apply(&proposal, "alice", "k2"))
                    .await
                    .unwrap_err();
                fail_confirmed_preflight(&f, &proposal).await;
                resume.notify_one();
            });
            let mut retry = apply(&proposal, "alice", "k3");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let result = f.gate.apply(&retry).await;

            // THEN the late audit prevents a duplicate
            assert_eq!(late, Err(GateError::Refused(Refusal::Changed)));
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::AuditedDone {
                    step: "create".into()
                }))
            );
            assert_eq!(f.create.sent().len(), 1);
            assert!(f.update.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_rejected_confirmation_should_preserve_the_original_uncertainty() {
            // GIVEN a lost response and a scope check that now rejects the request
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            f.create.set(|s| {
                s.validation_error = Some(ValidationError::Refused("outside scope".into()))
            });

            // WHEN a confirmed retry fails validation and the scope is later restored
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let stopped = f.gate.apply(&retry).await.unwrap();
            f.create.set(|s| s.validation_error = None);
            let result = f.gate.apply(&apply(&proposal, "alice", "k3")).await;

            // THEN the rejected attempt is audited but the first send remains unresolved
            assert_eq!(stopped.steps[0].state, StepState::Unknown);
            assert_eq!(
                f.gate
                    .audit(&proposal.hash)
                    .await
                    .unwrap()
                    .last()
                    .unwrap()
                    .status,
                StepState::Failed
            );
            assert_eq!(Next::of(&result), Next::Check);
            assert_eq!(f.create.sent().len(), 1);
            // AND the refused retry is not left to be confirmed again
            assert_eq!(Next::of(&Ok(stopped)), Next::Broken);
        }

        #[tokio::test]
        async fn apply_takeover_during_final_audit_should_fence_the_confirmed_retry() {
            // GIVEN a confirmed retry waiting for the final audit read
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let (reading, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            // WHY: the fifth store call follows show, allocation, claim and the first audit.
            f.store
                .fault(5, Fault::HoldRead(reading.clone(), resume.clone()));

            // WHEN the lease expires and another worker takes over during that read
            let (stale, recovery) = tokio::join!(f.gate.apply(&retry), async {
                reading.notified().await;
                f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                let recovery = f.gate.apply(&apply(&proposal, "alice", "k3")).await;
                resume.notify_one();
                recovery
            });

            // THEN the old worker loses the version check before execution
            assert_eq!(stale, Err(GateError::Refused(Refusal::Changed)));
            assert_eq!(Next::of(&recovery), Next::Check);
            assert_eq!(f.create.sent().len(), 1);
            assert!(f.update.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_default_validation_should_accept_the_filled_request() {
            // GIVEN a consumer that uses the default JSON validation
            let f = fixture().await;
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_workflow(common::workflow())
                .with_action(f.create.clone())
                .with_action(Arc::new(Echo));
            let draft = BundleDraft::new("start", "tracker")
                .step("create", "create", json!({}))
                .step("echo", "echo", json!({"ticket":"{steps.create.key}"}));
            let proposal = gate.propose(f.session().await, &draft).await.unwrap();

            // WHEN the template is resolved and validated
            let done = gate.apply(&apply(&proposal, "alice", "k1")).await.unwrap();

            // THEN the action receives the resolved target
            assert_eq!(done.steps[1].output, json!({"ticket":"K-1"}));
        }

        #[tokio::test]
        async fn apply_rejected_filled_request_should_stop_before_sending_the_update() {
            // GIVEN an update whose target is unknown until the create completes
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.update.set(|s| {
                s.validation_error = Some(ValidationError::Refused("outside scope".into()))
            });

            // WHEN the filled update fails its scope check
            let stopped = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            // THEN the gate retains the create and records the unsent update
            assert_eq!(stopped.status, ProposalStatus::Stopped);
            assert_eq!(stopped.steps[0].state, StepState::Done);
            assert_eq!(stopped.steps[1].issue, Some(StepIssue::NotSent));
            assert!(f.update.sent().is_empty());
        }

        async fn failing_store_recording_rejection(draft: BundleDraft) {
            let f = fixture().await;
            let proposal = f.gate.propose(f.session().await, &draft).await.unwrap();
            f.create.set(|s| {
                s.validation_error = Some(ValidationError::Refused("outside scope".into()))
            });
            // WHY: the fourth call records the refusal after show, allocation and claim.
            f.store.fault(4, Fault::Fail);

            // WHEN persisting the rejection fails
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN the fallback audit records the rejection without any external writes
            assert!(matches!(result, Err(GateError::Store(_))));
            assert!(f.create.sent().is_empty());
            assert!(f.update.sent().is_empty());
            let audit = f.gate.audit(&proposal.hash).await.unwrap();
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].status, StepState::Failed);
        }

        #[tokio::test]
        async fn apply_failing_store_recording_validation_rejection_should_never_send() {
            // GIVEN a single request refused by its scope check
            failing_store_recording_rejection(BundleDraft::new("start", "tracker").step(
                "create",
                "create",
                json!({}),
            ))
            .await;
        }

        #[tokio::test]
        async fn apply_failing_store_recording_preflight_rejection_should_never_send() {
            // GIVEN a bundle whose first step is refused at the preflight
            failing_store_recording_rejection(
                BundleDraft::new("start", "tracker")
                    .step("create", "create", json!({}))
                    .step("update", "update", json!({})),
            )
            .await;
        }

        #[tokio::test]
        async fn apply_failing_final_audit_should_keep_the_original_write_unknown() {
            // GIVEN a confirmed retry whose second audit read fails
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            let stopped = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version = Some(stopped.version);
            f.store.fault(5, Fault::Fail);

            // WHEN the first audit succeeds but the final check fails
            let result = f.gate.apply(&retry).await;

            // THEN the original write remains unresolved and is never resent
            assert!(matches!(result, Err(GateError::Store(_))));
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].state, StepState::Unknown);
            assert_eq!(f.create.sent().len(), 1);
            assert!(f.update.sent().is_empty());
        }

        async fn retry_during_late_success(
            fail_record: bool,
        ) -> (common::Fixture, Proposal, Result<Proposal, GateError>) {
            // GIVEN a worker still sending after recovery marked its step unknown
            let f = fixture().await;
            let proposal = f.proposal().await;
            let first = apply(&proposal, "alice", "k1");
            let (sent, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            let (checked, proceed) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            f.create
                .set(|s| s.pause = Some((sent.clone(), resume.clone())));

            // WHEN the worker records success after the retry's first audit read
            let (late, retry) = tokio::join!(
                async {
                    let late = f.gate.apply(&first).await;
                    if fail_record {
                        // WHY: the paused audit already took its call number. The next call stores the conflict.
                        f.store.fault(1, Fault::Fail);
                    }
                    proceed.notify_one();
                    late
                },
                async {
                    sent.notified().await;
                    f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                    f.gate
                        .apply(&apply(&proposal, "alice", "k2"))
                        .await
                        .unwrap_err();
                    let mut retry = apply(&proposal, "alice", "k3");
                    retry.confirm_not_sent_version =
                        Some(f.gate.show(&proposal.hash).await.unwrap().version);
                    // WHY: show, allocate, claim and the first audit precede the final audit.
                    f.store
                        .fault(5, Fault::Wait(checked.clone(), proceed.clone()));
                    let (result, ()) = tokio::join!(f.gate.apply(&retry), async {
                        checked.notified().await;
                        resume.notify_one();
                    });
                    result
                }
            );

            assert_eq!(late, Err(GateError::Refused(Refusal::Changed)));
            (f, proposal, retry)
        }

        #[tokio::test]
        async fn apply_failing_store_recording_late_success_conflict_should_block_the_resend() {
            // WHEN the final audit finds success but the conflict cannot be stored
            let (f, proposal, result) = retry_during_late_success(true).await;

            // THEN the store error leaves the original audit intact and nothing is resent
            assert!(matches!(result, Err(GateError::Store(_))));
            assert!(
                f.gate
                    .audit(&proposal.hash)
                    .await
                    .unwrap()
                    .iter()
                    .any(|entry| entry.status == StepState::Done)
            );
            assert_eq!(f.create.sent().len(), 1);
            assert!(f.update.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_success_audited_after_confirmation_should_block_the_resend() {
            let (f, proposal, retry) = retry_during_late_success(false).await;

            // THEN the final audit check prevents a duplicate external write
            assert_eq!(
                retry,
                Err(GateError::Refused(Refusal::AuditedDone {
                    step: "create".into()
                }))
            );
            assert_eq!(Next::of(&f.gate.show(&proposal.hash).await), Next::Broken);
            assert_eq!(f.create.sent().len(), 1);
            assert!(f.update.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_takeover_during_send_should_audit_late_success_without_resending() {
            // GIVEN an external write still in flight
            let f = fixture().await;
            let proposal = f.proposal().await;
            let (sent, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            f.create
                .set(|s| s.pause = Some((sent.clone(), resume.clone())));
            let first = apply(&proposal, "alice", "k1");

            // WHEN recovery finds nothing before the first write returns
            let (late, recovery) = tokio::join!(f.gate.apply(&first), async {
                sent.notified().await;
                f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                let result = f.gate.apply(&apply(&proposal, "alice", "k2")).await;
                resume.notify_one();
                result
            });

            // THEN the late success is audited and blocks a confirmed retry
            assert_eq!(late, Err(GateError::Refused(Refusal::Changed)));
            assert_eq!(
                recovery,
                Err(GateError::Refused(Refusal::UnknownStep {
                    step: "create".into()
                }))
            );
            let mut retry = apply(&proposal, "alice", "k3");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            assert_eq!(
                f.gate.apply(&retry).await,
                Err(GateError::Refused(Refusal::AuditedDone {
                    step: "create".into()
                }))
            );
            assert_eq!(f.create.sent().len(), 1);
            assert!(f.update.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_taking_over_with_a_copy_read_before_the_last_write_should_refuse() {
            // GIVEN alice's first apply sends the create step beyond its
            // lease and her second apply reads the proposal meanwhile
            let f = fixture().await;
            let proposal = f.proposal().await;
            let (sent, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            let (read, claim) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            let first_done = Arc::new(Notify::new());
            f.create.set(|state| {
                state.pause = Some((sent.clone(), resume.clone()));
                state.lookup = Some(json!({"key": "K-1"}));
            });
            let first = apply(&proposal, "alice", "k1");
            let second = apply(&proposal, "alice", "k2");

            // WHEN the first apply finishes before the second one claims
            let (first, second) = tokio::join!(
                async {
                    let result = f.gate.apply(&first).await;
                    first_done.notify_one();
                    result
                },
                async {
                    sent.notified().await;
                    f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                    // WHY: call 1 reads the proposal, call 2 allocates the
                    // claim id.
                    f.store.fault(2, Fault::Wait(read.clone(), claim.clone()));
                    let (second, ()) = tokio::join!(f.gate.apply(&second), async {
                        read.notified().await;
                        resume.notify_one();
                        first_done.notified().await;
                        claim.notify_one();
                    });
                    second
                }
            );

            // THEN the second apply is refused and nothing is sent again
            assert_eq!(first.unwrap().status, ProposalStatus::Done);
            assert_eq!(second, Err(GateError::Refused(Refusal::Changed)));
            assert_eq!(f.create.sent().len(), 1);
            assert_eq!(f.update.sent().len(), 1);
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.status, ProposalStatus::Done);
        }

        #[tokio::test]
        async fn apply_repeated_by_a_refused_actor_should_refuse() {
            // GIVEN a done proposal
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            // WHEN mallory repeats the request
            let result = f.gate.apply(&apply(&proposal, "mallory", "k1")).await;

            // THEN the approver refuses it before the proposal is returned
            assert!(matches!(
                result,
                Err(GateError::Refused(Refusal::Approver(_)))
            ));
        }

        #[tokio::test]
        async fn apply_refused_before_sending_and_expired_should_refuse() {
            // GIVEN an apply refused after its claim because the remote state
            // changed, and the remote state changed back later
            let f = fixture().await;
            f.create.set(|s| s.current = json!(0));
            let proposal = f.proposal().await;
            f.create.set(|s| s.current = json!(1));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap_err();
            f.create.set(|s| s.current = json!(0));
            f.clock.advance(DEFAULT_TTL + Duration::from_millis(1));

            // WHEN it is applied after the approval expired
            let result = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            // THEN it is refused and nothing is sent
            assert_eq!(result, Err(GateError::Refused(Refusal::Expired)));
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_failed_first_step_and_expired_should_refuse() {
            // GIVEN the first step failed, so nothing took effect
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Failed("rejected".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            f.clock.advance(DEFAULT_TTL + Duration::from_millis(1));

            // WHEN it is applied after the approval expired
            let result = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            // THEN it is refused and nothing more is sent
            assert_eq!(result, Err(GateError::Refused(Refusal::Expired)));
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_failing_claim_and_read_back_should_fail() {
            // GIVEN the claim fails and so does reading the proposal back
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.store.fault(3, Fault::Fail);
            f.store.fault(4, Fault::Fail);

            // WHEN it is applied
            let error = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap_err();

            // THEN the read error is reported and nothing is sent
            assert!(matches!(error, GateError::Store(_)));
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_discarded_during_send_should_require_review_even_after_late_success() {
            // GIVEN a worker whose external write is still in flight
            let f = fixture().await;
            let proposal = f.proposal().await;
            let (sent, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            f.create
                .set(|s| s.pause = Some((sent.clone(), resume.clone())));
            let first = apply(&proposal, "alice", "k1");

            // WHEN the proposal is discarded after the lease expires
            let (late, discarded) = tokio::join!(f.gate.apply(&first), async {
                sent.notified().await;
                f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                let discarded = f.gate.discard(&proposal.hash).await;
                resume.notify_one();
                discarded
            });

            // THEN the discarded record and later apply both warn of possible writes
            assert_eq!(late, Err(GateError::Refused(Refusal::Changed)));
            assert_eq!(Next::of(&discarded), Next::Partial);
            let retry = f.gate.apply(&apply(&proposal, "alice", "k2")).await;
            assert_eq!(Next::of(&retry), Next::Partial);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_missing_output_on_resume_should_stop_before_retrying_the_middle_step() {
            // GIVEN a completed step without the requested field and a failed middle step
            let f = fixture().await;
            let draft = BundleDraft::new("start", "tracker")
                .step("create", "create", json!({}))
                .step("middle", "update", json!({}))
                .step("last", "update", json!({"key":"{steps.create.missing}"}));
            let proposal = f.gate.propose(f.session().await, &draft).await.unwrap();
            f.update
                .set(|s| s.outcomes.push_back(Outcome::Failed("offline".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            // WHEN preflight has the create output available
            let stopped = f
                .gate
                .apply(&apply(&proposal, "alice", "k2"))
                .await
                .unwrap();

            // THEN filling the last request fails before any additional writes
            assert_eq!(stopped.steps[2].issue, Some(StepIssue::NotSent));
            assert_eq!(f.update.sent().len(), 1);
        }

        async fn discarded_after(f: common::Fixture) {
            let proposal = f.proposal().await;
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let discarded = f.gate.discard(&proposal.hash).await;

            // WHEN someone tries to apply it again
            let result = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            // THEN both responses require review before proposing more work
            assert_eq!(Next::of(&discarded), Next::Partial);
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::DiscardedWithEffects))
            );
            assert_eq!(Next::of(&result), Next::Partial);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_discarded_after_an_unknown_write_should_require_review() {
            // GIVEN a discarded bundle whose first write is unknown
            let f = fixture().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            discarded_after(f).await;
        }

        #[tokio::test]
        async fn apply_discarded_after_a_completed_write_should_require_review() {
            // GIVEN a discarded bundle whose first write completed
            let f = fixture().await;
            f.update
                .set(|s| s.outcomes.push_back(Outcome::Failed("blocked".into())));
            discarded_after(f).await;
        }

        #[tokio::test]
        async fn apply_earlier_read_failure_should_clear_a_later_stale_issue() {
            // GIVEN a prior refusal caused by the second step
            let f = fixture().await;
            let draft = BundleDraft::new("start", "tracker")
                .step("create", "create", json!({}))
                .step("update", "update", json!({}));
            let proposal = f.gate.propose(f.session().await, &draft).await.unwrap();
            f.update.set(|s| s.current = json!(1));
            let stale = f.gate.apply(&apply(&proposal, "alice", "k1")).await;
            assert_eq!(Next::of(&stale), Next::ProposeAgain);

            // WHEN the next attempt cannot read the first precondition
            f.create
                .set(|s| s.precondition_error = Some("offline".into()));
            let result = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            // THEN both the result and persisted state describe this attempt
            assert_eq!(Next::of(&result), Next::Retry);
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[1].issue, None);
            assert_eq!(shown.steps[1].error, None);
            assert_eq!(Next::of(&Ok(shown)), Next::Retry);
        }

        #[tokio::test]
        async fn apply_discarded_should_refuse() {
            let f = fixture().await;
            let proposal = f.proposal().await;

            let discarded = f.gate.discard(&proposal.hash).await.unwrap();
            let applied = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            assert_eq!(discarded.status, ProposalStatus::Discarded);
            assert_eq!(Next::of(&Ok(discarded)), Next::ProposeAgain);
            assert_eq!(applied, Err(GateError::Refused(Refusal::Discarded)));
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_discarded_after_it_was_read_should_refuse() {
            // GIVEN the proposal is discarded while its approver is asked
            let f = fixture().await;
            let proposal = f.proposal().await;
            let approver = DiscardingApprover { gate: &f.gate };

            // WHEN it is applied
            let result = f
                .gate
                .apply(&Apply {
                    approver: &approver,
                    ..apply(&proposal, "alice", "k1")
                })
                .await;

            // THEN the claim is refused, nothing is sent and it stays discarded
            assert_eq!(result, Err(GateError::Refused(Refusal::Changed)));
            assert!(f.create.sent().is_empty());
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.status, ProposalStatus::Discarded);
        }

        #[tokio::test]
        async fn apply_approver_should_be_asked_with_the_actor_and_the_stored_proposal() {
            // GIVEN an approver recording what it is asked
            let f = fixture().await;
            let proposal = f.proposal().await;
            let approver = RecordingApprover::default();

            // WHEN the proposal is applied
            let applied = f
                .gate
                .apply(&Apply {
                    approver: &approver,
                    ..apply(&proposal, "alice", "k1")
                })
                .await
                .unwrap();

            // THEN it was asked once, about alice and the stored proposal
            assert_eq!(applied.status, ProposalStatus::Done);
            assert_eq!(
                *approver.asked.lock().unwrap(),
                vec![(
                    "alice".to_string(),
                    proposal.hash.clone(),
                    proposal.op.clone(),
                    proposal.target.clone()
                )]
            );
        }

        #[tokio::test]
        async fn apply_with_a_transition_should_move_the_session_in_the_write_that_marks_it_done() {
            // GIVEN a bundle that starts its session
            let f = fixture().await;
            let session = f.session().await;
            let proposal = f
                .gate
                .propose(session, &bundle().with_transition("start"))
                .await
                .unwrap();

            // WHEN it is applied
            let applied = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            // THEN it is done and the session moved
            assert_eq!(applied.status, ProposalStatus::Done);
            assert_eq!(applied.event, "start");
            assert_eq!(
                f.gate.session(session).await.unwrap().state,
                "investigating"
            );
        }

        #[tokio::test]
        async fn apply_with_a_transition_the_session_can_no_longer_take_should_refuse_before_sending()
         {
            // GIVEN a bundle that starts its session, which was started since
            let f = fixture().await;
            let session = f.session().await;
            let proposal = f
                .gate
                .propose(session, &bundle().with_transition("start"))
                .await
                .unwrap();
            f.gate.transition(session, "start", None).await.unwrap();

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN it is refused and nothing is sent
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::Transition {
                    state: "investigating".into(),
                    event: "start".into()
                }))
            );
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_with_a_transition_refused_after_sending_should_stop_until_the_session_can_take_it()
         {
            // GIVEN the session is started by someone else while the steps
            // are sent
            let f = fixture().await;
            let session = f.session().await;
            let proposal = f
                .gate
                .propose(session, &bundle().with_transition("start"))
                .await
                .unwrap();
            // WHY: calls 1 to 4 show, read the session, allocate the claim and
            // claim; calls 5 to 8 send the two steps; call 9 reads the
            // session to take the event.
            f.store.fault(
                9,
                change_session(session, vec![("state", "investigating").into()]),
            );

            // WHEN it is applied, then applied again once the session is back
            // in its initial state
            let unfinished = f.gate.apply(&apply(&proposal, "alice", "k1")).await;
            let stopped = f.gate.show(&proposal.hash).await.unwrap();
            f.overwrite(SESSION, session.into(), vec![("state", "draft").into()])
                .await;
            let applied = f
                .gate
                .apply(&apply(&proposal, "alice", "k2"))
                .await
                .unwrap();

            // THEN it stops with its steps done, then completes without
            // sending them again
            assert_eq!(Next::of(&unfinished), Next::Unfinished);
            assert_eq!(unfinished.unwrap().status, ProposalStatus::Stopped);
            assert_eq!(stopped.status, ProposalStatus::Stopped);
            assert!(stopped.steps.iter().all(|s| s.state == StepState::Done));
            assert_eq!(applied.status, ProposalStatus::Done);
            assert_eq!(
                f.gate.session(session).await.unwrap().state,
                "investigating"
            );
            assert_eq!(f.create.sent().len(), 1);
            assert_eq!(f.update.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_with_a_transition_and_the_session_changed_meanwhile_should_take_it_again() {
            // GIVEN the session's data changes while the last write is made
            let f = fixture().await;
            let session = f.session().await;
            let proposal = f
                .gate
                .propose(session, &bundle().with_transition("start"))
                .await
                .unwrap();
            // WHY: call 9 reads the session, call 10 allocates the write id,
            // call 11 writes the proposal and the session.
            f.store.fault(
                11,
                change_session(
                    session,
                    vec![
                        ("version", 7_u64).into(),
                        ("data", "{\"topic\":\"u\"}").into(),
                    ],
                ),
            );

            // WHEN it is applied
            let applied = f
                .gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();

            // THEN the event is taken on the changed session
            assert_eq!(applied.status, ProposalStatus::Done);
            let moved = f.gate.session(session).await.unwrap();
            assert_eq!(moved.state, "investigating");
            assert_eq!(moved.version, 8);
            assert_eq!(moved.data, json!({"topic": "u"}));
        }

        #[tokio::test]
        async fn apply_with_a_transition_and_failing_last_write_should_fail() {
            // GIVEN the store fails the last write
            let f = fixture().await;
            let session = f.session().await;
            let proposal = f
                .gate
                .propose(session, &bundle().with_transition("start"))
                .await
                .unwrap();
            f.store.fault(11, Fault::Fail);

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN the store error is reported and the session did not move
            assert!(matches!(result, Err(GateError::Store(_))));
            assert_eq!(f.gate.session(session).await.unwrap().state, "draft");
        }

        #[tokio::test]
        async fn apply_with_a_transition_refused_after_sending_and_failing_store_should_fail() {
            // GIVEN the session is started by someone else while the steps
            // are sent, and the store fails to stop the proposal
            let f = fixture().await;
            let session = f.session().await;
            let proposal = f
                .gate
                .propose(session, &bundle().with_transition("start"))
                .await
                .unwrap();
            // WHY: call 9 reads the session, call 10 writes the stopped
            // proposal.
            f.store.fault(
                9,
                change_session(session, vec![("state", "investigating").into()]),
            );
            f.store.fault(10, Fault::Fail);

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN the store error is reported
            assert!(matches!(result, Err(GateError::Store(_))));
        }

        #[tokio::test]
        async fn apply_with_a_transition_failing_last_write_and_session_read_should_fail() {
            // GIVEN the store fails the last write and the read of the
            // session after it
            let f = fixture().await;
            let session = f.session().await;
            let proposal = f
                .gate
                .propose(session, &bundle().with_transition("start"))
                .await
                .unwrap();
            // WHY: call 11 writes, call 12 reads the proposal back, call 13
            // reads the session again.
            f.store.fault(11, Fault::Fail);
            f.store.fault(13, Fault::Fail);

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN the store error is reported and the session did not move
            assert!(matches!(result, Err(GateError::Store(_))));
            assert_eq!(f.gate.session(session).await.unwrap().state, "draft");
        }

        #[tokio::test]
        async fn apply_with_a_transition_failing_store_should_fail() {
            let errors = with_each_call_failing(
                |f| {
                    Box::pin(async move {
                        let session = f.session().await;
                        let bundle = bundle().with_transition("start");
                        json!(f.gate.propose(session, &bundle).await.unwrap().hash)
                    })
                },
                |f, hash| {
                    Box::pin(async move {
                        let proposal = f.gate.show(hash.as_str().unwrap()).await?;
                        f.gate.apply(&apply(&proposal, "alice", "k1")).await
                    })
                },
            )
            .await;

            assert_eq!(errors.len(), 12);
            assert!(errors.iter().all(|e| matches!(e, GateError::Store(_))));
        }

        #[tokio::test]
        async fn apply_confirmed_retry_with_a_later_step_refused_should_be_broken() {
            // GIVEN a lost response of the first step and a second step its
            // action now refuses
            let f = fixture().await;
            let proposal = concrete_bundle(&f).await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            f.update.set(|s| {
                s.validation_error = Some(ValidationError::Refused("outside scope".into()))
            });

            // WHEN a person confirms the first step was not sent
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let result = f.gate.apply(&retry).await;

            // THEN confirming again could not get past the refused step
            assert_eq!(Next::of(&result), Next::Broken);
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].state, StepState::Unknown);
            assert_eq!(shown.steps[1].issue, Some(StepIssue::NotSent));
            assert_eq!(f.create.sent().len(), 1);
            assert!(f.update.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_unavailable_validation_should_retry() {
            // GIVEN a single step whose scope check cannot be made
            let f = fixture().await;
            let draft = BundleDraft::new("start", "tracker").step("create", "create", json!({}));
            let proposal = f.gate.propose(f.session().await, &draft).await.unwrap();
            f.create
                .set(|s| s.validation_error = Some(ValidationError::Unavailable("timeout".into())));

            // WHEN it is applied, and again once the check works
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;
            let stopped = f.gate.show(&proposal.hash).await.unwrap();
            f.create.set(|s| s.validation_error = None);
            let done = f.gate.apply(&apply(&proposal, "alice", "k2")).await;

            // THEN the first apply sends nothing and can be retried
            assert_eq!(
                result,
                Err(GateError::Action {
                    step: "create".into(),
                    message: "timeout".into()
                })
            );
            assert_eq!(Next::of(&result), Next::Retry);
            assert_eq!(stopped.steps[0].state, StepState::Pending);
            assert_eq!(stopped.steps[0].issue, None);
            assert_eq!(
                stopped.steps[0].error.as_deref(),
                Some("validation failed: timeout")
            );
            assert_eq!(Next::of(&done), Next::Done);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_unavailable_validation_at_preflight_should_retry() {
            // GIVEN a second step whose scope check cannot be made
            let f = fixture().await;
            let proposal = concrete_bundle(&f).await;
            f.update
                .set(|s| s.validation_error = Some(ValidationError::Unavailable("timeout".into())));

            // WHEN the bundle is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN nothing is sent and it can be retried
            assert_eq!(
                result,
                Err(GateError::Action {
                    step: "update".into(),
                    message: "timeout".into()
                })
            );
            assert_eq!(Next::of(&result), Next::Retry);
            assert!(f.create.sent().is_empty());
            assert!(f.update.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_confirmed_retry_after_lease_expiry_should_stay_unknown() {
            // GIVEN a lost response and a confirmed retry whose sending
            // write answers after the lease ran out
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            let (committed, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            // WHY: the sixth call follows show, allocation, claim and both audit reads.
            f.store
                .fault(6, Fault::HoldCommit(committed.clone(), resume.clone()));

            // WHEN the retry is applied
            let (result, ()) = tokio::join!(f.gate.apply(&retry), async {
                committed.notified().await;
                f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                resume.notify_one();
            });

            // THEN the retry is not sent and the first send is still unknown
            assert_eq!(
                result,
                Err(GateError::Refused(Refusal::UnknownStep {
                    step: "create".into()
                }))
            );
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].state, StepState::Unknown);
            assert_eq!(
                shown.steps[0].error.as_deref(),
                Some(
                    "not sent, the lease elapsed before sending; the earlier send is still unknown"
                )
            );
            assert_eq!(Next::of(&Ok(shown)), Next::Check);
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_repeated_after_a_refused_confirmation_should_check() {
            // GIVEN a confirmed retry that a second step's scope check refused
            let f = fixture().await;
            let proposal = concrete_bundle(&f).await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            f.update.set(|s| {
                s.validation_error = Some(ValidationError::Refused("outside scope".into()))
            });
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);
            assert_eq!(Next::of(&f.gate.apply(&retry).await), Next::Broken);
            f.update.set(|s| s.validation_error = None);

            // WHEN the scope is restored and a plain request is applied twice
            let first = f.gate.apply(&apply(&proposal, "alice", "k3")).await;
            let repeated = f.gate.apply(&apply(&proposal, "alice", "k3")).await;

            // THEN the old refusal no longer hides the unknown step
            assert_eq!(Next::of(&first), Next::Check);
            assert_eq!(Next::of(&repeated), Next::Check);
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[1].issue, None);
            assert_eq!(Next::of(&Ok(shown)), Next::Check);
        }

        #[tokio::test]
        async fn apply_taken_over_after_lease_expiry_should_leave_the_step_to_be_looked_up() {
            // GIVEN the sending write of the first step answers late
            let f = fixture().await;
            let proposal = f.proposal().await;
            let (committed, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            f.store
                .fault(4, Fault::HoldCommit(committed.clone(), resume.clone()));
            let request = apply(&proposal, "alice", "k1");

            // WHEN another apply takes the claim after the lease ran out
            let (result, takeover) = tokio::join!(f.gate.apply(&request), async {
                committed.notified().await;
                f.clock.advance(DEFAULT_LEASE + Duration::from_millis(1));
                let takeover = f.gate.apply(&apply(&proposal, "alice", "k2")).await;
                resume.notify_one();
                takeover
            });

            // THEN nothing is sent and the step is left unknown, not pending
            assert_eq!(result, Err(GateError::Refused(Refusal::LeaseElapsed)));
            assert_eq!(Next::of(&takeover), Next::Check);
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].state, StepState::Unknown);
            assert!(f.create.sent().is_empty());
        }

        #[tokio::test]
        async fn apply_confirmed_retry_with_unavailable_validation_should_check_again() {
            // GIVEN a lost response and a scope check that cannot be made
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            f.create
                .set(|s| s.validation_error = Some(ValidationError::Unavailable("offline".into())));
            let version = f.gate.show(&proposal.hash).await.unwrap().version;

            // WHEN a person confirms it was not sent, and confirms the same
            // version again once the check works
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version = Some(version);
            let result = f.gate.apply(&retry).await;
            f.create.set(|s| s.validation_error = None);
            let mut again = apply(&proposal, "alice", "k3");
            again.confirm_not_sent_version = Some(version);
            let stale = f.gate.apply(&again).await;

            // THEN the step stays unknown and takes a new review
            assert_eq!(Next::of(&result), Next::Check);
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].state, StepState::Unknown);
            assert_eq!(stale, Err(GateError::Refused(Refusal::StaleConfirmation)));
            assert_eq!(f.create.sent().len(), 1);
        }

        #[tokio::test]
        async fn apply_confirmed_retry_that_failed_should_retry_without_another_confirmation() {
            // GIVEN a lost response confirmed as not sent
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| {
                s.outcomes.push_back(Outcome::Unknown("timeout".into()));
                s.outcomes.push_back(Outcome::Failed("rejected".into()));
            });
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);

            // WHEN the resent request fails and a plain request follows
            let failed = f.gate.apply(&retry).await;
            let resumed = f.gate.apply(&apply(&proposal, "alice", "k3")).await;

            // THEN the definite failure ends the uncertainty
            assert_eq!(Next::of(&failed), Next::Retry);
            assert_eq!(Next::of(&resumed), Next::Done);
            assert_eq!(f.create.sent().len(), 3);
        }

        #[tokio::test]
        async fn apply_confirmed_retry_that_could_not_be_sent_should_be_broken() {
            // GIVEN a lost response confirmed as not sent
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| {
                s.outcomes.push_back(Outcome::Unknown("timeout".into()));
                s.outcomes
                    .push_back(Outcome::NotSent("outside scope".into()));
            });
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            let mut retry = apply(&proposal, "alice", "k2");
            retry.confirm_not_sent_version =
                Some(f.gate.show(&proposal.hash).await.unwrap().version);

            // WHEN the action cannot send the request as it is
            let result = f.gate.apply(&retry).await;

            // THEN applying again cannot help and the earlier send stays unknown
            assert_eq!(Next::of(&result), Next::Broken);
            let shown = f.gate.show(&proposal.hash).await.unwrap();
            assert_eq!(shown.steps[0].state, StepState::Unknown);
            assert_eq!(shown.steps[0].issue, Some(StepIssue::NotSent));
            let plain = f.gate.apply(&apply(&proposal, "alice", "k3")).await;
            assert_eq!(Next::of(&plain), Next::Check);
            assert_eq!(f.create.sent().len(), 2);
        }

        /// A row of the step transition table in the agent workflows guide.
        struct Transition {
            /// What the step is before the apply under test.
            before: &'static str,
            /// What happens during the apply under test.
            event: &'static str,
            /// Sets up the first apply, which leaves the step as `before`.
            prior: fn(&mut FakeState),
            /// Whether the apply under test confirms the step as not sent.
            confirmed: bool,
            /// Sets up the apply under test.
            setup: fn(&mut FakeState),
            state: StepState,
            issue: Option<StepIssue>,
            next: Next,
            /// The requests sent by both applies.
            sent: usize,
        }

        fn pending(s: &mut FakeState) {
            s.precondition_error = Some("timeout".into());
        }

        fn unknown(s: &mut FakeState) {
            s.outcomes.push_back(Outcome::Unknown("timeout".into()));
        }

        fn done(s: &mut FakeState) {
            s.outcomes.push_back(Outcome::Done(json!({"key": "K-1"})));
        }

        fn failed(s: &mut FakeState) {
            s.outcomes.push_back(Outcome::Failed("rejected".into()));
        }

        fn not_sent(s: &mut FakeState) {
            s.outcomes
                .push_back(Outcome::NotSent("outside scope".into()));
        }

        fn found(s: &mut FakeState) {
            unknown(s);
            s.lookup = Some(json!({"key": "K-1"}));
        }

        fn lookup_fails(s: &mut FakeState) {
            unknown(s);
            s.lookup_error = true;
        }

        fn refused(s: &mut FakeState) {
            s.validation_error = Some(ValidationError::Refused("outside scope".into()));
        }

        fn unavailable(s: &mut FakeState) {
            s.validation_error = Some(ValidationError::Unavailable("offline".into()));
        }

        fn precondition_changed(s: &mut FakeState) {
            s.current = json!(1);
        }

        fn found_already(s: &mut FakeState) {
            s.lookup = Some(json!({"key": "K-1"}));
        }

        fn nothing(_: &mut FakeState) {}

        #[rustfmt::skip]
        const TRANSITIONS: &[Transition] = &[
            Transition { before: "pending", event: "done", prior: pending, confirmed: false, setup: done, state: StepState::Done, issue: None, next: Next::Done, sent: 1 },
            Transition { before: "pending", event: "failed", prior: pending, confirmed: false, setup: failed, state: StepState::Failed, issue: None, next: Next::Retry, sent: 1 },
            Transition { before: "pending", event: "not sent", prior: pending, confirmed: false, setup: not_sent, state: StepState::Failed, issue: Some(StepIssue::NotSent), next: Next::Broken, sent: 1 },
            Transition { before: "pending", event: "unknown, found", prior: pending, confirmed: false, setup: found, state: StepState::Done, issue: None, next: Next::Done, sent: 1 },
            Transition { before: "pending", event: "unknown, not found", prior: pending, confirmed: false, setup: unknown, state: StepState::Unknown, issue: None, next: Next::Check, sent: 1 },
            Transition { before: "pending", event: "unknown, lookup fails", prior: pending, confirmed: false, setup: lookup_fails, state: StepState::Unknown, issue: None, next: Next::Check, sent: 1 },
            Transition { before: "pending", event: "validate refuses", prior: pending, confirmed: false, setup: refused, state: StepState::Failed, issue: Some(StepIssue::NotSent), next: Next::Broken, sent: 0 },
            Transition { before: "pending", event: "validate unavailable", prior: pending, confirmed: false, setup: unavailable, state: StepState::Pending, issue: None, next: Next::Retry, sent: 0 },
            Transition { before: "pending", event: "precondition changed", prior: pending, confirmed: false, setup: precondition_changed, state: StepState::Pending, issue: Some(StepIssue::PreconditionChanged), next: Next::ProposeAgain, sent: 0 },
            Transition { before: "pending", event: "precondition unreadable", prior: pending, confirmed: false, setup: pending, state: StepState::Pending, issue: None, next: Next::Retry, sent: 0 },
            Transition { before: "unknown", event: "plain apply, not found", prior: unknown, confirmed: false, setup: nothing, state: StepState::Unknown, issue: None, next: Next::Check, sent: 1 },
            Transition { before: "unknown", event: "plain apply, found", prior: unknown, confirmed: false, setup: found_already, state: StepState::Done, issue: None, next: Next::Done, sent: 1 },
            Transition { before: "unknown", event: "confirmed, found before resending", prior: unknown, confirmed: true, setup: found_already, state: StepState::Done, issue: None, next: Next::Done, sent: 1 },
            Transition { before: "unknown", event: "confirmed, lookup fails", prior: unknown, confirmed: true, setup: lookup_fails, state: StepState::Unknown, issue: None, next: Next::Check, sent: 1 },
            Transition { before: "unknown", event: "confirmed, done", prior: unknown, confirmed: true, setup: done, state: StepState::Done, issue: None, next: Next::Done, sent: 2 },
            Transition { before: "unknown", event: "confirmed, failed", prior: unknown, confirmed: true, setup: failed, state: StepState::Failed, issue: None, next: Next::Retry, sent: 2 },
            Transition { before: "unknown", event: "confirmed, not sent", prior: unknown, confirmed: true, setup: not_sent, state: StepState::Unknown, issue: Some(StepIssue::NotSent), next: Next::Broken, sent: 2 },
            Transition { before: "unknown", event: "confirmed, unknown again", prior: unknown, confirmed: true, setup: unknown, state: StepState::Unknown, issue: None, next: Next::Check, sent: 2 },
            Transition { before: "unknown", event: "confirmed, validate refuses", prior: unknown, confirmed: true, setup: refused, state: StepState::Unknown, issue: Some(StepIssue::NotSent), next: Next::Broken, sent: 1 },
            Transition { before: "unknown", event: "confirmed, validate unavailable", prior: unknown, confirmed: true, setup: unavailable, state: StepState::Unknown, issue: None, next: Next::Check, sent: 1 },
            Transition { before: "unknown", event: "confirmed, precondition changed", prior: unknown, confirmed: true, setup: precondition_changed, state: StepState::Unknown, issue: Some(StepIssue::PreconditionChanged), next: Next::Check, sent: 1 },
        ];

        #[tokio::test]
        async fn apply_should_follow_the_step_transition_table() {
            for row in TRANSITIONS {
                // GIVEN a step left pending or unknown by a first apply
                let f = fixture().await;
                let draft =
                    BundleDraft::new("start", "tracker").step("create", "create", json!({}));
                let proposal = f.gate.propose(f.session().await, &draft).await.unwrap();
                f.create.set(row.prior);
                let _first = f.gate.apply(&apply(&proposal, "alice", "k1")).await;
                f.create.set(|s| s.precondition_error = None);
                f.create.set(row.setup);

                // WHEN it is applied again, confirmed as not sent or not
                let mut request = apply(&proposal, "alice", "k2");
                request.confirm_not_sent_version = row
                    .confirmed
                    .then_some(f.gate.show(&proposal.hash).await.unwrap().version);
                let result = f.gate.apply(&request).await;

                // THEN the step, its issue, the next action and the sends match the row
                let shown = f.gate.show(&proposal.hash).await.unwrap();
                let label = format!("{}: {}", row.before, row.event);
                assert_eq!(shown.steps[0].state, row.state, "{label}");
                assert_eq!(shown.steps[0].issue, row.issue, "{label}");
                assert_eq!(Next::of(&result), row.next, "{label}");
                assert_eq!(f.create.sent().len(), row.sent, "{label}");
            }
        }
    }
}
