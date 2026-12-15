use crate::BoxFuture;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// What happened when a step was sent. The output is JSON for an
/// [`Action`] and the action's own type for a [`TypedAction`].
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome<T = Value> {
    /// The step was done, with its output (e.g. the key of a created
    /// ticket). Later steps can refer to its fields with
    /// `{steps.<name>.<field>}`.
    Done(T),
    /// The step was refused or failed, and nothing was changed.
    Failed(String),
    /// The step cannot be sent as it is, and nothing was sent: applying it
    /// again fails alike, e.g. the filled request is out of scope. Its bundle
    /// is [`Next::Broken`](crate::Next::Broken).
    NotSent(String),
    /// It is not known whether the step took effect, e.g. after a timeout.
    /// The gate then calls [`Action::lookup_unknown`].
    Unknown(String),
}

/// One kind of outward write, e.g. creating a ticket. Consumers implement
/// it for each write they allow; the [`Gate`](crate::Gate) decides
/// when it may be sent.
///
/// The request an action renders is shown to the approver, hashed and
/// stored, and later sent exactly as stored, with placeholders filled in.
/// An action never retries a write: a write whose result is not seen is
/// reported as [`Outcome::Unknown`] and resolved with
/// [`Action::lookup_unknown`].
pub trait Action: Send + Sync {
    /// The name the steps of a bundle refer to.
    fn name(&self) -> &str;

    /// Renders the exact request for the `input`, as data. The request may
    /// contain placeholders `{steps.<name>.<field>}` of earlier steps.
    /// Every string value of the request (not object keys) is read for
    /// placeholders; `<field>` names a top-level field of the output. So
    /// text from elsewhere (e.g. drafted by an agent) that contains one is
    /// filled in too, or refused when proposing if it names no earlier
    /// step, and a request with a placeholder anywhere has no
    /// precondition. Pass such text through [`literal`](crate::literal) if
    /// it must be sent as it is. Called when proposing, it must not change
    /// anything.
    fn render<'a>(&'a self, input: &'a Value) -> BoxFuture<'a, Result<Value, String>>;

    /// Reads the current remote state the `request` depends on, e.g. the
    /// current fields of the ticket it updates, or whether a ticket with
    /// its label already exists. It is read when proposing (shown as the
    /// current state) and again before applying, and the bundle is refused
    /// if it changed, also when an apply resumes after a failed step. It
    /// must therefore not depend on the effects of earlier steps of the
    /// bundle (e.g. count the tickets an earlier step creates), or a
    /// resumed bundle is refused. Only called for requests without
    /// placeholders anywhere, so keep text from elsewhere free of them with
    /// [`literal`](crate::literal).
    fn precondition<'a>(&'a self, request: &'a Value) -> BoxFuture<'a, Result<Value, String>>;

    /// Sends the filled `request` once.
    fn execute<'a>(&'a self, request: &'a Value) -> BoxFuture<'a, Outcome>;

    /// Looks up whether a `request` whose result was not seen took effect,
    /// e.g. by searching for a label it set. Returns its output if it did,
    /// `None` if it cannot be found.
    fn lookup_unknown<'a>(
        &'a self,
        request: &'a Value,
    ) -> BoxFuture<'a, Result<Option<Value>, String>>;
}

/// An [`Action`] with its own types for the input, the request, the
/// current remote state and the output, registered with
/// [`Gate::with_typed_action`](crate::Gate::with_typed_action) and used in
/// bundles with [`BundleDraft::typed_step`](crate::BundleDraft::typed_step).
///
/// The gate still stores, hashes and shows the request as JSON: the types
/// are serialized to JSON when proposing and the filled request is read
/// back into [`TypedAction::Request`] when it is sent. A placeholder
/// ([`placeholder`](crate::placeholder)) therefore goes into a field whose
/// type accepts the output value it is filled with, usually a `String`. An
/// input, request or output that does not convert refuses the step: render
/// fails when proposing, and a request that does not read back fails the
/// step without sending it.
pub trait TypedAction: Send + Sync + 'static {
    /// The name the steps of a bundle refer to.
    const NAME: &'static str;
    /// What a step gives the action to render.
    type Input: Serialize + DeserializeOwned + Send;
    /// The exact request shown, stored and sent.
    type Request: Serialize + DeserializeOwned + Send + Sync;
    /// The remote state the request depends on, `()` for none.
    type Current: Serialize + Send;
    /// What a sent request returns, e.g. the key of a created ticket.
    type Output: Serialize + DeserializeOwned + Send;

    /// See [`Action::render`].
    fn render(&self, input: Self::Input) -> BoxFuture<'_, Result<Self::Request, String>>;

    /// See [`Action::precondition`].
    fn precondition<'a>(
        &'a self,
        request: &'a Self::Request,
    ) -> BoxFuture<'a, Result<Self::Current, String>>;

    /// See [`Action::execute`].
    fn execute<'a>(&'a self, request: &'a Self::Request) -> BoxFuture<'a, Outcome<Self::Output>>;

    /// See [`Action::lookup_unknown`].
    fn lookup_unknown<'a>(
        &'a self,
        request: &'a Self::Request,
    ) -> BoxFuture<'a, Result<Option<Self::Output>, String>>;
}

/// A [`TypedAction`] as an [`Action`].
pub(crate) struct Typed<A>(pub(crate) A);

impl<A: TypedAction> Action for Typed<A> {
    fn name(&self) -> &str {
        A::NAME
    }

    fn render<'a>(&'a self, input: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let request = self.0.render(decode("input", input)?).await?;
            encode("request", &request)
        })
    }

    fn precondition<'a>(&'a self, request: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let current = self.0.precondition(&decode("request", request)?).await?;
            encode("current state", &current)
        })
    }

    fn execute<'a>(&'a self, request: &'a Value) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let request = match decode::<A::Request>("request", request) {
                Ok(request) => request,
                Err(error) => return Outcome::NotSent(error),
            };

            match self.0.execute(&request).await {
                // WHY: the request was sent, so an output that cannot be
                // stored leaves its result unknown rather than failed.
                Outcome::Done(output) => match encode("output", &output) {
                    Ok(output) => Outcome::Done(output),
                    Err(error) => Outcome::Unknown(error),
                },
                Outcome::Failed(reason) => Outcome::Failed(reason),
                Outcome::NotSent(reason) => Outcome::NotSent(reason),
                Outcome::Unknown(reason) => Outcome::Unknown(reason),
            }
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        request: &'a Value,
    ) -> BoxFuture<'a, Result<Option<Value>, String>> {
        Box::pin(async move {
            match self.0.lookup_unknown(&decode("request", request)?).await? {
                Some(output) => Ok(Some(encode("output", &output)?)),
                None => Ok(None),
            }
        })
    }
}

fn decode<T: DeserializeOwned>(what: &str, value: &Value) -> Result<T, String> {
    T::deserialize(value).map_err(|error| format!("invalid {what}: {error}"))
}

fn encode<T: Serialize>(what: &str, value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| format!("the {what} cannot be stored: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde::Serializer;
    use serde_json::json;
    use std::sync::Mutex;

    /// Text that fails to serialize when it is `unstorable`.
    #[derive(Clone, Debug, PartialEq, Deserialize)]
    struct Text(String);

    impl Serialize for Text {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            if self.0 == "unstorable" {
                Err(serde::ser::Error::custom("unstorable"))
            } else {
                serializer.serialize_str(&self.0)
            }
        }
    }

    /// Echoes its request as the request, the current state and the
    /// output, unless told to fail.
    #[derive(Default)]
    struct Echo {
        error: Option<String>,
        outcome: Option<Outcome<Text>>,
        found: Option<Text>,
        sent: Mutex<Vec<Text>>,
    }

    impl Echo {
        fn failing() -> Self {
            Self {
                error: Some("refused".into()),
                ..Self::default()
            }
        }

        fn result<T>(&self, value: T) -> Result<T, String> {
            match &self.error {
                Some(error) => Err(error.clone()),
                None => Ok(value),
            }
        }
    }

    impl TypedAction for Echo {
        const NAME: &'static str = "echo";
        type Input = Text;
        type Request = Text;
        type Current = Text;
        type Output = Text;

        fn render(&self, input: Text) -> BoxFuture<'_, Result<Text, String>> {
            Box::pin(async move { self.result(input) })
        }

        fn precondition<'a>(&'a self, request: &'a Text) -> BoxFuture<'a, Result<Text, String>> {
            Box::pin(async move { self.result(request.clone()) })
        }

        fn execute<'a>(&'a self, request: &'a Text) -> BoxFuture<'a, Outcome<Text>> {
            Box::pin(async move {
                self.sent.lock().unwrap().push(request.clone());
                self.outcome
                    .clone()
                    .unwrap_or(Outcome::Done(request.clone()))
            })
        }

        fn lookup_unknown<'a>(
            &'a self,
            _request: &'a Text,
        ) -> BoxFuture<'a, Result<Option<Text>, String>> {
            Box::pin(async move { self.result(self.found.clone()) })
        }
    }

    mod typed {
        use super::*;

        mod action {
            use super::*;

            mod name {
                use super::*;

                #[test]
                fn name_should_be_the_typed_name() {
                    assert_eq!(Typed(Echo::default()).name(), "echo");
                }
            }

            mod render {
                use super::*;

                #[tokio::test]
                async fn render_should_return_the_typed_request_as_json() {
                    let request = Typed(Echo::default()).render(&json!("hi")).await;

                    assert_eq!(request, Ok(json!("hi")));
                }

                #[tokio::test]
                async fn render_invalid_input_should_fail() {
                    let request = Typed(Echo::default()).render(&json!(1)).await;

                    assert!(request.unwrap_err().starts_with("invalid input: "));
                }

                #[tokio::test]
                async fn render_refused_should_fail() {
                    let request = Typed(Echo::failing()).render(&json!("hi")).await;

                    assert_eq!(request, Err("refused".to_string()));
                }

                #[tokio::test]
                async fn render_unstorable_request_should_fail() {
                    let request = Typed(Echo::default()).render(&json!("unstorable")).await;

                    assert!(
                        request
                            .unwrap_err()
                            .starts_with("the request cannot be stored: ")
                    );
                }
            }

            mod precondition {
                use super::*;

                #[tokio::test]
                async fn precondition_should_return_the_typed_state_as_json() {
                    let current = Typed(Echo::default()).precondition(&json!("hi")).await;

                    assert_eq!(current, Ok(json!("hi")));
                }

                #[tokio::test]
                async fn precondition_invalid_request_should_fail() {
                    let current = Typed(Echo::default()).precondition(&json!(1)).await;

                    assert!(current.unwrap_err().starts_with("invalid request: "));
                }

                #[tokio::test]
                async fn precondition_refused_should_fail() {
                    let current = Typed(Echo::failing()).precondition(&json!("hi")).await;

                    assert_eq!(current, Err("refused".to_string()));
                }

                #[tokio::test]
                async fn precondition_unstorable_state_should_fail() {
                    let current = Typed(Echo::default())
                        .precondition(&json!("unstorable"))
                        .await;

                    assert!(
                        current
                            .unwrap_err()
                            .starts_with("the current state cannot be stored: ")
                    );
                }
            }

            mod execute {
                use super::*;

                #[tokio::test]
                async fn execute_should_send_the_typed_request_and_return_the_output_as_json() {
                    let action = Typed(Echo::default());

                    let outcome = action.execute(&json!("hi")).await;

                    assert_eq!(outcome, Outcome::Done(json!("hi")));
                    assert_eq!(*action.0.sent.lock().unwrap(), vec![Text("hi".into())]);
                }

                #[tokio::test]
                async fn execute_invalid_request_should_fail_without_sending() {
                    let action = Typed(Echo::default());

                    let outcome = action.execute(&json!(1)).await;

                    assert!(
                        matches!(outcome, Outcome::NotSent(reason) if reason.starts_with("invalid request: "))
                    );
                    assert!(action.0.sent.lock().unwrap().is_empty());
                }

                #[tokio::test]
                async fn execute_not_sent_should_not_be_sent() {
                    let action = Typed(Echo {
                        outcome: Some(Outcome::NotSent("out of scope".into())),
                        ..Echo::default()
                    });

                    let outcome = action.execute(&json!("hi")).await;

                    assert_eq!(outcome, Outcome::NotSent("out of scope".into()));
                }

                #[tokio::test]
                async fn execute_failed_should_fail() {
                    let action = Typed(Echo {
                        outcome: Some(Outcome::Failed("409".into())),
                        ..Echo::default()
                    });

                    let outcome = action.execute(&json!("hi")).await;

                    assert_eq!(outcome, Outcome::Failed("409".into()));
                }

                #[tokio::test]
                async fn execute_unknown_should_be_unknown() {
                    let action = Typed(Echo {
                        outcome: Some(Outcome::Unknown("timeout".into())),
                        ..Echo::default()
                    });

                    let outcome = action.execute(&json!("hi")).await;

                    assert_eq!(outcome, Outcome::Unknown("timeout".into()));
                }

                #[tokio::test]
                async fn execute_unstorable_output_should_be_unknown() {
                    let action = Typed(Echo {
                        outcome: Some(Outcome::Done(Text("unstorable".into()))),
                        ..Echo::default()
                    });

                    let outcome = action.execute(&json!("hi")).await;

                    assert!(
                        matches!(outcome, Outcome::Unknown(reason) if reason.starts_with("the output cannot be stored: "))
                    );
                }
            }

            mod lookup_unknown {
                use super::*;

                #[tokio::test]
                async fn lookup_unknown_should_return_the_found_output_as_json() {
                    let action = Typed(Echo {
                        found: Some(Text("found".into())),
                        ..Echo::default()
                    });

                    let found = action.lookup_unknown(&json!("hi")).await;

                    assert_eq!(found, Ok(Some(json!("found"))));
                }

                #[tokio::test]
                async fn lookup_unknown_not_found_should_return_none() {
                    let found = Typed(Echo::default()).lookup_unknown(&json!("hi")).await;

                    assert_eq!(found, Ok(None));
                }

                #[tokio::test]
                async fn lookup_unknown_invalid_request_should_fail() {
                    let found = Typed(Echo::default()).lookup_unknown(&json!(1)).await;

                    assert!(found.unwrap_err().starts_with("invalid request: "));
                }

                #[tokio::test]
                async fn lookup_unknown_refused_should_fail() {
                    let found = Typed(Echo::failing()).lookup_unknown(&json!("hi")).await;

                    assert_eq!(found, Err("refused".to_string()));
                }

                #[tokio::test]
                async fn lookup_unknown_unstorable_output_should_fail() {
                    let action = Typed(Echo {
                        found: Some(Text("unstorable".into())),
                        ..Echo::default()
                    });

                    let found = action.lookup_unknown(&json!("hi")).await;

                    assert!(
                        found
                            .unwrap_err()
                            .starts_with("the output cannot be stored: ")
                    );
                }
            }
        }
    }
}
