<p align="center">
    <a href="https://github.com/agnesoft/agdb/tree/main/agplatform"><img width="300" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo"></a>
</p>
<h1 align="center">
    agplatform
</h1>
<h3 align="center">
    Env, clock, fs, process and HTTP you can test.
</h3>

<p align="center">
    <a href="https://github.com/agnesoft/agdb/blob/main/LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="license"></a>
    <a href="https://crates.io/crates/agplatform"><img src="https://img.shields.io/crates/v/agplatform" alt="Crates.io"></a>
    <a href="https://docs.rs/agplatform/latest/agplatform/"><img src="https://docs.rs/agplatform/badge.svg" alt="docs.rs"></a>
    <a href="https://github.com/agnesoft/agdb/actions/workflows/agdb.yaml"><img src="https://github.com/agnesoft/agdb/actions/workflows/agdb.yaml/badge.svg" alt="ci"></a>
</p>

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Agnesoft Platform

<p align="center">
    <a href="#at-a-glance">Quickstart</a> | <a href="#cheat-sheet">CHEAT SHEET</a> | <a href="https://github.com/agnesoft/agdb/tree/main/agplatform/examples">Examples</a> | <a href="https://docs.rs/agplatform/latest/agplatform/">API</a>
</p>

The Agnesoft Platform (aka _agplatform_) is the environment, file system, processes and HTTP requests of a program behind one injectable `Platform`. Production code gets thin implementations over `std` and `reqwest`, tests get deterministic in-memory doubles held to the same contract. No real files, processes or network are needed to test code that uses them, and failures that are close to impossible to provoke on a real machine (a full disk, a crash before `fsync`, a connection dropped mid-body) are one line away.

- [Key Features](#key-features)
- [Why agplatform](#why-agplatform)
- [At a glance](#at-a-glance)
- [Crate Features](#crate-features)
- [Cheat sheet](#cheat-sheet)
- [Reference](#reference)

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Key Features

- One `Platform` for `Env`, `Clock`, `Fs`, `Process` and `Request`, swapped as a whole in tests.
- In-memory doubles `TestEnv`, `TestClock`, `TestFs`, `TestProcess` and `TestRequest`: deterministic, thread-safe, no I/O. The test clock moves only when the test moves it.
- The real and the in-memory implementations run the same contract test cases, so the doubles behave like the real thing.
- No sleeping in tests: retry delays and timeouts are recorded instead of waited for.
- The platform owns its environment: changing variables or the current directory never touches the process, so tests run in parallel safely.
- Simple to use: the familiar `std::process::Command` and `reqwest` builders, run or sent through the platform.

Technical features:

- Static dispatch, the interfaces are associated types (no `dyn`). Platforms are `Send + Sync` and `Arc<P: Platform>` is a `Platform` too.
- Blocking and async (tokio) runs and requests. Dropping the future kills the process or cancels the request.
- Timeouts that kill the whole process group.
- Streaming of large outputs and bodies to sinks, also async with backpressure.
- [Interceptors](#interceptors) (middleware) for every run and request: retry (backoff, max delay, `Retry-After`, total deadline), output caching, dry run, accepting expected failures, live output streaming and your own.
- Fault injection: I/O errors per operation, path and call, short reads and writes, disk capacity, crashes dropping unsynced data, processes that are not installed, time out or stay pending, transport errors, bodies interrupted mid-way.
- One `Error` with a kind and the source, the failed command's output or the non-2xx response, the program or the request target (without credentials).
- Proxies from the platform's environment.
- Feature gated: `env`, `fs` and `process` have no dependencies, `request` uses `reqwest`.
- Overhead against `std` measured by [agbench](https://crates.io/crates/agbench) and gated in CI.

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Why agplatform

Code that touches the machine is hard to test. Tests either use the real one, which is slow, flaky, differs between operating systems and races in parallel because the environment and the current directory are global to the process, or every project wraps the calls it needs in its own traits and mocks. Those mocks only answer what each test expects and drift from what the real calls do, so the tests pass while the program fails.

agplatform is that seam done once for the four things programs touch: the environment, the file system, child processes and HTTP. The in-memory doubles implement the full interfaces rather than canned answers, and the real and in-memory implementations are run against the same contract cases, so tests can rely on them. Because the production implementations are thin wrappers measured against `std`, the same code runs in production without a cost worth avoiding.

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;At a glance

```
cargo add agplatform --features fs,process
cargo add agplatform --dev --features fs,process,testing
```

A function taking the platform, run with the production one in `main` and with the in-memory one in its test:

```rs
use agplatform::{CommandExt, Fs, Platform};
use std::process::Command;

fn save_head(platform: &impl Platform) -> agplatform::Result {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .run_blocking(platform.process())?;
    platform.fs().write("HEAD.txt", output.stdout_str()?.trim())
}

fn main() -> agplatform::Result {
    save_head(&agplatform::platform())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::CommandOutput;
    use agplatform::test_platform::test_platform;

    #[test]
    fn save_head_should_write_the_commit() {
        let platform = test_platform();
        platform
            .process
            .set_output("git rev-parse HEAD", CommandOutput::succeeded("abc123\n"));

        save_head(&platform).unwrap();

        assert_eq!(platform.fs.read_to_string("HEAD.txt").unwrap(), "abc123");
    }
}
```

The test runs no `git` and writes no file. A run that fails (`CommandOutput::failed(128, "not a git repository")`) or a write that fails (`platform.fs.set_io_error(FsOp::Write, "", ErrorKind::StorageFull)`) is set up the same way. See the [cheat sheet](#cheat-sheet) for the common tasks and the [examples](https://github.com/agnesoft/agdb/tree/main/agplatform/examples) for complete programs.

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Crate Features

| Feature     | Default | Description                                                                                                              |
| ----------- | ------- | ------------------------------------------------------------------------------------------------------------------------ |
| env         | no      | Enables `Env`, `Clock`, `Platform` and `platform()`.                                                                     |
| fs          | no      | Enables `Fs` (+ `env`).                                                                                                  |
| process     | no      | Enables `Process` and `CommandExt` (+ `env`, `interceptor`).                                                             |
| request     | no      | Enables `Request` with the blocking [`reqwest`](https://github.com/seanmonstar/reqwest) client (+ `env`, `interceptor`). |
| tls         | no      | Enables `rustls` for `request`.                                                                                          |
| native-tls  | no      | Enables the OS TLS for `request`.                                                                                        |
| tokio       | no      | Enables `run_async`, `send_async` and the async `client()`.                                                              |
| interceptor | no      | Enables `agplatform::interceptor` (pulled in by `process` and `request`).                                                |
| testing     | no      | Enables `test_platform()`, `TestEnv`, `TestClock`, `TestFs`, `TestProcess`, `TestRequest`, `TestDir` and `TestFile`.     |

```toml
[dependencies]
agplatform = { version = "...", features = ["fs", "process", "request", "tls"] }

[dev-dependencies]
agplatform = { version = "...", features = ["fs", "process", "request", "tls", "testing"] }
```

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Cheat sheet

Snippets for the common tasks, free of setup. Each one assumes the code takes the platform (or one of its interfaces) as a parameter, returns `agplatform::Result`, and has these in scope:

```rust
use agplatform::*; // the traits must be in scope: Env, Clock, Fs, Process, CommandExt, Request, ...
use std::process::Command;
use std::time::Duration;

let platform = agplatform::platform(); // tests: agplatform::test_platform::test_platform()
let env = platform.env();
let clock = platform.clock();
let fs = platform.fs();
let process = platform.process();
let request = platform.request();
```

Rules of thumb:

- Never call `std::env`, `std::fs`, `std::process`, `SystemTime::now`, `Instant::now` or `reqwest` sending directly. Go through the platform so that tests can swap in the in-memory doubles.
- Prefer taking the platform over the interfaces: `&impl Platform` or `&Arc<impl Platform>`.
- Platforms are `Send + Sync`, and `Arc<P: Platform>` is a `Platform` too.
- The interfaces are associated types (`P::Env`, `P::Clock`, `P::Fs`, `P::Process`, `P::Request`), so their types can be named, e.g. a handle kept in a struct: `<P::Fs as Fs>::WriteHandle`. The production platform is `PlatformImpl` (`platform()`).
- All errors are `agplatform::Error`. Check them with `error.kind()` (`ErrorKind::{Env, Fs, Process, Request, Other}`).
- You can get the source error with convenience `Error::command_output()`, `Error::request_output()` when the respective interface calls fail to get the error output.

### Platform

```rust
fn tool(platform: &impl Platform) -> agplatform::Result { /* platform.env(), .fs(), ... */ }

// Keep the platform and its types in a struct, the production one by default
struct Storage<P: Platform = PlatformImpl> {
    platform: Arc<P>,
    file: <P::Fs as Fs>::WriteHandle,               // static dispatch, no dyn
}

// Share with threads
let platform = Arc::new(agplatform::platform());
let shared = platform.clone();
std::thread::spawn(move || tool(&shared));

// Share with scoped threads, no Arc needed
std::thread::scope(|scope| { scope.spawn(|| tool(&platform)); });

// Share with tokio tasks
let platform = Arc::new(agplatform::platform());
let p = platform.clone();
tasks.spawn(async move { run(p.as_ref()).await });

// Blocking calls (fs, run_blocking, send_blocking) from async code: batch them in one spawn_blocking
// (tokio::fs makes one hop per call)
let p = platform.clone();
let config = tokio::task::spawn_blocking(move || p.fs().read_to_string("config.yaml")).await.unwrap()?;
```

### Env

The env is the platform's own copy, loaded from the process on first use. Changing it never touches the process environment. Fs, process and request all see the changes: relative paths resolve against `current_dir()`, children get exactly `vars()`, and proxies are read from it.

```rust
let args: Vec<&OsString> = env.args().skip(1).collect();        // OsString, never lossy
let flag = env.args().any(|arg| arg == "--verbose");
let value: Option<OsString> = env.var("KEY");
let value: String = env.var("KEY").map(|v| v.to_string_lossy().into_owned()).unwrap_or_default();
let verbose: bool = env.var_bool("VERBOSE")?;                    // true/on/1, false/off/0/""/missing, else Err
let previous: Option<OsString> = env.set_var("KEY", "value")?;   // Err on empty key, '=' or NUL
let removed: Option<OsString> = env.remove_var("KEY");
let all: Vec<(OsString, OsString)> = env.vars().collect();

let cwd: PathBuf = env.current_dir();
let previous: PathBuf = env.set_current_dir("sub/dir")?;        // relative to current_dir, must exist
let home: Option<PathBuf> = env.home_dir();                      // HOME / USERPROFILE, None if unset/empty
let tmp: PathBuf = env.tmp_dir();
let exe: &Path = env.current_exe();
let pid: u32 = env.process_id();                                // TestEnv: 0, or with_process_id

Err(agplatform::Error::env("HOME is not set"))?;                  // own Env error
```

### Clock

The wall clock and the monotonic clock. A clock is a cheap handle, clones read the same time, so a state machine can keep its own `P::Clock`. Measure durations against another instant of the same clock, not with `Instant::elapsed`, which reads the OS clock. With the `tokio` feature the clock also has timers on the monotonic clock (`sleep`, `sleep_until`, `timeout`), the tokio timer in production and `TestClock::advance` in tests; build an interval as a loop of `sleep_until`.

```rust
let now: SystemTime = clock.now();                               // can go backwards
let start: Instant = clock.instant();                            // monotonic
let elapsed: Duration = clock.instant().duration_since(start);
clock.sleep(Duration::from_secs(1)).await;                       // tokio feature
let output: Option<T> = clock.timeout(Duration::from_secs(5), future).await; // None = timed out, future dropped

// Tests: time moves only when the test moves it, a new clock is at UNIX_EPOCH
let clock = TestClock::new();
let platform = test_platform().with_clock(clock.clone());
clock.advance(Duration::from_secs(30));                          // both clocks
clock.set_now(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)); // wall clock only, also backwards, wakes no sleep
while clock.sleepers() == 0 { tokio::task::yield_now().await; }  // the code under test sleeps first
clock.advance(Duration::from_secs(60));                          // wakes the sleeps it reaches, on any runtime
```

### Fs

Relative paths resolve against `env.current_dir()`. Errors are `ErrorKind::Fs`, name the path, and carry the `std::io::Error` (`error.source_as::<std::io::Error>()`).

```rust
// Whole files
fs.write("out.txt", "text")?;                       // creates/truncates, any AsRef<[u8]>
let bytes: Vec<u8> = fs.read("out.txt")?;
let text: String = fs.read_to_string("out.txt")?;
let exists: bool = fs.exists("out.txt")?;

// Atomic replace: write a temp file, then rename it over the old one
fs.write(dir.join(".note.tmp"), content)?;
fs.rename(dir.join(".note.tmp"), dir.join("note.md"))?;
fs.sync_dir(&dir)?;                                 // make the new name durable (no-op check on Windows)

// Handles (std Read/Write/Seek + positional I/O and locks)
let mut file = fs.open_read("in.bin")?;             // impl ReadFile
file.read_to_end(&mut buf)?;                        // std::io::Read
file.read_exact_at(&mut header, 0)?;
let mut file = fs.open_write("out.bin")?;           // create + truncate, impl WriteFile
file.write_all(b"data")?;                           // std::io::Write
file.write_all_at(b"data", 512)?;                   // positional, &self, from several threads
file.sync_all()?;
let mut log = fs.open_write_options("app.log", OpenWriteOptions::new().create().append())?;
log.write_all_slices(&mut [IoSlice::new(&header), IoSlice::new(&value)])?; // one record, one syscall
let fresh = fs.open_write_options("lock", OpenWriteOptions::new().create_new())?; // Err if exists
let locked: bool = file.try_lock()?;                // exclusive, also lock()/lock_shared()/unlock()

// Directories
fs.create_dir_all("a/b/c")?;
fs.create_dir("a/d")?;
for entry in fs.read_dir("a")? {
    let entry = entry?;                             // DirEntry: path(), file_name(), file_type()
    if entry.file_type() == FileType::File { /* entry.path() */ }
}
fs.copy("a.txt", "b.txt")?;                         // returns bytes copied
fs.copy_from(&file, "backup.bin")?;                 // through an open handle, even one open for writing
fs.copy_dir_all("src_dir", "dst_dir")?;
fs.remove_file("b.txt")?;
fs.remove_dir("a/d")?;                              // must be empty
fs.remove_dir_all("a")?;

// Metadata and attributes
let meta: Metadata = fs.metadata("a.txt")?;        // follows symlinks; symlink_metadata() does not
let (len, modified, is_dir) = (meta.len, meta.modified, meta.file_type.is_dir());
fs.set_readonly("a.txt", true)?;
fs.set_executable("run.sh", true)?;
fs.set_modified("a.txt", SystemTime::now())?;
fs.set_mode("a.txt", 0o644)?;                       // Unix only, as are meta.mode/uid/gid

// Links
fs.create_symlink_file("link", "a.txt")?;           // create_symlink_dir for directories
let target: PathBuf = fs.read_link("link")?;
let real: PathBuf = fs.canonicalize("link")?;
fs.create_hard_link("hard", "a.txt")?;

Err(agplatform::Error::fs(format!("{}: {error}", path.display())))?; // own Fs error, e.g. in a sink
```

### Process

Build a `std::process::Command`, optionally configure the run through `CommandExt`, then run it on the process. Output is captured by default. A non-success exit is an `Err` carrying the output. Use `Error::command_output()` to get the error output.

```rust
// Run and read the output
let output = Command::new("git").args(["rev-parse", "HEAD"]).run_blocking(process)?;
let stdout: &str = output.stdout_str()?;            // Err if not UTF-8; stdout_lossy() never fails
let stderr = output.stderr_lossy();
let (status, took) = (output.status, output.duration); // Option<i32>, Duration
process.run_blocking(Command::new("git").arg("status"))?; // same thing, called on the process

// Command settings are std's
Command::new("cargo").arg("build").current_dir("crate").env("RUSTFLAGS", "-D warnings").run_blocking(process)?;

// Run options (chainable, each returns a Run)
Command::new("git").args(["commit", "--file", "-"]).input(message).run_blocking(process)?; // stdin
Command::new("git").arg("push").timeout(Duration::from_secs(60)).run_blocking(process)?;   // kills the process group
Command::new("cargo").arg("build").stream().run_blocking(process)?;      // live output to stdout/stderr, still captured
Command::new("git").arg("--version").silent().run_blocking(process)?;   // no output captured or shown
Command::new("vim").interactive().run_blocking(process)?;               // inherits the terminal
Command::new("env").clear_env().run_blocking(process)?;                 // instead of Command::env_clear (ignored)
Command::new("make").display_lines(20).run_blocking(process)?;          // lines shown when the output is displayed

// Handle failures
match Command::new("git").arg("pull").run_blocking(process) {
    Ok(output) => {}
    Err(error) => match error.command_output() {
        Some(output) if output.timed_out => {}                      // timed out
        Some(output) => eprintln!("{}", output.stderr_lossy()),     // ran and failed (non-zero, signal)
        None => {}                                                  // did not start, e.g. not installed
    },
}
let installed = match Command::new("git").arg("--version").silent().run_blocking(process) {
    Ok(_) => true,
    Err(error) => error.command_output().is_some(),
};

// Large output: stream to a sink instead of capturing
Command::new("git").args(["archive", "HEAD"]).run_blocking_with_sink(process, &mut |stream: OutputStream, chunk: &[u8]| {
    if stream == OutputStream::Stdout { file.write_all(chunk).map_err(agplatform::Error::fs)?; }
    Ok(())
})?;

// Async (feature "tokio"): dropping the future kills the process
let output = Command::new("cargo").arg("test").run_async(process).await?;
let output = Command::new("cargo").arg("test").timeout(Duration::from_secs(600)).run_async(process).await?;
let output = Command::new("cargo").arg("build").run_async_with_sink(process, &mut |_: OutputStream, chunk: &[u8]| Ok(())).await?; // or any async Sink
```

### Request

Build the request with the reqwest client from the platform, then send it with `send_blocking(request)` or `send_async(request)`. The whole body is read. A non-2xx status is an `Err` carrying the response. Use the platform's clients so that proxies come from the platform env. Use `Error::request_output()` to get the error output.

```rust
// Blocking (BlockingRequestBuilderExt). Do not use it inside an async context.
let client = request.blocking_client()?;            // cheap handle, shared pool
let output = client.get("https://example.com/api").send_blocking(request)?;
let text: &str = output.text()?;                    // UTF-8 only (Content-Type charset ignored); text_lossy() never fails
let (status, headers, body) = (output.status, &output.headers, &output.body);
client.post(url).bearer_auth(token).body(data).send_blocking(request)?;     // any reqwest builder method
client.post(url).header(CONTENT_TYPE, "text/plain").body(data).send_blocking(request)?;
request.send_blocking(client.get(url))?;            // same thing, called on the request

// Async (RequestBuilderExt, feature "tokio")
let client = request.client()?;
let output = client.get(url).send_async(request).await?;
let output = clock.timeout(deadline, client.get(url).send_async(request)).await; // None = timed out, drop = cancel

// Large body: stream a successful (2xx) body to a sink
client.get(url).send_blocking_with_sink(request, &mut |(), chunk: &[u8]| {
    file.write_all(chunk).map_err(agplatform::Error::fs)
})?;
client.get(url).send_async_with_sink(request, &mut |(), chunk: &[u8]| Ok(())).await?;

// Head and body to an async Sink, e.g. a bounded channel of a proxy (backpressure)
struct Forward(tokio::sync::mpsc::Sender<Vec<u8>>);
impl Sink<HttpRequest> for Forward {
    fn head<'a>(&'a mut self, head: &'a RequestOutput) -> BoxFuture<'a, agplatform::Result> { /* head.status, head.headers */ }
    fn write<'a>(&'a mut self, (): (), data: &'a [u8]) -> BoxFuture<'a, agplatform::Result> {
        Box::pin(async move { self.0.send(data.to_vec()).await.map_err(|_| Error::other("closed")) })
    }
}
client.get(url).send_async_with_sink(request, &mut Forward(sender)).await?;
let value: Release = serde_json::from_slice(&output.body)?; // JSON: your own serde_json, reqwest's `json` feature for builders

// Options
client.get(url).keep_partial_body().send_blocking(request)?; // keep the received body in TransportError::output()
client.get(url).display_lines(5).send_blocking(request)?;    // lines shown when the response is displayed

// Handle failures
match client.get(url).send_blocking(request) {
    Ok(output) => {}
    Err(error) if error.request_output().is_some_and(|output| output.status == 404) => {} // got a response
    Err(error) => match error.source_as::<TransportError>() {
        Some(transport) if transport.kind() == TransportErrorKind::Connect => {}         // no connection
        Some(transport) => { let head = transport.output(); }  // Timeout/Other, head if it arrived (e.g. to resume)
        None => {}                                              // invalid request or interceptor error
    },
}

// Custom clients (proxies/timeouts from the platform env are kept)
let client = request.blocking_client_builder().user_agent("tool/1.0").build().map_err(agplatform::Error::request)?;
request.set_blocking_client(request.blocking_client_builder().user_agent("tool/1.0")); // new default
request.set_client(request.client_builder().timeout(Duration::from_secs(60)));          // async default
```

### Interceptors

Every command run and HTTP request passes through a chain of interceptors (middleware). By default a process has `StdStream`, which powers `.stream()`, and a request has none. You can set them on the platform interface, which applies to the runs that start afterwards, or per run.

```rust
use agplatform::interceptor::{Accept, DryRun, Interceptor, Interceptors, Retry, RetryState};

// Retry what is safe to retry. Process: failed exit, but not a timeout or a start failure.
// Request: idempotent methods on transport errors/408/429/5xx, others only on Connect/408/429/503.
// Request retries honour Retry-After.
process.add_interceptor(ProcessCommand::retry(3, Duration::from_secs(5)));
request.add_interceptor(HttpRequest::retry(4, Duration::from_millis(100)).backoff(2).max_delay(Duration::from_secs(10)));

// Retry on your own condition
Retry::<ProcessCommand>::new(3, Duration::from_secs(5))
    .when(|_run, result| result.as_ref().is_ok_and(|o| o.stderr_lossy().contains("Could not resolve host")));
HttpRequest::retry(3, Duration::from_secs(1)).when(|_run, result| {
    result.as_ref().err().and_then(|e| e.source_as::<TransportError>())
        .is_some_and(|e| e.kind() == TransportErrorKind::Connect)
});

// Poll until ready, bounded by a total budget (waits included, also in tests)
Retry::<ProcessCommand>::new(u32::MAX, Duration::from_secs(5)).deadline(Duration::from_secs(600));

// Your own retry interceptor reusing the decision (backoff, max_delay, Retry-After, deadline)
let retry = Retry::<HttpRequest>::new(3, Duration::from_secs(1));  // e.g. built from a policy on the run
let mut state = RetryState::new();
loop {
    let result = next.attempt().await;
    match retry.next_delay(next.run(), &result, &mut state) {
        Some(delay) => next.sleep(delay).await,
        None => return result,
    }
}

// Accept expected failures: a success for the caller and the interceptors before it
request.add_interceptor(Accept::<HttpRequest>::when(|run, output| output.status == 404 && run.get::<MayBeMissing>().is_some()));

// Per run: start from the platform's interceptors and put Retry outermost (index 0)
let mut interceptors = process.interceptors();
interceptors.insert(0, ProcessCommand::retry(3, Duration::from_secs(5)));
Command::new("git").arg("fetch").interceptors(interceptors).run_blocking(process)?;
let mut interceptors = request.interceptors();
interceptors.insert(0, HttpRequest::retry(2, Duration::from_millis(100)));
client.get(url).interceptors(interceptors).send_blocking(request)?;

// Cache outputs (successful GET/HEAD for requests). Keep a clone to inspect it or persist it.
let cache = CommandCache::default();                // or CommandCache::with_vars(["KUBECONFIG"])
process.add_interceptor(cache.clone());
let entries = cache.entries();                      // Vec<(String, CommandOutput)>, restore with cache.load(entries)
cache.clear();                                      // the next runs run again, e.g. after their outputs changed
request.add_interceptor(RequestCache::default());

// Dry run: nothing is executed, default output or the one attached to the run
process.add_interceptor(DryRun);
Command::new("kubectl").args(["get", "pods"])
    .with(DryRunOutput(CommandOutput { stdout: b"pod-1".to_vec(), ..Default::default() }))
    .run_blocking(process)?;

// Replace the defaults, e.g. your own output printer instead of StdStream
process.clear_interceptors();
process.add_interceptor(MyPrinter::default());      // added as the innermost one

// Attach a value to a run, read it in an interceptor with run.get::<T>()
client.get(url).with(ShowProgress).send_blocking(request)?;
Command::new("cargo").with(Tag("build")).run_blocking(process)?;

// Write an interceptor: implement any of handle / chunk / cancelled
#[derive(Clone, Default)]
struct Progress(Arc<AtomicUsize>);                  // share state through an Arc
impl Interceptor<HttpRequest> for Progress {
    fn chunk(&self, chunk: Chunk<HttpRequest>) -> agplatform::Result {
        self.0.fetch_add(chunk.data().len(), Ordering::Relaxed);
        chunk.forward()                             // chunk.set_data(..) to change it
    }
}
struct Token;
impl Interceptor<ProcessCommand> for Token {
    fn handle<'a>(&'a self, mut next: Next<'a, ProcessCommand>) -> BoxFuture<'a, agplatform::Result<CommandOutput>> {
        next.run_mut().subject_mut().set_env("TOKEN", "secret");  // change the command/request
        next.forward()                              // or: Box::pin(async move { let r = next.attempt().await; ...; r })
    }
}
// Per-run state of an interceptor, also from chunk(): created by Default, cleared when the run starts
chunk.run().state(|lines: &mut LineBuffer| lines.push(chunk.data()));

// Useful in interceptors: run.subject() (ProcessCommand: program(), command_line(), options();
// HttpRequest: method(), url(), target(), headers()), run.id(), run.attempt(), run.get::<T>(),
// chunk.stream() (OutputStream for processes).
```

### Errors

```rust
agplatform::Error::env("..."); Error::fs("..."); Error::process("..."); Error::request("..."); Error::other("...");
Error::other("failed").with_source(io_error);       // attach a cause
error.kind();                                       // ErrorKind
error.description();                                // message without the source
error.source_as::<std::io::Error>();                // typed cause (io::Error, TransportError, ...)
error.command_output();                             // Option<&CommandOutput> of a run that failed
error.request_output();                             // Option<&RequestOutput> of a non-2xx response
error.http_status();                                // Option<u16> of a non-2xx response
error.program();                                    // program of a process error
error.request_target();                             // "METHOD url" of a request error (no credentials/query)
```

### Testing

Enable the `testing` feature in dev-dependencies. Every double is in-memory, deterministic and thread-safe. Retry delays and timeouts are recorded instead of waited for.

```rust
use agplatform::test_platform::{test_platform, ROOT};

// Whole platform, with direct access to each double
let platform = test_platform()
    .with_env(TestEnv::new().with_args(vec!["tool", "--verbose"]).with_vars(vec![("HOME", "/home")]).with_current_dir("/work"))
    .with_fs(TestFs::new())
    .with_process(TestProcess::new())
    .with_request(TestRequest::new());
tool(&platform)?;
platform.fs.read_to_string("/work/out.txt")?;       // fields: env, fs, process, request
platform.process.calls();

// Or a single double where a narrow interface is taken
let fs = TestFs::new();
save(&fs, ...)?;
```

#### TestEnv

```rust
TestEnv::new()                                      // no args, no vars, current dir ROOT
    .with_args(vec!["tool", "a.txt"])
    .with_vars(vec![("KEY", "value")])
    .with_current_dir("/work")                      // not checked for existence
    .with_current_exe("/bin/tool");
```

#### TestFs

```rust
let fs = TestFs::new();                             // empty, prepare it with the Fs methods
fs.write("/data/a.txt", "x")?;
fs.set_io_error(FsOp::Write, "/data", ErrorKind::StorageFull);   // path prefix, "" = everything
fs.set_io_errors(FsOp::Read, "/a.txt", [None, Some(ErrorKind::Interrupted)]); // per call in order
fs.set_short_io(FsOp::Read, "", 3);                 // reads/writes return at most 3 bytes
fs.set_capacity(Some(1024));                        // disk full beyond 1 KiB
fs.clear_faults();
fs.crash();                                         // drop unsynced data, close all handles
fs.sync();                                          // make everything durable
fs.set_entries_durable(false);                      // renames/creates/removes survive crash() only after sync_dir
fs.set_len("/big", 10 << 30)?;                      // huge file without memory
fs.set_created("/a.txt", time)?;
fs.set_owner("/a.txt", 1000, 1000)?;               // Unix only; set_hidden(path, true) is Windows only
```

#### TestProcess

Patterns are prefixes of the command line (`"git push"`), and `""` matches everything. The most recently set pattern wins, so set `""` first as a default. A run without a matching output fails.

```rust
let process = TestProcess::new();
process.set_output("git rev-parse", CommandOutput::succeeded("main\n"));
process.set_output("git push", CommandOutput::failed(1, "rejected"));
process.set_outputs("curl", [failure, success]);   // one per run, last repeated
process.set_io_error("docker", ErrorKind::NotFound);              // not installed
process.set_output("sleep", CommandOutput { duration: Duration::from_secs(3600), ..Default::default() }); // > timeout = timed out
let gate = process.set_pending("cargo build", CommandOutput::default()); // held until gate.release()

assert_eq!(process.calls(), ["git rev-parse --abbrev-ref HEAD"]);
let call = &process.call_details()[0];              // TestCall: command_line, current_dir, vars, options
assert_eq!(call.options.input.as_deref(), Some(b"msg".as_slice()));
assert_eq!(call.var("KEY"), Some(OsStr::new("value")));
assert_eq!(process.sleeps(), [Duration::from_secs(5)]); // retry delays
process.clear_calls();
```

#### TestRequest

Patterns are substrings of `"METHOD URL"` (`"POST https://x/y"`, `"/releases/"`, `""`). The most recently set one wins.

```rust
let request = TestRequest::new();
request.set_response("GET https://example.com/a", RequestOutput::status(200).body("ok"));
request.set_response("/api", RequestOutput::status(200).body(serde_json::to_vec(&value)?).header("etag", "1"));
request.set_responses("/latest", [RequestOutput::status(503), RequestOutput::status(429), RequestOutput::status(200)]); // one per request, last repeated
request.set_response_if(|call| call.body.starts_with(b"query"), output);    // match on TestRequestCall
request.set_transport_error("", TransportErrorKind::Connect);              // server down
request.set_chunks("/big", RequestOutput::status(200), [b"ab".to_vec(), b"c".to_vec()]); // body in chunks
request.set_interrupted("/big", RequestOutput::status(200), [b"half".to_vec()], TransportErrorKind::Other); // drops mid-body
let gate = request.set_pending("", RequestOutput::status(200));    // held until gate.release() / gate.fail(kind)
request.set_client_failure(true);                   // blocking_client()/client() and builders' build() fail

assert_eq!(request.calls(), ["GET https://example.com/a"]);
let call = &request.call_details()[0];              // TestRequestCall: method, url, headers, body, options
assert_eq!(call.headers["authorization"], "Bearer secret");
assert_eq!(request.sleeps(), [Duration::from_millis(100), Duration::from_millis(200)]);
```

#### Async tests

`TestProcess` and `TestRequest` answer async runs immediately, so a current-thread runtime is enough. Use `set_pending` gates to observe in-flight work or cancellation.

```rust
#[tokio::test]
async fn run_all_should_pass() {
    let platform = Arc::new(test_platform());
    platform.process.set_output("", CommandOutput::default());
    run_all(&platform).await;
}
```

#### Real files

```rust
let dir = TestDir::new();                           // empty dir in the current dir named by the test, removed on drop (kept on panic)
let dir = TestDir::temp();                          // same, in the temp dir
let file = TestFile::new();                         // path named by the test (not created), removed on drop
std::fs::write(file.path(), "x")?;
```

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Reference

- [API](https://docs.rs/agplatform/latest/agplatform/)

- [Examples](https://github.com/agnesoft/agdb/tree/main/agplatform/examples)

- [Benchmarks](https://github.com/agnesoft/agdb/tree/main/agplatform/benches)

- [agbench](https://crates.io/crates/agbench)

- [agtestcheck](https://crates.io/crates/agtestcheck)
