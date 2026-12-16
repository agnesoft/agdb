mod common;

use agdb_gate::GateError;
use agdb_gate::Next;
use agdb_gate::Outcome;
use agdb_gate::ProposalStatus;
use agdb_gate::Refusal;
use agdb_gate::StepIssue;
use agdb_gate::StepState;
use agdb_gate::StoreError;
use common::apply;
use common::fixture;
use serde_json::json;

mod next {
    use super::*;

    mod of {
        use super::*;

        #[tokio::test]
        async fn of_done_proposal_should_be_done() {
            let f = fixture().await;
            let proposal = f.proposal().await;

            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            assert_eq!(Next::of(&result), Next::Done);
        }

        #[tokio::test]
        async fn of_proposal_with_an_unknown_step_should_check() {
            // GIVEN a step whose result is not seen and not found
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Unknown("timeout".into())));

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN a person checks the target system
            assert_eq!(Next::of(&result), Next::Check);
        }

        #[tokio::test]
        async fn of_proposal_with_a_failed_step_should_retry() {
            // GIVEN a step that fails
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Failed("409".into())));

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN it is applied again with a new request
            assert_eq!(Next::of(&result), Next::Retry);
        }

        #[tokio::test]
        async fn of_proposal_with_a_step_not_sent_should_be_broken() {
            // GIVEN a step whose placeholder has no value in the output of
            // the step before
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create
                .set(|s| s.outcomes.push_back(Outcome::Done(json!({"id": 1}))));

            // WHEN it is applied
            let result = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN applying it again cannot help
            assert_eq!(Next::of(&result), Next::Broken);
        }

        #[tokio::test]
        async fn of_proposal_with_a_step_audited_as_done_but_not_found_should_be_broken() {
            // GIVEN a step that an apply which lost its claim audited as
            // done, but that cannot be found
            let f = fixture().await;
            let mut proposal = f.proposal().await;
            proposal.status = ProposalStatus::Stopped;
            proposal.steps[0].state = StepState::Unknown;
            proposal.steps[0].issue = Some(StepIssue::AuditedDone);

            // WHEN it is classified
            let next = Next::of(&Ok(proposal));

            // THEN confirming it was not sent would be wrong
            assert_eq!(next, Next::Broken);
        }

        #[tokio::test]
        async fn of_proposal_with_a_failed_step_and_a_stale_precondition_error_should_retry() {
            // GIVEN a failed step after a pending step that kept the error of
            // an earlier refused apply
            let f = fixture().await;
            let mut proposal = f.proposal().await;
            proposal.status = ProposalStatus::Stopped;
            proposal.steps[0].state = StepState::Failed;
            proposal.steps[0].error = Some("409".into());
            proposal.steps[1].issue = Some(StepIssue::PreconditionChanged);

            // WHEN it is classified
            let next = Next::of(&Ok(proposal));

            // THEN the failed step decides
            assert_eq!(next, Next::Retry);
        }

        #[tokio::test]
        async fn of_proposal_stopped_by_a_failed_precondition_read_should_retry() {
            // GIVEN a proposal stopped before sending because a precondition
            // could not be read
            let f = fixture().await;
            let mut proposal = f.proposal().await;
            proposal.status = ProposalStatus::Stopped;
            proposal.steps[0].error = Some("precondition failed: timeout".into());

            // WHEN it is classified
            let next = Next::of(&Ok(proposal));

            // THEN it is applied again with a new request
            assert_eq!(next, Next::Retry);
        }

        #[tokio::test]
        async fn of_repeated_request_after_a_changed_precondition_should_propose_again() {
            // GIVEN an apply refused because the remote state changed
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| s.current = json!({"duplicates": 1}));
            let refused = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // WHEN the same request is repeated
            let repeated = f.gate.apply(&apply(&proposal, "alice", "k1")).await;

            // THEN both say to propose again
            assert_eq!(Next::of(&refused), Next::ProposeAgain);
            assert_eq!(repeated.as_ref().unwrap().status, ProposalStatus::Stopped);
            assert_eq!(Next::of(&repeated), Next::ProposeAgain);
        }

        #[tokio::test]
        async fn of_stopped_proposal_with_every_step_done_should_be_unfinished() {
            // GIVEN a proposal stopped after its steps, because its session
            // could not take its event
            let f = fixture().await;
            let mut proposal = f.proposal().await;
            proposal.status = ProposalStatus::Stopped;
            for step in &mut proposal.steps {
                step.state = StepState::Done;
            }

            // WHEN it is classified
            let next = Next::of(&Ok(proposal));

            // THEN it waits for the session
            assert_eq!(next, Next::Unfinished);
        }

        #[test]
        fn of_error_should_classify_every_error() {
            let refused = |refusal| Err(GateError::Refused(refusal));
            let cases = [
                (Err(GateError::Store(StoreError::new("down"))), Next::Retry),
                (
                    Err(GateError::Action {
                        step: "create".into(),
                        message: "timeout".into(),
                    }),
                    Next::Retry,
                ),
                (Err(GateError::Runner("down".into())), Next::Retry),
                (Err(GateError::NotFound("action".into())), Next::Broken),
                (Err(GateError::Invalid("key".into())), Next::Broken),
                (Err(GateError::Corrupt("record".into())), Next::Broken),
                (refused(Refusal::AlreadyApplied), Next::Done),
                (refused(Refusal::Changed), Next::Retry),
                (
                    refused(Refusal::UnknownStep {
                        step: "create".into(),
                    }),
                    Next::Check,
                ),
                (refused(Refusal::StaleConfirmation), Next::Refused),
                (refused(Refusal::LeaseElapsed), Next::Retry),
                (refused(Refusal::InProgress), Next::Wait),
                (refused(Refusal::Claimed { by: "bob".into() }), Next::Wait),
                (refused(Refusal::Expired), Next::ProposeAgain),
                (refused(Refusal::Discarded), Next::ProposeAgain),
                (
                    refused(Refusal::PreconditionChanged {
                        step: "create".into(),
                    }),
                    Next::ProposeAgain,
                ),
                (
                    refused(Refusal::ClaimExpired { by: "bob".into() }),
                    Next::Refused,
                ),
                (refused(Refusal::Approver("no".into())), Next::Refused),
                (refused(Refusal::OpMismatch), Next::Refused),
                (refused(Refusal::TargetMismatch), Next::Refused),
                (
                    refused(Refusal::Transition {
                        state: "draft".into(),
                        event: "finish".into(),
                    }),
                    Next::Refused,
                ),
                (refused(Refusal::Guard("no findings".into())), Next::Refused),
                (refused(Refusal::HashMismatch), Next::Broken),
                (
                    refused(Refusal::AuditedDone {
                        step: "create".into(),
                    }),
                    Next::Broken,
                ),
            ];

            for (result, next) in cases {
                assert_eq!(Next::of(&result), next, "{result:?}");
            }
        }
    }
}
