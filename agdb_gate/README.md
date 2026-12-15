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

The agdb gate (aka _agdb_gate_) is the engine behind tools that let AI agents investigate and draft while people approve every write to the outside world. An agent proposes a fixed bundle of writes (create a ticket, then move it, then comment on it), a person sees exactly what will be sent, and only an approval sends it, once. Everything the gate knows is kept in an [agdb](https://agdb.agnesoft.com) database: embedded in a file for a local tool, or on an agdb server for a service.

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
- **Approved writes**: propose, show, apply. A proposal stores the exact requests your actions render, hashed. Applying checks the hash, the operation and the target, asks your approver, claims the proposal once, re-checks the remote state and sends each step once.
- **Bundles with placeholders**: a later step can use the output of an earlier one, e.g. `{"key": "{steps.create.key}"}`. The hash covers the templates, never values supplied at apply time. A step with a placeholder anywhere in its request has no precondition, so pass text from elsewhere (e.g. drafted by an agent) through `literal` so it is never read as one.
- **Bundles that move the session**: `BundleDraft::with_transition` takes a workflow event in the same write that marks the bundle done, so the bundle is done exactly when its session moved.
- **No automatic retries**: a step whose result was not seen (a timeout or a crash) is looked up with your action, never sent again on a guess. If it cannot be found, the bundle stops until a person confirms it was not sent.
- **Resume**: a failed step stops the bundle; applying it again (with a new approval) continues from that step, and steps already done are never repeated.
- **What next**: `Next::of` sorts every apply result into `Done`, `Retry`, `Check`, `Wait`, `Unfinished`, `ProposeAgain`, `Refused` or `Broken`, so a consumer handles a few cases instead of every refusal.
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
  5. re-check the precondition of each step without placeholders; refuse if it changed
  6. for each step: fill the placeholders, mark sending, execute once, record with its audit entry
```

| Situation                                        | Result                                                                                                 |
| ------------------------------------------------ | ------------------------------------------------------------------------------------------------------ |
| Applied again with the same idempotency key      | The done or stopped proposal if the approver accepts the actor, nothing sent                           |
| Done, applied again with another key             | Refused: already applied                                                                               |
| Stopped, applied again with another key          | Resumes from the stopped step after the approver accepts it                                            |
| Two applies at the same time                     | One sends, the other is refused                                                                        |
| Applied by another actor while claimed           | Refused: claimed                                                                                       |
| The process died while sending                   | After the lease, the actor who claimed it applies again (or anyone discards it); the step is looked up |
| The remote state changed since the proposal      | Refused before anything is sent; propose again                                                         |
| A step's result was not seen and cannot be found | Stopped; applied again only with `confirm_not_sent`                                                    |
| Proposed twice with the same content             | Two proposals with different hashes                                                                    |

Proposals expire after 30 minutes and claims after 5 (`Gate::with_ttl`, `Gate::with_lease`).

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Usage

```bash
cargo add agdb_gate
cargo add agplatform --features fs
```

Implement a `TypedAction` per kind of write, with your own serde types for its input, request, the remote state it depends on and its output. `render` turns the input into the exact request, `precondition` reads the remote state, `execute` sends the filled request once and `lookup_unknown` finds the result of a request whose response was lost:

```rs
use agdb_gate::{BoxFuture, Outcome, TypedAction};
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
    fn execute<'a>(&'a self, request: &'a NewTicket) -> BoxFuture<'a, Outcome<Created>> {
        Box::pin(async move { Outcome::Done(Created { key: "T-1".into() }) }) // or Failed / Unknown
    }
    fn lookup_unknown<'a>(&'a self, request: &'a NewTicket) -> BoxFuture<'a, Result<Option<Created>, String>> {
        Box::pin(async move { Ok(None) }) // search by request.label again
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
        confirm_not_sent: false,
    })
    .await;

match Next::of(&result) {
    Next::Done => {}                 // gate.show(&proposal.hash).await?.steps[0].output_as::<Created>()? is the new ticket
    Next::Retry => {}                // ask for a new approval
    Next::Check => {}                // a person checks the tracker, then confirms
    Next::Wait => {}                 // someone else is applying it
    Next::Unfinished => {}           // sent, but the session moved meanwhile
    Next::ProposeAgain => {}         // expired, discarded or the tracker changed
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
