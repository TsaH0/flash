//! End-to-end latency of the editor without a terminal.
//!
//! Replays a fixed key trace (written and read back through
//! `flash_core::trace`) through `Editor::handle_at` + `Renderer::render` into an
//! in-memory sink (cleared per event) and reports p50/p95/p99/max per
//! fixture and viewport. This is the dequeue-to-flush path minus the
//! terminal write itself (PLAN section 4, "End-to-end terminal path").
//!
//! Run: `cargo bench -p flash --bench editor`
//! Output: a table on stdout and JSON lines in `$FLASH_BENCH_JSON` if set.
//!
//! Also reports the bytes each frame writes (PLAN section 4: what the
//! terminal must parse and repaint, which timing to `flush` cannot see),
//! and honours the idle mode (`FLASH_BENCH_IDLE_US`, see `common::idle`).

#[path = "../../../crates/flash-core/benches/common/mod.rs"]
mod common;

use std::hint::black_box;
use std::io::{Cursor, Write};
use std::time::Instant;

use common::Fixture;
use flash_app::latency::summarize;
use flash_core::trace::{
    self, DEFAULT_MAX_LINE, TRACE_VERSION, TraceEntry, TraceHeader, TraceReader, TraceSource,
    TraceWriter,
};
use flash_core::{Event, KeyCode, KeyEvent, Modifiers, Text, Timestamp};
use flash_term::{Renderer, Strategy};

const REPEATS: usize = 100;

/// The 20-event pattern: type, delete, move, newline, add a cursor.
fn pattern() -> Vec<Event> {
    let key = |code, modifiers| Event::Key(KeyEvent::new(code, modifiers));
    let plain = |code| key(code, Modifiers::NONE);
    let mut v: Vec<Event> = (0..8).map(|_| plain(KeyCode::Char('x'))).collect();
    v.extend([
        plain(KeyCode::Backspace),
        plain(KeyCode::Backspace),
        plain(KeyCode::Right),
        plain(KeyCode::Left),
        plain(KeyCode::Down),
        plain(KeyCode::Down),
        plain(KeyCode::Up),
        key(KeyCode::Right, Modifiers::CTRL),
        plain(KeyCode::End),
        plain(KeyCode::Home),
        plain(KeyCode::Enter),
        key(KeyCode::Down, Modifiers::ALT),
    ]);
    v
}

/// The pattern repeated `REPEATS` times as a trace starting from the
/// middle line of `text`, written and read back so the bench drives the
/// editor from a real trace.
fn trace_for(fx: &Fixture, text: &Text, width: u16, height: u16) -> (TraceHeader, Vec<TraceEntry>) {
    let middle = text.line_start(text.line_count() / 2).unwrap();
    let header = TraceHeader {
        flash_trace: TRACE_VERSION,
        document: TraceSource::Fixture(fx.name.to_owned()),
        len: text.byte_len() as u64,
        hash: trace::content_hash(text),
        size: (width, height),
        cursor: middle as u64,
        config: None,
    };
    let events = pattern();
    let mut writer = TraceWriter::new(Vec::new(), &header).unwrap();
    for (i, event) in events
        .iter()
        .cycle()
        .take(events.len() * REPEATS)
        .enumerate()
    {
        writer
            .write(&TraceEntry {
                // 100 ms apart: typing speed, so edits group (Stage 5).
                t_ns: i as u64 * 100_000_000,
                event: event.clone(),
            })
            .unwrap();
    }
    let bytes = writer.into_inner().unwrap();
    let reader = TraceReader::new(Cursor::new(bytes), DEFAULT_MAX_LINE).unwrap();
    let header = reader.header().clone();
    let entries = reader.collect::<Result<Vec<_>, _>>().unwrap();
    (header, entries)
}

/// Per-event times, frame sizes in bytes, and cells written, with frames
/// written by `strategy` (each frame after the first is what changed).
fn run(
    fx: &Fixture,
    width: u16,
    height: u16,
    strategy: Strategy,
) -> (Vec<u64>, Vec<u64>, Vec<u64>) {
    let text = Text::from(fx.content.as_str());
    let (header, entries) = trace_for(fx, &text, width, height);
    let (mut editor, _) = trace::start(&header, text).unwrap();
    let mut renderer = Renderer::new();
    renderer.set_strategy(strategy);
    let mut sink: Vec<u8> = Vec::with_capacity(1 << 16);
    let mut samples = Vec::with_capacity(entries.len());
    let mut frame_bytes = Vec::with_capacity(entries.len());
    let mut frame_cells = Vec::with_capacity(entries.len());
    // The first frame (whole) is not an event's.
    renderer.render(&editor, 0, &mut sink).unwrap();
    let idle = common::idle();
    // The pattern types: enter insert mode first (untimed), so the run
    // measures what Stage 6's did.
    editor.handle_at(
        &flash_core::Event::Key(KeyEvent::plain(KeyCode::Char('i'))),
        Timestamp::ZERO,
    );
    for entry in &entries {
        sink.clear();
        if let Some(pause) = idle {
            std::thread::sleep(pause);
        }
        let start = Instant::now();
        editor.handle_at(&entry.event, Timestamp::from_nanos(entry.t_ns));
        renderer.render(&editor, 0, &mut sink).unwrap();
        sink.flush().unwrap();
        samples.push(start.elapsed().as_nanos() as u64);
        frame_bytes.push(sink.len() as u64);
        frame_cells.push(renderer.stats().cells as u64);
        black_box(&sink);
    }
    (samples, frame_bytes, frame_cells)
}

/// The Stage 7 review's highlight case: 24 lines of 70,000 `a` on an
/// 80×24 screen, every character matching `.`. Times per frame for a frame
/// where nothing changed, and per event of the pattern (in insert mode,
/// on the middle line), with the matches highlighted.
fn highlight_case(json: &mut Option<std::fs::File>, idle: &str, highlight: bool) {
    let content = format!("{}\n", "a".repeat(70_000)).repeat(24);
    let mut editor = flash_core::Editor::new(80, 24);
    let doc = editor.open(Text::from(content.as_str()), None);
    editor.open_view(doc).unwrap();
    let mut t = 0u64;
    let mut key = |editor: &mut flash_core::Editor, code| {
        t += 100_000_000;
        editor.handle_at(&Event::Key(KeyEvent::plain(code)), Timestamp::from_nanos(t));
    };
    for c in "12j/.".chars() {
        key(&mut editor, KeyCode::Char(c));
    }
    key(&mut editor, KeyCode::Enter);
    if !highlight {
        editor.run_named(
            "search-clear",
            &flash_core::Context {
                view: None,
                count: None,
                arg: None,
            },
        );
    }
    assert_eq!(editor.search_highlight().is_some(), highlight);
    let mut renderer = Renderer::new();
    let mut sink: Vec<u8> = Vec::with_capacity(1 << 16);
    renderer.render(&editor, 0, &mut sink).unwrap();
    let mut unchanged = Vec::with_capacity(2000);
    for _ in 0..2000 {
        sink.clear();
        let start = Instant::now();
        renderer.render(&editor, 0, &mut sink).unwrap();
        unchanged.push(start.elapsed().as_nanos() as u64);
        black_box(&sink);
    }
    key(&mut editor, KeyCode::Char('i'));
    let mut events = Vec::with_capacity(REPEATS * 20);
    for _ in 0..REPEATS {
        for event in pattern() {
            t += 100_000_000;
            sink.clear();
            let start = Instant::now();
            editor.handle_at(&event, Timestamp::from_nanos(t));
            renderer.render(&editor, 0, &mut sink).unwrap();
            events.push(start.elapsed().as_nanos() as u64);
            black_box(&sink);
        }
    }
    let (frame_op, event_op) = if highlight {
        ("highlight unchanged frame", "highlight event")
    } else {
        ("no-highlight unchanged frame", "no-highlight event")
    };
    for (op, times) in [(frame_op, unchanged), (event_op, events)] {
        let s = summarize(&times).expect("non-empty");
        println!(
            "{:<10} {:<9} {:<6} {:>8} {:>8} {:>8} {:>10}  ({op})",
            "long-a", "80x24", "cells", s.p50, s.p95, s.p99, s.max
        );
        if let Some(f) = json.as_mut() {
            let fields = format!(
                r#""fixture":"long-a 24x70000","viewport":"80x24","op":"{op}","strategy":"cells","pattern":"."{idle}"#
            );
            writeln!(f, "{}", s.to_json(&fields)).unwrap();
        }
    }
}

/// Stage 7c review R2: one 100,000-byte line, the cursor at its end,
/// shown alone and in two side-by-side views of the same document;
/// characters typed at the end, each key's event plus frame timed.
fn split_long_line_case(json: &mut Option<std::fs::File>, idle: &str, split: bool) {
    let content = "x".repeat(100_000);
    let mut editor = flash_core::Editor::new(80, 24);
    let doc = editor.open(Text::from(content.as_str()), None);
    editor.open_view(doc).unwrap();
    let mut t = 0u64;
    let mut key = |editor: &mut flash_core::Editor, code| {
        t += 100_000_000;
        editor.handle_at(&Event::Key(KeyEvent::plain(code)), Timestamp::from_nanos(t));
    };
    // `A`: insert at the end of the line.
    key(&mut editor, KeyCode::Char('A'));
    if split {
        editor.run_named(
            "vsplit",
            &flash_core::Context {
                view: None,
                count: None,
                arg: None,
            },
        );
        assert_eq!(editor.tiles().len(), 2);
    }
    let mut renderer = Renderer::new();
    let mut sink: Vec<u8> = Vec::with_capacity(1 << 16);
    renderer.render(&editor, 0, &mut sink).unwrap();
    let mut events = Vec::with_capacity(REPEATS * 20);
    for i in 0..REPEATS * 20 {
        sink.clear();
        let start = Instant::now();
        key(
            &mut editor,
            KeyCode::Char(char::from(b'a' + (i % 26) as u8)),
        );
        renderer.render(&editor, 0, &mut sink).unwrap();
        events.push(start.elapsed().as_nanos() as u64);
        black_box(&sink);
    }
    let op = if split {
        "type at end, two views"
    } else {
        "type at end, one view"
    };
    let s = summarize(&events).expect("non-empty");
    println!(
        "{:<10} {:<9} {:<6} {:>8} {:>8} {:>8} {:>10}  ({op})",
        "long-x", "80x24", "cells", s.p50, s.p95, s.p99, s.max
    );
    if let Some(f) = json.as_mut() {
        let fields = format!(
            r#""fixture":"one line 100000 x","viewport":"80x24","op":"{op}","strategy":"cells"{idle}"#
        );
        writeln!(f, "{}", s.to_json(&fields)).unwrap();
    }
}

/// Stage 8: the `medium` fixture (1 MB) at 80×24 with `n` decorated
/// markers spread over its lines (several on the screen), the key pattern
/// typed in insert mode in the middle; each key's event plus frame.
fn markers_case(json: &mut Option<std::fs::File>, idle: &str, n: usize) {
    use flash_core::marker::MarkerSpec;
    let fx = common::medium();
    let mut editor = flash_core::Editor::new(80, 24);
    let doc = editor.open(Text::from(fx.content.as_str()), None);
    let view = editor.open_view(doc).unwrap();
    let ns = editor
        .register_namespace("bench", flash_core::Owner::CONFIG)
        .unwrap();
    let decoration = Some(editor.scope("ui.search"));
    let text = editor.document(doc).unwrap().text().snapshot();
    let lines = text.line_count();
    let specs = (0..n).map(|i| {
        let r = text.line_range(i * lines / n).unwrap();
        MarkerSpec {
            decoration,
            ..MarkerSpec::new(r.start, r.end, ns, flash_core::Owner::CONFIG)
        }
    });
    editor.add_markers(doc, specs).unwrap();
    let middle = text.line_start(lines / 2).unwrap();
    editor
        .set_selection(view, flash_core::Selection::point(middle))
        .unwrap();
    let mut t = 0u64;
    editor.handle_at(
        &Event::Key(KeyEvent::plain(KeyCode::Char('i'))),
        Timestamp::from_nanos(t),
    );
    let mut renderer = Renderer::new();
    let mut sink: Vec<u8> = Vec::with_capacity(1 << 16);
    renderer.render(&editor, 0, &mut sink).unwrap();
    let mut events = Vec::with_capacity(REPEATS * 20);
    for _ in 0..REPEATS {
        for event in pattern() {
            t += 100_000_000;
            sink.clear();
            let start = Instant::now();
            editor.handle_at(&event, Timestamp::from_nanos(t));
            renderer.render(&editor, 0, &mut sink).unwrap();
            events.push(start.elapsed().as_nanos() as u64);
            black_box(&sink);
        }
    }
    let op = format!("key pattern, {n} markers");
    let s = summarize(&events).expect("non-empty");
    println!(
        "{:<10} {:<9} {:<6} {:>8} {:>8} {:>8} {:>10}  ({op})",
        "medium", "80x24", "cells", s.p50, s.p95, s.p99, s.max
    );
    if let Some(f) = json.as_mut() {
        let fields = format!(
            r#""fixture":"medium","viewport":"80x24","op":"{op}","strategy":"cells","markers":{n}{idle}"#
        );
        writeln!(f, "{}", s.to_json(&fields)).unwrap();
    }
}

fn main() {
    // `cargo bench` passes `--bench`; ignore arguments.
    let fixtures = [
        common::small(),
        common::medium(),
        common::one_line(),
        common::unicode(),
    ];
    println!(
        "{:<10} {:<9} {:<6} {:>8} {:>8} {:>8} {:>10} {:>7} {:>7} {:>7} {:>7}",
        "fixture",
        "viewport",
        "write",
        "p50 ns",
        "p95 ns",
        "p99 ns",
        "max ns",
        "p50 B",
        "p99 B",
        "p50 c",
        "p99 c"
    );
    let idle = common::idle_json();
    let mut json = std::env::var_os("FLASH_BENCH_JSON")
        .map(|p| std::fs::File::create(p).expect("create JSON output"));
    for fx in &fixtures {
        for (w, h) in [(80, 24), (200, 60)] {
            for (name, strategy) in [
                ("full", Strategy::Full),
                ("rows", Strategy::Rows),
                ("cells", Strategy::Cells),
            ] {
                let (times, bytes, cells) = run(fx, w, h, strategy);
                let s = summarize(&times).expect("trace is non-empty");
                let b = summarize(&bytes).expect("trace is non-empty");
                let c = summarize(&cells).expect("trace is non-empty");
                let viewport = format!("{w}x{h}");
                println!(
                    "{:<10} {:<9} {:<6} {:>8} {:>8} {:>8} {:>10} {:>7} {:>7} {:>7} {:>7}",
                    fx.name, viewport, name, s.p50, s.p95, s.p99, s.max, b.p50, b.p99, c.p50, c.p99
                );
                if let Some(f) = json.as_mut() {
                    let fields = format!(
                        r#""fixture":"{}","viewport":"{viewport}","op":"skeleton event","strategy":"{name}"{idle}"#,
                        fx.name
                    );
                    let mut line = s.to_json(&fields);
                    line.pop();
                    line.push_str(&format!(
                    r#","frame_bytes":{{"p50":{},"p99":{},"max":{}}},"frame_cells":{{"p50":{},"p99":{},"max":{}}}}}"#,
                    b.p50, b.p99, b.max, c.p50, c.p99, c.max
                ));
                    writeln!(f, "{line}").unwrap();
                }
            }
        }
    }
    highlight_case(&mut json, &idle, true);
    highlight_case(&mut json, &idle, false);
    split_long_line_case(&mut json, &idle, false);
    split_long_line_case(&mut json, &idle, true);
    for n in [0, 1_000, 10_000, 100_000] {
        markers_case(&mut json, &idle, n);
    }
}
