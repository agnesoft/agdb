use crate::GateError;
use crate::Proposal;
use crate::ProposalStatus;
use crate::Refusal;
use crate::StepIssue;
use crate::StepState;

/// What to do after [`Gate::apply`](crate::Gate::apply), so that a
/// consumer handles a few cases instead of every result and refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Every step is done (by this or another request).
    Done,
    /// Apply again with a new request, e.g. after a failed step, a
    /// precondition that could not be read or a failing store. After a store
    /// error the claim may still be held until its lease ends, and only the
    /// same actor can then resume it.
    Retry,
    /// A step may have taken effect: a person checks the target system and,
    /// if it did not, applies again with a new request (a new idempotency
    /// key) and `confirm_not_sent`. The confirmation
    /// is taken only once the step's lookup works again (its error then no
    /// longer says `lookup failed`).
    Check,
    /// Someone is applying it right now: show it again later.
    Wait,
    /// Every step was sent, but the session cannot take the bundle's
    /// event, e.g. another bundle moved it first: a person sorts out the
    /// session, then applies again with a new request or leaves it.
    Unfinished,
    /// It can no longer be applied (expired, discarded, or the remote state
    /// changed): propose again.
    ProposeAgain,
    /// It is not allowed: the approver, the operation, the target or the
    /// session's workflow refused it, or an expired claim of another actor
    /// holds it (that actor resumes it, or it is discarded).
    Refused,
    /// The records or the setup are wrong: a changed or corrupt record, an
    /// unregistered action, an invalid request, or a step that cannot be
    /// sent as it is or only a person can repair.
    Broken,
}

impl Next {
    /// Classifies the `result` of an apply.
    pub fn of(result: &Result<Proposal, GateError>) -> Self {
        match result {
            Ok(proposal) => Self::of_proposal(proposal),
            Err(error) => Self::of_error(error),
        }
    }

    fn of_proposal(proposal: &Proposal) -> Self {
        let unknown = proposal
            .steps
            .iter()
            .find(|step| step.state == StepState::Unknown);
        let failed = proposal
            .steps
            .iter()
            .find(|step| step.state == StepState::Failed);

        if proposal.status == ProposalStatus::Done {
            Self::Done
        } else if let Some(step) = unknown {
            if step.issue == Some(StepIssue::AuditedDone) {
                Self::Broken
            } else {
                Self::Check
            }
        } else if let Some(step) = failed {
            if step.issue == Some(StepIssue::NotSent) {
                Self::Broken
            } else {
                Self::Retry
            }
        } else if proposal
            .steps
            .iter()
            .any(|step| step.issue == Some(StepIssue::PreconditionChanged))
        {
            Self::ProposeAgain
        } else if proposal
            .steps
            .iter()
            .all(|step| step.state == StepState::Done)
        {
            Self::Unfinished
        } else {
            Self::Retry
        }
    }

    fn of_error(error: &GateError) -> Self {
        match error {
            GateError::Store(_) | GateError::Action { .. } | GateError::Runner(_) => Self::Retry,
            GateError::NotFound(_) | GateError::Invalid(_) | GateError::Corrupt(_) => Self::Broken,
            GateError::Refused(refusal) => match refusal {
                Refusal::AlreadyApplied => Self::Done,
                Refusal::Changed => Self::Retry,
                Refusal::UnknownStep { .. } => Self::Check,
                Refusal::InProgress | Refusal::Claimed { .. } => Self::Wait,
                Refusal::Expired | Refusal::Discarded | Refusal::PreconditionChanged { .. } => {
                    Self::ProposeAgain
                }
                Refusal::ClaimExpired { .. }
                | Refusal::Approver(_)
                | Refusal::OpMismatch
                | Refusal::TargetMismatch
                | Refusal::Transition { .. }
                | Refusal::Guard(_) => Self::Refused,
                Refusal::HashMismatch | Refusal::AuditedDone { .. } => Self::Broken,
            },
        }
    }
}
