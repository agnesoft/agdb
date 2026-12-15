# AGENTS.md

The Agnesoft Graph Database (aka agdb) is an embedded/server graph database written in Rust. It stores data as nodes and edges with key-value properties, supports ACID transactions via a write-ahead log (WAL), and offers multiple storage backends. The main components of this repository are:

| Crate         | Purpose                                                                                                   |
| ------------- | --------------------------------------------------------------------------------------------------------- |
| `agdb`        | Core database engine — query builder, storage backends, transactions, derive macros                       |
| `agdb_derive` | Proc-macro crate powering `#[derive(DbType)]`, `DbElement`, `DbValue`, `DbSerialize`, `DbTypeMarker`      |
| `agdb_server` | HTTP server wrapping `agdb` with REST API, auth, multi-tenancy, backup/restore, and optional Raft cluster |
| `agdb_api`    | Rust client SDK for `agdb_server` (also ships shared request/response types used by all language clients) |
| `agdb_memory` | Long-term graph memory for AI agents on `agdb` (library) and its stdio MCP server (`mcp` feature)         |
| `agdb_gate`   | Human-approved agent workflows on `agdb`: workflow state, approve-once writes, agent runs, audit          |

API client packages are available for Rust, TypeScript, PHP and Python. The OpenAPI specification is located at `agdb_server/openapi.json`.

The repository also hosts crates outside the agdb ecosystem, each documented in its own `README.md`. All but `agci` (internal) are published:

| Crate         | Purpose                                                                                                      |
| ------------- | ------------------------------------------------------------------------------------------------------------ |
| `agplatform`  | Env, fs, process and HTTP request behind one injectable `Platform`, with in-memory test doubles (`testing`)  |
| `agbench`     | `cargo bench` harness comparing targets against a baseline, `--check` fails on a target over its fail factor |
| `agsource`    | Source model of a Rust crate read with syn: modules, cfg, resolution, reachability, macros (not published)   |
| `agtestcheck` | `cargo test-check` subcommand enforcing the structure of Rust tests (module paths, names, comments)          |
| `agci`        | The repository's CI tool: project detection, affected checks, releases (see `agci/README.md`)                |

For code in `agplatform`, `agbench`, `agsource`, `agtestcheck` and `agdb_gate`:

- Code built on `agplatform` (e.g. `agtestcheck`, `agdb_gate`) never calls `std::env`, `std::fs`, `std::process` or `reqwest` directly but goes through the platform (see the cheat sheet in `agplatform/README.md`).
- Tests follow the rules in `agtestcheck/README.md`: `type → method` modules, `<module>[_<args>]_should_<behaviour>` names, only `GIVEN`/`WHEN`/`THEN`/`AND`/`WHY` comments, 100 % coverage.

Tests of `agdb_memory` follow the same `agtestcheck` rules (checked by `testcheck`), without the coverage requirement.

# Setup

- Install Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
- Install pnpm: `npm i -g pnpm`. This assumes `npm` is installed & available.
- Install PHP and Composer. Only needed for PHP API client. Use the `php-composer-setup` skill in `.github/skills/php-composer-setup/SKILL.md`.
- Install playwright: `pnpm exec playwright install`. Only for TypeScript functional tests.
- Install uv: `curl -LsSf https://astral.sh/uv/install.sh | sh`. Only needed for Python API client (uv fetches the Python of the project).

# Available commands

- OpenAPI, API refresh and version bump: `cargo run -r -p agci`. Run when agdb_server/src/api.rs, agdb_server/openapi.json or Cargo.toml changes.

## Rust

- Build package: `cargo build -r --all-features -p <package>`
- Build all: `cargo build -r --all-features`
- Format: `cargo fmt`
- Test package: `cargo test -r --all-features -p <package>`
- Test package with coverage: `cargo llvm-cov -p <package> --show-missing-lines`
- Test all: `cargo test -r --all-features`
- Test debug: `cargo test --all-features -p <package>`
- Test agdb_server: `cargo test -p agdb_server --all-features`. Its `tests` target has its own runner (`harness = false`, `tests/runner.rs`) that starts the shared server and cluster first; register each test in its module's `tests![...]`. The TS/PHP/Python tests get the same setup from `cargo run -p agdb_server --bin agdb_harness -- <command>` (the `agdb_server` binary must be built).
- Lint package: `cargo clippy --all-features -p <package>`
- Lint all: `cargo clippy --all-features`
- Check test structure: `cargo run -p agtestcheck -- test-check <dir|file.rs>`
- Run benchmarks: `cargo bench -p agplatform --all-features --bench <env|fs|process|request> -- [--filter <name>] [--check]`
- Compare agdb in the working tree with a git ref (default HEAD): `cargo run -r -p agdb_benchmark -- baseline [<ref>] [-- <agbench args>]`

## TypeScript

- Install dependencies: `pnpm i --frozen-lockfile`
- Update dependencies: `pnpm i`
- Build: `pnpm run build --filter <package>`
- Format: `pnpm run format --filter <package>`
- Test: `pnpm run test --filter <package>`
- Run functional tests: `pnpm run test:functional --filter <package>`
- Run examples against a fresh server: `pnpm run examples --filter <package>` (`@agnesoft/agdb_api`, `agdb_api_php`, `agdb_api_python`)
- Lint: `pnpm run lint --filter <package>`

## PHP

- Test with coverage: `pnpm run test --filter agdb_api_php`
- Lint: `pnpm run lint:check --filter agdb_api_php`
- Format: `pnpm run format --filter agdb_api_php`

## Python

- Test with coverage: `pnpm run test --filter agdb_api_python`
- Lint (ruff and mypy): `pnpm run lint:check --filter agdb_api_python`
- Format: `pnpm run format --filter agdb_api_python`

## CI

- Run the checks of the affected projects that run on this OS (Linux or Windows): `cargo run -p agci -- check`. Affected by the uncommitted changes, or by the commits since `origin/main` (fetched) in a clean worktree.
- Run the checks of a project: `cargo run -p agci -- check -p <project dir>`, e.g. `agdb_server`
- Checks that passed with the same fingerprint and steps are skipped (proofs in `.git/agci/proofs`), `--force` reruns them, `check --clean` removes all proofs.
- List the projects and their dependencies: `cargo run -p agci -- projects`
- Cargo workspace members and package.json packages are detected as projects, the root `agci.toml` holds the defaults and per-project overrides, see `agci/README.md`.
- Preview what a push to main would release: `cargo run -p agci -- release --base <ref> --plan`

# Available packages

The packages are curated lists of main packages. They contain exact names of packages directly usable in the available commands.

## Rust

- agbench
- agci
- agdb
- agdb_benchmark
- agdb_derive
- agdb_server
- agdb_api
- agdb_memory
- agdb_gate
- agplatform
- agsource
- agtestcheck

## TypeScript

- agdb_studio
- @agnesoft/agdb_api
- agdb_web

# Core concepts

## Storage backends

The database engine (`DbImpl<Store>`) is generic over storage. Four type aliases are provided:

| Alias      | Storage                   | Use case                                            |
| ---------- | ------------------------- | --------------------------------------------------- |
| `Db`       | `FileStorageMemoryMapped` | Production — memory-mapped file, fastest reads      |
| `DbFile`   | `FileStorage`             | Lower memory footprint, minimum file I/O buffering  |
| `DbMemory` | `MemoryStorage`           | Tests, ephemeral data — no disk I/O                 |
| `DbAny`    | `AnyStorage`              | Runtime-selectable (file, memory-mapped, or memory) |

Each alias also has a `*Transaction` and `*TransactionMut` variant for use inside explicit transaction closures.

## Query execution model

1. Build a query with `QueryBuilder` (typed builder pattern).
2. Execute with `db.exec(query)` (immutable) or `db.exec_mut(query)` (mutable).
3. Every query returns `Result<QueryResult, DbError>`.
4. `QueryResult` contains `result` (numeric aggregate) and `elements` (ids + values).
5. Group multiple queries atomically with `db.transaction(|t| ...)` / `db.transaction_mut(|t| ...)`.

## Derive macros

| Macro          | Purpose                                                                      |
| -------------- | ---------------------------------------------------------------------------- |
| `DbType`       | Struct ↔ key-value property mapping; enables `.values(&structs)` in queries  |
| `DbElement`    | Like `DbType` but adds a `db_element_id` discriminator for overlapping types |
| `DbValue`      | `TryFrom<DbValue>` + `Into<DbValue>` for custom scalar types                 |
| `DbSerialize`  | Binary serialization for storage (needed by `DbValue` types)                 |
| `DbTypeMarker` | Marker trait allowing a type to be used inside `Vec<T>` in `DbType` structs  |

### DbType field attributes

- `#[agdb(skip)]` — field is not stored in the database
- `#[agdb(rename = "name")]` — store under a different key name
- `#[agdb(flatten)]` — inline a nested struct's fields into the parent

## Query types

### Immutable (use with `exec`)

| Builder                                | Query type                | Returns                                                                                     |
| -------------------------------------- | ------------------------- | ------------------------------------------------------------------------------------------- |
| `select().ids(...)`                    | `SelectValuesQuery`       | All key-value properties of elements                                                        |
| `select().values([...]).ids(...)`      | `SelectValuesQuery`       | Specific keys from elements                                                                 |
| `select().keys().ids(...)`             | `SelectKeysQuery`         | Only key names from elements                                                                |
| `select().key_count().ids(...)`        | `SelectKeyCountQuery`     | Number of keys per element                                                                  |
| `select().aliases().ids(...)`          | `SelectAliasesQuery`      | Aliases of given elements                                                                   |
| `select().aliases()`                   | `SelectAllAliasesQuery`   | All aliases in the database                                                                 |
| `select().edge_count...ids(...)`       | `SelectEdgeCountQuery`    | Edge counts (from/to/both)                                                                  |
| `select().edge_count()`                | `SelectAllEdgeCountQuery` | Total edge count                                                                            |
| `select().node_count()`                | `SelectNodeCountQuery`    | Total node count                                                                            |
| `select().indexes()`                   | `SelectIndexesQuery`      | All existing indexes                                                                        |
| `search().from(x)`                     | `SearchQuery`             | BFS from x (forward traversal)                                                              |
| `search().to(x)`                       | `SearchQuery`             | BFS from x (reverse traversal)                                                              |
| `search().from(x).to(y)`               | `SearchQuery`             | A* path search from x to y                                                                  |
| `search().to(y).from(x)`               | `SearchQuery`             | Reverse A* path (follows incoming edges — faster when destination has fewer incoming edges) |
| `search().elements()`                  | `SearchQuery`             | Full element scan                                                                           |
| `search().index("key").value(v)`       | `SearchQuery`             | Indexed lookup                                                                              |
| `select().search()...`                 | Nested                    | Select values via embedded search                                                           |
| `select().element::<T>().search()...`  | Nested typed              | Select typed values (limit=1, auto keys)                                                    |
| `select().elements::<T>().search()...` | Nested typed              | Select typed values (all matches)                                                           |

### Mutable (use with `exec_mut`)

| Builder                                   | Query type           | Returns                          |
| ----------------------------------------- | -------------------- | -------------------------------- |
| `insert().nodes().count(n)`               | `InsertNodesQuery`   | Insert n empty nodes             |
| `insert().nodes().aliases([...])`         | `InsertNodesQuery`   | Insert aliased nodes             |
| `insert().nodes().values(&data)`          | `InsertNodesQuery`   | Insert nodes with values         |
| `insert().nodes().ids(...).values(...)`   | `InsertNodesQuery`   | Upsert: insert or update         |
| `insert().edges().from(x).to(y)`          | `InsertEdgesQuery`   | Insert edges                     |
| `insert().edges().ids(...).values(...)`   | `InsertEdgesQuery`   | Update existing edges            |
| `insert().aliases("a").ids(1)`            | `InsertAliasesQuery` | Set alias on element             |
| `insert().values(...).ids(...)`           | `InsertValuesQuery`  | Add/update properties            |
| `insert().values_uniform([...]).ids(...)` | `InsertValuesQuery`  | Same values to multiple elements |
| `insert().element(typed)`                 | `InsertNodesQuery`   | Insert single DbElement node     |
| `insert().elements(&typed_vec)`           | `InsertNodesQuery`   | Insert/upsert DbElement nodes    |
| `insert().index("key")`                   | `InsertIndexQuery`   | Create a value index             |
| `remove().ids(...)`                       | `RemoveQuery`        | Delete elements                  |
| `remove().aliases("a")`                   | `RemoveAliasesQuery` | Remove aliases (not elements)    |
| `remove().values("key").ids(...)`         | `RemoveValuesQuery`  | Remove specific properties       |
| `remove().index("key")`                   | `RemoveIndexQuery`   | Drop an index                    |

### Value amendment (insert with modify semantics)

`InsertValuesQuery` supports amendment operations that modify existing values in place:

```rs
// Add 10 to the current "score" value (saturating for integers)
QueryBuilder::insert().amend([vec![("score", 10).into()]]).ids(1).query();
// Same value applied uniformly to multiple elements
QueryBuilder::insert().amend_uniform([("score", 10).into()]).ids([1, 2]).query();
// Subtract / remove first occurrence from a list value
QueryBuilder::remove().amend([vec![("tags", "old").into()]]).ids(1).query();
// Bitwise operations on integer/byte values (OR, AND, XOR)
QueryBuilder::insert().amend_or([vec![("flags", 0x04).into()]]).ids(1).query();
QueryBuilder::insert().amend_and([vec![("mask", 0xFF_u64).into()]]).ids(1).query();
QueryBuilder::insert().amend_xor([vec![("toggle", 0x01_u64).into()]]).ids(1).query();
// Uniform variants: amend_or_uniform, amend_and_uniform, amend_xor_uniform
```

### Search conditions (`where_`)

Condition chains filter elements during search:

```rs
.where_().node()                              // only nodes
.where_().edge()                              // only edges
.where_().key("k").value(1)                   // key equals value
.where_().keys(["k1".into(), "k2".into()])    // element has all listed keys
.where_().distance(2)                         // graph distance from origin (exact match)
.where_().neighbor()                          // shorthand for distance == 2

// Value comparison shorthands (avoid manual Comparison:: construction)
.where_().key("age").greater_than(18)         // Comparison::GreaterThan
.where_().key("age").less_than(65)            // Comparison::LessThan
.where_().key("name").contains("alice")       // Comparison::Contains (substring/element match)
.where_().key("name").starts_with("user_")    // Comparison::StartsWith
.where_().key("role").any(["admin", "mod"])    // Comparison::Any (matches any of the list)
.where_().key("name").regex("^user_\\d+$")    // Comparison::Regex

// Distance shorthands (avoid manual CountComparison:: construction)
.where_().distance_less_than(3)               // CountComparison::LessThan(3)
.where_().distance_greater_than(1)            // CountComparison::GreaterThan(1)

// Edge count shorthands
.where_().edge_count_from_greater_than(0)     // has outgoing edges
.where_().edge_count_to_less_than(5)          // fewer than 5 incoming edges

// Logic
.where_().node().or().edge()
.where_().node().and().key("k").value("v")
.where_().not().key("k").value("v")           // negation

// Nested groups
.where_().node().or().where_().edge().and().key("k").value(1).end_where()

// Traversal control (does NOT select, only controls which branches to explore)
.where_().beyond().key("role").value("admin")
.where_().not_beyond().distance_greater_than(3)
```

## Server configuration

The server reads a YAML-like config file (default: `agdb_server.yaml`). On first run it creates a default config.

| Key                            | Default                 | Description                                                                                                        |
| ------------------------------ | ----------------------- | ------------------------------------------------------------------------------------------------------------------ |
| `bind`                         | `:::3000`               | Socket bind address                                                                                                |
| `address`                      | `http://localhost:3000` | Public address for cluster node discovery                                                                          |
| `basepath`                     | (empty)                 | URL path prefix, e.g. `/api`                                                                                       |
| `static_roots`                 | `[]`                    | Directories to serve as static files                                                                               |
| `admin`                        | `admin`                 | Admin username                                                                                                     |
| `log_level`                    | `info`                  | Logging level (`trace`, `debug`, `info`, `warn`, `error`, `off`)                                                   |
| `log_body_limit`               | `10240`                 | Max bytes of request/response body to log                                                                          |
| `request_body_limit`           | `10485760`              | Max request body size (bytes)                                                                                      |
| `data_dir`                     | `agdb_server_data`      | Directory for databases and server state                                                                           |
| `pepper_path`                  | (empty)                 | Path to 16-byte pepper file for password hashing                                                                   |
| `tls_certificate`              | (empty)                 | Path to TLS certificate (enables HTTPS)                                                                            |
| `tls_key`                      | (empty)                 | Path to TLS private key                                                                                            |
| `tls_root`                     | (empty)                 | Path to TLS root CA (for cluster mutual TLS)                                                                       |
| `cluster_token`                | `cluster`               | Shared secret for cluster inter-node auth                                                                          |
| `cluster`                      | `[]`                    | List of cluster node URLs, e.g. `["http://node1:3000", "http://node2:3000"]`                                       |
| `cluster_heartbeat_timeout_ms` | `1000`                  | Raft heartbeat interval                                                                                            |
| `cluster_term_timeout_ms`      | `3000`                  | Raft term/election timeout, at least heartbeat + rpc timeout                                                       |
| `cluster_election_factor_ms`   | `1000`                  | Per-node election delay multiplier (node_id × factor)                                                              |
| `cluster_max_log_entries`      | `1000`                  | Applied Raft log entries kept before pruning (same on every node)                                                  |
| `cluster_max_chunk_size`       | `4194304`               | Max bytes per chunk of a streamed snapshot                                                                         |
| `cluster_max_append_size`      | `4194304`               | Max bytes of log entries per append to a follower                                                                  |
| `cluster_max_parallel_logs`    | `64`                    | Max committed logs executing at once                                                                               |
| `cluster_rpc_timeout_ms`       | `2000`                  | Timeout of one request to another node                                                                             |
| `cluster_min_throughput`       | `32768`                 | Bytes per second an append to another node is given on top of its timeout to transfer its body                     |
| `cluster_hold_timeout_ms`      | `300000`                | How long the leader keeps the log and a staged snapshot for a follower it does not hear                            |
| `cluster_max_log_bytes`        | `1073741824`            | Max bytes kept in the Raft log                                                                                     |
| `cluster_max_pending_bytes`    | `67108864`              | Max bytes of committed entries waiting to be applied, writes past it fail with 503                                 |
| `token_expiry_seconds`         | `3600`                  | Auth token TTL (range: 60–86400)                                                                                   |
| `sync_mode`                    | `none`                  | Disk sync strategy: `none` (OS-managed), `commit` (fsync on every commit) or `strict` (also fsync the cleared WAL) |
| `overlay_limit`                | `67108864`              | Bytes of a transaction held in memory before they are written ahead of its commit                                  |
| `memory_limit`                 | `0`                     | Bytes of memory per user database (`0` = unlimited): `memory`/`mapped` fail to grow past it, `file` caches reads   |

### Startup

`agdb_server` takes no arguments besides `-h`/`--help` and `-V`/`--version`, which print and exit without touching anything. Any other argument is an error (exit code 2). On start it locks `{data_dir}/.agdb_server.lock` before it opens anything in the data directory, so a second process on the same directory exits at once (exit code 1) and leaves its files untouched. It binds the listener next, then opens the databases. A startup error names the file it could not open and exits with code 1.

A cluster node whose server database or cluster log cannot be opened does not crashloop. It moves the contents of its data directory to `{data_dir}/.agdb_server.broken/<unix seconds>` and starts empty. Before it joins the cluster it sits out twice the longest election delay (`cluster_term_timeout_ms` + `cluster_election_factor_ms` × (nodes − 1)), so every election it might have voted in is over. The leader then resyncs it with a snapshot. A single server keeps a broken state and fails to start. Remove the moved directories once the node has caught up.

## Cluster / Raft

The server always runs Raft (`agdb_server/src/cluster/`), a single server with `cluster: []` or one URL being a cluster of one that commits once its own log write is durable. Key characteristics:

- **Leader election**: PreVote → Vote. The election timeout is `cluster_term_timeout_ms` plus `cluster_election_factor_ms × node index`, so one node usually wins. A leader that has not heard a majority within the term timeout refuses writes. Each node logs (INFO) every change of its role, term or leader and every pre-vote or vote it grants or refuses, with the reason. It warns every 10 s while it has no leader.
- **Log replication**: The leader replicates `ClusterAction` entries (all mutating API operations) with at most one request in flight per follower. An entry commits once a majority (⌊N/2⌋ + 1) has it durable. A write is answered once it is committed and applied.
- **Log**: `{data_dir}/agdb_server.log`, an agdb database, and staged snapshots in `{data_dir}/.agcluster/staging`. It is pruned to `cluster_max_log_entries` applied entries and `cluster_max_log_bytes`, keeping what a follower heard within `cluster_hold_timeout_ms` still lacks. The log of the previous cluster implementation, in the legacy storage format, is not replayed and is reset on start: stop the old cluster only after every node caught up, so all nodes start from the same data.
- **Execution**: Committed logs run concurrently on the blocking thread pool (at most `cluster_max_parallel_logs` at once), ordered only where they conflict. Each action declares the resources it reads and writes: a user, a user database or a dashboard (e.g. `exec_mut` writes its database, a login writes its user, a database copy reads the source and writes the target). A user is read only where it might not exist yet, such as the owner of a new database. A log waits for the earlier logs that write a resource it touches or read one it writes, so conflicting logs run in commit order and the others in any order. Deleting a user, logging out all users and the logouts stored before they named the user are barriers: they wait for all earlier logs and all later logs wait for them. Listings derived from the server state are sorted by name, as the order of independent logs differs between nodes.
- **Stamps**: Every resource stores the index of the last log applied to it together with its effect, so a log replayed after a crash or a resync skips the resources that already have it.
- **Transport**: Nodes talk over `POST {basepath}/api/v1/cluster` in agdb's binary serialization (`application/octet-stream`), authenticated by `cluster_token`. A message of another cluster is refused: the cluster hash covers the sorted `cluster` list, `cluster_max_log_entries` and the agdb database version. Every node's `request_body_limit` must be at least `cluster_max_append_size` plus 64 KiB, otherwise the node does not start; a proxy between nodes must accept the same. A follower fetches a snapshot from the leader with `GET {basepath}/api/v1/cluster/snapshot/{id}?offset=N`, authenticated the same way, and a proxy between nodes must allow that streamed response; it is sent with `X-Accel-Buffering: no` so nginx passes it through unbuffered, and over HTTP/1.0 it ends with the connection.
- **Catch-up**: A lagging follower gets the backlog in appends of at most `cluster_max_append_size` bytes, halved after each timed out append down to a single entry and doubled again after each delivered one. A follower behind the pruned log gets a full snapshot: the server database and every user database written into one file, that the leader offers and the follower fetches as one streamed response of checksummed chunks of `cluster_max_chunk_size`, given up only when no data arrives within `cluster_rpc_timeout_ms` and resumed from where it stopped.
- **Failures**: An action failing with a deterministic error (e.g. an invalid query) fails alike on every node and is its result. Any other error, e.g. I/O, faults the resources it writes on that node only: later logs touching them wait and the leader resyncs just those resources (a user database with its files, or a user, database or dashboard record) from its own copy. More than 64 faulted resources or a faulted barrier take a full snapshot instead. Every append also carries the outcomes of the leader's recent logs and a follower whose outcome differs (e.g. after reading a corrupted file without an I/O error) resyncs the resources that log wrote.
- **Faulted leader**: The leader is the authority, its failures too: it stays the leader, nothing is retried and there is no step-down, except for a leader that cannot read its committed log: it cannot apply, so its state is no authority, it steps down and needs a snapshot. It records the abandon of its faulted logs at once on a no-op log (or on the first log of its term when it was elected faulted) naming the faulted log and its resources. Once that log commits the action fails with 471 (520 if even the stamps fail, as it may take effect when replayed) and the resources are kept as they are on the leader; every other node resyncs them from the leader when it receives that log, except those it finds stamped past that log when it replays it from the store, e.g. after a restart, as they were resynced already. The data is as on the current leader: if the leader is lost before the others took its copy, a new leader that applied the action abandons with its own copy, so an action that failed with 471 may still take effect. A resync copy taken before a later abandon of the same resource is refused or, if already installed, leaves the resource faulted for a later copy. A snapshot staged by a faulted leader stops below its earliest fault not yet abandoned. An abandon not yet committed may be lost with the leader like any other uncommitted log. The cluster never waits for a faulted resource indefinitely.
- **Errors**: The status tells the client what it may do. 503 when the action was not executed: the node is not the leader, the leader has no majority, has more than `cluster_max_pending_bytes` waiting to be applied or is stopping. 520 when the action may or may not be executed: the leader lost the leadership or stopped before the action committed, the forward failed after it may have reached the leader, or the action did not finish within 50 s. 521 when the action committed but its result was lost on the node, e.g. it stopped before applying it (its index is in the message): the action is final and the data shows its outcome once applied. 413 for an action larger than an append. A user database whose files could not be opened, or with a file operation still pending in the journal, stays listed and answers 503 `db unavailable`, a fault like an I/O error. It is reopened by its next restore, rollback or convert, by `/admin/optimize` and by the leader before it copies it to another node; one that still does not open is copied as its files, stays unavailable there too and is stamped in the catalog.
- **Files**: Each user database has four parts, each with a fair (FIFO) read/write lock: the db (main file and WAL), its audit, its backup and the backup's audit. Every operation takes all its locks up front, ordered by db name then part, so a change of the files waits for the queries running on them instead of failing. Every operation that creates, replaces, moves or removes files is first recorded in the node-local journal `{data_dir}/agdb_server.journal` (an agdb database, never replicated or backed up) and is undone or finished from it: at once on a fault, at startup, or by `/admin/optimize` while it stays pending. Files are prepared in `{data_dir}/.staging/<record>`. A snapshot install stages the whole state there and switches it in with renames, so the node serves its old state until the switch.
- **Forwarding**: A follower forwards the writes to the leader, acting as a proxy, and answers once it applied the write itself (waiting up to 30 s). A node repairing its state, installing a snapshot, with faulted resources or resynced by the leader, forwards the reads too, except its own `/admin/status`, and checks the token of a forwarded request only for its presence, as its users may be stale. Without a leader the reads are served locally and the writes fail with 503. A forward is sent again only if it could not connect, it fails with 503 if it never reached the leader and 520 if it may have.
- **Cluster routes**: `/api/v1/cluster/*` endpoints propagate login/logout across all nodes. Regular `/api/v1/db/*` writes are automatically replicated by the Raft layer.

### Cluster setup example

Three-node cluster config for node 1:

```yaml
bind: :::3001
address: http://node1:3001
admin: admin
cluster_token: my_secret_token
cluster: ["http://node1:3001", "http://node2:3002", "http://node3:3003"]
```

Each node lists the same `cluster` array. The node identifies itself by finding its own `address` in the list.

## API endpoints

The server exposes a REST API at `/api/v1` (or `{basepath}/api/v1`). Five endpoint families:

### Admin (`/api/v1/admin/...`) — requires admin token

**Database**: `/admin/db/{owner}/{db}/...`

- `POST /add?db_type={memory|mapped|file}` — create database (a memory db over a backup left by `/remove` is loaded from it)
- `GET /audit` — database audit log
- `POST /audit/trim?keep_days={n}` — remove the audit (live and backup) of the UTC days before today and the `n` days before it
- `POST /backup` — create backup
- `POST /clear?resource={all|db|audit|backup}` — clear resources
- `POST /convert?db_type={memory|mapped|file}` — change storage type
- `POST /copy?new_owner={owner}&new_db={name}` — copy database
- `DELETE /delete` — permanently delete
- `POST /exec`, `POST /exec_mut` — execute queries
- `POST /optimize` — defragment storage
- `DELETE /remove` — disassociate from server (keep data files)
- `POST /rename?new_owner={owner}&new_db={name}` — rename/move database
- `POST /restore` — restore from backup
- `POST /rollback` — swap the database with its backup (a memory db is restored from it)
- `GET /user/list` — list database users
- `PUT /user/{username}/add?db_role={admin|write|read}` — add database user
- `DELETE /user/{username}/remove` — remove database user

**User**: `/admin/user/...`

- `POST /{username}/add` — create user (body: `{password}`)
- `PUT /{username}/change_password` — change password
- `DELETE /{username}/delete` — delete user and owned databases
- `GET /list` — list all users and sessions
- `POST /{username}/logout` — logout user
- `POST /{username}/logout?session={session}` — logout specific session
- `POST /logout_all` — logout all users

**Dashboard**: `/admin/dashboard/...` — the server admin acts as the owner of any dashboard

- `GET /list` — all dashboards
- `GET /{owner}/{name}` — dashboard with config
- `POST /{owner}/{name}/add` — create for an existing user (body: `DashboardConfig`)
- `PUT /{owner}/{name}/save`, `POST /{owner}/{name}/rename?new_name=`, `DELETE /{owner}/{name}/remove`, `PUT /{owner}/{name}/public?public=`
- `GET /{owner}/{name}/user/list`, `PUT /{owner}/{name}/user/{username}/add?db_role=`, `DELETE /{owner}/{name}/user/{username}/remove` — the owner's role cannot be changed or removed

**Server**: `/admin/...`

- `POST /backup` — back up this node (`AdminBackup`: size, time, unavailable dbs): every database, the server database and the cluster log, copied into `<data_dir>_stage` and switched to `<data_dir>_bak` (via `<data_dir>_old`), one backup kept; the log is not pruned while it runs; 503 while another backup runs. Not forwarded. Restore: stop the node and swap `<data_dir>` with `<data_dir>_bak`; for a whole cluster restore one node and start the others empty. The data dir must be a subdirectory of the persistent volume so its siblings persist
- `POST /optimize` — optimize the server database and retry the pending journal records of this node. Not forwarded
- `POST /shutdown` — shutdown server
- `POST /set_log_level?new_level={level}` — set log level
- `GET /status` — server status and metrics (`AdminStatus`), including this node's `cluster_term`, `cluster_role` (`follower`, `pre-candidate`, `candidate` or `leader`), `cluster_leader` (address, empty without a leader) and `cluster_vote` (the last vote request it answered, with the reason of a refusal). Not forwarded

### User (`/api/v1/user/...`) — requires user token

- `POST /login` — authenticate, returns token string
- `POST /logout` — logout current session
- `POST /logout?session=others|all|{id}` — logout other/all/specific sessions
- `PUT /change_password` — change own password
- `GET /status` — own status and sessions (`UserStatus`)
- `GET|PUT|DELETE /home_dashboard` — the user's home dashboard (`PUT ?owner=&name=`)

### Database (`/api/v1/db/{owner}/{db}/...`) — requires user token + role

Same structure as admin database routes but scoped by ownership and roles (`copy` and `rename` take only `?new_db=`, ownership transfer is admin-only):

- **Read** role: `exec`, `audit`
- **Write** role: `exec_mut` + everything Read can do
- **Admin** role: all operations including `backup`, `restore`, `convert`, `optimize`, `audit/trim`, user management

Db and user names are file names under the data dir: no empty name, leading `.`, `/`, `\`, `:` or NUL; dbs also not `audit`/`backups`, users not `agdb_server.agdb`/`agdb_server.log`/`agdb_server.journal` (any case). A bad db name is 467, a bad user name 400.

### Dashboard (`/api/v1/dashboard/...`) — requires user token + role

The `config` is an opaque JSON string (max 256 KB) owned by agdb Studio. Names: `[A-Za-z0-9_.-]{1,64}`, no leading `.`. Dashboards are shared with users by DB-style roles (the owner is admin). A public dashboard can be read by every user; for others a dashboard without a role is not found (404).

- `GET /list` — dashboards the user has a role on plus public ones (`Vec<DashboardSummary>`; `member` is false for public ones without a role)
- `GET /{owner}/{name}` — dashboard with config and the user's role (`Dashboard`)
- `POST /{owner}/{name}/add` — create own dashboard (body: `DashboardConfig`; 409 if it exists)
- `PUT /{owner}/{name}/save` — replace the config (write role)
- `POST /{owner}/{name}/rename?new_name={new_name}` — rename (owner only; 409 if the target exists)
- `DELETE /{owner}/{name}/remove` — remove (owner only)
- `PUT /{owner}/{name}/public?public={bool}` — make public or private (owner only; private drops it as the home of users without a role)
- `GET /{owner}/{name}/user/list` — users and roles (role holders only)
- `PUT /{owner}/{name}/user/{username}/add?db_role={role}` — add or change a user (admin role; not the owner)
- `DELETE /{owner}/{name}/user/{username}/remove` — remove a user (admin role, or the user leaving; not the owner)

The home dashboard (start page in Studio) is per user: `GET|PUT|DELETE /api/v1/user/home_dashboard` (`PUT` takes `?owner=&name=`).

### Cluster (`/api/v1/cluster/...`) — propagates across nodes

- `POST /user/login` — cluster-wide login
- `POST /user/logout` — cluster-wide logout (supports `?session=` variants)
- `POST /admin/user/{username}/logout` — admin logout across cluster
- `POST /admin/user/logout_all` — logout all users across cluster
- `GET /status` — cluster node statuses (`Vec<ClusterStatus>`)

### Health

- `GET /api/v1/status` — health check, no auth required

## Rust client SDK (`agdb_api::AgdbApi`)

The client wraps all API endpoints as typed async methods. Key patterns:

```rs
use agdb_api::{AgdbApi, ReqwestClient, DbKind};
use agdb::QueryBuilder;

// Connect
let mut client = AgdbApi::new(ReqwestClient::new(), "localhost:3000");

// Authenticate
client.user_login("admin", "admin").await?;

// Create database
client.db_add("owner", "my_db", DbKind::Mapped).await?;

// Execute queries (immutable)
let queries = vec![
    QueryBuilder::search().from("root").query().into(),
];
let (status, results) = client.db_exec("owner", "my_db", &queries).await?;

// Execute queries (mutable)
let queries = vec![
    QueryBuilder::insert().nodes().aliases(["root"]).query().into(),
    QueryBuilder::insert().nodes().count(5).query().into(),
];
let (status, results) = client.db_exec_mut("owner", "my_db", &queries).await?;

// List databases
let (status, dbs) = client.db_list().await?;
```

`exec`/`exec_mut` batches and their results travel in agdb's binary serialization (`agdb_api::BINARY_CONTENT_TYPE`, `application/vnd.agdb.api.v1`); the server answers in the encoding of the request and still accepts JSON. Against an older server (415) `ReqwestClient` falls back to JSON until the server is unreachable or answers 502–504.

### Method naming convention

Methods follow the pattern `{family}_{resource}_{action}`:

- `admin_db_add`, `admin_db_exec_mut`, `admin_user_add`
- `db_add`, `db_exec`, `db_exec_mut`, `db_backup`, `db_restore`
- `cluster_user_login`, `cluster_status`
- `user_login`, `user_logout`, `user_status`

### Authentication flow

1. Call `user_login("user", "pass")` — token is stored automatically in `client.token`.
2. Subsequent requests include the token as `Authorization: Bearer <token>`.
3. Token expires after `token_expiry_seconds` (server config). Re-login on 401.
4. For cluster-wide sessions, use `cluster_user_login` instead.

## Best practices for agentic query construction

When building queries programmatically (e.g. from an AI agent or automation):

### DO: Use the Rust client SDK

Always use `agdb_api::AgdbApi` with `QueryBuilder`. Never construct raw JSON for queries — the query format has nested enums and conditions that are extremely error-prone to build manually.

### DO: Use typed queries

```rs
#[derive(Debug, agdb::DbType)]
struct User {
    username: String,
    email: String,
}

// Insert typed data
let users = vec![User { username: "alice".into(), email: "alice@ex.com".into() }];
let result = client.db_exec_mut("owner", "db", &[
    QueryBuilder::insert().nodes().values(&users).query().into(),
]).await?;

// Query typed data back
let result = client.db_exec("owner", "db", &[
    QueryBuilder::select()
        .elements::<User>()
        .search()
        .from("users")
        .where_().key("username").value("alice")
        .query()
        .into(),
]).await?;
let users: Vec<User> = result.1[0].clone().try_into()?;
```

### DO: Batch queries in a single exec call

Multiple queries in one `exec_mut` call run atomically:

```rs
let queries = vec![
    QueryBuilder::insert().nodes().aliases(["users"]).query().into(),
    QueryBuilder::insert().nodes().values(&users).query().into(),
    // Use result of query [0] to link edges
];
let results = client.db_exec_mut("owner", "db", &queries).await?.1;
// results[0] = alias node, results[1] = user nodes
```

### DO: Use indexes for frequently queried keys

```rs
// Create index (once)
client.db_exec_mut("owner", "db", &[
    QueryBuilder::insert().index("username").query().into(),
]).await?;

// Fast lookup via index
client.db_exec("owner", "db", &[
    QueryBuilder::select()
        .elements::<User>()
        .search()
        .index("username")
        .value("alice")
        .query()
        .into(),
]).await?;
```

### DON'T: Use curl with raw JSON

The query serialization format is complex and undocumented for direct JSON construction. Queries contain deeply nested enums (`QueryType`, `QueryCondition`, `Comparison`, etc.) that are practically impossible to construct correctly by hand. Always use the typed builders.

### DON'T: Forget `.query()` at the end of builder chains

Every builder chain must be terminated with `.query()` and then `.into()` for batch execution.

### DON'T: Mix up `exec` and `exec_mut`

- `exec` is for `select` and `search` queries only.
- `exec_mut` is for `insert` and `remove` queries.
- Using the wrong one will result in a compile error (Rust) or a runtime 403 error (API).
