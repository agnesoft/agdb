//! Execution of a forwarded write at most once. A follower names a write it forwards with an id
//! and sends it again under that id when it fails before the reply. The leader runs the first
//! request of an id and authorization in its own task, so it completes even if its connection
//! drops. It streams the reply to that request, with its length if known, and keeps it for the
//! retention after it completed to answer the others. A reply over the kept size answers only the
//! first request, a later one is a 502.

use crate::server_state::ServerPlatform;
use agplatform::Clock;
use agplatform::Platform;
use axum::body::Body;
use axum::body::HttpBody;
use axum::extract::Request;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use futures::StreamExt;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::sync::watch;

pub(crate) const FORWARD_ID: &str = "forward-id";
pub(crate) const RETENTION: Duration = Duration::from_secs(60);
pub(crate) const KEPT_BYTES: usize = 1024 * 1024;
const CHUNKS: usize = 16;

#[derive(Clone)]
struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Option<bytes::Bytes>,
}

struct Execution {
    reply: watch::Receiver<Option<Reply>>,
    completed: Option<Instant>,
}

type Executions = Arc<Mutex<HashMap<(String, String), Execution>>>;
type Chunks = mpsc::Receiver<Result<bytes::Bytes, axum::Error>>;
type First = (StatusCode, HeaderMap, Chunks);

pub(crate) struct Dedup<P> {
    platform: Arc<P>,
    executions: Executions,
}

impl<P: ServerPlatform> Dedup<P> {
    pub(crate) fn new(platform: Arc<P>) -> Self {
        Self {
            platform,
            executions: Arc::default(),
        }
    }

    pub(crate) async fn run(&self, id: String, request: Request, next: Next) -> Response {
        let authorization = request
            .headers()
            .get("authorization")
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
            .unwrap_or_default();

        match self.start((id, authorization), request, next) {
            Ok(first) => first.await.map_or_else(|_| failed(), streamed),
            Err(mut kept) => match kept.wait_for(Option::is_some).await {
                Ok(reply) => reply.clone().map_or_else(failed, response),
                Err(_) => failed(),
            },
        }
    }

    fn start(
        &self,
        key: (String, String),
        request: Request,
        next: Next,
    ) -> Result<oneshot::Receiver<First>, watch::Receiver<Option<Reply>>> {
        let now = self.platform.clock().instant();
        let mut executions = lock(&self.executions);
        executions.retain(|_, e| match e.completed {
            Some(at) => now < at + RETENTION,
            None => e.reply.has_changed().is_ok(),
        });

        if let Some(execution) = executions.get(&key) {
            return Err(execution.reply.clone());
        }

        let (kept_sender, kept) = watch::channel(None);
        let (first_sender, first) = oneshot::channel();
        executions.insert(
            key.clone(),
            Execution {
                reply: kept,
                completed: None,
            },
        );
        drop(executions);
        let executions = self.executions.clone();
        let platform = self.platform.clone();

        tokio::spawn(async move {
            let (parts, body) = next.run(request).await.into_parts();
            let (chunk_sender, chunks) = mpsc::channel(CHUNKS);
            let mut headers = parts.headers.clone();

            if let Some(length) = body.size_hint().exact() {
                headers.insert(axum::http::header::CONTENT_LENGTH, length.into());
            }

            let mut first = first_sender
                .send((parts.status, headers, chunks))
                .is_ok()
                .then_some(chunk_sender);
            let mut kept_parts = Some(vec![]);
            let mut kept_len = 0;
            let mut body = body.into_data_stream();

            let kept_body = loop {
                match body.next().await {
                    Some(Ok(chunk)) => {
                        kept_len += chunk.len();

                        if kept_len > KEPT_BYTES {
                            kept_parts = None;
                        } else if let Some(parts) = &mut kept_parts {
                            parts.push(chunk.clone());
                        }

                        if let Some(sender) = &first
                            && sender.send(Ok(chunk)).await.is_err()
                        {
                            first = None;
                        }

                        if first.is_none() && kept_parts.is_none() {
                            break Ok(None);
                        }
                    }
                    Some(Err(e)) => {
                        let message = format!("failed to read the reply: {e}");

                        if let Some(sender) = &first {
                            let _ = sender.send(Err(e)).await;
                        }

                        break Err(message);
                    }
                    None => break Ok(kept_parts.map(concat)),
                }
            };
            let kept = match kept_body {
                Ok(body) => Reply {
                    status: parts.status,
                    headers: parts.headers,
                    body,
                },
                Err(message) => Reply {
                    status: StatusCode::BAD_GATEWAY,
                    headers: HeaderMap::new(),
                    body: Some(message.into()),
                },
            };

            if let Some(execution) = lock(&executions).get_mut(&key) {
                execution.completed = Some(platform.clock().instant());
            }

            let _ = kept_sender.send(Some(kept));
        });

        Ok(first)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn concat(parts: Vec<bytes::Bytes>) -> bytes::Bytes {
    match <[_; 1]>::try_from(parts) {
        Ok([part]) => part,
        Err(parts) => parts.concat().into(),
    }
}

fn streamed((status, headers, chunks): First) -> Response {
    let chunks = futures::stream::unfold(chunks, |mut chunks| async move {
        chunks.recv().await.map(|chunk| (chunk, chunks))
    });
    let mut response = Response::new(Body::from_stream(chunks));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

fn response(reply: Reply) -> Response {
    let Some(body) = reply.body else {
        return bad_gateway("the forwarded request was executed, its reply is no longer kept");
    };
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = reply.status;
    *response.headers_mut() = reply.headers;
    response
}

fn failed() -> Response {
    bad_gateway("the forwarded request failed, it may or may not have been executed")
}

fn bad_gateway(message: &'static str) -> Response {
    let mut response = Response::new(Body::from(message));
    *response.status_mut() = StatusCode::BAD_GATEWAY;
    response
}
