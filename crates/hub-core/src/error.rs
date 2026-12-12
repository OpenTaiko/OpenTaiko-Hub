// Errors of the public API.

use hub_model::errors;

/// Error text of a cancelled operation.
pub const CANCELLED: &str = "Cancelled";

/// An error a Hub operation returns. Its text is what the old Hub showed and logged.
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

    /// The HTTP status of a failed request, when the server answered.
    pub fn http_status(&self) -> Option<u16> {
        match self {
            Error::Http { status, .. } => Some(*status),
            Error::Message(text) => status_in_text(text),
            Error::Cancelled => None,
        }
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

/// `HTTP 404` or `HTTP error status: 404` in an error text.
fn status_in_text(text: &str) -> Option<u16> {
    let at = text.find("HTTP ")? + 5;
    let rest = &text[at..];
    let rest = rest.strip_prefix("error status: ").unwrap_or(rest);
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (digits.len() == 3).then(|| digits.parse().ok()).flatten()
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
        let key = |text: &str| Error::from(text).cause_key();
        assert_eq!(key("Download of x failed: HTTP 403"), Some("errors.rate_limited"));
        assert_eq!(key("HTTP error status: 429"), Some("errors.rate_limited"));
        assert_eq!(key("HTTP error status: 404"), Some("errors.not_found"));
        assert_eq!(
            key("Could not write a: No space left on device"),
            Some("errors.disk_full")
        );
        assert_eq!(key("error sending request for url"), Some("errors.offline"));
        assert_eq!(key("something else"), None);
        assert_eq!(
            Error::Http {
                status: 404,
                message: "gone".into()
            }
            .cause_key(),
            Some("errors.not_found")
        );
        assert_eq!(
            Error::Http {
                status: 429,
                message: "busy".into()
            }
            .cause_key(),
            Some("errors.rate_limited")
        );
        assert_eq!(
            Error::Http {
                status: 500,
                message: "HTTP error status: 500".into()
            }
            .cause_key(),
            None
        );
        assert_eq!(Error::Message("HTTP error status: 404".into()).http_status(), Some(404));
    }

    #[test]
    fn an_unstorable_songs_path_is_told_apart() {
        let e = Error::from("The songs path contains characters that cannot be stored in Config.ini (Shift_JIS): x");
        assert!(e.is_songs_path_unstorable());
    }
}
