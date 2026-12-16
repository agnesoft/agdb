//! A whole investigation workflow against an in-memory ticket tracker:
//! start an investigation (a task in progress), let an agent investigate,
//! turn its findings into a plan of linked tickets and close the task, or
//! reject the investigation. Each bundle moves its session and each apply
//! is handled with `Next`.
//!
//! cargo run -p agdb_gate --example investigation

use agdb_gate::Apply;
use agdb_gate::Approver;
use agdb_gate::BoxFuture;
use agdb_gate::BundleDraft;
use agdb_gate::EmbeddedStore;
use agdb_gate::ExecutionContext;
use agdb_gate::Gate;
use agdb_gate::GateError;
use agdb_gate::Next;
use agdb_gate::Outcome;
use agdb_gate::Proposal;
use agdb_gate::RunState;
use agdb_gate::RunStatus;
use agdb_gate::Runner;
use agdb_gate::Transition;
use agdb_gate::TypedAction;
use agdb_gate::Workflow;
use agdb_gate::literal;
use agdb_gate::placeholder;
use agdb_gate::validate_output;
use agplatform::test_platform::test_platform;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use std::error::Error;
use std::sync::Arc;
use std::sync::Mutex;

type Result<T, E = Box<dyn Error>> = std::result::Result<T, E>;

const MAX_OUTPUT: usize = 64 * 1024;

// ---------------------------------------------------------------------------
// The tracker
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Task,
    Story,
    Bug,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Open,
    InProgress,
    Closed,
    Rejected,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LinkKind {
    SplitTo,
    Blocks,
}

struct Ticket {
    key: String,
    kind: Kind,
    summary: String,
    label: String,
    status: Status,
    links: Vec<String>,
    comments: Vec<String>,
}

/// The remote system the actions write to, kept in memory here.
#[derive(Default)]
struct Tracker {
    tickets: Mutex<Vec<Ticket>>,
    /// The action whose next write fails, to show a retry.
    fail_next: Mutex<Option<&'static str>>,
}

impl Tracker {
    /// Runs the `write` of the `action` on the tickets, unless that action
    /// is set to fail next.
    fn write<T>(
        &self,
        action: &str,
        write: impl FnOnce(&mut Vec<Ticket>) -> Result<T, String>,
    ) -> Outcome<T> {
        let mut fail_next = self.fail_next.lock().unwrap();
        if fail_next.take_if(|name| *name == action).is_some() {
            return Outcome::Failed("503 from the tracker".to_string());
        }
        match write(&mut self.tickets.lock().unwrap()) {
            Ok(output) => Outcome::Done(output),
            Err(reason) => Outcome::Failed(reason),
        }
    }

    fn with_label(&self, label: &str) -> Option<Created> {
        let tickets = self.tickets.lock().unwrap();
        tickets
            .iter()
            .find(|t| t.label == label)
            .map(|t| Created::of(&t.key))
    }

    fn status(&self, key: &str) -> Option<Status> {
        let tickets = self.tickets.lock().unwrap();
        tickets.iter().find(|t| t.key == key).map(|t| t.status)
    }
}

fn ticket<'a>(tickets: &'a mut [Ticket], key: &str) -> Result<&'a mut Ticket, String> {
    tickets
        .iter_mut()
        .find(|t| t.key == key)
        .ok_or(format!("no ticket {key}"))
}

// ---------------------------------------------------------------------------
// Actions: one typed action per kind of write
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct NewTicket {
    kind: Kind,
    summary: String,
    /// Unique to the step, so the precondition rules out duplicates and a
    /// create whose response was lost is found again.
    label: String,
}

#[derive(Serialize, Deserialize)]
struct Created {
    key: String,
    url: String,
}

impl Created {
    fn of(key: &str) -> Self {
        Self {
            key: key.to_string(),
            url: format!("https://tracker.example/{key}"),
        }
    }
}

struct CreateTicket(Arc<Tracker>);

impl TypedAction for CreateTicket {
    const NAME: &'static str = "create";
    type Input = NewTicket;
    type Request = NewTicket;
    type Current = bool;
    type Output = Created;

    fn render(&self, input: NewTicket) -> BoxFuture<'_, Result<NewTicket, String>> {
        // WHY: a real action checks the scope here (project, fields) and
        // again in execute.
        Box::pin(async move { Ok(input) })
    }

    fn precondition<'a>(&'a self, request: &'a NewTicket) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async move { Ok(self.0.with_label(&request.label).is_some()) })
    }

    fn execute<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        request: &'a NewTicket,
    ) -> BoxFuture<'a, Outcome<Created>> {
        Box::pin(async move {
            self.0.write(Self::NAME, |tickets| {
                let created = Created::of(&format!("INV-{}", tickets.len() + 1));
                tickets.push(Ticket {
                    key: created.key.clone(),
                    kind: request.kind,
                    summary: request.summary.clone(),
                    label: request.label.clone(),
                    status: Status::Open,
                    links: Vec::new(),
                    comments: Vec::new(),
                });
                Ok(created)
            })
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        request: &'a NewTicket,
    ) -> BoxFuture<'a, Result<Option<Created>, String>> {
        Box::pin(async move { Ok(self.0.with_label(&request.label)) })
    }
}

#[derive(Serialize, Deserialize)]
struct StatusChange {
    key: String,
    status: Status,
}

struct MoveTicket(Arc<Tracker>);

impl TypedAction for MoveTicket {
    const NAME: &'static str = "move";
    type Input = StatusChange;
    type Request = StatusChange;
    type Current = Option<Status>;
    type Output = ();

    fn render(&self, input: StatusChange) -> BoxFuture<'_, Result<StatusChange, String>> {
        Box::pin(async move { Ok(input) })
    }

    fn precondition<'a>(
        &'a self,
        request: &'a StatusChange,
    ) -> BoxFuture<'a, Result<Option<Status>, String>> {
        // WHY: someone moving the ticket after it was shown refuses the
        // bundle.
        Box::pin(async move { Ok(self.0.status(&request.key)) })
    }

    fn execute<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        request: &'a StatusChange,
    ) -> BoxFuture<'a, Outcome<()>> {
        Box::pin(async move {
            self.0.write(Self::NAME, |tickets| {
                ticket(tickets, &request.key)?.status = request.status;
                Ok(())
            })
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        request: &'a StatusChange,
    ) -> BoxFuture<'a, Result<Option<()>, String>> {
        Box::pin(
            async move { Ok((self.0.status(&request.key) == Some(request.status)).then_some(())) },
        )
    }
}

#[derive(Serialize, Deserialize)]
struct Link {
    from: String,
    kind: LinkKind,
    to: String,
}

struct LinkTickets(Arc<Tracker>);

impl TypedAction for LinkTickets {
    const NAME: &'static str = "link";
    type Input = Link;
    type Request = Link;
    type Current = ();
    type Output = ();

    fn render(&self, input: Link) -> BoxFuture<'_, Result<Link, String>> {
        Box::pin(async move { Ok(input) })
    }

    fn precondition<'a>(&'a self, _request: &'a Link) -> BoxFuture<'a, Result<(), String>> {
        // WHY: not called: every link names a ticket created by the bundle.
        Box::pin(async { Ok(()) })
    }

    fn execute<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        request: &'a Link,
    ) -> BoxFuture<'a, Outcome<()>> {
        Box::pin(async move {
            self.0.write(Self::NAME, |tickets| {
                let link = format!("{:?} {}", request.kind, request.to);
                ticket(tickets, &request.from)?.links.push(link);
                Ok(())
            })
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        _request: &'a Link,
    ) -> BoxFuture<'a, Result<Option<()>, String>> {
        Box::pin(async { Ok(None) })
    }
}

#[derive(Serialize, Deserialize)]
struct Comment {
    key: String,
    text: String,
}

struct CommentTicket(Arc<Tracker>);

impl TypedAction for CommentTicket {
    const NAME: &'static str = "comment";
    type Input = Comment;
    type Request = Comment;
    type Current = ();
    type Output = ();

    fn render(&self, input: Comment) -> BoxFuture<'_, Result<Comment, String>> {
        Box::pin(async move { Ok(input) })
    }

    fn precondition<'a>(&'a self, _request: &'a Comment) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn execute<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        request: &'a Comment,
    ) -> BoxFuture<'a, Outcome<()>> {
        Box::pin(async move {
            self.0.write(Self::NAME, |tickets| {
                ticket(tickets, &request.key)?
                    .comments
                    .push(request.text.clone());
                Ok(())
            })
        })
    }

    fn lookup_unknown<'a>(
        &'a self,
        _context: &'a ExecutionContext,
        _request: &'a Comment,
    ) -> BoxFuture<'a, Result<Option<()>, String>> {
        Box::pin(async { Ok(None) })
    }
}

/// Lets only the owner of the session approve.
struct Owner(String);

impl Approver for Owner {
    fn approve<'a>(
        &'a self,
        actor: &'a str,
        _proposal: &'a Proposal,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if actor == self.0 {
                Ok(())
            } else {
                Err(format!("{actor} is not the owner"))
            }
        })
    }
}

// ---------------------------------------------------------------------------
// The agent
// ---------------------------------------------------------------------------

/// What the agent returns, checked before it is stored.
#[derive(Serialize, Deserialize)]
struct Findings {
    summary: String,
    plan: Vec<Planned>,
}

/// A ticket of the plan. `blocked_by` holds indexes of earlier tickets.
#[derive(Serialize, Deserialize)]
struct Planned {
    kind: Kind,
    summary: String,
    #[serde(default)]
    blocked_by: Vec<usize>,
}

impl Planned {
    fn new(kind: Kind, summary: &str, blocked_by: &[usize]) -> Self {
        Self {
            kind,
            summary: summary.to_string(),
            blocked_by: blocked_by.to_vec(),
        }
    }
}

/// An agent that is still running on the first poll and then returns its
/// findings as JSON, standing in for a remote agent service.
#[derive(Default)]
struct Agent {
    polls: Mutex<u32>,
}

impl Runner for Agent {
    fn start<'a>(
        &'a self,
        _prompt: &'a str,
        _inputs: &'a Value,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async { Ok("run-1".to_string()) })
    }

    fn poll<'a>(&'a self, _run: &'a str) -> BoxFuture<'a, RunStatus> {
        Box::pin(async move {
            let mut polls = self.polls.lock().unwrap();
            *polls += 1;
            if *polls == 1 {
                return RunStatus::Running;
            }
            let findings = Findings {
                summary: "The cache key includes the build time, so every build misses."
                    .to_string(),
                plan: vec![
                    Planned::new(Kind::Story, "Drop the build time from the cache key", &[]),
                    Planned::new(Kind::Story, "Warn when the cache hit rate drops", &[0]),
                    Planned::new(Kind::Bug, "Clean builds ignore the cache flag", &[]),
                ],
            };
            match serde_json::to_value(findings) {
                Ok(output) => RunStatus::Done(output),
                Err(error) => RunStatus::Failed(error.to_string()),
            }
        })
    }
}

// ---------------------------------------------------------------------------
// Bundles: what each user step writes, built from the domain types
// ---------------------------------------------------------------------------

const OP_START: &str = "investigation-start";
const OP_FINISH: &str = "investigation-finish";
const OP_REJECT: &str = "investigation-reject";
const TARGET: &str = "tracker";

/// Creates the investigation task and moves it to in progress.
fn start_bundle(session: u64, topic: &str) -> BundleDraft {
    BundleDraft::new(OP_START, TARGET)
        .typed_step::<CreateTicket>(
            "task",
            &NewTicket {
                kind: Kind::Task,
                summary: format!("Investigate: {topic}"),
                label: format!("inv-{session}-task"),
            },
        )
        .typed_step::<MoveTicket>(
            "start",
            &StatusChange {
                key: placeholder("task", "key"),
                status: Status::InProgress,
            },
        )
        .with_transition("start")
}

/// Creates the plan's tickets, links each from the task and to the tickets
/// blocking it, comments the findings with the new keys and closes the task.
fn plan_bundle(session: u64, task: &str, findings: &Findings) -> BundleDraft {
    let mut bundle = BundleDraft::new(OP_FINISH, TARGET);
    let key = |i: usize| placeholder(&format!("ticket-{i}"), "key");

    for (i, planned) in findings.plan.iter().enumerate() {
        bundle = bundle
            .typed_step::<CreateTicket>(
                &format!("ticket-{i}"),
                &NewTicket {
                    kind: planned.kind,
                    // WHY: the summary is drafted by the agent, so it must
                    // not be read as a placeholder.
                    summary: literal(&planned.summary),
                    label: format!("inv-{session}-ticket-{i}"),
                },
            )
            .typed_step::<LinkTickets>(
                &format!("split-{i}"),
                &Link {
                    from: task.to_string(),
                    kind: LinkKind::SplitTo,
                    to: key(i),
                },
            );
        for &blocker in &planned.blocked_by {
            bundle = bundle.typed_step::<LinkTickets>(
                &format!("block-{blocker}-{i}"),
                &Link {
                    from: key(blocker),
                    kind: LinkKind::Blocks,
                    to: key(i),
                },
            );
        }
    }

    let keys: Vec<String> = (0..findings.plan.len()).map(key).collect();
    bundle
        .typed_step::<CommentTicket>(
            "findings",
            &Comment {
                key: task.to_string(),
                text: format!("{} Plan: {}.", literal(&findings.summary), keys.join(", ")),
            },
        )
        .typed_step::<MoveTicket>(
            "close",
            &StatusChange {
                key: task.to_string(),
                status: Status::Closed,
            },
        )
        .with_transition("finish")
}

/// Comments the reason and rejects the task.
fn reject_bundle(task: &str, reason: &str) -> BundleDraft {
    BundleDraft::new(OP_REJECT, TARGET)
        .typed_step::<CommentTicket>(
            "reason",
            &Comment {
                key: task.to_string(),
                text: format!("Rejected: {}", literal(reason)),
            },
        )
        .typed_step::<MoveTicket>(
            "reject",
            &StatusChange {
                key: task.to_string(),
                status: Status::Rejected,
            },
        )
        .with_transition("reject")
}

// ---------------------------------------------------------------------------
// The flow: one function per user step
// ---------------------------------------------------------------------------

type InvestigationGate = Gate<agplatform::TestClock>;

/// Proposes the `bundle`, shows it and applies it as `actor` until it is
/// done. Each apply stands for one approval, so it has its own idempotency
/// key; a real consumer asks the person again before a retry.
async fn approve(
    gate: &InvestigationGate,
    session: u64,
    bundle: BundleDraft,
    actor: &str,
) -> Result<Proposal> {
    let proposal = gate.propose(session, &bundle).await?;
    println!(
        "  proposed {} with {} steps:",
        proposal.op,
        proposal.steps.len()
    );
    for step in &gate.show(&proposal.hash).await?.steps {
        println!("    {:<12} {:<8} {}", step.name, step.action, step.request);
    }

    for attempt in 1..=3 {
        let key = format!("{}-{attempt}", proposal.hash);
        let result = gate
            .apply(&Apply {
                hash: &proposal.hash,
                op: &proposal.op,
                target: &proposal.target,
                actor,
                idempotency_key: &key,
                approver: &Owner(actor.to_string()),
                confirm_not_sent_version: None,
            })
            .await;

        match Next::of(&result) {
            Next::Done => {
                println!("  approved by {actor}: done");
                return Ok(gate.show(&proposal.hash).await?);
            }
            Next::Retry => println!("  approval {attempt}: {}, approving again", reason(&result)),
            Next::Check => return Err(format!("check the tracker: {}", reason(&result)).into()),
            next => return Err(format!("{next:?}: {}", reason(&result)).into()),
        }
    }

    Err("gave up after three approvals".into())
}

/// Why an apply did not finish: its error or the error of its stopped step.
fn reason(result: &Result<Proposal, GateError>) -> String {
    match result {
        Ok(proposal) => proposal
            .steps
            .iter()
            .find_map(|step| step.error.clone())
            .unwrap_or_default(),
        Err(error) => error.to_string(),
    }
}

/// Starts an investigation of the `topic`: a session and its task in
/// progress. Returns the session and the task's key.
async fn start(gate: &InvestigationGate, owner: &str, topic: &str) -> Result<(u64, String)> {
    println!("{owner} starts an investigation of {topic}");
    let session = gate
        .create_session("investigation", owner, json!({"topic": topic}))
        .await?;
    let applied = approve(gate, session.id, start_bundle(session.id, topic), owner).await?;
    let task = applied.steps[0].output_as::<Created>()?;
    Ok((session.id, task.key))
}

/// Refuses a plan whose tickets are blocked by themselves, by later tickets
/// or twice by the same ticket, so the agent cannot make the bundle invalid.
fn check_findings(findings: &Findings) -> Result<(), String> {
    for (i, planned) in findings.plan.iter().enumerate() {
        let mut blockers = planned.blocked_by.clone();
        blockers.sort_unstable();
        blockers.dedup();
        if blockers.len() != planned.blocked_by.len() || blockers.iter().any(|&b| b >= i) {
            return Err(format!(
                "ticket {i} must be blocked by distinct earlier tickets"
            ));
        }
    }
    Ok(())
}

/// Runs the agent on the session, polls it until it is done and stores its
/// findings on the session.
async fn investigate(gate: &InvestigationGate, agent: &Agent, session: u64) -> Result<Findings> {
    let topic = gate.session(session).await?.data["topic"].clone();
    let run = gate
        .start_run(session, agent, "investigate", &json!({"topic": topic}))
        .await?;
    let check = |output: &Value| check_findings(&validate_output::<Findings>(output, MAX_OUTPUT)?);

    let run = loop {
        let run = gate.poll_run(run.id, agent, &check).await?;
        if run.state != RunState::Running {
            break run;
        }
        println!("  the agent is still investigating");
    };
    if run.state == RunState::Failed {
        return Err(format!("the run failed: {}", run.error).into());
    }

    let current = gate.session(session).await?;
    let mut data = current.data.clone();
    data["findings"] = run.output.clone();
    gate.update_session(session, current.version, data).await?;
    println!("  findings stored on the session");
    Ok(validate_output(&run.output, MAX_OUTPUT)?)
}

/// Turns the findings into tickets and closes the task.
async fn finish(
    gate: &InvestigationGate,
    session: u64,
    task: &str,
    findings: &Findings,
) -> Result<()> {
    let owner = gate.session(session).await?.owner;
    println!(
        "{owner} turns the findings into a plan of {} tickets",
        findings.plan.len()
    );
    approve(gate, session, plan_bundle(session, task, findings), &owner).await?;
    Ok(())
}

/// Rejects the investigation with the `reason`.
async fn reject(gate: &InvestigationGate, session: u64, task: &str, reason: &str) -> Result<()> {
    let owner = gate.session(session).await?.owner;
    println!("{owner} rejects the investigation: {reason}");
    approve(gate, session, reject_bundle(task, reason), &owner).await?;
    Ok(())
}

fn workflow() -> Workflow {
    Workflow::new("investigation", "draft")
        .transition(Transition::new("draft", "start", "investigating"))
        .transition(
            Transition::new("investigating", "finish", "done").with_guard(|_session, data| {
                data.get("findings")
                    .map(|_| ())
                    .ok_or("an investigation is finished from its findings".to_string())
            }),
        )
        .transition(Transition::new("investigating", "reject", "rejected"))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let tracker = Arc::new(Tracker::default());
    let platform = Arc::new(test_platform());
    let store = Arc::new(EmbeddedStore::new(platform.clone(), "/gate.agdb"));
    let gate = Gate::new(store, platform.clock.clone())
        .with_typed_action(CreateTicket(tracker.clone()))
        .with_typed_action(MoveTicket(tracker.clone()))
        .with_typed_action(LinkTickets(tracker.clone()))
        .with_typed_action(CommentTicket(tracker.clone()))
        .with_workflow(workflow());
    gate.migrate().await?;
    let agent = Agent::default();

    let (builds, builds_task) = start(&gate, "alice", "slow builds").await?;
    let findings = investigate(&gate, &agent, builds).await?;
    // WHY: one link fails on the way; the next approval continues from it
    // without creating the tickets again.
    *tracker.fail_next.lock().unwrap() = Some(LinkTickets::NAME);
    finish(&gate, builds, &builds_task, &findings).await?;

    let (login, login_task) = start(&gate, "bob", "flaky login").await?;
    reject(&gate, login, &login_task, "cannot be reproduced").await?;

    println!("tracker:");
    for t in tracker.tickets.lock().unwrap().iter() {
        println!("  {} {:?} {:?}: {}", t.key, t.kind, t.status, t.summary);
        for link in &t.links {
            println!("    link: {link}");
        }
        for comment in &t.comments {
            println!("    comment: {comment}");
        }
    }
    for session in gate.sessions("investigation", None).await? {
        println!(
            "session {} of {}: {}",
            session.id, session.owner, session.state
        );
    }

    Ok(())
}
