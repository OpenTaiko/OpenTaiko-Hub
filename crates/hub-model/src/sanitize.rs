//! Links taken from remote data.

use url::Url;

/// The link when it is a plain https address, else None (javascript:, data:, file: ...).
pub fn safe_url(url: Option<&str>) -> Option<String> {
    let url = url?.trim();
    if url.is_empty() {
        return None;
    }
    let parsed = Url::parse(url).ok()?;
    (parsed.scheme() == "https").then(|| parsed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_plain_https_links() {
        assert_eq!(
            safe_url(Some("https://www.youtube.com/watch?v=abc")).as_deref(),
            Some("https://www.youtube.com/watch?v=abc")
        );
        assert_eq!(
            safe_url(Some("  https://example.com/artist  ")).as_deref(),
            Some("https://example.com/artist")
        );
    }

    #[test]
    fn drops_anything_that_is_not_https() {
        for url in [
            Some("javascript:alert(1)"),
            Some(" JavaScript:alert(1)"),
            Some("data:text/html,<script>alert(1)</script>"),
            Some("http://example.com"),
            Some("file:///C:/Windows/notepad.exe"),
            Some("//example.com"),
            Some("example.com"),
            Some(""),
            None,
        ] {
            assert_eq!(safe_url(url), None, "{url:?}");
        }
    }
}
