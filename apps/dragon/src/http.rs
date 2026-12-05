//! Plugin HTTP through the system `curl` (Stage 13d D2).
//!
//! The arguments are fixed ([`args`]); everything a request holds (its
//! URL, method, headers and body) goes in a curl config read from stdin
//! ([`config`]), so no header value (a token, a key) is ever in the
//! process's argument list. `-q` first, so no `~/.curlrc` applies;
//! `--max-redirs 0` and no `-L`: a redirect comes back as its 3xx, and a
//! plugin follows it only through another request its grants allow. The
//! body is sent with `data-raw` (never `@file`), and header names are
//! HTTP tokens (never `@file` either).
//!
//! Headers and body both go to stdout; `--write-out` reports on stderr
//! how many header bytes came first, so a body that starts like a status
//! line is never mistaken for one ([`parse`]).

use std::time::Duration;

use dragon_core::netjob::{HttpJob, HttpResponse};

/// What `--write-out` prints on stderr, after curl's own messages.
const WRITE_OUT: &str = "%{stderr}\\ndragon-http %{size_header} %{http_code}\\n";

/// The arguments of every request, `timeout` its `--max-time`.
pub fn args(timeout: Duration) -> Vec<String> {
    let secs = format!("{:.3}", timeout.as_secs_f64().max(0.001));
    [
        "-q",
        "-sS",
        "--proto",
        "=http,https",
        "--max-redirs",
        "0",
        "--max-time",
        &secs,
        "-D",
        "-",
        "-o",
        "-",
        "--write-out",
        WRITE_OUT,
        "-K",
        "-",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// `s` as a curl config string: quoted, with `\\`, `\"`, `\t`, `\n`,
/// `\r` and `\v` escaped. A NUL byte cannot be written.
fn quote(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\0' => return Err("http: a NUL byte cannot be sent".into()),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\x0b' => out.push_str("\\v"),
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}

/// The config `job` is sent as, on curl's stdin.
pub fn config(job: &HttpJob) -> Result<String, String> {
    let mut out = String::new();
    out.push_str(&format!("url = {}\n", quote(&job.url)?));
    out.push_str(&format!("request = {}\n", quote(&job.method)?));
    for (name, value) in &job.headers {
        out.push_str(&format!(
            "header = {}\n",
            quote(&format!("{name}: {value}"))?
        ));
    }
    if let Some(body) = &job.body {
        out.push_str(&format!("data-raw = {}\n", quote(body)?));
    }
    Ok(out)
}

/// The response from curl's `stdout` and `stderr`, its `exit` code, and
/// whether `stdout` was cut at the cap (`truncated`).
pub fn parse(
    stdout: &[u8],
    stderr: &[u8],
    exit: Option<i32>,
    truncated: bool,
) -> Result<HttpResponse, String> {
    let stderr = String::from_utf8_lossy(stderr);
    let report = stderr
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("dragon-http "));
    if exit != Some(0) {
        let why = stderr
            .lines()
            .find(|l| l.starts_with("curl:"))
            .unwrap_or("curl failed")
            .trim_start_matches("curl: ");
        return Err(format!("http: {why}"));
    }
    let (size, status) = report
        .and_then(|r| r.split_once(' '))
        .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.trim().parse::<u16>().ok()?)))
        .ok_or("http: curl gave no status")?;
    if size > stdout.len() {
        return Err("http: the headers were cut".into());
    }
    let (head, body) = stdout.split_at(size);
    let head = String::from_utf8_lossy(head);
    // The last header block (after any 1xx or a proxy's CONNECT answer).
    let last = head
        .split("\r\n\r\n")
        .filter(|b| !b.trim().is_empty())
        .last()
        .unwrap_or("");
    let headers = last
        .split("\r\n")
        .skip(1)
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    Ok(HttpResponse {
        status,
        headers,
        body: body.to_vec(),
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dragon_core::netjob::{DEFAULT_RESPONSE, DEFAULT_TIMEOUT};

    fn job(headers: &[(&str, &str)], body: Option<&str>) -> HttpJob {
        HttpJob {
            url: "https://api.example.com/v1?q=1".into(),
            method: if body.is_some() { "POST" } else { "GET" }.into(),
            headers: headers
                .iter()
                .map(|(n, v)| ((*n).into(), (*v).into()))
                .collect(),
            body: body.map(Into::into),
            timeout: DEFAULT_TIMEOUT,
            max_bytes: DEFAULT_RESPONSE,
        }
    }

    #[test]
    fn args_never_follow_redirects() {
        let a = args(Duration::from_secs(30));
        assert_eq!(a[0], "-q", "no ~/.curlrc");
        assert!(a.windows(2).any(|w| w == ["--max-redirs", "0"]));
        assert!(a.windows(2).any(|w| w == ["--proto", "=http,https"]));
        assert!(a.windows(2).any(|w| w == ["--max-time", "30.000"]));
        assert!(!a.iter().any(|s| s == "-L" || s == "--location"));
        assert!(a.ends_with(&["-K".into(), "-".into()]));
    }

    #[test]
    fn headers_not_in_args() {
        let j = job(&[("Authorization", "Bearer hunter2")], Some("{}"));
        let a = args(j.timeout);
        assert!(
            a.iter()
                .all(|s| !s.contains("hunter2") && !s.contains("example"))
        );
        let c = config(&j).unwrap();
        assert!(
            c.contains("header = \"Authorization: Bearer hunter2\"\n"),
            "{c}"
        );
    }

    #[test]
    fn config_quotes_and_refuses_nul() {
        let c = config(&job(&[], Some("a\"b\\c\nd\te"))).unwrap();
        assert_eq!(
            c,
            "url = \"https://api.example.com/v1?q=1\"\nrequest = \"POST\"\n\
             data-raw = \"a\\\"b\\\\c\\nd\\te\"\n"
        );
        assert!(config(&job(&[], Some("a\0b"))).is_err());
        // A body that starts with `@` is data, not a file to read.
        assert!(
            config(&job(&[], Some("@/etc/passwd")))
                .unwrap()
                .contains("data-raw = \"@/etc/passwd\"")
        );
    }

    fn report(size: usize, code: u16) -> Vec<u8> {
        format!("\ndragon-http {size} {code}\n").into_bytes()
    }

    #[test]
    fn parse_skips_100_continue() {
        let head = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nX-A: 1\r\n\r\n";
        let out = [head.as_bytes(), b"HTTP/1.1 body"].concat();
        let r = parse(&out, &report(head.len(), 200), Some(0), false).unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(
            r.headers,
            vec![
                ("content-type".into(), "text/plain".into()),
                ("x-a".into(), "1".into())
            ]
        );
        assert_eq!(
            r.body, b"HTTP/1.1 body",
            "a body like a status line stays the body"
        );
    }

    #[test]
    fn parse_redirect_status() {
        let head = "HTTP/2 302\r\nlocation: https://elsewhere.example/\r\n\r\n";
        let r = parse(head.as_bytes(), &report(head.len(), 302), Some(0), false).unwrap();
        assert_eq!(r.status, 302);
        assert_eq!(r.headers[0].1, "https://elsewhere.example/");
        assert!(r.body.is_empty());
    }

    #[test]
    fn parse_failure_says_why() {
        let err = b"curl: (6) Could not resolve host: nowhere.invalid\n\ndragon-http 0 000\n";
        assert_eq!(
            parse(b"", err, Some(6), false),
            Err("http: (6) Could not resolve host: nowhere.invalid".into())
        );
    }
}
