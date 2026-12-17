//! Secrets, and HTTP through curl.

use super::*;

#[test]
fn secrets_need_their_grant_and_come_from_env_or_file() {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    fs::write(t.join("token"), "s3cr3t-file\nsecond line\n").unwrap();
    let plugin = t.join("p.luau");
    fs::write(
        &plugin,
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local out = {}
                for _, name in { "f", "h", "unset", "none", "nogrant" } do
                    local v, why = ed:secret(name)
                    table.insert(out, name .. "=" .. tostring(v and #v or why))
                end
                FILE = ed:secret("f")
                ed:notify(table.concat(out, ";"))
            end)
        end)
        ed:command("file", "", function(ed) ed:notify(FILE) end)"#,
    )
    .unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[secrets]\nf = {{ file = \"~/token\" }}\nh = {{ env = \"HOME\" }}\n\
             unset = {{ env = \"FLASH_TEST_SURELY_UNSET_VAR\" }}\nnogrant = {{ env = \"HOME\" }}\n\
             [plugins.p]\npath = \"{}\"\nallow = [\"secret:f\", \"secret:h\", \"secret:unset\", \"secret:none\"]\n",
            plugin.display(),
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    let home_len = std::env::var("HOME").unwrap().len();
    let message = ed.message().to_owned();
    assert!(message.starts_with(&format!("f=11;h={home_len};unset=secret unset: the environment variable FLASH_TEST_SURELY_UNSET_VAR is unset;none=secret none: not configured")), "{message}");
    assert!(
        message.contains("nogrant=plugin p may not read the secret nogrant"),
        "{message}"
    );
    assert!(
        !message.contains("s3cr3t"),
        "no value in a refusal: {message}"
    );
    ed.run_named("file", &Context::default());
    assert_eq!(ed.message(), "s3cr3t-file", "the first line, trimmed");
}

#[test]
fn a_secret_value_is_redacted_in_debug_output() {
    let v = flash_core::SecretValue("hunter2".into());
    let shown = format!("{:?}", flash_core::IoAnswer::Secret(Ok(v)));
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(shown.contains("7 bytes"), "{shown}");
}

/// A listener on 127.0.0.1 answering one request with `response`; the
/// request it read comes back on the channel.
fn one_shot_server(response: &'static str) -> (u16, std::sync::mpsc::Receiver<String>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        // Headers, then a body of Content-Length bytes.
        loop {
            let n = s.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let len = text
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if got.len() >= end + 4 + len {
                    break;
                }
            }
        }
        s.write_all(response.as_bytes()).unwrap();
        tx.send(String::from_utf8_lossy(&got).into_owned()).unwrap();
    });
    (port, rx)
}

fn http_session(script: &str, allow: &str) -> (tempfile::TempDir, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let plugin = t.join("p.luau");
    fs::write(&plugin, script).unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = [{allow}]\n",
            plugin.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    (dir, ed, plugins)
}

#[test]
fn http_end_to_end_through_curl() {
    if crate::procs::find_on_path("curl").is_none() {
        eprintln!("skipped: no curl");
        return;
    }
    let (port, request) = one_shot_server(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
    );
    let script = format!(
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local r, why = ed:http{{
                    url = "http://127.0.0.1:{port}/v1/ocr",
                    headers = {{ Authorization = "Bearer hunter2", ["Content-Type"] = "application/json" }},
                    body = '{{"q":"x"}}',
                }}
                if not r then ed:notify("failed: " .. why) return end
                ed:notify(r.status .. "|" .. r.headers["content-type"] .. "|" .. r.headers["set-cookie"] .. "|" .. r.body)
            end)
        end)"#
    );
    let (_dir, mut ed, mut plugins) = http_session(&script, "\"net:127.0.0.1\"");
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.message(), "200|application/json|a=1, b=2|{\"ok\":true}");
    let got = request.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(got.starts_with("POST /v1/ocr HTTP/1.1\r\n"), "{got}");
    assert!(got.contains("Authorization: Bearer hunter2\r\n"), "{got}");
    assert!(got.ends_with("\r\n\r\n{\"q\":\"x\"}"), "{got}");
}

#[test]
fn http_returns_a_redirect_and_refuses_ungranted_hosts() {
    if crate::procs::find_on_path("curl").is_none() {
        eprintln!("skipped: no curl");
        return;
    }
    let (port, _request) = one_shot_server(
        "HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    let script = format!(
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local r = ed:http{{ url = "http://127.0.0.1:{port}/" }}
                local _, no = ed:http{{ url = "https://elsewhere.example/" }}
                local _, bad = ed:http{{ url = "http://elsewhere.example/" }}
                ed:notify(r.status .. "|" .. r.headers.location .. "|" .. no .. "|" .. bad)
            end)
        end)"#
    );
    let (_dir, mut ed, mut plugins) = http_session(&script, "\"net:127.0.0.1\"");
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    let m = ed.message().to_owned();
    assert!(
        m.starts_with(
            "302|https://elsewhere.example/|plugin p may not make requests to elsewhere.example"
        ),
        "{m}"
    );
    assert!(
        m.ends_with("|http: elsewhere.example needs https (http only for this machine)"),
        "{m}"
    );
}

#[test]
fn http_arguments_are_checked_at_once() {
    let script = r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local out = {}
                for _, req in {
                    { url = "https://h/", method = "GET X" },
                    { url = "https://h/", headers = { ["Bad Name"] = "v" } },
                    { url = "https://h/", headers = { A = "line\r\nInjected: 1" } },
                    { url = "https://h/", body = "a\0b" },
                } do
                    local ok, e = pcall(ed.http, ed, req)
                    table.insert(out, tostring(e):match("http: [^\n]*") or tostring(e))
                end
                ed:notify(table.concat(out, ";"))
            end)
        end)"#;
    let (_dir, mut ed, mut plugins) = http_session(script, "\"net:h\"");
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        ed.message(),
        "http: not a method: \"GET X\";http: not a header name: \"Bad Name\";http: header A: one line of at most 16 KiB;http: the body holds a NUL byte"
    );
}
