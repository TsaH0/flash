//! Parsing, highlighting, and the worker (Stage 9).

use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flash_core::syntax::{Edits, Span, SyntaxDone, SyntaxJob};
use flash_core::{ChangeSet, DocumentId, Editor, Owner, Request, Text, Transaction, ViewId};
use proptest::prelude::*;

use crate::worker::merge;
use crate::{DocState, Syntax, SyntaxWorker, flatten, languages};

fn editor_with(text: &str, path: &str) -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    for info in languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    let doc = ed.open(Text::from(text), Some(path.into()));
    let view = ed.open_view(doc).unwrap();
    (ed, doc, view)
}

fn job_of(ed: &mut Editor) -> Option<SyntaxJob> {
    ed.take_requests().into_iter().find_map(|r| match r {
        Request::Syntax(job) => Some(job),
        _ => None,
    })
}

fn not_cancelled() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn cpp_files_are_detected_without_a_language_command() {
    for ext in [
        "cpp", "CPP", "cc", "cxx", "hpp", "hh", "hxx", "C", "c++", "h++", "c", "h",
    ] {
        let expected = if matches!(ext, "c" | "h") { "c" } else { "cpp" };
        let (mut ed, doc, _) = editor_with("int main() {}", &format!("main.{ext}"));
        assert_eq!(ed.language_name(doc), Some(expected), ".{ext}");
        let done = Syntax::new()
            .run(&mut None, job_of(&mut ed).unwrap(), &not_cancelled())
            .unwrap();
        assert!(
            done.spans
                .iter()
                .any(|s| s.start == 4 && done.captures[s.capture as usize] == "function")
        );
    }
}

#[test]
fn every_grammar_parses_and_its_query_compiles() {
    let mut syntax = Syntax::new();
    let samples = [
        ("rust", "fn main() { let x = 1; }\n"),
        ("toml", "[a]\nb = \"c\"\n"),
        ("json", "{\"a\": [1, true, null]}\n"),
        ("c", "int main(void) { return 0; }\n"),
        ("cpp", "int main() { return 0; }\n"),
        ("python", "def f(x):\n    return x + 1\n"),
    ];
    assert_eq!(languages().len(), samples.len());
    for (name, source) in samples {
        let tree = syntax.parse_fresh(name, &Text::from(source)).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "{name}: {}",
            tree.root_node().to_sexp()
        );
        let captures = syntax.capture_names(name).unwrap();
        assert!(!captures.is_empty(), "{name}");
    }
    assert!(syntax.capture_names("cobol").is_none());
}

#[test]
fn flatten_innermost_wins_and_first_pattern_wins() {
    const A: u32 = 7;
    const B: u32 = 8;
    const C: u32 = 9;
    let mut captures = vec![(0, 10, 0, A), (2, 4, 1, B), (2, 4, 0, C)];
    let s = |start, end, capture| Span {
        start,
        end,
        capture,
    };
    assert_eq!(
        flatten(&mut captures),
        [s(0, 2, A), s(2, 4, C), s(4, 10, A)]
    );
    // Siblings, a gap, and nesting two deep.
    let mut captures = vec![(0, 3, 0, A), (5, 20, 0, B), (6, 12, 0, C), (8, 9, 0, A)];
    assert_eq!(
        flatten(&mut captures),
        [
            s(0, 3, A),
            s(5, 6, B),
            s(6, 8, C),
            s(8, 9, A),
            s(9, 12, C),
            s(12, 20, B)
        ]
    );
    // Empty captures are dropped; adjacent equal captures merge.
    let mut captures = vec![(0, 0, 0, A), (1, 2, 0, A), (2, 3, 0, A)];
    assert_eq!(flatten(&mut captures), [s(1, 3, A)]);
}

#[test]
fn generic_variables_do_not_hide_function_names() {
    for (path, source) in [
        ("test.c", "int sample(int arg) { return arg; }"),
        ("test.py", "def sample(arg):\n    return arg\n"),
    ] {
        let (mut ed, _, _) = editor_with(source, path);
        let done = Syntax::new()
            .run(&mut None, job_of(&mut ed).unwrap(), &not_cancelled())
            .unwrap();
        for (word, expected) in [("sample", "function"), ("arg", "variable")] {
            let at = source.find(word).unwrap();
            let span = done.spans.iter().find(|s| s.start == at).unwrap();
            assert_eq!(
                done.captures[span.capture as usize], expected,
                "{path}: {word}"
            );
        }
    }
}

/// A specific capture beats a broad one on the same node, whatever the
/// query's order (the second zip): a method call is `function.method`,
/// not the `property` its field identifier matched first; a Python
/// builtin is `function.builtin`, not the plain call's `function`.
#[test]
fn specific_captures_win_over_broad_ones() {
    for (path, source, word, expected) in [
        (
            "a.rs",
            "fn f(n: i32) -> i32 { n.abs() }\n",
            "abs",
            "function.method",
        ),
        ("a.py", "print(len(x))\n", "print", "function.builtin"),
        ("a.py", "print(len(x))\n", "len", "function.builtin"),
        // Unchanged: a plain call, and a parameter (C's @variable fallback).
        ("a.c", "int f(int a) { return g(a); }", "g", "function"),
        ("a.c", "int f(int a) { return g(a); }", "a)", "variable"),
    ] {
        let (mut ed, _, _) = editor_with(source, path);
        let done = Syntax::new()
            .run(&mut None, job_of(&mut ed).unwrap(), &not_cancelled())
            .unwrap();
        let at = source.find(word).unwrap();
        let span = done.spans.iter().find(|s| s.start == at).unwrap();
        assert_eq!(
            done.captures[span.capture as usize], expected,
            "{path}: {word}"
        );
    }
}

#[test]
fn keywords_are_captured() {
    let (mut ed, doc, _) = editor_with("fn main() {}\n", "main.rs");
    let job = job_of(&mut ed).unwrap();
    let mut syntax = Syntax::new();
    let mut state = None;
    let done = syntax.run(&mut state, job, &not_cancelled()).unwrap();
    assert_eq!(done.doc, doc);
    let fn_span = done.spans.iter().find(|s| s.start == 0).unwrap();
    assert_eq!(fn_span.end, 2);
    assert_eq!(done.captures[fn_span.capture as usize], "keyword");
    let main = done.spans.iter().find(|s| s.start == 3).unwrap();
    assert!(done.captures[main.capture as usize].starts_with("function"));
    // Spans are sorted, disjoint, and inside the window.
    assert!(done.spans.windows(2).all(|w| w[0].end <= w[1].start));
    assert!(done.spans.iter().all(|s| s.end <= done.windows[0].end));
}

/// The tree after random edits, parsed incrementally with the editor's
/// recorded edits, equals a fresh parse of the same text.
fn incremental_matches_fresh(base: &str, steps: &[Vec<(usize, usize, String)>]) {
    let (mut ed, doc, view) = editor_with(base, "a.rs");
    let mut syntax = Syntax::new();
    let mut state: Option<DocState> = None;
    let job = job_of(&mut ed).unwrap();
    syntax.run(&mut state, job, &not_cancelled()).unwrap();
    for step in steps {
        let text = ed.document(doc).unwrap().text().clone();
        let len = text.byte_len();
        let s = text.to_string();
        let mut edits: Vec<(std::ops::Range<usize>, &str)> = Vec::new();
        let mut at = 0;
        for (a, b, insert) in step {
            let a = floor(&s, at.max(*a % (len + 1)));
            let b = floor(&s, a.max(*b % (len + 1)));
            if a < at {
                continue;
            }
            edits.push((a..b, insert.as_str()));
            at = b + 1;
        }
        let edits: Vec<_> = edits.into_iter().filter(|(r, _)| r.end <= len).collect();
        let changes = ChangeSet::from_edits(len, edits).unwrap();
        ed.commit(view, Transaction::new(changes, None)).unwrap();
        if let Some(job) = job_of(&mut ed) {
            assert!(
                matches!(job.edits, Edits::Incremental { .. }),
                "{:?}",
                job.edits
            );
            syntax.run(&mut state, job, &not_cancelled()).unwrap();
        }
        let current = ed.document(doc).unwrap().text().clone();
        let fresh = syntax.parse_fresh("rust", &current).unwrap();
        let incremental = state.as_ref().unwrap().tree();
        assert_eq!(nodes(incremental), nodes(&fresh), "after {step:?} on {s:?}");
    }
}

/// A node: kind, byte range, start and end points.
type NodeInfo = (
    String,
    std::ops::Range<usize>,
    (usize, usize),
    (usize, usize),
);

/// Every node: kind, byte range, and start and end points (the shape
/// alone, `to_sexp`, would not see wrong points).
fn nodes(tree: &tree_sitter::Tree) -> Vec<NodeInfo> {
    let mut out = Vec::new();
    let mut cursor = tree.walk();
    'walk: loop {
        let n = cursor.node();
        out.push((
            n.kind().to_owned(),
            n.byte_range(),
            (n.start_position().row, n.start_position().column),
            (n.end_position().row, n.end_position().column),
        ));
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                break 'walk;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
    out
}

fn floor(s: &str, mut at: usize) -> usize {
    at = at.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn rust_piece() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("fn ".to_owned()),
        Just("let x = 1;".to_owned()),
        Just("{".to_owned()),
        Just("}".to_owned()),
        Just("\n".to_owned()),
        Just("\"s\"".to_owned()),
        Just("// é 老\n".to_owned()),
        Just("(a, b)".to_owned()),
        Just("".to_owned()),
    ]
}

proptest! {
    // 64 cases by default (each parses twice per step); PROPTEST_CASES
    // raises it for the stage gate.
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(64)
    ))]
    #[test]
    fn incremental_parse_equals_a_fresh_parse(
        base in prop::collection::vec(rust_piece(), 0..30).prop_map(|v| v.concat()),
        steps in prop::collection::vec(
            prop::collection::vec((any::<usize>(), any::<usize>(), rust_piece()), 1..4),
            1..6,
        ),
    ) {
        incremental_matches_fresh(&base, &steps);
    }
}

#[test]
fn chunked_input_matches_contiguous() {
    let source = "fn main() {\n    let s = \"老虎\";\n}\n".repeat(2_000);
    let text = Text::from(source.as_str());
    assert!(text.chunks().count() > 1, "the text spans several chunks");
    let mut syntax = Syntax::new();
    let chunked = syntax.parse_fresh("rust", &text).unwrap();
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .unwrap();
    let contiguous = parser.parse(&source, None).unwrap();
    assert_eq!(
        chunked.root_node().to_sexp(),
        contiguous.root_node().to_sexp()
    );
}

/// A worker whose deliveries go to a channel, and can be held: while the
/// test holds the gate, the worker blocks after finishing a job.
fn gated_worker() -> (SyntaxWorker, mpsc::Receiver<SyntaxDone>, Arc<Mutex<()>>) {
    let (tx, rx) = mpsc::channel();
    let gate = Arc::new(Mutex::new(()));
    let held = Arc::clone(&gate);
    let worker = SyntaxWorker::spawn(move |done| {
        let _wait = held.lock().unwrap();
        tx.send(done).is_ok()
    })
    .unwrap();
    (worker, rx, gate)
}

#[test]
fn jobs_before_a_parse_finishes_are_coalesced() {
    let (mut ed, _, view) = editor_with(&"fn a() {}\n".repeat(50), "a.rs");
    let (worker, rx, gate) = gated_worker();
    let hold = gate.lock().unwrap();
    worker.submit(job_of(&mut ed).unwrap());
    // The worker has the first job and is blocked delivering it; four more
    // edits each queue a job into the same slot.
    std::thread::sleep(Duration::from_millis(50));
    for i in 0..4 {
        let len = ed
            .document(ed.view(view).unwrap().doc())
            .unwrap()
            .text()
            .byte_len();
        let c = ChangeSet::from_edits(len, [(i..i, "x")]).unwrap();
        ed.commit(view, Transaction::new(c, None)).unwrap();
        worker.submit(job_of(&mut ed).unwrap());
    }
    drop(hold);
    let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let second = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let doc = ed.view(view).unwrap().doc();
    assert_eq!(second.revision, ed.document(doc).unwrap().revision());
    assert!(first.revision < second.revision);
    assert!(
        rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "one result, not four"
    );
    // The coalesced edits brought the tree to the final text: highlights
    // of the shifted `fn`s match a fresh run.
    let mut fresh = Syntax::new();
    let mut state = None;
    let mut job = job_of(&mut ed).unwrap_or_else(|| SyntaxJob {
        doc,
        job: u64::MAX,
        revision: second.revision,
        language: second.language.clone(),
        edits: Edits::Reset,
        text: ed.document(doc).unwrap().text().clone(),
        windows: second.windows.clone(),
        objects: None,
    });
    job.edits = Edits::Reset;
    let want = fresh.run(&mut state, job, &not_cancelled()).unwrap();
    assert_eq!(second.spans, want.spans);
}

#[test]
fn close_cancels_and_forgets() {
    let big = "fn a() { let x = (1, 2); }\n".repeat(60_000);
    let (mut ed, doc, _) = editor_with(&big, "big.rs");
    let big_job = job_of(&mut ed).unwrap();
    // How long the big parse takes here (debug or release).
    let started = std::time::Instant::now();
    Syntax::new().parse_fresh("rust", &big_job.text).unwrap();
    let full = started.elapsed();
    let (worker, rx, _gate) = gated_worker();
    worker.submit(big_job);
    std::thread::sleep(full / 10);
    worker.close(doc);
    // A later job for it parses from scratch (no stale tree): a small
    // document under the same ID highlights, and arrives long before the
    // big parse could have finished (it was cancelled, not run out).
    let (mut small, _, _) = editor_with("fn b() {}\n", "b.rs");
    let mut job = job_of(&mut small).unwrap();
    job.doc = doc;
    job.edits = Edits::Incremental {
        base: flash_core::Revision::ZERO,
        edits: vec![],
    };
    let closed_at = std::time::Instant::now();
    worker.submit(job);
    let done = rx.recv_timeout(full * 4).unwrap();
    assert!(
        closed_at.elapsed() < full / 2,
        "small job after {:?}; a full parse takes {full:?}",
        closed_at.elapsed()
    );
    assert_eq!(done.windows.first(), Some(&(0..10)));
    assert!(done.spans.iter().any(|s| s.start == 0 && s.end == 2));
    assert!(
        rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "nothing for the closed parse"
    );
}

/// Owner syntax review: cancelling reached the parse but not the
/// highlight or text-object queries, so closing a file whose query was
/// running kept the worker from the next document (about 480 ms). A
/// cancelled run delivers nothing even when only its queries are left.
#[test]
fn review_a_cancel_stops_the_queries_too() {
    let big = "fn a() { let x = (1, 2); }\n".repeat(20_000);
    let (mut ed, _, _) = editor_with(&big, "big.rs");
    let mut job = job_of(&mut ed).unwrap();
    let mut syntax = Syntax::new();
    let mut state = None;
    syntax
        .run(&mut state, job.clone(), &not_cancelled())
        .unwrap();
    // The same revision again: the tree is reused, nothing is parsed.
    job.edits = Edits::Incremental {
        base: job.revision,
        edits: vec![],
    };
    let all = 0..job.text.byte_len();
    job.windows = vec![all];
    let cancelled = AtomicBool::new(true);
    assert!(
        syntax.run(&mut state, job.clone(), &cancelled).is_none(),
        "the highlight query ran on"
    );
    assert!(state.is_some(), "a parsed tree is kept");
    job.windows = vec![];
    job.objects = Some(Box::new(flash_core::syntax::ObjectQuery {
        id: 1,
        object: "function",
        kind: flash_core::syntax::ObjectKind::Select { around: false },
        ranges: vec![(0, 0)],
        count: 1,
    }));
    assert!(
        syntax.run(&mut state, job, &cancelled).is_none(),
        "the object query ran on"
    );
}

#[test]
fn a_job_for_an_unknown_language_delivers_nothing() {
    let (mut ed, _, _) = editor_with("fn b() {}\n", "b.rs");
    let mut job = job_of(&mut ed).unwrap();
    job.language = Arc::from("cobol");
    let mut syntax = Syntax::new();
    assert!(syntax.run(&mut None, job, &not_cancelled()).is_none());
}

#[test]
fn merged_jobs_keep_every_edit() {
    let (mut ed, _, view) = editor_with("fn a() {}\n", "a.rs");
    let first = job_of(&mut ed).unwrap();
    let mut jobs = Vec::new();
    for i in 0..3 {
        let len = ed.document(first.doc).unwrap().text().byte_len();
        let c = ChangeSet::from_edits(len, [(i..i, "x")]).unwrap();
        ed.commit(view, Transaction::new(c, None)).unwrap();
        jobs.push(job_of(&mut ed).unwrap());
    }
    let last = jobs.last().unwrap().clone();
    let mut jobs = jobs.into_iter();
    let mut merged = jobs.next().unwrap();
    for job in jobs {
        merged = merge(merged, job);
    }
    assert_eq!(merged.revision, last.revision);
    match &merged.edits {
        Edits::Incremental { base, edits } => {
            assert_eq!(*base, first.revision);
            let starts: Vec<usize> = edits.iter().map(|e| e.start_byte).collect();
            assert_eq!(starts, [0, 1, 2]);
        }
        Edits::Reset => panic!("expected the edits concatenated"),
    }
    // A job that does not start where the merged one ends resets.
    let stale = SyntaxJob {
        edits: Edits::Incremental {
            base: first.revision,
            edits: vec![],
        },
        ..last
    };
    assert_eq!(merge(merged, stale).edits, Edits::Reset);
}

/// Stress (PLAN Stage 9): 2,000 commits typed into a 2 MB Rust document
/// while the worker parses it, results installed as they arrive. Every
/// installed result is newer than the one before; none is installed
/// for an older revision; once the worker catches up, the highlights
/// equal a fresh parse's of the final text.
#[test]
fn typing_while_a_large_document_parses() {
    let big = "fn a(x: u32) -> u32 { let y = x + 1; y }\n".repeat(50_000);
    let (mut ed, doc, view) = editor_with(&big, "big.rs");
    let (tx, rx) = mpsc::channel();
    let worker = SyntaxWorker::spawn(move |done| tx.send(done).is_ok()).unwrap();
    // Installed results' revisions and windows.
    let mut installed: Vec<(flash_core::Revision, Vec<std::ops::Range<usize>>)> = Vec::new();
    type Installed = Vec<(flash_core::Revision, Vec<std::ops::Range<usize>>)>;
    let route = |ed: &mut Editor, installed: &mut Installed| {
        for r in ed.take_requests() {
            match r {
                Request::Syntax(job) => worker.submit(job),
                Request::SyntaxClose(d) => worker.close(d),
                _ => {}
            }
        }
        while let Ok(done) = rx.try_recv() {
            let seen = (done.revision, done.windows.clone());
            if ed.syntax_done(done).syntax {
                installed.push(seen);
            }
        }
    };
    route(&mut ed, &mut installed);
    let middle = big.len() / 2;
    let middle = middle - middle % 42;
    for i in 0..2_000 {
        let len = ed.document(doc).unwrap().text().byte_len();
        let at = (middle + i).min(len);
        let c = ChangeSet::from_edits(len, [(at..at, "x")]).unwrap();
        ed.commit(view, Transaction::new(c, None)).unwrap();
        route(&mut ed, &mut installed);
    }
    // Wait for the result of the final revision.
    let last = ed.document(doc).unwrap().revision();
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while installed.last().map(|i| i.0) != Some(last) {
        assert!(
            std::time::Instant::now() < deadline,
            "worker never caught up"
        );
        std::thread::sleep(Duration::from_millis(20));
        route(&mut ed, &mut installed);
    }
    assert!(
        installed.windows(2).all(|w| w[0].0 < w[1].0),
        "{:?}",
        installed.iter().map(|i| i.0).collect::<Vec<_>>()
    );
    // Fewer results than commits: jobs were coalesced while parsing.
    assert!(installed.len() < 2_000, "{} results", installed.len());
    // The installed highlights equal a fresh parse's.
    let text = ed.document(doc).unwrap().text().clone();
    // The windows the last result covered (what the cache holds).
    let windows = installed.last().unwrap().1.clone();
    assert!(!windows.is_empty());
    let fresh = Syntax::new()
        .run(
            &mut None,
            SyntaxJob {
                doc,
                job: u64::MAX,
                revision: last,
                language: Arc::from("rust"),
                edits: Edits::Reset,
                text,
                windows: windows.clone(),
                objects: None,
            },
            &not_cancelled(),
        )
        .unwrap();
    let document = ed.document(doc).unwrap();
    let got: Vec<(usize, usize, Option<&str>)> = document
        .syntax_spans(windows[0].clone())
        .iter()
        .filter(|s| s.end <= windows[0].end)
        .map(|s| (s.start, s.end, ed.scope_name(s.scope)))
        .collect();
    let want: Vec<(usize, usize, Option<String>)> = fresh
        .spans
        .iter()
        .filter(|s| s.end <= windows[0].end)
        .map(|s| {
            (
                s.start,
                s.end,
                Some(format!("syntax.{}", fresh.captures[s.capture as usize])),
            )
        })
        .collect();
    let got: Vec<(usize, usize, Option<String>)> = got
        .into_iter()
        .map(|(a, b, n)| (a, b, n.map(str::to_owned)))
        .collect();
    assert_eq!(got.len(), want.len());
    assert_eq!(got, want);
}

// ---- Stage 9 review (independent): failing tests ----

/// The worker's slot must stay bounded like the document's pending list
/// (`MAX_PENDING_EDITS`, DECISIONS 058): while a long parse runs, every
/// job for the document merges into the unstarted one, and the merged
/// edits are concatenated without limit.
#[test]
fn review_merged_edits_stay_bounded() {
    use flash_core::syntax::MAX_PENDING_EDITS;
    let text = "x\n".repeat(4_000);
    let (mut ed, doc, view) = editor_with(&text, "a.rs");
    job_of(&mut ed).unwrap();
    let mut jobs = Vec::new();
    for _ in 0..2 {
        // 3,000 cursors type one character each: 3,000 groups, under
        // the per-document limit.
        let len = ed.document(doc).unwrap().text().byte_len();
        let edits: Vec<(std::ops::Range<usize>, &str)> =
            (0..3_000).map(|i| (i * 2..i * 2, "y")).collect();
        let c = ChangeSet::from_edits(len, edits).unwrap();
        ed.commit(view, Transaction::new(c, None)).unwrap();
        let job = job_of(&mut ed).unwrap();
        assert!(matches!(job.edits, Edits::Incremental { .. }));
        jobs.push(job);
    }
    let second = jobs.pop().unwrap();
    let first = jobs.pop().unwrap();
    let merged = merge(first, second);
    if let Edits::Incremental { edits, .. } = &merged.edits {
        assert!(
            edits.len() <= MAX_PENDING_EDITS,
            "merged job holds {} edits, above MAX_PENDING_EDITS ({MAX_PENDING_EDITS})",
            edits.len()
        );
    }
}

/// Stage 10b (C): a window with more matches in progress at once than the
/// query cursor's limit (deeply nested generics) still gets every
/// highlight: the window is run again with a larger limit, instead of
/// Tree-sitter silently dropping matches.
#[test]
fn a_window_past_the_match_limit_is_fully_highlighted() {
    let n = 1000;
    let text = format!("type T = {}u8{};\n", "Vec<".repeat(n), ">".repeat(n));
    let (mut ed, _, _) = editor_with(&text, "main.rs");
    let job = job_of(&mut ed).unwrap();
    let mut syntax = Syntax::new();
    let mut state = None;
    let done = syntax.run(&mut state, job, &not_cancelled()).unwrap();
    let vec_starts: Vec<usize> = text.match_indices("Vec").map(|(i, _)| i).collect();
    assert_eq!(vec_starts.len(), n);
    let highlighted = vec_starts
        .iter()
        .filter(|&&i| done.spans.iter().any(|s| s.start <= i && i < s.end))
        .count();
    assert_eq!(highlighted, n, "every `Vec` has a highlight");
}

/// Stage 10b (C): a highlight query that does not compile is reported,
/// once per language, with the reason, instead of the language silently
/// going plain; later jobs are dropped quietly.
#[test]
fn a_broken_query_is_reported_once() {
    let (mut ed, doc, _) = editor_with("fn main() {}\n", "main.rs");
    let job = job_of(&mut ed).unwrap();
    let mut syntax = Syntax::new();
    let rust = crate::grammars::grammar("rust").unwrap();
    syntax.use_query("rust", (rust.language)(), "(no_such_node) @keyword");
    let mut state = None;
    let done = syntax
        .run(&mut state, job.clone(), &not_cancelled())
        .unwrap();
    assert!(done.spans.is_empty());
    let error = done.error.clone().expect("an error");
    assert!(error.contains("does not compile"), "{error}");
    // The editor says so.
    ed.syntax_done(done);
    assert!(ed.message().contains("rust") && ed.message().contains("not highlighted"));
    assert!(
        ed.message().contains("does not compile"),
        "{}",
        ed.message()
    );
    let _ = doc;
    // Once: the next job gets nothing back.
    assert!(syntax.run(&mut state, job, &not_cancelled()).is_none());
}

// ---- Stage 11b-2 T3: tree-sitter objects, end to end ----

/// Presses `keys` (keymap notation) in `ed`.
fn press(ed: &mut Editor, keys: &str) {
    for k in flash_core::parse_sequence(keys).unwrap() {
        ed.handle(&flash_core::Event::Key(k));
    }
}

/// Runs every queued syntax job through the worker's code, in order, and
/// hands the results back, until none is left.
fn settle(ed: &mut Editor, syntax: &mut Syntax, state: &mut Option<DocState>) {
    loop {
        let jobs: Vec<SyntaxJob> = ed
            .take_requests()
            .into_iter()
            .filter_map(|r| match r {
                Request::Syntax(job) => Some(job),
                _ => None,
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        for job in jobs {
            if let Some(done) = syntax.run(state, job, &not_cancelled()) {
                ed.syntax_done(done);
            }
        }
    }
}

/// `ed` on `text` at `path`, cursor at `cursor`, with its first jobs run.
fn objects_editor(
    text: &str,
    path: &str,
    cursor: usize,
) -> (Editor, ViewId, Syntax, Option<DocState>) {
    let (mut ed, _, view) = editor_with(text, path);
    let mut syntax = Syntax::new();
    let mut state = None;
    settle(&mut ed, &mut syntax, &mut state);
    ed.set_selection(
        view,
        flash_core::Selection::single(flash_core::Range::new(cursor, cursor + 1)),
    )
    .unwrap();
    (ed, view, syntax, state)
}

fn selected(ed: &Editor, view: ViewId) -> String {
    let r = *ed.selection(view).unwrap().primary();
    ed.view_document(view).unwrap().1.text().to_string()[r.start()..r.end()].to_owned()
}

/// Runs `keys` and the worker, and returns what is selected.
fn object_keys(
    ed: &mut Editor,
    view: ViewId,
    syntax: &mut Syntax,
    state: &mut Option<DocState>,
    keys: &str,
) -> String {
    press(ed, keys);
    settle(ed, syntax, state);
    selected(ed, view)
}

#[test]
fn textobject_queries_compile() {
    for name in ["rust", "c", "python"] {
        let q = crate::objects::query(name).unwrap_or_else(|| panic!("{name} has a query"));
        assert!(q.is_ok(), "{name}: {:?}", q.as_ref().err());
    }
    for name in ["toml", "json"] {
        assert!(crate::objects::query(name).is_none(), "{name} has none");
    }
}

#[test]
fn rust_functions_parameters_comments() {
    let src = "// one\n// two\nfn a(x: u8, y: u8) {\n    x;\n}\nfn b() {}\nfn c() {}\n";
    let at = |s: &str| src.find(s).unwrap();
    let (mut ed, v, mut sx, mut st) = objects_editor(src, "a.rs", at("x;"));
    assert_eq!(
        object_keys(&mut ed, v, &mut sx, &mut st, "m i f"),
        "{\n    x;\n}"
    );
    assert_eq!(
        object_keys(&mut ed, v, &mut sx, &mut st, "m a f"),
        "fn a(x: u8, y: u8) {\n    x;\n}"
    );
    let (mut ed, v, mut sx, mut st) = objects_editor(src, "a.rs", at("x: u8"));
    assert_eq!(object_keys(&mut ed, v, &mut sx, &mut st, "m i a"), "x: u8");
    assert_eq!(
        object_keys(&mut ed, v, &mut sx, &mut st, "m a a"),
        "x: u8,",
        "with its comma"
    );
    let (mut ed, v, mut sx, mut st) = objects_editor(src, "a.rs", at("one"));
    let comments = object_keys(&mut ed, v, &mut sx, &mut st, "m a c");
    assert!(
        comments.starts_with("// one") && comments.contains("// two"),
        "consecutive comments are one: {comments:?}"
    );
    // Jumps: whole functions, `count` times, back with the head first.
    let (mut ed, v, mut sx, mut st) = objects_editor(src, "a.rs", at("fn a"));
    assert_eq!(
        object_keys(&mut ed, v, &mut sx, &mut st, "] f"),
        "fn b() {}"
    );
    assert_eq!(
        object_keys(&mut ed, v, &mut sx, &mut st, "] f"),
        "fn c() {}"
    );
    assert_eq!(
        object_keys(&mut ed, v, &mut sx, &mut st, "[ f"),
        "fn b() {}"
    );
    let r = *ed.selection(v).unwrap().primary();
    assert!(r.head() < r.anchor(), "backward: the head at the start");
    let (mut ed, v, mut sx, mut st) = objects_editor(src, "a.rs", at("fn a"));
    assert_eq!(
        object_keys(&mut ed, v, &mut sx, &mut st, "2 ] f"),
        "fn c() {}"
    );
}

/// Owner decision 2: `] T` and `] e` jump on languages that have the
/// captures; a missing capture leaves the selection.
#[test]
fn test_and_entry_jumps() {
    let src = "fn x() {}\n#[test]\nfn t() {}\nstruct S { f: u8, g: u8 }\n";
    let (mut ed, v, mut sx, mut st) = objects_editor(src, "a.rs", 0);
    assert_eq!(
        object_keys(&mut ed, v, &mut sx, &mut st, "] T"),
        "fn t() {}"
    );
    assert_eq!(object_keys(&mut ed, v, &mut sx, &mut st, "] e"), "f: u8");
    assert_eq!(object_keys(&mut ed, v, &mut sx, &mut st, "] e"), "g: u8");
    assert_eq!(object_keys(&mut ed, v, &mut sx, &mut st, "[ e"), "f: u8");
    let py = "def a():\n    pass\n\ndef test_b():\n    pass\n";
    let (mut ed, v, mut sx, mut st) = objects_editor(py, "a.py", 0);
    assert_eq!(
        object_keys(&mut ed, v, &mut sx, &mut st, "] T"),
        "def test_b():\n    pass"
    );
    let c = "enum E { A, B };\nint main(void) { return 0; }\n";
    let (mut ed, v, mut sx, mut st) = objects_editor(c, "a.c", 0);
    assert_eq!(object_keys(&mut ed, v, &mut sx, &mut st, "] e"), "A");
    // C has no test capture: the selection stays, and the status says so.
    let before = selected(&ed, v);
    assert_eq!(object_keys(&mut ed, v, &mut sx, &mut st, "] T"), before);
    assert_eq!(ed.message(), "no test object for c");
}

#[test]
fn an_object_ending_at_the_text_end_is_refused() {
    // Helix refuses a node that ends at the text's end.
    let src = "fn a() { x; }";
    let (mut ed, v, mut sx, mut st) = objects_editor(src, "a.rs", src.find('x').unwrap());
    assert_eq!(object_keys(&mut ed, v, &mut sx, &mut st, "m a f"), "x");
}

#[test]
fn toml_has_no_objects() {
    let (mut ed, v, mut sx, mut st) = objects_editor("a = 1\n", "a.toml", 0);
    assert_eq!(object_keys(&mut ed, v, &mut sx, &mut st, "m i f"), "a");
    assert_eq!(ed.message(), "no function object for toml");
}

#[test]
fn merge_keeps_an_object_query() {
    let (mut ed, view, _, _) = objects_editor("fn a() {}\n", "a.rs", 3);
    press(&mut ed, "m i f");
    let first = job_of(&mut ed).unwrap();
    assert!(first.objects.is_some());
    let later = SyntaxJob {
        job: first.job + 1,
        objects: None,
        ..first.clone()
    };
    let merged = merge(first.clone(), later);
    assert_eq!(
        merged.objects, first.objects,
        "a later highlight job keeps it"
    );
    let _ = view;
}

/// Owner audit: an object job (no windows) merged over an unstarted
/// highlight job kept that job's windows only clamped to the new text,
/// not moved through the edits between them, so they could land inside
/// a character; and an object query from an older revision was answered
/// against the newer text (and then dropped by the editor).
#[test]
fn review_merged_windows_follow_the_edits_and_objects_their_revision() {
    use flash_core::Revision;
    use flash_core::syntax::{ObjectKind, ObjectQuery, Point, SyntaxEdit};
    let (mut ed, _, _, _) = objects_editor("fn a() {}\n", "a.rs", 3);
    press(&mut ed, "m i f");
    let base = job_of(&mut ed).unwrap();
    let at = |r: u64, text: &str, windows: Vec<std::ops::Range<usize>>| SyntaxJob {
        revision: Revision::from_raw(r),
        text: Text::from(text),
        windows,
        objects: None,
        edits: Edits::Reset,
        ..base.clone()
    };
    let p = |column| Point { row: 0, column };
    // Two bytes inserted at 0: the window moves with its text.
    let old = at(1, "abcdef", std::iter::once(2..4).collect());
    let new = SyntaxJob {
        edits: Edits::Incremental {
            base: Revision::from_raw(1),
            edits: vec![SyntaxEdit {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 2,
                start: p(0),
                old_end: p(0),
                new_end: p(2),
            }],
        },
        ..at(2, "XXabcdef", Vec::new())
    };
    let moved: Vec<std::ops::Range<usize>> = std::iter::once(4..6).collect();
    assert_eq!(merge(old, new).windows, moved);
    // A reset: clamped, and never inside a character.
    let old = at(1, "aaaaaa", std::iter::once(0..2).collect());
    let new = at(2, "a\u{e9}", Vec::new());
    let whole: Vec<std::ops::Range<usize>> = std::iter::once(0..3).collect();
    assert_eq!(merge(old, new).windows, whole);
    // An older revision's object query is not carried to the newer text.
    let query = Some(Box::new(ObjectQuery {
        id: 9,
        object: "function",
        kind: ObjectKind::Select { around: false },
        ranges: vec![(0, 0)],
        count: 1,
    }));
    let old = SyntaxJob {
        objects: query.clone(),
        ..at(1, "abc", Vec::new())
    };
    assert_eq!(
        merge(old.clone(), at(2, "abcd", std::iter::once(0..4).collect())).objects,
        None
    );
    // At the same revision it is (`merge_keeps_an_object_query`).
    assert_eq!(
        merge(old, at(1, "abc", std::iter::once(0..3).collect())).objects,
        query
    );
}

/// Independent review of `879ec5b` (Medium): an object job merged over an
/// unstarted highlight job took its empty windows, so the edit's
/// highlights never arrived (and were not asked for again). The merge
/// keeps the highlight job's windows when the later job asks for none.
#[test]
fn review_an_object_job_keeps_the_highlight_windows_it_replaces() {
    let (mut ed, view, _, _) = objects_editor("fn a() {}\n", "a.rs", 3);
    press(&mut ed, "m i f");
    let object = job_of(&mut ed).unwrap();
    assert!(object.windows.is_empty() && object.objects.is_some());
    let highlight = SyntaxJob {
        job: object.job - 1,
        objects: None,
        windows: std::iter::once(0..10).collect(),
        ..object.clone()
    };
    let merged = merge(highlight.clone(), object.clone());
    assert_eq!(merged.windows, highlight.windows, "the windows stay");
    assert_eq!(merged.objects, object.objects, "and the query");
    // A later job with windows of its own uses them.
    let later = SyntaxJob {
        windows: std::iter::once(2..4).collect(),
        ..object.clone()
    };
    let expected: Vec<std::ops::Range<usize>> = std::iter::once(2..4).collect();
    assert_eq!(merge(highlight, later).windows, expected);
    let _ = view;
}

/// Independent review of `879ec5b` (Low): object answers scanned every
/// node per range and per count step, quadratic on the shared worker.
/// `resolve` sorts once; it gives what the scans gave.
mod resolve_equivalence {
    use crate::objects::{resolve, resolve_by_scan};
    use flash_core::Text;
    use flash_core::syntax::ObjectKind;
    use proptest::prelude::*;

    fn kind() -> impl Strategy<Value = ObjectKind> {
        prop_oneof![
            any::<bool>().prop_map(|around| ObjectKind::Select { around }),
            any::<bool>().prop_map(|forward| ObjectKind::Goto { forward }),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 4000, ..ProptestConfig::default() })]
        #[test]
        fn resolve_equals_the_scans(
            len in 1usize..40,
            raw_nodes in prop::collection::vec((0usize..45, 0usize..45), 0..30),
            raw_ranges in prop::collection::vec((0usize..45, 0usize..45), 1..8),
            kind in kind(),
            count in 1usize..6,
        ) {
            // ASCII, so every offset is a grapheme boundary.
            let text = Text::from("a".repeat(len).as_str());
            let nodes: Vec<(usize, usize)> = raw_nodes
                .into_iter()
                .map(|(a, b)| (a.min(b).min(len), a.max(b).min(len + 2)))
                .filter(|&(s, e)| s < e)
                .collect();
            let ranges: Vec<(usize, usize)> = raw_ranges
                .into_iter()
                .map(|(a, h)| (a.min(len), h.min(len)))
                .collect();
            prop_assert_eq!(
                resolve(&text, nodes.clone(), &ranges, kind, count),
                resolve_by_scan(&text, nodes, &ranges, kind, count)
            );
        }
    }
}

/// Owner audit: one node captured twice by one pattern (two capture
/// names) kept whichever came first out of an unstable sort. The lower
/// capture index wins, whatever the order the captures arrive in.
#[test]
fn review_a_capture_tie_is_broken_by_its_index() {
    for captures in [
        vec![(0, 5, 0, 3), (0, 5, 0, 1)],
        vec![(0, 5, 0, 1), (0, 5, 0, 3)],
    ] {
        let mut captures = captures;
        let spans = flatten(&mut captures);
        assert_eq!(
            spans,
            [Span {
                start: 0,
                end: 5,
                capture: 1
            }],
            "{captures:?}"
        );
    }
}

// ---- Stage 13c-3 D8: the syntax node at an offset, for plugins ----

#[test]
fn a_plugin_gets_the_named_nodes_around_an_offset() {
    let src = "fn a(x: u8) {\n    x;\n}\n";
    let at = src.find("x;").unwrap();
    let (mut ed, v, mut sx, mut st) = objects_editor(src, "a.rs", 0);
    let p = ed.new_owner("p").unwrap();
    ed.ask_plugin_syntax_node(p, 4, v, at);
    settle(&mut ed, &mut sx, &mut st);
    let answers = ed.take_plugin_answers();
    let [(owner, 4, flash_core::IoAnswer::Node(Some(nodes)))] = answers.as_slice() else {
        panic!("{answers:?}");
    };
    assert_eq!(*owner, p);
    let kinds: Vec<&str> = nodes.iter().map(|n| n.kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "identifier",
            "expression_statement",
            "block",
            "function_item",
            "source_file"
        ]
    );
    assert_eq!((nodes[0].start, nodes[0].end), (at, at + 1));
    // A document without a language: none, at once.
    let plain = ed.open(flash_core::Text::from("x"), None);
    let pv = ed.open_view(plain).unwrap();
    ed.ask_plugin_syntax_node(p, 5, pv, 0);
    assert_eq!(
        ed.take_plugin_answers(),
        [(p, 5, flash_core::IoAnswer::Node(None))]
    );
}
