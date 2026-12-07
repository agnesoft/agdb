use crate::AgdbApiError;
use crate::AgdbApiErrorKind;
use crate::api_result::AgdbApiResult;
use agdb::AgdbSerialize;
use agdb::QueryResult;
use agdb::QueryType;
use reqwest::header::CONTENT_TYPE;
use reqwest::header::USER_AGENT;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::Future;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Content type of query batches and their results encoded with agdb's own
/// binary serialization instead of JSON. Servers that predate it answer 415.
/// The version is part of the content type so that a future format change
/// is negotiated the same way.
pub const BINARY_CONTENT_TYPE: &str = "application/vnd.agdb.api.v1";

/// Transport of [`AgdbApi`](crate::AgdbApi): the HTTP requests it sends.
/// Implement it to swap the HTTP client or to mock the server. An error
/// status of the server is an [`AgdbApiError`] with the status.
pub trait HttpClient: Send + Sync {
    fn delete(
        &self,
        uri: &str,
        token: Option<&str>,
    ) -> impl Future<Output = AgdbApiResult<u16>> + Send;
    fn get<T: DeserializeOwned + Send>(
        &self,
        uri: &str,
        token: Option<&str>,
    ) -> impl Future<Output = AgdbApiResult<(u16, T)>> + Send;
    fn post<T: Serialize + Send, R: DeserializeOwned + Send>(
        &self,
        uri: &str,
        json: Option<T>,
        token: Option<&str>,
    ) -> impl Future<Output = AgdbApiResult<(u16, R)>> + Send;
    fn put<T: Serialize + Send>(
        &self,
        uri: &str,
        json: Option<T>,
        token: Option<&str>,
    ) -> impl Future<Output = AgdbApiResult<u16>> + Send;

    /// Posts a query batch to an `exec` or `exec_mut` endpoint, as JSON or
    /// as [`BINARY_CONTENT_TYPE`] (the server answers in the encoding of the
    /// request).
    fn exec(
        &self,
        uri: &str,
        queries: &[QueryType],
        token: Option<&str>,
    ) -> impl Future<Output = AgdbApiResult<(u16, Vec<QueryResult>)>> + Send;
}

/// Default [`HttpClient`] implementation backed by [`reqwest`].
///
/// Query batches are sent as [`BINARY_CONTENT_TYPE`]. If the server answers
/// 415 the client switches to JSON until the server becomes unreachable
/// (e.g. while it is restarted with a newer version).
pub struct ReqwestClient {
    pub client: reqwest::Client,
    pub user_agent: String,
    json_only: AtomicBool,
    retries: u32,
    retry_delay: Duration,
}

impl ReqwestClient {
    /// Creates a new client with the `"agdb_api"` user-agent and a
    /// [`reqwest::Client`] that connects within 10 s, keeps connections alive
    /// with TCP keepalive, never times out an established request and does
    /// not follow redirects.
    ///
    /// # Panics
    ///
    /// When the TLS backend cannot be initialized, as [`reqwest::Client::new`].
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self::with_client(
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .tcp_keepalive(Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("the TLS backend should initialize"),
        )
    }

    /// Creates a client from an existing [`reqwest::Client`] with the default `"agdb_api"` user-agent.
    pub fn with_client(client: reqwest::Client) -> Self {
        Self::with_user_agent(client, "agdb_api")
    }

    /// Creates a client from an existing [`reqwest::Client`] with a custom user-agent string.
    pub fn with_user_agent(client: reqwest::Client, user_agent: impl Into<String>) -> Self {
        Self {
            client,
            user_agent: user_agent.into(),
            json_only: AtomicBool::new(false),
            retries: 0,
            retry_delay: Duration::ZERO,
        }
    }

    /// Sends a request up to `retries` more times when it was not executed:
    /// the connection could not be established or the server answered 503.
    /// The first retry waits `delay` and every next one twice as long as the
    /// previous one, so a zero `delay` retries at once. No retries by default.
    pub fn with_retries(mut self, retries: u32, delay: Duration) -> Self {
        self.retries = retries;
        self.retry_delay = delay;
        self
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> AgdbApiResult<reqwest::Response> {
        let mut request = request;
        let mut retries = self.retries;
        let mut delay = self.retry_delay;

        loop {
            let next = if retries == 0 {
                None
            } else {
                request.try_clone()
            };
            let response = request.send().await;
            let not_executed = match &response {
                Ok(response) => response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE,
                Err(e) => e.is_connect(),
            };

            match next {
                Some(next) if not_executed => {
                    retries -= 1;
                    request = next;
                    tokio::time::sleep(delay).await;
                    delay = delay.saturating_mul(2);
                }
                _ => return Ok(response?),
            }
        }
    }

    async fn exec_negotiated(
        &self,
        uri: &str,
        queries: &[QueryType],
        token: Option<&str>,
    ) -> AgdbApiResult<(u16, Vec<QueryResult>)> {
        if !self.json_only.load(Ordering::Relaxed) {
            match self.send_queries(uri, queries, token, true).await {
                Err(e) if e.status == Some(415) => self.json_only.store(true, Ordering::Relaxed),
                result => return result,
            }
        }

        self.send_queries(uri, queries, token, false).await
    }

    async fn send_queries(
        &self,
        uri: &str,
        queries: &[QueryType],
        token: Option<&str>,
        binary: bool,
    ) -> AgdbApiResult<(u16, Vec<QueryResult>)> {
        let mut request = self.client.post(uri).header(USER_AGENT, &self.user_agent);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        request = if binary {
            request
                .header(CONTENT_TYPE, BINARY_CONTENT_TYPE)
                .body(encode_queries(queries))
        } else {
            request.json(queries)
        };
        let response = self.send(request).await.inspect_err(|_| {
            self.json_only.store(false, Ordering::Relaxed);
        })?;
        let status = response.status().as_u16();

        if !response.status().is_success() {
            if matches!(status, 502..=504) {
                self.json_only.store(false, Ordering::Relaxed);
            }

            return Err(error(response).await);
        }

        let binary_response = response
            .headers()
            .get(CONTENT_TYPE)
            .is_some_and(|value| value == BINARY_CONTENT_TYPE);
        let results = if binary_response {
            decode_results(body(response).await?.as_ref())?
        } else {
            serde_json::from_slice(body(response).await?.as_ref())?
        };

        Ok((status, results))
    }
}

// Same layout as `Vec<QueryType>` without cloning the borrowed queries.
fn encode_queries(queries: &[QueryType]) -> Vec<u8> {
    let size = queries
        .iter()
        .map(AgdbSerialize::serialized_size)
        .sum::<u64>()
        + AgdbSerialize::serialized_size(&queries.len());
    let mut bytes = Vec::with_capacity(size as usize);
    AgdbSerialize::serialize_into(&queries.len(), &mut bytes);

    for query in queries {
        AgdbSerialize::serialize_into(query, &mut bytes);
    }

    bytes
}

fn decode_results(bytes: &[u8]) -> AgdbApiResult<Vec<QueryResult>> {
    let (results, size) = <Vec<QueryResult> as AgdbSerialize>::deserialize_from(bytes)?;

    if size != bytes.len() {
        return Err(AgdbApiError::new(
            AgdbApiErrorKind::Decode,
            format!("query results have {} bytes, expected {size}", bytes.len()),
        ));
    }

    Ok(results)
}

/// The error of a response with an error status. The status is kept when
/// the body cannot be read.
async fn error(response: reqwest::Response) -> AgdbApiError {
    let status = response.status().as_u16();
    let description = match response.text().await {
        Ok(text) => text,
        Err(e) => e.to_string(),
    };

    AgdbApiError {
        kind: AgdbApiErrorKind::Status,
        status: Some(status),
        description,
    }
}

/// The body of a success response. The status is kept when the body cannot
/// be read.
async fn body(response: reqwest::Response) -> AgdbApiResult<impl AsRef<[u8]>> {
    let status = response.status().as_u16();

    response.bytes().await.map_err(|e| AgdbApiError {
        status: Some(status),
        ..e.into()
    })
}

async fn decoded<T: DeserializeOwned>(response: reqwest::Response) -> AgdbApiResult<T> {
    let body = body(response).await?;
    let body = body.as_ref();

    Ok(if body.is_empty() {
        serde_json::from_value(serde_json::Value::default())?
    } else {
        serde_json::from_slice(body)?
    })
}

impl HttpClient for ReqwestClient {
    async fn delete(&self, uri: &str, token: Option<&str>) -> AgdbApiResult<u16> {
        let mut request = self.client.delete(uri).header(USER_AGENT, &self.user_agent);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = self.send(request).await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            Ok(status)
        } else {
            Err(error(response).await)
        }
    }

    async fn get<T: DeserializeOwned>(
        &self,
        uri: &str,
        token: Option<&str>,
    ) -> AgdbApiResult<(u16, T)> {
        let mut request = self.client.get(uri).header(USER_AGENT, &self.user_agent);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = self.send(request).await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            Ok((status, decoded(response).await?))
        } else {
            Err(error(response).await)
        }
    }

    async fn post<T: Serialize, R: DeserializeOwned>(
        &self,
        uri: &str,
        json: Option<T>,
        token: Option<&str>,
    ) -> AgdbApiResult<(u16, R)> {
        let mut request = self.client.post(uri).header(USER_AGENT, &self.user_agent);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(json) = json {
            request = request.json(&json);
        }
        let response = self.send(request).await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            Ok((status, decoded(response).await?))
        } else {
            Err(error(response).await)
        }
    }

    async fn put<T: Serialize + Send>(
        &self,
        uri: &str,
        json: Option<T>,
        token: Option<&str>,
    ) -> AgdbApiResult<u16> {
        let mut request = self.client.put(uri).header(USER_AGENT, &self.user_agent);
        if let Some(json) = json {
            request = request.json(&json);
        }
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = self.send(request).await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            Ok(status)
        } else {
            Err(error(response).await)
        }
    }

    async fn exec(
        &self,
        uri: &str,
        queries: &[QueryType],
        token: Option<&str>,
    ) -> AgdbApiResult<(u16, Vec<QueryResult>)> {
        self.exec_negotiated(uri, queries, token).await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use agdb::QueryBuilder;

    /// Answers one connection with each of the `responses` in order and
    /// returns the address and the number of answered requests.
    pub(crate) async fn serve_all(
        responses: Vec<&'static str>,
    ) -> (String, tokio::task::JoinHandle<usize>) {
        use tokio::io::AsyncReadExt;
        use tokio::io::AsyncWriteExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let answered = tokio::spawn(async move {
            for response in &responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = vec![];
                let mut buffer = [0; 1024];

                let header_end = "\r\n\r\n".as_bytes();
                while !request.windows(header_end.len()).any(|w| w == header_end) {
                    let read = stream.read(&mut buffer).await.unwrap();
                    request.extend_from_slice(&buffer[..read]);
                }

                stream.write_all(response.as_bytes()).await.unwrap();
                stream.shutdown().await.unwrap();
            }

            responses.len()
        });

        (address, answered)
    }

    pub(crate) async fn serve(response: &'static str) -> String {
        serve_all(vec![response]).await.0
    }

    const CHUNKED: &str = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n7\r\n\"token\"\r\n0\r\n\r\n";
    const EMPTY: &str = "HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
    const UNAVAILABLE: &str =
        "HTTP/1.1 503 Service Unavailable\r\ncontent-length: 4\r\nconnection: close\r\n\r\nbusy";

    const INVALID_URI: &str = "http://[";
    const REDIRECT: &str = "HTTP/1.1 302 Found\r\nlocation: /elsewhere\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
    const TRUNCATED_OK: &str = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n!";
    const TRUNCATED_ERROR: &str =
        "HTTP/1.1 400 Bad Request\r\ncontent-length: 2\r\nconnection: close\r\n\r\n!";
    const INVALID_JSON: &str = "HTTP/1.1 200 OK\r\ncontent-length: 1\r\nconnection: close\r\n\r\n!";
    const TRUNCATED_BINARY: &str = "HTTP/1.1 200 OK\r\n\
        content-type: application/vnd.agdb.api.v1\r\n\
        content-length: 2\r\nconnection: close\r\n\r\n!";
    const INVALID_BINARY: &str = "HTTP/1.1 200 OK\r\n\
        content-type: application/vnd.agdb.api.v1\r\n\
        content-length: 1\r\nconnection: close\r\n\r\n!";
    const EMPTY_BINARY: &str = "HTTP/1.1 200 OK\r\n\
        content-type: application/vnd.agdb.api.v1\r\n\
        content-length: 8\r\nconnection: close\r\n\r\n\0\0\0\0\0\0\0\0";
    const EMPTY_JSON: &str = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n[]";

    mod encode_queries {
        use super::*;

        #[test]
        fn encode_queries_should_match_the_vec_layout() {
            let queries: Vec<QueryType> = vec![
                QueryBuilder::insert().nodes().count(1).query().into(),
                QueryBuilder::select().node_count().query().into(),
            ];

            assert_eq!(encode_queries(&queries), AgdbSerialize::serialize(&queries));
        }
    }

    mod decode_results {
        use super::*;

        #[test]
        fn decode_results_should_decode_the_vec_layout() {
            let bytes = AgdbSerialize::serialize(&vec![QueryResult::default()]);

            assert_eq!(
                decode_results(&bytes).unwrap(),
                vec![QueryResult::default()]
            );
        }

        #[test]
        fn decode_results_with_trailing_bytes_should_fail() {
            let mut bytes = AgdbSerialize::serialize(&vec![QueryResult::default()]);
            bytes.push(0);

            assert!(decode_results(&bytes).is_err());
        }

        #[test]
        fn decode_results_truncated_should_fail() {
            let bytes = AgdbSerialize::serialize(&vec![QueryResult::default()]);

            assert!(decode_results(&bytes[..4]).is_err());
        }
    }

    mod reqwest_client {
        use super::*;

        fn closed_address() -> String {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            drop(listener);
            address
        }

        mod new {
            use super::*;

            #[tokio::test]
            async fn new_should_not_follow_redirects() {
                let address = serve(REDIRECT).await;

                let error = ReqwestClient::new()
                    .get::<()>(&address, None)
                    .await
                    .unwrap_err();

                assert_eq!(error.status, Some(302));
            }
        }

        mod with_retries {
            use super::*;

            #[tokio::test]
            async fn with_retries_should_send_again_after_a_503_until_the_retries_run_out() {
                let client = ReqwestClient::new().with_retries(2, Duration::ZERO);

                let (address, answered) = serve_all(vec![UNAVAILABLE, UNAVAILABLE, EMPTY]).await;
                assert_eq!(client.delete(&address, None).await.unwrap(), 200);
                assert_eq!(answered.await.unwrap(), 3);

                let (address, answered) =
                    serve_all(vec![UNAVAILABLE, UNAVAILABLE, UNAVAILABLE]).await;
                let error = client
                    .post::<(), ()>(&address, Some(()), None)
                    .await
                    .unwrap_err();
                assert_eq!(error.status, Some(503));
                assert_eq!(answered.await.unwrap(), 3);
            }

            #[tokio::test]
            async fn with_retries_should_not_send_again_what_may_have_been_executed() {
                let client = ReqwestClient::new().with_retries(2, Duration::ZERO);

                let (address, answered) = serve_all(vec![TRUNCATED_ERROR, EMPTY]).await;
                assert_eq!(
                    client.delete(&address, None).await.unwrap_err().status,
                    Some(400)
                );
                assert_eq!(client.delete(&address, None).await.unwrap(), 200);
                assert_eq!(answered.await.unwrap(), 2);

                let error = client.get::<()>(INVALID_URI, None).await.unwrap_err();
                assert_eq!(error.description, "builder error");
            }

            #[tokio::test]
            async fn with_retries_should_double_the_delay_of_every_retry() {
                let delay = Duration::from_millis(50);
                let client = ReqwestClient::new().with_retries(2, delay);
                let (address, answered) = serve_all(vec![UNAVAILABLE, UNAVAILABLE, EMPTY]).await;
                let start = std::time::Instant::now();

                assert_eq!(client.delete(&address, None).await.unwrap(), 200);

                assert!(start.elapsed() >= delay * 3, "{:?}", start.elapsed());
                assert_eq!(answered.await.unwrap(), 3);
            }

            #[tokio::test]
            async fn with_retries_should_send_again_after_a_connect_failure() {
                let client = ReqwestClient::new().with_retries(1, Duration::from_millis(1));

                let error = client.exec(&closed_address(), &[], None).await.unwrap_err();

                assert_eq!(error.kind, AgdbApiErrorKind::Connect);
                assert!(error.is_retryable());
            }
        }

        mod send_queries {
            use super::*;

            #[tokio::test]
            async fn send_queries_should_decode_success_and_preserve_server_error() {
                let client = ReqwestClient::new();
                let token = Some("token".to_string());

                let address = serve(EMPTY_BINARY).await;
                let result = client
                    .send_queries(&address, &[], token.as_deref(), true)
                    .await
                    .unwrap();
                assert_eq!(result, (200, vec![]));

                let address = serve(EMPTY_JSON).await;
                let result = client
                    .send_queries(&address, &[], None, false)
                    .await
                    .unwrap();
                assert_eq!(result, (200, vec![]));

                let address = serve(UNAVAILABLE).await;
                let error = client
                    .send_queries(&address, &[], None, true)
                    .await
                    .unwrap_err();
                assert_eq!(error.status, Some(503));
                assert_eq!(error.description, "busy");
            }
        }

        mod http_client {
            use super::*;

            mod delete {
                use super::*;

                #[tokio::test]
                async fn delete_should_return_success_status_or_server_error() {
                    let client = ReqwestClient::new();
                    let token = Some("token".to_string());
                    let address = serve(EMPTY).await;
                    assert_eq!(
                        client.delete(&address, token.as_deref()).await.unwrap(),
                        200
                    );

                    let address = serve(UNAVAILABLE).await;
                    let error = client.delete(&address, None).await.unwrap_err();
                    assert_eq!(error.status, Some(503));
                    assert_eq!(error.description, "busy");
                }

                #[tokio::test]
                async fn delete_should_propagate_request_and_error_body_failures() {
                    let client = ReqwestClient::new();
                    let error = client.delete(INVALID_URI, None).await.unwrap_err();
                    assert_eq!(error.description, "builder error");

                    let address = serve(TRUNCATED_ERROR).await;
                    let error = client.delete(&address, None).await.unwrap_err();
                    assert_eq!(error.status, Some(400));
                }
            }

            mod exec {
                use super::*;

                #[tokio::test]
                async fn exec_unreachable_server_should_fail() {
                    // GIVEN
                    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                    let address = format!("http://{}", listener.local_addr().unwrap());
                    drop(listener);

                    // WHEN
                    let result = ReqwestClient::new().exec(&address, &[], None).await;

                    // THEN
                    assert!(result.is_err());
                }

                #[tokio::test]
                async fn exec_bad_response_should_propagate_the_body_error() {
                    let client = ReqwestClient::new();

                    for (response, status) in [
                        (TRUNCATED_ERROR, Some(400)),
                        (TRUNCATED_BINARY, Some(200)),
                        (TRUNCATED_OK, Some(200)),
                        (INVALID_JSON, None),
                    ] {
                        let address = serve(response).await;
                        let error = client.exec(&address, &[], None).await.unwrap_err();
                        assert_eq!(error.status, status);
                    }

                    let address = serve(INVALID_BINARY).await;
                    let error = client.exec(&address, &[], None).await.unwrap_err();
                    assert_eq!(error.status, None);
                }
            }

            mod get {
                use super::*;

                #[tokio::test]
                async fn get_chunked_body_should_decode_it() {
                    // GIVEN
                    let address = serve(CHUNKED).await;

                    // WHEN
                    let result = ReqwestClient::new()
                        .get::<String>(&address, Some("token"))
                        .await;

                    // THEN
                    assert_eq!(result.unwrap(), (200, "token".to_string()));
                }

                #[tokio::test]
                async fn get_should_propagate_request_body_and_json_failures() {
                    let client = ReqwestClient::new();
                    let error = client.get::<String>(INVALID_URI, None).await.unwrap_err();
                    assert_eq!(error.description, "builder error");

                    for (response, status) in
                        [(TRUNCATED_ERROR, Some(400)), (TRUNCATED_OK, Some(200))]
                    {
                        let address = serve(response).await;
                        let error = client.get::<String>(&address, None).await.unwrap_err();
                        assert_eq!(error.status, status);
                    }

                    let address = serve(UNAVAILABLE).await;
                    let error = client.get::<String>(&address, None).await.unwrap_err();
                    assert_eq!(error.status, Some(503));
                    assert_eq!(error.description, "busy");

                    for response in [EMPTY, INVALID_JSON] {
                        let address = serve(response).await;
                        let error = client.get::<String>(&address, None).await.unwrap_err();
                        assert_eq!(error.status, None);
                    }
                }
            }

            mod post {
                use super::*;

                #[tokio::test]
                async fn post_chunked_body_should_decode_it() {
                    // GIVEN
                    let address = serve(CHUNKED).await;

                    // WHEN
                    let result = ReqwestClient::new()
                        .post::<(), String>(&address, Some(()), Some("token"))
                        .await;

                    // THEN
                    assert_eq!(result.unwrap(), (200, "token".to_string()));
                }

                #[tokio::test]
                async fn post_empty_body_should_decode_null() {
                    // GIVEN
                    let address = serve(EMPTY).await;

                    // WHEN
                    let result = ReqwestClient::new()
                        .post::<(), Option<String>>(&address, None, None)
                        .await;

                    // THEN
                    assert_eq!(result.unwrap(), (200, None));
                }

                #[tokio::test]
                async fn post_should_propagate_request_and_body_failures() {
                    let client = ReqwestClient::new();
                    let error = client
                        .post::<(), String>(INVALID_URI, None, None)
                        .await
                        .unwrap_err();
                    assert_eq!(error.description, "builder error");

                    for (response, status) in
                        [(TRUNCATED_ERROR, Some(400)), (TRUNCATED_OK, Some(200))]
                    {
                        let address = serve(response).await;
                        let error = client
                            .post::<(), String>(&address, None, None)
                            .await
                            .unwrap_err();
                        assert_eq!(error.status, status);
                    }

                    let address = serve(UNAVAILABLE).await;
                    let error = client
                        .post::<(), String>(&address, None, None)
                        .await
                        .unwrap_err();
                    assert_eq!(error.status, Some(503));
                    assert_eq!(error.description, "busy");
                }
            }

            mod put {
                use super::*;

                #[tokio::test]
                async fn put_should_return_success_status_or_server_error() {
                    let client = ReqwestClient::new();
                    let token = Some("token".to_string());
                    let address = serve(EMPTY).await;
                    assert_eq!(
                        client
                            .put(&address, Some(()), token.as_deref())
                            .await
                            .unwrap(),
                        200
                    );

                    let address = serve(UNAVAILABLE).await;
                    let error = client.put::<()>(&address, None, None).await.unwrap_err();
                    assert_eq!(error.status, Some(503));
                    assert_eq!(error.description, "busy");
                }

                #[tokio::test]
                async fn put_should_propagate_request_and_error_body_failures() {
                    let client = ReqwestClient::new();
                    let error = client.put::<()>(INVALID_URI, None, None).await.unwrap_err();
                    assert_eq!(error.description, "builder error");

                    let address = serve(TRUNCATED_ERROR).await;
                    let error = client.put::<()>(&address, None, None).await.unwrap_err();
                    assert_eq!(error.status, Some(400));
                }
            }
        }
    }
}
