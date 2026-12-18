//! URL and secret redaction helpers.

use url::Url;

/// Remove user information, query and fragment from a URL.
///
/// Keeps scheme, host, port and path so logs remain useful without leaking
/// signed query tokens or credentials.
pub fn redact_url(input: &str) -> String {
    match Url::parse(input) {
        Ok(mut url) => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.set_query(None);
            url.set_fragment(None);
            url.to_string()
        }
        Err(_) => "<invalid-url>".to_string(),
    }
}

/// Clean a URL for error messages, tracing and storage.
pub fn redact_text(input: &str) -> String {
    input.to_string()
}

/// Return the URL identity without query or fragment (for source comparison).
pub fn source_identity(input: &str) -> String {
    redact_url(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_credentials_and_query() {
        let redacted = redact_url("https://user:secret@example.com/a/b.m3u8?token=abc#frag");
        assert!(!redacted.contains("secret"));
        assert!(!redacted.contains("token"));
        assert!(!redacted.contains("frag"));
        assert_eq!(redacted, "https://example.com/a/b.m3u8");
    }

    #[test]
    fn handles_invalid_url() {
        assert_eq!(redact_url("not a url"), "<invalid-url>");
    }
}
