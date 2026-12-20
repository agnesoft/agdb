# description

The `agci` utility drives the CI (see [ci](#ci)) and helps automate the release process. Without arguments it determines the current version from the latest `v*` git tag and the new one from the repository root (the root `Cargo.toml` `[workspace.package].version`), updates the versions in the manifests that have the current one (e.g. `package.json` and `pyproject.toml` files) and runs the `regenerate` hooks of the projects in dependency order (after `pnpm install --frozen-lockfile` if a pnpm project has one). The server hook at `agdb_server/regenerate.sh` writes the OpenAPI specification.

- agdb
- agdb_derive
- agdb_api
- @agnesoft/agdb_api

# usage

NOTE: Requires Rust toolchain and `pnpm` to be installed. It is recommended to use [`rustup`](https://www.rust-lang.org/tools/install) to get Rust and [NodeJS](https://nodejs.org/en) to get `npm` with which you can install the pnpm: `npm i -g pnpm`.

```
cargo run --release -p agci
```

# release

In order to release a new version of the packages in the repository:

1. Create an issue for the new release, e.g. `[ci] Release 1.2.3`.

2. Create a branch for the issue, e.g. `999-ci-release-1-2-3`.

3. Update the version in the root `Cargo.toml` (the `[workspace.package].version` value).

4. Run `agci` (NOTE: the pull request pipeline contains a validation that will fail if `Cargo.toml` changed but generated packages/artifacts do not match it, i.e. `agci` was not run.)

```
cargo run --release -p agci
```

5. Commit the result.

6. Open a pull request from the release branch to `main`.

7. After merge the release will happen automatically.

# ci

The `agdb` workflow checks only the projects affected by a pull request:

1. `agci affected --base origin/main` compares the fingerprint of each project at the merge base and at HEAD. A fingerprint is a hash of the project's `agci.toml` entry, the git objects of its files (the longest matching project directory owns a file), of its `dependencies` paths and of the files affecting all projects of its kind, together with the same of every project it transitively depends on. A project whose fingerprint differs is affected. The jobs of the affected projects are the matrix.
2. Each job runs `agci check -p <project>...` which runs the checks the projects declare. A check fails if it modifies, creates or deletes files that are not ignored (e.g. outdated `openapi.json` or generated clients), the error lists them. A job checks one project, or all affected projects of a `group` one after another (every project is checked, the failing ones are listed at the end). A project's checks stop at the first failure, the rest are skipped. The results (check, passed/failed/skipped/proven, time) are printed at the end. Locally the output of a check is printed only if it fails, so a successful run prints just the results. On GitHub Actions the output is streamed, each check is a collapsible log group, a failure is an error annotation and the results are a table in the job summary.
3. The `ci` job aggregates the results, it is the only one to require in the branch protection.

The same commands work locally, on Linux and Windows: `cargo run -p agci -- check` runs the checks of the projects affected by the uncommitted changes or, in a clean worktree, by the commits since the merge base with `origin/main` (fetched first, the local one if that fails). It checks only the projects whose `os` includes the current system, and says so when no project is affected. `-p <project>` (repeatable) checks only the given projects, regardless of their `os`.

A check that passes gets a proof, locally and in the pipeline: an empty file in `.git/agci/proofs` (shared by the worktrees, never committed) named `<project>-<check>-<os>-<hash>`. The hash is of the project's fingerprint and the check's steps (commands, arguments, environment), so a proof stops matching when the project, one of its dependencies or the check itself changes. `check` skips a proven check and reports it as `proven`, `--force` reruns it. A check must therefore build what it needs itself rather than rely on an earlier check (cargo does, pnpm scripts through turbo's `dependsOn`, e.g. `test:functional` on `build`). The setup of the project's kind (`pnpm install`) is not a check, it runs before the first check that runs. A proof is refreshed when it is used, those not used for 7 days (`max_age_days` in the `[proofs]` section of `agci.toml`) are removed at the start of `check`. `agci check --clean` removes all of them. The installed toolchains are not part of the hash, they are kept evergreen (latest stable); what the repository pins is, e.g. pnpm (`packageManager` in the root `package.json`) and turbo (the lock file).

The fingerprint of a project is a hash of the git object ids and paths of its files, of its `dependencies` paths and of the files affecting all projects of its kind (e.g. `Cargo.lock`), and of its effective `agci.toml` entry, together with the same of every project it transitively depends on. Uncommitted files get the object ids they get when committed (`git hash-object`), so committing a proven change keeps its proofs. agci itself is not part of it, only the steps of its checks.

In the pipeline each check job restores the proofs of the earlier runs of the pull request from the actions cache (the latest `agci-proofs-<job>-<os>-*` entry), so `agci check` skips the checks proven there, and saves them back with the new ones, also when a check failed: a re-run checks only what did not pass. A job whose checks all passed or were proven also saves its evidence, an empty cache entry keyed by the OS, the job and the fingerprints of its projects. `agci config` drops the jobs whose evidence the pull request already has before they start, so re-runs and pushes that change only some projects start only those jobs. The evidence summarizes the proofs by the fingerprints alone, so a change of the steps of agci's checks reruns them only in the jobs that start anyway. Proofs and evidence are scoped to the pull request; when they are evicted the checks run again.

A push to main checks nothing (that happened in the pull request), it only releases via `agci release --projects <affected since before>` (`--base <before>` locally):

1. The `release:dev` hooks of the projects affected by the push, with `AGCI_VERSION=dev` (the studio package on the `dev` GitHub release and the `agnesoft/agdb:dev` image).
2. A release when there is no `v<version>` tag for the root `Cargo.toml` version, all projects in dependency order (`AGCI_VERSION=<version>`): their packages are published (crates with `cargo publish`, npm packages built if they have a `build` script, then `pnpm publish --provenance`, Python packages with `uv build` and `uv publish` to PyPI via trusted publishing with required PEP 740 publish attestations for the wheel and source distribution), then the `release` hook runs. The GitHub release with the tag comes last, so re-running a failed release retries it; packages whose version is already in the registry are skipped, hooks should tolerate re-runs.

What is released follows from the manifests: a crate unless its `Cargo.toml` has `publish = false`, a `package.json` unless it is `"private": true`, to PyPI instead of npm with a `pyproject.toml` next to it (its `[project]` name and version). Hooks are optional scripts of the project: pnpm `release`/`release:dev`/`regenerate` package.json scripts (turbo tasks), cargo and shell `release.sh`/`release_dev.sh`/`regenerate.sh` (or `.ps1`).

`--plan` prints the steps without running them.

`agci roundtrip <package>...` checks the agsource IR the clients are generated from, without building anything: every item of the packages' library and test targets (cfg evaluated for the host with all features) is printed as Rust from its IR and compared to the item as written (`agsource::codegen::compare`). It fails if an item differs or has a construct the IR does not have. agci's `run` check runs it for agdb and agdb_api.

`agci generate [--dump <dir>]` lowers the agdb query builder for the API clients (`agsource::codegen::lower`) and runs the passes over it, dumping the module after loading and after each pass as `NN_<pass>.rs.txt` (by default to `target/agci/generate`). It writes the TS builder `agdb_api/typescript/src/query_builder.ts` and, translated from the Rust tests `agdb/tests/query_builder_test.rs` (each asserts the query a builder chain makes), its vitest suite `agdb_api/typescript/tests/query_builder.test.ts`. It fails if a used function or a test has a construct the lowering does not handle or without a TS form. agci's `run` check runs it, so the generated files are up to date.

The first job (`bootstrap`, Linux and Windows) provides the binary of each OS to the others as the `agci-<os>` artifact. The latest cached binary decides whether it is outdated (`agci bootstrap --check`): its fingerprint, the git objects of its sources (agci, the projects it depends on and the root Rust files), differs from the current one, or it fails to load the projects (e.g. configuration it does not know yet) or the check itself fails (e.g. a binary older than the command). Only then, or without any cached binary, agci is built from the sources (`cargo run -r -p agci -- bootstrap <dir>`) and cached. The `config` job is then `agci config`: it writes the job outputs for the GitHub event. Only the `config` job clones the full history (the base and the tags), the others are shallow and look up tags on `origin`.

## projects

Projects are detected from the manifests, their kind is the tool driving them: every Cargo workspace member (`cargo`) and `package.json` (`pnpm`, except the root one) that is not nested in a project of the same kind is a project. A nested one is folded into the nearest enclosing project of the same kind (e.g. all `agdb_studio/**` packages form the `agdb_studio` project). Projects are identified by their directory.

The configuration is one optional file, `agci.toml` in the repository root, holding only the deviations from the conventions. `[defaults.cargo]`, `[defaults.pnpm]` and `[defaults.shell]` apply to every project of the kind, `[projects."<dir>"]` overrides them field by field. Without them the default checks are:

- cargo: `format`, `lint`, `doc` (crates with a library only), `examples` (crates with example targets only, runs the tests in the examples), `bench` (crates with bench targets only, runs each once), `coverage`.
- pnpm: the tasks of the root `package.json` `check` script (`turbo run <task>...`, in that order), otherwise `format:check`, `build`, `lint:check`, `type-check`, `test`, `test:functional`.
- shell: `format`, `lint`, `build`, `test`.

A check that is not built in is a script: a pnpm package.json script, or for cargo and shell projects the `<name>.sh` (bash) or `<name>.ps1` (PowerShell, preferred on Windows) file in the project directory, `:` is `_` in the file name. A `run.sh`/`run.ps1` of a cargo or shell project is its last check (`run`) unless its `checks` place it. Default checks run only if the project can run them, its own `checks` must all exist. An entry makes a nested manifest its own project, and an entry for a directory without a manifest is a shell project. agci metadata left in a manifest is an error.

Dependencies come from the manifests (Cargo path dependencies, `workspace:`/`file:` package.json dependencies) and `dependencies` in `agci.toml`. Changes to the root `Cargo.toml`/`Cargo.lock` affect all cargo projects, changes to the root `package.json`, `pnpm-lock.yaml`, `pnpm-workspace.yaml` or `turbo.json` affect all pnpm projects and changes to `.github/workflows/agdb.yaml` affect everything. A change of `agci.toml` affects only the projects whose effective configuration (entry over defaults) changes, and their dependents; formatting and comments affect nothing. `agci projects` lists the projects with their dependencies and checks.

| field                  | applies to | description                                                                                                                                                                                                                                                                                                       |
| ---------------------- | ---------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `checks`               | all        | cargo: any of `format`, `lint`, `testcheck`, `doc`, `examples`, `bench`, `coverage` (always run in this order, all with `--all-features`), then scripts in the given order. pnpm: package.json scripts, run in the given order via turbo over all packages of the project. shell: scripts run in the given order. |
| `dependencies`         | all        | Additional dependencies: project directories (transitive) or repository paths.                                                                                                                                                                                                                                    |
| `os`                   | all        | `linux` (default) and/or `windows`.                                                                                                                                                                                                                                                                               |
| `add_toolchains`       | all        | Toolchains installed besides the kind's own (cargo: `rust`, pnpm: `node`): `rust`, `node`, `php`, `python` (uv), `coverage` (cargo llvm-cov).                                                                                                                                                                     |
| `group`                | all        | Check together with the other projects of the group in one job per OS (toolchains of all of them). Cheap projects only, where the job setup dominates; keep coverage projects separate.                                                                                                                           |
| `coverage`             | cargo      | `false`: the `coverage` check only runs the tests (and is named `test`). By default it runs them under `cargo llvm-cov` requiring all lines, regions and functions covered, counting only the project's own sources.                                                                                              |
| `coverage_with`        | cargo      | Other packages whose sources count in the coverage of the project and whose tests run with it (`cargo llvm-cov -p <project> -p <package>`), e.g. the proc-macro crate of a library that cannot be tested on its own.                                                                                              |
| `feature_combinations` | cargo      | Also lint the library (if the crate has one) and all targets with `--no-default-features --features <combination>` for each entry.                                                                                                                                                                                |

```toml
[projects."libs/platform"]
os = ["linux", "windows"]
checks = ["format", "lint", "testcheck", "doc", "examples", "bench", "coverage"]
coverage = true
feature_combinations = ["", "fs", "fs,process"]
```
