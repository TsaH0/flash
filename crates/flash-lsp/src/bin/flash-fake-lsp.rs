//! A scripted language server for Flash's tests (Stage 10). It keeps the
//! documents it is sent, applying `didChange` in the encoding it chose,
//! and answers `flash/text` with what it has, so a test can compare the
//! server's text with the editor's; with `"open": true`, it answers with
//! the documents it has open instead, one `<uri> <languageId>` per line,
//! sorted; with `"log": true`, every document message received so far, in
//! order, one `<method> <uri>` per line.
//!
//! Flags:
//! - `--encoding utf-8|utf-16|none`: what to choose (`none`: say nothing,
//!   which means UTF-16); default `utf-8` if offered.
//! - `--full-sync`: ask for whole texts (`change: 1`).
//! - `--diagnose`: after each open or change, one diagnostic (versioned)
//!   per occurrence of `BAD` in the text.
//! - `--flood N`: after each open or change, N diagnostic batches.
//! - `--no-version`: diagnostics without a version.
//! - `--hang`: answer `initialize`, then nothing.
//! - `--crash-after N`: exit with status 1 after N messages.
//! - `--ignore-shutdown`: never answer `shutdown`, ignore `exit`.
//! - `--delay-ms D`: wait D ms before each answer.
//! - `--reject-init`: answer `initialize` with an error.
//! - `--no-init`: never answer `initialize`.
//! - `--sync-none`: ask for no text changes (`change: 0`).
//! - Hover answers also say how many `$/cancelRequest`s arrived.
//! - `--stall-ms D`: after the first `didChange`, stop reading for D ms
//!   (the client's writer backs up).
//! - `--decode-uris`: publish diagnostics under the URI rebuilt from the
//!   path without percent-encoding `+`, `(`, `)` and the like, as servers
//!   that build URIs from paths do (`c++` for the client's `c%2B%2B`).
//! - `--then-stale`: right after each versioned publish, publish one
//!   diagnostic ("stale") under the version before it (a late publish
//!   arriving after a fresh one).
//! - `--shutdown-log PATH --shutdown-reply-ms D`: answer `shutdown` after
//!   D ms, then write to PATH, one per line, `shutdown`, then `exit` and
//!   `replied` in the order they happened (`exit` before `replied` if the
//!   client sent `exit` without waiting for the answer), and exit. Reads
//!   on a thread of its own (not with `--stall-ms`).
//! - `--ask-config`: with `--stall-ms`, halfway through the stall send the
//!   client a `workspace/configuration` request (id `"cfg"`); `flash/text`
//!   with `"answers": true` lists the ids of the answers received.
//! - `--canonical-uris`: publish diagnostics under the URI of the file's
//!   canonical path (links resolved), as servers that resolve them do.
//! - Pickers (Stage 11c-2): `textDocument/documentSymbol` answers each
//!   `fn NAME` of the document as a `DocumentSymbol` (kind 12) whose
//!   children are the `let NAME`s on its line; `workspace/symbol` answers
//!   every `fn NAME` of every open document whose name contains the
//!   query, flat, with `containerName` `fake`; `textDocument/references`
//!   answers every occurrence of the word at the position, the first
//!   left out unless `includeDeclaration` is true.
//! - `--stale-on-reopen`: when a URI it closed is opened again, publish
//!   one diagnostic ("stale") under the version that URI had when it was
//!   closed, instead of anything for the new open: a late publish from
//!   before the reopen.
//! - `--language-features` (ADR-021): offers semantic tokens with deltas
//!   (legend `function`, `variable`, `keyword`; modifiers `readonly`,
//!   `deprecated`): `fn` and `let` are keywords, the word after `fn` a
//!   function, the word after `let` a readonly variable (either also
//!   deprecated if it starts with `old`); a delta against
//!   the last answer's `resultId` is one edit (the changed middle), any
//!   other previous ID a full answer. Folding ranges: each `{` to its `}`
//!   (`collapsedText` `{…}`), and each run of `//` lines (kind
//!   `comment`, no text). Linked editing: in a tag's name, that name
//!   and its pair's (`<a>` and `</a>`, paired by nesting); elsewhere every
//!   whole-word occurrence of the word at the position; with a
//!   `wordPattern`.

use std::collections::HashMap;
use std::io::{self, BufReader, Write};
use std::time::Duration;

use flash_lsp::framing::{MAX_MESSAGE, read_message, write_message};
use serde_json::{Value, json};

#[derive(Default)]
struct Flags {
    encoding: Option<String>,
    full: bool,
    diagnose: bool,
    flood: usize,
    no_version: bool,
    hang: bool,
    crash_after: Option<usize>,
    ignore_shutdown: bool,
    delay: Duration,
    stall: Duration,
    reject_init: bool,
    no_init: bool,
    sync_none: bool,
    decode_uris: bool,
    canonical_uris: bool,
    ask_config: bool,
    stale_on_reopen: bool,
    then_stale: bool,
    shutdown_log: Option<String>,
    shutdown_reply: Duration,
    language_features: bool,
}

fn flags() -> Flags {
    let mut f = Flags::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--encoding" => f.encoding = args.next(),
            "--full-sync" => f.full = true,
            "--diagnose" => f.diagnose = true,
            "--flood" => f.flood = args.next().and_then(|n| n.parse().ok()).unwrap_or(0),
            "--no-version" => f.no_version = true,
            "--hang" => f.hang = true,
            "--decode-uris" => f.decode_uris = true,
            "--canonical-uris" => f.canonical_uris = true,
            "--ask-config" => f.ask_config = true,
            "--stale-on-reopen" => f.stale_on_reopen = true,
            "--then-stale" => f.then_stale = true,
            "--crash-after" => f.crash_after = args.next().and_then(|n| n.parse().ok()),
            "--ignore-shutdown" => f.ignore_shutdown = true,
            "--shutdown-log" => f.shutdown_log = args.next(),
            "--shutdown-reply-ms" => {
                f.shutdown_reply =
                    Duration::from_millis(args.next().and_then(|n| n.parse().ok()).unwrap_or(0))
            }
            "--delay-ms" => {
                f.delay =
                    Duration::from_millis(args.next().and_then(|n| n.parse().ok()).unwrap_or(0))
            }
            "--reject-init" => f.reject_init = true,
            "--no-init" => f.no_init = true,
            "--sync-none" => f.sync_none = true,
            "--language-features" => f.language_features = true,
            "--stall-ms" => {
                f.stall =
                    Duration::from_millis(args.next().and_then(|n| n.parse().ok()).unwrap_or(0))
            }
            _ => {}
        }
    }
    f
}

fn send(out: &mut impl Write, v: &Value) {
    let _ = write_message(out, &serde_json::to_vec(v).unwrap());
}

/// Where each line of `s` starts, by the protocol's rule: `\n`, `\r\n`
/// and a lone `\r` end a line.
fn line_starts(s: &str) -> Vec<usize> {
    let b = s.as_bytes();
    let mut starts = vec![0];
    for (i, &c) in b.iter().enumerate() {
        if c == b'\n' || (c == b'\r' && b.get(i + 1) != Some(&b'\n')) {
            starts.push(i + 1);
        }
    }
    starts
}

/// Byte offset of an LSP position in `s`.
fn offset(s: &str, p: &Value, utf16: bool) -> usize {
    let line = p["line"].as_u64().unwrap_or(0) as usize;
    let character = p["character"].as_u64().unwrap_or(0) as usize;
    let Some(&start) = line_starts(s).get(line) else {
        return s.len();
    };
    let mut units = 0;
    for (i, c) in s[start..].char_indices() {
        if c == '\n' || c == '\r' || units >= character {
            return start + i;
        }
        units += if utf16 { c.len_utf16() } else { c.len_utf8() };
    }
    s.len()
}

fn position(s: &str, at: usize, utf16: bool) -> Value {
    let starts = line_starts(&s[..at]);
    let mut line = starts.len() - 1;
    let mut line_start = starts[line];
    // A CR at `at` is lone only if no LF follows it in `s`.
    if line_start == at
        && at > 0
        && s.as_bytes()[at - 1] == b'\r'
        && s.as_bytes().get(at) == Some(&b'\n')
    {
        line -= 1;
        line_start = starts[line];
    }
    let prefix = &s[line_start..at];
    let character = if utf16 {
        prefix.encode_utf16().count()
    } else {
        prefix.len()
    };
    json!({ "line": line, "character": character })
}

/// The range `start..end` of `s`.
fn span(s: &str, start: usize, end: usize, utf16: bool) -> Value {
    json!({ "start": position(s, start, utf16), "end": position(s, end, utf16) })
}

/// Each word following `prefix` in `s`: its offset and the word.
fn words_after<'a>(s: &'a str, prefix: &str) -> Vec<(usize, &'a str)> {
    s.match_indices(prefix)
        .map(|(i, _)| i + prefix.len())
        .map(|at| {
            let len = s[at..]
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(s.len() - at);
            (at, &s[at..at + len])
        })
        .filter(|(_, w)| !w.is_empty())
        .collect()
}

/// The offsets of `word` in `s` as a whole word.
fn occurrences(s: &str, word: &str) -> Vec<usize> {
    if word.is_empty() {
        return Vec::new();
    }
    let part = |c: char| c.is_alphanumeric() || c == '_';
    s.match_indices(word)
        .map(|(i, _)| i)
        .filter(|&i| {
            !s[..i].chars().next_back().is_some_and(part)
                && !s[i + word.len()..].chars().next().is_some_and(part)
        })
        .collect()
}

fn main() {
    let f = flags();
    let stdin = io::stdin();
    // `--shutdown-log` reads on a thread, so `shutdown` can wait for
    // `exit` with a timeout; otherwise here (`--stall-ms` stops reading).
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let mut direct = None;
    if f.shutdown_log.is_some() {
        std::thread::spawn(move || {
            let mut input = BufReader::new(io::stdin().lock());
            while let Ok(Some(body)) = read_message(&mut input, MAX_MESSAGE) {
                if tx.send(body).is_err() {
                    break;
                }
            }
        });
    } else {
        direct = Some(BufReader::new(stdin.lock()));
    }
    let mut next = || match &mut direct {
        Some(input) => read_message(input, MAX_MESSAGE).ok().flatten(),
        None => rx.recv().ok(),
    };
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut docs: HashMap<String, String> = HashMap::new();
    let mut languages: HashMap<String, String> = HashMap::new();
    let mut utf16 = true;
    let mut received = 0;
    let mut stall = f.stall;
    let mut cancelled = 0;
    let mut log: Vec<String> = Vec::new();
    // Ids of the answers to this server's own requests.
    let mut answers: Vec<String> = Vec::new();
    // The version each URI had when it was closed (`--stale-on-reopen`).
    let mut closed_at: HashMap<String, Value> = HashMap::new();
    let mut versions: HashMap<String, Value> = HashMap::new();
    // The last semantic tokens sent for each URI, and their result ID.
    let mut tokens_sent: HashMap<String, (String, Vec<u32>)> = HashMap::new();
    let mut next_result = 0u64;
    while let Some(body) = next() {
        received += 1;
        if f.crash_after.is_some_and(|n| received > n) {
            std::process::exit(1);
        }
        let Ok(m) = serde_json::from_slice::<Value>(&body) else {
            continue;
        };
        let method = m["method"].as_str().unwrap_or_default();
        let id = m.get("id").cloned();
        let params = &m["params"];
        // An answer to a request of this server's.
        if m.get("method").is_none() {
            if let Some(id) = &id {
                answers.push(id.as_str().map_or_else(|| id.to_string(), str::to_owned));
            }
            continue;
        }
        if let Some(uri) = params["textDocument"]["uri"].as_str() {
            log.push(format!("{method} {uri}"));
        }
        if !f.delay.is_zero() && id.is_some() {
            std::thread::sleep(f.delay);
        }
        let mut changed: Option<(String, Value)> = None;
        match method {
            "initialize" if f.no_init => continue,
            "initialize" if f.reject_init => {
                send(
                    &mut out,
                    &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": "no workspace for you" } }),
                );
                continue;
            }
            "initialize" => {
                let offered: Vec<&str> = params["capabilities"]["general"]["positionEncodings"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let chosen = match f.encoding.as_deref() {
                    Some("none") => None,
                    Some(e) if offered.contains(&e) => Some(e.to_owned()),
                    None if offered.contains(&"utf-8") => Some("utf-8".to_owned()),
                    _ => None,
                };
                utf16 = chosen.as_deref() != Some("utf-8");
                let mut caps = json!({
                    "textDocumentSync": { "openClose": true, "change": if f.sync_none { 0 } else if f.full { 1 } else { 2 } },
                    "hoverProvider": true,
                    "definitionProvider": true,
                    "completionProvider": {},
                });
                if let Some(e) = chosen {
                    caps["positionEncoding"] = json!(e);
                }
                if f.language_features {
                    caps["semanticTokensProvider"] = json!({
                        "legend": {
                            "tokenTypes": ["function", "variable", "keyword"],
                            "tokenModifiers": ["readonly", "deprecated"],
                        },
                        "full": { "delta": true },
                    });
                    caps["foldingRangeProvider"] = json!(true);
                    caps["linkedEditingRangeProvider"] = json!(true);
                }
                send(
                    &mut out,
                    &json!({ "jsonrpc": "2.0", "id": id, "result": { "capabilities": caps } }),
                );
                continue;
            }
            "shutdown" if f.shutdown_log.is_some() => {
                let is_exit = |b: Vec<u8>| {
                    serde_json::from_slice::<Value>(&b).is_ok_and(|m| m["method"] == "exit")
                };
                let mut order = vec!["shutdown"];
                if rx.recv_timeout(f.shutdown_reply).is_ok_and(is_exit) {
                    order.push("exit");
                }
                send(
                    &mut out,
                    &json!({ "jsonrpc": "2.0", "id": id, "result": null }),
                );
                order.push("replied");
                if !order.contains(&"exit")
                    && rx.recv_timeout(Duration::from_secs(5)).is_ok_and(is_exit)
                {
                    order.push("exit");
                }
                let log = f.shutdown_log.as_deref().unwrap_or_default();
                let _ = std::fs::write(log, order.join("\n") + "\n");
                std::process::exit(0);
            }
            "shutdown" if f.ignore_shutdown => continue,
            "exit" if f.ignore_shutdown => continue,
            "exit" => std::process::exit(0),
            "textDocument/didOpen" => {
                let d = &params["textDocument"];
                let uri = d["uri"].as_str().unwrap_or_default().to_owned();
                docs.insert(
                    uri.clone(),
                    d["text"].as_str().unwrap_or_default().to_owned(),
                );
                languages.insert(
                    uri.clone(),
                    d["languageId"].as_str().unwrap_or_default().to_owned(),
                );
                changed = Some((uri, d["version"].clone()));
            }
            "textDocument/didChange" => {
                if !std::mem::take(&mut stall).is_zero() {
                    if f.ask_config {
                        std::thread::sleep(f.stall / 2);
                        send(
                            &mut out,
                            &json!({ "jsonrpc": "2.0", "id": "cfg", "method": "workspace/configuration", "params": { "items": [{}] } }),
                        );
                        std::thread::sleep(f.stall / 2);
                    } else {
                        std::thread::sleep(f.stall);
                    }
                }
                let d = &params["textDocument"];
                let uri = d["uri"].as_str().unwrap_or_default().to_owned();
                let text = docs.entry(uri.clone()).or_default();
                for c in params["contentChanges"].as_array().into_iter().flatten() {
                    match c.get("range") {
                        Some(r) => {
                            let a = offset(text, &r["start"], utf16);
                            let b = offset(text, &r["end"], utf16).max(a);
                            text.replace_range(a..b, c["text"].as_str().unwrap_or_default());
                        }
                        None => *text = c["text"].as_str().unwrap_or_default().to_owned(),
                    }
                }
                changed = Some((uri, d["version"].clone()));
            }
            "$/cancelRequest" => cancelled += 1,
            "textDocument/didClose" => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
                docs.remove(uri);
                languages.remove(uri);
                if let Some(v) = versions.remove(uri) {
                    closed_at.insert(uri.to_owned(), v);
                }
            }
            _ => {}
        }
        if let Some((uri, version)) = changed {
            versions.insert(uri.clone(), version.clone());
            if f.stale_on_reopen
                && method == "textDocument/didOpen"
                && let Some(old) = closed_at.remove(&uri)
            {
                let p = json!({ "uri": uri, "version": old, "diagnostics": [{
                    "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
                    "severity": 1,
                    "message": "stale",
                }]});
                send(
                    &mut out,
                    &json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": p }),
                );
                continue;
            }
            let text = docs.get(&uri).cloned().unwrap_or_default();
            let published = if f.decode_uris {
                loose_uri(&uri)
            } else if f.canonical_uris {
                flash_lsp::uri_to_path(&uri)
                    .and_then(|p| std::fs::canonicalize(p).ok())
                    .map_or_else(|| uri.clone(), |p| flash_lsp::file_uri(&p))
            } else {
                uri.clone()
            };
            let mut batch = |items: Vec<Value>| {
                let mut p = json!({ "uri": published, "diagnostics": items });
                if !f.no_version {
                    p["version"] = version.clone();
                }
                send(
                    &mut out,
                    &json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": p }),
                );
                if let Some(v) = version.as_i64().filter(|_| f.then_stale && !f.no_version) {
                    let stale = json!({ "uri": published, "version": v - 1, "diagnostics": [{
                        "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
                        "severity": 1,
                        "message": "stale",
                    }]});
                    send(
                        &mut out,
                        &json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": stale }),
                    );
                }
            };
            if f.diagnose {
                let items = text
                    .match_indices("BAD")
                    .map(|(i, _)| {
                        json!({
                            "range": { "start": position(&text, i, utf16), "end": position(&text, i + 3, utf16) },
                            "severity": 1,
                            "message": "found BAD",
                        })
                    })
                    .collect();
                batch(items);
            }
            for n in 0..f.flood {
                batch(vec![json!({
                    "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
                    "severity": 2,
                    "message": format!("flood {n}"),
                })]);
            }
            continue;
        }
        let Some(id) = id else {
            continue;
        };
        if f.hang {
            continue;
        }
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        let result = match method {
            "shutdown" => Value::Null,
            "flash/text" if params["log"] == true => json!(log.join("\n")),
            "flash/text" if params["answers"] == true => json!(answers.join("\n")),
            "flash/text" if params["open"] == true => {
                let mut open: Vec<String> = languages
                    .iter()
                    .map(|(uri, language)| format!("{uri} {language}"))
                    .collect();
                open.sort();
                json!(open.join("\n"))
            }
            "flash/text" => json!(docs.get(params["uri"].as_str().unwrap_or_default())),
            // A plugin's request (Stage 13c): its params back.
            "flash/echo" => params.clone(),
            "textDocument/hover" => {
                let p = &params["position"];
                json!({ "contents": { "kind": "plaintext", "value": format!("hover {}:{} cancelled {cancelled}", p["line"], p["character"]) } })
            }
            "textDocument/documentSymbol" => {
                let text = docs.get(uri).cloned().unwrap_or_default();
                let symbols: Vec<Value> = words_after(&text, "fn ")
                    .into_iter()
                    .map(|(at, name)| {
                        let line_end = text[at..].find('\n').map_or(text.len(), |i| at + i);
                        let children: Vec<Value> = words_after(&text[..line_end], "let ")
                            .into_iter()
                            .filter(|&(c, _)| c > at)
                            .map(|(c, child)| {
                                let r = span(&text, c, c + child.len(), utf16);
                                json!({ "name": child, "kind": 13, "range": r, "selectionRange": r })
                            })
                            .collect();
                        let r = span(&text, at, at + name.len(), utf16);
                        json!({ "name": name, "kind": 12, "range": r, "selectionRange": r,
                                "children": children })
                    })
                    .collect();
                json!(symbols)
            }
            "workspace/symbol" => {
                let query = params["query"].as_str().unwrap_or_default();
                let mut uris: Vec<&String> = docs.keys().collect();
                uris.sort();
                let symbols: Vec<Value> = uris
                    .into_iter()
                    .flat_map(|u| {
                        let text = &docs[u];
                        words_after(text, "fn ")
                            .into_iter()
                            .filter(|(_, name)| name.contains(query))
                            .map(|(at, name)| {
                                json!({ "name": name, "kind": 12, "containerName": "fake",
                                        "location": { "uri": u, "range": span(text, at, at + name.len(), utf16) } })
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                json!(symbols)
            }
            "textDocument/references" => {
                let text = docs.get(uri).cloned().unwrap_or_default();
                let at = offset(&text, &params["position"], utf16);
                let word = |c: char| c.is_alphanumeric() || c == '_';
                let start = text[..at]
                    .char_indices()
                    .rev()
                    .find(|&(_, c)| !word(c))
                    .map_or(0, |(i, c)| i + c.len_utf8());
                let end = text[at..]
                    .find(|c: char| !word(c))
                    .map_or(text.len(), |i| at + i);
                let name = &text[start..end];
                let declaration = params["context"]["includeDeclaration"] == true;
                let found: Vec<Value> = occurrences(&text, name)
                    .into_iter()
                    .skip(usize::from(!declaration))
                    .map(|o| json!({ "uri": uri, "range": span(&text, o, o + name.len(), utf16) }))
                    .collect();
                json!(found)
            }
            "textDocument/semanticTokens/full" | "textDocument/semanticTokens/full/delta" => {
                let text = docs.get(uri).cloned().unwrap_or_default();
                let data = semantic_tokens(&text, utf16);
                next_result += 1;
                let result_id = format!("r{next_result}");
                let previous =
                    tokens_sent.insert(uri.to_owned(), (result_id.clone(), data.clone()));
                match previous {
                    Some((prev_id, prev)) if params["previousResultId"] == json!(prev_id) => {
                        let prefix = prev.iter().zip(&data).take_while(|(a, b)| a == b).count();
                        let suffix = prev[prefix..]
                            .iter()
                            .rev()
                            .zip(data[prefix..].iter().rev())
                            .take_while(|(a, b)| a == b)
                            .count();
                        json!({ "resultId": result_id, "edits": [{
                            "start": prefix,
                            "deleteCount": prev.len() - prefix - suffix,
                            "data": &data[prefix..data.len() - suffix],
                        }]})
                    }
                    _ => json!({ "resultId": result_id, "data": data }),
                }
            }
            "textDocument/foldingRange" => {
                let text = docs.get(uri).cloned().unwrap_or_default();
                json!(folding_ranges(&text))
            }
            "textDocument/linkedEditingRange" => {
                let text = docs.get(uri).cloned().unwrap_or_default();
                let at = offset(&text, &params["position"], utf16);
                let word = |c: char| c.is_alphanumeric() || c == '_';
                let start = text[..at]
                    .char_indices()
                    .rev()
                    .find(|&(_, c)| !word(c))
                    .map_or(0, |(i, c)| i + c.len_utf8());
                let end = text[at..]
                    .find(|c: char| !word(c))
                    .map_or(text.len(), |i| at + i);
                let name = &text[start..end];
                let found = tag_pair(&text, at).unwrap_or_else(|| {
                    occurrences(&text, name)
                        .into_iter()
                        .map(|o| (o, o + name.len()))
                        .collect()
                });
                let ranges: Vec<Value> = found
                    .into_iter()
                    .map(|(a, b)| span(&text, a, b, utf16))
                    .collect();
                if ranges.is_empty() {
                    Value::Null
                } else {
                    json!({ "ranges": ranges, "wordPattern": "[A-Za-z_][A-Za-z0-9_]*" })
                }
            }
            "textDocument/definition" => json!({
                "uri": uri,
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } },
            }),
            "textDocument/completion" => {
                let text = docs.get(uri).cloned().unwrap_or_default();
                let at = offset(&text, &params["position"], utf16);
                let word_start = text[..at]
                    .rfind(|c: char| !c.is_alphanumeric() && c != '_')
                    .map_or(0, |i| i + 1);
                // Out of order by `sortText`, one not matching the typed
                // word (unless it is empty): the client sorts and filters.
                let word = &text[word_start..at];
                json!([
                    { "label": "unrelated", "sortText": "0" },
                    { "label": format!("{word}beta"), "sortText": "2", "textEdit": {
                        "range": { "start": position(&text, word_start, utf16), "end": position(&text, at, utf16) },
                        "newText": "beta_value",
                    }},
                    { "label": format!("{word}alpha"), "sortText": "1" },
                ])
            }
            _ => Value::Null,
        };
        send(
            &mut out,
            &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        );
    }
    // A server that will not stop even when its input ends (it must be
    // killed).
    if f.ignore_shutdown {
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }
}

/// The names of the tag pair whose name holds `at` (`<name` and its
/// `</name`, matched by nesting, as a markup server pairs them, whatever
/// their names now are), if `at` is in a tag's name.
fn tag_pair(text: &str, at: usize) -> Option<Vec<(usize, usize)>> {
    let name = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    // Every tag: whether it closes, and its name's bytes.
    let tags: Vec<(bool, usize, usize)> = text
        .match_indices('<')
        .map(|(i, _)| {
            let close = text[i + 1..].starts_with('/');
            let start = i + 1 + usize::from(close);
            let end = text[start..]
                .find(|c| !name(c))
                .map_or(text.len(), |n| start + n);
            (close, start, end)
        })
        .collect();
    let here = tags.iter().position(|&(_, a, b)| a <= at && at <= b)?;
    let (close, a, b) = tags[here];
    let mut depth = 0usize;
    let pair = if close {
        tags[..here].iter().rev().find(|&&(c, _, _)| {
            if c {
                depth += 1;
                false
            } else if depth == 0 {
                true
            } else {
                depth -= 1;
                false
            }
        })
    } else {
        tags[here + 1..].iter().find(|&&(c, _, _)| {
            if !c {
                depth += 1;
                false
            } else if depth == 0 {
                true
            } else {
                depth -= 1;
                false
            }
        })
    }?;
    let mut ranges = vec![(a, b), (pair.1, pair.2)];
    ranges.sort_unstable();
    Some(ranges)
}

/// The semantic tokens of `text` (`--language-features`), relative.
fn semantic_tokens(text: &str, utf16: bool) -> Vec<u32> {
    let mut tokens: Vec<(usize, usize, u32, u32)> = Vec::new();
    for (keyword, ty, modifiers) in [("fn ", 0, 0), ("let ", 1, 1)] {
        for at in occurrences(text, keyword.trim_end()) {
            if text[at..].starts_with(keyword) {
                tokens.push((at, at + keyword.len() - 1, 2, 0));
            }
        }
        for (at, word) in words_after(text, keyword) {
            let deprecated = if word.starts_with("old") { 2 } else { 0 };
            tokens.push((at, at + word.len(), ty, modifiers | deprecated));
        }
    }
    tokens.sort_unstable();
    let (mut line, mut character) = (0u64, 0u64);
    let mut data = Vec::new();
    for (start, end, ty, modifiers) in tokens {
        let p = position(text, start, utf16);
        let q = position(text, end, utf16);
        let (l, c) = (
            p["line"].as_u64().unwrap(),
            p["character"].as_u64().unwrap(),
        );
        let len = q["character"].as_u64().unwrap() - c;
        let delta_start = if l == line { c - character } else { c };
        data.extend([
            (l - line) as u32,
            delta_start as u32,
            len as u32,
            ty,
            modifiers,
        ]);
        (line, character) = (l, c);
    }
    data
}

/// The folding ranges of `text` (`--language-features`).
fn folding_ranges(text: &str) -> Vec<Value> {
    let mut ranges = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut comments: Option<(usize, usize)> = None;
    for (n, line) in text.split('\n').enumerate() {
        if line.trim_start().starts_with("//") {
            comments = Some(comments.map_or((n, n), |(a, _)| (a, n)));
        } else if let Some((a, b)) = comments.take()
            && a < b
        {
            ranges.push(json!({ "startLine": a, "endLine": b, "kind": "comment" }));
        }
        for c in line.chars() {
            match c {
                '{' => open.push(n),
                '}' => {
                    if let Some(a) = open.pop()
                        && a < n
                    {
                        ranges
                            .push(json!({ "startLine": a, "endLine": n, "collapsedText": "{…}" }));
                    }
                }
                _ => {}
            }
        }
    }
    ranges
}

/// `uri` with every percent-escape decoded except those a path needs kept
/// (`%20` and `%25`): how a server that rebuilds a URI from a path tends to
/// spell it (`--decode-uris`).
fn loose_uri(uri: &str) -> String {
    let b = uri.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| std::str::from_utf8(b.get(i + 1..i + 3)?).ok())
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(c) if c != b' ' && c != b'%' && c.is_ascii_graphic() => {
                out.push(c);
                i += 3;
            }
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| uri.to_owned())
}
