# Transplant agcluster into agdb_server

agdb_server's cluster (raft.rs, cluster.rs, cluster_log.rs, resync.rs, routes/resync.rs, cluster_sim.rs, ~19k lines) is replaced by the `agcluster` crate. The new host code is:
- a `StateMachine` impl over `ClusterAction`,
- per-resource stamps,
- file snapshots,
- the node wiring,
- the routes.

Wire and log formats are free to change (the cluster is versioned), so there is no interop and no rolling upgrade.

Ground rules as for agcluster:
- Test first per step.
- agtestcheck layout.
- No `dyn`; only agplatform for I/O.
- `//!` perex plus rare `// WHY:` comments.
- No reachable 500s.
- 100% coverage.
- Report per step.

## The four review items (must hold at the end)

1. **Message size.** The `/cluster` route accepts a body of at least `agcluster::Config::max_message_size()`. If the body limit is smaller, that is a config error (no clamping).
2. **Shutdown.** Call `node.shutdown()`, then await the run future before any reopen or exit. The node runs on its own runtime.
3. **Snapshots.**
   - `snapshot` is a consistent cut at or above the applied index.
   - `snapshot_resource` of a missing db writes an empty file with stamp 0.
   - Installing an empty file removes the db.
4. **Apply errors.** A deterministic query error is `Outcome::Done(Err(e))`, never a panic or a `Fault`.

## Seams to implement (agcluster API, as of now)

```rust
// agcluster::StateMachine<T: Data> (state_machine.rs)
type Resource: Key;            // Data + Ord (AgdbSerialize, Clone, Debug, Send, Sync)
type Output: Send + 'static;
fn access(&self, data: &T) -> Access<Self::Resource>;           // Resources{read, write} | Barrier
fn apply(&self, index: u64, data: &T) -> Outcome<Self::Resource, Self::Output>; // Done | Skipped | Fault(rs)
fn snapshot(&self, path: &Path) -> Result<(), MachineError>;
fn install(&self, path: &Path) -> Result<(), MachineError>;
fn snapshot_resource(&self, r: &Self::Resource, path: &Path) -> Result<u64, MachineError>; // stamp
fn install_resource(&self, r: &Self::Resource, path: &Path) -> Result<(), MachineError>;

// Node (node.rs)
Node::start(Parts { config, clock, log, machine: Arc<M>, staging: Arc<S>, transport: Arc<X>, parallelism })
    -> Result<(Node<T, R, O>, impl Future<Output = ()> + Send + 'static), NodeError>;
node.propose(data).await -> Result<(u64, O), ClusterError>  // Proposal<O>
node.handle(message).await -> Option<Reply<R>>
node.status() -> watch::Receiver<Status<R>>                 // role, leader, commit, applied, faults, peers
node.shutdown()

// Production parts
AgdbLog::<ClusterAction, _>::new(db: DbImpl<S>)
FsStaging::new(platform, data_dir.join("staging"))  // clears *.snapshot on start
HttpTransport::new(platform, addresses /* full URLs of /api/v1/cluster */, Some(cluster_token))
```

`apply` is synchronous and runs on agcluster's std apply workers. `ClusterAction::exec` is async, so the machine keeps the server runtime's `tokio::runtime::Handle` and calls `handle.block_on(...)`. That is allowed, because the workers are not runtime threads.

## Steps

### 1. Dependency and config

- Add `agcluster` to `agdb_server/Cargo.toml`.
- In `config.rs`, map the existing keys to `agcluster::Config`:

  | agdb_server key | agcluster field |
  |---|---|
  | `cluster_heartbeat_timeout_ms` | `heartbeat_interval` |
  | `cluster_term_timeout_ms` | `term_timeout` |
  | `cluster_election_factor_ms` | `election_factor` |
  | `cluster_max_log_entries` | `max_log_entries` |
  | `cluster_max_chunk_size` | `chunk_size` |
  | `cluster_max_append_size` | `max_append_size` |

  `hash` is the existing `sorted_cluster.stable_hash()` (cluster.rs:597). New keys are optional: `cluster_rpc_timeout_ms`, `cluster_hold_timeout_ms`, `cluster_max_log_bytes`, `cluster_max_pending_bytes`.
- `Config::validate()` errors become server config errors.
- Replace the clamp at config.rs:287–297 with:

```rust
// WHY: a follower refuses a body over its limit, a smaller limit stalls replication.
if !config.cluster.is_empty() && config.request_body_limit < cluster.max_message_size() {
    return Err(format!(
        "request_body_limit ({}) must be at least the cluster message size ({})",
        config.request_body_limit,
        cluster.max_message_size()
    ));
}
```

Tests:
- the key mapping;
- an invalid agcluster config fails;
- a small `request_body_limit` fails;
- the generated default config is valid.

### 2. Stamps

Each resource stores the index of the last entry applied to it, in the same transaction as the effect.

- **`Resource::Db(owner, db)`:** an alias node `agcluster_stamp` with `{index}` *inside the user db*, written inside the action's `transaction_mut`. For example, `db_pool/user_db.rs` `exec_mut` gets an `index` and writes the stamp in the same txn.
- **`Resource::User(name)` and `Resource::Dashboard(owner, name)`:** a stamp property on the user or dashboard node in server_db, written in the action's server_db transaction.
- **`Access::Barrier`:** a server_db alias `agcluster_barrier` `{index}`. Every resource's effective stamp is `max(own, barrier)`.
- **File-level actions** (`DbBackup`, `DbRestore`, `DbConvert`, `DbOptimize`, `DbCopy`, `DbRename`, `DbRemove`/`DbDelete`): write the stamp in the target db after the file operation. Each must be idempotent when re-run after a crash between the operation and the stamp. Add a test per action.
- **Actions writing both server_db and a user db** (e.g. `DbAdd`, `DbCopy`, `DbRename`) cannot be atomic across files. After a crash, some of their resources may be stamped and others not. `apply` then returns `Outcome::Fault(unstamped)` and the leader resyncs those.

```rust
fn stamp(&self, r: &Resource) -> u64 { /* read the alias/property, 0 if missing */ }

fn stamped(&self, index: u64, write: &[Resource]) -> Stamped {
    let below: Vec<_> = write.iter().filter(|r| self.stamp(r) < index).cloned().collect();
    match below.len() {
        0 => Stamped::All,                       // -> Outcome::Skipped
        n if n == write.len() => Stamped::None,  // -> run
        _ => Stamped::Some(below),               // -> Outcome::Fault(below)
    }
}
```

Tests:
- a stamp is written with the effect;
- a failed txn writes neither;
- a re-apply at or below the stamp is skipped;
- a partial stamp faults the unstamped resources.

### 3. `ServerMachine` apply and error classification

```rust
pub(crate) struct ServerMachine<P: ServerPlatform> {
    server_db: ServerDb<P>,
    db_pool: DbPool<P>,
    runtime: tokio::runtime::Handle,
}

impl<P: ServerPlatform> StateMachine<ClusterAction> for ServerMachine<P> {
    type Resource = Resource;                                       // action.rs:76, derive AgdbSerialize + Ord
    type Output = Result<ClusterActionResult, ServerError>;        // deterministic errors are outputs

    fn access(&self, a: &ClusterAction) -> agcluster::Access<Resource> {
        match a.access() {
            Access::Resources { read, write } => agcluster::Access::Resources { read, write },
            Access::Barrier => agcluster::Access::Barrier,
        }
    }

    fn apply(&self, index: u64, a: &ClusterAction) -> Outcome<Resource, Self::Output> {
        let write = a.writes();
        match self.stamped(index, &write) {
            Stamped::All => return Outcome::Skipped,
            Stamped::Some(below) => return Outcome::Fault(below),
            Stamped::None => {}
        }
        match self.runtime.block_on(a.clone().exec(index, self.server_db.clone(), self.db_pool.clone())) {
            Ok(r) => Outcome::Done(Ok(r)),
            Err(e) if e.is_deterministic() => Outcome::Done(Err(e)),
            Err(_) => Outcome::Fault(write),
        }
    }
    // snapshot/install: step 4
}
```

- **Signature change:** `Action::exec` gains `index: u64`, to write the stamp.
- **`ServerError::is_deterministic()`:** true for the query and validation errors (4xx: not found, conflict, forbidden, bad query) and false for storage and I/O errors.
  - First list where `DbExec` maps an agdb `QueryError` versus a `DbError`/I/O error. Make the split explicit rather than going by status code if the codes are mixed.
  - This is the riskiest classification: a wrong `Fault` makes the leader resync forever, and a wrong `Done` diverges.
- **No panic paths in `exec`.** The worker `catch_unwind` treats a panic as a fault, so a deterministic error must never panic.

Tests, using the existing action tests:
- every action's deterministic error gives `Done(Err)` on two fresh machines with identical results;
- an injected `TestFs` I/O error gives `Fault`;
- a re-apply gives `Skipped`.

### 4. Snapshots (files)

The format is one file: a header, then records `(Resource | ServerDb, stamp, len, bytes)`.

- **`snapshot(path)`:**
  1. Read the applied watermark `w` first.
  2. Copy server_db and then each user db, each under its own read txn or db lock (agdb backup), together with its stamp.
  3. Every resource copy is self-consistent with its stamp, and every stamp is ≥ its value at `w`, so the cut is at or above applied (review item 3).
  4. Reuse the copy code of resync.rs `snapshot`/`snapshot_db` before deleting it.
  5. Memory dbs are serialized from memory.
- **`install(path)`:**
  1. Unpack into `data_dir/install.tmp`.
  2. Close the handles and swap the data dir. Reuse `ClusterStorage::close_handles`/`reinit`, cluster.rs:1622/1688.
  3. Reopen `db_pool` and `server_db`, then fsync.
  4. Nothing is applied meanwhile, because agcluster guarantees it.
- **`snapshot_resource(r, path)`:**
  - `Db`: a backup of that db plus its stamp.
  - `User`/`Dashboard`: the serialized server_db records plus the stamp.
  - A missing resource writes an empty file and returns stamp 0.
- **`install_resource(r, path)`:** an empty file removes the resource (closing the db first); otherwise it replaces the resource and its stamp atomically (write to a temp path, then rename).

Tests:
- round trip full and per resource on `TestPlatform`;
- a missing db is empty with stamp 0, and installing empty removes it;
- applying concurrently during `snapshot` still installs to a state where replay above the stamps converges;
- a failed install keeps the old state.

### 5. Node wiring, routes, exec

In `server_state.rs`/`main.rs`, replace `cluster::new` and `start_with_shutdown`:

```rust
let (node, run) = agcluster::Node::start(agcluster::Parts {
    config: cluster_config,
    clock: platform.clock(),
    log: agcluster::AgdbLog::new(open_cluster_log_db(&platform, &config)?)?,
    machine: Arc::new(ServerMachine::new(server_db.clone(), db_pool.clone(), tokio::runtime::Handle::current())),
    staging: Arc::new(agcluster::FsStaging::new(platform.clone(), data_dir.join("staging"))?),
    transport: Arc::new(agcluster::HttpTransport::new(platform.clone(), peer_urls, Some(config.cluster_token.clone()))),
    parallelism: config.parallelism,
})?;
// WHY: a starved server runtime must not delay heartbeats or elections.
let thread = std::thread::Builder::new().name("agcluster".into()).spawn(move || {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map(|rt| rt.block_on(run))
})?;
// shutdown (review item 2): node.shutdown(); then join the thread (spawn_blocking) before exit/reopen.
```

- **The `Cluster<P>` state** becomes a thin wrapper `{ node: agcluster::Node<ClusterAction, Resource, Output>, forward client }`, so the ~30 route call sites keep `State<Cluster<P>>`.
- **`exec`:**

```rust
pub(crate) async fn exec<T: Action + Into<ClusterAction>>(&self, a: T) -> ServerResult<(u64, ClusterActionResult)> {
    match self.node.propose(a.into()).await {
        Ok((index, Ok(r))) => Ok((index, r)),
        Ok((_, Err(e))) => Err(e),
        Err(e) => Err(cluster_error(e)),
    }
}
```

- **`cluster_error` mapping.** Every case maps to a known code; none is 500.

  | `ClusterError` | Maps to |
  |---|---|
  | `NotLeader` | forward |
  | `NoMajority` | 503 `NO_MAJORITY` |
  | `Transferring`, `LeadershipLost`, `Busy`, `Shutdown` | 503 |
  | `TooLarge` | 413 |
  | `ResultUnknown{index}` | 503 with the index |

- **Routes:**
  - `POST /cluster`: decode `Message`, call `node.handle`, encode `Reply`. The body limit is `max(request_body_limit, max_message_size())`, which config already guarantees.
  - `/cluster/status`: from `node.status()`.
  - `forward`: uses `status.leader`.
  - Delete `/cluster/logs` and `/cluster/snapshot*`.
  - Check the `/cluster/user/login|logout` forwards and keep them if they are only forwards.
- **The log db:** the new `AgdbLog` file is `cluster_log2`, or the old file is removed on start. Stamps that are missing read as 0, so the existing data replays nothing. All nodes must start from identical data, which is the case for an offline cluster upgrade.

Tests:
- route round trip;
- body limit;
- the error mapping;
- shutdown then reopen on `TestPlatform`;
- a 3-node in-process cluster (SimTransport, or HttpTransport over the test server) proposing and applying on all nodes.

### 6. Delete and port

- Delete raft.rs, cluster.rs (everything except the wrapper and forward), cluster_log.rs, resync.rs, routes/resync.rs and cluster_sim.rs.
- Remove `ResyncTarget` and `resync_targets` (action.rs:274).
- Port the host-specific cluster_sim scenarios as node tests:
  - a db resync under load;
  - a restart replay by stamps;
  - a leader fault hands over;
  - deterministic errors equal on all nodes.

  The pure raft scenarios are already covered in agcluster.

### 7. Verify

- `cargo run -p agci -- check -p agdb_server` and `-p agcluster`: format, lint, testcheck, doc, 100% coverage.
- The agdb_server integration tests (`agdb_server/tests`, including the cluster tests), run twice. Under CPU load, A/B against HEAD first (see the flaky-suite note).
- Bench: propose→apply p50/p99 and throughput against the current implementation on the same machine.

## Done already (2026-12-02)

- Review-7 nit 1: a failed prune write prunes again (`write_failed` calls `prune`). Test: `write_failed_of_a_prune_should_prune_again`. agci check is 100%.
- Nit 2 (a follower's `needs_snapshot` stays set) was left as is; the reviewer called it harmless.

## Open decisions for the transplant session

- The exact deterministic-versus-fault split of `ServerError` (step 3).
- The `User`/`Dashboard` resource resync: a small record export (planned), or a full snapshot on their fault.
- The old `cluster_log` file: delete it on start, or use a new file name.
