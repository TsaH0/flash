//! `--replay`: runs a recorded trace without a terminal and prints its latency.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Instant;

use flash_app::latency::{Frame, MAX_SAMPLES, Stages, Timing};
use flash_app::plugins::Plugins;
use flash_app::requests;
use flash_app::requests::Settings;
use flash_app::wasm_plugins::WasmPlugins;
use flash_core::trace::{DEFAULT_MAX_LINE, TraceReader, TraceSource};
use flash_core::{Text, Timestamp, file, trace};
use flash_term::Renderer;

use super::session::nanos;
use super::strategy_from_env;

/// Replays a trace headless: every event through the editor at its
/// recorded time, each frame rendered into a memory sink; prints one JSON
/// latency summary line. Searches and plugin requests run synchronously;
/// every other request is dropped: a replay touches no file but the
/// plugins' and never the terminal. Keys mean what a config and the init
/// script's plugins bind them to: `config` (or the default keymap) and
/// `init` (or none) are applied, and a mismatch with the recorded config
/// or init script is reported on stderr.
pub(super) fn replay(
    trace_path: &Path,
    config: Option<PathBuf>,
    init: Option<&Path>,
) -> Result<(), String> {
    let file = File::open(trace_path).map_err(|e| format!("{}: {e}", trace_path.display()))?;
    let at = |e: trace::TraceError| format!("{}: {e}", trace_path.display());
    let mut reader = TraceReader::new(BufReader::new(file), DEFAULT_MAX_LINE).map_err(at)?;
    let text = match &reader.header().document {
        TraceSource::Path(p) => {
            file::load(Path::new(p))
                .map_err(|e| format!("{p}: {e}"))?
                .text
        }
        TraceSource::Fixture(name) if name == "empty" => Text::default(),
        TraceSource::Fixture(name) => {
            return Err(format!(
                "{}: fixture trace ({name}); fixture traces replay in benches only",
                trace_path.display()
            ));
        }
    };
    let (mut editor, _) = trace::start_minimal(reader.header(), text).map_err(at)?;
    let settings = Settings {
        config,
        tab_width: None,
        init: None,
    };
    flash_app::bundled::register(&mut editor);
    let (_, hash) = requests::load_config(&mut editor, &settings);
    // Before the config's errors are looked at: its keys may name their
    // commands.
    let mut wasm_plugins = WasmPlugins::default();
    wasm_plugins.boot(&mut editor);
    if !editor.config_errors().is_empty() || hash != reader.header().config {
        let recorded = reader
            .header()
            .config
            .map_or("none".to_owned(), |h| format!("{h:x}"));
        let given = hash.map_or("none".to_owned(), |h| format!("{h:x}"));
        warn!(
            "flash: warning: the trace was recorded with config {recorded}, replaying with {given}{}",
            if editor.config_errors().is_empty() {
                ""
            } else {
                " (with skipped entries)"
            }
        );
    }
    // The init script given, as the session ran it: its plugin requests are
    // served here, synchronously.
    let mut plugins = Plugins::default();
    // Bundled plugins' editable copies.
    plugins.set_plugin_dir(flash_app::plugins::plugin_dir());
    plugins.load_init(&mut editor, init);
    plugins.serve_startup(&mut editor);
    let given = plugins.fingerprint();
    if given != reader.header().init {
        let show = |h: Option<u64>| h.map_or("none".to_owned(), |h| format!("{h:x}"));
        warn!(
            "flash: warning: the trace was recorded with init {}, replaying with {}",
            show(reader.header().init),
            show(given)
        );
    }
    let mut renderer = Renderer::new();
    renderer.set_strategy(strategy_from_env());
    let mut sink: Vec<u8> = Vec::with_capacity(1 << 16);
    let mut stages = Stages::new(MAX_SAMPLES);
    for entry in &mut reader {
        let entry = entry.map_err(at)?;
        sink.clear();
        let t0 = Instant::now();
        let mut fx = editor.handle_at(&entry.event, Timestamp::from_nanos(entry.t_ns));
        if fx.resize {
            // As the interactive loop does after a resize.
            renderer.invalidate();
        }
        // Searches, picker matches and plugin requests run here,
        // synchronously, until none is owed, so the replay is exact; every
        // other request is dropped (a plugin request that queues another is
        // served in the same event).
        fx = fx.or(flash_app::replay::serve(
            &mut editor,
            &wasm_plugins,
            &mut plugins,
        ));
        let t1 = Instant::now();
        let (mut layout, mut flush, mut bytes, mut cells) = (0, 0, 0, 0);
        if fx.needs_redraw() {
            let frame = renderer.frame(&editor, 0);
            let t2 = Instant::now();
            bytes = frame.len() as u64;
            sink.extend_from_slice(frame);
            cells = renderer.stats().cells as u64;
            layout = nanos(t2 - t1);
            flush = nanos(t2.elapsed());
        }
        stages.push(Timing {
            total: nanos(t0.elapsed()),
            queue: 0,
            command: nanos(t1 - t0),
            commit: if fx.text { editor.last_commit_ns() } else { 0 },
        });
        if fx.needs_redraw() {
            stages.push_frame(Frame {
                layout,
                flush,
                bytes,
                cells,
                // Not measured: the replay's request handling is inside
                // `command` (its searches run there), so these are left
                // out of its log rather than reported as zero.
                requests: None,
                take: None,
                keys: 1,
            });
        }
    }
    match stages.to_json(r#""source":"replay""#) {
        Some(line) => println!("{line}"),
        None => println!(r#"{{"source":"replay","events":0}}"#),
    }
    Ok(())
}
