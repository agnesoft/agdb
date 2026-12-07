use agdb_api::AgdbApiError;

use std::panic::Location;

/// Prints where it was created or converted with `?` in its `Debug`.
pub struct TestError {
    description: String,
    location: &'static Location<'static>,
}

impl TestError {
    #[track_caller]
    pub(crate) fn new(description: impl Into<String>) -> Self {
        TestError {
            description: description.into(),
            location: Location::caller(),
        }
    }
}

impl std::fmt::Debug for TestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}\n    at {}", self.description, self.location)
    }
}

impl std::fmt::Display for TestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.description)
    }
}

impl std::error::Error for TestError {}

impl From<std::io::Error> for TestError {
    #[track_caller]
    fn from(error: std::io::Error) -> Self {
        TestError::new(error.to_string())
    }
}

impl From<agplatform::Error> for TestError {
    #[track_caller]
    fn from(error: agplatform::Error) -> Self {
        TestError::new(error.to_string())
    }
}

impl From<AgdbApiError> for TestError {
    #[track_caller]
    fn from(error: AgdbApiError) -> Self {
        TestError::new(error.to_string())
    }
}

impl From<serde_json::Error> for TestError {
    #[track_caller]
    fn from(error: serde_json::Error) -> Self {
        TestError::new(error.to_string())
    }
}

impl From<tokio::task::JoinError> for TestError {
    #[track_caller]
    fn from(error: tokio::task::JoinError) -> Self {
        TestError::new(error.to_string())
    }
}

impl From<agdb::DbError> for TestError {
    #[track_caller]
    fn from(error: agdb::DbError) -> Self {
        TestError::new(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    mod test_error {
        #[tokio::test]
        async fn test_error_conversion_should_preserve_each_cause_description() {
            use super::super::TestError;

            fn assert_message<E: Into<TestError> + std::fmt::Display>(cause: E) {
                let expected = cause.to_string();
                assert_eq!(cause.into().to_string(), expected);
            }

            let pending = tokio::spawn(std::future::pending::<()>());
            pending.abort();

            assert_message(std::io::Error::other("I/O failure"));
            assert_message(agplatform::Error::other("platform failure"));
            assert_message(agdb_api::AgdbApiError::with_status(404, "not found"));
            assert_message(serde_json::from_str::<String>("{").unwrap_err());
            assert_message(pending.await.unwrap_err());
            assert_message(agdb::DbError::db(agdb::DbErrorType::NotFound, "missing"));
        }

        #[test]
        fn test_error_debug_should_name_where_it_was_converted() {
            use super::super::TestError;

            fn fail() -> Result<(), TestError> {
                Err(std::io::Error::other("I/O failure"))?
            }

            let error = format!("{:?}", fail().unwrap_err());

            assert!(error.starts_with("I/O failure\n    at "), "{error}");
            assert!(
                error.contains(&format!("{}:{}:", file!(), line!() - 7)),
                "{error}"
            );
        }
    }
}
