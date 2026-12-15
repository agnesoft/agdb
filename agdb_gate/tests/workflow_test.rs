mod common;

use agdb::DbValue;
use agdb_gate::GateError;
use agdb_gate::Refusal;
use agdb_gate::Transition;
use agdb_gate::Workflow;
use common::Fault;
use common::fixture;
use common::with_each_call_failing;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

const SESSION: &str = "gate_session";

mod workflow {
    use super::*;

    mod find {
        use super::*;

        #[test]
        fn find_should_match_state_and_event() {
            let workflow = Workflow::new("w", "a")
                .transition(Transition::new("a", "go", "b"))
                .transition(Transition::new("b", "go", "c"));

            assert_eq!(workflow.find("b", "go").unwrap().to, "c");
            assert!(workflow.find("a", "stop").is_none());
            assert!(workflow.find("c", "go").is_none());
        }
    }
}

mod gate {
    use super::*;

    mod create_session {
        use super::*;

        #[tokio::test]
        async fn create_session_failing_id_allocation_should_fail() {
            // GIVEN allocating an id returns nothing, then fails
            let f = fixture().await;
            f.store.fault(1, Fault::Empty);
            f.store.fault(2, Fault::Fail);

            // WHEN two sessions are created
            let empty = f
                .gate
                .create_session("investigation", "alice", json!({}))
                .await;
            let failed = f
                .gate
                .create_session("investigation", "alice", json!({}))
                .await;

            // THEN both fail
            assert!(matches!(empty, Err(GateError::Corrupt(_))));
            assert!(matches!(failed, Err(GateError::Store(_))));
        }

        #[tokio::test]
        async fn create_session_should_start_in_the_initial_state() {
            let f = fixture().await;
            f.clock.advance(Duration::from_millis(5));

            let session = f
                .gate
                .create_session("investigation", "alice", json!({"topic": "t"}))
                .await
                .unwrap();

            assert_eq!(session.state, "draft");
            assert_eq!(session.owner, "alice");
            assert_eq!(session.version, 1);
            assert_eq!(session.created_at, 5);
            assert_eq!(f.gate.session(session.id).await.unwrap(), session);
        }

        #[tokio::test]
        async fn create_session_unknown_workflow_should_fail() {
            let f = fixture().await;

            assert!(matches!(
                f.gate.create_session("other", "alice", json!({})).await,
                Err(GateError::NotFound(_))
            ));
        }

        #[tokio::test]
        async fn create_session_failing_store_should_fail() {
            let errors = with_each_call_failing(
                |_| Box::pin(async { Value::Null }),
                |f, _| {
                    Box::pin(async move {
                        f.gate
                            .create_session("investigation", "alice", json!({}))
                            .await
                    })
                },
            )
            .await;

            assert_eq!(errors.len(), 2);
        }
    }

    mod session {
        use super::*;

        #[tokio::test]
        async fn session_unknown_id_should_fail() {
            let f = fixture().await;

            assert!(matches!(
                f.gate.session(99).await,
                Err(GateError::NotFound(_))
            ));
        }

        #[tokio::test]
        async fn session_corrupt_record_should_fail() {
            let corrupt: [(&str, DbValue); 7] = [
                ("workflow", 1_u64.into()),
                ("state", 1_u64.into()),
                ("owner", 1_u64.into()),
                ("data", "{".into()),
                ("created_at", "x".into()),
                ("updated_at", "x".into()),
                ("version", "x".into()),
            ];

            for (key, value) in corrupt {
                let f = fixture().await;
                let id = f.session().await;
                f.overwrite(SESSION, id.into(), vec![(key, value).into()])
                    .await;

                assert!(
                    matches!(f.gate.session(id).await, Err(GateError::Corrupt(_))),
                    "{key}"
                );
            }
        }
    }

    mod sessions {
        use super::*;

        #[tokio::test]
        async fn sessions_should_list_those_of_the_workflow_and_state() {
            let f = fixture().await;
            let first = f.session().await;
            let second = f.session().await;
            f.gate.transition(second, "start", None).await.unwrap();

            let all = f.gate.sessions("investigation", None).await.unwrap();
            let drafts = f
                .gate
                .sessions("investigation", Some("draft"))
                .await
                .unwrap();
            let other = f.gate.sessions("other", None).await.unwrap();

            let mut ids = all.iter().map(|s| s.id).collect::<Vec<_>>();
            ids.sort();
            assert_eq!(ids, [first, second]);
            assert_eq!(drafts.iter().map(|s| s.id).collect::<Vec<_>>(), [first]);
            assert!(other.is_empty());
        }

        #[tokio::test]
        async fn sessions_corrupt_record_should_fail() {
            let f = fixture().await;
            let id = f.session().await;
            f.overwrite(SESSION, id.into(), vec![(SESSION, "x").into()])
                .await;

            assert!(matches!(
                f.gate.sessions("investigation", None).await,
                Err(GateError::Corrupt(_))
            ));
        }

        #[tokio::test]
        async fn sessions_failing_store_should_fail() {
            let f = fixture().await;
            f.store.fault(1, Fault::Fail);

            assert!(matches!(
                f.gate.sessions("investigation", None).await,
                Err(GateError::Store(_))
            ));
        }
    }

    mod transition {
        use super::*;

        #[tokio::test]
        async fn transition_should_move_the_session_and_replace_its_data() {
            let f = fixture().await;
            let id = f.session().await;
            f.clock.advance(Duration::from_millis(7));

            let started = f.gate.transition(id, "start", None).await.unwrap();
            let done = f
                .gate
                .transition(id, "finish", Some(json!({"findings": []})))
                .await
                .unwrap();

            assert_eq!(started.state, "investigating");
            assert_eq!(started.data, json!({"topic": "t"}));
            assert_eq!(started.updated_at, 7);
            assert_eq!(started.version, 2);
            assert_eq!(done.state, "done");
            assert_eq!(done.data, json!({"findings": []}));
            assert_eq!(f.gate.session(id).await.unwrap(), done);
        }

        #[tokio::test]
        async fn transition_refused_should_leave_the_session() {
            let f = fixture().await;
            let id = f.session().await;

            let missing = f.gate.transition(id, "finish", None).await;
            f.gate.transition(id, "start", None).await.unwrap();
            let guarded = f.gate.transition(id, "finish", None).await;

            assert_eq!(
                missing,
                Err(GateError::Refused(Refusal::Transition {
                    state: "draft".into(),
                    event: "finish".into()
                }))
            );
            assert_eq!(
                guarded,
                Err(GateError::Refused(Refusal::Guard("no findings".into())))
            );
            assert_eq!(f.gate.session(id).await.unwrap().state, "investigating");
        }

        #[tokio::test]
        async fn transition_unknown_session_or_workflow_should_fail() {
            let f = fixture().await;
            let id = f.session().await;
            f.overwrite(SESSION, id.into(), vec![("workflow", "gone").into()])
                .await;

            assert!(matches!(
                f.gate.transition(99, "start", None).await,
                Err(GateError::NotFound(_))
            ));
            assert!(matches!(
                f.gate.transition(id, "start", None).await,
                Err(GateError::NotFound(_))
            ));
        }

        #[tokio::test]
        async fn transition_concurrent_change_should_refuse() {
            // GIVEN another process changes the session after it was read
            let f = fixture().await;
            let id = f.session().await;
            f.store.fault(
                2,
                Fault::Before(vec![
                    agdb::QueryBuilder::insert()
                        .values_uniform([("version", 5_u64).into()])
                        .search()
                        .index(SESSION)
                        .value(id)
                        .query()
                        .into(),
                ]),
            );

            // WHEN the transition is taken
            let result = f.gate.transition(id, "start", None).await;

            // THEN it is refused
            assert_eq!(result, Err(GateError::Refused(Refusal::Changed)));
            assert_eq!(f.gate.session(id).await.unwrap().state, "draft");
        }

        #[tokio::test]
        async fn transition_same_change_twice_at_once_should_refuse_one() {
            // GIVEN two processes read the session before either takes the
            // same transition
            let f = fixture().await;
            let id = f.session().await;
            let (read, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            // WHY: call 1 reads the session, call 2 allocates the write id.
            f.store.fault(2, Fault::Wait(read.clone(), resume.clone()));

            // WHEN both take it
            let (first, second) = tokio::join!(f.gate.transition(id, "start", None), async {
                read.notified().await;
                let second = f.gate.transition(id, "start", None).await;
                resume.notify_one();
                second
            });

            // THEN the later one is refused
            assert_eq!(second.unwrap().version, 2);
            assert_eq!(first, Err(GateError::Refused(Refusal::Changed)));
        }

        #[tokio::test]
        async fn transition_failing_store_should_fail() {
            let errors = with_each_call_failing(
                |f| Box::pin(async move { json!(f.session().await) }),
                |f, id| {
                    Box::pin(
                        async move { f.gate.transition(id.as_u64().unwrap(), "start", None).await },
                    )
                },
            )
            .await;

            assert_eq!(errors.len(), 3);
            assert!(errors.iter().all(|e| matches!(e, GateError::Store(_))));
        }

        #[tokio::test]
        async fn transition_failing_store_and_reread_should_fail() {
            let f = fixture().await;
            let id = f.session().await;
            // WHY: call 1 reads the session, call 2 allocates the write id,
            // call 3 writes and call 4 reads it back.
            f.store.fault(3, Fault::Fail);
            f.store.fault(4, Fault::Fail);

            assert!(matches!(
                f.gate.transition(id, "start", None).await,
                Err(GateError::Store(_))
            ));
        }
    }

    mod update_session {
        use super::*;

        #[tokio::test]
        async fn update_session_should_replace_the_data_at_the_version() {
            let f = fixture().await;
            let id = f.session().await;

            let updated = f
                .gate
                .update_session(id, 1, json!({"topic": "u"}))
                .await
                .unwrap();
            let stale = f.gate.update_session(id, 1, json!({})).await;

            assert_eq!(updated.state, "draft");
            assert_eq!(updated.version, 2);
            assert_eq!(
                f.gate.session(id).await.unwrap().data,
                json!({"topic": "u"})
            );
            assert_eq!(stale, Err(GateError::Refused(Refusal::Changed)));
        }

        #[tokio::test]
        async fn update_session_unknown_id_should_fail() {
            let f = fixture().await;

            assert!(matches!(
                f.gate.update_session(99, 1, json!({})).await,
                Err(GateError::NotFound(_))
            ));
        }
    }
}
