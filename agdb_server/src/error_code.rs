use crate::server_error::ServerError;
use axum::http::StatusCode;

pub(crate) enum ErrorCode {
    PasswordTooShort,
    NameTooShort,
    UserExists,
    DbExists,
    DbInvalid,
    DbError,
    StorageError,
    UnknownOutcome,
    ResultLost,
}

impl From<ErrorCode> for StatusCode {
    fn from(value: ErrorCode) -> Self {
        (&value).into()
    }
}

impl From<&ErrorCode> for StatusCode {
    fn from(value: &ErrorCode) -> Self {
        StatusCode::from_u16(match value {
            ErrorCode::PasswordTooShort => 461,
            ErrorCode::NameTooShort => 462,
            ErrorCode::UserExists => 463,
            ErrorCode::DbExists => 465,
            ErrorCode::DbInvalid => 467,
            ErrorCode::DbError => 470,
            ErrorCode::StorageError => 471,
            ErrorCode::UnknownOutcome => 520,
            ErrorCode::ResultLost => 521,
        })
        .unwrap()
    }
}

impl From<ErrorCode> for ServerError {
    fn from(value: ErrorCode) -> Self {
        ServerError::new((&value).into(), value.as_str())
    }
}

impl ErrorCode {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            ErrorCode::PasswordTooShort => "password too short (<8)",
            ErrorCode::NameTooShort => "name too short (<3)",
            ErrorCode::UserExists => "user exists",
            ErrorCode::DbExists => "db already exists",
            ErrorCode::DbInvalid => "db invalid",
            ErrorCode::DbError => "db error",
            ErrorCode::StorageError => "storage error",
            ErrorCode::UnknownOutcome => "unknown outcome",
            ErrorCode::ResultLost => "result lost",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod error_code {
        use super::*;

        mod as_str {
            use super::*;

            #[test]
            fn as_str_should_describe_every_error_code() {
                assert_eq!(
                    ErrorCode::PasswordTooShort.as_str(),
                    "password too short (<8)"
                );
                assert_eq!(ErrorCode::NameTooShort.as_str(), "name too short (<3)");
                assert_eq!(ErrorCode::UserExists.as_str(), "user exists");
                assert_eq!(ErrorCode::DbExists.as_str(), "db already exists");
                assert_eq!(ErrorCode::DbInvalid.as_str(), "db invalid");
                assert_eq!(ErrorCode::DbError.as_str(), "db error");
                assert_eq!(ErrorCode::StorageError.as_str(), "storage error");
                assert_eq!(ErrorCode::UnknownOutcome.as_str(), "unknown outcome");
                assert_eq!(ErrorCode::ResultLost.as_str(), "result lost");
            }
        }
    }
}
