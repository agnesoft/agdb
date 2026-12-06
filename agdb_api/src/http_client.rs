use crate::AgdbApiError;
use crate::api_result::AgdbApiResult;
use crate::client::AgdbApiClient;
use agdb::AgdbSerialize;
use agdb::QueryResult;
use agdb::QueryType;
use reqwest::header::CONTENT_TYPE;
use reqwest::header::USER_AGENT;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

/// Content type of query batches and their results encoded with agdb's own
/// binary serialization instead of JSON. Servers that predate it answer 415.
/// The version is part of the content type so that a future format change
/// is negotiated the same way.
pub const BINARY_CONTENT_TYPE: &str = "application/vnd.agdb.api.v1";

/// Abstraction over HTTP verbs used by [`AgdbApi`](crate::AgdbApi).
/// Implement this trait to swap the transport layer.
#[allow(async_fn_in_trait)]
pub trait HttpClient {
    async fn delete(&self, uri: &str, token: &Option<String>) -> AgdbApiResult<u16>;
    async fn get<T: DeserializeOwned + Send>(
        &self,
        uri: &str,
        token: &Option<String>,
    ) -> AgdbApiResult<(u16, T)>;
    async fn post<T: Serialize + Send, R: DeserializeOwned + Send>(
        &self,
        uri: &str,
        json: Option<T>,
        token: &Option<String>,
    ) -> AgdbApiResult<(u16, R)>;
    async fn put<T: Serialize + Send>(
        &self,
        uri: &str,
        json: Option<T>,
        token: &Option<String>,
    ) -> AgdbApiResult<u16>;

    /// Posts a query batch to an `exec` or `exec_mut` endpoint. The default
    /// implementation sends JSON.
    async fn exec(
        &self,
        uri: &str,
        queries: &[QueryType],
        token: &Option<String>,
    ) -> AgdbApiResult<(u16, Vec<QueryResult>)> {
        self.post(uri, Some(queries), token).await
    }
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
}

impl AgdbApiClient for ReqwestClient {}

impl ReqwestClient {
    /// Creates a new client with default settings and the `"agdb_api"` user-agent.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self::with_client(reqwest::Client::new())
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
        }
    }

    async fn exec_negotiated(
        &self,
        uri: &str,
        queries: &[QueryType],
        token: &Option<String>,
    ) -> AgdbApiResult<(u16, Vec<QueryResult>)> {
        if !self.json_only.load(Ordering::Relaxed) {
            match self.send_queries(uri, queries, token, true).await {
                Err(e) if e.status == 415 => self.json_only.store(true, Ordering::Relaxed),
                result => return result,
            }
        }

        self.send_queries(uri, queries, token, false).await
    }

    async fn send_queries(
        &self,
        uri: &str,
        queries: &[QueryType],
        token: &Option<String>,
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
        let response = request.send().await.inspect_err(|_| {
            self.json_only.store(false, Ordering::Relaxed);
        })?;
        let status = response.status().as_u16();

        if !response.status().is_success() {
            if matches!(status, 502..=504) {
                self.json_only.store(false, Ordering::Relaxed);
            }

            return Err(AgdbApiError {
                status,
                description: response.text().await?,
            });
        }

        let binary_response = response
            .headers()
            .get(CONTENT_TYPE)
            .is_some_and(|value| value == BINARY_CONTENT_TYPE);
        let results = if binary_response {
            decode_results(&response.bytes().await?)?
        } else {
            response.json().await?
        };

        Ok((status, results))
    }
}

// Same layout as `Vec<QueryType>` without cloning the borrowed queries.
fn encode_queries(queries: &[QueryType]) -> Vec<u8> {
    let mut bytes = AgdbSerialize::serialize(&queries.len());

    for query in queries {
        bytes.extend(AgdbSerialize::serialize(query));
    }

    bytes
}

fn decode_results(bytes: &[u8]) -> AgdbApiResult<Vec<QueryResult>> {
    let results = <Vec<QueryResult> as AgdbSerialize>::deserialize(bytes)?;
    let size = AgdbSerialize::serialized_size(&results);

    if size != bytes.len() as u64 {
        return Err(AgdbApiError {
            status: 0,
            description: format!("query results have {} bytes, expected {size}", bytes.len()),
        });
    }

    Ok(results)
}

async fn decoded<T: DeserializeOwned>(response: reqwest::Response) -> AgdbApiResult<T> {
    let body = response.bytes().await?;

    Ok(if body.is_empty() {
        serde_json::from_value(serde_json::Value::default())?
    } else {
        serde_json::from_slice(&body)?
    })
}

impl HttpClient for ReqwestClient {
    async fn delete(&self, uri: &str, token: &Option<String>) -> AgdbApiResult<u16> {
        let mut request = self.client.delete(uri).header(USER_AGENT, &self.user_agent);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            Ok(status)
        } else {
            Err(AgdbApiError {
                status,
                description: response.text().await?,
            })
        }
    }

    async fn get<T: DeserializeOwned>(
        &self,
        uri: &str,
        token: &Option<String>,
    ) -> AgdbApiResult<(u16, T)> {
        let mut request = self.client.get(uri).header(USER_AGENT, &self.user_agent);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            Ok((status, decoded(response).await?))
        } else {
            Err(AgdbApiError {
                status,
                description: response.text().await?,
            })
        }
    }

    async fn post<T: Serialize, R: DeserializeOwned>(
        &self,
        uri: &str,
        json: Option<T>,
        token: &Option<String>,
    ) -> AgdbApiResult<(u16, R)> {
        let mut request = self.client.post(uri).header(USER_AGENT, &self.user_agent);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(json) = json {
            request = request.json(&json);
        }
        let response = request.send().await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            Ok((status, decoded(response).await?))
        } else {
            Err(AgdbApiError {
                status,
                description: response.text().await?,
            })
        }
    }

    async fn put<T: Serialize + Send>(
        &self,
        uri: &str,
        json: Option<T>,
        token: &Option<String>,
    ) -> AgdbApiResult<u16> {
        let mut request = self.client.put(uri).header(USER_AGENT, &self.user_agent);
        if let Some(json) = json {
            request = request.json(&json);
        }
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            Ok(status)
        } else {
            Err(AgdbApiError {
                status,
                description: response.text().await?,
            })
        }
    }

    async fn exec(
        &self,
        uri: &str,
        queries: &[QueryType],
        token: &Option<String>,
    ) -> AgdbApiResult<(u16, Vec<QueryResult>)> {
        self.exec_negotiated(uri, queries, token).await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use agdb::QueryBuilder;

    pub(crate) async fn serve(response: &'static str) -> String {
        use tokio::io::AsyncReadExt;
        use tokio::io::AsyncWriteExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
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
        });
        address
    }

    const CHUNKED: &str = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n7\r\n\"token\"\r\n0\r\n\r\n";
    const EMPTY: &str = "HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
    const UNAVAILABLE: &str =
        "HTTP/1.1 503 Service Unavailable\r\ncontent-length: 4\r\nconnection: close\r\n\r\nbusy";

    const INVALID_URI: &str = "http://[";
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

        mod send_queries {
            use super::*;

            #[tokio::test]
            async fn send_queries_should_decode_success_and_preserve_server_error() {
                let client = ReqwestClient::new();
                let token = Some("token".to_string());

                let address = serve(EMPTY_BINARY).await;
                let result = client
                    .send_queries(&address, &[], &token, true)
                    .await
                    .unwrap();
                assert_eq!(result, (200, vec![]));

                let address = serve(EMPTY_JSON).await;
                let result = client
                    .send_queries(&address, &[], &None, false)
                    .await
                    .unwrap();
                assert_eq!(result, (200, vec![]));

                let address = serve(UNAVAILABLE).await;
                let error = client
                    .send_queries(&address, &[], &None, true)
                    .await
                    .unwrap_err();
                assert_eq!(error.status, 503);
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
                    assert_eq!(client.delete(&address, &token).await.unwrap(), 200);

                    let address = serve(UNAVAILABLE).await;
                    let error = client.delete(&address, &None).await.unwrap_err();
                    assert_eq!(error.status, 503);
                    assert_eq!(error.description, "busy");
                }

                #[tokio::test]
                async fn delete_should_propagate_request_and_error_body_failures() {
                    let client = ReqwestClient::new();
                    let error = client.delete(INVALID_URI, &None).await.unwrap_err();
                    assert_eq!(error.description, "builder error");

                    let address = serve(TRUNCATED_ERROR).await;
                    let error = client.delete(&address, &None).await.unwrap_err();
                    assert_eq!(error.status, 500);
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
                    let result = ReqwestClient::new().exec(&address, &[], &None).await;

                    // THEN
                    assert!(result.is_err());
                }

                #[tokio::test]
                async fn exec_bad_response_should_propagate_the_body_error() {
                    let client = ReqwestClient::new();

                    for response in [TRUNCATED_ERROR, TRUNCATED_BINARY, INVALID_JSON] {
                        let address = serve(response).await;
                        let error = client.exec(&address, &[], &None).await.unwrap_err();
                        assert_eq!(error.status, 500);
                    }

                    let address = serve(INVALID_BINARY).await;
                    let error = client.exec(&address, &[], &None).await.unwrap_err();
                    assert_eq!(error.status, 0);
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
                        .get::<String>(&address, &Some("token".to_string()))
                        .await;

                    // THEN
                    assert_eq!(result.unwrap(), (200, "token".to_string()));
                }

                #[tokio::test]
                async fn get_should_propagate_request_body_and_json_failures() {
                    let client = ReqwestClient::new();
                    let error = client.get::<String>(INVALID_URI, &None).await.unwrap_err();
                    assert_eq!(error.description, "builder error");

                    for response in [TRUNCATED_ERROR, TRUNCATED_OK] {
                        let address = serve(response).await;
                        let error = client.get::<String>(&address, &None).await.unwrap_err();
                        assert_eq!(error.status, 500);
                    }

                    let address = serve(UNAVAILABLE).await;
                    let error = client.get::<String>(&address, &None).await.unwrap_err();
                    assert_eq!(error.status, 503);
                    assert_eq!(error.description, "busy");

                    for response in [EMPTY, INVALID_JSON] {
                        let address = serve(response).await;
                        let error = client.get::<String>(&address, &None).await.unwrap_err();
                        assert_eq!(error.status, 0);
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
                        .post::<(), String>(&address, Some(()), &Some("token".to_string()))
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
                        .post::<(), Option<String>>(&address, None, &None)
                        .await;

                    // THEN
                    assert_eq!(result.unwrap(), (200, None));
                }

                #[tokio::test]
                async fn post_should_propagate_request_and_body_failures() {
                    let client = ReqwestClient::new();
                    let error = client
                        .post::<(), String>(INVALID_URI, None, &None)
                        .await
                        .unwrap_err();
                    assert_eq!(error.description, "builder error");

                    for response in [TRUNCATED_ERROR, TRUNCATED_OK] {
                        let address = serve(response).await;
                        let error = client
                            .post::<(), String>(&address, None, &None)
                            .await
                            .unwrap_err();
                        assert_eq!(error.status, 500);
                    }

                    let address = serve(UNAVAILABLE).await;
                    let error = client
                        .post::<(), String>(&address, None, &None)
                        .await
                        .unwrap_err();
                    assert_eq!(error.status, 503);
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
                    assert_eq!(client.put(&address, Some(()), &token).await.unwrap(), 200);

                    let address = serve(UNAVAILABLE).await;
                    let error = client.put::<()>(&address, None, &None).await.unwrap_err();
                    assert_eq!(error.status, 503);
                    assert_eq!(error.description, "busy");
                }

                #[tokio::test]
                async fn put_should_propagate_request_and_error_body_failures() {
                    let client = ReqwestClient::new();
                    let error = client
                        .put::<()>(INVALID_URI, None, &None)
                        .await
                        .unwrap_err();
                    assert_eq!(error.description, "builder error");

                    let address = serve(TRUNCATED_ERROR).await;
                    let error = client.put::<()>(&address, None, &None).await.unwrap_err();
                    assert_eq!(error.status, 500);
                }
            }
        }
    }
}
