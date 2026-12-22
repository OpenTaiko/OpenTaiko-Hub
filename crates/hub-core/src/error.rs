// Errors of the public API.

use hub_model::errors;

/// Error text of a cancelled operation.
pub const CANCELLED: &str = "Cancelled";

/// An error a Hub operation returns.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The operation was cancelled (by the user or by closing the Hub).
    #[error("Cancelled")]
    Cancelled,
    /// A server answered with an error status.
    #[error("{message}")]
    Http { status: u16, message: String },
    /// Anything else, in words for the log.
    #[error("{0}")]
    Message(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl From<String> for Error {
    fn from(message: String) -> Self {
        if message == CANCELLED {
            Error::Cancelled
        } else {
            Error::Message(message)
        }
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Error::from(message.to_string())
    }
}

// internal steps still pass errors as text
impl From<Error> for String {
    fn from(error: Error) -> Self {
        error.to_string()
    }
}

impl Error {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Error::Cancelled)
    }

    /// The library path cannot be written into Config.ini (Shift_JIS), see configini.rs.
    pub fn is_songs_path_unstorable(&self) -> bool {
        errors::is_songs_path_unstorable(&self.to_string())
    }

    /// Translation key of the cause, when it is one users meet in practice.
    pub fn cause_key(&self) -> Option<&'static str> {
        match self {
            Error::Http { status: 403 | 429, .. } => Some(errors::RATE_LIMITED),
            Error::Http { status: 404, .. } => Some(errors::NOT_FOUND),
            _ => errors::error_cause_here(&self.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_text_is_a_cancellation() {
        assert_eq!(Error::from(CANCELLED.to_string()), Error::Cancelled);
        assert_eq!(Error::Cancelled.to_string(), CANCELLED);
        assert!(!Error::from("Cancelled by a cat").is_cancelled());
    }

    #[test]
    fn known_causes_are_recognised() {
        let http = |status| Error::Http {
            status,
            message: "refused".into(),
        };
        for (error, key) in [
            (http(403), Some("errors.rate_limited")),
            (http(429), Some("errors.rate_limited")),
            (http(404), Some("errors.not_found")),
            (http(500), None),
            (
                "Could not write a: No space left on device".into(),
                Some("errors.disk_full"),
            ),
            ("error sending request for url".into(), Some("errors.offline")),
            ("something else".into(), None),
        ] {
            assert_eq!(error.cause_key(), key, "{error:?}");
        }
    }

    #[test]
    fn an_unstorable_songs_path_is_told_apart() {
        let e = Error::from("The songs path contains characters that cannot be stored in Config.ini (Shift_JIS): x");
        assert!(e.is_songs_path_unstorable());
    }
}
