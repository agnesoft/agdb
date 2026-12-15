use crate::Action;
use crate::AuditEntry;
use crate::BoxFuture;
use crate::ExecutionContext;
use crate::Gate;
use crate::GateError;
use crate::Outcome;
use crate::Proposal;
use crate::ProposalStatus;
use crate::Refusal;
use crate::StepIssue;
use crate::StepState;
use crate::action::RegisteredAction;
use crate::proposal::proposal_alias;
use crate::template::fill;
use crate::template::referenced_steps;
use agdb::QueryBuilder;
use agdb::QueryType;
use agplatform::Clock;
use serde_json::Value;

/// Decides whether an actor may apply a proposal, e.g. that they own its
/// session and may write to its target.
pub trait Approver: Send + Sync {
    /// Returns why the `actor` may not apply the `proposal`.
    fn approve<'a>(
        &'a self,
        actor: &'a str,
        proposal: &'a Proposal,
    ) -> BoxFuture<'a, Result<(), String>>;
}

/// A request to apply a proposal.
pub struct Apply<'a> {
    /// The proposal's hash, as shown to the approver.
    pub hash: &'a str,
    /// The proposal's operation, as shown.
    pub op: &'a str,
    /// The proposal's target, as shown.
    pub target: &'a str,
    /// Who applies it.
    pub actor: &'a str,
    /// Identifies the request, so that a retried request (e.g. after a
    /// timeout) is recognised as the same one and sends nothing once the
    /// proposal is done or stopped. It must not be empty.
    pub idempotency_key: &'a str,
    /// Decides whether the actor may apply it.
    pub approver: &'a dyn Approver,
    /// Set to the proposal version a person reviewed when confirming an
    /// unknown write had no effect. Use None for ordinary attempts. Never
    /// substitute a newer version without a fresh review.
    pub confirm_not_sent: Option<u64>,
}

struct StepResult {
    state: StepState,
    output: Value,
    error: Option<String>,
    issue: Option<StepIssue>,
}

impl StepResult {
    fn done(output: Value) -> Self {
        Self {
            state: StepState::Done,
            output,
            error: None,
            issue: None,
        }
    }

    fn not_done(state: StepState, error: String) -> Self {
        Self {
            state,
            output: Value::Null,
            error: Some(error),
            issue: None,
        }
    }

    fn not_sent(error: String) -> Self {
        Self {
            issue: Some(StepIssue::NotSent),
            ..Self::not_done(StepState::Failed, format!("{NOT_SENT}: {error}"))
        }
    }
}

/// The error of a pending step whose precondition changed.
const PRECONDITION_CHANGED: &str = "precondition changed";

/// Starts the error of a step that cannot be sent as it is, e.g. a
/// placeholder whose output has no value: applying it again fails alike.
const NOT_SENT: &str = "not sent";

/// The error of a step that is not found but was audited as done by an apply
/// that lost its claim: only a person can repair it.
const AUDITED_DONE: &str = "not found, but audited as done by an apply that lost its claim";

struct Pending<'a> {
    index: usize,
    action: &'a dyn RegisteredAction,
    dependencies: Vec<String>,
}

impl<C: Clock> Gate<C> {
    /// Applies the proposal of the `request`: checks it, claims it once,
    /// re-checks the preconditions and sends each pending step once, in
    /// order, filling in the placeholders from the earlier steps' outputs.
    ///
    /// A step that fails or whose result is unknown stops the bundle and
    /// releases the claim; applying it again (with a new approval) resumes
    /// with pending steps in order. An unknown step is first looked up
    /// with [`Action::lookup_unknown`], and is sent again only with
    /// [`Apply::confirm_not_sent`].
    ///
    /// With [`BundleDraft::with_transition`](crate::BundleDraft::with_transition), the session takes the event in
    /// the write that marks the proposal done. If the session can no longer
    /// take it once the steps are sent (e.g. another bundle moved it in the
    /// meantime), the proposal is returned stopped with every step done
    /// ([`Next::Unfinished`](crate::Next::Unfinished)); applying it again
    /// when the session can take it sends nothing and completes it.
    ///
    /// Returns the proposal as it is after the apply: done, stopped at a
    /// failed or unknown step, or stopped with every step done.
    /// [`Next::of`](crate::Next::of) tells what to do with any result.
    ///
    /// # Errors
    ///
    /// `NotFound` if the proposal or one of its actions does not exist,
    /// `Invalid` if the idempotency key is empty, `Action` if a precondition
    /// cannot be read, `Store` if the store fails and `Corrupt` if a record
    /// cannot be read. A precondition read or store operation can fail
    /// after earlier writes. Resume the same proposal to skip completed steps.
    /// A changed precondition after earlier writes returns [`Refusal::Partial`].
    /// An unresolved earlier send takes precedence over a precondition
    /// failure and returns [`Refusal::UnknownStep`].
    ///
    /// Refused, with nothing sent, if the operation or target differ, the
    /// stored proposal does not match its hash, it expired while none of its
    /// steps took effect, it was discarded or applied with another
    /// idempotency key, it is claimed (or its claim by another actor
    /// expired), the approver refuses, the session cannot take the bundle's
    /// event at preflight, a precondition changed before any writes, or
    /// an earlier send is still unknown. Validation failures return a
    /// stopped proposal with [`StepIssue::NotSent`].
    pub async fn apply(&self, request: &Apply<'_>) -> Result<Proposal, GateError> {
        let mut proposal = self.show(request.hash).await?;

        if self.check(&proposal, request).await? {
            return Ok(proposal);
        }

        // WHY: checked before anything is sent, so a bundle is not sent for
        // a session that cannot take its event.
        if !proposal.event.is_empty() {
            let session = self.session(proposal.session).await?;
            self.next_session(&session, &proposal.event, None)?;
        }

        let actions = proposal
            .steps
            .iter()
            .map(|step| self.action(&step.action))
            .collect::<Result<Vec<_>, _>>()?;

        self.claim(&mut proposal, request).await?;

        let mut pending = Vec::new();
        for (index, action) in actions.into_iter().enumerate() {
            let state = proposal.steps[index].state;
            if matches!(state, StepState::Sending | StepState::Unknown) {
                self.resolve(&mut proposal, index, action.as_action(), request)
                    .await?;
            }
            let step = &mut proposal.steps[index];
            if step.state != StepState::Done {
                // WHY: confirmation authorizes this attempt only. If preflight
                // stops it, the next attempt must reconcile the original write.
                if step.state != StepState::Unknown {
                    step.state = StepState::Pending;
                    step.output = Value::Null;
                    step.error = None;
                    step.issue = None;
                }
                pending.push(Pending {
                    index,
                    action,
                    dependencies: referenced_steps(&step.request),
                });
            }
        }

        if pending.len() > 1
            && !self
                .preflight(&mut proposal, &pending, request.actor)
                .await?
        {
            return Ok(proposal);
        }
        for step in pending {
            self.recheck(&mut proposal, &step).await?;
            if !self.send(&mut proposal, &step, request).await? {
                return Ok(proposal);
            }
        }
        self.finish(&mut proposal).await?;
        Ok(proposal)
    }

    /// Marks the `proposal` done, taking its session event in the same batch.
    async fn finish(&self, proposal: &mut Proposal) -> Result<(), GateError> {
        if proposal.event.is_empty() {
            proposal.status = ProposalStatus::Done;
            return self.write(proposal, vec![]).await;
        }

        loop {
            let session = self.session(proposal.session).await?;
            let next = match self.next_session(&session, &proposal.event, None) {
                Ok(next) => next,
                Err(_) => {
                    // WHY: the steps stay done; the proposal stays stopped
                    // until its session can take the event, so done always
                    // means the session moved. It is returned, not refused,
                    // as its writes were sent.
                    proposal.release(ProposalStatus::Stopped);
                    return self.write(proposal, vec![]).await;
                }
            };
            let session_swap = self.session_swap(&session, &next).await?;
            proposal.status = ProposalStatus::Done;

            match self.write(proposal, vec![session_swap]).await {
                // WHY: the session moved on since it was read, which failed
                // the batch; it is read again and the event checked again.
                Err(GateError::Store(error)) => {
                    proposal.version -= 1;
                    proposal.status = ProposalStatus::Applying;

                    if self.session(proposal.session).await?.version == session.version {
                        return Err(GateError::Store(error));
                    }
                }
                written => return written,
            }
        }
    }

    /// Checks the `request` may apply the `proposal`. Returns `true` if the
    /// same request applied it already.
    async fn check(&self, proposal: &Proposal, request: &Apply<'_>) -> Result<bool, GateError> {
        if request.idempotency_key.is_empty() {
            return Err(GateError::Invalid(
                "the idempotency key is empty".to_string(),
            ));
        }

        if proposal.op != request.op {
            return Err(Refusal::OpMismatch.into());
        }

        if proposal.target != request.target {
            return Err(Refusal::TargetMismatch.into());
        }

        if proposal.content_hash() != proposal.hash {
            return Err(Refusal::HashMismatch.into());
        }

        // WHY: asked before a repeated request gets the applied proposal
        // back, as it holds the outputs of the steps.
        request
            .approver
            .approve(request.actor, proposal)
            .await
            .map_err(Refusal::Approver)?;

        match proposal.status {
            // WHY: a repeated request (e.g. after a lost response) gets the
            // proposal as it is; resuming a stopped one takes a new request,
            // as a person approved only the attempt they asked for.
            ProposalStatus::Done | ProposalStatus::Stopped
                if proposal.idempotency_key == request.idempotency_key =>
            {
                return Ok(true);
            }
            ProposalStatus::Done => return Err(Refusal::AlreadyApplied.into()),
            ProposalStatus::Discarded if proposal.has_possible_effects() => {
                return Err(Refusal::DiscardedWithEffects.into());
            }
            ProposalStatus::Discarded => return Err(Refusal::Discarded.into()),
            _ => {}
        }

        // WHY: a duplicate of the latest attempt can return its result
        // above. An older confirmation cannot authorize a different attempt.
        // The claim compares this same version if another worker intervenes.
        if let Some(version) = request.confirm_not_sent
            && version != proposal.version
        {
            return Err(Refusal::StaleConfirmation.into());
        }

        let now = self.now();
        let unsent = !proposal.has_possible_effects();

        // WHY: a proposal of which nothing took effect (a failed step changed
        // nothing) must not stay appliable after the approval expired; one
        // partly sent can resume.
        if unsent && now > proposal.expires_at {
            return Err(Refusal::Expired.into());
        }

        if proposal.status == ProposalStatus::Applying {
            if now <= proposal.lease_until && proposal.idempotency_key == request.idempotency_key {
                return Err(Refusal::InProgress.into());
            }

            if now <= proposal.lease_until {
                return Err(Refusal::Claimed {
                    by: proposal.claimed_by.clone(),
                }
                .into());
            }

            if proposal.claimed_by != request.actor {
                return Err(Refusal::ClaimExpired {
                    by: proposal.claimed_by.clone(),
                }
                .into());
            }
        }

        Ok(false)
    }

    async fn claim(&self, proposal: &mut Proposal, request: &Apply<'_>) -> Result<(), GateError> {
        proposal.status = ProposalStatus::Applying;
        proposal.claimed_by = request.actor.to_string();
        proposal.idempotency_key = request.idempotency_key.to_string();
        proposal.lease_until = self.later(self.lease);
        // WHY: two copies of one request write the same values otherwise,
        // and the loser would read the winner's claim as its own lost
        // response.
        proposal.claim = self.next_id().await?;
        self.write(proposal, vec![]).await
    }

    async fn audited_done(&self, proposal: &Proposal, step: &str) -> Result<bool, GateError> {
        Ok(self
            .audit(&proposal.hash)
            .await?
            .iter()
            .any(|entry| entry.step == step && entry.status == StepState::Done))
    }

    /// Resolves a step sent before whose result was not seen.
    async fn resolve(
        &self,
        proposal: &mut Proposal,
        index: usize,
        action: &dyn Action,
        request: &Apply<'_>,
    ) -> Result<(), GateError> {
        let filled = fill(&proposal.steps[index].request, &proposal.outputs())
            .unwrap_or(proposal.steps[index].request.clone());

        let context = ExecutionContext::new(&proposal.hash, &proposal.steps[index].name);
        let (lookup, issue) = match action.lookup_unknown(&context, &filled).await {
            Ok(Some(output)) => {
                return self
                    .record(
                        proposal,
                        index,
                        request.actor,
                        &filled,
                        StepResult::done(output),
                    )
                    .await;
            }
            // WHY: an empty or failed lookup cannot disprove a recorded success.
            Ok(None) | Err(_) if proposal.steps[index].issue == Some(StepIssue::AuditedDone) => {
                (AUDITED_DONE.to_string(), Some(StepIssue::AuditedDone))
            }
            // WHY: the confirmation is trusted only if the lookup ran, so a
            // person never confirms against a lookup that failed, and only
            // for a step a person could see as unknown: one left sending may
            // still be in flight.
            Ok(None)
                if request.confirm_not_sent.is_some()
                    && proposal.steps[index].state == StepState::Unknown =>
            {
                // WHY: an apply that lost its claim while sending audits the
                // step on its own, possibly after it was marked unknown.
                let step = &proposal.steps[index].name;
                if !self.audited_done(proposal, step).await? {
                    return Ok(());
                }

                (AUDITED_DONE.to_string(), Some(StepIssue::AuditedDone))
            }
            Ok(None) => ("not found".to_string(), None),
            Err(error) => (format!("lookup failed: {error}"), None),
        };
        let step = proposal.steps[index].name.clone();

        if proposal.steps[index].state == StepState::Sending {
            // WHY: a step left sending by a lost apply becomes unknown and is
            // audited, as one whose response was lost.
            let result = StepResult::not_done(
                StepState::Unknown,
                format!("left sending by an earlier apply; {lookup}"),
            );
            self.record(proposal, index, request.actor, &filled, result)
                .await?;
        } else {
            proposal.steps[index].error = Some(lookup);
            proposal.steps[index].issue = issue;
            proposal.release(ProposalStatus::Stopped);
            self.write(proposal, vec![]).await?;
        }

        if issue == Some(StepIssue::AuditedDone) {
            Err(Refusal::AuditedDone { step }.into())
        } else {
            Err(Refusal::UnknownStep { step }.into())
        }
    }

    /// Check every request that can already be filled, including templates
    /// whose dependencies completed during a previous attempt.
    async fn preflight(
        &self,
        proposal: &mut Proposal,
        pending: &[Pending<'_>],
        actor: &str,
    ) -> Result<bool, GateError> {
        let outputs = proposal.outputs();
        for step in pending {
            self.recheck(proposal, step).await?;
            if step
                .dependencies
                .iter()
                .any(|name| !outputs.contains_key(name))
            {
                continue;
            }
            let request = &proposal.steps[step.index].request;
            let ready = if step.dependencies.is_empty() {
                Ok(std::borrow::Cow::Borrowed(request))
            } else {
                fill(request, &outputs).map(std::borrow::Cow::Owned)
            };
            let (rejected, message) = match ready {
                Err(message) => (request.clone(), message),
                Ok(value) => match step.action.as_action().validate(&value) {
                    Ok(()) => continue,
                    Err(message) => (value.into_owned(), message),
                },
            };
            self.record(
                proposal,
                step.index,
                actor,
                &rejected,
                StepResult::not_sent(message),
            )
            .await?;
            return Ok(false);
        }
        Ok(true)
    }

    async fn recheck(
        &self,
        proposal: &mut Proposal,
        pending: &Pending<'_>,
    ) -> Result<(), GateError> {
        if !pending.dependencies.is_empty() {
            return Ok(());
        }
        let index = pending.index;
        let action = pending.action.as_action();
        let step = &proposal.steps[index];
        let name = step.name.clone();
        let (error, reason, issue) = match action.precondition(&step.request).await {
            Ok(current) if current == step.current => {
                // WHY: the reason of an earlier refusal no longer holds.
                proposal.steps[index].error = None;
                proposal.steps[index].issue = None;
                return Ok(());
            }
            Ok(_) => (
                if proposal
                    .steps
                    .iter()
                    .any(|step| step.state == StepState::Done)
                {
                    Refusal::Partial { step: name }
                } else {
                    Refusal::PreconditionChanged { step: name }
                }
                .into(),
                PRECONDITION_CHANGED.to_string(),
                Some(StepIssue::PreconditionChanged),
            ),
            Err(message) => (
                GateError::Action {
                    step: name,
                    message: message.clone(),
                },
                format!("precondition failed: {message}"),
                None,
            ),
        };

        proposal.steps[index].error = Some(reason);
        proposal.steps[index].issue = issue;
        proposal.release(ProposalStatus::Stopped);
        self.write(proposal, vec![]).await?;
        // WHY: the outstanding write takes precedence over a stale or
        // unreadable precondition, just as it does when reopening the proposal.
        if let Some(unknown) = proposal
            .steps
            .iter()
            .find(|step| step.state == StepState::Unknown)
        {
            return Err(Refusal::UnknownStep {
                step: unknown.name.clone(),
            }
            .into());
        }
        Err(error)
    }

    /// Sends a pending step. Returns whether it is done.
    async fn send(
        &self,
        proposal: &mut Proposal,
        pending: &Pending<'_>,
        request: &Apply<'_>,
    ) -> Result<bool, GateError> {
        let index = pending.index;
        let action = pending.action;
        let filled = match fill(&proposal.steps[index].request, &proposal.outputs()) {
            Ok(filled) => filled,
            Err(message) => {
                let unfilled = proposal.steps[index].request.clone();
                self.record(
                    proposal,
                    index,
                    request.actor,
                    &unfilled,
                    StepResult::not_sent(message),
                )
                .await?;
                return Ok(false);
            }
        };

        let context = ExecutionContext::new(&proposal.hash, &proposal.steps[index].name);
        let send = match action.prepare(&context, &filled) {
            Ok(send) => send,
            Err(message) => {
                self.record(
                    proposal,
                    index,
                    request.actor,
                    &filled,
                    StepResult::not_sent(message),
                )
                .await?;
                return Ok(false);
            }
        };

        // WHY: a previous worker might have reported success during preflight.
        // Read the audit before the final compare-and-set so a takeover during
        // this read fences the retry before its future is polled.
        if proposal.steps[index].state == StepState::Unknown
            && self.audited_done(proposal, &context.step_name).await?
        {
            let step = &mut proposal.steps[index];
            step.issue = Some(StepIssue::AuditedDone);
            step.error = Some(AUDITED_DONE.into());
            proposal.release(ProposalStatus::Stopped);
            self.write(proposal, vec![]).await?;
            return Err(Refusal::AuditedDone {
                step: context.step_name.clone(),
            }
            .into());
        }

        let step = &mut proposal.steps[index];
        step.state = StepState::Sending;
        step.error = None;
        step.issue = None;
        proposal.lease_until = self.later(self.lease);
        self.write(proposal, vec![]).await?;

        // WHY: the store may have committed promptly but delivered its
        // response after takeover. Leave Sending for the next reconciliation.
        if self.now() > proposal.lease_until {
            return Err(Refusal::LeaseElapsed.into());
        }

        let result = match send.await {
            Outcome::Done(output) => StepResult::done(output),
            Outcome::Failed(message) => StepResult::not_done(StepState::Failed, message),
            Outcome::NotSent(message) => StepResult::not_sent(message),
            Outcome::Unknown(message) => {
                match action.as_action().lookup_unknown(&context, &filled).await {
                    Ok(Some(output)) => StepResult::done(output),
                    Ok(None) => StepResult::not_done(StepState::Unknown, message),
                    Err(error) => StepResult::not_done(
                        StepState::Unknown,
                        format!("{message}; lookup failed: {error}"),
                    ),
                }
            }
        };
        let done = result.state == StepState::Done;

        self.record(proposal, index, request.actor, &filled, result)
            .await?;
        Ok(done)
    }

    /// Records the outcome of the step `index` with its audit entry,
    /// stopping the bundle unless it is done.
    async fn record(
        &self,
        proposal: &mut Proposal,
        index: usize,
        actor: &str,
        filled: &Value,
        result: StepResult,
    ) -> Result<(), GateError> {
        let entry = AuditEntry::new(
            proposal,
            &proposal.steps[index].name,
            actor,
            filled,
            result.state,
            &result.output,
            self.now(),
        );
        let done = result.state == StepState::Done;
        let claim = proposal.claim;
        let step = &mut proposal.steps[index];
        // WHY: rejecting a retry before sending says nothing about the
        // original operation. Audit the refusal but keep it unresolved.
        if step.state != StepState::Unknown || done {
            step.state = result.state;
        }
        step.output = result.output;
        step.error = result.error;
        step.issue = result.issue;

        if !done {
            proposal.release(ProposalStatus::Stopped);
        }

        let audit_index = proposal.audits;
        proposal.audits += 1;
        // WHY: the claim keeps the aliases of the entries of an apply that
        // lost its claim apart from those of the apply that took it over.
        let alias = format!("gate:audit:{}:{claim}:{audit_index}", proposal.id);
        let audit: Vec<QueryType> = vec![
            QueryBuilder::insert()
                .nodes()
                .aliases(alias.as_str())
                .values_uniform(entry.values(audit_index))
                .query()
                .into(),
            QueryBuilder::insert()
                .edges()
                .from(proposal_alias(proposal.id))
                .to(alias.as_str())
                .query()
                .into(),
        ];

        match self.write(proposal, audit.clone()).await {
            // WHY: the step was sent even though this apply lost its claim
            // (e.g. its lease expired during the send), so it is audited.
            Err(GateError::Refused(Refusal::Changed)) => {
                self.store.exec_mut(&audit).await?;
                Err(Refusal::Changed.into())
            }
            // WHY: the step was sent but could not be recorded; its audit
            // entry is tried on its own once so the outcome is not lost, and
            // the first store error is reported either way.
            Err(GateError::Store(error)) => {
                let _audited = self.store.exec_mut(&audit).await;
                Err(GateError::Store(error))
            }
            written => written,
        }
    }
}
