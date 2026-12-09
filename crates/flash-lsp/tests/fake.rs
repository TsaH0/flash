//! The client against the scripted fake server (Stage 10): sync, restart,
//! hangs, shutdown, floods, stale and unversioned diagnostics, replies.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use flash_core::lsp::{Call, CallKind, ReplyBody};
use flash_core::syntax::LanguageInfo;
use flash_core::{
    ChangeSet, Context, DocumentId, Editor, Owner, Request, Text, Transaction, ViewId,
};
use flash_lsp::{Handled, Lsp, LspEvent, Options};

const WAIT: Duration = Duration::from_secs(10);

fn fake() -> &'static str {
    env!("CARGO_BIN_EXE_flash-fake-lsp")
}

/// A fresh directory for one test's file.
fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("flash-lsp-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Harness {
    ed: Editor,
    lsp: Lsp,
    events: Receiver<LspEvent>,
    doc: DocumentId,
    view: ViewId,
}

fn options() -> Options {
    Options {
        timeout: Duration::from_millis(300),
        kill_after: Duration::from_millis(300),
        backoff_start: Duration::from_millis(50),
        ..Options::default()
    }
}

impl Harness {
    fn new(name: &str, args: &[&str], text: &str) -> Harness {
        Harness::new_with(name, args, text, options())
    }

    fn new_with(name: &str, args: &[&str], text: &str, options: Options) -> Harness {
        let mut ed = Editor::new(80, 24);
        ed.register_language(
            LanguageInfo {
                name: "rust".into(),
                extensions: vec!["rs".into()],
                first_lines: vec![],
            },
            Owner::BUILTIN,
        )
        .unwrap();
        let args: Vec<String> = args.iter().map(|a| format!("{a:?}")).collect();
        let config = format!(
            "[options]\nlsp = true\n[language-server.fake]\ncommand = {:?}\nargs = [{}]\n[languages.rust]\nlanguage-servers = [\"fake\"]\n",
            fake(),
            args.join(", ")
        );
        ed.load_config("test", Some(&config));
        assert_eq!(ed.config_errors(), []);
        let path = dir(name).join("a.rs");
        let doc = ed.open(Text::from(text), Some(path));
        let view = ed.open_view(doc).unwrap();
        let (tx, events) = mpsc::channel();
        let lsp = Lsp::spawn(move |e| tx.send(e).is_ok(), options).unwrap();
        let mut h = Harness {
            ed,
            lsp,
            events,
            doc,
            view,
        };
        h.route();
        h
    }

    /// Hands the editor's requests over; they are never refused (syncs
    /// merge, attach and detach queue), so no resync is ever asked for.
    fn route(&mut self) {
        for r in self.ed.take_requests() {
            let handled = self.lsp.handle(r);
            assert!(!matches!(handled, Handled::Busy { .. }), "{handled:?}");
        }
    }

    /// Waits for an event `want` accepts; returns it.
    fn wait_for(&mut self, what: &str, mut want: impl FnMut(&LspEvent) -> bool) -> LspEvent {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(e) if want(&e) => return e,
                Ok(_) => {}
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    }

    fn attached(&mut self) -> u64 {
        match self.wait_for("attached", |e| matches!(e, LspEvent::Attached { .. })) {
            LspEvent::Attached { session, .. } => session,
            _ => unreachable!(),
        }
    }

    fn text(&self) -> String {
        self.ed.document(self.doc).unwrap().text().to_string()
    }

    /// A round trip through the manager alone (no message to the
    /// server): everything routed before it has been handled, so a sync
    /// already went out on its own and is not caught up with a later one.
    fn settle(&self) {
        self.lsp.debug_lone_cr(self.doc, WAIT);
    }

    fn server_text(&self) -> Option<String> {
        self.lsp.debug_text(self.doc, WAIT)
    }

    fn commit(&mut self, edits: &[(std::ops::Range<usize>, &str)]) {
        let len = self.ed.document(self.doc).unwrap().text().byte_len();
        let c = ChangeSet::from_edits(len, edits.iter().cloned()).unwrap();
        self.ed
            .commit(self.view, Transaction::new(c, None))
            .unwrap();
        self.route();
    }

    fn call(&mut self, id: u64, offset: usize, kind: CallKind) {
        let revision = self.ed.document(self.doc).unwrap().revision();
        let call = Call {
            id,
            doc: self.doc,
            revision,
            offset,
            kind,
        };
        assert!(matches!(
            self.lsp.handle(Request::LspCall(call)),
            Handled::Queued
        ));
    }

    fn reply(&mut self, id: u64) -> ReplyBody {
        match self.wait_for("a reply", |e| matches!(e, LspEvent::Reply(r) if r.id == id)) {
            LspEvent::Reply(r) => r.body,
            _ => unreachable!(),
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.lsp.shutdown(Duration::from_secs(2));
    }
}

/// A small deterministic generator.
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

const PIECES: &[&str] = &["a", "é", "😀", "\n", "\r\n", "\r", "老", "fn ", ""];

/// Random multi-cursor edits, undo and redo: the server's text stays the
/// editor's, in each encoding and with whole-text sync.
fn sync_matches(name: &str, args: &[&str]) {
    let mut h = Harness::new(name, args, "fn main() {\n    let x = 1;\n}\n");
    h.attached();
    let mut rng = Rng(7);
    for step in 0..60 {
        match rng.below(6) {
            0 => {
                h.ed.run_named(
                    "undo",
                    &Context {
                        view: None,
                        count: None,
                        arg: None,
                    },
                );
                h.route();
            }
            _ => {
                let text = h.text();
                let bounds: Vec<usize> = (0..=text.len())
                    .filter(|&i| text.is_char_boundary(i))
                    .collect();
                let mut points: Vec<usize> = (0..1 + rng.below(5))
                    .map(|_| bounds[rng.below(bounds.len())])
                    .collect();
                points.sort_unstable();
                points.dedup();
                let mut edits: Vec<(std::ops::Range<usize>, &str)> = Vec::new();
                let mut end = 0;
                for p in points {
                    if p < end || (!edits.is_empty() && p == end) {
                        continue;
                    }
                    let del_to = bounds
                        .iter()
                        .copied()
                        .filter(|&b| b >= p)
                        .nth(rng.below(3))
                        .unwrap_or(p);
                    edits.push((p..del_to, PIECES[rng.below(PIECES.len())]));
                    end = del_to;
                }
                h.commit(&edits);
            }
        }
        if step % 10 == 9 {
            assert_eq!(
                h.server_text().as_deref(),
                Some(h.text().as_str()),
                "step {step}"
            );
        }
    }
    assert_eq!(h.server_text().as_deref(), Some(h.text().as_str()));
}

/// The owner's audit: the lone-CR flag was a one-way latch, set by any
/// inserted CR, so pressing Enter once in a CRLF file sent every later
/// position of that document through a scan from its start. It now
/// follows the text, and the server still gets the right text.
#[test]
fn typing_crlf_newlines_does_not_latch_the_lone_cr_scan() {
    let mut h = Harness::new("crlf", &[], "fn a() {}\r\nfn b() {}\r\n");
    h.attached();
    let lone = |h: &Harness| h.lsp.debug_lone_cr(h.doc, WAIT);
    assert_eq!(lone(&h), Some(false));
    h.commit(&[(9..9, "\r\n")]);
    assert_eq!(lone(&h), Some(false));
    // Parted from its LF: "fn a() {}\r" then "x\n".
    h.commit(&[(10..10, "x")]);
    assert_eq!(lone(&h), Some(true));
    h.commit(&[(10..11, "")]);
    assert_eq!(lone(&h), Some(false));
    assert_eq!(h.server_text().as_deref(), Some(h.text().as_str()));
}

/// The owner's audit: commits caught up together went as one didChange
/// each, so a burst took as many writer slots (a full writer resends the
/// whole text). They now go as one, its changes in commit order.
#[test]
fn commits_caught_up_together_go_in_one_did_change() {
    let mut h = Harness::new("batch", &[], "fn a() {}\n");
    h.attached();
    let changes = |h: &Harness| {
        h.lsp
            .debug_log(h.doc, WAIT)
            .unwrap()
            .iter()
            .filter(|m| m.starts_with("textDocument/didChange"))
            .count()
    };
    let before = changes(&h);
    for (at, text) in [(0, "x"), (1, "\r\ny"), (0, "")] {
        let len = h.ed.document(h.doc).unwrap().text().byte_len();
        let edit = if text.is_empty() {
            (0..1, "")
        } else {
            (at..at, text)
        };
        let c = ChangeSet::from_edits(len, [edit]).unwrap();
        h.ed.commit(h.view, Transaction::new(c, None)).unwrap();
    }
    h.route();
    assert_eq!(h.server_text().as_deref(), Some(h.text().as_str()));
    assert_eq!(h.text(), "\r\nyfn a() {}\n");
    assert_eq!(changes(&h) - before, 1);
}

/// Review of `2b8eb7a`: commits caught up together went in one didChange
/// however large (three 4 MiB replacements of control characters, six
/// bytes each escaped, made a 72 MiB frame past the server's 64 MiB
/// limit, and it disconnected). Frames now stop at a 1 MiB budget, split
/// between commits: two replacements of about 1.2 MiB encoded go alone,
/// and the two small edits after them together.
#[test]
fn a_large_catch_up_is_split_into_frames_at_commits() {
    let mut h = Harness::new("frames", &[], "x");
    h.attached();
    let frames = |h: &Harness| {
        h.lsp
            .debug_log(h.doc, WAIT)
            .unwrap()
            .iter()
            .filter(|m| m.starts_with("textDocument/didChange"))
            .count()
    };
    let before = frames(&h);
    let big = |c: char| c.to_string().repeat(200 << 10);
    let edits: [(bool, String); 4] = [
        (true, big('\u{1}')),
        (true, big('\u{2}')),
        (false, "a".into()),
        (false, "b".into()),
    ];
    for (whole, text) in &edits {
        let len = h.ed.document(h.doc).unwrap().text().byte_len();
        let range = if *whole { 0..len } else { 0..0 };
        let set = ChangeSet::from_edits(len, [(range, text.as_str())]).unwrap();
        h.ed.commit(h.view, Transaction::new(set, None)).unwrap();
    }
    h.route();
    // Not assert_eq: a mismatch would print the whole text.
    let same = h.server_text().as_deref() == Some(h.text().as_str());
    assert!(same, "the server's text is not the editor's");
    assert_eq!(frames(&h) - before, 3);
}

/// Review: a reply is converted against the text of its call's revision
/// with that snapshot's lone-CR count, not the newest text's. Here the
/// call's text has one ("a", "b", "wor" for the protocol) and an LF added
/// before the answer leaves the newest text with none.
#[test]
fn a_late_reply_uses_the_lone_cr_count_of_its_snapshot() {
    // The answer waits 200 ms, well inside this test's call timeout.
    let options = Options {
        timeout: Duration::from_secs(5),
        ..options()
    };
    let mut h = Harness::new_with("late", &["--delay-ms", "200"], "a\rb\nwor", options);
    h.attached();
    h.call(1, 7, CallKind::Completion);
    // Sent before the edit is synced (a sync queued with it goes first).
    h.settle();
    h.commit(&[(2..2, "\n")]);
    assert_eq!(h.lsp.debug_lone_cr(h.doc, WAIT), Some(false));
    let body = h.reply(1);
    let ReplyBody::Completion(items) = body else {
        panic!("not a completion: {body:?}");
    };
    let item = items.iter().find(|i| i.insert == "beta_value").unwrap();
    assert_eq!(item.replace, Some((4, 7)));
}

#[test]
fn sync_matches_in_utf8() {
    sync_matches("utf8", &["--encoding", "utf-8"]);
}

#[test]
fn sync_matches_in_utf16() {
    sync_matches("utf16", &["--encoding", "utf-16"]);
}

#[test]
fn sync_matches_without_an_encoding() {
    sync_matches("none", &["--encoding", "none"]);
}

#[test]
fn sync_matches_with_whole_text_sync() {
    sync_matches("full", &["--full-sync"]);
}

#[test]
fn a_crash_restarts_with_a_new_session_and_the_current_text() {
    // initialize, initialized, didOpen, didChange; the 5th message (the
    // second edit, sent on its own) crashes it.
    let mut h = Harness::new("crash", &["--crash-after", "4"], "one\n");
    let first = h.attached();
    h.commit(&[(0..0, "x")]);
    h.settle();
    h.commit(&[(0..0, "y")]);
    h.wait_for(
        "the restart status",
        |e| matches!(e, LspEvent::Status(s) if s.contains("restarting")),
    );
    let second = h.attached();
    assert!(second > first, "a new session");
    // Reopened with the current text (flash/text is its 4th message).
    assert_eq!(h.server_text().as_deref(), Some("yxone\n"));
}

#[test]
fn a_hung_server_times_requests_out() {
    let mut h = Harness::new("hang", &["--hang"], "fn a() {}\n");
    h.attached();
    let started = Instant::now();
    h.call(1, 0, CallKind::Hover);
    let body = h.reply(1);
    assert_eq!(body, ReplyBody::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_server_ignoring_shutdown_is_killed() {
    let mut h = Harness::new("ignore", &["--ignore-shutdown"], "x\n");
    h.attached();
    let started = Instant::now();
    h.lsp.shutdown(Duration::from_secs(5));
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(250), "{took:?}");
    assert!(took < Duration::from_secs(3), "{took:?}");
}

#[test]
fn review_exit_waits_for_the_shutdown_reply() {
    // Owner review 5: the server got `exit` before it had answered
    // `shutdown`; the protocol sends `exit` after the answer.
    let log = std::env::temp_dir().join(format!(
        "flash-fake-shutdown-{}-{:?}.log",
        std::process::id(),
        Instant::now()
    ));
    let log_arg = log.to_str().unwrap();
    let mut h = Harness::new(
        "order",
        &["--shutdown-log", log_arg, "--shutdown-reply-ms", "100"],
        "x\n",
    );
    h.attached();
    h.lsp.shutdown(Duration::from_secs(5));
    let order = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    assert_eq!(order, "shutdown\nreplied\nexit\n");
}

#[test]
fn a_flood_of_diagnostics_wakes_the_loop_a_few_times_and_keeps_the_newest() {
    let mut h = Harness::new("flood", &["--flood", "3000"], "x\n");
    h.attached();
    h.wait_for("diagnostics", |e| matches!(e, LspEvent::DiagnosticsReady));
    // Let the flood finish, counting wake-ups.
    let mut wakes = 1;
    let quiet = Instant::now() + Duration::from_millis(1500);
    while let Ok(e) = h
        .events
        .recv_timeout(quiet.saturating_duration_since(Instant::now()))
    {
        if e == LspEvent::DiagnosticsReady {
            wakes += 1;
        }
    }
    let batches = h.lsp.take_diagnostics();
    assert_eq!(batches.len(), 1, "one batch per document");
    assert_eq!(batches[0].items[0].message, "flood 2999", "the newest");
    assert!(wakes < 3000 / 10, "{wakes} wake-ups for 3000 batches");
}

#[test]
fn diagnostics_are_converted_and_unversioned_ones_dropped() {
    let mut h = Harness::new("diag", &["--diagnose", "--encoding", "utf-16"], "😀BAD\n");
    let session = h.attached();
    h.wait_for("diagnostics", |e| matches!(e, LspEvent::DiagnosticsReady));
    let batches = h.lsp.take_diagnostics();
    assert_eq!(batches.len(), 1);
    let b = &batches[0];
    assert_eq!(
        (b.session, b.revision),
        (session, h.ed.document(h.doc).unwrap().revision())
    );
    assert_eq!(
        (b.items[0].start, b.items[0].end),
        (4, 7),
        "UTF-16 positions as bytes"
    );
    assert_eq!(b.items[0].message, "found BAD");
    drop(h);

    let mut h = Harness::new("unversioned", &["--diagnose", "--no-version"], "BAD\n");
    h.attached();
    std::thread::sleep(Duration::from_millis(300));
    assert!(h.lsp.take_diagnostics().is_empty(), "unversioned: dropped");
}

#[test]
fn replies_convert_positions() {
    let mut h = Harness::new("reply", &["--encoding", "utf-16"], "😀 ab.cd\n");
    h.attached();
    // Hover at byte 5 (after the emoji and a space): UTF-16 column 3.
    h.call(1, 5, CallKind::Hover);
    assert_eq!(
        h.reply(1),
        ReplyBody::Hover(Some("hover 0:3 cancelled 0".into()))
    );
    h.call(2, 0, CallKind::Definition);
    match h.reply(2) {
        ReplyBody::Definition(Some(l)) => {
            assert_eq!(l.open.map(|(d, _, at)| (d, at)), Some((h.doc, 0)));
        }
        other => panic!("{other:?}"),
    }
    // Completion after "cd": the edit replaces the word "cd" (bytes 8..10).
    h.call(3, 10, CallKind::Completion);
    match h.reply(3) {
        ReplyBody::Completion(items) => {
            // Sorted by `sortText`; "unrelated" does not match "cd".
            let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
            assert_eq!(labels, ["cdalpha", "cdbeta"]);
            assert_eq!(items[0].insert, "cdalpha");
            assert_eq!(items[1].insert, "beta_value");
            assert_eq!(items[1].replace, Some((8, 10)));
        }
        other => panic!("{other:?}"),
    }
    // A call for an older revision is refused at once.
    h.commit(&[(0..0, "z")]);
    let call = Call {
        id: 4,
        doc: h.doc,
        revision: flash_core::Revision::ZERO,
        offset: 0,
        kind: CallKind::Hover,
    };
    h.lsp.handle(Request::LspCall(call));
    assert!(matches!(h.reply(4), ReplyBody::Failed(m) if m.contains("stale")));
}

// ---- Stage 11c-2: the pickers' calls ----

/// `(start, end)` offsets of `l` in the harness's document.
fn offsets(h: &Harness, l: &flash_core::lsp::Location) -> (usize, usize) {
    let (doc, _, start) = l.open.expect("open");
    assert_eq!(doc, h.doc);
    (start, l.end.and_then(|e| e.offset).expect("an end"))
}

#[test]
fn references_include_the_declaration() {
    let mut h = Harness::new(
        "refs",
        &["--encoding", "utf-16"],
        "let 😀x = 1;\n😀x + 😀x\n",
    );
    h.attached();
    // On `x` after the emoji: UTF-16 positions converted to bytes.
    h.call(1, 8, CallKind::References);
    let body = h.reply(1);
    let ReplyBody::Locations(found) = body else {
        panic!("not locations: {body:?}");
    };
    let got: Vec<(usize, usize)> = found.iter().map(|l| offsets(&h, l)).collect();
    assert_eq!(got, [(8, 9), (19, 20), (27, 28)], "the declaration first");
    let path = h.ed.document(h.doc).unwrap().path().unwrap().to_owned();
    assert!(found.iter().all(|l| l.path == path));
}

#[test]
fn document_and_workspace_symbols_are_converted() {
    let text = "fn alpha() { let one = 1; }\nfn beta() {}\n";
    let mut h = Harness::new("symbols", &[], text);
    h.attached();
    h.call(1, 0, CallKind::DocumentSymbols);
    let ReplyBody::Symbols(symbols) = h.reply(1) else {
        panic!("not symbols");
    };
    let got: Vec<(&str, Option<&str>, (usize, usize))> = symbols
        .iter()
        .map(|s| {
            (
                s.name.as_str(),
                s.container.as_deref(),
                offsets(&h, &s.location),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("alpha", None, (3, 8)),
            ("one", Some("alpha"), (17, 20)),
            ("beta", None, (31, 35)),
        ]
    );
    h.call(2, 0, CallKind::WorkspaceSymbols { query: "et".into() });
    let ReplyBody::Symbols(symbols) = h.reply(2) else {
        panic!("not symbols");
    };
    assert_eq!(symbols.len(), 1);
    assert_eq!(
        (symbols[0].name.as_str(), symbols[0].container.as_deref()),
        ("beta", Some("fake"))
    );
    assert_eq!(offsets(&h, &symbols[0].location), (31, 35));
}

#[test]
fn a_symbol_in_an_edited_document_is_converted_from_its_snapshot() {
    // The answer waits 200 ms; an edit lands meanwhile and changes the
    // lone-CR count. The symbol is where it was in the call's text, at
    // the call's revision, for the editor to map forward.
    let options = Options {
        timeout: Duration::from_secs(5),
        ..options()
    };
    let mut h = Harness::new_with(
        "snap",
        &["--delay-ms", "200"],
        "a\rb\nfn foo() {}\n",
        options,
    );
    h.attached();
    let asked = h.ed.document(h.doc).unwrap().revision();
    h.call(1, 0, CallKind::DocumentSymbols);
    h.settle();
    h.commit(&[(2..2, "\n")]);
    assert_eq!(h.lsp.debug_lone_cr(h.doc, WAIT), Some(false));
    let ReplyBody::Symbols(symbols) = h.reply(1) else {
        panic!("not symbols");
    };
    let l = &symbols[0].location;
    assert_eq!(l.open.map(|(_, r, at)| (r, at)), Some((asked, 7)));
    assert_eq!(l.end.and_then(|e| e.offset), Some(10));
}

// ---- Review (2026-11-19): backpressure, initialization, sync kinds ----

fn harness_with(name: &str, args: &[&str], text: &str, options: Options) -> Harness {
    Harness::new_with(name, args, text, options)
}

/// Polls `server_text` until it equals the editor's text, or fails after
/// `WAIT` with both.
fn converges(h: &mut Harness, what: &str) {
    let deadline = Instant::now() + WAIT;
    loop {
        let server = h.server_text();
        if server.as_deref() == Some(h.text().as_str()) {
            return;
        }
        if Instant::now() > deadline {
            panic!(
                "{what}: the server's text never caught up\n server: {server:?}\n editor: {:?}",
                h.text()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Review blocker: a `didChange` that did not fit the writer's queue left
/// the document out of sync for good. The client now resends the newest
/// text by itself once the writer has room, with no further edit.
#[test]
fn a_full_writer_queue_recovers_without_another_edit() {
    let options = Options {
        outbound: 2,
        ..options()
    };
    let mut h = harness_with("overflow", &["--stall-ms", "3000"], "start\n", options);
    h.attached();
    // The first change stalls the server; the rest back up the pipe and
    // the two-message writer queue (1 KiB lines: the pipe fills too). All
    // of them while it is stalled, so only the client's own retry can
    // bring it up to date.
    let chunk = format!("{}\n", "x".repeat(1023));
    let start = Instant::now();
    for _ in 0..200 {
        h.commit(&[(0..0, chunk.as_str())]);
    }
    assert!(
        start.elapsed() < Duration::from_millis(2000),
        "the edits must end during the stall: {:?}",
        start.elapsed()
    );
    // No more edits: the server must still end with the editor's text.
    converges(&mut h, "after the stall");
    // And calls at the current revision work again.
    let at = h.text().len();
    h.call(1, at, CallKind::Hover);
    assert!(
        matches!(h.reply(1), ReplyBody::Hover(_)),
        "a call after catching up is answered"
    );
}

/// Owner audit: an answer to the server's own request (here
/// `workspace/configuration`) that did not fit the full writer was
/// dropped, and a server waiting on it could wait forever. It is kept and
/// sent once the writer has room.
#[test]
fn review_an_answer_to_the_server_survives_a_full_writer() {
    let options = Options {
        outbound: 2,
        ..options()
    };
    let mut h = harness_with(
        "answers",
        &["--stall-ms", "3000", "--ask-config"],
        "start\n",
        options,
    );
    h.attached();
    let chunk = format!("{}\n", "x".repeat(1023));
    for _ in 0..200 {
        h.commit(&[(0..0, chunk.as_str())]);
    }
    converges(&mut h, "after the stall");
    assert_eq!(h.lsp.debug_answers(h.doc, WAIT).as_deref(), Some("cfg"));
}

/// Review: a server that refuses `initialize` is not reported as started
/// and gets no documents; it is not restarted.
#[test]
fn a_refused_initialize_is_a_failure_not_a_start() {
    let mut h = Harness::new("reject", &["--reject-init"], "x\n");
    let status = h.wait_for("a status", |e| matches!(e, LspEvent::Status(_)));
    let LspEvent::Status(status) = status else {
        unreachable!()
    };
    assert!(
        status.contains("initialization failed") && status.contains("no workspace for you"),
        "{status}"
    );
    let later: Vec<LspEvent> = h.events.try_iter().collect();
    std::thread::sleep(Duration::from_millis(300));
    let later: Vec<LspEvent> = later.into_iter().chain(h.events.try_iter()).collect();
    assert!(
        !later
            .iter()
            .any(|e| matches!(e, LspEvent::Attached { .. } | LspEvent::Status(_))),
        "no attach, no restart: {later:?}"
    );
    h.call(1, 0, CallKind::Hover);
    assert!(matches!(h.reply(1), ReplyBody::Failed(m) if m.contains("not running")));
}

/// Review: a server that never answers `initialize` is stopped after the
/// start timeout and restarted (as a crash), not left "starting".
#[test]
fn a_start_that_never_answers_times_out_and_restarts() {
    let options = Options {
        start_timeout: Duration::from_millis(300),
        ..options()
    };
    let mut h = harness_with("noinit", &["--no-init"], "x\n", options);
    let started = Instant::now();
    h.wait_for(
        "the start timeout",
        |e| matches!(e, LspEvent::Status(s) if s.contains("did not start in time; restarting")),
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    // The next attempt times out too (a new process each time).
    h.wait_for(
        "the second timeout",
        |e| matches!(e, LspEvent::Status(s) if s.contains("did not start in time")),
    );
}

/// Review: `change: 0` (None) means no `didChange` at all; the server
/// keeps what it was opened with.
#[test]
fn sync_none_sends_no_changes() {
    let mut h = Harness::new("syncnone", &["--sync-none"], "one\n");
    h.attached();
    h.commit(&[(0..0, "x")]);
    h.commit(&[(0..0, "y")]);
    assert_eq!(h.server_text().as_deref(), Some("one\n"));
    // Calls are not held back waiting for a sync that never comes.
    let at = h.text().len();
    h.call(1, at, CallKind::Hover);
    assert!(matches!(h.reply(1), ReplyBody::Hover(_)));
}

/// Review: a call replaced by a newer one is cancelled on the server
/// (`$/cancelRequest`) and never answered.
#[test]
fn a_replaced_call_is_cancelled_and_not_answered() {
    let options = Options {
        timeout: Duration::from_secs(2),
        ..options()
    };
    let mut h = harness_with("cancel", &["--delay-ms", "200"], "abc\n", options);
    h.attached();
    h.call(1, 0, CallKind::Hover);
    h.call(2, 1, CallKind::Hover);
    let body = h.reply(2);
    assert_eq!(body, ReplyBody::Hover(Some("hover 0:1 cancelled 1".into())));
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !h.events
            .try_iter()
            .any(|e| matches!(e, LspEvent::Reply(r) if r.id == 1)),
        "the replaced call got no reply"
    );
}

/// Review of the completion upgrade: a completion item's resolve is
/// neither replaced by a later call nor by another resolve (an accepted
/// item's auto-import waits on its answer).
#[test]
fn a_resolve_is_not_replaced() {
    let options = Options {
        timeout: Duration::from_secs(2),
        ..options()
    };
    let mut h = harness_with("resolve", &["--delay-ms", "100"], "abc\n", options);
    h.attached();
    let resolve = |label: &str| CallKind::CompletionResolve {
        item: Box::new(serde_json::json!({ "label": label })),
    };
    h.call(1, 0, resolve("a"));
    h.call(2, 1, CallKind::Hover);
    h.call(3, 0, resolve("b"));
    // The fake server knows no resolve: its `null` is a failed answer.
    assert!(matches!(h.reply(1), ReplyBody::Failed(_)));
    assert!(matches!(h.reply(2), ReplyBody::Hover(_)));
    assert!(matches!(h.reply(3), ReplyBody::Failed(_)));
}

/// Review: a crash ends the session in the editor at once (`Stopped`),
/// before the restart attaches a new one.
#[test]
fn a_crash_ends_the_session_before_the_restart() {
    let mut h = Harness::new("stopped", &["--crash-after", "4"], "one\n");
    let first = h.attached();
    // Two didChanges (the second is the 5th message): see above.
    h.commit(&[(0..0, "x")]);
    h.settle();
    h.commit(&[(0..0, "y")]);
    let stopped = h.wait_for("stopped", |e| matches!(e, LspEvent::Stopped { .. }));
    assert_eq!(
        stopped,
        LspEvent::Stopped {
            doc: h.doc,
            session: first
        }
    );
    let second = h.attached();
    assert!(second > first);
}

/// Review: closing the last document of a server that will not stop does
/// not hold up another server (the stop runs off the manager thread), and
/// `handle` returns at once throughout.
#[test]
fn stopping_a_slow_server_does_not_hold_up_another() {
    let options = Options {
        kill_after: Duration::from_secs(2),
        ..options()
    };
    let mut h = harness_with("slow-a", &["--ignore-shutdown"], "a\n", options);
    h.attached();
    // A second document in another directory: another server.
    let other =
        h.ed.open(Text::from("bcd\n"), Some(dir("slow-b").join("b.rs")));
    let other_view = h.ed.open_view(other).unwrap();
    h.route();
    h.wait_for(
        "the second attach",
        |e| matches!(e, LspEvent::Attached { doc, .. } if *doc == other),
    );
    // Close the first: its server is told to stop and ignores it.
    h.ed.set_focus(h.view).unwrap();
    let start = Instant::now();
    h.ed.close_document(h.doc).unwrap();
    h.route();
    assert!(
        start.elapsed() < Duration::from_millis(50),
        "handle blocked"
    );
    let revision = h.ed.document(other).unwrap().revision();
    let call = Call {
        id: 9,
        doc: other,
        revision,
        offset: 1,
        kind: CallKind::Hover,
    };
    assert!(matches!(
        h.lsp.handle(Request::LspCall(call)),
        Handled::Queued
    ));
    let body = h.reply(9);
    assert!(matches!(body, ReplyBody::Hover(_)), "{body:?}");
    assert!(
        start.elapsed() < Duration::from_millis(1000),
        "the other server waited for the stop: {:?}",
        start.elapsed()
    );
    let _ = other_view;
}

/// Stage 10b (Stage 10 review): a server that spells the document's URI
/// differently (`c++` where the client sent `c%2B%2B`) still has its
/// diagnostics matched to the document: URIs are compared as paths.
#[test]
fn diagnostics_under_a_differently_encoded_uri_reach_the_document() {
    let mut h = Harness::new("c++ (copy)", &["--diagnose", "--decode-uris"], "BAD\n");
    h.attached();
    h.wait_for("diagnostics", |e| matches!(e, LspEvent::DiagnosticsReady));
    let batches = h.lsp.take_diagnostics();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].doc, h.doc);
    assert_eq!(batches[0].items.len(), 1);
}

/// Owner audit: a document opened through a symlinked directory, and a
/// server that publishes under the file's canonical path (as servers
/// that resolve links do): the paths differed as text and the
/// diagnostics were dropped.
#[test]
fn review_diagnostics_under_the_canonical_path_reach_the_document() {
    let real = dir("canonical-real");
    let link = std::env::temp_dir().join(format!("flash-lsp-{}-canonical", std::process::id()));
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&real, &link).unwrap();
    // On disk, so the server can resolve it.
    std::fs::write(real.join("a.rs"), "BAD\n").unwrap();
    let mut h = Harness::new("canonical", &["--diagnose", "--canonical-uris"], "BAD\n");
    h.attached();
    h.wait_for("diagnostics", |e| matches!(e, LspEvent::DiagnosticsReady));
    let batches = h.lsp.take_diagnostics();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].doc, h.doc);
    assert_eq!(batches[0].items.len(), 1);
}

/// Stage 10b (Stage 10 review): reloading the config with a changed
/// server command line starts that server anew, even while another
/// document keeps the old one running: here the new arguments turn
/// diagnostics on, and they arrive for both documents.
#[test]
fn a_reload_with_new_server_args_runs_the_new_command() {
    let mut h = Harness::new("reconfig", &[], "BAD\n");
    h.attached();
    let other =
        h.ed.open(Text::from("BAD BAD\n"), Some(dir("reconfig").join("b.rs")));
    h.ed.open_view(other).unwrap();
    h.route();
    h.attached();
    let config = format!(
        "[options]\nlsp = true\n[language-server.fake]\ncommand = {:?}\nargs = [\"--diagnose\"]\n[languages.rust]\nlanguage-servers = [\"fake\"]\n",
        fake()
    );
    h.ed.load_config("test", Some(&config));
    h.route();
    let mut docs = std::collections::HashSet::new();
    let deadline = Instant::now() + WAIT;
    while docs.len() < 2 && Instant::now() < deadline {
        if let Ok(LspEvent::DiagnosticsReady) = h.events.recv_timeout(Duration::from_millis(100)) {
            for b in h.lsp.take_diagnostics() {
                docs.insert(b.doc);
            }
        }
    }
    assert_eq!(docs.len(), 2, "both documents on the new server");
}

/// Stage 10b (Stage 10 review): a save-as of the only document open on a
/// server moves it on the running server (didClose, didOpen) instead of
/// stopping the server and starting another (which re-indexes the whole
/// project): the session stays the same.
#[test]
fn a_save_as_keeps_the_running_server() {
    let mut h = Harness::new("saveas", &[], "fn main() {}\n");
    let first = h.attached();
    let path = dir("saveas").join("renamed.rs");
    let saved = flash_core::file::Saved {
        target: path.clone(),
        method: flash_core::file::SaveMethod::Atomic,
        disk: flash_core::file::DiskState {
            size: 13,
            modified: None,
            hash: 0,
        },
        dir_synced: true,
    };
    h.ed.saved(h.doc, path, Ok(saved));
    h.route();
    let again = h.attached();
    assert_eq!(again, first, "the same server session");
    // And it still answers for the document.
    assert_eq!(h.server_text().as_deref(), Some("fn main() {}\n"));
}

/// Stage 10b (Stage 10 review): dropping `Lsp` without `shutdown` stops
/// the manager (and its servers), as its docs say; so does `deliver`
/// returning false. The manager owns the `deliver` closure, so its end is
/// seen when the closure's sender disconnects.
#[test]
fn dropping_lsp_or_refusing_events_stops_the_manager() {
    /// An editor with the fake server configured and `name`'s document.
    fn editor(name: &str) -> Editor {
        let mut ed = Editor::new(80, 24);
        ed.register_language(
            LanguageInfo {
                name: "rust".into(),
                extensions: vec!["rs".into()],
                first_lines: vec![],
            },
            Owner::BUILTIN,
        )
        .unwrap();
        let config = format!(
            "[options]\nlsp = true\n[language-server.fake]\ncommand = {:?}\n[languages.rust]\nlanguage-servers = [\"fake\"]\n",
            fake()
        );
        ed.load_config("test", Some(&config));
        let doc = ed.open(Text::from("x\n"), Some(dir(name).join("a.rs")));
        ed.open_view(doc).unwrap();
        ed
    }
    fn gone(rx: &Receiver<()>, what: &str) {
        let deadline = Instant::now() + WAIT;
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                _ if Instant::now() > deadline => panic!("{what}: the manager is still running"),
                _ => {}
            }
        }
    }
    // Dropped after the document is attached.
    let mut ed = editor("dropped");
    let (tx, events) = mpsc::channel::<()>();
    let lsp = Lsp::spawn(
        move |_| {
            let _ = tx.send(());
            true
        },
        options(),
    )
    .unwrap();
    for r in ed.take_requests() {
        lsp.handle(r);
    }
    events.recv_timeout(WAIT).expect("attached");
    drop(lsp);
    gone(&events, "dropped");
    // `deliver` refusing: the manager stops after the event it refused.
    let mut ed = editor("refused");
    let (tx, refused) = mpsc::channel::<()>();
    let lsp = Lsp::spawn(
        move |_| {
            let _ = tx.send(());
            false
        },
        options(),
    )
    .unwrap();
    for r in ed.take_requests() {
        lsp.handle(r);
    }
    gone(&refused, "refused");
    drop(lsp);
}

/// Stage 10b (Stage 10 review): while a server's writer queue is full, the
/// client's retries (every 20 ms) do not build and serialize the whole
/// text each time, only to fail to queue it: it is built when it can be
/// sent. (It first counted every whole text and allowed 5; how many are
/// legitimately built depends on timing, so it was flaky in release.
/// What it checks is the defect itself: a whole text built and not
/// queued.)
#[test]
fn a_full_writer_queue_does_not_rebuild_the_text_on_every_retry() {
    let options = Options {
        outbound: 2,
        ..options()
    };
    let mut h = harness_with("rebuild", &["--stall-ms", "1500"], "start\n", options);
    h.attached();
    let chunk = format!("{}\n", "x".repeat(1023));
    for _ in 0..200 {
        h.commit(&[(0..0, chunk.as_str())]);
    }
    converges(&mut h, "after the stall");
    let wasted = h.lsp.debug_wasted_texts();
    assert_eq!(wasted, 0, "whole texts built and then not queued");
}

/// Stage 10b (Stage 10 review): a server that gives up for good tells the
/// editor so for each of its documents, a document opened on it later
/// included, so requests do not report "starting" forever.
#[test]
fn a_server_that_gives_up_says_so_for_each_document() {
    // initialize refused.
    let mut h = Harness::new("gaveup-init", &["--reject-init"], "x\n");
    let doc = h.doc;
    let failed = h.wait_for("failed", |e| matches!(e, LspEvent::Failed { .. }));
    assert!(
        matches!(&failed, LspEvent::Failed { doc: d, why } if *d == doc && why.contains("initialization failed")),
        "{failed:?}"
    );
    // Another document joining that server hears it too.
    let other =
        h.ed.open(Text::from("y\n"), Some(dir("gaveup-init").join("b.rs")));
    h.route();
    let failed = h.wait_for("failed", |e| matches!(e, LspEvent::Failed { .. }));
    assert!(
        matches!(&failed, LspEvent::Failed { doc: d, .. } if *d == other),
        "{failed:?}"
    );

    // Too many crashes.
    let options = Options {
        crash_limit: 0,
        ..options()
    };
    let mut h = Harness::new_with("gaveup-crash", &["--crash-after", "2"], "x\n", options);
    let doc = h.doc;
    h.attached();
    h.commit(&[(0..0, "a")]);
    let failed = h.wait_for("failed", |e| matches!(e, LspEvent::Failed { .. }));
    assert!(
        matches!(&failed, LspEvent::Failed { doc: d, why } if *d == doc && why.contains("not restarting")),
        "{failed:?}"
    );
}

/// Stage 10b owner review (P2): a save-as while the server's writer is
/// full still closes the old URI. The didClose that did not fit is sent
/// once there is room, before the new URI is opened, so the server does
/// not keep a stale document.
#[test]
fn a_close_that_does_not_fit_the_writer_is_sent_later() {
    let options = Options {
        outbound: 2,
        ..options()
    };
    let mut h = harness_with("closefull", &["--stall-ms", "1500"], "start\n", options);
    h.attached();
    let chunk = format!("{}\n", "x".repeat(1023));
    for _ in 0..200 {
        h.commit(&[(0..0, chunk.as_str())]);
    }
    let path = dir("closefull").join("renamed.rs");
    let saved = flash_core::file::Saved {
        target: path.clone(),
        method: flash_core::file::SaveMethod::Atomic,
        disk: flash_core::file::DiskState {
            size: 0,
            modified: None,
            hash: 0,
        },
        dir_synced: true,
    };
    h.ed.saved(h.doc, path, Ok(saved));
    h.route();
    converges(&mut h, "after the stall");
    let open = h.lsp.debug_open(h.doc, WAIT).expect("the server answers");
    assert_eq!(open.len(), 1, "only the new URI is open: {open:?}");
    assert!(open[0].contains("renamed.rs"), "{open:?}");
}

/// Owner's review of 10b (second round, P3): while a server owes a
/// didClose (it did not fit the writer), nothing else is sent for its
/// documents, calls included: a call on another, synced document that
/// finds room before the retry sends the owed close first. The race needs
/// a writer slot to open within the 20 ms retry, so without the gate this
/// test catches it only when the timing falls that way; with it, the
/// order always holds.
#[test]
fn nothing_overtakes_an_owed_close() {
    let options = Options {
        outbound: 2,
        ..options()
    };
    let mut h = harness_with("owedclose", &["--stall-ms", "800"], "start\n", options);
    h.attached();
    // A second document on the same server, synced.
    let other =
        h.ed.open(Text::from("other\n"), Some(dir("owedclose").join("b.rs")));
    h.route();
    h.wait_for(
        "b attached",
        |e| matches!(e, LspEvent::Attached { doc, .. } if *doc == other),
    );
    // Back up the writer, then a save-as of the first: its close is owed.
    let chunk = format!("{}\n", "x".repeat(1023));
    for _ in 0..100 {
        h.commit(&[(0..0, chunk.as_str())]);
    }
    let path = dir("owedclose").join("renamed.rs");
    let saved = flash_core::file::Saved {
        target: path,
        method: flash_core::file::SaveMethod::Atomic,
        disk: flash_core::file::DiskState {
            size: 0,
            modified: None,
            hash: 0,
        },
        dir_synced: true,
    };
    h.ed.saved(h.doc, dir("owedclose").join("renamed.rs"), Ok(saved));
    h.route();
    // Calls on the synced document as fast as they go while it drains.
    let revision = h.ed.document(other).unwrap().revision();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut id = 100;
    while Instant::now() < deadline {
        id += 1;
        let call = Call {
            id,
            doc: other,
            revision,
            offset: 0,
            kind: CallKind::Hover,
        };
        let _ = h.lsp.handle(Request::LspCall(call));
        if let LspEvent::Reply(r) =
            h.wait_for("a reply", |e| matches!(e, LspEvent::Reply(r) if r.id == id))
            && matches!(r.body, ReplyBody::Hover(_))
        {
            break;
        }
    }
    converges(&mut h, "after the stall");
    let log = h.lsp.debug_log(other, WAIT).expect("the server answers");
    let close = log
        .iter()
        .position(|l| l.starts_with("textDocument/didClose") && l.ends_with("/a.rs"))
        .expect("the old URI is closed");
    let first_hover = log
        .iter()
        .position(|l| l.starts_with("textDocument/hover"))
        .expect("a hover went through");
    assert!(close < first_hover, "the close came first: {log:?}");
}

/// Owner's review of 10b (third round, P2): a publish the server made for
/// a document before it was reopened on the same URI and process (a
/// language change), arriving after the reopen, is not taken as the new
/// attachment's, even though the text's revision did not change: each
/// open's wire versions are new.
#[test]
fn a_late_publish_from_before_a_same_uri_reopen_is_dropped() {
    let mut ed = Editor::new(80, 24);
    for (name, ext) in [("rust", "rs"), ("toml", "toml")] {
        ed.register_language(
            LanguageInfo {
                name: name.into(),
                extensions: vec![ext.into()],
                first_lines: vec![],
            },
            Owner::BUILTIN,
        )
        .unwrap();
    }
    let config = format!(
        "[options]\nlsp = true\n[language-server.fake]\ncommand = {:?}\nargs = [\"--stale-on-reopen\"]\n\
         [languages.rust]\nlanguage-servers = [\"fake\"]\n[languages.toml]\nlanguage-servers = [\"fake\"]\n",
        fake()
    );
    ed.load_config("test", Some(&config));
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("x\n"), Some(dir("lateopen").join("a.rs")));
    ed.open_view(doc).unwrap();
    let (tx, events) = mpsc::channel();
    let lsp = Lsp::spawn(move |e| tx.send(e).is_ok(), options()).unwrap();
    let route = |ed: &mut Editor| {
        for r in ed.take_requests() {
            lsp.handle(r);
        }
    };
    let attached = |events: &Receiver<LspEvent>| loop {
        match events.recv_timeout(WAIT) {
            Ok(LspEvent::Attached { session, .. }) => return session,
            Ok(_) => {}
            Err(_) => panic!("timed out waiting for an attach"),
        }
    };
    route(&mut ed);
    let first = attached(&events);
    ed.set_language(doc, Some("toml")).unwrap();
    route(&mut ed);
    assert_eq!(attached(&events), first, "the same server session");
    // The late publish comes before the answer to this, so it has been
    // read and handled by the time the answer is back.
    assert!(lsp.debug_text(doc, WAIT).is_some());
    let batches: Vec<_> = lsp
        .take_diagnostics()
        .into_iter()
        .filter(|b| b.doc == doc)
        .collect();
    assert!(batches.is_empty(), "{batches:?}");
    lsp.shutdown(Duration::from_secs(2));
}

/// Owner's review of 10b (fourth round, P3): a stale publish arriving
/// right after a fresh one (before the manager drains them) does not
/// swallow the fresh one: the fresh batch still reaches the editor.
#[test]
fn a_stale_publish_after_a_fresh_one_does_not_swallow_it() {
    let mut h = Harness::new("thenstale", &["--diagnose", "--then-stale"], "BAD\n");
    h.attached();
    h.commit(&[(0..0, "x")]);
    let revision = h.ed.document(h.doc).unwrap().revision();
    let deadline = Instant::now() + WAIT;
    loop {
        let fresh = h.lsp.take_diagnostics().into_iter().any(|b| {
            b.doc == h.doc
                && b.revision == revision
                && b.items.iter().any(|d| d.message == "found BAD")
        });
        if fresh {
            break;
        }
        assert!(Instant::now() < deadline, "the fresh batch never arrived");
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ---- Stage 13c-3: a plugin's calls ----

#[test]
fn a_plugin_call_is_filled_in_and_neither_cancels_nor_is_cancelled() {
    let options = Options {
        timeout: Duration::from_secs(2),
        ..options()
    };
    let mut h = harness_with("plugin", &["--delay-ms", "200"], "abc\n", options);
    h.attached();
    let echo = || CallKind::PluginRequest {
        method: "flash/echo".into(),
        params: serde_json::json!({ "x": 1 }),
        position: true,
    };
    // The editor's hover, then a plugin's call: the hover is not replaced.
    h.call(1, 0, CallKind::Hover);
    h.call(2, 1, echo());
    // The server answers in order (and the harness drops what it skips).
    assert_eq!(
        h.reply(1),
        ReplyBody::Hover(Some("hover 0:0 cancelled 0".into()))
    );
    let ReplyBody::Json(params) = h.reply(2) else {
        panic!("a JSON answer");
    };
    assert_eq!(params["x"], 1);
    assert_eq!(
        params["position"],
        serde_json::json!({ "line": 0, "character": 1 })
    );
    assert!(
        params["textDocument"]["uri"]
            .as_str()
            .is_some_and(|u| u.ends_with(".rs"))
    );
    // A plugin's call, then a hover: the plugin's is not replaced either.
    h.call(3, 0, echo());
    h.call(4, 0, CallKind::Hover);
    assert!(matches!(h.reply(3), ReplyBody::Json(_)));
    assert!(matches!(h.reply(4), ReplyBody::Hover(_)));
}

/// The whole reply to call `id`.
fn reply_of(h: &mut Harness, id: u64) -> flash_core::lsp::Reply {
    match h.wait_for("a reply", |e| matches!(e, LspEvent::Reply(r) if r.id == id)) {
        LspEvent::Reply(r) => r,
        _ => unreachable!(),
    }
}

/// The text of each token, with its type's name and modifiers.
fn token_texts(h: &Harness, body: ReplyBody) -> Vec<(String, String, u32)> {
    let ReplyBody::SemanticTokens { legend, tokens } = body else {
        panic!("semantic tokens, not {body:?}");
    };
    let text = h.text();
    tokens
        .iter()
        .map(|t| {
            (
                text[t.start..t.end].to_owned(),
                legend.types[t.ty as usize].clone(),
                t.modifiers,
            )
        })
        .collect()
}

#[test]
fn features_are_announced_and_semantic_tokens_come_whole_then_as_deltas() {
    for encoding in ["utf-8", "utf-16"] {
        let mut h = Harness::new(
            &format!("semantic-{encoding}"),
            &["--language-features", "--encoding", encoding],
            "fn main() {\n    let é老 = 1;\n}\n",
        );
        let session = h.attached();
        let LspEvent::Features {
            session: s,
            features,
            ..
        } = h.wait_for("features", |e| matches!(e, LspEvent::Features { .. }))
        else {
            unreachable!()
        };
        assert_eq!(s, session);
        let legend = features.semantic_tokens.expect("a legend");
        assert_eq!(legend.types, ["function", "variable", "keyword"]);
        assert_eq!(legend.modifiers, ["readonly", "deprecated"]);
        assert!(features.semantic_delta && features.folding_ranges && features.linked_editing);

        let revision = h.ed.document(h.doc).unwrap().revision();
        h.call(1, 0, CallKind::SemanticTokens);
        let reply = reply_of(&mut h, 1);
        assert_eq!((reply.revision, reply.session), (revision, session));
        let want = |list: &[(&str, &str, u32)]| -> Vec<(String, String, u32)> {
            list.iter()
                .map(|(a, b, m)| ((*a).to_owned(), (*b).to_owned(), *m))
                .collect()
        };
        assert_eq!(
            token_texts(&h, reply.body),
            want(&[
                ("fn", "keyword", 0),
                ("main", "function", 0),
                ("let", "keyword", 0),
                ("é老", "variable", 1),
            ])
        );

        // An edit, then a delta against the first answer.
        h.commit(&[(12..12, "    let x = 2;\n")]);
        let revision = h.ed.document(h.doc).unwrap().revision();
        h.call(2, 0, CallKind::SemanticTokens);
        let reply = reply_of(&mut h, 2);
        assert_eq!(reply.revision, revision, "stamped with the call's revision");
        assert_eq!(
            token_texts(&h, reply.body),
            want(&[
                ("fn", "keyword", 0),
                ("main", "function", 0),
                ("let", "keyword", 0),
                ("x", "variable", 1),
                ("let", "keyword", 0),
                ("é老", "variable", 1),
            ])
        );
        let log = h.lsp.debug_log(h.doc, WAIT).expect("the server answers");
        let asked: Vec<&String> = log
            .iter()
            .filter(|l| l.starts_with("textDocument/semanticTokens"))
            .collect();
        assert_eq!(asked.len(), 2, "{log:?}");
        assert!(asked[0].starts_with("textDocument/semanticTokens/full "));
        assert!(asked[1].starts_with("textDocument/semanticTokens/full/delta "));
    }
}

#[test]
fn folding_and_linked_ranges_are_decoded() {
    let text = "// a\n// b\nfn f() {\n    g(1);\n}\nfn g(n: u8) {}\n";
    let mut h = Harness::new("folding", &["--language-features"], text);
    h.attached();
    h.call(1, 0, CallKind::FoldingRanges);
    let ReplyBody::FoldingRanges(ranges) = h.reply(1) else {
        panic!("folding ranges");
    };
    let lines = |r: &flash_core::lsp::FoldingRange| {
        (
            text[..r.start].matches('\n').count(),
            text[..r.end].matches('\n').count(),
        )
    };
    assert_eq!(ranges.len(), 2, "{ranges:?}");
    let comment = ranges
        .iter()
        .find(|r| r.kind.as_deref() == Some("comment"))
        .unwrap();
    assert_eq!(lines(comment), (0, 1));
    assert_eq!(comment.collapsed_text, None);
    let block = ranges.iter().find(|r| r.kind.is_none()).unwrap();
    assert_eq!(lines(block), (2, 4));
    assert_eq!(block.collapsed_text.as_deref(), Some("{…}"));

    // Linked ranges of `g` (in `g(1)`): both occurrences.
    let at = text.find("g(1)").unwrap();
    h.call(2, at, CallKind::LinkedEditing);
    let ReplyBody::LinkedEditing(linked) = h.reply(2) else {
        panic!("linked ranges");
    };
    let g = text.rfind("g(n").unwrap();
    assert_eq!(linked.ranges, [(at, at + 1), (g, g + 1)]);
    assert!(linked.word_pattern.is_some());
}

#[test]
fn background_calls_replace_only_their_own_kind() {
    let options = Options {
        timeout: Duration::from_secs(5),
        ..options()
    };
    let mut h = harness_with(
        "background",
        &["--language-features", "--delay-ms", "100"],
        "fn a() {\n}\n",
        options,
    );
    h.attached();
    h.call(1, 0, CallKind::Hover);
    h.call(2, 0, CallKind::SemanticTokens);
    h.call(3, 0, CallKind::FoldingRanges);
    // A second hover replaces the first, not the background calls; a
    // second semantic tokens call replaces the first only.
    h.call(4, 0, CallKind::Hover);
    h.call(5, 0, CallKind::SemanticTokens);
    assert!(matches!(h.reply(3), ReplyBody::FoldingRanges(r) if r.len() == 1));
    assert!(matches!(h.reply(4), ReplyBody::Hover(Some(_))));
    let ReplyBody::SemanticTokens { tokens, .. } = h.reply(5) else {
        panic!("tokens");
    };
    assert_eq!(tokens.len(), 2);
    // The replaced ones were cancelled on the server: the next hover
    // counts them (hover 1 and tokens 2).
    h.call(6, 0, CallKind::Hover);
    let ReplyBody::Hover(Some(text)) = h.reply(6) else {
        panic!("hover");
    };
    assert!(text.ends_with("cancelled 2"), "{text}");
}
