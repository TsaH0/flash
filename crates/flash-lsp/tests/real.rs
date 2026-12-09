//! Not checks run by default: the client against the installed
//! rust-analyzer, measuring how long it answers (review, 2026-11-19). Run
//! with `cargo test --release -p flash-lsp --test real -- --ignored
//! --nocapture`; each test prints one JSON line (and appends it to
//! `$FLASH_LSP_REAL_OUT` if set). Skipped when rust-analyzer is not on
//! `PATH`.
//!
//! - `a_normal_project`: this repository's workspace (its own sources,
//!   read only): hover, definition and completion each answered.
//! - `the_large_fixture`: the 1 MB pty fixture as valid Rust (25,000
//!   `let`s in one function), with no typing: how long each takes.
//!
//! Calls wait up to 120 s here (the editor's timeout is 10 s), so a slow
//! answer is measured instead of cut off.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use flash_core::lsp::{Call, CallKind, ReplyBody};
use flash_core::syntax::LanguageInfo;
use flash_core::{DocumentId, Editor, Owner, Text};
use flash_lsp::{Handled, Lsp, LspEvent, Options};

fn rust_analyzer() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("rust-analyzer"))
        .find(|p| p.is_file())
}

struct Probe {
    ed: Editor,
    lsp: Lsp,
    events: Receiver<LspEvent>,
    doc: DocumentId,
    next: u64,
}

impl Probe {
    /// `path` (with `text`) open on rust-analyzer from the default config.
    fn open(path: &Path, text: &str) -> Probe {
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
        ed.load_config("test", Some("[options]\nlsp = true\n"));
        assert_eq!(ed.config_errors(), []);
        let doc = ed.open(Text::from(text), Some(path.to_path_buf()));
        ed.open_view(doc).unwrap();
        let (tx, events) = mpsc::channel();
        let options = Options {
            timeout: Duration::from_secs(120),
            ..Options::default()
        };
        let lsp = Lsp::spawn(move |e| tx.send(e).is_ok(), options).unwrap();
        for r in ed.take_requests() {
            let _ = lsp.handle(r);
        }
        let mut p = Probe {
            ed,
            lsp,
            events,
            doc,
            next: 1,
        };
        p.wait(Duration::from_secs(60), |e| {
            matches!(e, LspEvent::Attached { .. })
        })
        .expect("attached");
        p
    }

    fn wait(
        &mut self,
        limit: Duration,
        mut want: impl FnMut(&LspEvent) -> bool,
    ) -> Option<LspEvent> {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.checked_duration_since(Instant::now())?;
            match self.events.recv_timeout(left) {
                Ok(e) if want(&e) => return Some(e),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    /// Asks `kind` at `offset` and waits for the answer: (ms, answer).
    fn ask(&mut self, kind: CallKind, offset: usize) -> (u128, ReplyBody) {
        let id = self.next;
        self.next += 1;
        let revision = self.ed.document(self.doc).unwrap().revision();
        let call = Call {
            id,
            doc: self.doc,
            revision,
            offset,
            kind,
        };
        let start = Instant::now();
        assert!(matches!(
            self.lsp.handle(flash_core::Request::LspCall(call)),
            Handled::Queued
        ));
        let reply = self
            .wait(
                Duration::from_secs(130),
                |e| matches!(e, LspEvent::Reply(r) if r.id == id),
            )
            .expect("a reply (a timeout is a reply too)");
        let LspEvent::Reply(reply) = reply else {
            unreachable!()
        };
        (start.elapsed().as_millis(), reply.body)
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.lsp.shutdown(Duration::from_secs(5));
    }
}

/// What an answer was, for the log.
fn kind_of(body: &ReplyBody) -> String {
    match body {
        ReplyBody::Hover(Some(_)) => "hover".into(),
        ReplyBody::Definition(Some(_)) => "definition".into(),
        ReplyBody::Completion(items) if !items.is_empty() => format!("{} items", items.len()),
        ReplyBody::Locations(l) if !l.is_empty() => format!("{} locations", l.len()),
        ReplyBody::Symbols(s) if !s.is_empty() => format!("{} symbols", s.len()),
        ReplyBody::Hover(None)
        | ReplyBody::Definition(None)
        | ReplyBody::Completion(_)
        | ReplyBody::Locations(_)
        | ReplyBody::Symbols(_) => "empty".into(),
        ReplyBody::Failed(m) => format!("failed: {m}"),
        ReplyBody::ResolvedCompletion(_) => "resolved".into(),
        ReplyBody::TimedOut => "timed out".into(),
        ReplyBody::Json(_) => "json".into(),
        ReplyBody::SemanticTokens { tokens, .. } => format!("{} tokens", tokens.len()),
        ReplyBody::FoldingRanges(r) => format!("{} folding ranges", r.len()),
        ReplyBody::LinkedEditing(l) => format!("{} linked ranges", l.ranges.len()),
    }
}

/// Warms up (hover at `hover` every second until it has an answer, at
/// most 180 s), then asks each probe three times. Returns the JSON line
/// and every answer.
fn measure(
    name: &str,
    path: &Path,
    text: &str,
    probes: &[(CallKind, usize)],
) -> (String, Vec<ReplyBody>) {
    let opened = Instant::now();
    let mut p = Probe::open(path, text);
    let attach_ms = opened.elapsed().as_millis();
    let (hover_kind, hover_at) = probes[0].clone();
    let warm = Instant::now();
    loop {
        let (_, body) = p.ask(hover_kind.clone(), hover_at);
        if matches!(body, ReplyBody::Hover(Some(_))) {
            break;
        }
        assert!(
            warm.elapsed() < Duration::from_secs(180),
            "never warmed up: {body:?}"
        );
        std::thread::sleep(Duration::from_secs(1));
    }
    let warm_ms = warm.elapsed().as_millis();
    let mut rows = Vec::new();
    let mut answers = Vec::new();
    for (kind, at) in probes.iter().cloned() {
        let mut times = Vec::new();
        let mut what = String::new();
        for _ in 0..3 {
            let (ms, body) = p.ask(kind.clone(), at);
            times.push(ms.to_string());
            what = kind_of(&body);
            answers.push(body);
        }
        rows.push(format!(
            r#""{kind:?}":{{"ms":[{}],"last":{what:?}}}"#,
            times.join(",")
        ));
    }
    let line = format!(
        r#"{{"source":"lsp-real","case":{name:?},"bytes":{},"attach_ms":{attach_ms},"warm_ms":{warm_ms},{}}}"#,
        text.len(),
        rows.join(",")
    );
    println!("{line}");
    if let Some(out) = std::env::var_os("FLASH_LSP_REAL_OUT") {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(out)
            .unwrap();
        writeln!(f, "{line}").unwrap();
    }
    (line, answers)
}

fn offset_after(text: &str, needle: &str, back: usize) -> usize {
    text.find(needle).expect(needle) + needle.len() - back
}

/// A normal project: this repository's workspace, `flash-core`'s
/// `lsp/mod.rs` as it is on disk (nothing is written).
#[test]
#[ignore]
fn a_normal_project() {
    let Some(_) = rust_analyzer() else {
        eprintln!("skipped: rust-analyzer is not installed");
        return;
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../flash-core/src/lsp/mod.rs")
        .canonicalize()
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    // Hover `ServerConfig` where it is declared; go to `Revision`'s
    // definition (another file); complete `Rev` inside `Revision`.
    let hover = offset_after(&text, "pub struct ServerConfig", 3);
    let definition = offset_after(&text, "pub revision: Revision", 3);
    let complete = offset_after(&text, "pub revision: Revision", 5);
    let (_, answers) = measure(
        "normal project (flash workspace)",
        &path,
        &text,
        &[
            (CallKind::Hover, hover),
            (CallKind::Definition, definition),
            (CallKind::Completion, complete),
        ],
    );
    for body in &answers {
        match body {
            ReplyBody::Hover(Some(_)) | ReplyBody::Definition(Some(_)) => {}
            ReplyBody::Completion(items) => assert!(
                items.iter().any(|i| i.label.starts_with("Revision")),
                "{:?}",
                items.iter().map(|i| &i.label).take(10).collect::<Vec<_>>()
            ),
            other => panic!("not answered: {other:?}"),
        }
    }
}

/// The pty benchmark's 1 MB fixture, as valid Rust, untouched.
#[test]
#[ignore]
fn the_large_fixture() {
    let Some(_) = rust_analyzer() else {
        eprintln!("skipped: rust-analyzer is not installed");
        return;
    };
    let dir = std::env::temp_dir().join(format!("flash-lsp-real-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"medium\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[[bin]]\nname = \"medium\"\npath = \"medium.rs\"\n",
    )
    .unwrap();
    let lines: String = (0..25_000)
        .map(|i| format!("    let value_{i} = compute({i}, \"text\"); // note\n"))
        .collect();
    let text =
        format!("fn compute(_: u32, _: &str) -> u32 {{\n    0\n}}\n\nfn main() {{\n{lines}}}\n");
    let path = dir.join("medium.rs");
    std::fs::write(&path, &text).unwrap();
    // On the last `let`: hover `compute`; complete `comp`.
    let last = text.rfind("compute(24999").unwrap();
    measure(
        "1 MB fixture",
        &path,
        &text,
        &[
            (CallKind::Hover, last + 2),
            (CallKind::Definition, last + 2),
            (CallKind::Completion, last + 4),
        ],
    );
    let _ = std::fs::remove_dir_all(&dir);
}
