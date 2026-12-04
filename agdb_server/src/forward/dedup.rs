//! Execution of a forwarded write at most once. A follower names a write it forwards with an id
//! and sends it again under that id when it fails before the reply. The leader runs the first
//! request of an id and authorization in its own task, so it completes even if its connection
//! drops, and answers every request of them with its reply, kept for the retention after it
//! completed. A reply over the kept size answers only the first request, a later one is a 502.

use crate::server_state::ServerPlatform;
use agplatform::Clock;
use agplatform::Platform;
use axum::body::Body;
use axum::extract::Request;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::oneshot;
use tokio::sync::watch;

pub(crate) const FORWARD_ID: &str = "forward-id";
pub(crate) const RETENTION: Duration = Duration::from_secs(60);
pub(crate) const KEPT_BYTES: usize = 1024 * 1024;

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
            Ok(first) => first.await.map_or_else(|_| failed(), response),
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
    ) -> Result<oneshot::Receiver<Reply>, watch::Receiver<Option<Reply>>> {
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
            let reply = match axum::body::to_bytes(body, usize::MAX).await {
                Ok(body) => Reply {
                    status: parts.status,
                    headers: parts.headers,
                    body: Some(body),
                },
                Err(e) => Reply {
                    status: StatusCode::BAD_GATEWAY,
                    headers: HeaderMap::new(),
                    body: Some(format!("failed to read the reply: {e}").into()),
                },
            };
            let kept = Reply {
                body: reply.body.clone().filter(|body| body.len() <= KEPT_BYTES),
                ..reply.clone()
            };

            if let Some(execution) = lock(&executions).get_mut(&key) {
                execution.completed = Some(platform.clock().instant());
            }

            let _ = kept_sender.send(Some(kept));
            let _ = first_sender.send(reply);
        });

        Ok(first)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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
