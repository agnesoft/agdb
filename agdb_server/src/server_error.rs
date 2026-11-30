use crate::error_code::ErrorCode;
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

// WHY: a blanket impl over `ToString` cannot single out storage errors, every source type maps explicitly.
macro_rules! internal_error {
    ($($error:ty),* $(,)?) => {
        $(impl From<$error> for ServerError {
            fn from(value: $error) -> Self {
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, &value.to_string())
            }
        })*
    };
}

internal_error!(
    &str,
    String,
    agdb::DbError,
    agplatform::reqwest::Error,
    serde_json::Error,
    std::array::TryFromSliceError,
    std::time::SystemTimeError,
    tokio::sync::oneshot::error::RecvError,
    tokio::task::JoinError,
);

impl<T> From<tokio::sync::mpsc::error::SendError<T>> for ServerError {
    fn from(value: tokio::sync::mpsc::error::SendError<T>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, &value.to_string())
    }
}

impl From<std::io::Error> for ServerError {
    fn from(value: std::io::Error) -> Self {
        storage_error(&value.to_string())
    }
}

impl From<agplatform::Error> for ServerError {
    fn from(value: agplatform::Error) -> Self {
        match value.kind() {
            agplatform::ErrorKind::Fs => storage_error(&value.to_string()),
            _ => Self::new(StatusCode::INTERNAL_SERVER_ERROR, &value.to_string()),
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

pub(crate) fn storage_error(message: &str) -> ServerError {
    ServerError::new(
        ErrorCode::StorageError.into(),
        &format!("{}: {message}", ErrorCode::StorageError.as_str()),
    )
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

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_io_error_should_return_storage_error() {
                    let error = ServerError::from(std::io::Error::other("disk"));

                    assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
                    assert_eq!(error.description, "storage error: disk");
                }

                #[test]
                fn from_fs_error_should_return_storage_error() {
                    let error = ServerError::from(agplatform::Error::fs("disk"));

                    assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
                    assert_eq!(error.description, "storage error: [Fs] disk");
                }

                #[test]
                fn from_other_platform_error_should_return_internal_error() {
                    let error = ServerError::from(agplatform::Error::other("other"));

                    assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
                }

                #[test]
                fn from_send_error_should_return_internal_error() {
                    let error = ServerError::from(tokio::sync::mpsc::error::SendError(()));

                    assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
                }
            }
        }
    }
}
