use crate::server_state::ServerPlatform;
use crate::server_state::ServerState;
use crate::user_id::UserSlot;
use crate::utilities;
use agdb_api::LogLevelFilter;
use agplatform::Clock;
use agplatform::Platform;
use axum::Error as AxumError;
use axum::body::Body;
use axum::body::Bytes;
use axum::body::HttpBody;
use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::Uri;
use axum::http::header::CONTENT_LENGTH;
use axum::http::header::CONTENT_TYPE;
use axum::middleware::Next;
use axum::response::Response;
use futures::StreamExt;
use http_body_util::BodyExt;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Arguments;
use std::fmt::Write as _;
use std::io::IsTerminal;
use std::io::Write as _;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU8;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::mpsc::SyncSender;
use std::time::SystemTime;

static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);

#[cfg(test)]
pub(crate) static LEVEL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg_attr(test, allow(dead_code))]
const QUEUE_CAPACITY: usize = 8192;
const WRITE_BATCH: usize = 1024;
const WRITE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(2);
const WRITE_BUFFER: usize = 64 * 1024;
const KEPT_LINE_CAPACITY: usize = 64 * 1024;

const DIM: &str = "\x1b[2m";
const BLUE: &str = "\x1b[34m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";
const MAGENTA: &str = "\x1b[35m";
const RESET: &str = "\x1b[0m";

struct Colors {
    dim: &'static str,
    blue: &'static str,
    red: &'static str,
    green: &'static str,
    yellow: &'static str,
    cyan: &'static str,
    magenta: &'static str,
    reset: &'static str,
}

static COLORS_ON: Colors = Colors {
    dim: DIM,
    blue: BLUE,
    red: RED,
    green: GREEN,
    yellow: YELLOW,
    cyan: CYAN,
    magenta: MAGENTA,
    reset: RESET,
};

static COLORS_OFF: Colors = Colors {
    dim: "",
    blue: "",
    red: "",
    green: "",
    yellow: "",
    cyan: "",
    magenta: "",
    reset: "",
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
enum Level {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
}

impl From<u8> for Level {
    fn from(v: u8) -> Self {
        match v {
            1 => Self::Error,
            2 => Self::Warn,
            3 => Self::Info,
            4 => Self::Debug,
            _ => Self::Info,
        }
    }
}

impl Level {
    fn label(self, colors: &Colors) -> (&'static str, &'static str) {
        match self {
            Self::Error => (colors.red, "ERROR"),
            Self::Warn => (colors.yellow, " WARN"),
            Self::Info => (colors.green, " INFO"),
            Self::Debug => (colors.cyan, "DEBUG"),
        }
    }
}

fn palette(stdout_is_terminal: bool) -> &'static Colors {
    if stdout_is_terminal {
        &COLORS_ON
    } else {
        &COLORS_OFF
    }
}

fn colors() -> &'static Colors {
    static COLORS: OnceLock<&'static Colors> = OnceLock::new();
    COLORS.get_or_init(|| palette(std::io::stdout().is_terminal()))
}

enum Message {
    Line(String),
    Flush(SyncSender<()>),
}

struct LineQueue {
    sender: SyncSender<Message>,
    dropped: Arc<AtomicU64>,
}

impl LineQueue {
    fn new<W: std::io::Write + Send + 'static>(capacity: usize, sink: W) -> std::io::Result<Self> {
        let (sender, receiver) = std::sync::mpsc::sync_channel(capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        let counter = dropped.clone();
        std::thread::Builder::new()
            .name("agdb-log-writer".to_string())
            .spawn(move || write_lines(&receiver, sink, &counter))
            .map(|_| Self { sender, dropped })
    }

    fn send(&self, line: String) {
        if self.sender.try_send(Message::Line(line)).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn flush(&self) {
        let (ack, acked) = std::sync::mpsc::sync_channel(1);

        if self.sender.send(Message::Flush(ack)).is_ok() {
            let _ = acked.recv();
        }
    }

    fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

fn write_lines<W: std::io::Write>(
    receiver: &std::sync::mpsc::Receiver<Message>,
    sink: W,
    dropped: &AtomicU64,
) {
    let mut out = std::io::BufWriter::with_capacity(WRITE_BUFFER, sink);
    let mut reported = 0;

    while let Ok(first) = receiver.recv() {
        let mut acks = Vec::new();
        let mut handle = |message: Message| match message {
            Message::Line(line) => {
                let _ = out.write_all(line.as_bytes());
            }
            Message::Flush(ack) => acks.push(ack),
        };
        handle(first);

        for _ in 0..WRITE_BATCH {
            match receiver.try_recv() {
                Ok(message) => handle(message),
                Err(_) => break,
            }
        }

        let total = dropped.load(Ordering::Relaxed);

        if total > reported {
            let mut notice = String::new();
            write_header(&mut notice, Level::Warn, colors());
            let _ = writeln!(notice, "{} log lines were dropped", total - reported);
            let _ = out.write_all(notice.as_bytes());
            reported = total;
        }

        let _ = out.flush();

        for ack in acks {
            let _ = ack.send(());
        }

        std::thread::sleep(WRITE_INTERVAL);
    }

    let _ = out.flush();
}

static QUEUE: OnceLock<Option<LineQueue>> = OnceLock::new();

#[cfg_attr(test, allow(dead_code))]
fn queue() -> Option<&'static LineQueue> {
    QUEUE
        .get_or_init(|| LineQueue::new(QUEUE_CAPACITY, std::io::stdout()).ok())
        .as_ref()
}

/// Blocks until the lines logged so far are written.
pub(crate) fn flush() {
    if let Some(Some(queue)) = QUEUE.get() {
        queue.flush();
    }
}

/// The number of lines dropped because the writer could not keep up.
#[allow(dead_code)]
pub(crate) fn dropped_lines() -> u64 {
    QUEUE
        .get()
        .and_then(Option::as_ref)
        .map_or(0, LineQueue::dropped)
}

pub(crate) fn init(level: LogLevelFilter) {
    set_level(level);
}

pub(crate) fn set_level(level: LogLevelFilter) {
    let v = match level {
        LogLevelFilter::Off => 0,
        LogLevelFilter::Error => Level::Error as u8,
        LogLevelFilter::Warn => Level::Warn as u8,
        LogLevelFilter::Info => Level::Info as u8,
        LogLevelFilter::Debug | LogLevelFilter::Trace => Level::Debug as u8,
    };
    LEVEL.store(v, Ordering::Relaxed);
}

pub(crate) fn current_level() -> LogLevelFilter {
    match LEVEL.load(Ordering::Relaxed) {
        1 => LogLevelFilter::Error,
        2 => LogLevelFilter::Warn,
        3 => LogLevelFilter::Info,
        4 => LogLevelFilter::Debug,
        _ => LogLevelFilter::Off,
    }
}

fn enabled(level: Level) -> bool {
    let current = LEVEL.load(Ordering::Relaxed);
    current >= level as u8
}

#[allow(dead_code)]
pub(crate) fn debug_enabled() -> bool {
    enabled(Level::Debug)
}

pub(crate) fn info_enabled() -> bool {
    enabled(Level::Info)
}

pub(crate) fn warn_enabled() -> bool {
    enabled(Level::Warn)
}

#[allow(dead_code)]
pub(crate) fn error_enabled() -> bool {
    enabled(Level::Error)
}

#[allow(dead_code)]
pub(crate) fn debug_args(message: Arguments<'_>) {
    print_log_args(Level::Debug, message);
}

pub(crate) fn info_args(message: Arguments<'_>) {
    print_log_args(Level::Info, message);
}

pub(crate) fn warn_args(message: Arguments<'_>) {
    print_log_args(Level::Warn, message);
}

#[allow(dead_code)]
pub(crate) fn error_args(message: Arguments<'_>) {
    print_log_args(Level::Error, message);
}

#[macro_export]
macro_rules! debug {
    ($($arg:tt)*) => {{
        if $crate::logger::debug_enabled() {
            $crate::logger::debug_args(format_args!($($arg)*));
        }
    }};
}

#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => {{
        if $crate::logger::info_enabled() {
            $crate::logger::info_args(format_args!($($arg)*));
        }
    }};
}

#[macro_export]
macro_rules! warn {
    ($($arg:tt)*) => {{
        if $crate::logger::warn_enabled() {
            $crate::logger::warn_args(format_args!($($arg)*));
        }
    }};
}

#[macro_export]
macro_rules! error {
    ($($arg:tt)*) => {{
        if $crate::logger::error_enabled() {
            $crate::logger::error_args(format_args!($($arg)*));
        }
    }};
}

fn write_header(line: &mut String, level: Level, colors: &Colors) {
    let (color, label) = level.label(colors);
    line.push_str(colors.dim);
    utilities::write_timestamp(line, SystemTime::now());
    let _ = write!(line, "{} {color}{label}{} ", colors.reset, colors.reset);
}

thread_local! {
    static LINE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn emit(level: Level, body: impl FnOnce(&mut String, &Colors)) {
    LINE.with(|cell| match cell.try_borrow_mut() {
        Ok(mut line) => {
            format_line(&mut line, level, body);

            if line.capacity() > KEPT_LINE_CAPACITY {
                *line = String::new();
            }
        }
        Err(_) => format_line(&mut String::new(), level, body),
    });
}

fn format_line(line: &mut String, level: Level, body: impl FnOnce(&mut String, &Colors)) {
    let colors = colors();
    line.clear();
    write_header(line, level, colors);
    body(line, colors);
    line.push('\n');
    output(line);
}

#[cfg(test)]
thread_local! {
    static CAPTURE: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

fn output(line: &str) {
    #[cfg(test)]
    if CAPTURE.with_borrow_mut(|capture| {
        let Some(lines) = capture else {
            return false;
        };
        lines.push(line.to_owned());
        true
    }) {
        return;
    }

    #[cfg(test)]
    let active_queue: Option<&LineQueue> = None;
    #[cfg(not(test))]
    let active_queue = queue();

    write_output(active_queue, line);
}

fn write_output(queue: Option<&LineQueue>, line: &str) {
    match queue {
        Some(queue) => queue.send(line.to_owned()),
        None => print!("{line}"),
    }
}

#[cfg(test)]
pub(crate) fn capture_start() {
    CAPTURE.with_borrow_mut(|capture| *capture = Some(Vec::new()));
}

#[cfg(test)]
pub(crate) fn capture_take() -> Vec<String> {
    CAPTURE.with_borrow_mut(|capture| capture.take().unwrap_or_default())
}

fn print_log_args(level: Level, message: Arguments<'_>) {
    emit(level, |line, _| {
        let _ = write!(line, "{message}");
    });
}

/// The text cut to at most `limit` bytes at a char boundary, marked by `...`.
pub(crate) fn truncate(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let end = (0..=limit)
            .rev()
            .find(|&i| text.is_char_boundary(i))
            .unwrap_or(0);
        text.truncate(end);
        text.push_str("...");
    }

    text
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn log_exec(
    node: usize,
    success: bool,
    action: &str,
    log_index: u64,
    duration_us: u128,
    result_detail: Option<String>,
    error_detail: Option<String>,
    notes: &[String],
) {
    let level = if !success || !notes.is_empty() {
        Level::Warn
    } else {
        Level::Debug
    };

    if !enabled(level) {
        return;
    }

    emit(level, |line, c| {
        let _ = write!(
            line,
            "[{node}] {}EXEC{} {action} [{log_index}] {}{duration_us}μs{}",
            c.blue, c.reset, c.dim, c.reset
        );

        if let Some(detail) = &result_detail {
            let _ = write!(line, "\n  {}< R:{} {detail}", c.dim, c.reset);
        }
        if let Some(detail) = &error_detail {
            let _ = write!(line, "\n  {}< E:{} {detail}", c.dim, c.reset);
        }

        for note in notes {
            let _ = write!(line, "\n  {}< !:{} {note}", c.red, c.reset);
        }
    });
}

struct Details<'a> {
    headers: Cow<'a, HeaderMap>,
    body: String,
}

struct LogRecord<'a> {
    node: usize,
    method: &'a Method,
    uri: &'a Uri,
    user: &'a str,
    status: u16,
    duration_us: u128,
    request: Option<Details<'a>>,
    response: Option<Details<'a>>,
}

fn write_details(
    line: &mut String,
    colors: &Colors,
    direction: &str,
    details: &Details<'_>,
    mask_authorization: bool,
) {
    if !details.headers.is_empty() {
        let headers: BTreeMap<&str, &str> = details
            .headers
            .iter()
            .map(|(k, v)| {
                if mask_authorization && k == axum::http::header::AUTHORIZATION {
                    (k.as_str(), "***")
                } else {
                    (k.as_str(), v.to_str().unwrap_or(""))
                }
            })
            .collect();
        let json = serde_json::to_string(&headers).unwrap_or_default();
        let _ = write!(
            line,
            "\n  {}{direction} [H]:{} {json}",
            colors.dim, colors.reset
        );
    }

    if !details.body.is_empty() {
        let _ = write!(
            line,
            "\n  {}{direction} [B]:{} {}",
            colors.dim, colors.reset, details.body
        );
    }
}

impl LogRecord<'_> {
    fn print(&self, level: Level) {
        emit(level, |line, c| {
            let status_color = match self.status {
                ..=399 => c.green,
                400..=499 => c.yellow,
                500.. => c.red,
            };
            let method_color = match *self.method {
                Method::GET => c.green,
                Method::DELETE => c.red,
                _ => c.blue,
            };
            let _ = write!(
                line,
                "[{}] {status_color}{}{} {method_color}{}{} {}",
                self.node, self.status, c.reset, self.method, c.reset, self.uri
            );

            if !self.user.is_empty() {
                let _ = write!(line, " [{}{}{}]", c.magenta, self.user, c.reset);
            }

            let _ = write!(line, " {}{}μs{}", c.dim, self.duration_us, c.reset);

            if let Some(details) = &self.request {
                write_details(line, c, ">", details, true);
            }
            if let Some(details) = &self.response {
                write_details(line, c, "<", details, false);
            }
        });
    }
}

pub(crate) async fn logger<P: ServerPlatform>(
    state: State<ServerState<P>>,
    mut request: Request,
    next: Next,
) -> Response {
    let level = LEVEL.load(Ordering::Relaxed);

    if level == 0 {
        return next.run(request).await;
    }

    let log_level = Level::from(level);

    if log_level < Level::Debug && is_polled_path(request.uri().path()) {
        return next.run(request).await;
    }

    let slot = UserSlot::new();
    request.extensions_mut().insert(slot.clone());
    let method = request.method().clone();
    let uri = request.uri().clone();
    let limit = state.config.log_body_limit;
    let start = state.platform.clock().instant();
    let (response, request_details) = if log_level >= Level::Debug && limit != 0 {
        match inspect_request(&uri, limit, request).await {
            Ok((request, details)) => (next.run(request).await, Some(details)),
            Err(response) => (response, None),
        }
    } else {
        (next.run(request).await, None)
    };
    let duration_us = state
        .platform
        .clock()
        .instant()
        .duration_since(start)
        .as_micros();
    let status = response.status().as_u16();

    let Some(status_level) = should_log_status(log_level, status) else {
        return response;
    };

    let (response, response_details) =
        if limit != 0 && (log_level == Level::Debug || status_level == Level::Error) {
            match inspect_response(limit, response).await {
                Ok((response, details)) => (response, Some(details)),
                Err(response) => (response, None),
            }
        } else {
            (response, None)
        };
    let status = response.status().as_u16();
    let status_level = should_log_status(log_level, status).unwrap_or(status_level);
    let user = match slot.get() {
        Some(id) => state.server_db.user_name(id).await.unwrap_or_default(),
        None => String::new(),
    };

    LogRecord {
        node: state.config.cluster_node_id,
        method: &method,
        uri: &uri,
        user: &user,
        status,
        duration_us,
        request: request_details,
        response: response_details,
    }
    .print(status_level);

    response
}

fn is_polled_path(path: &str) -> bool {
    path.ends_with("/api/v1/status")
        || path.ends_with("/api/v1/cluster")
        || path.ends_with("/api/v1/cluster/status")
        || path.ends_with("/api/v1/admin/status")
        || path.ends_with("/api/v1/user/status")
}

fn should_log_status(log_level: Level, status: u16) -> Option<Level> {
    match status {
        500.. => Some(Level::Error),
        400..=499 if log_level >= Level::Warn => Some(Level::Warn),
        _ if log_level >= Level::Info => Some(Level::Info),
        _ => None,
    }
}

fn is_binary(headers: &HeaderMap) -> bool {
    headers.get(CONTENT_TYPE).is_some_and(|value| {
        value == crate::routes::cluster::CONTENT_TYPE || value == agdb_api::BINARY_CONTENT_TYPE
    })
}

/// Reads at most `limit` bytes of the body for the log and passes the whole
/// body on. Binary bodies are not read, streams of unknown size are read only
/// if `read_unknown_size`.
#[allow(clippy::result_large_err)]
async fn capture_body(
    headers: &HeaderMap,
    mut body: Body,
    limit: u64,
    read_unknown_size: bool,
) -> Result<(Body, String), Response> {
    let exact = body.size_hint().exact();

    if is_binary(headers) {
        let text = match exact {
            Some(size) => format!("<{size} bytes binary message>"),
            None => "<binary message>".to_string(),
        };
        return Ok((body, text));
    }

    if exact.is_none() && !read_unknown_size {
        return Ok((body, "<streaming body>".to_string()));
    }

    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut chunks: Vec<Bytes> = Vec::new();
    let mut read = 0;
    let mut finished = false;

    while read < limit {
        match body.frame().await {
            None => {
                finished = true;
                break;
            }
            Some(Err(error)) => return Err(map_error(error)),
            Some(Ok(frame)) => {
                if let Ok(data) = frame.into_data() {
                    read += data.len();
                    chunks.push(data);
                }
            }
        }
    }

    let mut prefix = Vec::with_capacity(read.min(limit));

    for chunk in &chunks {
        let take = (limit - prefix.len()).min(chunk.len());
        prefix.extend_from_slice(&chunk[..take]);
    }

    let text = String::from_utf8_lossy(&prefix).into_owned();

    let body = if finished {
        Body::from(chunks.concat())
    } else {
        Body::from_stream(
            futures::stream::iter(chunks.into_iter().map(Ok::<_, axum::Error>))
                .chain(body.into_data_stream()),
        )
    };

    Ok((body, text))
}

#[allow(clippy::result_large_err)]
async fn inspect_request(
    uri: &Uri,
    limit: u64,
    request: Request,
) -> Result<(Request, Details<'static>), Response> {
    let (parts, body) = request.into_parts();
    let (body, mut text) = capture_body(&parts.headers, body, limit, true).await?;
    let path = uri.path();

    if path.contains("/login")
        || path.contains("/change_password")
        || (path.contains("/admin/user/") && path.contains("/add"))
    {
        mask_password(&mut text);
    }

    let details = Details {
        headers: Cow::Owned(parts.headers.clone()),
        body: text,
    };

    Ok((Request::from_parts(parts, body), details))
}

#[allow(clippy::result_large_err)]
async fn inspect_response(
    limit: u64,
    response: Response,
) -> Result<(Response, Details<'static>), Response> {
    let (mut parts, body) = response.into_parts();
    let exact = body.size_hint().exact();
    let (body, text) = capture_body(&parts.headers, body, limit, false).await?;

    if let Some(size) = exact
        && size > limit
        && !parts.headers.contains_key(CONTENT_LENGTH)
    {
        parts.headers.insert(CONTENT_LENGTH, size.into());
    }

    let details = Details {
        headers: Cow::Owned(parts.headers.clone()),
        body: text,
    };

    Ok((Response::from_parts(parts, body), details))
}

fn mask_password(body: &mut String) {
    const PASSWORD_PATTERNS: [&str; 2] = ["\"password\"", "\"new_password\""];
    const QUOTE_PATTERN: &str = "\"";

    for pattern in PASSWORD_PATTERNS {
        if let Some(starting_index) = body.find(pattern)
            && let Some(start) = body[starting_index + pattern.len()..].find(QUOTE_PATTERN)
        {
            let mut skip = false;
            let start = starting_index + pattern.len() + start;
            let mut end = start + 1;

            for c in body[start + 1..].chars() {
                end += c.len_utf8();

                if skip {
                    skip = false;
                } else if c == '\\' {
                    skip = true;
                } else if c == '"' {
                    break;
                }
            }

            *body = format!("{}\"***\"{}", &body[..start], &body[end..]);
        }
    }
}

fn map_error(error: AxumError) -> Response {
    let mut source = std::error::Error::source(&error);
    let mut status = StatusCode::BAD_REQUEST;

    while let Some(cause) = source {
        if cause.is::<http_body_util::LengthLimitError>() {
            status = StatusCode::PAYLOAD_TOO_LARGE;
            break;
        }

        source = cause.source();
    }

    let mut response = Response::new(Body::from(error.to_string()));
    *response.status_mut() = status;
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_db::ServerUser;
    use crate::user_id::UserId;
    use agdb_api::config_impl::ConfigImpl;
    use agplatform::test_platform::TestPlatform;
    use axum::Router;
    use axum::body::Bytes;
    use axum::http::HeaderMap;
    use axum::http::header::AUTHORIZATION;
    use axum::http::header::CONTENT_TYPE;
    use axum::middleware;
    use axum::routing::get;
    use axum::routing::post;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::Duration;
    use tower::Service;

    const TOKEN: &str = "alice-token";

    fn plain(line: &str) -> String {
        let mut out = String::new();
        let mut chars = line.chars();

        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }

        out
    }

    fn endless_body() -> Body {
        Body::from_stream(futures::stream::unfold((), |()| async {
            tokio::task::yield_now().await;
            Some((
                Ok::<_, std::io::Error>(Bytes::from_static(&[b'a'; 1024])),
                (),
            ))
        }))
    }

    async fn public() -> &'static str {
        "ok"
    }

    async fn user(_user: UserId) -> &'static str {
        "ok"
    }

    async fn echo(body: Bytes) -> String {
        body.len().to_string()
    }

    async fn take_three(mut body: Body) -> &'static str {
        for _ in 0..3 {
            body.frame().await;
        }

        "done"
    }

    async fn stream() -> Body {
        endless_body()
    }

    async fn binary() -> (HeaderMap, Vec<u8>) {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, agdb_api::BINARY_CONTENT_TYPE.parse().unwrap());
        (headers, vec![0; 5])
    }

    async fn app(log_body_limit: u64) -> Router {
        let state = crate::server_state::test_state_with(ConfigImpl {
            data_dir: "/data".to_string(),
            log_body_limit,
            ..crate::config::default_config()
        })
        .await;
        let alice = state
            .server_db
            .insert_user(ServerUser {
                db_id: None,
                username: "alice".to_string(),
                password: vec![],
                salt: vec![],
            })
            .await
            .unwrap();
        state
            .server_db
            .save_token(alice, TOKEN, "agent".to_string(), String::new())
            .await
            .unwrap();

        Router::new()
            .route("/public", get(public))
            .route("/user", get(user))
            .route("/echo", post(echo))
            .route("/take", post(take_three))
            .route("/stream", get(stream))
            .route("/binary", get(binary))
            .route("/broken", get(|| async { limited_response() }))
            .route(
                "/error",
                axum::routing::delete(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
            )
            .layer(middleware::from_fn_with_state(
                state.clone(),
                logger::<TestPlatform>,
            ))
            .with_state(state)
    }

    fn request(method: &str, uri: &str, body: Body) -> Request {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
            .body(body)
            .unwrap()
    }

    fn limited_response() -> Response {
        Response::new(Body::new(http_body_util::Limited::new(
            Body::from("abcdef"),
            2,
        )))
    }

    async fn call(app: &mut Router, request: Request) -> Response {
        tokio::time::timeout(Duration::from_secs(5), app.call(request))
            .await
            .expect("the logger must not wait for the whole body")
            .unwrap()
    }

    mod level {
        use super::*;

        #[test]
        fn level_should_decode_every_stored_value_and_default_to_info() {
            assert!(Level::from(1) == Level::Error);
            assert!(Level::from(2) == Level::Warn);
            assert!(Level::from(3) == Level::Info);
            assert!(Level::from(4) == Level::Debug);
            assert!(Level::from(0) == Level::Info);
        }

        #[test]
        fn level_should_order_by_verbosity() {
            assert!(Level::Error < Level::Warn);
            assert!(Level::Warn < Level::Info);
            assert!(Level::Info < Level::Debug);
        }
    }

    mod set_level {
        use super::*;

        #[test]
        fn set_level_should_change_the_current_level() {
            let _guard = LEVEL_LOCK.blocking_lock();

            set_level(LogLevelFilter::Warn);
            assert_eq!(current_level(), LogLevelFilter::Warn);
            set_level(LogLevelFilter::Info);
            assert_eq!(current_level(), LogLevelFilter::Info);
        }

        #[test]
        fn set_level_trace_should_map_to_debug() {
            let _guard = LEVEL_LOCK.blocking_lock();

            set_level(LogLevelFilter::Trace);

            assert_eq!(current_level(), LogLevelFilter::Debug);
            set_level(LogLevelFilter::Info);
        }

        #[test]
        fn set_level_off_should_disable_logging() {
            let _guard = LEVEL_LOCK.blocking_lock();

            set_level(LogLevelFilter::Off);

            assert_eq!(current_level(), LogLevelFilter::Off);
            assert!(!enabled(Level::Error));
            set_level(LogLevelFilter::Info);
        }
    }

    mod map_error {
        use super::*;

        #[tokio::test]
        async fn map_error_should_respond_with_bad_request_and_the_error_text() {
            let error = AxumError::new(anyhow::Error::msg("error"));

            let response = map_error(error);

            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(&body[..], b"error");
        }

        #[tokio::test]
        async fn map_error_length_limit_should_respond_with_payload_too_large() {
            let limited = http_body_util::Limited::new(Body::from(vec![0_u8; 10]), 5);
            let error = AxumError::new(limited.collect().await.unwrap_err());

            let response = map_error(error);

            assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        }
    }

    mod dropped_lines {
        use super::*;

        #[test]
        fn dropped_lines_before_the_writer_starts_should_be_zero() {
            assert_eq!(dropped_lines(), 0);
        }
    }

    mod debug_args {
        use super::*;

        #[test]
        fn debug_args_should_format_the_message_at_debug_level() {
            capture_start();
            debug_args(format_args!("{} rows", 2));
            let lines = capture_take();
            assert_eq!(lines.len(), 1);
            assert!(plain(&lines[0]).ends_with("DEBUG 2 rows\n"));
        }
    }

    mod emit {
        use super::*;

        #[test]
        fn emit_reentrant_should_preserve_each_message() {
            // GIVEN
            struct Nested;
            impl std::fmt::Display for Nested {
                fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    debug_args(format_args!("inner"));
                    out.write_str("outer")
                }
            }
            capture_start();

            // WHEN
            debug_args(format_args!("{Nested}"));

            // THEN
            let lines = capture_take();
            assert_eq!(lines.len(), 2);
            assert!(plain(&lines[0]).ends_with("DEBUG inner\n"));
            assert!(plain(&lines[1]).ends_with("DEBUG outer\n"));
        }

        #[test]
        fn emit_with_an_oversized_message_should_release_the_buffer() {
            // GIVEN
            let text = "a".repeat(KEPT_LINE_CAPACITY);
            capture_start();

            // WHEN
            debug_args(format_args!("{text}"));

            // THEN
            assert!(capture_take()[0].ends_with(&format!("{text}\n")));
            LINE.with_borrow(|buffer| assert_eq!(buffer.capacity(), 0));
        }
    }

    mod truncate {
        use super::*;

        #[test]
        fn truncate_should_cut_at_a_char_boundary_past_the_limit_only() {
            assert_eq!(truncate("abc".to_string(), 3), "abc");
            assert_eq!(truncate("abcd".to_string(), 3), "abc...");
            assert_eq!(truncate("aé".to_string(), 2), "a...");
        }
    }

    mod log_exec {
        use super::*;

        #[test]
        fn log_exec_failure_should_print_details_in_order() {
            let _guard = LEVEL_LOCK.blocking_lock();
            set_level(LogLevelFilter::Info);
            capture_start();

            log_exec(
                1,
                false,
                "action",
                5,
                12,
                Some("res".to_string()),
                Some("err".to_string()),
                &["note".to_string()],
            );

            let lines = capture_take();
            assert_eq!(lines.len(), 1);
            assert!(
                plain(&lines[0]).ends_with(
                    "WARN [1] EXEC action [5] 12μs\n  < R: res\n  < E: err\n  < !: note\n"
                )
            );
        }

        #[test]
        fn log_exec_success_at_info_should_print_nothing() {
            let _guard = LEVEL_LOCK.blocking_lock();
            set_level(LogLevelFilter::Info);
            capture_start();

            log_exec(1, true, "action", 5, 12, None, None, &[]);

            assert!(capture_take().is_empty());
        }
    }

    mod logger {
        use super::*;

        #[tokio::test]
        async fn logger_with_a_response_body_over_its_limit_should_report_and_log_the_body_error() {
            // GIVEN
            let _guard = LEVEL_LOCK.lock().await;
            let mut app = app(16).await;
            set_level(LogLevelFilter::Debug);
            capture_start();

            // WHEN
            let response = call(&mut app, request("GET", "/broken", Body::empty())).await;
            set_level(LogLevelFilter::Info);

            // THEN
            assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
            let lines = capture_take();
            assert_eq!(lines.len(), 1);
            assert!(plain(&lines[0]).contains("413 GET /broken"), "{lines:?}");
        }

        #[tokio::test]
        async fn logger_off_should_let_the_request_through_without_logging() {
            let _guard = LEVEL_LOCK.lock().await;
            let mut app = app(16).await;
            set_level(LogLevelFilter::Off);
            capture_start();
            let response = call(&mut app, request("GET", "/public", Body::empty())).await;
            set_level(LogLevelFilter::Info);
            assert_eq!(response.status(), StatusCode::OK);
            assert!(capture_take().is_empty());
        }

        #[tokio::test]
        async fn logger_error_should_log_a_server_error() {
            let _guard = LEVEL_LOCK.lock().await;
            // GIVEN a request whose handler fails inside the logging layer.
            let mut app = app(16).await;
            set_level(LogLevelFilter::Error);
            capture_start();

            // WHEN
            let level = current_level();
            let response = call(&mut app, request("DELETE", "/error", Body::empty())).await;
            set_level(LogLevelFilter::Info);

            // THEN
            assert_eq!(level, LogLevelFilter::Error);
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            let lines = capture_take();
            assert_eq!(lines.len(), 1);
            assert!(plain(&lines[0]).contains("500 DELETE /error"));
        }

        #[tokio::test]
        async fn logger_without_user_extractor_should_not_look_up_the_user() {
            let _guard = LEVEL_LOCK.lock().await;
            set_level(LogLevelFilter::Info);
            let mut app = app(0).await;
            capture_start();

            let response = call(&mut app, request("GET", "/public", Body::empty())).await;

            let lines = capture_take();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(lines.len(), 1);
            assert!(plain(&lines[0]).contains("200 GET /public"));
            assert!(!lines[0].contains("alice"));
        }

        #[tokio::test]
        async fn logger_with_user_extractor_should_print_the_user() {
            let _guard = LEVEL_LOCK.lock().await;
            set_level(LogLevelFilter::Info);
            let mut app = app(0).await;
            capture_start();

            call(&mut app, request("GET", "/user", Body::empty())).await;

            let lines = capture_take();
            assert_eq!(lines.len(), 1);
            assert!(plain(&lines[0]).contains("200 GET /user [alice]"));
        }

        #[tokio::test]
        async fn logger_warn_successful_request_should_print_nothing() {
            let _guard = LEVEL_LOCK.lock().await;
            set_level(LogLevelFilter::Warn);
            let mut app = app(0).await;
            capture_start();

            call(&mut app, request("GET", "/user", Body::empty())).await;
            set_level(LogLevelFilter::Info);

            assert!(capture_take().is_empty());
        }

        #[tokio::test]
        async fn logger_warn_client_error_should_print_the_user() {
            let _guard = LEVEL_LOCK.lock().await;
            set_level(LogLevelFilter::Warn);
            let mut app = app(0).await;
            capture_start();

            let response = call(&mut app, request("GET", "/missing", Body::empty())).await;
            set_level(LogLevelFilter::Info);

            let lines = capture_take();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert_eq!(lines.len(), 1);
            assert!(plain(&lines[0]).contains("404 GET /missing"));
        }

        #[tokio::test]
        async fn logger_debug_endless_request_body_should_stream_after_the_limit() {
            let _guard = LEVEL_LOCK.lock().await;
            set_level(LogLevelFilter::Debug);
            let mut app = app(16).await;
            capture_start();

            let response = call(&mut app, request("POST", "/take", endless_body())).await;
            set_level(LogLevelFilter::Info);

            let lines = capture_take();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(lines.len(), 1);
            assert!(plain(&lines[0]).contains("> [B]: aaaaaaaaaaaaaaaa\n"));
        }

        #[tokio::test]
        async fn logger_debug_known_request_body_should_pass_it_whole() {
            let _guard = LEVEL_LOCK.lock().await;
            set_level(LogLevelFilter::Debug);
            let mut app = app(16).await;
            capture_start();

            let response = call(
                &mut app,
                request("POST", "/echo", Body::from(vec![b'b'; 1000])),
            )
            .await;
            set_level(LogLevelFilter::Info);

            let body = response.into_body().collect().await.unwrap().to_bytes();
            let lines = capture_take();
            assert_eq!(&body[..], b"1000");
            assert!(plain(&lines[0]).contains("> [B]: bbbbbbbbbbbbbbbb\n"));
        }

        #[tokio::test]
        async fn logger_debug_streaming_response_should_not_be_collected() {
            let _guard = LEVEL_LOCK.lock().await;
            set_level(LogLevelFilter::Debug);
            let mut app = app(16).await;
            capture_start();

            let response = call(&mut app, request("GET", "/stream", Body::empty())).await;
            set_level(LogLevelFilter::Info);

            let mut body = response.into_body();
            let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
            let lines = capture_take();
            assert_eq!(frame.len(), 1024);
            assert!(plain(&lines[0]).contains("< [B]: <streaming body>\n"));
        }

        #[tokio::test]
        async fn logger_debug_binary_response_should_log_only_its_size() {
            let _guard = LEVEL_LOCK.lock().await;
            set_level(LogLevelFilter::Debug);
            let mut app = app(16).await;
            capture_start();

            let response = call(&mut app, request("GET", "/binary", Body::empty())).await;
            set_level(LogLevelFilter::Info);

            let body = response.into_body().collect().await.unwrap().to_bytes();
            let lines = capture_take();
            assert_eq!(&body[..], &[0; 5]);
            assert!(plain(&lines[0]).contains("< [B]: <5 bytes binary message>\n"));
        }

        #[tokio::test]
        async fn logger_debug_aborted_request_body_should_respond_bad_request_and_log_it() {
            // GIVEN
            let _guard = LEVEL_LOCK.lock().await;
            set_level(LogLevelFilter::Debug);
            let mut app = app(16).await;
            let body = Body::from_stream(futures::stream::iter([
                Ok(Bytes::from_static(b"abc")),
                Err(std::io::Error::other("client aborted")),
            ]));
            capture_start();

            // WHEN
            let response = call(&mut app, request("POST", "/echo", body)).await;
            set_level(LogLevelFilter::Info);

            // THEN
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let lines = capture_take();
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(plain(&lines[0]).contains("400 POST /echo"), "{lines:?}");
        }
    }

    mod capture_body {
        use super::*;

        #[tokio::test]
        async fn capture_body_should_exclude_trailers_from_the_logged_body() {
            let body =
                Body::new(Body::from("abc").with_trailers(async { Some(Ok(HeaderMap::new())) }));
            let (body, text) = capture_body(&HeaderMap::new(), body, 16, true)
                .await
                .unwrap();
            assert_eq!(text, "abc");
            assert_eq!(body.collect().await.unwrap().to_bytes(), "abc");
        }

        #[tokio::test]
        async fn capture_body_with_an_unknown_binary_size_should_leave_the_stream_unread() {
            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_TYPE, agdb_api::BINARY_CONTENT_TYPE.parse().unwrap());
            let (mut body, text) = capture_body(&headers, endless_body(), 16, true)
                .await
                .unwrap();
            assert_eq!(text, "<binary message>");
            assert_eq!(
                body.frame()
                    .await
                    .unwrap()
                    .unwrap()
                    .into_data()
                    .unwrap()
                    .len(),
                1024
            );
        }
    }

    mod inspect_request {
        use super::*;

        #[tokio::test]
        async fn inspect_request_for_admin_user_add_should_redact_the_log_and_preserve_the_body() {
            // GIVEN
            let uri = "/api/v1/admin/user/alice/add";
            let body = r#"{"password":"admin-secret"}"#;
            let request = request("POST", uri, Body::from(body));
            let uri = request.uri().clone();

            // WHEN
            let (request, details) = inspect_request(&uri, 128, request).await.unwrap();

            // THEN
            assert!(!details.body.contains("admin-secret"));
            assert!(details.body.contains("password"));
            assert_eq!(
                request.into_body().collect().await.unwrap().to_bytes(),
                body
            );
        }

        #[tokio::test]
        async fn inspect_request_with_a_broken_body_should_return_bad_request() {
            // GIVEN
            let body = Body::from_stream(futures::stream::iter([Err::<Bytes, _>(
                std::io::Error::other("body interrupted"),
            )]));
            let request = request("POST", "/echo", body);
            let uri = request.uri().clone();

            // WHEN
            let result = inspect_request(&uri, 128, request).await;

            // THEN
            assert_eq!(result.err().unwrap().status(), StatusCode::BAD_REQUEST);
        }
    }

    mod inspect_response {
        use super::*;

        #[tokio::test]
        async fn inspect_response_above_the_limit_should_keep_the_original_body_and_content_length()
        {
            let response = Response::new(Body::from("abcdef"));
            let (response, details) = inspect_response(2, response).await.unwrap();
            assert_eq!(details.body, "ab");
            assert_eq!(response.headers()[CONTENT_LENGTH], "6");
            assert_eq!(
                response.into_body().collect().await.unwrap().to_bytes(),
                "abcdef"
            );
        }
    }

    mod palette {
        use super::*;

        #[test]
        fn palette_terminal_should_use_color_codes() {
            let colors = palette(true);
            assert_eq!(
                plain(&format!("{}GET{}", colors.green, colors.reset)),
                "GET"
            );

            assert_eq!(colors.red, RED);
            assert_eq!(colors.reset, RESET);
        }

        #[test]
        fn palette_without_terminal_should_be_empty() {
            let colors = palette(false);

            assert_eq!(colors.red, "");
            assert_eq!(colors.dim, "");
            assert_eq!(colors.reset, "");
        }
    }

    struct SharedSink(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for SharedSink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct StallingSink {
        written: Arc<Mutex<Vec<u8>>>,
        entered: Option<std::sync::mpsc::SyncSender<()>>,
        release: std::sync::mpsc::Receiver<()>,
    }

    impl std::io::Write for StallingSink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Some(entered) = self.entered.take() {
                entered.send(()).unwrap();
                self.release.recv().unwrap();
            }

            self.written.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    mod line_queue {
        use super::*;

        #[test]
        fn line_queue_should_write_lines_in_order() {
            let written = Arc::new(Mutex::new(Vec::new()));
            let queue = LineQueue::new(8, SharedSink(written.clone())).unwrap();

            write_output(Some(&queue), "one\n");
            write_output(Some(&queue), "two\n");
            queue.flush();

            assert_eq!(&written.lock().unwrap()[..], b"one\ntwo\n");
            assert_eq!(queue.dropped(), 0);
        }

        #[test]
        fn line_queue_full_should_drop_lines_and_count_them() {
            let written = Arc::new(Mutex::new(Vec::new()));
            let (entered, entered_receiver) = std::sync::mpsc::sync_channel(1);
            let (release_sender, release) = std::sync::mpsc::channel();
            let sink = StallingSink {
                written: written.clone(),
                entered: Some(entered),
                release,
            };
            let queue = LineQueue::new(2, sink).unwrap();
            queue.send("first\n".to_string());
            entered_receiver.recv().unwrap();

            for i in 0..5 {
                queue.send(format!("line{i}\n"));
            }

            assert_eq!(queue.dropped(), 3);
            release_sender.send(()).unwrap();
            queue.flush();
            let text = String::from_utf8(written.lock().unwrap().clone()).unwrap();
            assert!(text.starts_with("first\nline0\nline1\n"));
            assert!(text.contains("3 log lines were dropped"));
            assert!(!text.contains("line2"));
        }

        mod flush {
            use super::*;

            #[test]
            fn flush_after_the_receiver_has_gone_should_return() {
                let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                let queue = LineQueue {
                    sender,
                    dropped: Arc::new(AtomicU64::new(0)),
                };
                drop(receiver);
                queue.flush();
            }
        }
    }

    mod mask_password {
        use super::*;

        #[test]
        fn mask_password_should_hide_the_login_password() {
            let mut body = r#"{ "username": "user", "password": "password" }"#.to_string();

            mask_password(&mut body);

            assert_eq!(body, r#"{ "username": "user", "password": "***" }"#);
        }

        #[test]
        fn mask_password_should_hide_escaped_quotes_and_backslashes() {
            let mut body = r#"{"password":"a\"b\\c","user":"alice"}"#.to_owned();
            mask_password(&mut body);
            assert_eq!(body, r#"{"password":"***","user":"alice"}"#);
        }

        #[test]
        fn mask_password_should_hide_the_user_credentials_password() {
            let mut body = r#"{ "password": "password" }"#.to_string();

            mask_password(&mut body);

            assert_eq!(body, r#"{ "password": "***" }"#);
        }

        #[test]
        fn mask_password_should_hide_both_passwords_of_a_password_change() {
            let mut body =
                r#"{ "password": "password", "new_password": "new_password" }"#.to_string();

            mask_password(&mut body);

            assert_eq!(body, r#"{ "password": "***", "new_password": "***" }"#);
        }
    }
}
