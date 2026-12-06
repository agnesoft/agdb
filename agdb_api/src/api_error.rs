/// Error returned by API operations, carrying an HTTP status code and a
/// human-readable description.
#[derive(Debug)]
pub struct AgdbApiError {
    /// HTTP status code (0 when the error did not originate from an HTTP response).
    pub status: u16,
    /// Human-readable error description.
    pub description: String,
}

impl std::error::Error for AgdbApiError {}

impl std::fmt::Display for AgdbApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.status, self.description)
    }
}

impl std::convert::From<reqwest::Error> for AgdbApiError {
    fn from(error: reqwest::Error) -> Self {
        Self {
            status: error
                .status()
                .unwrap_or(reqwest::StatusCode::INTERNAL_SERVER_ERROR)
                .as_u16(),
            description: error.to_string(),
        }
    }
}

impl std::convert::From<serde_json::Error> for AgdbApiError {
    fn from(value: serde_json::Error) -> Self {
        Self {
            status: 0,
            description: value.to_string(),
        }
    }
}

impl std::convert::From<agdb::DbError> for AgdbApiError {
    fn from(value: agdb::DbError) -> Self {
        Self {
            status: 0,
            description: value.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod agdb_api_error {
        use super::*;

        mod std_fmt_display {
            use super::*;

            #[test]
            fn fmt_should_write_status_and_description() {
                let error = AgdbApiError {
                    status: 0,
                    description: "test".to_string(),
                };

                assert_eq!(error.to_string(), "0: test");
            }
        }

        mod std_convert_from {
            use super::*;

            mod from {
                use super::*;

                #[test]
                fn from_reqwest_error_should_keep_description() {
                    let error = reqwest::ClientBuilder::new()
                        .user_agent("\0")
                        .build()
                        .unwrap_err();

                    assert_eq!(AgdbApiError::from(error).description, "builder error");
                }

                #[test]
                fn from_serde_json_error_should_keep_description() {
                    let error = serde_json::from_str::<()>("").unwrap_err();

                    assert_eq!(
                        AgdbApiError::from(error).description,
                        "EOF while parsing a value at line 1 column 0"
                    );
                }
            }
        }
    }
}
