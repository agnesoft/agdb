mod common;

use agdb::DbValue;
use agdb_gate::GateError;
use agdb_gate::Outcome;
use agdb_gate::StepState;
use common::Fault;
use common::apply;
use common::fixture;
use std::time::Duration;

const AUDIT: &str = "gate_audit";

mod gate {
    use super::*;

    mod audit {
        use super::*;

        #[tokio::test]
        async fn audit_should_record_each_step_outcome_without_bodies() {
            // GIVEN an apply whose update fails, then a resumed apply
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.update
                .set(|s| s.outcomes.push_back(Outcome::Failed("409".into())));
            f.clock.advance(Duration::from_millis(4));
            f.gate
                .apply(&apply(&proposal, "alice", "k1"))
                .await
                .unwrap();
            f.gate.apply(&apply(&proposal, "bob", "k2")).await.unwrap();

            // WHEN the audit is read
            let entries = f.gate.audit(&proposal.hash).await.unwrap();

            // THEN it has one entry per outcome, oldest first
            let summary = entries
                .iter()
                .map(|e| (e.step.as_str(), e.actor.as_str(), e.status))
                .collect::<Vec<_>>();
            assert_eq!(
                summary,
                [
                    ("create", "alice", StepState::Done),
                    ("update", "alice", StepState::Failed),
                    ("update", "bob", StepState::Done),
                ]
            );
            assert_eq!(entries[0].url, "https://example.test/K-1");
            assert_eq!(entries[0].op, "investigation-start");
            assert_eq!(entries[0].target, "PROJ");
            assert_eq!(entries[0].proposal, proposal.hash);
            assert_eq!(entries[0].at, 4);
            assert_eq!(entries[0].request_hash.len(), 64);
            assert_eq!(entries[0].output_hash.len(), 64);
            assert_eq!(entries[1].output_hash, "");
            assert_eq!(entries[1].url, "");
        }

        #[tokio::test]
        async fn audit_unknown_proposal_should_be_empty() {
            let f = fixture().await;

            assert!(f.gate.audit("nope").await.unwrap().is_empty());
        }

        #[tokio::test]
        async fn audit_corrupt_record_should_fail() {
            let corrupt: [(&str, DbValue); 11] = [
                ("index", "x".into()),
                ("step", 1_u64.into()),
                ("op", 1_u64.into()),
                ("target", 1_u64.into()),
                ("actor", 1_u64.into()),
                ("request_hash", 1_u64.into()),
                ("output_hash", 1_u64.into()),
                ("status", "lost".into()),
                ("status", 1_u64.into()),
                ("url", 1_u64.into()),
                ("at", "x".into()),
            ];

            for (key, value) in corrupt {
                let f = fixture().await;
                let proposal = f.proposal().await;
                f.gate
                    .apply(&apply(&proposal, "alice", "k1"))
                    .await
                    .unwrap();
                f.overwrite(
                    AUDIT,
                    proposal.hash.as_str().into(),
                    vec![(key, value).into()],
                )
                .await;

                assert!(
                    matches!(
                        f.gate.audit(&proposal.hash).await,
                        Err(GateError::Corrupt(_))
                    ),
                    "{key}"
                );
            }
        }

        #[tokio::test]
        async fn audit_failing_store_should_fail() {
            let f = fixture().await;
            f.store.fault(1, Fault::Fail);

            assert!(matches!(f.gate.audit("h").await, Err(GateError::Store(_))));
        }
    }
}
