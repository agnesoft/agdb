mod common;

use agdb::QueryBuilder;
use agdb::QueryType;
use agdb_gate::EmbeddedStore;
use agdb_gate::Gate;
use agdb_gate::GateError;
use agdb_gate::GateStore;
use agdb_gate::Proposal;
use agdb_gate::ProposalStatus;
use agdb_gate::Refusal;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::PlatformImpl;
use agplatform::TestClock;
use agplatform::TestDir;
use common::FakeAction;
use common::apply;
use common::bundle;
use common::workflow;
use serde_json::json;
use std::sync::Arc;
use std::sync::Barrier;

fn gate(path: &str) -> (Gate<TestClock>, Arc<FakeAction>) {
    let store = Arc::new(EmbeddedStore::new(Arc::new(agplatform::platform()), path));
    let create = FakeAction::new("create");
    let gate = Gate::new(store, TestClock::new())
        .with_action(create.clone())
        .with_action(FakeAction::new("update"))
        .with_workflow(workflow());
    (gate, create)
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

mod embedded_store {
    use super::*;

    #[tokio::test]
    async fn embedded_store_should_recover_the_same_operation_key_after_reopening() {
        // GIVEN a write whose result was lost before the gate closed
        let dir = TestDir::temp();
        let path = dir.path().join("gate.agdb").display().to_string();
        let (proposal, original) = {
            let (gate, create) = gate(&path);
            gate.migrate().await.unwrap();
            let session = gate
                .create_session("investigation", "alice", json!({}))
                .await
                .unwrap();
            let proposal = gate.propose(session.id, &bundle()).await.unwrap();
            create.set(|s| {
                s.outcomes
                    .push_back(agdb_gate::Outcome::Unknown("timeout".into()))
            });
            gate.apply(&apply(&proposal, "alice", "k1")).await.unwrap();
            let original = create.state.lock().unwrap().contexts[0].clone();
            (proposal, original)
        };

        // WHEN another gate opens the file and finds the external write
        let (gate, create) = gate(&path);
        create.set(|s| s.lookup = Some(json!({"key":"K-1"})));
        let done = gate.apply(&apply(&proposal, "alice", "k2")).await.unwrap();

        // THEN the lookup used the original identity without sending again
        assert_eq!(done.status, ProposalStatus::Done);
        assert!(create.sent().is_empty());
        assert_eq!(create.state.lock().unwrap().contexts, vec![original]);
    }

    #[test]
    fn embedded_store_should_let_one_of_two_processes_apply() {
        // WHY: each thread opens the file with its own store, and the file
        // lock is held per open file, so it is locked as by two processes;
        // the rounds give the race several chances.
        for round in 0..5 {
            // GIVEN a proposal in a database file used by two stores, as two
            // processes would
            let dir = TestDir::temp();
            let path = dir.path().join("gate.agdb").display().to_string();
            let proposal: Proposal = block_on(async {
                let (gate, _) = gate(&path);
                gate.migrate().await.unwrap();
                let session = gate
                    .create_session("investigation", "alice", json!({}))
                    .await
                    .unwrap();
                gate.propose(session.id, &bundle()).await.unwrap()
            });
            let barrier = Arc::new(Barrier::new(2));

            // WHEN both apply it at the same time
            let results = ["alice", "bob"]
                .map(|actor| {
                    let path = path.clone();
                    let proposal = proposal.clone();
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        let (gate, create) = gate(&path);
                        barrier.wait();
                        let result = block_on(gate.apply(&apply(&proposal, actor, actor)));
                        (result, create.sent().len())
                    })
                })
                .map(|thread| thread.join().unwrap());

            // THEN exactly one sends the bundle and the other is refused
            let done = results
                .iter()
                .filter(|(r, _)| matches!(r, Ok(p) if p.status == ProposalStatus::Done))
                .count();
            let refused = results
                .iter()
                .filter(|(r, _)| {
                    matches!(
                        r,
                        Err(GateError::Refused(
                            Refusal::Claimed { .. } | Refusal::AlreadyApplied | Refusal::Changed
                        ))
                    )
                })
                .count();
            assert_eq!((done, refused), (1, 1), "round {round}: {results:?}");
            assert_eq!(results[0].1 + results[1].1, 1, "round {round}");
        }
    }

    #[test]
    fn embedded_store_should_keep_records_on_the_real_file_system() {
        let dir = TestDir::temp();
        let path = dir.path().join("gate.agdb").display().to_string();
        let store = EmbeddedStore::new(Arc::<PlatformImpl>::default(), &path);
        let insert: QueryType = QueryBuilder::insert().nodes().aliases("a").query().into();
        let select: QueryType = QueryBuilder::select().ids("a").query().into();

        block_on(store.exec_mut(&[insert])).unwrap();
        let reopened = EmbeddedStore::new(Arc::new(agplatform::platform()), &path);

        assert_eq!(block_on(reopened.exec(&[select])).unwrap()[0].result, 1);
        let platform = agplatform::platform();
        assert!(platform.fs().exists(format!("{path}.lock")).unwrap());
    }
}
