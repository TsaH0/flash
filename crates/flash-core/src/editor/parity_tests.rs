//! Stage 11b: the parity table test (design §5; plan 11b-1).
//!
//! The manifest (`docs/reference/helix-25.07.1/parity.tsv`) has one row
//! per binding of Helix 25.07.1's default keymap, plus Flash-only and
//! removed rows. This test parses the pinned keymap itself, expanding it
//! as `expand.py` does, and checks the manifest and Flash's default
//! keymap against it. It only checks wiring: behaviour tests carry the
//! weight, and a row counts as ready only when one of them claims it with
//! `test_keys::covers`, which proves the keys were pressed.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use super::*;

const MANIFEST: &str = include_str!("../../../../docs/reference/helix-25.07.1/parity.tsv");
const HELIX: &str = include_str!("../../../../docs/reference/helix-25.07.1/keymap-default.rs.txt");

/// Bindings Flash has today that the manifest removes (its `today` column
/// is `remove`): allowed until 11b-1's Task 6 removes them.
const REMOVALS_PENDING: bool = true;

/// Sticky `Z` rows share their targets with `z`; they come with Task 5's
/// sticky layers.
const STICKY_PENDING: bool = false;

/// The targets whose rows must be ready (bound and claimed) by now. Each
/// 11b-1 task adds its own; Task 6 replaces the list with the gate column.
const READY_TARGETS: &[&str] = &[
    "find-till-char",
    "find-next-char",
    "till-prev-char",
    "find-prev-char",
    "extend-till-char",
    "extend-next-char",
    "extend-till-prev-char",
    "extend-prev-char",
    "replace-char",
    "repeat-last-motion",
    // Task 2: registers, yank and paste.
    "select-register",
    "copy",
    "paste-after",
    "paste-before",
    "replace-with-yanked",
    "delete-selection-noyank",
    "change-selection-noyank",
    "yank-to-clipboard",
    "yank-main-selection-to-clipboard",
    "insert-register",
    // Task 3: goto, visual rows, paging, view mode z (not sticky Z: T5).
    "move-visual-line-down",
    "move-visual-line-up",
    "extend-visual-line-down",
    "extend-visual-line-up",
    "goto-line",
    "goto-file-start",
    "extend-to-file-start",
    "goto-last-line",
    "extend-to-last-line",
    "goto-column",
    "extend-to-column",
    "goto-first-nonwhitespace",
    "goto-window-top",
    "goto-window-center",
    "goto-window-bottom",
    "goto-next-buffer",
    "goto-previous-buffer",
    "move-line-down",
    "move-line-up",
    "extend-line-down",
    "extend-line-up",
    "goto-last-modification",
    "page-up",
    "page-down",
    "page-cursor-half-up",
    "page-cursor-half-down",
    "align-view-center",
    "align-view-top",
    "align-view-bottom",
    "align-view-middle",
    "scroll-up",
    "scroll-down",
    "goto-line-end-newline",
    "move-line-last-char",
    "extend-line-last-char",
    "move-line-start",
    "extend-line-start",
    "extend-left",
    "extend-right",
    // Task 4: edits, selections, history, space v, and the kept bindings.
    "add-newline-above",
    "add-newline-below",
    "align-selections",
    "append-line-end",
    "append-mode",
    "change-selection",
    "collapse",
    "command-line",
    "commit-undo-checkpoint",
    "complete",
    "copy-selection-on-next-line",
    "copy-selection-on-prev-line",
    "count 0",
    "count 1",
    "count 2",
    "count 3",
    "count 4",
    "count 5",
    "count 6",
    "count 7",
    "count 8",
    "count 9",
    "decrement",
    "delete-backward",
    "delete-forward",
    "delete-selection",
    "delete-word-backward",
    "delete-word-forward",
    "earlier",
    "ensure-selections-forward",
    "extend-document-end",
    "extend-document-start",
    "extend-down",
    "extend-line-end",
    "extend-mode",
    "extend-next-long-word-end",
    "extend-next-long-word-start",
    "extend-next-word-end",
    "extend-next-word-start",
    "extend-page-down",
    "extend-page-up",
    "extend-prev-long-word-start",
    "extend-prev-word-start",
    "extend-search-next",
    "extend-search-previous",
    "extend-up",
    "extend-word-left",
    "extend-word-right",
    "flip-selections",
    "goto-definition",
    "hover",
    "increment",
    "indent",
    "insert-at-line-start",
    "insert-mode",
    "insert-newline",
    "insert-tab",
    "join-selections",
    "join-selections-space",
    "keep-matching",
    "keep-primary",
    "kill-to-line-end",
    "kill-to-line-start",
    "later",
    "merge-consecutive-selections",
    "merge-selections",
    "move-document-end",
    "move-document-start",
    "move-left",
    "move-line-first-nonblank",
    "move-next-long-word-end",
    "move-next-long-word-start",
    "move-next-word-end",
    "move-next-word-start",
    "move-prev-long-word-start",
    "move-prev-word-start",
    "move-right",
    "move-word-left",
    "move-word-right",
    "normal-mode",
    "open-above",
    "open-below",
    "redo",
    "remove-matching",
    "remove-primary-selection",
    "rotate-primary-backward",
    "rotate-primary-forward",
    "rotate-selection-contents-backward",
    "rotate-selection-contents-forward",
    "search",
    "search-backward",
    "search-next",
    "search-previous",
    "search-selection",
    "search-selection-detect-word-boundaries",
    "select-all",
    "select-line",
    "select-regex",
    "shrink-to-line-bounds",
    "split-lines",
    "split-regex",
    "substitute",
    "suspend",
    "switch-case",
    "switch-to-lowercase",
    "switch-to-uppercase",
    "trim-selections",
    "undo",
    "unindent",
    // Task 5: windows, sticky Z, opening files.
    "next-tile",
    "split",
    "vsplit",
    "close-view",
    "only",
    "jump-view-left",
    "jump-view-right",
    "jump-view-up",
    "jump-view-down",
    "hsplit-new",
    "vsplit-new",
    "goto-file",
    "goto-file-hsplit",
    "goto-file-vsplit",
];

/// One manifest row.
#[derive(Debug, Clone)]
struct Row {
    mode: &'static str,
    keys: String,
    helix: String,
    class: char,
    target: String,
    today: String,
    gate: String,
}

fn manifest() -> Vec<Row> {
    MANIFEST
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 8, "manifest row {l:?}");
            Row {
                mode: match f[0] {
                    "normal" => "normal",
                    "select" => "select",
                    "insert" => "insert",
                    m => panic!("mode {m:?}"),
                },
                keys: f[1].to_owned(),
                helix: f[2].to_owned(),
                class: f[3].chars().next().unwrap(),
                target: f[4].to_owned(),
                today: f[5].to_owned(),
                gate: f[6].to_owned(),
            }
        })
        .collect()
}

fn mode_id(mode: &str) -> ModeId {
    match mode {
        "normal" => ModeId::NORMAL,
        "select" => ModeId::EXTEND,
        "insert" => ModeId::INSERT,
        m => panic!("mode {m:?}"),
    }
}

fn seq(keys: &str) -> KeySeq {
    parse_sequence(keys)
        .unwrap_or_else(|e| panic!("{keys:?}: {e}"))
        .into_iter()
        .map(normalize)
        .collect()
}

/// What `keys` runs in `mode` of `ed`'s keymap: the command's name, then
/// its argument if it has one (`count 1`).
fn resolve(ed: &Editor, mode: &str, keys: &str) -> Option<String> {
    let action = ed.keymap().lookup(mode_id(mode), &seq(keys))?;
    let name = ed.commands().info(action.command)?.name.to_owned();
    Some(match &action.arg {
        Some(arg) => format!("{name} {arg}"),
        None => name,
    })
}

// ---- The pinned keymap, expanded as expand.py does ----

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Str(String),
    Arrow,
    Bar,
    Open,
    Close,
    Comma,
    Sticky,
    Ident(String),
}

/// The tokens `expand.py`'s regex finds; anything else is skipped.
fn tokens(src: &str) -> Vec<Tok> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'"' => {
                let mut s = String::new();
                i += 1;
                while b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    let ch = src[i..].chars().next().unwrap();
                    s.push(ch);
                    i += ch.len_utf8();
                }
                i += 1;
                out.push(Tok::Str(s));
            }
            b'=' if b.get(i + 1) == Some(&b'>') => {
                out.push(Tok::Arrow);
                i += 2;
            }
            b'|' => {
                out.push(Tok::Bar);
                i += 1;
            }
            b'{' => {
                out.push(Tok::Open);
                i += 1;
            }
            b'}' => {
                out.push(Tok::Close);
                i += 1;
            }
            b',' => {
                out.push(Tok::Comma);
                i += 1;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let word = &src[start..i];
                if word == "sticky" && src[i..].starts_with("=true") {
                    i += "=true".len();
                    out.push(Tok::Sticky);
                } else {
                    out.push(Tok::Ident(word.to_owned()));
                }
            }
            _ => i += 1,
        }
    }
    out
}

#[derive(Debug, Clone)]
enum Value {
    Cmd(String),
    Node(Node),
}

#[derive(Debug, Clone, Default)]
struct Node {
    sticky: bool,
    entries: BTreeMap<String, Value>,
}

fn parse(toks: &mut impl Iterator<Item = Tok>) -> Node {
    assert!(matches!(toks.next(), Some(Tok::Str(_))), "a node's label");
    let mut node = Node::default();
    let mut keys = Vec::new();
    loop {
        match toks.next().expect("unterminated node") {
            Tok::Sticky => node.sticky = true,
            Tok::Str(k) => keys.push(k),
            Tok::Bar | Tok::Comma => {}
            Tok::Arrow => {
                let value = match toks.next() {
                    Some(Tok::Open) => Value::Node(parse(toks)),
                    Some(Tok::Ident(cmd)) => Value::Cmd(cmd),
                    other => panic!("after =>: {other:?}"),
                };
                for k in keys.drain(..) {
                    node.entries.insert(k, value.clone());
                }
            }
            Tok::Close => return node,
            other => panic!("unexpected {other:?}"),
        }
    }
}

fn section(name: &str) -> Node {
    let start = HELIX.find(name).unwrap_or_else(|| panic!("{name}"));
    let mut toks = tokens(&HELIX[start..]).into_iter();
    loop {
        if toks.next().expect(name) == Tok::Open {
            return parse(&mut toks);
        }
    }
}

fn merge(base: &Node, over: &Node) -> Node {
    let mut out = base.clone();
    for (k, v) in &over.entries {
        let merged = match (out.entries.get(k), v) {
            (Some(Value::Node(a)), Value::Node(b)) => Value::Node(merge(a, b)),
            _ => v.clone(),
        };
        out.entries.insert(k.clone(), merged);
    }
    out
}

fn walk(mode: &str, node: &Node, prefix: &[String], out: &mut Vec<(String, String, String)>) {
    for (k, v) in &node.entries {
        let mut keys = prefix.to_vec();
        keys.push(k.clone());
        match v {
            Value::Node(n) => walk(mode, n, &keys, out),
            Value::Cmd(cmd) => out.push((mode.to_owned(), keys.join(" "), cmd.clone())),
        }
    }
}

/// Every binding of the pinned keymap: (mode, keys, Helix command).
fn helix_keys() -> Vec<(String, String, String)> {
    let normal = section("let normal = keymap!(");
    let select = merge(&normal, &section("select.merge_nodes(keymap!("));
    let insert = section("let insert = keymap!(");
    let mut out = Vec::new();
    for (mode, tree) in [
        ("normal", &normal),
        ("select", &select),
        ("insert", &insert),
    ] {
        walk(mode, tree, &[], &mut out);
    }
    out
}

// ---- Claims: the rows behaviour tests prove they pressed ----

/// Every `(mode, keys)` named in a `covers(…, &[…])` call in the crate's
/// sources, outside this file and the helper's definition.
fn claims() -> BTreeSet<(String, String)> {
    fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    rust_files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut out = BTreeSet::new();
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy();
        if name == "parity_tests.rs" || name == "test_keys.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let mut rest = text.as_str();
        while let Some(at) = rest.find("covers(") {
            rest = &rest[at + "covers(".len()..];
            // Only `covers(<editor>, &[<literals>])` claims anything.
            let Some(comma) = rest.find(',') else { break };
            let after = rest[comma + 1..].trim_start();
            let Some(list) = after.strip_prefix("&[") else {
                panic!(
                    "{}: covers needs a literal list: covers({}",
                    path.display(),
                    &rest[..comma + 1]
                );
            };
            rest = list;
            let open = 0;
            let (literals, used) = string_literals(&rest[open..]);
            for literal in literals {
                assert!(
                    !literal.contains('{'),
                    "{}: covers takes literal rows (not format!): {literal:?}",
                    path.display()
                );
                let (mode, keys) = literal
                    .split_once(' ')
                    .unwrap_or_else(|| panic!("{}: claim {literal:?}", path.display()));
                out.insert((mode.to_owned(), keys.to_owned()));
            }
            rest = &rest[open + used..];
        }
    }
    out
}

/// The string literals before the first `]` outside a literal in `s`
/// (escapes `\"` and `\\` read as Rust does), and the bytes read.
fn string_literals(s: &str) -> (Vec<String>, usize) {
    let mut out = Vec::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            ']' => return (out, i),
            '"' => {
                let mut lit = String::new();
                loop {
                    match chars.next().expect("unterminated literal") {
                        (_, '\\') => lit.push(chars.next().expect("escape").1),
                        (_, '"') => break,
                        (_, c) => lit.push(c),
                    }
                }
                out.push(lit);
            }
            _ => {}
        }
    }
    panic!("covers(…, &[…]) without ]")
}

#[test]
fn claims_read_escaped_literals() {
    let (lits, used) = string_literals(r#""normal \"", "select ]"] tail"#);
    assert_eq!(lits, ["normal \"", "select ]"]);
    assert_eq!(&r#""normal \"", "select ]"] tail"#[used..], "] tail");
}

// ---- The tests ----

#[test]
fn manifest_covers_the_pinned_keymap() {
    let helix = helix_keys();
    let pinned: BTreeSet<_> = helix.iter().cloned().collect();
    assert_eq!(pinned.len(), helix.len(), "the expansion has duplicates");
    let rows = manifest();
    let mut seen = BTreeSet::new();
    for r in &rows {
        assert!(seen.insert((r.mode, r.keys.clone())), "duplicate row {r:?}");
    }
    let listed: BTreeSet<_> = rows
        .iter()
        .filter(|r| r.helix != "-")
        .map(|r| (r.mode.to_owned(), r.keys.clone(), r.helix.clone()))
        .collect();
    let missing: Vec<_> = pinned.difference(&listed).collect();
    let extra: Vec<_> = listed.difference(&pinned).collect();
    assert!(missing.is_empty(), "Helix keys without a row: {missing:?}");
    assert!(extra.is_empty(), "rows not in the pinned keymap: {extra:?}");
    assert_eq!(listed.len(), 671);
}

#[test]
fn every_default_binding_has_a_row() {
    let ed = Editor::new(80, 24);
    let rows: HashSet<(&str, KeySeq)> = manifest().iter().map(|r| (r.mode, seq(&r.keys))).collect();
    let mut missing = Vec::new();
    for mode in ["normal", "select", "insert"] {
        for (keys, _) in ed.keymap().bindings(mode_id(mode)) {
            let keys: KeySeq = keys.into_iter().map(normalize).collect();
            if !rows.contains(&(mode, keys.clone())) {
                let name: Vec<String> = keys.iter().map(|&k| key_name(k)).collect();
                missing.push(format!("{mode} {}", name.join(" ")));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "default bindings without a row: {missing:?}"
    );
}

#[test]
fn deferred_and_removed_keys_are_unbound() {
    let ed = Editor::new(80, 24);
    let bound: Vec<String> = manifest()
        .iter()
        .filter(|r| matches!(r.class, 'D' | 'R'))
        .filter(|r| !(REMOVALS_PENDING && r.today == "remove"))
        .filter_map(|r| {
            resolve(&ed, r.mode, &r.keys).map(|c| format!("{} {} -> {c}", r.mode, r.keys))
        })
        .collect();
    assert!(
        bound.is_empty(),
        "deferred or removed rows still bound: {bound:?}"
    );
}

#[test]
fn rows_report_their_state() {
    let ed = Editor::new(80, 24);
    let claims = claims();
    let mut not_ready = Vec::new();
    for r in manifest()
        .iter()
        .filter(|r| matches!(r.class, 'S' | 'E' | 'P' | 'F'))
    {
        if !READY_TARGETS.contains(&r.target.as_str())
            || (STICKY_PENDING && r.keys.starts_with("Z "))
        {
            continue;
        }
        let state = match resolve(&ed, r.mode, &r.keys) {
            Some(c) if c == r.target => {
                if claims.contains(&(r.mode.to_owned(), r.keys.clone())) {
                    continue;
                }
                "bound, no test claims it".to_owned()
            }
            Some(c) => format!("old: {c}"),
            None => "unbound".to_owned(),
        };
        not_ready.push(format!(
            "{} {} ({}, gate {}): {state}",
            r.mode, r.keys, r.target, r.gate
        ));
    }
    assert!(
        not_ready.is_empty(),
        "rows not ready:\n{}",
        not_ready.join("\n")
    );
}

#[test]
fn claims_name_real_rows() {
    let rows: BTreeSet<(String, String)> = manifest()
        .iter()
        .map(|r| (r.mode.to_owned(), r.keys.clone()))
        .collect();
    let unknown: Vec<_> = claims().into_iter().filter(|c| !rows.contains(c)).collect();
    assert!(
        unknown.is_empty(),
        "claims of rows the manifest lacks: {unknown:?}"
    );
}
