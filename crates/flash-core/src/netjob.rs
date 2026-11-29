//! Plugin HTTP requests (Stage 13d D2): what a request is, what comes
//! back, and the checks the core can make without I/O. The frontend runs
//! the request (through the system `curl`) after [`check_url`].

/// A host name a `net:` grant may name: letters, digits, `-` and `.`
/// (an IPv4 address included), or `[…]` around an IPv6 address; at most
/// 253 bytes, no empty label.
pub fn valid_host(host: &str) -> bool {
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b':');
    }
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert!(valid_host("api.mistral.ai"));
        assert!(valid_host("127.0.0.1"));
        assert!(valid_host("[::1]"));
        assert!(!valid_host(""));
        assert!(!valid_host("a..b"));
        assert!(!valid_host("a b"));
        assert!(!valid_host("a/b"));
        assert!(!valid_host("user@host"));
    }
}
