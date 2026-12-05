//! Plugin HTTP requests (Stage 13d D2): what a request is, what comes
//! back, and the checks the core can make without I/O. The frontend runs
//! the request (through the system `curl`) after [`check_url`].

use std::time::Duration;

use crate::editor::Capability;

/// Defaults and ceilings (Stage 13d D2).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_TIMEOUT: Duration = Duration::from_secs(600);
/// A request's body, at most.
pub const MAX_BODY: usize = 8 << 20;
/// A response's body kept by default, and at most.
pub const DEFAULT_RESPONSE: usize = 8 << 20;
pub const MAX_RESPONSE: usize = 64 << 20;
/// Headers on a request, at most.
pub const MAX_HEADERS: usize = 64;

/// One request, checked by the core's [`check_url`] and the Luau call's
/// argument checks: a method token, header names as tokens, no CR, LF or
/// NUL in any value.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpJob {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub timeout: Duration,
    pub max_bytes: usize,
}

/// Headers may hold a secret: shown by name only.
impl std::fmt::Debug for HttpJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(n, _)| n.as_str()).collect();
        f.debug_struct("HttpJob")
            .field("url", &self.url)
            .field("method", &self.method)
            .field("headers", &names)
            .field("body", &self.body.as_ref().map(String::len))
            .field("timeout", &self.timeout)
            .field("max_bytes", &self.max_bytes)
            .finish()
    }
}

/// What came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    /// Names lowercased, in order.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The body was longer than `max_bytes` and was cut.
    pub truncated: bool,
}

/// An HTTP token (a method, a header name): RFC 9110's `tchar`s.
pub fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Why [`check_url`] refused a URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlError {
    /// Not a URL a plugin may ask for, and why.
    Bad(String),
    /// A good URL whose host (lowercased) no `net:` grant names.
    NotGranted(String),
}

/// The host of `url`, lowercased, if `grants` hold a `net:` grant for
/// it: `https`, or `http` for this machine only; no user name or
/// password; the host exactly, or under a `*.` grant.
pub fn check_url(url: &str, grants: &[Capability]) -> Result<String, UrlError> {
    check_syntax(url).map_err(UrlError::Bad).and_then(|host| {
        let granted = grants.iter().any(|c| match c {
            Capability::Net { host: g } => match g.strip_prefix("*.") {
                Some(domain) => host
                    .strip_suffix(domain)
                    .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
                None => *g == host,
            },
            _ => false,
        });
        if granted {
            Ok(host)
        } else {
            Err(UrlError::NotGranted(host))
        }
    })
}

fn check_syntax(url: &str) -> Result<String, String> {
    if url.len() > 8192 || url.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Err("http: a URL has no spaces or control characters".into());
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("http: not a URL: {url}"))?;
    let scheme = scheme.to_ascii_lowercase();
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("http: a URL with a user name or password is refused".into());
    }
    let host = if authority.starts_with('[') {
        match authority.find(']') {
            Some(end) => &authority[..=end],
            None => return Err(format!("http: not a URL: {url}")),
        }
    } else {
        authority.split(':').next().unwrap_or("")
    };
    let port = &authority[host.len()..];
    if !(port.is_empty()
        || port.strip_prefix(':').is_some_and(|p| {
            !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit())
        }))
    {
        return Err(format!("http: not a URL: {url}"));
    }
    let host = host.to_ascii_lowercase();
    if !valid_host(&host) {
        return Err(format!("http: not a host: {host:?}"));
    }
    let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]");
    match scheme.as_str() {
        "https" => {}
        "http" if local => {}
        "http" => {
            return Err(format!(
                "http: {host} needs https (http only for this machine)"
            ));
        }
        other => return Err(format!("http: the scheme {other} is not http or https")),
    }
    Ok(host)
}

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

    fn net(hosts: &[&str]) -> Vec<Capability> {
        hosts
            .iter()
            .map(|h| Capability::Net { host: (*h).into() })
            .collect()
    }

    #[test]
    fn url_needs_net_grant() {
        let g = net(&["api.mistral.ai"]);
        assert_eq!(
            check_url("https://API.mistral.ai/v1/ocr?x=1", &g),
            Ok("api.mistral.ai".into())
        );
        assert_eq!(
            check_url("https://api.mistral.ai:443/", &g),
            Ok("api.mistral.ai".into())
        );
        // Not granted: the host, for the refusal to name.
        assert_eq!(
            check_url("https://evil.example/", &g),
            Err(UrlError::NotGranted("evil.example".into()))
        );
        let bad = |url| match check_url(url, &g) {
            Err(UrlError::Bad(why)) => why,
            other => panic!("{other:?}"),
        };
        assert!(bad("https://user:pw@api.mistral.ai/").contains("user name"));
        assert!(bad("ftp://api.mistral.ai/").contains("scheme"));
        assert!(check_url("https://api.mistral.ai /", &g).is_err());
        assert!(check_url("https://api.mistral.ai:x/", &g).is_err());
    }

    #[test]
    fn url_wildcard_subdomain_only() {
        let g = net(&["*.example.com"]);
        assert_eq!(
            check_url("https://a.example.com/", &g),
            Ok("a.example.com".into())
        );
        assert_eq!(
            check_url("https://a.b.example.com/", &g),
            Ok("a.b.example.com".into())
        );
        assert!(check_url("https://example.com/", &g).is_err());
        assert!(check_url("https://badexample.com/", &g).is_err());
    }

    #[test]
    fn http_scheme_only_for_localhost() {
        let g = net(&["localhost", "127.0.0.1", "[::1]", "api.mistral.ai"]);
        for url in [
            "http://localhost:27121/x",
            "http://127.0.0.1/",
            "http://[::1]:8080/",
        ] {
            assert!(check_url(url, &g).is_ok(), "{url}");
        }
        assert!(matches!(
            check_url("http://api.mistral.ai/", &g),
            Err(UrlError::Bad(why)) if why.contains("needs https")
        ));
    }

    #[test]
    fn tokens() {
        assert!(is_token("POST"));
        assert!(is_token("X-Api-Key"));
        assert!(!is_token("Bad Name"));
        assert!(!is_token("a:b"));
        assert!(!is_token(""));
    }

    #[test]
    fn a_job_debug_hides_header_values() {
        let job = HttpJob {
            url: "https://h/".into(),
            method: "GET".into(),
            headers: vec![("Authorization".into(), "Bearer hunter2".into())],
            body: None,
            timeout: DEFAULT_TIMEOUT,
            max_bytes: DEFAULT_RESPONSE,
        };
        let shown = format!("{job:?}");
        assert!(
            shown.contains("Authorization") && !shown.contains("hunter2"),
            "{shown}"
        );
    }
}
