//! The error of a request or an action. A fault is an error of this node only, e.g. of its
//! storage, rather than of the request, so a replicated action ending in one is resynced from the
//! leader instead of being answered with it.

use crate::error_code::ErrorCode;
use agdb::DbError;
use agdb::DbErrorCategory;
use agdb::DbErrorType;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;

#[derive(Debug)]
pub(crate) struct ServerError {
    pub(crate) description: String,
    pub(crate) status: StatusCode,
    fault: bool,
}

pub(crate) type ServerResult<T = ()> = Result<T, ServerError>;
pub(crate) type ServerResponse<T = StatusCode> = Result<T, ServerError>;
pub(crate) type CommitIndexHeader = [(&'static str, String); 1];

impl IntoResponse for ServerError {
    fn into_response(self) -> Response {
        (self.status, self.description).into_response()
    }
}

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
    agplatform::reqwest::Error,
    serde_json::Error,
    std::time::SystemTimeError,
    tokio::sync::oneshot::error::RecvError,
);

impl From<tokio::task::JoinError> for ServerError {
    fn from(value: tokio::task::JoinError) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            &format!("blocking task did not complete: {value}"),
        )
    }
}

impl<T> From<tokio::sync::mpsc::error::SendError<T>> for ServerError {
    fn from(value: tokio::sync::mpsc::error::SendError<T>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, &value.to_string())
    }
}

impl From<DbError> for ServerError {
    fn from(value: DbError) -> Self {
        if is_storage_full(&value) {
            storage_full(storage_description(&value))
        } else if is_storage(&value) {
            storage_error(storage_description(&value))
        } else {
            Self::new(StatusCode::INTERNAL_SERVER_ERROR, &value.to_string())
        }
    }
}

impl From<std::io::Error> for ServerError {
    fn from(value: std::io::Error) -> Self {
        if is_full(value.kind()) {
            storage_full(&value.to_string())
        } else {
            storage_error(&value.to_string())
        }
    }
}

impl From<agplatform::Error> for ServerError {
    fn from(value: agplatform::Error) -> Self {
        match value.kind() {
            agplatform::ErrorKind::Fs
                if value
                    .source_as::<std::io::Error>()
                    .is_some_and(|error| is_full(error.kind())) =>
            {
                storage_full(&value.to_string())
            }
            agplatform::ErrorKind::Fs => storage_error(&value.to_string()),
            _ => Self::new(StatusCode::INTERNAL_SERVER_ERROR, &value.to_string()),
        }
    }
}

impl ServerError {
    /// The error of opening the file at `path`.
    pub(crate) fn opening(mut self, path: &str) -> Self {
        self.description = format!("{path} cannot be opened: {}", self.description);
        self
    }

    pub(crate) fn new(status: StatusCode, description: &str) -> Self {
        Self {
            description: description.to_string(),
            status,
            fault: status == StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub(crate) fn is_deterministic(&self) -> bool {
        !self.fault
    }
}

/// The description of the storage `error`, logging it with its causes and their source locations.
pub(crate) fn storage_description(error: &DbError) -> &str {
    crate::error!("{error}");
    &error.description
}

pub(crate) fn is_storage(error: &DbError) -> bool {
    error.category == DbErrorCategory::Storage
        || error.ty == DbErrorType::Poisoned
        || error.cause.as_ref().is_some_and(is_storage)
}

fn is_full(kind: std::io::ErrorKind) -> bool {
    matches!(
        kind,
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded
    )
}

fn is_storage_full(error: &DbError) -> bool {
    error.ty == DbErrorType::StorageFull || error.cause.as_ref().is_some_and(is_storage_full)
}

fn storage_full(message: &str) -> ServerError {
    ServerError {
        fault: true,
        ..ServerError::new(
            StatusCode::INSUFFICIENT_STORAGE,
            &format!("insufficient storage: {message}"),
        )
    }
}

pub(crate) fn storage_error(message: &str) -> ServerError {
    ServerError {
        fault: true,
        ..ServerError::new(
            ErrorCode::StorageError.into(),
            &format!("{}: {message}", ErrorCode::StorageError.as_str()),
        )
    }
}

pub(crate) fn unavailable_fault(message: &str) -> ServerError {
    ServerError {
        fault: true,
        ..ServerError::new(StatusCode::SERVICE_UNAVAILABLE, message)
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

        mod is_deterministic {
            use super::*;

            #[test]
            fn is_deterministic_of_a_client_error_should_be_true() {
                // GIVEN
                let errors = [
                    ServerError::new(StatusCode::NOT_FOUND, "missing"),
                    ErrorCode::DbError.into(),
                    permission_denied("admin only"),
                ];

                // WHEN
                let deterministic = errors
                    .iter()
                    .map(|e| e.is_deterministic())
                    .collect::<Vec<_>>();

                // THEN
                assert_eq!(deterministic, vec![true, true, true]);
            }

            #[test]
            fn is_deterministic_of_a_storage_or_internal_error_should_be_false() {
                // GIVEN
                let errors = [
                    storage_error("disk"),
                    ServerError::from(std::io::Error::other("disk")),
                    ServerError::from(agplatform::Error::fs("disk")),
                    ServerError::from(agdb::DbError::from(std::io::Error::other("disk"))),
                    ServerError::from("internal"),
                    ServerError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
                    unavailable_fault("db"),
                ];

                // WHEN
                let deterministic = errors
                    .iter()
                    .map(|e| e.is_deterministic())
                    .collect::<Vec<_>>();

                // THEN
                assert_eq!(deterministic, vec![false; 7]);
            }
        }

        mod opening {
            use super::*;

            #[test]
            fn opening_should_name_the_file_and_keep_the_status() {
                // GIVEN
                let error = storage_error("bad page");

                // WHEN
                let error = error.opening("data/agdb_server.agdb");

                // THEN
                assert_eq!(
                    error.description,
                    "data/agdb_server.agdb cannot be opened: storage error: bad page"
                );
                assert_eq!(error.status, storage_error("").status);
                assert!(!error.is_deterministic());
            }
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
                fn from_a_storage_db_error_should_log_it_with_its_causes() {
                    for (error, description) in [
                        (
                            agdb::DbError::storage(DbErrorType::Poisoned, "not restored"),
                            "storage error: not restored",
                        ),
                        (
                            agdb::DbError::storage(DbErrorType::StorageFull, "not restored"),
                            "insufficient storage: not restored",
                        ),
                    ] {
                        // GIVEN
                        let error = error
                            .caused_by(agdb::DbError::from(std::io::Error::other("disk is gone")));
                        crate::logger::capture_start();

                        // WHEN
                        let server_error = ServerError::from(error);

                        // THEN
                        let lines = crate::logger::capture_take();
                        assert_eq!(server_error.description, description);
                        assert_eq!(lines.len(), 1, "{lines:?}");
                        assert!(lines[0].contains("ERROR"), "{lines:?}");
                        assert!(lines[0].contains("not restored (at "), "{lines:?}");
                        assert!(lines[0].contains("caused by"), "{lines:?}");
                        assert!(lines[0].contains("disk is gone"), "{lines:?}");
                    }
                }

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
                fn from_a_full_storage_should_return_insufficient_storage() {
                    let kinds = [
                        std::io::ErrorKind::StorageFull,
                        std::io::ErrorKind::QuotaExceeded,
                    ];
                    let errors = kinds.into_iter().flat_map(|kind| {
                        let full = move || std::io::Error::from(kind);
                        [
                            ServerError::from(full()),
                            ServerError::from(agplatform::Error::fs("full").with_source(full())),
                            ServerError::from(agdb::DbError::from(full())),
                            ServerError::from(
                                agdb::DbError::db(agdb::DbErrorType::DbCreate, "open")
                                    .caused_by(agdb::DbError::from(full())),
                            ),
                        ]
                    });

                    for error in errors {
                        assert_eq!(error.status, StatusCode::INSUFFICIENT_STORAGE, "{error:?}");
                        assert!(error.description.starts_with("insufficient storage: "));
                        assert!(!error.is_deterministic());
                    }
                }

                #[test]
                fn from_other_platform_error_should_return_internal_error() {
                    let error = ServerError::from(agplatform::Error::other("other"));

                    assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
                }

                #[test]
                fn from_storage_db_error_should_return_storage_error() {
                    let io = ServerError::from(agdb::DbError::from(std::io::Error::other("disk")));
                    let caused = ServerError::from(
                        agdb::DbError::db(agdb::DbErrorType::DbCreate, "open")
                            .caused_by(agdb::DbError::from(std::io::Error::other("disk"))),
                    );
                    let poisoned =
                        ServerError::from(agdb::DbError::from(std::sync::PoisonError::new(())));

                    assert_eq!(io.status, StatusCode::from(ErrorCode::StorageError));
                    assert_eq!(io.description, "storage error: disk");
                    assert_eq!(caused.status, StatusCode::from(ErrorCode::StorageError));
                    assert_eq!(poisoned.status, StatusCode::from(ErrorCode::StorageError));
                }

                #[test]
                fn from_other_db_error_should_return_internal_error() {
                    let error = ServerError::from(agdb::DbError::query(
                        agdb::DbErrorType::NotFound,
                        "missing",
                    ));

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
