mod common;

use agdb::QueryBuilder;
use agdb::QueryType;
use agdb_gate::DEFAULT_LEASE;
use agdb_gate::DEFAULT_TTL;
use agdb_gate::Gate;
use agdb_gate::GateError;
use agdb_gate::GateStore;
use agdb_gate::ProposalStatus;
use agdb_gate::Refusal;
use agdb_gate::SCHEMA_VERSION;
use agdb_gate::StepState;
use agplatform::TestClock;
use agplatform::test_platform::test_platform;
use common::Fault;
use common::FlakyStore;
use common::apply;
use common::crash_while_sending;
use common::fixture;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn unmigrated() -> (Arc<FlakyStore>, Gate<TestClock>) {
    let store = Arc::new(FlakyStore::new(Arc::new(test_platform())));
    let gate = Gate::new(store.clone(), TestClock::new());
    (store, gate)
}

async fn set_schema_version(store: &FlakyStore, version: agdb::DbValue) {
    let batch: Vec<QueryType> = vec![
        QueryBuilder::insert()
            .values_uniform([("gate_schema", version).into()])
            .ids("gate:root")
            .query()
            .into(),
    ];
    store.inner.exec_mut(&batch).await.unwrap();
}

mod gate {
    use super::*;

    mod migrate {
        use super::*;

        #[tokio::test]
        async fn migrate_should_create_the_records_once() {
            let (store, gate) = unmigrated();

            gate.migrate().await.unwrap();
            let calls = store.calls();
            gate.migrate().await.unwrap();

            assert_eq!(store.calls(), calls + 2);
            let stored = store
                .exec(&[QueryBuilder::select()
                    .values(["gate_schema"])
                    .ids("gate:root")
                    .query()
                    .into()])
                .await
                .unwrap();
            assert_eq!(stored[0].elements[0].values[0].value, SCHEMA_VERSION.into());
        }

        #[tokio::test]
        async fn migrate_concurrently_migrated_should_succeed() {
            // GIVEN another process creates the records first
            let (store, gate) = unmigrated();
            store.fault(2, Fault::FailAfterCommit);

            // WHEN this one fails to create them, THEN it reads them instead
            assert_eq!(gate.migrate().await, Ok(()));
        }

        #[tokio::test]
        async fn migrate_failing_store_should_fail() {
            for faults in [vec![1], vec![2], vec![2, 3]] {
                let (store, gate) = unmigrated();
                for nth in &faults {
                    store.fault(*nth, Fault::Fail);
                }

                assert!(
                    matches!(gate.migrate().await, Err(GateError::Store(_))),
                    "{faults:?}"
                );
            }
        }

        #[tokio::test]
        async fn migrate_failing_read_of_the_existing_records_should_fail() {
            // GIVEN migrated records whose root read fails, then returns nothing
            let (store, gate) = unmigrated();
            gate.migrate().await.unwrap();
            store.fault(2, Fault::Fail);
            store.fault(4, Fault::Empty);

            // WHEN it is migrated again twice
            let failed = gate.migrate().await;
            let empty = gate.migrate().await;

            // THEN both fail
            assert!(matches!(failed, Err(GateError::Store(_))));
            assert!(matches!(empty, Err(GateError::Corrupt(_))));
        }

        #[tokio::test]
        async fn migrate_other_schema_version_should_fail() {
            let (store, gate) = unmigrated();
            gate.migrate().await.unwrap();
            set_schema_version(&store, 2_u64.into()).await;

            assert!(matches!(gate.migrate().await, Err(GateError::Invalid(_))));
        }

        #[tokio::test]
        async fn migrate_other_schema_version_created_concurrently_should_fail() {
            // GIVEN records of version 2 created by another process after
            // this one found none
            let (store, gate) = unmigrated();
            gate.migrate().await.unwrap();
            set_schema_version(&store, 2_u64.into()).await;
            store.fault(1, Fault::Empty);
            store.fault(2, Fault::Fail);

            // WHEN migrated, THEN it refuses
            assert!(matches!(gate.migrate().await, Err(GateError::Invalid(_))));
        }

        #[tokio::test]
        async fn migrate_corrupt_schema_version_should_fail() {
            let (store, gate) = unmigrated();
            gate.migrate().await.unwrap();
            set_schema_version(&store, "one".into()).await;

            assert!(matches!(gate.migrate().await, Err(GateError::Corrupt(_))));
        }
    }

    mod new {
        use super::*;

        #[tokio::test]
        async fn new_should_use_the_default_ttl_and_lease() {
            // GIVEN an apply that crashed while sending
            let f = fixture().await;
            let proposal = f.proposal().await;
            f.create.set(|s| s.hang = true);
            crash_while_sending(&f, &proposal, "alice", "k1").await;

            // WHEN the proposal is shown
            let shown = f.gate.show(&proposal.hash).await.unwrap();

            // THEN it expires and its claim lapses after the defaults
            assert_eq!(DEFAULT_TTL, Duration::from_secs(30 * 60));
            assert_eq!(DEFAULT_LEASE, Duration::from_secs(5 * 60));
            assert_eq!(shown.expires_at, DEFAULT_TTL.as_millis() as u64);
            assert_eq!(shown.lease_until, DEFAULT_LEASE.as_millis() as u64);
            assert_eq!(shown.status, ProposalStatus::Applying);
            assert_eq!(shown.steps[0].state, StepState::Sending);
        }
    }

    mod with_ttl {
        use super::*;

        #[tokio::test]
        async fn with_ttl_should_set_when_proposals_expire() {
            let f = fixture().await;
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_action(f.create.clone())
                .with_action(f.update.clone())
                .with_workflow(common::workflow())
                .with_ttl(Duration::from_secs(60));
            let session = f.session().await;

            let proposal = gate.propose(session, &common::bundle()).await.unwrap();
            f.clock.advance(Duration::from_secs(61));

            assert_eq!(proposal.expires_at, 60_000);
            assert_eq!(
                gate.apply(&apply(&proposal, "alice", "k1")).await,
                Err(GateError::Refused(Refusal::Expired))
            );
        }
    }

    mod with_lease {
        use super::*;

        #[tokio::test]
        async fn with_lease_should_set_how_long_a_claim_holds() {
            // GIVEN alice's apply with a 10 s lease crashed while sending
            let f = fixture().await;
            let gate = Gate::new(f.store.clone(), f.clock.clone())
                .with_action(f.create.clone())
                .with_action(f.update.clone())
                .with_workflow(common::workflow())
                .with_lease(Duration::from_secs(10));
            let session = f.session().await;
            let proposal = gate.propose(session, &common::bundle()).await.unwrap();
            f.create.set(|s| s.hang = true);
            let request = apply(&proposal, "alice", "k1");
            tokio::select! {
                biased;
                _ = gate.apply(&request) => panic!("the apply should hang"),
                _ = async {} => {}
            }
            f.create.set(|s| {
                s.hang = false;
                s.lookup = Some(json!({"key": "K-5"}));
            });

            // WHEN she applies again within and after the lease
            let within = gate.apply(&apply(&proposal, "alice", "k1")).await;
            f.clock.advance(Duration::from_secs(11));
            let after = gate.apply(&apply(&proposal, "alice", "k2")).await.unwrap();

            // THEN the second resolves the step in flight by its lookup
            assert_eq!(within, Err(GateError::Refused(Refusal::InProgress)));
            assert_eq!(after.status, ProposalStatus::Done);
            assert_eq!(f.create.sent().len(), 1);
            assert_eq!(f.update.sent()[0]["input"]["key"], "K-5");
        }
    }
}
