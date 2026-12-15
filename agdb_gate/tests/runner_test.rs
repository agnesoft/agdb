mod common;

use agdb::DbValue;
use agdb_gate::GateError;
use agdb_gate::Refusal;
use agdb_gate::RunState;
use agdb_gate::RunStatus;
use agdb_gate::validate_output;
use common::FakeRunner;
use common::Fault;
use common::fixture;
use common::with_each_call_failing;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use std::time::Duration;

const RUN: &str = "gate_run";

fn accept(_: &Value) -> Result<(), String> {
    Ok(())
}

#[derive(Debug, Deserialize, PartialEq)]
struct Findings {
    summary: String,
}

mod validate_output {
    use super::*;

    #[test]
    fn validate_output_should_accept_output_of_the_type() {
        assert_eq!(
            validate_output::<Findings>(&json!({"summary": "s"}), 100),
            Ok(Findings {
                summary: "s".into()
            })
        );
    }

    #[test]
    fn validate_output_invalid_output_should_fail() {
        let too_big = validate_output::<Findings>(&json!({"summary": "long"}), 10);
        let wrong_shape = validate_output::<Findings>(&json!({"other": 1}), 100);

        assert_eq!(too_big, Err("the output has 18 bytes, more than 10".into()));
        assert!(wrong_shape.unwrap_err().contains("summary"));
    }
}

mod run_state {
    use super::*;

    mod as_str {
        use super::*;

        #[test]
        fn as_str_should_name_each_state() {
            assert_eq!(
                [RunState::Running, RunState::Done, RunState::Failed].map(|s| s.as_str()),
                ["running", "done", "failed"]
            );
        }
    }
}

mod gate {
    use super::*;

    mod start_run {
        use super::*;

        #[tokio::test]
        async fn start_run_should_start_and_store_the_run() {
            let f = fixture().await;
            let session = f.session().await;
            let runner = FakeRunner::default();
            f.clock.advance(Duration::from_millis(3));

            let run = f
                .gate
                .start_run(session, &runner, "investigate", &json!({"q": 1}))
                .await
                .unwrap();

            assert_eq!(run.run, "run-1");
            assert_eq!(run.session, session);
            assert_eq!(run.state, RunState::Running);
            assert_eq!(run.started_at, 3);
            assert_eq!(
                *runner.started.lock().unwrap(),
                [("investigate".to_string(), json!({"q": 1}))]
            );
            assert_eq!(f.gate.run(run.id).await.unwrap(), run);
        }

        #[tokio::test]
        async fn start_run_failing_runner_should_fail() {
            let f = fixture().await;
            let session = f.session().await;
            let runner = FakeRunner {
                start_error: Some("busy".into()),
                ..FakeRunner::default()
            };

            assert_eq!(
                f.gate.start_run(session, &runner, "p", &Value::Null).await,
                Err(GateError::Runner("busy".into()))
            );
            assert!(f.gate.runs(session).await.unwrap().is_empty());
        }

        #[tokio::test]
        async fn start_run_unknown_session_should_fail() {
            let f = fixture().await;

            assert!(matches!(
                f.gate
                    .start_run(9, &FakeRunner::default(), "p", &Value::Null)
                    .await,
                Err(GateError::NotFound(_))
            ));
        }

        #[tokio::test]
        async fn start_run_failing_store_should_fail() {
            let errors = with_each_call_failing(
                |f| Box::pin(async move { json!(f.session().await) }),
                |f, session| {
                    Box::pin(async move {
                        f.gate
                            .start_run(
                                session.as_u64().unwrap(),
                                &FakeRunner::default(),
                                "p",
                                &Value::Null,
                            )
                            .await
                    })
                },
            )
            .await;

            assert_eq!(errors.len(), 3);
        }
    }

    mod run {
        use super::*;

        #[tokio::test]
        async fn run_unknown_id_should_fail() {
            let f = fixture().await;

            assert!(matches!(f.gate.run(9).await, Err(GateError::NotFound(_))));
        }

        #[tokio::test]
        async fn run_corrupt_record_should_fail() {
            let corrupt: [(&str, DbValue); 8] = [
                ("session", "x".into()),
                ("run", 1_u64.into()),
                ("state", "lost".into()),
                ("state", 1_u64.into()),
                ("output", "{".into()),
                ("error", 1_u64.into()),
                ("started_at", "x".into()),
                ("finished_at", "x".into()),
            ];

            for (key, value) in corrupt {
                let f = fixture().await;
                let session = f.session().await;
                let run = f
                    .gate
                    .start_run(session, &FakeRunner::default(), "p", &Value::Null)
                    .await
                    .unwrap();
                f.overwrite(RUN, run.id.into(), vec![(key, value).into()])
                    .await;

                assert!(
                    matches!(f.gate.run(run.id).await, Err(GateError::Corrupt(_))),
                    "{key}"
                );
            }
        }
    }

    mod runs {
        use super::*;

        #[tokio::test]
        async fn runs_should_list_the_session_runs_oldest_first() {
            let f = fixture().await;
            let session = f.session().await;
            let other = f.session().await;
            let runner = FakeRunner::default();
            let first = f
                .gate
                .start_run(session, &runner, "p", &Value::Null)
                .await
                .unwrap();
            let second = f
                .gate
                .start_run(session, &runner, "p", &Value::Null)
                .await
                .unwrap();
            f.gate
                .start_run(other, &runner, "p", &Value::Null)
                .await
                .unwrap();

            let runs = f.gate.runs(session).await.unwrap();

            assert_eq!(runs, [first, second]);
        }

        #[tokio::test]
        async fn runs_corrupt_record_should_fail() {
            let f = fixture().await;
            let session = f.session().await;
            let run = f
                .gate
                .start_run(session, &FakeRunner::default(), "p", &Value::Null)
                .await
                .unwrap();
            f.overwrite(RUN, run.id.into(), vec![(RUN, "x").into()])
                .await;

            assert!(matches!(
                f.gate.runs(session).await,
                Err(GateError::Corrupt(_))
            ));
        }

        #[tokio::test]
        async fn runs_failing_store_should_fail() {
            let f = fixture().await;
            f.store.fault(1, Fault::Fail);

            assert!(matches!(f.gate.runs(1).await, Err(GateError::Store(_))));
        }
    }

    mod poll_run {
        use super::*;

        async fn started(f: &common::Fixture) -> u64 {
            let session = f.session().await;
            f.gate
                .start_run(session, &FakeRunner::default(), "p", &Value::Null)
                .await
                .unwrap()
                .id
        }

        #[tokio::test]
        async fn poll_run_should_store_the_final_state_once() {
            let f = fixture().await;
            let id = started(&f).await;
            let runner = FakeRunner::with(vec![
                RunStatus::Running,
                RunStatus::Done(json!({"summary": "s"})),
                RunStatus::Failed("late".into()),
            ]);
            f.clock.advance(Duration::from_millis(9));

            let running = f.gate.poll_run(id, &runner, &accept).await.unwrap();
            let done = f.gate.poll_run(id, &runner, &accept).await.unwrap();
            let again = f.gate.poll_run(id, &runner, &accept).await.unwrap();

            assert_eq!(running.state, RunState::Running);
            assert_eq!(done.state, RunState::Done);
            assert_eq!(done.output, json!({"summary": "s"}));
            assert_eq!(done.finished_at, 9);
            assert_eq!(again, done);
            assert_eq!(runner.statuses.lock().unwrap().len(), 1);
        }

        #[tokio::test]
        async fn poll_run_failed_or_invalid_should_fail_the_run() {
            let f = fixture().await;
            let failed = started(&f).await;
            let invalid = started(&f).await;
            let runner = FakeRunner::with(vec![
                RunStatus::Failed("timeout".into()),
                RunStatus::Done(json!({"other": 1})),
            ]);
            let check = |output: &Value| validate_output::<Findings>(output, 100).map(|_| ());

            let failed = f.gate.poll_run(failed, &runner, &check).await.unwrap();
            let invalid = f.gate.poll_run(invalid, &runner, &check).await.unwrap();

            assert_eq!(failed.state, RunState::Failed);
            assert_eq!(failed.error, "timeout");
            assert_eq!(invalid.state, RunState::Failed);
            assert!(invalid.error.starts_with("invalid output: missing field"));
            assert_eq!(invalid.output, Value::Null);
            assert_eq!(f.gate.run(failed.id).await.unwrap(), failed);
        }

        #[tokio::test]
        async fn poll_run_finished_concurrently_should_refuse() {
            let f = fixture().await;
            let id = started(&f).await;
            f.store.fault(
                2,
                Fault::Before(vec![
                    agdb::QueryBuilder::insert()
                        .values_uniform([("state", "failed").into()])
                        .search()
                        .index(RUN)
                        .value(id)
                        .query()
                        .into(),
                ]),
            );
            let runner = FakeRunner::with(vec![RunStatus::Done(json!({}))]);

            assert_eq!(
                f.gate.poll_run(id, &runner, &accept).await,
                Err(GateError::Refused(Refusal::Changed))
            );
        }

        #[tokio::test]
        async fn poll_run_failing_store_should_fail() {
            let errors = with_each_call_failing(
                |f| Box::pin(async move { json!(started(f).await) }),
                |f, id| {
                    Box::pin(async move {
                        let runner = FakeRunner::with(vec![RunStatus::Done(json!({}))]);
                        f.gate
                            .poll_run(id.as_u64().unwrap(), &runner, &accept)
                            .await
                    })
                },
            )
            .await;

            assert_eq!(errors.len(), 3);
        }

        #[tokio::test]
        async fn poll_run_unknown_id_should_fail() {
            let f = fixture().await;

            assert!(matches!(
                f.gate.poll_run(9, &FakeRunner::default(), &accept).await,
                Err(GateError::NotFound(_))
            ));
        }
    }
}
