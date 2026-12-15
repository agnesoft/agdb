use std::fmt::Display;

/// Error of a [`GateStore`](crate::GateStore), e.g. a failed query or
/// an unreachable database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreError {
    /// What failed.
    pub message: String,
}

impl StoreError {
    /// Creates the error with the `message`.
    pub fn new(message: impl Display) -> Self {
        Self {
            message: message.to_string(),
        }
    }
}

impl Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StoreError {}

impl From<agdb::DbError> for StoreError {
    fn from(error: agdb::DbError) -> Self {
        Self::new(error)
    }
}

impl From<agplatform::Error> for StoreError {
    fn from(error: agplatform::Error) -> Self {
        Self::new(error)
    }
}

/// Why the gate refused a request. Nothing was sent by a refused request,
/// except for [`Refusal::Changed`] after its claim was lost while a step was
/// sent; that step is then audited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The operation given to apply is not the proposal's.
    OpMismatch,
    /// The target given to apply is not the proposal's.
    TargetMismatch,
    /// The stored proposal no longer matches its hash.
    HashMismatch,
    /// The proposal expired before it was approved.
    Expired,
    /// The proposal was discarded.
    Discarded,
    /// A discarded proposal has completed or potentially in-flight writes.
    DiscardedWithEffects,
    /// The proposal was already applied with another idempotency key.
    AlreadyApplied,
    /// The proposal is being applied by the same request (same
    /// idempotency key) right now.
    InProgress,
    /// The proposal changed since the unknown outcome was reviewed.
    StaleConfirmation,
    /// The sending write returned after the worker's lease elapsed.
    LeaseElapsed,
    /// The proposal is being applied by someone else.
    Claimed {
        /// Who holds the claim.
        by: String,
    },
    /// The claim of an apply whose process stopped expired. Only the actor
    /// who claimed it can resume it, or it can be discarded.
    ClaimExpired {
        /// Who holds the expired claim.
        by: String,
    },
    /// The approver callback refused the actor.
    Approver(String),
    /// The remote state of a step changed since the proposal was shown.
    PreconditionChanged {
        /// The step whose precondition changed.
        step: String,
    },
    /// A precondition changed after earlier steps took effect.
    Partial {
        /// The step whose precondition changed.
        step: String,
    },
    /// The result of a step that was sent is not known and could not be
    /// looked up.
    UnknownStep {
        /// The step in doubt.
        step: String,
    },
    /// A person confirmed that a step was not sent, but an apply that lost
    /// its claim audited it as done and it cannot be found: discard the
    /// proposal and repair the target system by hand.
    AuditedDone {
        /// The step in doubt.
        step: String,
    },
    /// The workflow has no transition for the event in the current state.
    Transition {
        /// The current state.
        state: String,
        /// The event.
        event: String,
    },
    /// The guard of the transition refused it.
    Guard(String),
    /// The record changed concurrently, e.g. another transition or apply
    /// won the compare-and-set.
    Changed,
}

impl Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::OpMismatch => f.write_str("the operation does not match the proposal"),
            Refusal::TargetMismatch => f.write_str("the target does not match the proposal"),
            Refusal::HashMismatch => f.write_str("the proposal does not match its hash"),
            Refusal::Expired => f.write_str("the proposal expired"),
            Refusal::DiscardedWithEffects => f.write_str(
                "discarded after possible writes, review the target before proposing more work",
            ),
            Refusal::Discarded => f.write_str("the proposal was discarded"),
            Refusal::AlreadyApplied => f.write_str("the proposal was already applied"),
            Refusal::StaleConfirmation => {
                f.write_str("the proposal changed, review it again before confirming")
            }
            Refusal::LeaseElapsed => {
                f.write_str("the lease elapsed before execution, resume the proposal")
            }
            Refusal::InProgress => f.write_str("the proposal is being applied"),
            Refusal::Claimed { by } => write!(f, "the proposal is being applied by {by}"),
            Refusal::ClaimExpired { by } => write!(
                f,
                "the claim of {by} expired; only {by} can resume it, or discard it"
            ),
            Refusal::Approver(reason) => write!(f, "not approved: {reason}"),
            Refusal::PreconditionChanged { step } => {
                write!(f, "the state of step '{step}' changed, propose again")
            }
            Refusal::Partial { step } => write!(
                f,
                "the state of step '{step}' changed after earlier writes, review completed steps"
            ),
            Refusal::UnknownStep { step } => write!(
                f,
                "the result of step '{step}' is unknown, check it and confirm it was not sent"
            ),
            Refusal::AuditedDone { step } => write!(
                f,
                "step '{step}' was audited as done but cannot be found, repair it by hand"
            ),
            Refusal::Transition { state, event } => {
                write!(f, "no transition for '{event}' in state '{state}'")
            }
            Refusal::Guard(reason) => write!(f, "transition refused: {reason}"),
            Refusal::Changed => f.write_str("changed concurrently, reload and try again"),
        }
    }
}

/// Error of the [`Gate`](crate::Gate).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateError {
    /// The store failed.
    Store(StoreError),
    /// The session, proposal, run, workflow or action does not exist.
    NotFound(String),
    /// The request is invalid, e.g. a bundle without steps.
    Invalid(String),
    /// A stored record cannot be read.
    Corrupt(String),
    /// An action failed to render or to read its precondition.
    Action {
        /// The step of the action.
        step: String,
        /// What failed.
        message: String,
    },
    /// The runner failed to start a run.
    Runner(String),
    /// The request was refused.
    Refused(Refusal),
}

impl Display for GateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GateError::Store(error) => write!(f, "store: {error}"),
            GateError::NotFound(what) => write!(f, "not found: {what}"),
            GateError::Invalid(reason) => write!(f, "invalid: {reason}"),
            GateError::Corrupt(what) => write!(f, "corrupt: {what}"),
            GateError::Action { step, message } => write!(f, "step '{step}': {message}"),
            GateError::Runner(message) => write!(f, "runner: {message}"),
            GateError::Refused(refusal) => write!(f, "refused: {refusal}"),
        }
    }
}

impl std::error::Error for GateError {}

impl From<StoreError> for GateError {
    fn from(error: StoreError) -> Self {
        GateError::Store(error)
    }
}

impl From<Refusal> for GateError {
    fn from(refusal: Refusal) -> Self {
        GateError::Refused(refusal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod store_error {
        use super::*;

        mod display {
            use super::*;

            #[test]
            fn fmt_should_print_the_message() {
                assert_eq!(StoreError::new("db down").to_string(), "db down");
            }
        }

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_db_error_should_keep_the_description() {
                    let error = StoreError::from(agdb::DbError::query(
                        agdb::DbErrorType::NotAllowed,
                        "nope",
                    ));

                    assert!(error.message.contains("nope"), "{}", error.message);
                }

                #[test]
                fn from_platform_error_should_keep_the_description() {
                    let error = StoreError::from(agplatform::Error::fs("disk full"));

                    assert!(error.message.contains("disk full"), "{}", error.message);
                }
            }
        }
    }

    mod refusal {
        use super::*;

        mod display {
            use super::*;

            #[test]
            fn fmt_should_describe_each_refusal() {
                let cases = [
                    (Refusal::OpMismatch, "operation does not match"),
                    (Refusal::TargetMismatch, "target does not match"),
                    (Refusal::HashMismatch, "does not match its hash"),
                    (Refusal::Expired, "expired"),
                    (Refusal::DiscardedWithEffects, "review the target"),
                    (Refusal::Discarded, "discarded"),
                    (Refusal::AlreadyApplied, "already applied"),
                    (Refusal::StaleConfirmation, "review it again"),
                    (Refusal::LeaseElapsed, "lease elapsed"),
                    (Refusal::InProgress, "is being applied"),
                    (Refusal::Claimed { by: "bob".into() }, "applied by bob"),
                    (
                        Refusal::ClaimExpired { by: "bob".into() },
                        "only bob can resume it",
                    ),
                    (Refusal::Approver("no".into()), "not approved: no"),
                    (
                        Refusal::AuditedDone { step: "s".into() },
                        "repair it by hand",
                    ),
                    (
                        Refusal::PreconditionChanged { step: "s".into() },
                        "step 's' changed",
                    ),
                    (
                        Refusal::Partial { step: "s".into() },
                        "review completed steps",
                    ),
                    (
                        Refusal::UnknownStep { step: "s".into() },
                        "step 's' is unknown",
                    ),
                    (
                        Refusal::Transition {
                            state: "a".into(),
                            event: "e".into(),
                        },
                        "'e' in state 'a'",
                    ),
                    (Refusal::Guard("no".into()), "transition refused: no"),
                    (Refusal::Changed, "changed concurrently"),
                ];

                for (refusal, expected) in cases {
                    let text = refusal.to_string();
                    assert!(text.contains(expected), "{refusal:?}: {text}");
                }
            }
        }
    }

    mod gate_error {
        use super::*;

        mod display {
            use super::*;

            #[test]
            fn fmt_should_describe_each_error() {
                let cases = [
                    (GateError::Store(StoreError::new("down")), "store: down"),
                    (GateError::NotFound("x".into()), "not found: x"),
                    (GateError::Invalid("x".into()), "invalid: x"),
                    (GateError::Corrupt("x".into()), "corrupt: x"),
                    (
                        GateError::Action {
                            step: "s".into(),
                            message: "m".into(),
                        },
                        "step 's': m",
                    ),
                    (GateError::Runner("x".into()), "runner: x"),
                    (
                        GateError::Refused(Refusal::Expired),
                        "refused: the proposal expired",
                    ),
                ];

                for (error, expected) in cases {
                    assert_eq!(error.to_string(), expected, "{error:?}");
                }
            }
        }

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_store_error_should_wrap_it() {
                    assert_eq!(
                        GateError::from(StoreError::new("x")),
                        GateError::Store(StoreError::new("x"))
                    );
                }

                #[test]
                fn from_refusal_should_wrap_it() {
                    assert_eq!(
                        GateError::from(Refusal::Changed),
                        GateError::Refused(Refusal::Changed)
                    );
                }
            }
        }
    }
}
