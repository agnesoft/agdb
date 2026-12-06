use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use agdb::AgdbSerialize;
use agdb_api::BINARY_CONTENT_TYPE;
use axum::Json;
use axum::body::Bytes;
use axum::extract::FromRequest;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use serde::de::DeserializeOwned;

pub(crate) fn encode<T: AgdbSerialize>(value: &T) -> Vec<u8> {
    value.serialize()
}

pub(crate) fn decode<T: AgdbSerialize>(bytes: &[u8]) -> ServerResult<T> {
    let value = T::deserialize(bytes)?;
    let size = value.serialized_size();

    if size != bytes.len() as u64 {
        return Err(ServerError::from(format!(
            "message has {} bytes, expected {size}",
            bytes.len()
        )));
    }

    Ok(value)
}

/// Request body accepted as JSON or as agdb's binary serialization
/// ([`BINARY_CONTENT_TYPE`]), and the reply in the same encoding.
pub(crate) struct Negotiated<T> {
    pub(crate) value: T,
    pub(crate) binary: bool,
}

impl<S: Send + Sync, T: DeserializeOwned + AgdbSerialize> FromRequest<S> for Negotiated<T> {
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let binary = request
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|value| value == BINARY_CONTENT_TYPE);

        let value = if binary {
            let bytes = Bytes::from_request(request, state)
                .await
                .map_err(IntoResponse::into_response)?;
            decode(&bytes).map_err(|e| (StatusCode::BAD_REQUEST, e.description).into_response())?
        } else {
            Json::<T>::from_request(request, state)
                .await
                .map_err(IntoResponse::into_response)?
                .0
        };

        Ok(Self { value, binary })
    }
}

impl<T: serde::Serialize + AgdbSerialize> IntoResponse for Negotiated<T> {
    fn into_response(self) -> Response {
        if self.binary {
            (
                [(header::CONTENT_TYPE, BINARY_CONTENT_TYPE)],
                encode(&self.value),
            )
                .into_response()
        } else {
            Json(self.value).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod decode {
        use super::*;

        #[test]
        fn decode_should_return_the_encoded_value() {
            let value = vec![("owner".to_string(), Some(7_u64))];

            let decoded = decode::<Vec<(String, Option<u64>)>>(&encode(&value)).unwrap();

            assert_eq!(decoded, value);
            assert_eq!(decode::<u64>(&encode(&7_u64)).unwrap(), 7);
        }

        #[test]
        fn decode_trailing_bytes_should_fail() {
            let mut bytes = encode(&7_u64);
            bytes.push(0);

            assert!(decode::<u64>(&bytes).is_err());
        }

        #[test]
        fn decode_truncated_bytes_should_fail() {
            let bytes = encode(&7_u64);

            assert!(decode::<u64>(&bytes[..4]).is_err());
        }

        #[test]
        fn decode_wrong_type_should_fail() {
            assert!(decode::<Vec<u64>>(&encode(&u64::MAX)).is_err());
        }
    }

    mod negotiated {
        use super::*;

        mod from_request {
            use super::*;
            use axum::body::Body;

            #[tokio::test]
            async fn from_request_should_decode_each_encoding_and_report_invalid_bodies() {
                // GIVEN
                let cases = [
                    ("application/json", Body::from("7"), Ok((7, false))),
                    (
                        "application/json",
                        Body::from("!"),
                        Err(StatusCode::BAD_REQUEST),
                    ),
                    (
                        BINARY_CONTENT_TYPE,
                        Body::from(encode(&7_u64)),
                        Ok((7, true)),
                    ),
                    (
                        BINARY_CONTENT_TYPE,
                        Body::from("short"),
                        Err(StatusCode::BAD_REQUEST),
                    ),
                    (
                        BINARY_CONTENT_TYPE,
                        Body::from_stream(futures::stream::iter([Err::<Bytes, _>(
                            std::io::Error::other("body interrupted"),
                        )])),
                        Err(StatusCode::BAD_REQUEST),
                    ),
                ];

                for (content_type, body, expected) in cases {
                    let request = Request::builder()
                        .header(header::CONTENT_TYPE, content_type)
                        .body(body)
                        .unwrap();

                    // WHEN
                    let result = Negotiated::<u64>::from_request(request, &()).await;

                    // THEN
                    assert_eq!(
                        result
                            .map(|data| (data.value, data.binary))
                            .map_err(|error| error.status()),
                        expected,
                        "{content_type}",
                    );
                }
            }
        }
    }
}
