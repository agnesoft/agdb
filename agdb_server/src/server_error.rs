use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;

#[derive(Debug)]
pub(crate) struct ServerError {
    pub(crate) description: String,
    pub(crate) status: StatusCode,
}

pub(crate) type ServerResult<T = ()> = Result<T, ServerError>;
pub(crate) type ServerResponse<T = StatusCode> = Result<T, ServerError>;
pub(crate) type CommitIndexHeader = [(&'static str, String); 1];

impl IntoResponse for ServerError {
    fn into_response(self) -> Response {
        (self.status, self.description).into_response()
    }
}

impl<E: ToString> From<E> for ServerError {
    fn from(value: E) -> Self {
        Self {
            description: value.to_string(),
            status: StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl ServerError {
    pub(crate) fn new(status: StatusCode, description: &str) -> Self {
        Self {
            description: description.to_string(),
            status,
        }
    }
}

pub(crate) fn permission_denied(message: &str) -> ServerError {
    ServerError::new(
        StatusCode::FORBIDDEN,
        &format!("permission denied: {message}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    mod server_error {
        use super::*;

        #[test]
        fn server_error_should_implement_debug() {
            let debug = format!("{:?}", ServerError::from("my error"));

            assert!(debug.contains("my error"));
        }

        mod into_response {
            use super::*;

            #[test]
            fn into_response_should_use_the_status_of_the_error() {
                let response = ServerError::from("my error").into_response();

                assert_eq!(response.status(), 500);
            }
        }
    }
}
