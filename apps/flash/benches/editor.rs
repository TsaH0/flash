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
use flash_core::{Editor, Event, KeyCode, KeyEvent, Modifiers, Owner, Text, Timestamp};
use flash_term::{Renderer, Strategy};

const REPEATS: usize = 100;

/// Keep the historical trace workload without restoring the removed default key.
fn bind_pattern(editor: &mut Editor, options: &str) {
    let errors = editor.apply_config(
        Owner::CONFIG,
        "editor benchmark",
        &format!("{options}\n[keys.insert]\n\"A-down\" = \"add-cursor-below\"\n"),
    );
    assert!(errors.is_empty(), "benchmark config: {errors:?}");
}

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
        init: None,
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
    bind_pattern(&mut editor, "");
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
    let mut editor = Editor::new(80, 24);
    bind_pattern(&mut editor, "");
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
    bind_pattern(&mut editor, "");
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

/// Stage 13a-1's panel case: the key pattern in a tile of the medium
/// fixture on a 120×40 screen, with or without an unfocused float of
/// three 200-line panes (the explorer's 22% / 33% / rest) over it, so
/// each frame draws the frame, its hairlines and its panes.
fn panel_case(json: &mut Option<std::fs::File>, idle: &str, float: bool) {
    let fx = common::medium();
    let mut editor = Editor::new(120, 40);
    bind_pattern(&mut editor, "");
    let doc = editor.open(Text::from(fx.content.as_str()), None);
    let view = editor.open_view(doc).unwrap();
    let text = editor.document(doc).unwrap().text().snapshot();
    let middle = text.line_start(text.line_count() / 2).unwrap();
    editor
        .set_selection(view, flash_core::Selection::point(middle))
        .unwrap();
    if float {
        let owner = editor.new_owner("bench").unwrap();
        let list: String = (0..200).map(|i| format!("entry-{i:03}.rs\n")).collect();
        let widths = [
            Some(flash_core::Size::Percent(22)),
            Some(flash_core::Size::Percent(33)),
            None,
        ];
        let panes = widths
            .iter()
            .enumerate()
            .map(|(i, &width)| flash_core::PaneSpec {
                doc: editor
                    .open_scratch(
                        owner,
                        flash_core::ScratchSpec {
                            name: format!("pane-{i}"),
                            text: Text::from(list.as_str()),
                            language: None,
                            read_only: true,
                            listed: false,
                        },
                    )
                    .unwrap(),
                width,
                primary: i == 1,
            })
            .collect();
        editor
            .open_panel(
                owner,
                flash_core::PanelSpec {
                    kind: flash_core::PanelKind::Float { collapse_below: 85 },
                    title: "Explorer".into(),
                    header: "~/src".into(),
                    footer: "[q] Close".into(),
                    panes,
                },
                None,
            )
            .unwrap();
    }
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
    let op = if float {
        "key pattern, a float open"
    } else {
        "key pattern, no panel"
    };
    let s = summarize(&events).expect("non-empty");
    println!(
        "{:<10} {:<9} {:<6} {:>8} {:>8} {:>8} {:>10}  ({op})",
        "medium", "120x40", "cells", s.p50, s.p95, s.p99, s.max
    );
    if let Some(f) = json.as_mut() {
        let fields = format!(
            r#""fixture":"medium","viewport":"120x40","op":"{op}","strategy":"cells","float":{float}{idle}"#
        );
        writeln!(f, "{}", s.to_json(&fields)).unwrap();
    }
}

/// Resident memory of this process, in KiB (Linux `/proc`; 0 elsewhere).
fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

/// How the Stage 9 cases parse.
#[derive(Clone, Copy, PartialEq)]
enum SyntaxMode {
    /// No languages registered.
    Off,
    /// The defaults (`syntax-max-bytes` 8 MiB).
    Default,
    /// The size cap lifted (PLAN Stage 9 stress: edit while `large`
    /// reparses).
    Uncapped,
}

/// This repository's Rust sources concatenated: real code, for parse
/// time and tree size (the generated fixtures are token soup, which
/// Tree-sitter's error recovery makes far slower to parse).
fn rust_sources() -> Fixture {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    let mut dirs = vec![root.join("crates"), root.join("apps")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() && !path.ends_with("target") && !path.ends_with("fuzz") {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    let content = files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .collect::<String>();
    Fixture {
        name: "rust-src",
        content,
    }
}

/// Stage 9: `fx` opened as a Rust file at 80×24 with the syntax worker
/// running, the key pattern typed in insert mode in the middle from the
/// moment the file opens (so the first keys land while the first parse
/// runs), then again once a result is in (keys while incremental
/// reparses run). Each key's event, request routing, installing what
/// arrived, and frame are timed; also the time to the first result, the
/// time from the last key to its result, and the process RSS growth.
fn syntax_case(json: &mut Option<std::fs::File>, idle: &str, fx: &Fixture, mode: SyntaxMode) {
    use flash_core::Request;
    let rss_before = rss_kib();
    let mut editor = flash_core::Editor::new(80, 24);
    if mode != SyntaxMode::Off {
        for info in flash_syntax::languages() {
            editor
                .register_language(info, flash_core::Owner::BUILTIN)
                .expect("the built-in owner is never retired");
        }
    }
    let options = if mode == SyntaxMode::Uncapped {
        "[options]\n\"syntax-max-bytes\" = 1000000000000\n"
    } else {
        ""
    };
    bind_pattern(&mut editor, options);
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = flash_syntax::SyntaxWorker::spawn(move |done| tx.send(done).is_ok()).unwrap();
    let opened = Instant::now();
    let doc = editor.open(Text::from(fx.content.as_str()), Some("bench.rs".into()));
    let parsed = editor.document(doc).is_some_and(|d| d.is_highlighted());
    let view = editor.open_view(doc).unwrap();
    let text = editor.document(doc).unwrap().text().snapshot();
    let middle = text.line_start(text.line_count() / 2).unwrap();
    editor
        .set_selection(view, flash_core::Selection::point(middle))
        .unwrap();
    // Installed results' revisions.
    let mut installed: Vec<flash_core::Revision> = Vec::new();
    let route = |editor: &mut flash_core::Editor, installed: &mut Vec<flash_core::Revision>| {
        for r in editor.take_requests() {
            match r {
                Request::Syntax(job) => worker.submit(job),
                Request::SyntaxClose(d) => worker.close(d),
                _ => {}
            }
        }
        while let Ok(done) = rx.try_recv() {
            let revision = done.revision;
            if editor.syntax_done(done).syntax {
                installed.push(revision);
            }
        }
    };
    let mut t = 0u64;
    editor.handle_at(
        &Event::Key(KeyEvent::plain(KeyCode::Char('i'))),
        Timestamp::from_nanos(t),
    );
    route(&mut editor, &mut installed);
    let mut renderer = Renderer::new();
    let mut sink: Vec<u8> = Vec::with_capacity(1 << 16);
    renderer.render(&editor, 0, &mut sink).unwrap();
    let idle_pause = common::idle();
    // Phase 1 from the open; phase 2 after the first result.
    let mut phases: [Vec<u64>; 2] = [Vec::new(), Vec::new()];
    // Per phase: the event, routing requests and results, the frame.
    let mut parts: [[Vec<u64>; 3]; 2] = Default::default();
    let mut first_result = None;
    let mut catch_up = None;
    for (phase, (events, parts)) in phases.iter_mut().zip(parts.iter_mut()).enumerate() {
        if phase == 1 && parsed {
            while installed.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(5));
                route(&mut editor, &mut installed);
            }
        }
        for _ in 0..REPEATS {
            for event in pattern() {
                t += 100_000_000;
                sink.clear();
                if let Some(pause) = idle_pause {
                    std::thread::sleep(pause);
                }
                let start = Instant::now();
                editor.handle_at(&event, Timestamp::from_nanos(t));
                let handled = Instant::now();
                route(&mut editor, &mut installed);
                let routed = Instant::now();
                renderer.render(&editor, 0, &mut sink).unwrap();
                let end = Instant::now();
                events.push((end - start).as_nanos() as u64);
                parts[0].push((handled - start).as_nanos() as u64);
                parts[1].push((routed - handled).as_nanos() as u64);
                parts[2].push((end - routed).as_nanos() as u64);
                black_box(&sink);
                if first_result.is_none() && !installed.is_empty() {
                    first_result = Some(opened.elapsed());
                }
            }
        }
        if phase == 0 && parsed {
            while installed.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(5));
                route(&mut editor, &mut installed);
            }
            first_result.get_or_insert(opened.elapsed());
        }
        if phase == 1 && parsed {
            // From the last key to the result for its revision.
            let last = editor.document(doc).unwrap().revision();
            let waiting = Instant::now();
            while installed.last() != Some(&last) {
                std::thread::sleep(std::time::Duration::from_millis(1));
                route(&mut editor, &mut installed);
            }
            catch_up = Some(waiting.elapsed());
        }
    }
    let rss_after = rss_kib();
    let mode_name = match mode {
        SyntaxMode::Off => "no syntax",
        SyntaxMode::Default => "syntax, default cap",
        SyntaxMode::Uncapped => "syntax, no cap",
    };
    let first_ms = first_result.map_or(0, |d| d.as_millis());
    let catch_up_ms = catch_up.map_or(0, |d| d.as_millis());
    let rss_mib = rss_after.saturating_sub(rss_before) / 1024;
    for (phase, events) in phases.iter().enumerate() {
        let Some(s) = summarize(events) else {
            continue;
        };
        // Phase 2 also runs unparsed: same cursors and history, no
        // highlights (the like-for-like baseline).
        let when = if phase == 0 {
            "from open"
        } else {
            "after first result (2nd run)"
        };
        let op = format!("key pattern {when}, {mode_name}");
        let part = |i: usize| summarize(&parts[phase][i]).map_or((0, 0), |p| (p.p50, p.p99));
        let (event, route_ns, frame) = (part(0), part(1), part(2));
        println!(
            "           p50/p99 ns: event {}/{}, requests and results {}/{}, frame {}/{}",
            event.0, event.1, route_ns.0, route_ns.1, frame.0, frame.1
        );
        println!(
            "{:<10} {:<9} {:<6} {:>8} {:>8} {:>8} {:>10}  ({op}; parsed {parsed}, first result {first_ms} ms, \
             catch-up {catch_up_ms} ms, {} results, RSS +{rss_mib} MiB)",
            fx.name,
            "80x24",
            "cells",
            s.p50,
            s.p95,
            s.p99,
            s.max,
            installed.len()
        );
        if let Some(f) = json.as_mut() {
            let fields = format!(
                r#""fixture":"{}","viewport":"80x24","op":"{op}","strategy":"cells","parsed":{parsed},"event_p50":{},"event_p99":{},"route_p50":{},"route_p99":{},"frame_p50":{},"frame_p99":{},"first_result_ms":{first_ms},"catch_up_ms":{catch_up_ms},"results":{},"rss_delta_mib":{rss_mib}{idle}"#,
                fx.name,
                event.0,
                event.1,
                route_ns.0,
                route_ns.1,
                frame.0,
                frame.1,
                installed.len()
            );
            writeln!(f, "{}", s.to_json(&fields)).unwrap();
        }
    }
}

/// The Stage 9 cases: real code and the generated fixtures, with and
/// without the worker; `large` also uncapped (the stress case).
fn syntax_cases(json: &mut Option<std::fs::File>, idle: &str, with_large: bool) {
    for fx in [rust_sources(), common::medium()] {
        syntax_case(json, idle, &fx, SyntaxMode::Off);
        syntax_case(json, idle, &fx, SyntaxMode::Default);
    }
    if with_large {
        let large = common::large();
        syntax_case(json, idle, &large, SyntaxMode::Off);
        syntax_case(json, idle, &large, SyntaxMode::Default);
        syntax_case(json, idle, &large, SyntaxMode::Uncapped);
    }
}

fn main() {
    // `cargo bench` passes `--bench`; ignore arguments.
    let idle = common::idle_json();
    let mut json = std::env::var_os("FLASH_BENCH_JSON")
        .map(|p| std::fs::File::create(p).expect("create JSON output"));
    // `FLASH_BENCH_ONLY=syntax`: only the Stage 9 cases.
    // `FLASH_BENCH_ONLY=syntax-src`: only real code (quick).
    if std::env::var("FLASH_BENCH_ONLY").is_ok_and(|v| v == "syntax-src") {
        let fx = rust_sources();
        syntax_case(&mut json, &idle, &fx, SyntaxMode::Off);
        syntax_case(&mut json, &idle, &fx, SyntaxMode::Default);
        return;
    }
    // `FLASH_BENCH_ONLY=frontend`: only Flash's emitter against ratatui's.
    if std::env::var("FLASH_BENCH_ONLY").is_ok_and(|v| v == "frontend") {
        frontend_cases();
        return;
    }
    // `FLASH_BENCH_ONLY=panels`: only Stage 13a-1's panel case.
    if std::env::var("FLASH_BENCH_ONLY").is_ok_and(|v| v == "panels") {
        panel_case(&mut json, &idle, false);
        panel_case(&mut json, &idle, true);
        return;
    }
    if std::env::var("FLASH_BENCH_ONLY").is_ok_and(|v| v == "syntax") {
        syntax_cases(&mut json, &idle, true);
        return;
    }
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
    for fx in &fixtures {
        for (w, h) in [(80, 24), (200, 60)] {
            for (name, strategy) in [
                ("full", Strategy::Full),
                ("rows", Strategy::Rows),
                ("cells", Strategy::Cells),
                ("ratatui", Strategy::Ratatui),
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
    panel_case(&mut json, &idle, false);
    panel_case(&mut json, &idle, true);
    syntax_cases(&mut json, &idle, false);
}

/// What a frontend case does to the editor between frames.
#[derive(Clone, Copy)]
enum Workload {
    /// The key pattern, in insert mode on the middle line.
    Type,
    /// Pages down and back up in normal mode: every frame a new screen.
    Scroll,
}

/// Flash's emitter (`Strategy::Cells`) against ratatui's buffer diff and
/// crossterm backend (`Strategy::Ratatui`) on the same frames: per event,
/// the time to compose the grid alone (what both share), each strategy's
/// whole frame (compose + write), and the bytes each writes. The three
/// renderers run in a rotating order so none always meets the views'
/// layout caches cold.
fn frontend_cases() {
    let rust = rust_sources();
    let cases: [(&Fixture, Workload, &str, bool); 6] = [
        (&common::medium(), Workload::Type, "type", false),
        (&common::medium(), Workload::Scroll, "scroll", false),
        (&common::unicode(), Workload::Type, "type", false),
        (&common::unicode(), Workload::Scroll, "scroll", false),
        (&rust, Workload::Type, "type+hl", true),
        (&rust, Workload::Scroll, "scroll+hl", true),
    ];
    println!(
        "{:<9} {:<8} {:<10} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>8} {:>8} {:>8} {:>8}",
        "fixture",
        "viewport",
        "workload",
        "compose50",
        "flash50",
        "tui50",
        "compose99",
        "flash99",
        "tui99",
        "flashB50",
        "tuiB50",
        "flashB99",
        "tuiB99",
    );
    for (fx, workload, name, syntax) in cases {
        for (w, h) in [(80u16, 24u16), (200, 60)] {
            let [compose, flash, tui, flash_bytes, tui_bytes] =
                frontend_run(fx, w, h, workload, syntax);
            let s = |v: &[u64]| summarize(v).expect("events");
            let (c, f, t, fb, tb) = (
                s(&compose),
                s(&flash),
                s(&tui),
                s(&flash_bytes),
                s(&tui_bytes),
            );
            println!(
                "{:<9} {:<8} {:<10} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>8} {:>8} {:>8} {:>8}",
                fx.name,
                format!("{w}x{h}"),
                name,
                c.p50,
                f.p50,
                t.p50,
                c.p99,
                f.p99,
                t.p99,
                fb.p50,
                tb.p50,
                fb.p99,
                tb.p99
            );
        }
    }
}

fn frontend_run(
    fx: &Fixture,
    width: u16,
    height: u16,
    workload: Workload,
    syntax: bool,
) -> [Vec<u64>; 5] {
    use flash_core::Request;
    let mut editor = Editor::new(width, height);
    if syntax {
        for info in flash_syntax::languages() {
            editor
                .register_language(info, Owner::BUILTIN)
                .expect("the built-in owner is never retired");
        }
    }
    bind_pattern(&mut editor, "");
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = flash_syntax::SyntaxWorker::spawn(move |done| tx.send(done).is_ok()).unwrap();
    let doc = editor.open(Text::from(fx.content.as_str()), Some("bench.rs".into()));
    let view = editor.open_view(doc).unwrap();
    let text = editor.document(doc).unwrap().text().snapshot();
    let middle = text.line_start(text.line_count() / 2).unwrap();
    editor
        .set_selection(view, flash_core::Selection::point(middle))
        .unwrap();
    // Requests go to the worker; results are installed (waiting for the
    // first, so highlighted cases are highlighted from the start).
    let route = |editor: &mut Editor, wait: bool| {
        for r in editor.take_requests() {
            match r {
                Request::Syntax(job) => worker.submit(job),
                Request::SyntaxClose(d) => worker.close(d),
                _ => {}
            }
        }
        let mut got = false;
        while let Ok(done) = if wait && !got {
            rx.recv_timeout(std::time::Duration::from_secs(30))
                .map_err(|_| std::sync::mpsc::TryRecvError::Empty)
        } else {
            rx.try_recv()
        } {
            editor.syntax_done(done);
            got = true;
        }
    };
    route(&mut editor, syntax);
    let mut t = 0u64;
    let events: Vec<Event> = match workload {
        Workload::Type => {
            editor.handle_at(
                &Event::Key(KeyEvent::plain(KeyCode::Char('i'))),
                Timestamp::ZERO,
            );
            pattern()
                .into_iter()
                .cycle()
                .take(pattern().len() * REPEATS)
                .collect()
        }
        Workload::Scroll => {
            let page = |code| Event::Key(KeyEvent::plain(code));
            let mut v = Vec::new();
            for _ in 0..REPEATS / 4 {
                v.extend(std::iter::repeat_n(page(KeyCode::PageDown), 10));
                v.extend(std::iter::repeat_n(page(KeyCode::PageUp), 10));
            }
            v
        }
    };
    let mut renderers = [Renderer::new(), Renderer::new(), Renderer::new()];
    renderers[1].set_strategy(Strategy::Cells);
    renderers[2].set_strategy(Strategy::Ratatui);
    let mut sink: Vec<u8> = Vec::with_capacity(1 << 16);
    for r in &mut renderers[1..] {
        r.render(&editor, 0, &mut sink).unwrap();
    }
    renderers[0].compose_grid(&editor, 0, false);
    let mut out: [Vec<u64>; 5] = Default::default();
    for (i, event) in events.iter().enumerate() {
        t += 100_000_000;
        editor.handle_at(event, Timestamp::from_nanos(t));
        route(&mut editor, false);
        for k in 0..3 {
            let which = (i + k) % 3;
            let r = &mut renderers[which];
            sink.clear();
            let start = Instant::now();
            if which == 0 {
                black_box(r.compose_grid(&editor, 0, false));
            } else {
                r.render(&editor, 0, &mut sink).unwrap();
                black_box(&sink);
            }
            out[which].push(start.elapsed().as_nanos() as u64);
            if which > 0 {
                out[which + 2].push(sink.len() as u64);
            }
        }
    }
    out
}
