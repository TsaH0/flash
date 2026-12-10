//! CPU-time and memory budgets (ADR-014): the performance guardrails as
//! tests that fail, not benchmarks to read.
//!
//! Times are process CPU time (`CLOCK_PROCESS_CPUTIME_ID`), which a busy
//! machine's scheduling does not inflate the way it does wall-clock time;
//! the tests hold one lock so no other test's work lands in a sample.
//! Memory is the test thread's live heap bytes, counted by a wrapping
//! global allocator.
//!
//! The limits are release-build limits: a debug build skips these tests.
//!
//! Run: `cargo test --locked -p flash --test budgets --release -- --nocapture`
//! With `FLASH_BUDGETS=report` every measurement is printed against its
//! limit (a test still fails only when a limit is exceeded).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use flash_app::wasm_plugins::WasmPlugins;
use flash_core::syntax::SyntaxJob;
use flash_core::{
    ChangeSet, Context, Editor, Event, KeyCode, KeyEvent, ModeId, Modifiers, Owner, Request, Text,
    Transaction, ViewId,
};
use flash_term::Renderer;

// ---------------------------------------------------------------------------
// Live-heap counting.

struct Counting;

thread_local! {
    /// Bytes allocated minus bytes freed on this thread. Const-initialized
    /// and without a destructor, so the allocator may touch it at any time.
    static LIVE: Cell<i64> = const { Cell::new(0) };
}

fn count(delta: i64) {
    let _ = LIVE.try_with(|live| live.set(live.get() + delta));
}

// SAFETY: every call forwards to `System` unchanged; the counter is a plain
// thread-local integer that never allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            count(layout.size() as i64);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            count(layout.size() as i64);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        count(-(layout.size() as i64));
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            count(new_size as i64 - layout.size() as i64);
        }
        p
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn live_bytes() -> i64 {
    LIVE.with(Cell::get)
}

// ---------------------------------------------------------------------------
// CPU time, serialization and reporting.

/// Process CPU time so far.
#[cfg(unix)]
fn cpu() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

/// Wall-clock time since the first call, where there is no CPU clock.
#[cfg(not(unix))]
fn cpu() -> Duration {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

/// The CPU time `f` takes, and its result.
fn timed<T>(f: impl FnOnce() -> T) -> (Duration, T) {
    let start = cpu();
    let out = f();
    (cpu() - start, out)
}

/// One budget test at a time: process CPU time counts every thread.
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn reporting() -> bool {
    std::env::var("FLASH_BUDGETS").is_ok_and(|v| v == "report")
}

/// A test's measurements against their limits. Every row is checked;
/// [`Budgets::finish`] fails the test if any is over, after printing the
/// table when `FLASH_BUDGETS=report` (or on failure).
struct Budgets {
    test: &'static str,
    rows: Vec<(String, f64, Option<f64>, &'static str)>,
}

impl Budgets {
    fn new(test: &'static str) -> Budgets {
        Budgets {
            test,
            rows: Vec::new(),
        }
    }

    /// `measured` must not exceed `limit`.
    fn limit(&mut self, what: impl Into<String>, measured: f64, limit: f64, unit: &'static str) {
        self.rows.push((what.into(), measured, Some(limit), unit));
    }

    /// Printed for the record; no limit.
    fn note(&mut self, what: impl Into<String>, measured: f64, unit: &'static str) {
        self.rows.push((what.into(), measured, None, unit));
    }

    fn finish(self) {
        let over: Vec<&String> = self
            .rows
            .iter()
            .filter(|(_, m, l, _)| l.is_some_and(|l| *m > l))
            .map(|(w, ..)| w)
            .collect();
        if reporting() || !over.is_empty() {
            let mut table = format!("\n{}\n", self.test);
            for (what, measured, limit, unit) in &self.rows {
                let (limit, verdict) = match limit {
                    Some(l) if measured > l => (format!("{l:.1} {unit}"), "OVER"),
                    Some(l) => (format!("{l:.1} {unit}"), "ok"),
                    None => (String::from("-"), ""),
                };
                let _ = writeln!(
                    table,
                    "  {what:<46} {measured:>11.1} {unit:<3} limit {limit:>11}  {verdict}"
                );
            }
            println!("{table}");
        }
        assert!(over.is_empty(), "{}: over budget: {over:?}", self.test);
    }
}

fn micros(d: Duration) -> f64 {
    d.as_secs_f64() * 1e6
}

fn millis(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// The `p`th percentile (0–100) of `samples`, sorted in place.
fn percentile(samples: &mut [Duration], p: usize) -> Duration {
    samples.sort_unstable();
    let i = (samples.len() * p / 100).min(samples.len() - 1);
    samples[i]
}

// ---------------------------------------------------------------------------
// Fixtures and editor helpers.

/// `lines` lines of Rust (rounded up to a whole function): functions of
/// a few statements, about 30 bytes a line, deterministic.
fn rust_source(lines: usize) -> String {
    let mut s = String::with_capacity(lines * 46);
    let mut i = 0;
    while i < lines {
        let _ = writeln!(s, "fn item_{i}(x: u64) -> u64 {{");
        let _ = writeln!(s, "    let value = x.wrapping_mul({i}) ^ 0x5a5a;");
        let _ = writeln!(s, "    // keep the value in range: {i}");
        let _ = writeln!(s, "    value % 1_000_003");
        let _ = writeln!(s, "}}");
        i += 5;
    }
    s
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, Modifiers::NONE))
}

fn ch(c: char) -> Event {
    key(KeyCode::Char(c))
}

fn cx(view: Option<ViewId>, count: Option<usize>) -> Context<'static> {
    Context {
        view,
        count: count.and_then(NonZeroUsize::new),
        arg: None,
    }
}

/// An editor booted as the terminal app boots it: minimal core, the
/// default WASM plugins, one document in one view.
fn booted(
    width: u16,
    height: u16,
    text: Text,
    path: Option<PathBuf>,
) -> (Editor, WasmPlugins, ViewId) {
    let mut ed = Editor::new_minimal(width, height);
    let doc = ed.open(text, path);
    let view = ed.open_view(doc).unwrap();
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    (ed, wasm, view)
}

/// Handles `event` and draws the frame, as one keystroke costs in the app.
/// Requests the app would hand to workers are taken and dropped (outside
/// the measurement).
fn keystroke(
    ed: &mut Editor,
    renderer: &mut Renderer,
    sink: &mut Vec<u8>,
    event: &Event,
) -> Duration {
    sink.clear();
    let (spent, _) = timed(|| {
        ed.handle(event);
        renderer.render(ed, 0, sink).unwrap();
    });
    drop(ed.take_requests());
    spent
}

// ---------------------------------------------------------------------------
// The budgets.

/// Startup: minimal core, the default WASM plugins and the first frame,
/// for an empty buffer and a 10,000-line Rust file.
#[test]
#[cfg_attr(debug_assertions, ignore = "release-build budgets")]
fn budget_cold_boot_default_wasm() {
    let _serial = serial();
    let mut b = Budgets::new("budget_cold_boot_default_wasm");
    let big = rust_source(10_000);
    let cases: [(&str, &str, Option<PathBuf>); 3] = [
        ("empty buffer (first boot in process)", "", None),
        ("10,000-line Rust file", &big, Some("big.rs".into())),
        ("empty buffer (warm)", "", None),
    ];
    for (name, content, path) in cases {
        let (spent, loaded) = timed(|| {
            let (ed, wasm, _) = booted(120, 40, Text::from(content), path);
            let mut sink = Vec::with_capacity(1 << 16);
            Renderer::new().render(&ed, 0, &mut sink).unwrap();
            assert!(ed.has_statusline_provider() && ed.has_cmdline_provider());
            wasm.loaded().len()
        });
        assert!(loaded >= 6, "{loaded} default plugins loaded");
        b.limit(
            format!("boot + first frame: {name}"),
            millis(spent),
            15.0,
            "ms",
        );
    }
    b.finish();
}

/// A 1,000,000-line (about 30 MB) buffer: 500 motions and 100 typed
/// characters in its middle, each handled and drawn.
#[test]
#[cfg_attr(debug_assertions, ignore = "release-build budgets")]
fn budget_large_file_1m_lines() {
    let _serial = serial();
    let mut b = Budgets::new("budget_large_file_1m_lines");
    let text = Text::from(rust_source(1_000_000).as_str());
    let (mut ed, _wasm, view) = booted(120, 40, text, None);
    let _ = ed.run_named("goto-line", &cx(Some(view), Some(500_000)));
    let mut renderer = Renderer::new();
    let mut sink = Vec::with_capacity(1 << 16);
    renderer.render(&ed, 0, &mut sink).unwrap();
    drop(ed.take_requests());

    let before = live_bytes();
    let motions = ['j', 'j', 'w', 'l', 'k', 'w', 'b', 'j', 'e', 'h'];
    let mut samples = Vec::with_capacity(600);
    for c in motions.iter().cycle().take(500) {
        samples.push(keystroke(&mut ed, &mut renderer, &mut sink, &ch(*c)));
    }
    samples.push(keystroke(&mut ed, &mut renderer, &mut sink, &ch('i')));
    for c in "let inserted = 42; ".chars().cycle().take(99) {
        samples.push(keystroke(&mut ed, &mut renderer, &mut sink, &ch(c)));
    }
    samples.push(keystroke(
        &mut ed,
        &mut renderer,
        &mut sink,
        &key(KeyCode::Esc),
    ));
    let grown = live_bytes() - before;

    let count = samples.len() as f64;
    let mean = samples.iter().sum::<Duration>().as_secs_f64() * 1e6 / count;
    b.limit(
        "per key, p99 (handle + frame)",
        micros(percentile(&mut samples, 99)),
        200.0,
        "µs",
    );
    b.note("per key, mean", mean, "µs");
    b.note("per key, max", micros(*samples.last().unwrap()), "µs");
    b.limit(
        "heap growth over 601 keys",
        grown as f64 / 1024.0,
        4096.0,
        "KB",
    );
    b.finish();
}

/// One 100 MB file: jumps to its middle and end and edits there, each
/// handled and drawn.
#[test]
#[cfg_attr(debug_assertions, ignore = "release-build budgets")]
fn budget_large_file_100mb() {
    let _serial = serial();
    let mut b = Budgets::new("budget_large_file_100mb");
    // About 30 bytes a line: enough lines for 100 MB.
    let content = rust_source(100 * 1024 * 1024 / 29);
    assert!(content.len() >= 100 << 20, "{} bytes", content.len());
    let (load, text) = timed(|| Text::from(content.as_str()));
    drop(content);
    b.note(
        format!("load {} MB", text.byte_len() >> 20),
        millis(load),
        "ms",
    );
    let lines = text.line_count();
    let mut ed = Editor::new_minimal(120, 40);
    let doc = ed.open(text, None);
    let view = ed.open_view(doc).unwrap();
    let mut renderer = Renderer::new();
    let mut sink = Vec::with_capacity(1 << 16);
    renderer.render(&ed, 0, &mut sink).unwrap();

    let mut jumps = Vec::new();
    let mut edits = Vec::new();
    for (place, line) in [("middle", lines / 2), ("end", lines)] {
        let (spent, _) = timed(|| {
            let _ = ed.run_named("goto-line", &cx(Some(view), Some(line)));
            sink.clear();
            renderer.render(&ed, 0, &mut sink).unwrap();
        });
        jumps.push((place, spent));
        let _ = ed.run_named("insert-mode", &cx(Some(view), None));
        for c in "edit".chars().cycle().take(50) {
            edits.push(keystroke(&mut ed, &mut renderer, &mut sink, &ch(c)));
        }
        for _ in 0..50 {
            edits.push(keystroke(
                &mut ed,
                &mut renderer,
                &mut sink,
                &key(KeyCode::Backspace),
            ));
        }
        let _ = ed.run_named("normal-mode", &cx(Some(view), None));
    }
    for (place, spent) in jumps {
        b.limit(
            format!("jump to the {place} + frame"),
            micros(spent),
            1000.0,
            "µs",
        );
    }
    let count = edits.len();
    b.limit(
        format!("per edit, max of {count} (handle + frame)"),
        micros(percentile(&mut edits, 100)),
        1000.0,
        "µs",
    );
    b.note("per edit, p50", micros(percentile(&mut edits, 50)), "µs");
    b.finish();
}

/// 500 open buffers: switching through them, and ranking the buffer
/// picker for a typed query.
#[test]
#[cfg_attr(debug_assertions, ignore = "release-build budgets")]
fn budget_500_open_buffers() {
    let _serial = serial();
    let mut b = Budgets::new("budget_500_open_buffers");
    let (mut ed, _wasm, _) = booted(
        120,
        40,
        Text::from("fn main() {}\n"),
        Some("src/main.rs".into()),
    );
    for i in 0..500 {
        let path = PathBuf::from(format!("src/module_{:03}/file_{i}.rs", i % 50));
        ed.open(
            Text::from(format!("pub fn f{i}() {{}}\n").as_str()),
            Some(path),
        );
    }
    assert!(ed.documents().count() >= 501);
    let mut renderer = Renderer::new();
    let mut sink = Vec::with_capacity(1 << 16);
    renderer.render(&ed, 0, &mut sink).unwrap();

    let mut switches = Vec::with_capacity(500);
    for _ in 0..500 {
        sink.clear();
        let (spent, _) = timed(|| {
            let _ = ed.run_named("goto-next-buffer", &cx(None, None));
            renderer.render(&ed, 0, &mut sink).unwrap();
        });
        switches.push(spent);
    }
    drop(ed.take_requests());
    b.limit(
        "buffer switch + frame, p99",
        micros(percentile(&mut switches, 99)),
        200.0,
        "µs",
    );

    let _ = ed.run_named("pick-buffers", &cx(None, None));
    assert!(ed.picker().is_some(), "the buffer picker opened");
    let mut ranks = Vec::new();
    for c in "file_42".chars() {
        ed.handle(&ch(c));
        for request in ed.take_requests() {
            if let Request::PickerMatch(job) = request {
                let (spent, done) = timed(|| flash_app::picker::run_match(&job));
                ranks.push(spent);
                if let Some(done) = done {
                    ed.picker_matched(done);
                }
            }
        }
    }
    assert!(!ranks.is_empty(), "typing a query ranked the buffers");
    let count = ranks.len();
    b.limit(
        format!("picker rank, max of {count} queries"),
        millis(percentile(&mut ranks, 100)),
        5.0,
        "ms",
    );
    b.finish();
}

/// 200 rounds of a plugin's life and a buffer's: an owner registers a
/// command and a key layer; a document opens, is edited, undone, redone,
/// split and closed; the owner is removed. After a warm-up, what stays
/// allocated per round must be (near) nothing.
#[test]
#[cfg_attr(debug_assertions, ignore = "release-build budgets")]
fn budget_session_leak_cycle() {
    let _serial = serial();
    let mut b = Budgets::new("budget_session_leak_cycle");
    let mut ed = Editor::new_minimal(120, 40);
    let base = ed.open(Text::from("base\n"), None);
    ed.open_view(base).unwrap();
    let source = rust_source(200);

    let round = |ed: &mut Editor, i: usize| {
        let owner = ed.new_owner("budget-probe").unwrap();
        ed.register_command("budget-probe", owner, "A probe command.", |ed, _| {
            ed.notify("probe")
        })
        .unwrap();
        ed.bind_keys(owner, ModeId::NORMAL, &[("F9", "budget-probe")])
            .unwrap();
        let doc = ed.open(
            Text::from(source.as_str()),
            Some(PathBuf::from(format!("probe_{}.rs", i % 4))),
        );
        let view = ed.open_view(doc).unwrap();
        for at in [0, 10, 20] {
            let len = ed.document(doc).unwrap().text().byte_len();
            let change = ChangeSet::from_edits(len, [(at..at, "edit ")]).unwrap();
            ed.commit(view, Transaction::new(change, None)).unwrap();
        }
        let _ = ed.handle(&key(KeyCode::F(9)));
        ed.undo(view).unwrap();
        ed.undo(view).unwrap();
        ed.redo(view).unwrap();
        let _ = ed.run_named("split", &cx(Some(view), None));
        ed.close_document(doc).unwrap();
        ed.remove_owner(owner);
        drop(ed.take_requests());
        assert!(ed.commands().id("budget-probe").is_none());
    };

    for i in 0..50 {
        round(&mut ed, i);
    }
    let before = live_bytes();
    let (spent, _) = timed(|| {
        for i in 50..200 {
            round(&mut ed, i);
        }
    });
    let per_round = (live_bytes() - before) as f64 / 150.0;
    b.limit(
        "retained heap per round (150 after warm-up)",
        per_round,
        4096.0,
        "B",
    );
    b.note("CPU per round", micros(spent) / 150.0, "µs");
    b.finish();
}

fn syntax_job(ed: &mut Editor) -> Option<SyntaxJob> {
    ed.take_requests().into_iter().find_map(|r| match r {
        Request::Syntax(job) => Some(job),
        _ => None,
    })
}

/// A 20,000-line Rust file: the first parse, then edits in its middle,
/// each re-parsed incrementally and its visible window re-highlighted.
#[test]
#[cfg_attr(debug_assertions, ignore = "release-build budgets")]
fn budget_highlight_20k_reparse() {
    let _serial = serial();
    let mut b = Budgets::new("budget_highlight_20k_reparse");
    let mut ed = Editor::new(120, 40);
    for info in flash_syntax::languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    let doc = ed.open(
        Text::from(rust_source(20_000).as_str()),
        Some("big.rs".into()),
    );
    let view = ed.open_view(doc).unwrap();
    let _ = ed.run_named("goto-line", &cx(Some(view), Some(10_000)));
    let mut syntax = flash_syntax::Syntax::new();
    let mut state = None;
    let cancel = AtomicBool::new(false);

    // The query compiles on first use: outside the measurements.
    let _ = syntax.capture_names("rust");
    let job = syntax_job(&mut ed).expect("a syntax job for the open file");
    let (first, done) = timed(|| syntax.run(&mut state, job, &cancel));
    ed.syntax_done(done.expect("the first parse highlights"));
    b.note("first parse + highlight", millis(first), "ms");

    let mut samples = Vec::with_capacity(50);
    for i in 0..50 {
        let at = ed.selection(view).unwrap().primary().head();
        let len = ed.document(doc).unwrap().text().byte_len();
        let insert = if i % 5 == 4 { "\n" } else { "x" };
        let change = ChangeSet::from_edits(len, [(at..at, insert)]).unwrap();
        ed.commit(view, Transaction::new(change, None)).unwrap();
        let job = syntax_job(&mut ed).expect("an edit asks for a re-highlight");
        assert!(
            matches!(job.edits, flash_core::syntax::Edits::Incremental { .. }),
            "the edit re-parses incrementally"
        );
        let (spent, done) = timed(|| syntax.run(&mut state, job, &cancel));
        ed.syntax_done(done.expect("the re-parse highlights"));
        samples.push(spent);
    }
    b.limit(
        "incremental re-parse + window highlight, p95",
        millis(percentile(&mut samples, 95)),
        8.0,
        "ms",
    );
    b.note("…, max", millis(percentile(&mut samples, 100)), "ms");
    b.note("…, p50", millis(percentile(&mut samples, 50)), "ms");
    b.finish();
}

/// Semantic highlights (ADR-021) over a 20,000-line Rust file that
/// Tree-sitter has highlighted: every identifier outside comments a span,
/// as a server's full answer. A frame with them against one without, a
/// keystroke's commit that moves them all, and a whole set applied.
#[test]
#[cfg_attr(debug_assertions, ignore = "release-build budgets")]
fn budget_semantic_layer() {
    use flash_core::editor::PluginSpan;
    let _serial = serial();
    let mut b = Budgets::new("budget_semantic_layer");
    let mut ed = Editor::new(120, 40);
    for info in flash_syntax::languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    let source = rust_source(20_000);
    let doc = ed.open(Text::from(source.as_str()), Some("big.rs".into()));
    let view = ed.open_view(doc).unwrap();
    let _ = ed.run_named("goto-line", &cx(Some(view), Some(10_000)));
    let mut syntax = flash_syntax::Syntax::new();
    let mut state = None;
    let cancel = AtomicBool::new(false);
    let job = syntax_job(&mut ed).expect("a syntax job for the open file");
    ed.syntax_done(
        syntax
            .run(&mut state, job, &cancel)
            .expect("the first parse highlights"),
    );

    let mut spans = Vec::new();
    let mut line_start = 0;
    for line in source.split_inclusive('\n') {
        if !line.trim_start().starts_with("//") {
            let mut word: Option<usize> = None;
            for (i, c) in line.char_indices().chain([(line.len(), ' ')]) {
                match (word, c.is_alphanumeric() || c == '_') {
                    (None, true) => word = Some(i),
                    (Some(w), false) => {
                        let ty = match &line[w..i] {
                            "fn" | "let" => "keyword",
                            "x" => "parameter",
                            "u64" => "type",
                            t if t.starts_with("item_") => "function",
                            t if t.starts_with(|c: char| c.is_ascii_digit()) => "number",
                            _ => "variable",
                        };
                        let modifiers = if ty == "variable" {
                            vec!["readonly".to_owned()]
                        } else {
                            Vec::new()
                        };
                        spans.push(PluginSpan {
                            start: line_start + w,
                            end: line_start + i,
                            ty: ty.into(),
                            modifiers,
                        });
                        word = None;
                    }
                    _ => {}
                }
            }
        }
        line_start += line.len();
    }
    let count = spans.len();
    let owner = ed.new_owner("budget-semantic").unwrap();

    let mut renderer = Renderer::new();
    let mut frame = |ed: &Editor| {
        let mut samples = Vec::with_capacity(300);
        for _ in 0..300 {
            let (spent, ()) = timed(|| {
                let (grid, _) = renderer.compose_grid(ed, 0, true).unwrap();
                assert!(grid.height() == 40);
            });
            samples.push(spent);
        }
        samples
    };
    let mut without = frame(&ed);

    let (spent, kept) = timed(|| ed.set_semantic_spans(doc, owner, None, spans));
    assert_eq!(kept, Ok(count));
    b.limit(format!("{count} spans applied"), millis(spent), 40.0, "ms");
    let mut with = frame(&ed);
    let (with50, without50) = (
        micros(percentile(&mut with, 50)),
        micros(percentile(&mut without, 50)),
    );
    b.note("frame, Tree-sitter only, p50", without50, "µs");
    b.note("frame, with semantic spans, p50", with50, "µs");
    b.limit(
        "frame, with semantic spans, p99",
        micros(percentile(&mut with, 99)),
        micros(percentile(&mut without, 99)) * 1.25 + 100.0,
        "µs",
    );

    // Keystrokes in the middle, without the spans and then with them
    // (every span after the cursor moves).
    let typing = |ed: &mut Editor| {
        let mut samples = Vec::with_capacity(200);
        for i in 0..200 {
            let at = ed.selection(view).unwrap().primary().head();
            let len = ed.document(doc).unwrap().text().byte_len();
            let insert = if i % 5 == 4 { "\n" } else { "x" };
            let change = ChangeSet::from_edits(len, [(at..at, insert)]).unwrap();
            let (spent, r) = timed(|| ed.commit(view, Transaction::new(change, None)));
            r.unwrap();
            samples.push(spent);
            let _ = ed.take_requests();
        }
        samples
    };
    // With a folding range over each function too, as a server sends.
    let folds: Vec<flash_core::semantic::FoldRange> = source
        .match_indices("{\n")
        .map(|(at, _)| flash_core::semantic::FoldRange {
            start: at,
            end: at + source[at..].find("\n}").unwrap() + 2,
            text: None,
        })
        .collect();
    let fold_count = folds.len();
    assert_eq!(ed.set_fold_ranges(doc, owner, None, folds), Ok(fold_count));
    let mut with = typing(&mut ed);
    assert!(ed.document(doc).unwrap().semantic().spans().len() >= count - 200);
    ed.clear_semantic_spans(doc, owner);
    ed.clear_fold_ranges(doc, owner);
    let mut without = typing(&mut ed);
    let without95 = micros(percentile(&mut without, 95));
    b.note("commit, no spans, p95", without95, "µs");
    b.limit(
        format!("commit moving the spans and {fold_count} ranges, p95"),
        micros(percentile(&mut with, 95)),
        without95 * 2.0 + 20.0,
        "µs",
    );
    b.note("…, p50", micros(percentile(&mut with, 50)), "µs");
    b.finish();
}

/// Answers every call with `{"ok":7}`: a module's service at its
/// cheapest, so the bridge's own cost is what is measured.
const SEVEN: &str = r##"
(module
  (import "flash" "service_register" (func $reg (param i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "{\"name\":\"wasm.seven\",\"version\":[1,0],\"methods\":[{\"name\":\"get\",\"params\":[\"int\"],\"returns\":\"int\"}]}")
  (data (i32.const 1000) "{\"ok\":7}")
  (func (export "flash_alloc") (param i32) (result i32) (i32.const 4096))
  (func (export "flash_dealloc") (param i32 i32))
  (func (export "flash_init") (result i32)
    (call $reg (i32.const 0) (i32.const 97)))
  (func (export "flash_service_invoke") (param i32 i32) (result i64)
    (i64.const 4294967296008))
)"##;

/// One typed service call (ADR-019), from lookup to result: the core's
/// own service, a Luau plugin's and a module's, each called as a plugin
/// (the capability check runs).
#[test]
#[cfg_attr(debug_assertions, ignore = "release-build budgets")]
fn budget_service_dispatch() {
    use flash_core::service::{ServiceOutcome, ServiceValue as V};
    let _serial = serial();
    let mut b = Budgets::new("budget_service_dispatch");
    let (mut ed, wasm, view) = booted(120, 40, Text::from(rust_source(1_000).as_str()), None);
    let doc = ed.view(view).unwrap().doc();
    let mut luau = flash_plugin::Host::new(flash_plugin::Limits::default()).unwrap();
    luau.load(
        &mut ed,
        "echo",
        r#"local ed = ...
        ed:provide("luau.echo", { get = function(ed, n) return n + 1 end })"#,
    )
    .unwrap();
    wasm.host()
        .load_bytes(&mut ed, "seven", &wat::parse_str(SEVEN).unwrap(), None)
        .unwrap();
    let caller = ed.new_owner("budget-caller").unwrap();
    let cases: [(&str, &str, &str, V, V); 3] = [
        (
            "core.buffer len",
            "core.buffer",
            "len",
            V::Doc(doc),
            V::Int(0),
        ),
        ("Luau provider", "luau.echo", "get", V::Int(1), V::Int(2)),
        ("WASM provider", "wasm.seven", "get", V::Int(1), V::Int(7)),
    ];
    for (name, service, method, arg, want) in cases {
        let mut samples = Vec::with_capacity(2000);
        for _ in 0..2000 {
            let (spent, out) = timed(|| {
                ed.acting_as(caller, |ed| {
                    ed.call_service(service, 1, method, V::List(vec![arg.clone()]))
                })
            });
            match out {
                Ok(ServiceOutcome::Ready(v)) if name.starts_with("core") => {
                    assert!(v.as_int().is_some_and(|n| n > 0));
                }
                Ok(ServiceOutcome::Ready(v)) => assert_eq!(v, want),
                other => panic!("{name}: {other:?}"),
            }
            samples.push(spent);
        }
        let limit = if name.starts_with("core") { 10.0 } else { 50.0 };
        b.limit(
            format!("{name}, p99"),
            micros(percentile(&mut samples, 99)),
            limit,
            "µs",
        );
        b.note(
            format!("{name}, p50"),
            micros(percentile(&mut samples, 50)),
            "µs",
        );
    }
    b.finish();
}

/// A declarative surface (ADR-020): a 100-row list in a float, laid out
/// alone, then laid out and drawn into a frame after a change; and the
/// memoized layout of an unchanged surface, what most frames cost.
#[test]
#[cfg_attr(debug_assertions, ignore = "release-build budgets")]
fn budget_ui_surface_render() {
    use flash_core::ui::{ListItem, UiNode, UiSurface, layout};
    let _serial = serial();
    let mut b = Budgets::new("budget_ui_surface_render");
    let (mut ed, _wasm, _view) = booted(120, 40, Text::from(rust_source(1_000).as_str()), None);
    let list = |selected: usize| UiNode::Column {
        gap: 0,
        children: vec![
            UiNode::Divider {
                title: Some("Files".into()),
            },
            UiNode::List {
                id: "files".into(),
                items: (0..100)
                    .map(|i| ListItem {
                        key: format!("k{i}").into(),
                        spans: vec![
                            flash_core::StatusSpan::plain(format!("src/module_{i}.rs")),
                            flash_core::StatusSpan::plain("  modified"),
                        ],
                        action_id: None,
                    })
                    .collect(),
                selected,
                scroll: 0,
            },
            UiNode::Badge {
                label: "100 files".into(),
                scope: "diagnostic.info".into(),
            },
        ],
    };
    let owner = ed.new_owner("budget-ui").unwrap();
    let id = ed
        .open_surface(
            owner,
            flash_core::SurfaceSpec::float("Files"),
            list(0),
            true,
        )
        .unwrap();
    let rect = flash_core::Rect {
        x: 3,
        y: 2,
        width: 114,
        height: 35,
    };
    let tree = list(57);
    let mut samples = Vec::with_capacity(2000);
    for _ in 0..2000 {
        let (spent, l) = timed(|| layout(&tree, rect, None));
        assert!(l.ops.len() > 30);
        samples.push(spent);
    }
    b.limit(
        "100-row list, layout, p99",
        micros(percentile(&mut samples, 99)),
        250.0,
        "µs",
    );
    b.note(
        "100-row list, layout, p50",
        micros(percentile(&mut samples, 50)),
        "µs",
    );

    let mut renderer = flash_term::Renderer::new();
    let mut samples = Vec::with_capacity(500);
    for i in 0..500 {
        let (spent, ()) = timed(|| {
            ed.update_surface(owner, id, list(i % 100)).unwrap();
            let (grid, _) = renderer.compose_grid(&ed, 0, true).unwrap();
            assert!(grid.height() == 40);
        });
        samples.push(spent);
    }
    b.limit(
        "100-row list, update + layout + frame, p99",
        micros(percentile(&mut samples, 99)),
        1000.0,
        "µs",
    );
    b.note("…, p50", micros(percentile(&mut samples, 50)), "µs");

    let mut surface = UiSurface::new(owner, list(3));
    let _ = surface.layout(rect);
    let mut samples = Vec::with_capacity(5000);
    for _ in 0..5000 {
        let (spent, n) = timed(|| surface.layout(rect).ops.len());
        assert!(n > 30);
        samples.push(spent);
    }
    b.limit(
        "unchanged surface, memoized layout, p99",
        micros(percentile(&mut samples, 99)),
        5.0,
        "µs",
    );
    b.finish();
}
