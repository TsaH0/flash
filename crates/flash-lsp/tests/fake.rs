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
        let mut ed = Editor::new(80, 24);
        ed.register_language(
            LanguageInfo {
                name: "rust".into(),
                extensions: vec!["rs".into()],
                first_lines: vec![],
            },
            Owner::BUILTIN,
        );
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
        let lsp = Lsp::spawn(move |e| tx.send(e).is_ok(), options()).unwrap();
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

    fn route(&mut self) {
        for r in self.ed.take_requests() {
            if let Handled::Full { doc } = self.lsp.handle(r) {
                self.ed.lsp_resync(doc);
            }
        }
    }

    /// Waits for an event `want` accepts; returns it.
    fn wait_for(&mut self, what: &str, mut want: impl FnMut(&LspEvent) -> bool) -> LspEvent {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(e) if want(&e) => return e,
                Ok(LspEvent::Resync { doc }) => {
                    self.ed.lsp_resync(doc);
                    self.route();
                }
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

const PIECES: &[&str] = &["a", "é", "😀", "\n", "\r\n", "老", "fn ", ""];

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
    // second edit) crashes it.
    let mut h = Harness::new("crash", &["--crash-after", "4"], "one\n");
    let first = h.attached();
    h.commit(&[(0..0, "x")]);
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
    assert!(
        matches!(&body, ReplyBody::Failed(m) if m.contains("in time")),
        "{body:?}"
    );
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
    assert_eq!(h.reply(1), ReplyBody::Hover(Some("hover 0:3".into())));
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
            assert_eq!(items[0].label, "alpha");
            assert_eq!(items[0].insert, "alpha");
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
