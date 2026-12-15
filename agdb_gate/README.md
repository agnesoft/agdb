<p align="center">
    <a href="https://github.com/agnesoft/agdb/tree/main/agdb_gate"><img width="300" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo"></a>
</p>
<h1 align="center">
    agdb_gate
</h1>
<h3 align="center">
    Human-approved agent workflows on agdb.
</h3>

<p align="center">
    <a href="https://github.com/agnesoft/agdb/blob/main/LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="license"></a>
    <a href="https://crates.io/crates/agdb_gate"><img src="https://img.shields.io/crates/v/agdb_gate" alt="Crates.io"></a>
    <a href="https://docs.rs/agdb_gate/latest/agdb_gate/"><img src="https://docs.rs/agdb_gate/badge.svg" alt="docs.rs"></a>
    <a href="https://github.com/agnesoft/agdb/actions/workflows/agdb.yaml"><img src="https://github.com/agnesoft/agdb/actions/workflows/agdb.yaml/badge.svg" alt="ci"></a>
</p>

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Agnesoft Graph Database Gate

The agdb gate (aka _agdb_gate_) is the engine behind tools that let AI agents investigate and draft while people approve every write to the outside world. An agent proposes a fixed bundle of writes (create a ticket, then move it, then comment on it), a person reviews the requests or templates, and execution requires approval. Everything the gate knows is kept in an [agdb](https://agdb.agnesoft.com) database: embedded in a file for a local tool, or on an agdb server for a service.

The gate knows nothing about the systems written to. You supply the actions (e.g. a ticket tracker or a code host client), their scope checks and who may approve.

- [Key Features](#key-features)
- [How a write goes](#how-a-write-goes)
- [Usage](#usage)
- [Stores](#stores)
- [Agent runs](#agent-runs)
- [What it does not do](#what-it-does-not-do)
- [Reference](#reference)

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Key Features

- **Workflows** defined in code: states, transitions and a guard per transition. Each session of a workflow (e.g. one investigation) is a node in the graph, and every change of it is a compare-and-set against its version, so a concurrent change is refused.
- **Approved writes**: propose, show, apply. A proposal stores the exact requests your actions render, hashed. Applying checks the hash, the operation and the target, asks your approver, claims the proposal, re-checks remote state and skips completed steps.
- **Bundles with placeholders**: a later step can use the output of an earlier one, e.g. `{"key": "{steps.create.key}"}`. The hash covers the templates, never values supplied at apply time. A step with a placeholder anywhere in its request has no precondition, so pass text from elsewhere (e.g. drafted by an agent) through `literal` so it is never read as one.
- **Bundles that move the session**: `BundleDraft::with_transition` takes a workflow event in the same write that marks the bundle done, so the bundle is done exactly when its session moved.
- **No automatic retries**: a step whose result was not seen (a timeout or a crash) is looked up with your action, never sent again on a guess. If it cannot be found, the bundle stops until a person confirms it was not sent.
- **Resume**: a failed step stops the bundle; applying it again (with a new approval) continues from that step, and steps already done are never repeated.
- **What next**: `Next::of` sorts every apply result into `Done`, `Retry`, `Check`, `Wait`, `Unfinished`, `Partial`, `ProposeAgain`, `Refused` or `Broken`, so a consumer handles a few cases instead of every refusal.
- **Agent runs**: start and poll runs on any runner that takes a prompt and returns JSON, and validate the JSON before it is stored.
- **Audit**: one record per step outcome with the hashes of the request and the output instead of their bodies (only the output's `url` is kept), so it can be kept if you purge the content.
- **Namespaced records**: every alias and index starts with `gate`, so the gate can share a database with other data. Property keys (`status`, `version`, ...) are plain, so select your own nodes by your own aliases or indexes.

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;How a write goes

```text
propose(session, bundle)   render each step, snapshot its precondition, store, hash
show(hash)                 the stored steps, exactly as they will be sent
apply(hash, op, target, actor, idempotency key, approver)
  1. op and target match, the stored steps still hash to `hash`
  2. the approver accepts the actor, also for a repeated request
  3. not discarded, not applied with another key, not expired while no step took effect
  4. claim: a new claim id and a compare-and-set of the proposal's version, with a lease
  5. check preconditions and validate every request that can already be filled
  6. for each pending step: re-check its precondition, fill and validate, mark sending, execute and audit
```

| Situation                                        | Result                                                                                                 |
| ------------------------------------------------ | ------------------------------------------------------------------------------------------------------ |
| Applied again with the same idempotency key      | The done or stopped proposal if the approver accepts the actor, nothing sent                           |
| Done, applied again with another key             | Refused: already applied                                                                               |
| Stopped, applied again with another key          | Resumes from the stopped step after the approver accepts it                                            |
| Two applies at the same time                     | One sends, the other is refused                                                                        |
| Applied by another actor while claimed           | Refused: claimed                                                                                       |
| The process died while sending                   | After the lease, the actor who claimed it applies again (or anyone discards it); the step is looked up |
| The remote state changed since the proposal      | Refused at preflight or before the affected step. Earlier completed writes stand                       |
| A step's result was not seen and cannot be found | Stopped; applied again only with `confirm_not_sent`                                                    |
| Proposed twice with the same content             | Two proposals with different hashes                                                                    |

Proposals expire after 30 minutes and claims after 5 (`Gate::with_ttl`, `Gate::with_lease`).

### Execution guarantees

The apply key identifies a caller's attempt. It cannot guarantee exactly-once effects in an external service. A lease can expire while a request is still in flight. An empty lookup may mean the result is still pending or invisible. Set a request timeout below the lease and only use `confirm_not_sent` when you know the original request cannot take effect. Use `confirm_not_sent: None` normally. After a person checks the unknown operation, submit a new apply key and `confirm_not_sent: Some(reviewed.version)` from the exact proposal they inspected. A delayed confirmation for a superseded version returns `Refusal::StaleConfirmation`. Show the proposal again for fresh review. Never refresh the version automatically.

Confirmation applies to one attempt. If preflight stops the retry, the original step remains unknown and must be reconciled again. The gate checks the audit at confirmation and again before renewing the lease and recording the sending state with a version check. If the store responds after the renewed lease expires, the gate returns `Refusal::LeaseElapsed` without executing. Resume with `None` to reconcile the persisted sending state. A late success can still arrive after the final audit check. An established `AuditedDone` conflict survives empty or failed lookups until a successful lookup resolves it. External deduplication depends on the service and how long it retains keys.

Both `execute` and `lookup_unknown` receive an `&ExecutionContext` before the request. Forward `context.idempotency_key` as the service's idempotency header where supported. Use the same key for reconciliation. The gate derives it as the lowercase SHA-256 hex digest of the canonical JSON array `[proposal_hash, step_name]`. Changing the apply key or restarting the gate preserves it. A new proposal in the same database or a different step gets a different key. Independent databases with identical histories can generate the same key. If they share an external account, prefix the key with a stable database identifier in both execution and lookup.

On recovery, preflight also fills and validates templates whose dependencies are complete. The gate checks concrete requests together before writing and again before each write in a multi-step bundle. Preflight uses a separate check. For each typed send, the final validation and execution share one decoded request. Keep preconditions independent of earlier writes. State can still change between a read and a write. Use a conditional write with the approved version or ETag where possible.

Discarding a proposal prevents further execution by the gate. It cannot cancel an external request already in flight. If a discarded proposal has completed, sending or unknown steps, `Next::Partial` calls for manual reconciliation. Only a discard without possible effects yields `Next::ProposeAgain`.

If a precondition changes after earlier steps completed, `Next::Partial` signals that a person should review the completed writes. Inspect the proposal with `Gate::show` before proposing only the remaining work. Recreating the full bundle assigns new keys and risks duplicating completed writes.

For a template, the approver authorizes the substitution itself. Restrict placeholders to permitted fields in `render`. Implement `Action::validate` or `TypedAction::validate` to check the filled request, for example to reject a ticket outside the approved project. Both hooks allow all requests by default. A rejection stops the bundle with `StepIssue::NotSent` before `execute` runs.

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Usage

```bash
cargo add agdb_gate
cargo add agplatform --features fs
```

Implement a `TypedAction` per kind of write, with your own serde types for its input, request, the remote state it depends on and its output. `render` turns the input into the exact request, `precondition` reads the remote state, `execute` sends the filled request once and `lookup_unknown` finds the result of a request whose response was lost:

```rs
use agdb_gate::{BoxFuture, ExecutionContext, Outcome, TypedAction};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct NewTicket { summary: String, label: String }

#[derive(Serialize, Deserialize)]
struct Created { key: String }

struct CreateTicket;

impl TypedAction for CreateTicket {
    const NAME: &'static str = "create-ticket";
    type Input = NewTicket;
    type Request = NewTicket;
    type Current = bool; // a ticket with the label exists
    type Output = Created;

    fn render(&self, input: NewTicket) -> BoxFuture<'_, Result<NewTicket, String>> {
        Box::pin(async move { Ok(input) }) // check the scope here
    }
    fn precondition<'a>(&'a self, request: &'a NewTicket) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async move { Ok(false) }) // e.g. search by request.label
    }
    fn execute<'a>(&'a self, context: &'a ExecutionContext, request: &'a NewTicket) -> BoxFuture<'a, Outcome<Created>> {
        Box::pin(async move { Outcome::Done(Created { key: "T-1".into() }) }) // send context.idempotency_key as Idempotency-Key
    }
    fn lookup_unknown<'a>(&'a self, context: &'a ExecutionContext, request: &'a NewTicket) -> BoxFuture<'a, Result<Option<Created>, String>> {
        Box::pin(async move { Ok(None) }) // look up context.idempotency_key
    }
}
```

The gate still stores, hashes and shows the requests as JSON. Implement the untyped `Action` instead to work with `serde_json::Value` directly.

Then register the actions and workflows, and propose and apply bundles:

```rs
use agdb_gate::*;
use serde_json::json;
use std::sync::Arc;

// CreateTicket and MoveTicket implement TypedAction, OwnerOnly implements Approver
let platform = Arc::new(agplatform::platform());
let store = Arc::new(EmbeddedStore::new(platform, "gate.agdb"));
let gate = Gate::new(store, agplatform::ClockImpl)
    .with_typed_action(CreateTicket)
    .with_typed_action(MoveTicket)
    .with_workflow(
        Workflow::new("investigation", "draft")
            .transition(Transition::new("draft", "start", "investigating")),
    );
gate.migrate().await?;

let session = gate.create_session("investigation", "alice", json!({})).await?;
let bundle = BundleDraft::new("investigation-start", "tracker")
    .typed_step::<CreateTicket>("create", &NewTicket { summary: "Investigate: slow builds".into(), label: "inv-1".into() })
    .typed_step::<MoveTicket>("start", &StatusChange { key: placeholder("create", "key"), status: "in progress".into() })
    .with_transition("start"); // the session moves in the write that marks it done

let proposal = gate.propose(session.id, &bundle).await?; // nothing is sent
// show gate.show(&proposal.hash) to the person, then on their approval:
let result = gate
    .apply(&Apply {
        hash: &proposal.hash,
        op: "investigation-start",
        target: "tracker",
        actor: "alice",
        idempotency_key: "request-1",
        approver: &OwnerOnly,
        confirm_not_sent: None,
    })
    .await;

match Next::of(&result) {
    Next::Done => {}                 // gate.show(&proposal.hash).await?.steps[0].output_as::<Created>()? is the new ticket
    Next::Retry => {}                // ask for a new approval
    Next::Check => {}                // a person checks the tracker, then confirms
    Next::Wait => {}                 // someone else is applying it
    Next::Unfinished => {}           // sent, but the session moved meanwhile
    Next::Partial => {}              // review completed writes before proposing remaining work
    Next::ProposeAgain => {}         // no effects and a new proposal is needed
    Next::Refused | Next::Broken => {} // show the error
}
```

Runnable examples against an in-memory ticket tracker:

```bash
cargo run -p agdb_gate --example quickstart
cargo run -p agdb_gate --example investigation
```

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Stores

A `GateStore` runs a batch of agdb queries as one transaction. The gate never uses the `:N` result references of the agdb server, so any agdb database works.

- `EmbeddedStore` keeps the records in an agdb file. It opens the database for each batch only, under an exclusive lock of `<path>.lock`, so several processes (e.g. CLI invocations) can share the file safely, one batch at a time. Each batch reads the whole file, and records are never purged, so it suits a local tool's volume rather than a busy service. It is built on [agplatform](https://crates.io/crates/agplatform), so `agplatform::test_platform::test_platform()` (agplatform's `testing` feature) runs it in memory for tests, as the API docs examples do.
- On an agdb server, implement `GateStore` over your client, e.g. [agdb_api](https://crates.io/crates/agdb_api)'s `db_exec` and `db_exec_mut`. Retrying a batch is safe only if the server did not run it. The lease is checked against each caller's clock, so keep the clocks of the applying hosts in sync and the lease well above their skew.

`Gate::migrate` creates the records or checks their version, and is safe to call from several processes at once.

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Agent runs

A `Runner` starts a run of a prompt with JSON inputs and reports `Running`, `Done(json)` or `Failed`. It can be a remote agent service, an agent CLI or a direct model API call; the model is the runner's choice. `Gate::start_run` stores the run on its session, and `Gate::poll_run` stores its result once, failing a run whose output your check refuses:

```rs
let run = gate.start_run(session.id, &runner, "investigate", &json!({"topic": "slow builds"})).await?;
let run = gate
    .poll_run(run.id, &runner, &|output| validate_output::<Findings>(output, 64 * 1024).map(|_| ()))
    .await?;
```

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;What it does not do

- It catches mistakes: a wrong, unseen, repeated or out-of-scope write. It is not a sandbox against an agent working around it. Keep write credentials away from the agent and let only the process that runs `apply` hold them.
- The scope of the writes (which projects, fields or branches) is your actions' job: check it in both `render` and `execute`.
- It ships no actions and no runner.

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Reference

- [API](https://docs.rs/agdb_gate/latest/agdb_gate/)

- [Examples](https://github.com/agnesoft/agdb/tree/main/agdb_gate/examples)

- [Agent workflows](https://agdb.agnesoft.com/docs/guides/agent-workflows) guide

- [Approved agent writes](https://agdb.agnesoft.com/blog/approved-agent-writes) blog post on why it works this way

- [agdb](https://crates.io/crates/agdb)
