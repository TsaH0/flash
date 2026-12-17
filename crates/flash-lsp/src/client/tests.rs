//! The manager's pure parts: conversions, frames, paths and waiting publishes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use flash_core::lsp::CompletionItem;
use flash_core::{Revision, Text};
use serde_json::{Value, json};

use crate::encoding::Encoding;

use super::answers::{
    MAX_COMPLETIONS, completion_item, completion_items, diagnostic, encoded_len, flatten_symbols,
    frames, hover_text, sort_key, uint,
};
use super::paths::{file_uri, uri_to_path, workspace_root};
use super::process::queue_publish;

#[test]
fn hover_renders_markdown_but_preserves_literal_code_and_plaintext() {
    let md = "```rust\ncore::time::Duration\n```\n\n```rust\npub const fn from_millis(millis: u64) -> Duration\n```\n\n---\n\nCreates a `Duration`.";
    assert_eq!(
        hover_text(&json!({"kind": "markdown", "value": md})).as_deref(),
        Some(
            "core::time::Duration\n\npub const fn from_millis(millis: u64) -> Duration\n\nCreates a Duration."
        )
    );
    assert_eq!(
        hover_text(&json!({"kind": "plaintext", "value": md})).as_deref(),
        Some(md)
    );
    assert_eq!(
        hover_text(&json!(["**Example**", {"language":"rust","value":"// `literal`"}])).as_deref(),
        Some("Example\n// `literal`")
    );
}

/// The old path: every item sorted and decoded, then matched, then
/// capped; the raw-first path must give the same items.
fn completions_the_old_way(items: &[Value], text: &Text, word: &str) -> Vec<CompletionItem> {
    let mut sorted: Vec<&Value> = items.iter().collect();
    sorted.sort_by(|a, b| sort_key(a).cmp(sort_key(b)));
    let all: Vec<CompletionItem> = sorted
        .into_iter()
        .filter_map(|item| completion_item(item, text, Encoding::Utf16, false))
        .collect();
    let mut items = flash_core::lsp::matching(all, word);
    items.truncate(MAX_COMPLETIONS);
    items
}

fn completion_reply(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| {
            let label = match i % 5 {
                0 => format!("value_{i}"),
                1 => format!("Value{i}"),
                2 => format!("my_val_{i}"),
                3 => format!("other{i}"),
                _ => format!("v_a_l{i}"),
            };
            let mut item = serde_json::json!({ "label": label });
            if i % 3 == 0 {
                item["sortText"] = format!("{:05}", (i * 7919) % n).into();
            }
            if i % 4 == 0 {
                item["filterText"] = format!("val{i}").into();
            }
            // Some do not decode: a text edit without its new text.
            if i % 11 == 0 {
                item["textEdit"] = serde_json::json!({ "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": 0, "character": 0 } } });
            }
            if i % 6 == 0 {
                item["additionalTextEdits"] = serde_json::json!([{ "range": {
                    "start": { "line": 1, "character": 0 },
                    "end": { "line": 1, "character": 0 } }, "newText": "use x;\n" }]);
            }
            item
        })
        .collect()
}

#[test]
fn completions_are_matched_before_decoding_with_the_same_result() {
    let text = Text::from("fn main() {\n    val\n}\n");
    let items = completion_reply(5_000);
    for word in ["", "val", "Val", "vl", "zzz", "value_1"] {
        let got = completion_items(&items, &text, word, Encoding::Utf16, false);
        let want = completions_the_old_way(&items, &text, word);
        assert_eq!(got, want, "word {word:?}");
    }
    assert_eq!(
        completion_items(&items, &text, "val", Encoding::Utf16, false).len(),
        MAX_COMPLETIONS
    );
}

fn range(sl: u32, sc: u32, el: u32, ec: u32) -> Value {
    json!({ "start": { "line": sl, "character": sc }, "end": { "line": el, "character": ec } })
}

#[test]
fn document_symbols_are_flattened_with_containers() {
    // Nested: depth first, the name's range, the parent as container.
    let nested = json!([
        { "name": "outer", "kind": 2, "range": range(0, 0, 9, 1),
          "selectionRange": range(0, 4, 0, 9),
          "children": [
            { "name": "inner", "kind": 12, "range": range(1, 0, 3, 1),
              "selectionRange": range(1, 3, 1, 8),
              "children": [
                { "name": "deep", "kind": 13, "range": range(2, 4, 2, 8) }
              ] },
            { "name": "second", "kind": 12, "range": range(4, 0, 4, 9),
              "selectionRange": range(4, 3, 4, 9) }
          ] },
        { "name": "after", "kind": 23, "range": range(10, 0, 10, 5),
          "selectionRange": range(10, 0, 10, 5) }
    ]);
    let got: Vec<(String, u32, Option<String>, u32)> = flatten_symbols(&nested)
        .into_iter()
        .map(|r| {
            (
                r.name,
                r.kind,
                r.container,
                uint(&r.range["start"]["character"]).unwrap(),
            )
        })
        .collect();
    let want = [
        ("outer", 2, None, 4),
        ("inner", 12, Some("outer"), 3),
        ("deep", 13, Some("inner"), 4),
        ("second", 12, Some("outer"), 3),
        ("after", 23, None, 0),
    ];
    let want: Vec<_> = want
        .iter()
        .map(|&(n, k, c, ch)| (n.to_owned(), k, c.map(str::to_owned), ch))
        .collect();
    assert_eq!(got, want);
    // Flat: the container's name and the location's file and range; a
    // workspace symbol with only a URI is skipped.
    let flat = json!([
        { "name": "f", "kind": 12, "containerName": "m",
          "location": { "uri": "file:///w/b.rs", "range": range(3, 1, 3, 2) } },
        { "name": "lazy", "kind": 12, "location": { "uri": "file:///w/c.rs" } }
    ]);
    let got = flatten_symbols(&flat);
    assert_eq!(got.len(), 1);
    assert_eq!(
        (
            got[0].name.as_str(),
            got[0].container.as_deref(),
            got[0].uri
        ),
        ("f", Some("m"), Some("file:///w/b.rs"))
    );
    assert!(flatten_symbols(&Value::Null).is_empty());
}

/// Each symbol keeps its whole range (what a picker preview
/// highlights): a nested one's `range`, a flat one's location's.
#[test]
fn symbols_keep_their_whole_extent() {
    let nested = json!([
        { "name": "f", "kind": 12, "range": range(0, 0, 4, 1),
          "selectionRange": range(0, 3, 0, 4),
          "children": [
            { "name": "x", "kind": 13, "range": range(1, 8, 1, 9) }
          ] }
    ]);
    let got = flatten_symbols(&nested);
    assert_eq!(got[0].range, &range(0, 3, 0, 4));
    assert_eq!(got[0].extent, Some(&range(0, 0, 4, 1)));
    // Only a range: it is both.
    assert_eq!(got[1].range, &range(1, 8, 1, 9));
    assert_eq!(got[1].extent, Some(&range(1, 8, 1, 9)));
    let flat = json!([
        { "name": "g", "kind": 12,
          "location": { "uri": "file:///w/b.rs", "range": range(2, 0, 7, 1) } }
    ]);
    let got = flatten_symbols(&flat);
    assert_eq!(got[0].extent, Some(&range(2, 0, 7, 1)));
}

/// Regression: a line or character past `u32::MAX` was truncated (line
/// 2^32 read as line 0). It saturates, so it lands past the text's end
/// and is clamped there, as any line past the end is.
#[test]
fn a_position_past_u32_saturates() {
    let text = Text::from("ab\ncd\n");
    let huge = u64::from(u32::MAX) + 1;
    let range = json!({
        "start": {"line": huge, "character": 0},
        "end": {"line": huge, "character": huge},
    });
    let d = diagnostic(
        &json!({"range": range, "message": "m"}),
        &text,
        Encoding::Utf8,
        false,
    )
    .unwrap();
    assert_eq!((d.start, d.end), (6, 6));
    let d = diagnostic(
        &json!({"range": {
            "start": {"line": 1, "character": huge},
            "end": {"line": 1, "character": huge},
        }, "message": "m"}),
        &text,
        Encoding::Utf8,
        false,
    )
    .unwrap();
    assert_eq!((d.start, d.end), (5, 5), "the line's end");
    let item = completion_item(
        &json!({"label": "x", "textEdit": {"newText": "x", "range": range}}),
        &text,
        Encoding::Utf8,
        false,
    )
    .unwrap();
    assert_eq!(item.replace, Some((6, 6)));
}

#[test]
fn frames_split_between_commits_at_the_byte_budget() {
    let r = Revision::from_raw;
    // Each change is `"xxxx"` (6 bytes encoded) or `"\u0001"` (8).
    let commit = |n: u64, text: &str| (r(n), vec![json!(text)]);
    let shape = |frames: Vec<(Revision, Vec<Value>)>| -> Vec<(u64, usize)> {
        frames
            .into_iter()
            .map(|(rev, c)| (rev.get(), c.len()))
            .collect()
    };
    let small = || (1..=4).map(|n| commit(n, "xxxx"));
    assert_eq!(shape(frames(small(), 24)), [(4, 4)]);
    assert_eq!(shape(frames(small(), 23)), [(3, 3), (4, 1)]);
    assert_eq!(shape(frames(small(), 12)), [(2, 2), (4, 2)]);
    // A commit over the budget goes alone; the ones around it do not.
    let big = "\u{1}".repeat(10);
    let mixed = [
        commit(1, "xxxx"),
        commit(2, &big),
        commit(3, "xxxx"),
        commit(4, "xxxx"),
    ];
    assert_eq!(shape(frames(mixed, 20)), [(1, 1), (2, 1), (4, 2)]);
    assert_eq!(encoded_len(&json!("\u{1}")), 8);
    assert!(frames(std::iter::empty(), 10).is_empty());
    // Alone, even over the budget (not sized).
    assert_eq!(shape(frames([commit(7, &big)], 1)), [(7, 1)]);
}

#[test]
fn completion_additional_edits_use_negotiated_offsets() {
    let text = Text::from("😀x\r\nve");
    let mut candidate = json!({"label":"vector", "additionalTextEdits":[{
        "range": {"start":{"line":0,"character":2}, "end":{"line":0,"character":3}},
        "newText":"import"
    }]});
    let parse = |v: &Value| completion_item(v, &text, Encoding::Utf16, false);
    assert_eq!(
        parse(&candidate).unwrap().additional,
        [(4..5, "import".into())]
    );
    // Never apply only the primary edit, or round down half a surrogate pair.
    candidate["additionalTextEdits"][0]["range"]["start"]["character"] = json!(1);
    assert!(parse(&candidate).is_none());
    assert!(parse(&json!({"label":"x","textEdit":{"newText":"y"}})).is_none());
}

/// Review: a column past its line's end clamps to the end (LSP
/// 3.17, Position), so the import is kept; one inside a character is
/// still refused, and so is a line past the last.
#[test]
fn completion_additional_edits_clamp_columns_past_the_line() {
    let text = Text::from("a\r\n😀\r\nz");
    let at = |line: u32, character: u32, enc: Encoding| {
        let item = json!({"label":"v", "additionalTextEdits":[{
            "range": {"start":{"line":line,"character":character},
                      "end":{"line":line,"character":character}},
            "newText":"i"
        }]});
        completion_item(&item, &text, enc, false).map(|c| c.additional[0].0.start)
    };
    for enc in [Encoding::Utf8, Encoding::Utf16] {
        assert_eq!(at(0, 99, enc), Some(1), "{enc:?}");
        assert_eq!(at(1, 99, enc), Some(7), "{enc:?}");
        assert_eq!(at(2, 1, enc), Some(10), "{enc:?}");
        assert_eq!(at(2, 5, enc), Some(10), "{enc:?}");
        assert_eq!(at(3, 0, enc), None, "{enc:?}");
    }
    // Inside the emoji: half a surrogate pair, or mid-sequence.
    assert_eq!(at(1, 1, Encoding::Utf16), None);
    assert_eq!(at(1, 2, Encoding::Utf8), None);
    assert_eq!(at(1, 2, Encoding::Utf16), Some(7));
}

#[test]
fn uris_round_trip() {
    let p = Path::new("/tmp/a b/é.rs");
    let uri = file_uri(p);
    assert_eq!(uri, "file:///tmp/a%20b/%C3%A9.rs");
    assert_eq!(uri_to_path(&uri).unwrap(), p);
    assert_eq!(uri_to_path("http://x"), None);
    assert_eq!(uri_to_path("file:///a%2"), None);
}

/// Regression: `file://localhost/a/b.rs` read as the relative path
/// `localhost/a/b.rs`. The authority is local when empty or
/// `localhost`; another host is not a local file.
#[test]
fn a_uri_authority_is_not_part_of_the_path() {
    assert_eq!(
        uri_to_path("file://localhost/a/b.rs"),
        Some(PathBuf::from("/a/b.rs"))
    );
    assert_eq!(
        uri_to_path("file://LOCALHOST/a%20b"),
        Some(PathBuf::from("/a b"))
    );
    assert_eq!(
        uri_to_path("file:///a/b.rs"),
        Some(PathBuf::from("/a/b.rs"))
    );
    assert_eq!(uri_to_path("file://server/share/x"), None);
    assert_eq!(uri_to_path("file://localhost"), None);
}

#[test]
fn the_outermost_root_below_home() {
    let base = std::env::temp_dir().join(format!("flash-root-{}", std::process::id()));
    let member = base.join("ws/crates/one/src");
    std::fs::create_dir_all(&member).unwrap();
    std::fs::write(base.join("ws/Cargo.toml"), "").unwrap();
    std::fs::write(base.join("ws/crates/one/Cargo.toml"), "").unwrap();
    let roots = vec!["Cargo.toml".to_owned()];
    assert_eq!(
        workspace_root(&member.join("lib.rs"), &roots),
        base.join("ws")
    );
    let lone = base.join("lone");
    std::fs::create_dir_all(&lone).unwrap();
    assert_eq!(
        workspace_root(&lone.join("a.rs"), &roots),
        lone,
        "no marker: the file's directory"
    );
    std::fs::remove_dir_all(&base).unwrap();
}

/// A file named relative to the working directory (`flash main.rs`):
/// the root is found above the working directory too, and is never an
/// empty path (a server cannot start in "").
#[test]
fn a_relative_path_is_resolved_from_the_working_directory() {
    // Tests run in the crate's directory, inside the workspace.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap();
    let roots = vec!["Cargo.toml".to_owned()];
    assert_eq!(workspace_root(Path::new("src/lib.rs"), &roots), workspace);
    assert_eq!(workspace_root(Path::new("lib.rs"), &roots), workspace);
    let uri = file_uri(Path::new("src/lib.rs"));
    assert!(
        uri.starts_with("file:///") && uri.ends_with("/crates/flash-lsp/src/lib.rs"),
        "{uri}"
    );
}

// ---- waiting publishes ----

fn publish(uri: &str, version: Option<i64>, message: &str) -> Value {
    let mut p = json!({ "uri": uri, "diagnostics": [{ "message": message }] });
    if let Some(v) = version {
        p["version"] = json!(v);
    }
    p
}

fn kept(by_uri: &HashMap<String, Value>, uri: &str) -> String {
    by_uri[uri]["diagnostics"][0]["message"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Regression: publishes waiting for the manager are kept per URI by
/// highest version, so a stale publish that arrives after a fresh one
/// in the same drain does not replace it; arrival order only breaks
/// ties.
#[test]
fn the_highest_version_waiting_is_kept() {
    let mut by_uri = HashMap::new();
    queue_publish(&mut by_uri, publish("a", Some(5), "fresh"));
    queue_publish(&mut by_uri, publish("a", Some(4), "stale"));
    assert_eq!(kept(&by_uri, "a"), "fresh");
    queue_publish(&mut by_uri, publish("a", Some(6), "newer"));
    assert_eq!(kept(&by_uri, "a"), "newer");
    queue_publish(&mut by_uri, publish("a", Some(6), "same version, later"));
    assert_eq!(kept(&by_uri, "a"), "same version, later");
    queue_publish(&mut by_uri, publish("a", None, "unversioned"));
    assert_eq!(kept(&by_uri, "a"), "same version, later");
    queue_publish(&mut by_uri, publish("b", None, "unversioned"));
    queue_publish(&mut by_uri, publish("b", None, "unversioned, later"));
    assert_eq!(kept(&by_uri, "b"), "unversioned, later");
}
