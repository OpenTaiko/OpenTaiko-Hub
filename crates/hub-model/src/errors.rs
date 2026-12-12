//! Classifies backend error text into translation keys.

pub const RATE_LIMITED: &str = "errors.rate_limited";
pub const NOT_FOUND: &str = "errors.not_found";
pub const DISK_FULL: &str = "errors.disk_full";
pub const ACCESS_DENIED: &str = "errors.access_denied";
pub const OFFLINE: &str = "errors.offline";

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

// "HTTP 403", "HTTP error status: 429": the code ends at a word boundary
fn has_http_status(raw: &str, codes: &[&str]) -> bool {
    let bytes = raw.as_bytes();
    for (at, _) in raw.match_indices("HTTP ") {
        let mut rest = &raw[at + 5..];
        if let Some(r) = rest.strip_prefix("error status: ") {
            rest = r;
        }
        for code in codes {
            if let Some(after) = rest.strip_prefix(code) {
                let end = raw.len() - after.len();
                if end >= bytes.len() || !is_word_byte(bytes[end]) {
                    return true;
                }
            }
        }
    }
    false
}

fn contains_any(lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| lower.contains(n))
}

// "(os error 5)": the number is what is left to go by on Windows, where the words
// come in the system's language
fn os_error_code(raw: &str) -> Option<u32> {
    for (at, _) in raw.match_indices("(os error ") {
        let rest = &raw[at + 10..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && rest[digits.len()..].starts_with(')') {
            return digits.parse().ok();
        }
    }
    None
}

/// Translation key of the error's cause, when it is a known one. `windows` picks which
/// system's error numbers apply.
pub fn error_cause(raw: &str, windows: bool) -> Option<&'static str> {
    if has_http_status(raw, &["403", "429"]) {
        return Some(RATE_LIMITED);
    }
    if has_http_status(raw, &["404"]) {
        return Some(NOT_FOUND);
    }
    let lower = raw.to_lowercase();
    if contains_any(&lower, &["no space left", "not enough space"]) {
        return Some(DISK_FULL);
    }
    if contains_any(
        &lower,
        &["access is denied", "permission denied", "operation not permitted"],
    ) {
        return Some(ACCESS_DENIED);
    }
    if contains_any(
        &lower,
        &[
            "error sending request",
            "dns error",
            "failed to lookup",
            "connection refused",
            "connection reset",
            "connection closed",
            "timed out",
            "network is unreachable",
        ],
    ) {
        return Some(OFFLINE);
    }
    let code = os_error_code(raw)?;
    let (disk_full, denied): (&[u32], &[u32]) = if windows {
        (&[39, 112], &[5])
    } else {
        (&[28, 122], &[1, 13])
    };
    if disk_full.contains(&code) {
        Some(DISK_FULL)
    } else if denied.contains(&code) {
        Some(ACCESS_DENIED)
    } else {
        None
    }
}

/// [`error_cause`] for the system the Hub runs on.
pub fn error_cause_here(raw: &str) -> Option<&'static str> {
    error_cause(raw, cfg!(windows))
}

/// The library path cannot be written to an instance's Config.ini (Shift_JIS).
pub fn is_songs_path_unstorable(raw: &str) -> bool {
    raw.contains("Shift_JIS")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_a_system_error_in_the_language_of_the_system() {
        // Windows words its errors in the system's language: the number is what is left
        assert_eq!(
            error_cause("Could not write C:\\x: Accès refusé. (os error 5)", true),
            Some(ACCESS_DENIED)
        );
        assert_eq!(
            error_cause(
                "Failed to write file: Espace insuffisant sur le disque. (os error 112)",
                true
            ),
            Some(DISK_FULL)
        );
        assert_eq!(
            error_cause("Permission denied (os error 13)", false),
            Some(ACCESS_DENIED)
        );
        assert_eq!(
            error_cause("No space left on device (os error 28)", false),
            Some(DISK_FULL)
        );
    }

    #[test]
    fn reads_an_error_number_as_the_system_it_came_from_means_it() {
        // 5 is an input/output error on Linux, not a refusal
        assert_eq!(error_cause("Input/output error (os error 5)", false), None);
        assert_eq!(error_cause("Zugriff verweigert (os error 13)", true), None);
    }

    #[test]
    fn knows_network_and_server_failures_by_their_words() {
        assert_eq!(error_cause("HTTP error status: 403", false), Some(RATE_LIMITED));
        assert_eq!(error_cause("HTTP 429", false), Some(RATE_LIMITED));
        assert_eq!(error_cause("HTTP error status: 404", false), Some(NOT_FOUND));
        assert_eq!(
            error_cause("Request to https://x failed: error sending request", false),
            Some(OFFLINE)
        );
        assert_eq!(error_cause("something else", false), None);
    }

    #[test]
    fn status_codes_end_at_a_word_boundary() {
        assert_eq!(error_cause("HTTP error status: 4040", false), None);
        assert_eq!(error_cause("HTTP 404: gone", false), Some(NOT_FOUND));
        assert_eq!(error_cause("HTTP 4031", false), None);
    }

    #[test]
    fn matches_words_whatever_the_case() {
        assert_eq!(error_cause("Access Is Denied.", false), Some(ACCESS_DENIED));
        assert_eq!(error_cause("NO SPACE LEFT ON DEVICE", true), Some(DISK_FULL));
        assert_eq!(error_cause("Connection Reset by peer", true), Some(OFFLINE));
    }

    #[test]
    fn spots_the_unstorable_songs_path() {
        assert!(is_songs_path_unstorable("path cannot be stored as Shift_JIS"));
        assert!(!is_songs_path_unstorable("other"));
    }
}
