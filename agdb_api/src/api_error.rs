/// What failed in an API operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgdbApiErrorKind {
    /// The request could not be built (e.g. an invalid URL) and was not sent.
    Request,
    /// The connection to the server could not be established so the request
    /// was not sent.
    Connect,
    /// The connection failed after the request may have been sent (e.g. a
    /// timeout or a reset) or the response body could not be read.
    Transport,
    /// The server answered with an error status.
    Status,
    /// The response could not be decoded.
    Decode,
}

/// Error returned by API operations.
#[derive(Debug)]
pub struct AgdbApiError {
    /// What failed.
    pub kind: AgdbApiErrorKind,
    /// HTTP status of the response, `None` when there was no response.
    pub status: Option<u16>,
    /// Human-readable error description.
    pub description: String,
}

impl AgdbApiError {
    /// Creates an error of the `kind` without a response status.
    pub fn new(kind: AgdbApiErrorKind, description: impl Into<String>) -> Self {
        Self {
            kind,
            status: None,
            description: description.into(),
        }
    }

    /// Creates an error of the server's error `status`.
    pub fn with_status(status: u16, description: impl Into<String>) -> Self {
        Self {
            kind: AgdbApiErrorKind::Status,
            status: Some(status),
            description: description.into(),
        }
    }

    /// Whether the request was not executed and can be sent again: the
    /// connection could not be established or the server answered 503.
    pub fn is_retryable(&self) -> bool {
        self.kind == AgdbApiErrorKind::Connect || self.status == Some(503)
    }

    /// Whether the request may or may not have been executed: the connection
    /// failed without a response, the server answered 520 or a proxy answered
    /// 502 or 504.
    pub fn outcome_unknown(&self) -> bool {
        match self.status {
            Some(status) => status == 502 || status == 504 || status == 520,
            None => self.kind == AgdbApiErrorKind::Transport,
        }
    }
}

impl std::error::Error for AgdbApiError {}

impl std::fmt::Display for AgdbApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            Some(status) => write!(f, "{status}: {}", self.description),
            None => write!(f, "{}", self.description),
        }
    }
}

impl std::convert::From<reqwest::Error> for AgdbApiError {
    fn from(error: reqwest::Error) -> Self {
        let kind = if error.is_builder() {
            AgdbApiErrorKind::Request
        } else if error.is_connect() {
            AgdbApiErrorKind::Connect
        } else {
            AgdbApiErrorKind::Transport
        };

        Self::new(kind, error.to_string())
    }
}

impl std::convert::From<serde_json::Error> for AgdbApiError {
    fn from(value: serde_json::Error) -> Self {
        Self::new(AgdbApiErrorKind::Decode, value.to_string())
    }
}

impl std::convert::From<agdb::DbError> for AgdbApiError {
    fn from(value: agdb::DbError) -> Self {
        Self::new(AgdbApiErrorKind::Decode, value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod agdb_api_error {
        use super::*;

        mod is_retryable {
            use super::*;

            #[test]
            fn is_retryable_should_hold_for_connect_failures_and_503_only() {
                assert!(AgdbApiError::new(AgdbApiErrorKind::Connect, "").is_retryable());
                assert!(AgdbApiError::with_status(503, "").is_retryable());
                assert!(!AgdbApiError::with_status(520, "").is_retryable());
                assert!(!AgdbApiError::new(AgdbApiErrorKind::Transport, "").is_retryable());
                assert!(!AgdbApiError::new(AgdbApiErrorKind::Request, "").is_retryable());
            }
        }

        mod outcome_unknown {
            use super::*;

            #[test]
            fn outcome_unknown_should_hold_for_transport_failures_and_unknown_statuses() {
                for status in [502, 504, 520] {
                    assert!(AgdbApiError::with_status(status, "").outcome_unknown());
                }
                assert!(AgdbApiError::new(AgdbApiErrorKind::Transport, "").outcome_unknown());
                assert!(!AgdbApiError::with_status(503, "").outcome_unknown());
                assert!(!AgdbApiError::new(AgdbApiErrorKind::Connect, "").outcome_unknown());
                assert!(!AgdbApiError::new(AgdbApiErrorKind::Decode, "").outcome_unknown());
            }

            #[test]
            fn outcome_unknown_with_a_status_should_follow_the_status() {
                let error = AgdbApiError {
                    kind: AgdbApiErrorKind::Transport,
                    status: Some(503),
                    description: String::new(),
                };

                assert!(!error.outcome_unknown());
                assert!(error.is_retryable());
            }
        }

        mod std_fmt_display {
            use super::*;

            #[test]
            fn fmt_should_write_the_status_if_any_and_the_description() {
                assert_eq!(
                    AgdbApiError::with_status(404, "test").to_string(),
                    "404: test"
                );
                assert_eq!(
                    AgdbApiError::new(AgdbApiErrorKind::Connect, "test").to_string(),
                    "test"
                );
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
                    let error = AgdbApiError::from(error);

                    assert_eq!(error.kind, AgdbApiErrorKind::Request);
                    assert_eq!(error.status, None);
                    assert_eq!(error.description, "builder error");
                }

                #[test]
                fn from_serde_json_error_should_be_a_decode_error() {
                    let error = AgdbApiError::from(serde_json::from_str::<()>("").unwrap_err());

                    assert_eq!(error.kind, AgdbApiErrorKind::Decode);
                    assert_eq!(
                        error.description,
                        "EOF while parsing a value at line 1 column 0"
                    );
                }

                #[test]
                fn from_db_error_should_be_a_decode_error() {
                    let db_error = <u64 as agdb::AgdbSerialize>::deserialize(&[]).unwrap_err();
                    let description = db_error.to_string();
                    let error = AgdbApiError::from(db_error);

                    assert_eq!(error.kind, AgdbApiErrorKind::Decode);
                    assert_eq!(error.description, description);
                }
            }
        }
    }
}
