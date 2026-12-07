//! Delivery of messages to the other nodes of a cluster.
//!
//! A transport sends one message to a peer and returns its reply, or fails as unreachable. It
//! neither retries nor times out: the node bounds every send by the rpc timeout and abandons it by
//! dropping the future, and the leader keeps at most one request in flight per follower stream.
//! It also fetches a staged snapshot of a peer, passing the frames of `snapshot::serve` to a sink
//! as they arrive, the sink holding the stream back while full. The node bounds a fetch by the rpc
//! timeout without data and abandons it by dropping the future or the sink.
//!
//! `HttpTransport` posts the packed message as `application/octet-stream` to the full URL of
//! the cluster route of the peer, with a bearer token if one is set. A message of a leader names its
//! sender and term in the `cluster-from` and `cluster-term` headers, known before its body arrives,
//! a vote or a pre-vote names neither. The route of the host unpacks the body, passes it to
//! `Node::handle` and returns the serialized reply. A failed request, a non-success status or a
//! reply that does not decode is unreachable. It fetches with a get of
//! `<route>/snapshot/<id>?offset=<offset>`, the route of the host streaming `snapshot::serve`.

use crate::cluster::log_store::Data;
use crate::cluster::log_store::Key;
use crate::cluster::message::Body;
use crate::cluster::message::Message;
use crate::cluster::message::Reply;
use crate::cluster::message::decode;
use crate::cluster::message::pack_blocking;
use crate::cluster::raft::StreamError;
use agplatform::BoxFuture;
use agplatform::HttpRequest;
use agplatform::Platform;
use agplatform::Request;
use agplatform::interceptor::Sink;
use std::future::Future;
use tokio::sync::mpsc;

pub(crate) const FROM_HEADER: &str = "cluster-from";
pub(crate) const TERM_HEADER: &str = "cluster-term";

pub trait Transport<T: Data, R: Key>: Send + Sync + 'static {
    fn send(
        &self,
        peer: u64,
        message: Message<T, R>,
    ) -> impl Future<Output = Result<Reply<R>, StreamError>> + Send;

    fn fetch(
        &self,
        peer: u64,
        id: u64,
        offset: u64,
        sink: mpsc::Sender<Vec<u8>>,
    ) -> impl Future<Output = Result<(), StreamError>> + Send;
}

pub struct HttpTransport<P: Platform> {
    platform: P,
    addresses: Vec<String>,
    token: Option<String>,
}

impl<P: Platform> HttpTransport<P> {
    pub fn new(platform: P, addresses: Vec<String>, token: Option<String>) -> Self {
        Self {
            platform,
            addresses,
            token,
        }
    }
}

fn unreachable(error: impl std::fmt::Display) -> StreamError {
    StreamError::Unreachable(error.to_string())
}

struct FetchSink(mpsc::Sender<Vec<u8>>);

impl Sink<HttpRequest> for FetchSink {
    fn write<'a>(&'a mut self, (): (), data: &'a [u8]) -> BoxFuture<'a, agplatform::Result> {
        Box::pin(async move {
            self.0
                .send(data.to_vec())
                .await
                .map_err(|_| agplatform::Error::other("the fetch was dropped"))
        })
    }
}

impl<T: Data, R: Key, P: Platform + 'static> Transport<T, R> for HttpTransport<P> {
    fn send(
        &self,
        peer: u64,
        message: Message<T, R>,
    ) -> impl Future<Output = Result<Reply<R>, StreamError>> + Send {
        let request = self.platform.request();
        let address = self.addresses.get(peer as usize).cloned();
        let client = request.client();
        let token = self.token.clone();

        async move {
            let address = address.ok_or_else(|| unreachable(format!("no address of {peer}")))?;
            let mut builder = client
                .map_err(unreachable)?
                .post(address)
                .header("content-type", "application/octet-stream");

            if matches!(
                message.body,
                Body::Append { .. } | Body::Snapshot { .. } | Body::Resource { .. }
            ) {
                builder = builder
                    .header(FROM_HEADER, message.from)
                    .header(TERM_HEADER, message.term);
            }

            builder = builder.body(pack_blocking(message).await);

            if let Some(token) = token {
                builder = builder.bearer_auth(token);
            }

            let output = request.send_async(builder).await.map_err(unreachable)?;
            decode(&output.body).map_err(|e| unreachable(e.0))
        }
    }

    fn fetch(
        &self,
        peer: u64,
        id: u64,
        offset: u64,
        sink: mpsc::Sender<Vec<u8>>,
    ) -> impl Future<Output = Result<(), StreamError>> + Send {
        let request = self.platform.request();
        let address = self.addresses.get(peer as usize).cloned();
        let client = request.client();
        let token = self.token.clone();

        async move {
            let address = address.ok_or_else(|| unreachable(format!("no address of {peer}")))?;
            let mut builder = client
                .map_err(unreachable)?
                .get(format!("{address}/snapshot/{id}?offset={offset}"));

            if let Some(token) = token {
                builder = builder.bearer_auth(token);
            }

            request
                .send_async_with_sink(builder, &mut FetchSink(sink))
                .await
                .map(|_| ())
                .map_err(unreachable)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::message::LogId;
    use crate::cluster::message::Outcomes;
    use crate::cluster::message::ReplyBody;
    use crate::cluster::message::encode;
    use crate::cluster::message::pack;
    use agplatform::RequestOutput;
    use agplatform::test_platform::TestPlatform;
    use std::sync::Arc;

    fn message() -> Message<u64, u64> {
        Message {
            hash: 7,
            from: 0,
            to: 1,
            term: 2,
            body: Body::PreVote {
                last: LogId { index: 3, term: 1 },
            },
        }
    }

    fn reply() -> Reply<u64> {
        Reply {
            hash: 7,
            from: 1,
            term: 2,
            body: ReplyBody::Granted,
            applied: 3,
            faults: vec![],
            needs_snapshot: false,
            reconciled: 0,
        }
    }

    fn transport(platform: &Arc<TestPlatform>) -> HttpTransport<Arc<TestPlatform>> {
        HttpTransport::new(
            platform.clone(),
            vec![
                "http://n0/cluster".to_string(),
                "http://n1/cluster".to_string(),
            ],
            Some("secret".to_string()),
        )
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    mod http_transport {
        use super::*;

        mod transport {
            use super::*;

            mod send {
                use super::*;

                #[test]
                fn send_should_post_the_message_and_decode_the_reply() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_response(
                        "n1",
                        RequestOutput {
                            success: true,
                            status: 200,
                            body: encode(&reply()),
                            ..Default::default()
                        },
                    );

                    // WHEN
                    let result = block_on(transport(&platform).send(1, message()));

                    // THEN
                    assert_eq!(result, Ok(reply()));
                    let calls = platform.request().call_details();
                    assert_eq!(calls.len(), 1);
                    assert_eq!(calls[0].method, "POST");
                    assert_eq!(calls[0].url, "http://n1/cluster");
                    assert_eq!(calls[0].body, pack(&message()));
                    assert_eq!(
                        calls[0].headers.get("authorization").unwrap(),
                        "Bearer secret"
                    );
                    assert!(calls[0].headers.get(FROM_HEADER).is_none());
                    assert!(calls[0].headers.get(TERM_HEADER).is_none());
                }

                #[test]
                fn send_of_an_append_should_name_its_sender_and_term() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_response(
                        "n1",
                        RequestOutput {
                            success: true,
                            status: 200,
                            body: encode(&reply()),
                            ..Default::default()
                        },
                    );
                    let message = Message {
                        body: Body::Append {
                            prev: LogId::default(),
                            entries: vec![],
                            commit: 0,
                            outcomes: Outcomes::default(),
                            view: vec![],
                        },
                        ..message()
                    };

                    // WHEN
                    let result = block_on(transport(&platform).send(1, message));

                    // THEN
                    assert_eq!(result, Ok(reply()));
                    let calls = platform.request().call_details();
                    assert_eq!(calls[0].headers.get(FROM_HEADER).unwrap(), "0");
                    assert_eq!(calls[0].headers.get(TERM_HEADER).unwrap(), "2");
                }

                #[test]
                fn send_of_a_failed_status_should_be_unreachable() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_response(
                        "n1",
                        RequestOutput {
                            success: false,
                            status: 503,
                            ..Default::default()
                        },
                    );

                    // WHEN
                    let result = block_on(transport(&platform).send(1, message()));

                    // THEN
                    assert!(
                        matches!(result, Err(StreamError::Unreachable(e)) if e.contains("503"))
                    );
                }

                #[test]
                fn send_of_a_malformed_reply_should_be_unreachable() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_response(
                        "n1",
                        RequestOutput {
                            success: true,
                            status: 200,
                            body: vec![1, 2, 3],
                            ..Default::default()
                        },
                    );

                    // WHEN
                    let result = block_on(transport(&platform).send(1, message()));

                    // THEN
                    assert!(matches!(result, Err(StreamError::Unreachable(_))));
                }

                #[test]
                fn send_without_a_token_should_not_authorize() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_response(
                        "n1",
                        RequestOutput {
                            success: true,
                            status: 200,
                            body: encode(&reply()),
                            ..Default::default()
                        },
                    );
                    let transport = HttpTransport::new(
                        platform.clone(),
                        vec![
                            "http://n0/cluster".to_string(),
                            "http://n1/cluster".to_string(),
                        ],
                        None,
                    );

                    // WHEN
                    let result = block_on(transport.send(1, message()));

                    // THEN
                    assert_eq!(result, Ok(reply()));
                    let calls = platform.request().call_details();
                    assert!(!calls[0].headers.contains_key("authorization"));
                }

                #[test]
                fn send_of_a_failing_client_should_be_unreachable() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_client_failure(true);

                    // WHEN
                    let result = block_on(transport(&platform).send(1, message()));

                    // THEN
                    assert!(matches!(result, Err(StreamError::Unreachable(_))));
                }

                #[test]
                fn send_to_an_unknown_peer_should_be_unreachable() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());

                    // WHEN
                    let result = block_on(transport(&platform).send(5, message()));

                    // THEN
                    assert_eq!(
                        result,
                        Err(StreamError::Unreachable("no address of 5".to_string()))
                    );
                }
            }

            mod fetch {
                use super::*;

                fn fetched(
                    transport: &HttpTransport<Arc<TestPlatform>>,
                    peer: u64,
                ) -> (Result<(), StreamError>, Vec<u8>) {
                    block_on(async {
                        let (sink, mut received) = mpsc::channel(16);
                        let result =
                            Transport::<u64, u64>::fetch(transport, peer, 5, 7, sink).await;
                        let mut data = vec![];

                        while let Some(piece) = received.recv().await {
                            data.extend(piece);
                        }

                        (result, data)
                    })
                }

                #[test]
                fn fetch_should_get_the_snapshot_from_the_offset_into_the_sink() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_response(
                        "n1",
                        RequestOutput {
                            success: true,
                            status: 200,
                            body: b"frames".to_vec(),
                            ..Default::default()
                        },
                    );

                    // WHEN
                    let (result, data) = fetched(&transport(&platform), 1);

                    // THEN
                    assert_eq!(result, Ok(()));
                    assert_eq!(data, b"frames");
                    let calls = platform.request().call_details();
                    assert_eq!(calls.len(), 1);
                    assert_eq!(calls[0].method, "GET");
                    assert_eq!(calls[0].url, "http://n1/cluster/snapshot/5?offset=7");
                    assert_eq!(
                        calls[0].headers.get("authorization").unwrap(),
                        "Bearer secret"
                    );
                }

                #[test]
                fn fetch_of_a_failed_status_should_be_unreachable() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_response(
                        "n1",
                        RequestOutput {
                            success: false,
                            status: 404,
                            ..Default::default()
                        },
                    );

                    // WHEN
                    let (result, _) = fetched(&transport(&platform), 1);

                    // THEN
                    assert!(
                        matches!(result, Err(StreamError::Unreachable(e)) if e.contains("404"))
                    );
                }

                #[test]
                fn fetch_of_a_dropped_sink_should_be_unreachable() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_response(
                        "n1",
                        RequestOutput {
                            success: true,
                            status: 200,
                            body: b"frames".to_vec(),
                            ..Default::default()
                        },
                    );
                    let (sink, received) = mpsc::channel(16);
                    drop(received);

                    // WHEN
                    let result = block_on(Transport::<u64, u64>::fetch(
                        &transport(&platform),
                        1,
                        5,
                        7,
                        sink,
                    ));

                    // THEN
                    assert!(matches!(result, Err(StreamError::Unreachable(_))));
                }

                #[test]
                fn fetch_without_a_token_should_not_authorize() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_response(
                        "n0",
                        RequestOutput {
                            success: true,
                            status: 200,
                            ..Default::default()
                        },
                    );
                    let transport = HttpTransport::new(
                        platform.clone(),
                        vec!["http://n0/cluster".to_string()],
                        None,
                    );

                    // WHEN
                    let (result, _) = fetched(&transport, 0);

                    // THEN
                    assert_eq!(result, Ok(()));
                    let calls = platform.request().call_details();
                    assert!(!calls[0].headers.contains_key("authorization"));
                }

                #[test]
                fn fetch_of_a_failing_client_should_be_unreachable() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    platform.request().set_client_failure(true);

                    // WHEN
                    let (result, _) = fetched(&transport(&platform), 1);

                    // THEN
                    assert!(matches!(result, Err(StreamError::Unreachable(_))));
                }

                #[test]
                fn fetch_from_an_unknown_peer_should_be_unreachable() {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());

                    // WHEN
                    let (result, _) = fetched(&transport(&platform), 5);

                    // THEN
                    assert_eq!(
                        result,
                        Err(StreamError::Unreachable("no address of 5".to_string()))
                    );
                }
            }
        }
    }
}
