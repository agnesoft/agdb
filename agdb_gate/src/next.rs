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
    /// key) and `confirm_not_sent_version: Some(reviewed.version)`. The confirmation
    /// is taken only once the step's lookup works again (its error then no
    /// longer says `lookup failed`).
    Check,
    /// Someone is applying it right now: show it again later.
    Wait,
    /// Every step was sent, but the session cannot take the bundle's
    /// event, e.g. another bundle moved it first: a person sorts out the
    /// session, then applies again with a new request or leaves it.
    Unfinished,
    /// Some writes may have taken effect but the rest cannot follow: a
    /// precondition changed after earlier steps were done, or a discarded
    /// proposal has steps done, sending or unknown. A person reconciles the
    /// outstanding writes, reviews the done ones and proposes only the
    /// remaining work, as proposing the whole bundle again would repeat
    /// them.
    Partial,
    /// It can no longer be applied (expired, discarded, or the remote state
    /// changed): propose again.
    ProposeAgain,
    /// It is not allowed: the approver, the operation, the target or the
    /// session's workflow refused it, an expired claim of another actor
    /// holds it (that actor resumes it, or it is discarded), or the
    /// confirmation is of an older version (show it again for a new
    /// review).
    Refused,
    /// The records or the setup are wrong: a changed or corrupt record, an
    /// unregistered action, an invalid request, or a step that cannot be
    /// sent as it is or only a person can repair. That includes a bundle
    /// with an unknown step and a step its action refuses: the unknown
    /// write still needs checking, but applying again cannot get past the
    /// refused one.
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
        } else if proposal.status == ProposalStatus::Discarded {
            if proposal.has_possible_effects() {
                Self::Partial
            } else {
                Self::ProposeAgain
            }
        } else if proposal
            .steps
            .iter()
            .any(|step| step.issue == Some(StepIssue::NotSent))
        {
            // WHY: a step its action refuses stops every apply, so a person
            // confirming an unknown step before it would never get further.
            Self::Broken
        } else if let Some(step) = unknown {
            if step.issue == Some(StepIssue::AuditedDone) {
                Self::Broken
            } else {
                Self::Check
            }
        } else if failed.is_some() {
            Self::Retry
        } else if proposal
            .steps
            .iter()
            .any(|step| step.issue == Some(StepIssue::PreconditionChanged))
        {
            if proposal
                .steps
                .iter()
                .any(|step| step.state == StepState::Done)
            {
                Self::Partial
            } else {
                Self::ProposeAgain
            }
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
                Refusal::Partial { .. } | Refusal::DiscardedWithEffects => Self::Partial,
                Refusal::AlreadyApplied => Self::Done,
                Refusal::Changed | Refusal::LeaseElapsed => Self::Retry,
                Refusal::UnknownStep { .. } => Self::Check,
                Refusal::InProgress | Refusal::Claimed { .. } => Self::Wait,
                Refusal::Expired | Refusal::Discarded | Refusal::PreconditionChanged { .. } => {
                    Self::ProposeAgain
                }
                Refusal::StaleConfirmation
                | Refusal::ClaimExpired { .. }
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
