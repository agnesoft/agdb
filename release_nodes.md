# agdb 0.18 release notes

0.18.0 is a possibly the last major release before 1.0 with all planned features finished and in place. It brings a new storage format and new client libraries, and it
reworks the cluster. Opening a 0.17 database upgrades it automatically, and the upgrade cannot be
undone. **Back up all databases first**, both embedded and server ones (see
[Migration](#migration)).

## Highlights

- **Generated clients with tests and a new Python client.** The TypeScript, PHP and Python clients and their
  query builders and tests are generated from the Rust `agdb_api` and its tests. All of them share the same methods, types,
  errors and type-checked routes. The Python client is new: package `agdb_api`, Python 3.11 or newer,
  no dependencies.
- **Reworked storage.** The file format is new. Reads run concurrently on snapshots while one writer
  commits. All `Db` methods take `&self`, so a database can be shared through an `Arc`. Queries are
  faster, large data sets are supported, and transactions are bounded by memory and storage limits.
  Storage failures come back as errors, and older files are converted when they are opened.
- **Reworked cluster and Raft protocol, for resilience and performance:**
  - A leader that stalls on a network or disk hands its leadership over.
  - Elections can no longer get stuck.
  - A node with a broken state recovers on its own.
  - Snapshots stream and resume where they stopped.
  - Independent writes run concurrently.
  - Every outcome has its own status code, so a client knows when a retry is safe.
- **agdb_studio is finished and in 3D.** It is a web GUI built into the server (the `studio`
  feature, included in the official Docker image). Its pages are:
  - databases;
  - queries, with results as tables or as a interactive 3D graph explorer;
  - dashboards: shared, public and a home dashboard;
  - admin: server status, users, and all databases and dashboards;
  - cluster nodes;
  - export and print, keyboard shortcuts and accessibility.
- **Labels and new queries.** Labels are keys without a value (`DbValue::None`). Edge counts can be
  selected for the whole database.
- **Server operations.** New endpoints back up and optimize a node, and trim the audit. A disk-space
  guard answers 507, and `/admin/status` reports more.
- **agdb_memory.** This new crate stores long-term graph memory for AI agents, as a Rust library or as
  an MCP server (`agdb_memory_mcp`).

## Breaking changes

### Rust: `agdb`

- **The `derive` and `api` features are removed.** The derives are always available, so remove
  `features = ["derive"]`, `"api"` and any `default-features = false` workaround. The exports that
  `api` provided are gone: `type_def`, the `TypeDef`/`fn_def`/`impl_def`/... macros, and the
  query-builder step types (`Insert`, `SelectValues`, `Where`, ...). Keep using `QueryBuilder` chains
  without naming the step types.
- **New variants in public enums** break exhaustive `match`es:
  - `DbValue::None` (a label);
  - `QueryIds::One` (a single id; `From<T>` for a single id produces it, and `One(x) != Ids([x])`);
  - `DbErrorType::StorageFull`;
  - `SyncMode::Strict`;
  - `QueryType::SelectAllEdgeCount` (with `serde`/`openapi`).
- **`DbError` is boxed.**
  - Fields still read through `Deref` (`e.ty`, `e.description`).
  - It can no longer be built as a struct literal: use its constructors.
  - `into_details()` takes the details out.
  - `cause` is `Option<DbError>`.
- **`DbType::from_db_element` takes the `DbElement` by value.** Hand-written impls need the new
  signature; derived types are unaffected.
- **Custom `Query`/`QueryMut` impls:** `process` takes `&Transaction` / `&mut TransactionMut`
  instead of `&DbImpl` / `&mut DbImpl`.
- **`Db`:**
  - `shrink_to_fit()` is removed: use `optimize_storage()`.
  - `filename()` returns `String`.
  - `transaction` requires `E: From<DbError>`, as `transaction_mut` already did.

### Rust client: `agdb_api`

- **The `api` and `test_server` features are removed**, together with the `TestServer` helper.
- Uses **binary protocol** in Rust for smaller size and efficiency; **JSON** in other languages.
- **`HttpClient`:**
  - It is `Send + Sync`.
  - Its methods return `impl Future + Send` and take the token as `Option<&str>`.
  - `exec` (the binary query transport) is a required method.
- **`AgdbApiClient` is removed:** use `AgdbApi<T: HttpClient>`.
- **`AgdbApiError`:**
  - It is now `{ kind, status: Option<u16>, description }`.
  - `status` is `None` when no response arrived.
  - `kind` is one of `request`, `connect`, `transport`, `status` and `decode`.
  - Use `is_retryable()` and `outcome_unknown()` instead of matching status codes.
- **`db_optimize_shrink_to_fit` and `admin_db_optimize_shrink_to_fit` are removed:** use
  `db_optimize`.

### TypeScript and PHP clients

Both clients are replaced by generated ones and are not source compatible with 0.17:

- **TypeScript:**
  - Create the client with `AgdbApi.new(new FetchClient(), address)` instead of
    `await AgdbApi.client(address)` (axios).
  - Methods take one object, e.g. `db_exec_mut({ owner, db, queries })`.
  - Methods return the status, or a `[status, value]` tuple, instead of an axios response with
    `.data`.
  - The method names follow the Rust client, e.g. `login` is now `user_login`.
  - Results keep their typed values (`{ I64: 1 }`), and `convertToNativeValue` is removed.
- **PHP:**
  - The openapi-generator/Guzzle client (`Agnesoft\AgdbApi\Api\AgdbApi`, `Model\*`,
    `Configuration`) is replaced by `Agnesoft\AgdbApi\AgdbApi::new(new CurlClient(), address)`.
  - Methods use snake_case names with plain arguments, e.g. `user_login("admin", "admin")`, and the
    client keeps the token.
  - It needs PHP 8.1 or newer, with no Guzzle dependency.
- **Both:**
  - `HttpClient` is an interface that the bundled clients implement. A custom client must
    `implements` it.
  - They carry the same model changes as Rust: `QueryIds.One`, labels, and `AgdbApiError` with
    `kind`, an optional `status`, `is_retryable()` and `outcome_unknown()`.
  - The TypeScript `AgdbApiError` constructor is `(kind, status, description)`. Use
    `AgdbApiError.new(kind, description)` or `AgdbApiError.with_status(status, description)`.

### Server

- **Command line:**
  - `agdb_server` accepts only `-h`/`--help` and `-V`/`--version`.
  - Any other argument exits with code 2 (0.17 ignored arguments).
- **Configuration:** the server refuses to start when:
  - `cluster_term_timeout_ms` < `cluster_heartbeat_timeout_ms` + `cluster_rpc_timeout_ms`;
  - `cluster_hold_timeout_ms` < `cluster_term_timeout_ms`;
  - `cluster_max_log_bytes` or `cluster_max_pending_bytes` < `cluster_max_append_size`;
  - in a cluster, `request_body_limit` < `cluster_max_append_size` + 64 KiB.
- **A second `agdb_server` on the same `data_dir` refuses to start**, because the directory is
  locked by `.agdb_server.lock`.
- **The `shrink_to_fit` query parameter of `db optimize` is removed.** It is ignored when sent.

## Behaviour changes

### agdb

- **Converting a 0.17 database renumbers its ids.** Nodes and edges are numbered from 1, in id order.
  Ids change only where elements had been removed. See [Migration](#migration).
- **Select keys** returns every key with the value `DbValue::None` (it used to be `I64(0)`).
- **Numbers compare by value across types** in conditions and index search, so `5 == 5.0`.
  `order_by` and `DbValue ==` still tell the types apart: every `I64` sorts before every `F64`. As a
  result, a condition says `4.5 < 5` while the sort puts `5` first. `to_f64()` accepts integers up to
  2^53 (0.17 accepted only the 32-bit range).
- **Inserting the same key twice in one element** keeps the last value, at the position of the
  key's first occurrence.
- **Transactions:**
  - A panic inside `transaction_mut`/`exec_mut` rolls the transaction back, and the database stays
    usable.
  - A rollback that cannot restore the data, e.g. on a full disk, fails with `Poisoned` and its
    cause. The next transaction recovers the database once the storage works again.
  - Once a query of a mutable transaction fails, that transaction can no longer run queries or
    commit.

### Server

- **Status codes:**

  | Code | Meaning                                                                                                                                  | 0.17                           |
  | ---- | ---------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------ |
  | 503  | Not executed, safe to retry: no leader, a leadership handover, a stalled leader, a node shutting down, or a database that is unavailable | also used for unknown outcomes |
  | 520  | Unknown outcome: the request may or may not have been executed (a timeout after 50 s, a lost leadership, or a failed forward)            | 503                            |
  | 521  | Committed, but its result is lost on this node; the data shows the outcome once applied                                                  | —                              |
  | 471  | Storage error                                                                                                                            | 470 or 500                     |
  | 507  | Insufficient storage                                                                                                                     | 470 or 500                     |
  | 413  | The request is larger than one cluster append                                                                                            | —                              |
  | 401  | The token of a deleted user                                                                                                              | 404 or 500                     |
  | 404  | A role that no longer exists                                                                                                             | panic or 500                   |

- **Disk space:**
  - The leader refuses writes with 507 before they start when less than 64 MiB, plus what the action
    copies, would remain.
  - The actions that copy data are backup, copy, convert, optimize, restore and rollback.
  - Reads and actions that free space are exempt.
  - A write that hits `ENOSPC` or a quota part-way through is a 507 as well.
- **Authentication:**
  - The token is checked before the request body is read.
  - A follower forwards a token it does not know yet to the leader, so a token issued by another
    node works at once.
- **Leadership:**
  - A leader whose log writes stall for 2× `cluster_term_timeout_ms` answers 503 and hands its
    leadership over.
  - The first node in the `cluster` list is the preferred leader. It takes the leadership back after
    keeping up for 60 s.
  - A stopping leader hands over first.
- **Broken node state:**
  - A node that cannot open its server database or its cluster log moves its data directory to
    `{data_dir}/.agdb_server.broken/<unix seconds>`.
  - It then sits out twice the longest election delay, starts empty and receives a full snapshot.
- **A database whose files cannot be opened** stays listed and answers 503 `db unavailable`.
- **Memory databases:** `db add` of a memory database that has a backup loads the backup.
- **Logging:**
  - Role and vote changes are logged at INFO, and a node with no leader warns every 10 s.
  - Storage errors are logged at ERROR with their full cause chain, while the client gets a short
    message.
  - The conversion of each database is logged at INFO, and each inconsistency it fixed at WARN.

### Clients

- **`ReqwestClient`:**
  - It has a 10 s connect timeout and TCP keep-alive. There is no request or read timeout: wrap calls
    in `tokio::time::timeout` or pass your own client to `with_client`.
  - It does not follow redirects, so an `http://` address that redirects to `https://` fails. Use
    the `https://` address.
  - `with_retries(retries, delay)` is opt-in. It retries only on a connection error or a 503, and
    doubles the delay each time.
- **Bundled TypeScript, PHP and Python clients:** they do not follow redirects, and a response body
  that is not JSON is a `decode` error. They use the JSON transport; only the Rust client uses the
  binary one.
- **Addresses:**
  - `http://` is prepended only when the address has no `http://` or `https://` scheme, in any
    letter case.
  - Trailing slashes are dropped.
  - Database, user and dashboard names are percent-encoded in URLs.

## Migration

**The upgrade is automatic and one-way.** A 0.17 database, whether embedded, a server database, a
backup or the server's own database, is converted to the new format the first time 0.18 opens it.
After that, 0.17 can no longer open it. **Back up every database, and the whole server data
directory of every node, before the first start of 0.18.**

| From               | To                | Works?                                                                           |
| ------------------ | ----------------- | -------------------------------------------------------------------------------- |
| 0.17 client        | 0.18 server       | Yes, except results that contain `DbValue::None`: labels and select keys results |
| 0.18 client        | 0.17 server       | No: single-id queries are sent as `QueryIds::One`. Upgrade the servers first     |
| 0.17 cluster node  | 0.18 cluster node | No: upgrade all nodes of a cluster together                                      |
| 0.17 database file | 0.18              | Converted on open, one-way. `Db::restore` refuses a 0.17 file                    |
| 0.18 database file | 0.17              | No                                                                               |

### Embedded (`agdb`)

1. **Back up** every database file and its WAL (`.<name>` next to it) while the application is
   stopped.
2. **Make room.** The conversion writes `<name>.rebuild` next to the file and then swaps it in, so
   it needs free space for a copy of the database.
3. **Ids:** any `DbId` kept outside the database, or stored as a value, is invalid after the
   conversion if elements had been removed. Find elements by alias instead, or resolve the ids
   again. `db.migration()` reports the conversion (`from`, `to`, and the `fixed` inconsistencies).
4. **`Db::restore` refuses a 0.17 file.** Open the file once with `Db::new` to convert it first.
5. **Code:**
   - Drop the `derive`/`api` features.
   - Add `DbValue::None`, `QueryIds::One`, `DbErrorType::StorageFull` and `SyncMode::Strict` arms.
   - Adapt `DbError` use.
   - Change `from_db_element` to take the element by value.
   - Replace `shrink_to_fit` with `optimize_storage`.

### Server and cluster

1. **Back up** the `data_dir` of every node.
2. **Make room.** Each database is converted when first opened and needs space for a copy of
   itself.
3. **Quiesce the cluster.** The 0.17 cluster log is discarded at the first start of 0.18, so any
   entry a node has not applied yet is lost.
   - Stop the writes.
   - Check that `/api/v1/cluster/status` shows the same `executed_index` and no `resync` on every
     node.
   - Then stop all nodes, upgrade all of them, and start them. Mixed 0.17/0.18 clusters are not
     supported.
4. **Upgrade servers before clients.** 0.17 clients keep working, except with labels and select keys
   results.
5. **Configuration:**
   - Check the startup rules under [Breaking changes: Server](#server).
   - List first the node that should lead.
   - New optional keys: `cluster_rpc_timeout_ms`, `cluster_hold_timeout_ms`,
     `cluster_max_parallel_logs`, `cluster_max_log_bytes`, `cluster_max_pending_bytes`,
     `cluster_min_throughput`, `overlay_limit` and `memory_limit`.
   - The default `cluster_max_chunk_size` is now 4 MiB. An existing config file keeps its value.
6. **Proxies between the nodes:**
   - Allow request bodies of `cluster_max_append_size` + 64 KiB.
   - Allow streamed responses of `GET /api/v1/cluster/snapshot/{id}`.
   - Disable request buffering, e.g. `proxy-request-buffering: off` on ingress-nginx.
7. **Command line:** pass no arguments to `agdb_server`.
8. **Monitoring:**
   - Alert on 507, 520 and 521, and on a growing `lost_audit_entries` or
     `failed_snapshot_installs` in `/admin/status`.
   - Remove old `.agdb_server.broken/*` directories once they are investigated.
9. **Clients:** port TypeScript and PHP code to the generated clients, and custom `HttpClient`s to
   the new interface.

## New features and fixes

### agdb

- **Concurrent access:**
  - Reads run on snapshots without waiting for the writer, and writes are serialized.
  - Every `Db` method takes `&self`.
  - A transaction can carry a stamp that is committed with it (`stamp`/`set_stamp`).
- **`StorageConfig`** (`storage_config()`/`set_storage_config()`):
  - `sync_mode`: `none`, `commit`, or the new `strict`, which also makes the last commit survive a
    crash.
  - `overlay_limit`: a large transaction writes ahead to the file instead of holding everything in
    memory.
  - `memory_limit`: memory and memory-mapped databases fail with `StorageFull` past it.
- **Labels:** keys without a value, `DbKeyValue::from("key")`, searchable by key in conditions.
- **Queries:**
  - `select().edge_count()` for the whole database.
  - `order_by` is bounded by `limit`.
  - Path search is better.
  - Index search with a limit stops early.
  - Alias lookups, conditions and removals are faster.
- **Conversion and repair:** older files are converted with their inconsistencies fixed and
  reported. `optimize_storage()` rebuilds the file and keeps the ids.
- **Errors:** storage errors are surfaced from failed transactions.
- **Derive:**
  - It also emits `TryFrom<DbElement>`.
  - `Option` fields with `flatten` now compile.
  - Elements are read in a single pass.

### agdb_api

- **Rust client:**
  - Binary query transport.
  - Opt-in retries.
  - `is_retryable()`/`outcome_unknown()`.
  - Methods for all new endpoints.
- **TypeScript, PHP and Python:**
  - Generated from the Rust client, with routes checked against the server.
  - Generic `T` in the query builders, for your own types.
  - The new Python client.

### Server

- **New endpoints:**
  - `POST /admin/backup` backs up the node to `<data_dir>_bak` for disaster recovery.
  - `POST /admin/optimize` optimizes the node's server database and cluster log.
  - `POST /db/{owner}/{db}/audit/trim?keep_days=N`, and its admin variant.
  - Dashboards (`/dashboard/*` and `/admin/dashboard/*`), and the user's home dashboard.
- **`/admin/status`:**
  - New fields: `cluster_term`, `cluster_role`, `cluster_leader`, `cluster_vote`,
    `lost_audit_entries` and `failed_snapshot_installs`.
  - It is served locally even while the node is repairing.
- **Cluster:**
  - Independent writes run concurrently (`cluster_max_parallel_logs`).
  - Snapshots stream and resume.
  - Appends shrink on slow links and grow back.
  - Cluster messages are compressed.
  - Resyncs are hardened.
  - Changes of database files are journaled and recovered after a crash.
- **CLI and startup:** `--help`/`--version`, and startup errors name the file that failed.
- **Other:** faster logging, and per-day audit files (0.17 audit logs are converted).

### Studio

- Dashboards with widgets and charts: shared, public, and a home dashboard.
- Graph exploration with gradient and distance coloring, size rules and selection.
- Compact results in widgets.
- Export and print.
- Admin pages for status, users, databases and dashboards, plus a cluster view.
- Keyboard shortcuts, accessibility, and resilience to server errors.
- Built on the generated TypeScript client.

### agdb_memory (new)

- Long-term graph memory for AI agents, holding entities, facts, conversations and messages in a
  single agdb file.
- Usable as a Rust library or as an MCP server (`agdb_memory_mcp`, feature `mcp`).
