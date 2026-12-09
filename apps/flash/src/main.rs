//! `flash [--tab-width N] [file]`: the terminal editor. `flash --replay
//! <trace>`: replays a recorded session without a terminal and prints its
//! latency.
//!
//! Keys (temporary until Stage 7; see `flash_core::editor::keys`): type to
//! insert; arrows, Ctrl+arrows, Home/End, PageUp/PageDown move (Shift
//! extends); Alt+Up/Down add a cursor; Esc keeps one; Alt+Z undo, Alt+Y
//! redo; Ctrl+C/X/V copy, cut, paste; Ctrl+S save, Ctrl+O open, Ctrl+W
//! close, Ctrl+PageUp/PageDown switch views; Ctrl+Z suspend; Ctrl+Q quit.
//!
//! Main loop (PLAN 2.8): the loop blocks in one `poll` over the terminal
//! and a wake pipe (DECISIONS 045); the signal, search, I/O and shell
//! runner threads send down one channel and wake it. It takes one
//! message, drains what is already queued (up to a time budget), carries
//! out the editor's requests, then renders once.
//!
//! Environment:
//! - `FLASH_INPUT=thread`: read keys on an input thread that sends them
//!   down the channel instead (the Stage 6 design).
//! - `FLASH_RENDER=full|rows|cells`: how frames are written (default
//!   `cells`, DECISIONS 044).
//! - `FLASH_LATENCY_LOG=<file>`: on exit, append one JSON line with the
//!   per-event latency (event read → frame flushed) and its stages (frame
//!   stages per frame), over the most recent `MAX_SAMPLES` events, then
//!   the language servers' answer times and the runner's counts
//!   (`"source":"run"`, Stage 11c-1). Without it no per-event history is
//!   kept.
//! - `--init <file>`: the Luau init script (default
//!   `$XDG_CONFIG_HOME/flash/init.luau`, else `~/.config/flash/init.luau`),
//!   run after the config and the first document as plugin `init`; it
//!   loads other plugins with `ed:load_plugin` (Stage 12c, DECISIONS 141).
//!   A script that fails is reported on the status line, and editing goes
//!   on. While a plugin is loaded, its VM runs one incremental collection
//!   step after each frame is written (DECISIONS 144).
//! - `FLASH_TRACE=<file>`: record the session's input as a trace
//!   (`flash_core::trace`), replayable with `--replay`. The trace contains
//!   everything typed or pasted; the document is referenced by path,
//!   length, and hash, not copied.

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::env;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, IsTerminal, Write};
use std::num::NonZeroU8;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event as ct;
use crossterm::terminal;
use flash_app::io::{Done, Io};
use flash_app::latency::{
    Frame, LspTimes, MAX_SAMPLES, PickCounts, RunCounts, Stages, Timing, WakeCount, event_time,
};
use flash_app::picker::PickerWorker;
use flash_app::plugins::Plugins;
use flash_app::requests::{self, Outcome, Settings};
use flash_app::runner::Runner;
use flash_app::schedule::{RunSchedule, deadline_due};
use flash_app::searcher::Searcher;
use flash_app::source::{Polled, Source, Threaded, Waited, Waker};
use flash_app::wasm_plugins::WasmPlugins;
use flash_core::trace::{
    self, DEFAULT_MAX_LINE, TRACE_VERSION, TraceEntry, TraceHeader, TraceReader, TraceSource,
    TraceWriter,
};
use flash_core::{
    Document, Editor, Effects, Event, Owner, RUN_TAKE_MAX, Request, Text, Timestamp, file,
};
use flash_lsp::{Lsp, LspEvent};
use flash_syntax::SyntaxWorker;
use flash_term::{Renderer, Strategy, convert, terminal as term};
use signal_hook::consts::signal::{SIGCONT, SIGHUP, SIGINT, SIGSTOP, SIGTERM, SIGTSTP, SIGWINCH};
use signal_hook::iterator::Signals;

/// A line on standard error that never panics: after the terminal hangs
/// up, standard error may be gone, and a failed `eprintln!` panics.
macro_rules! warn {
    ($($arg:tt)*) => {{
        let _ = writeln!(io::stderr(), $($arg)*);
    }};
}

const USAGE: &str = "usage: flash [--config <file>] [--init <file>] [--tab-width N] [file]\n       \
                     flash --replay <trace> [--config <file>] [--init <file>]\n       \
                     flash --export-plugins\n       flash --help\n\n\
                     --init <file>     the Luau init script (default: init.luau beside config.toml)\n\
                     --export-plugins  write the built-in plugins to ~/.config/flash/plugins\n                  \
                     to edit (a plugin already there is kept); they run from there,\n                  \
                     and the WASM plugins' sources to ~/.config/flash/wasm-src\n                  \
                     (build one with its build.sh to replace the built-in copy)";

/// How long one batch may keep draining queued events before rendering.
const DRAIN_BUDGET: Duration = Duration::from_millis(8);

/// How long exit waits for a save still being written.
const IO_EXIT_WAIT: Duration = Duration::from_secs(30);
/// How long quitting waits for the language servers to stop (each is
/// killed a second after `exit`).
const LSP_EXIT_WAIT: Duration = Duration::from_secs(2);

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let result = match parse(&args) {
        Ok(Command::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Command::ExportPlugins) => return export_plugins(),
        Ok(Command::Replay {
            trace,
            config,
            init,
        }) => replay(&trace, config, init.as_deref()).map(|()| Exit::Quit),
        Ok(Command::Edit {
            path,
            tab_width,
            config,
            init,
        }) => run(
            path.as_deref(),
            &Settings {
                config: Settings::config_path(config),
                tab_width,
                init: flash_app::plugins::init_path(init),
            },
        ),
        Err(message) => {
            warn!("flash: {message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(Exit::Quit) => ExitCode::SUCCESS,
        Ok(Exit::Signal(sig)) => ExitCode::from(128u8.saturating_add(sig as u8)),
        Err(message) => {
            warn!("flash: {message}");
            ExitCode::FAILURE
        }
    }
}

enum Command {
    Help,
    ExportPlugins,
    Replay {
        trace: PathBuf,
        config: Option<PathBuf>,
        init: Option<PathBuf>,
    },
    Edit {
        path: Option<PathBuf>,
        tab_width: Option<NonZeroU8>,
        config: Option<PathBuf>,
        init: Option<PathBuf>,
    },
}

fn parse(args: &[OsString]) -> Result<Command, String> {
    let mut path = None;
    let mut tab_width = None;
    let mut config = None;
    let mut replay = None;
    let mut init = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--help" | "-h") => return Ok(Command::Help),
            Some("--export-plugins") if args.len() == 1 => return Ok(Command::ExportPlugins),
            Some("--export-plugins") => {
                return Err("--export-plugins takes nothing else".to_owned());
            }
            Some("--replay") => {
                let trace = it.next().ok_or("--replay needs a trace file")?;
                replay = Some(PathBuf::from(trace));
            }
            Some("--init") => {
                let file = it.next().ok_or("--init needs a file")?;
                init = Some(PathBuf::from(file));
            }
            Some("--config") => {
                let file = it.next().ok_or("--config needs a file")?;
                config = Some(PathBuf::from(file));
            }
            Some("--tab-width") => {
                let n = it.next().and_then(|n| n.to_str()?.parse::<u8>().ok());
                tab_width = Some(
                    n.and_then(NonZeroU8::new)
                        .ok_or("--tab-width needs a number from 1 to 255")?,
                );
            }
            Some(flag) if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => return Err("only one file can be opened from the command line".to_owned()),
        }
    }
    match replay {
        Some(_) if path.is_some() || tab_width.is_some() => {
            Err("--replay takes only a trace file (and --config, --init)".to_owned())
        }
        Some(trace) => Ok(Command::Replay {
            trace,
            config,
            init,
        }),
        None => Ok(Command::Edit {
            path,
            tab_width,
            config,
            init,
        }),
    }
}

/// `--export-plugins`: the built-in Luau plugins written to the plugin
/// folder for editing (DECISIONS 178), and the WASM plugins' sources to
/// `wasm-src` beside it (ADR-009).
fn export_plugins() -> ExitCode {
    let (Some(luau), Some(wasm)) = (
        flash_app::plugins::plugin_dir(),
        flash_app::wasm_sources::wasm_src_dir(),
    ) else {
        warn!("flash: no plugin folder: neither XDG_CONFIG_HOME nor HOME is set");
        return ExitCode::FAILURE;
    };
    type Export = fn(&Path) -> io::Result<Vec<(String, bool)>>;
    let exports: [(&Path, Export); 2] = [
        (&luau, flash_app::bundled::export),
        (&wasm, flash_app::wasm_sources::export),
    ];
    for (root, export) in exports {
        match export(root) {
            Ok(done) => {
                for (name, wrote) in done {
                    let dir = root.join(&name);
                    if wrote {
                        println!("wrote {}", dir.display());
                    } else {
                        println!("kept  {} (already there)", dir.display());
                    }
                }
            }
            Err(e) => {
                warn!("flash: {}: {e}", root.display());
                return ExitCode::FAILURE;
            }
        }
    }
    println!(
        "WASM plugins: edit {0}/<plugin>/src/lib.rs, then {0}/build.sh <plugin>",
        wasm.display()
    );
    ExitCode::SUCCESS
}

/// How the editor ended.
enum Exit {
    Quit,
    /// Terminated by this signal (exit status 128 + signal).
    Signal(i32),
}

/// One message to the main loop.
enum Msg {
    Input(ct::Event, Instant),
    InputError(io::Error),
    Signal(i32),
    /// A save or open finished on the I/O worker.
    Io(Done),
    /// A search finished on the search worker.
    Search(flash_core::SearchDone),
    /// A parse and highlight finished on the syntax worker (Stage 9).
    Syntax(flash_core::syntax::SyntaxDone),
    /// From the language servers (Stage 10).
    Lsp(LspEvent),
    /// The runner has output or results (Stage 11c-1): at most one is
    /// queued at a time.
    Run,
    /// The picker worker has a result (Stage 11c-2): at most one is
    /// queued at a time.
    Picker,
    /// A plugin's file operation finished (Stage 13a-2).
    Files(flash_app::files::Done),
    /// A plugin's program finished (Stage 13b).
    Procs(flash_app::procs::Done),
    /// A plugin job's output or exit (Stage 13b).
    Job(Owner, u64, flash_core::procjob::JobEvent),
    /// A plugin watch's batch of events (Stage 13d).
    Watch(Owner, u64, Vec<flash_core::fsjob::WatchEvent>),
    /// A plugin terminal drew or its program ended (Stage 13d-2).
    Term(flash_app::terminals::TermMsg),
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// The document to start with, before the config is read.
enum Initial {
    /// A file, loaded with the line ending it has.
    Loaded(Box<Document>),
    /// A new empty document (a scratch one, or a file that does not exist
    /// yet), made once the config has set the default line ending
    /// ([`Editor::new_document`]; Stage 7c review R4).
    New(Option<PathBuf>),
}

/// `path` loaded (a missing file becomes a new empty document), or an
/// empty scratch document. Refuses invalid UTF-8 and non-regular files.
fn initial_document(path: Option<&Path>) -> Result<Initial, String> {
    let Some(path) = path else {
        return Ok(Initial::New(None));
    };
    match file::load(path) {
        Ok(loaded) => Ok(Initial::Loaded(Box::new(Document::from_loaded(
            loaded,
            path.to_path_buf(),
        )))),
        Err(file::LoadError::NotFound) => Ok(Initial::New(Some(path.to_path_buf()))),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn run(path: Option<&Path>, settings: &Settings) -> Result<Exit, String> {
    // An output file replaces what is there: never the document, the
    // config or the init script (owner review of 12c).
    let inputs = [
        (path, "the document"),
        (settings.config.as_deref(), "the config"),
        (settings.init.as_deref(), "the init script"),
    ];
    for var in ["FLASH_TRACE", "FLASH_LATENCY_LOG"] {
        let Some(out) = env::var_os(var) else {
            continue;
        };
        for (input, what) in inputs {
            if let Some(input) = input
                && same_file(Path::new(&out), input)
            {
                return Err(format!(
                    "{var}={}: is {what}; refusing to write to it",
                    Path::new(&out).display()
                ));
            }
        }
    }
    let initial = initial_document(path)?;
    // crossterm would otherwise fall back to /dev/tty and take over
    // whatever terminal the process happens to have.
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("standard input and output must be a terminal".to_owned());
    }
    let (width, height) = terminal::size().unwrap_or((80, 24));
    // The config first: options such as the default line ending apply to
    // the document as it opens.
    let mut editor = Editor::new_minimal(width, height);
    // `~` in a file name (`g f`); a replay leaves it literal, so it does
    // not depend on the machine.
    editor.set_home_dir(
        env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(Into::into),
    );
    // Where a command runs when the focused document has no directory
    // (Stage 11c-1).
    editor.set_working_dir(env::current_dir().ok());
    // Languages parsed on the syntax worker (Stage 9).
    for info in flash_syntax::languages() {
        editor
            .register_language(info, Owner::BUILTIN)
            .expect("the built-in owner is never retired");
    }
    // The bundled plugins, before the config: an entry for one needs no
    // path (Stage 13a-2).
    flash_app::bundled::register(&mut editor);
    let (_, config_hash) = requests::load_config(&mut editor, settings);
    let document = match initial {
        Initial::Loaded(document) => *document,
        Initial::New(path) => editor.new_document(path),
    };

    // The trace's header describes the starting document as it was read;
    // it is written once the init script's plugins have loaded, so its
    // fingerprint covers them (owner review of 12c).
    let mut header = env::var_os("FLASH_TRACE").map(|trace_path| {
        (
            trace_path,
            TraceHeader {
                flash_trace: TRACE_VERSION,
                document: match path {
                    Some(p) => TraceSource::Path(p.display().to_string()),
                    None => TraceSource::Fixture("empty".to_owned()),
                },
                len: document.text().byte_len() as u64,
                hash: trace::content_hash(document.text()),
                size: (width, height),
                cursor: 0,
                config: config_hash,
                init: None,
            },
        )
    });

    editor.open_document(document);
    // After the config and the first document: the init script sees both.
    // The host outlives the main loop; the editor's plugin closures hold
    // only a weak handle to it. The plugins it asks for load now, before
    // the first key.
    let mut wasm_plugins = WasmPlugins::default();
    wasm_plugins.boot(&mut editor);
    let mut plugins = Plugins::default();
    // Bundled plugins' editable copies (owner 2026-12-03).
    plugins.set_plugin_dir(flash_app::plugins::plugin_dir());
    plugins.load_init(&mut editor, settings.init.as_deref());
    plugins.serve_startup(&mut editor);

    let recorder = match header.take() {
        Some((trace_path, mut header)) => {
            header.init = plugins.fingerprint();
            let file = File::create(&trace_path)
                .map_err(|e| format!("{}: {e}", Path::new(&trace_path).display()))?;
            Some(TraceWriter::new(BufWriter::new(file), &header).map_err(|e| e.to_string())?)
        }
        None => None,
    };

    let (tx, rx) = mpsc::channel();
    // Where keys come from (DECISIONS 045): a poll on the main thread over
    // the terminal and a wake pipe the senders write to, or
    // (`FLASH_INPUT=thread`, the Stage 6 design) an input thread and the
    // channel.
    let polled = !env::var("FLASH_INPUT").is_ok_and(|v| v == "thread");
    let (mut source, waker): (Box<dyn Source<Msg>>, Option<Waker>) = if polled {
        let (source, waker) =
            Polled::new(rx, Msg::Input, Msg::InputError).map_err(|e| format!("wake pipe: {e}"))?;
        (Box::new(source), Some(waker))
    } else {
        (Box::new(Threaded { rx }), None)
    };
    // Sends `msg` and wakes a polling main loop.
    let sender = |tx: &mpsc::Sender<Msg>| {
        let (tx, waker) = (tx.clone(), waker.clone());
        move |msg: Msg| {
            let sent = tx.send(msg).is_ok();
            if let Some(w) = &waker {
                w.wake();
            }
            sent
        }
    };
    // Searches of large documents run here (latest wins).
    let searcher = {
        let send = sender(&tx);
        Searcher::spawn(move |done| send(Msg::Search(done)))
            .map_err(|e| format!("search thread: {e}"))?
    };
    // Parsing and highlight queries run here, never on the main thread.
    let syntax = {
        let send = sender(&tx);
        SyntaxWorker::spawn(move |done| send(Msg::Syntax(done)))
            .map_err(|e| format!("syntax thread: {e}"))?
    };
    // Language servers: a manager thread, and threads per server process,
    // started only for documents attached with `lsp` on (Stage 10).
    let lsp = {
        let send = sender(&tx);
        Lsp::spawn(
            move |event| send(Msg::Lsp(event)),
            flash_lsp::Options::default(),
        )
        .map_err(|e| format!("language server thread: {e}"))?
    };
    // Picker ranking, walks, searches and previews (Stage 11c-2), latest
    // wins; one wake queued at most, counted as the runner's are.
    let picker_wakes = Arc::new(WakeCount::default());
    let picker = {
        let send = sender(&tx);
        let wakes = Arc::clone(&picker_wakes);
        PickerWorker::spawn(move || {
            wakes.sent();
            send(Msg::Picker)
        })
        .map_err(|e| format!("picker thread: {e}"))?
    };
    // Saves and opens run here, off the main loop (PLAN 2.8).
    let mut io_worker = {
        let send = sender(&tx);
        Io::spawn(move |done| send(Msg::Io(done))).map_err(|e| format!("I/O thread: {e}"))?
    };
    // Plugins' file operations (Stage 13a-2).
    let files_worker = {
        let send = sender(&tx);
        flash_app::files::Files::spawn(move |done| send(Msg::Files(done)))
            .map_err(|e| format!("plugin files thread: {e}"))?
    };
    // Plugin programs, each on a thread of its own (Stage 13b); until
    // here (startup) they run at once.
    {
        let send = sender(&tx);
        plugins.set_procs(flash_app::procs::Procs::new(move |done| {
            send(Msg::Procs(done))
        }));
        let send = sender(&tx);
        plugins.set_jobs(flash_app::procs::Jobs::new(move |owner, id, event| {
            send(Msg::Job(owner, id, event))
        }));
        // File watches (Stage 13d): without inotify, `ed:watch` says so.
        let send = sender(&tx);
        match flash_app::watch::Watcher::spawn(move |owner, id, events| {
            send(Msg::Watch(owner, id, events))
        }) {
            Ok(watcher) => plugins.set_watcher(watcher),
            Err(e) => {
                editor.notify(format_args!("file watching is off: {e}"));
            }
        }
        // Plugin terminals (Stage 13d-2).
        let send = sender(&tx);
        plugins.set_terminals(flash_app::terminals::Terminals::new(move |msg| {
            send(Msg::Term(msg))
        }));
    }
    // Shell runs (Stage 11c-1). Its wake runs under the runner's lock:
    // the send never blocks and never calls back into the runner. Each
    // wake is counted as it is sent and as the main loop receives it.
    let wakes = Arc::new(WakeCount::default());
    let mut runner = {
        let send = sender(&tx);
        let wakes = Arc::clone(&wakes);
        Runner::new(move || {
            wakes.sent();
            send(Msg::Run)
        })
    };
    // With a polling loop, a resize must also wake it (crossterm sees it
    // through its own SIGWINCH pipe, which the poll does not watch).
    let mut wanted = vec![SIGTSTP, SIGCONT, SIGTERM, SIGHUP, SIGINT];
    if polled {
        wanted.push(SIGWINCH);
    }
    let mut signals = Signals::new(&wanted).map_err(|e| format!("signal setup failed: {e}"))?;
    let signal_handle = signals.handle();
    {
        let send = sender(&tx);
        thread::spawn(move || {
            for sig in signals.forever() {
                if !send(Msg::Signal(sig)) {
                    break;
                }
            }
        });
    }

    term::install_panic_hook();
    let guard = term::Guard::enter().map_err(|e| format!("terminal setup failed: {e}"))?;
    if !polled {
        thread::spawn(move || {
            loop {
                match ct::read() {
                    Ok(event) => {
                        if tx.send(Msg::Input(event, Instant::now())).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Msg::InputError(e));
                        break;
                    }
                }
            }
        });
    } else {
        drop(tx);
    }

    // Full samples only when they will be written out; otherwise just the
    // last timing, for the status readout (Stage 7c review R6).
    let mut stages = Stages::new(if env::var_os("FLASH_LATENCY_LOG").is_some() {
        MAX_SAMPLES
    } else {
        0
    });
    let mut recording = Recording {
        writer: recorder,
        error: None,
    };
    // Language-server answer times, logged apart from key latency.
    let mut lsp_times = LspTimes::new(if env::var_os("FLASH_LATENCY_LOG").is_some() {
        MAX_SAMPLES
    } else {
        0
    });
    // What the runner's output did to the frames (Stage 11c-1).
    let mut run_counts = RunCounts::default();
    // What the picker worker's results did (Stage 11c-2).
    let mut pick_counts = PickCounts::default();
    let result = event_loop(
        &mut editor,
        &mut *source,
        Workers {
            io: &mut io_worker,
            searcher: &searcher,
            syntax: &syntax,
            lsp: &lsp,
            lsp_times: &mut lsp_times,
            run_counts: &mut run_counts,
            wakes: &wakes,
            runner: &mut runner,
            picker: &picker,
            pick_counts: &mut pick_counts,
            picker_wakes: &picker_wakes,
            plugins: &mut plugins,
            files: &files_worker,
            wasm_plugins: &wasm_plugins,
        },
        &mut stages,
        &mut recording,
        settings,
    );
    let Recording {
        writer: recorder,
        error: mut trace_error,
    } = recording;
    // The terminal first, so the screen is the shell's again at once; then
    // a save still being written finishes before the process exits, with
    // a line saying so (Stage 10b).
    drop(guard);
    // Every run still going is killed (its process group), at once.
    drop(runner);
    let busy = io_worker.busy();
    if busy {
        warn!(
            "flash: waiting for a save to finish (up to {} s)…",
            IO_EXIT_WAIT.as_secs()
        );
    }
    // Saves waiting behind one in progress start as it completes: their
    // results come on the channel (never the terminal, which is the
    // shell's now).
    let finished = io_worker.finish(
        &mut editor,
        |left| {
            let until = Instant::now() + left;
            while let Some(m) = source.recv_until(until) {
                if let Msg::Io(done) = m {
                    return Some(done);
                }
            }
            None
        },
        IO_EXIT_WAIT,
    );
    if busy && !finished {
        warn!("flash: a save was still running after {IO_EXIT_WAIT:?}; it may be incomplete");
    }
    // After the terminal is restored: `shutdown` and `exit` to each
    // server, a kill after a second.
    lsp.shutdown(LSP_EXIT_WAIT);
    signal_handle.close();

    if let Some(writer) = recorder
        && let Err(e) = writer.into_inner()
    {
        trace_error.get_or_insert(e.to_string());
    }
    if let Some(e) = trace_error {
        warn!("flash: trace recording stopped: {e}");
    }
    if let Some(log) = env::var_os("FLASH_LATENCY_LOG")
        && let Some(line) = stages.to_json(r#""source":"interactive""#)
    {
        if let Err(e) = append_line(Path::new(&log), &line) {
            warn!("flash: could not write latency log: {e}");
        }
        let line = lsp_times.to_json(r#""source":"lsp""#);
        if let Err(e) = append_line(Path::new(&log), &line) {
            warn!("flash: could not write latency log: {e}");
        }
        run_counts.most_wakes_queued = wakes.most();
        // The plugins loaded at exit, so a benchmark can tell it measured
        // the ones it asked for (owner review of 12c: a missing plugin was
        // reported as measured).
        let names: Vec<String> = plugins
            .host()
            .map(|h| h.names().map(flash_app::latency::json_string).collect())
            .unwrap_or_default();
        let fields = format!(r#""source":"run","plugins":[{}]"#, names.join(","));
        let line = run_counts.to_json(&fields);
        if let Err(e) = append_line(Path::new(&log), &line) {
            warn!("flash: could not write latency log: {e}");
        }
        pick_counts.most_wakes_queued = picker_wakes.most();
        let line = pick_counts.to_json(r#""source":"picker""#);
        if let Err(e) = append_line(Path::new(&log), &line) {
            warn!("flash: could not write latency log: {e}");
        }
    }
    result.map_err(|e| format!("terminal error: {e}"))
}

/// Restores the terminal, stops the process, and re-enters the terminal
/// when it is continued.
fn suspend() -> io::Result<()> {
    term::restore();
    signal_hook::low_level::raise(SIGSTOP)?;
    term::enter()
}

/// After the process was stopped and continued: a resize while it was
/// stopped went to the foreground job (the shell), never here, so the
/// terminal is asked for its size again (owner audit). A changed size is
/// handled as a [`Event::Resize`] and recorded like any input.
fn resync_size(editor: &mut Editor, session: Instant, entries: &mut Vec<TraceEntry>) -> Effects {
    let Ok((width, height)) = terminal::size() else {
        return Effects::default();
    };
    if (width, height) == editor.screen() {
        return Effects::default();
    }
    let t_ns = event_time(session, Instant::now());
    let event = Event::Resize { width, height };
    let fx = editor.handle_at(&event, Timestamp::from_nanos(t_ns));
    entries.push(TraceEntry { t_ns, event });
    fx
}

/// The trace being recorded (`FLASH_TRACE`), if any, and why recording
/// stopped, if it did.
struct Recording {
    writer: Option<TraceWriter<BufWriter<File>>>,
    error: Option<String>,
}

/// Writes `entries` to the trace (after the frame is flushed, so
/// recording is not in the latency). A write error stops recording.
fn record(entries: &mut Vec<TraceEntry>, recording: &mut Recording) {
    if let Some(writer) = &mut recording.writer {
        for entry in entries.iter() {
            if let Err(e) = writer.write(entry) {
                recording.error = Some(e.to_string());
                recording.writer = None;
                break;
            }
        }
    }
    entries.clear();
}

/// The loop: one message, then everything queued (within the budget),
/// then requests, then one frame. Every exit path records the events
/// already handled, so a trace ends with the key that quit.
fn event_loop(
    editor: &mut Editor,
    source: &mut dyn Source<Msg>,
    workers: Workers<'_>,
    stages: &mut Stages,
    recording: &mut Recording,
    settings: &Settings,
) -> io::Result<Exit> {
    let mut entries: Vec<TraceEntry> = Vec::new();
    let result = run_loop(
        editor,
        source,
        workers,
        stages,
        &mut entries,
        recording,
        settings,
    );
    record(&mut entries, recording);
    result
}

/// The threads the main loop hands work to.
struct Workers<'a> {
    io: &'a mut Io,
    searcher: &'a Searcher,
    syntax: &'a SyntaxWorker,
    lsp: &'a Lsp,
    lsp_times: &'a mut LspTimes,
    run_counts: &'a mut RunCounts,
    /// The runner's wakes sent and received.
    wakes: &'a WakeCount,
    runner: &'a mut Runner,
    picker: &'a PickerWorker,
    pick_counts: &'a mut PickCounts,
    picker_wakes: &'a WakeCount,
    /// The plugin VM (Stage 12c): serves plugin requests, and steps its
    /// collector after each frame.
    plugins: &'a mut Plugins,
    /// Plugins' file operations (Stage 13a-2).
    files: &'a flash_app::files::Files,
    /// WASM plugins' interactive answers and timers (ABI v2).
    wasm_plugins: &'a WasmPlugins,
}

/// What handling the editor's requests did.
#[derive(Default)]
struct Handled {
    redraw: bool,
    /// The process was suspended: the next frame redraws everything.
    suspended: bool,
    /// Time in `Editor::take_requests` (queueing syntax jobs, LSP syncs
    /// and picker jobs), for the latency log; the rest is dispatch.
    take_ns: u64,
}

/// Whether [`handle_requests`] builds syntax jobs (once a frame, before
/// drawing) or leaves them for that call (after each message a frame
/// drains: a 32-key typing burst built 32 jobs, about half of its 90–230
/// µs of request handling; DECISIONS 117).
#[derive(Clone, Copy)]
enum Syntax {
    Build,
    Later,
}

/// Hands the editor's requests to the workers, or runs them here.
fn handle_requests(
    editor: &mut Editor,
    workers: &mut Workers<'_>,
    out: &mut impl Write,
    settings: &Settings,
    timed: bool,
    syntax: Syntax,
) -> io::Result<Handled> {
    let mut handled = Handled::default();
    // A plugin request served can queue more (a lazy plugin loaded, then
    // the command it stood for: a save): those in the same pass, so a key
    // typed next sees them (Stage 13e; at most `ROUNDS`, as a replay).
    for _ in 0..flash_app::replay::ROUNDS {
        let taking = timed.then(Instant::now);
        let requests = match syntax {
            Syntax::Build => editor.take_requests(),
            Syntax::Later => editor.take_requests_except_syntax(),
        };
        handled.take_ns += taking.map_or(0, |t| nanos(t.elapsed()));
        if requests.is_empty() {
            break;
        }
        let mut served_plugin = false;
        for request in requests {
            let request = match request {
                Request::Search(job) => {
                    workers.searcher.submit(job);
                    continue;
                }
                Request::Syntax(job) => {
                    workers.syntax.submit(job);
                    continue;
                }
                Request::SyntaxClose(doc) => {
                    workers.syntax.close(doc);
                    continue;
                }
                Request::Compile(job) => {
                    workers.runner.compile(job);
                    continue;
                }
                Request::Filter(job) => {
                    workers.runner.filter(job);
                    continue;
                }
                Request::StopRun(id) => {
                    workers.runner.stop(id);
                    continue;
                }
                Request::PickerMatch(job) => {
                    workers.picker.submit_match(job);
                    continue;
                }
                Request::PickerWalk(job) => {
                    workers.picker.submit_walk(job);
                    continue;
                }
                Request::PickerPreview(job) => {
                    workers.picker.submit_preview(job);
                    continue;
                }
                Request::PickerSearch(job) => {
                    workers.picker.submit_search(job);
                    continue;
                }
                Request::TerminalInput { doc, bytes } => {
                    workers.plugins.terminal_write(doc, bytes);
                    continue;
                }
                Request::TerminalClose { doc } => {
                    workers.plugins.terminal_close(doc);
                    continue;
                }
                other => other,
            };
            // Language-server requests: queued, never waited for (syncs merge
            // per document; only a call can be refused).
            let call = match &request {
                Request::LspCall(c) => Some(c.id),
                _ => None,
            };
            let request = match workers.lsp.handle(request) {
                flash_lsp::Handled::Queued => {
                    if let Some(id) = call {
                        workers.lsp_times.sent(id, Instant::now());
                    }
                    continue;
                }
                flash_lsp::Handled::Busy { .. } => {
                    // A plugin's call is answered so its task resumes (13c).
                    if let Some(id) = call {
                        editor.plugin_lsp_refused(id, "language server busy");
                    }
                    handled.redraw |= editor.notify("language server busy").needs_redraw();
                    continue;
                }
                flash_lsp::Handled::NotLsp(request) => request,
            };
            let request = match workers.io.submit(editor, request) {
                Ok(fx) => {
                    handled.redraw |= fx.needs_redraw();
                    continue;
                }
                Err(request) => request,
            };
            let request = match request {
                Request::Plugin { by, op } => {
                    served_plugin = true;
                    handled.redraw |= workers.plugins.serve(editor, by, op).needs_redraw();
                    continue;
                }
                Request::PluginIo { by, ticket, op } => {
                    let fx = workers
                        .plugins
                        .serve_io(editor, by, ticket, op, Some(workers.files));
                    handled.redraw |= fx.needs_redraw();
                    continue;
                }
                other => other,
            };
            let outcome = requests::execute(editor, request, out, settings)?;
            match outcome {
                Outcome::Done(fx) => handled.redraw |= fx.needs_redraw(),
                Outcome::Suspend => {
                    out.flush()?;
                    suspend()?;
                    handled.suspended = true;
                }
            }
        }
        if !served_plugin {
            break;
        }
    }
    // A `:set` or a config reload of a limit option applies before the
    // next plugin entry.
    workers.plugins.sync_limits(editor);
    workers.plugins.sync_working_dir(editor);
    Ok(handled)
}

fn run_loop(
    editor: &mut Editor,
    source: &mut dyn Source<Msg>,
    mut workers: Workers<'_>,
    stages: &mut Stages,
    entries: &mut Vec<TraceEntry>,
    recording: &mut Recording,
    settings: &Settings,
) -> io::Result<Exit> {
    let session = Instant::now();
    let mut out = BufWriter::with_capacity(1 << 16, io::stdout());
    let mut renderer = Renderer::new();
    renderer.set_strategy(strategy_from_env());
    // The first document's syntax job, before any key.
    // Clocks for the latency log's request stages only while it records.
    let timed = stages.recording();
    handle_requests(
        editor,
        &mut workers,
        &mut out,
        settings,
        timed,
        Syntax::Build,
    )?;
    renderer.render(editor, 0, &mut out)?;
    out.flush()?;
    #[cfg(debug_assertions)]
    if env::var_os("FLASH_DEBUG_PANIC").is_some() {
        panic!("FLASH_DEBUG_PANIC: testing terminal restore");
    }
    // A background thread that panics, as a worker might (Stage 10b #7).
    #[cfg(debug_assertions)]
    if env::var_os("FLASH_DEBUG_WORKER_PANIC").is_some() {
        let worker = thread::Builder::new()
            .name("flash-debug".to_owned())
            .spawn(|| panic!("FLASH_DEBUG_WORKER_PANIC: testing a worker panic"))?;
        let _ = worker.join();
    }
    // Per batch: (read, dequeued, command done, commit ns) per event.
    let mut batch: Vec<(Instant, Instant, Instant, u64)> = Vec::new();
    // Whether a worker's panic has been reported (Stage 10b #7).
    let mut panic_reported = false;
    // When to take from the runner (Stage 11c-1): one take per frame, off
    // the frames of keys, but never more than RUN_DUE_MAX behind input.
    let mut schedule = RunSchedule::default();
    // The same for the picker worker's results and walk items (Stage
    // 11c-2): one take a frame, at most PICKER_TAKE_ITEMS items each.
    let mut picks = RunSchedule::default();
    // The last take left output behind (counted for the latency log).
    let mut backlog = false;
    loop {
        // The editor's next deadline on the session's clock.
        let deadline = editor.deadline();
        let due_at = deadline.map(|t| session + Duration::from_nanos(t.as_nanos()));
        // Keys still come first: the wait returns a queued message before
        // it times out.
        let until = if schedule.is_due() || picks.is_due() || workers.plugins.has_work(editor) {
            Some(Instant::now())
        } else {
            due_at
        };
        let first = match source.wait(until)? {
            Waited::Msg(m) => Some(m),
            Waited::Closed => return Ok(Exit::Quit),
            Waited::Timeout => None,
        };
        let start = Instant::now();
        let mut redraw = false;
        let mut full_redraw = false;
        // Time in `handle_requests` this frame (requests taken from the
        // editor, then dispatched), for the latency log.
        let mut requests = 0;
        // Of which in `Editor::take_requests`.
        let mut take = 0;
        // The process was stopped and continued in this frame.
        let mut resumed = false;
        // Whether a take was due when the frame began, and whether the last
        // take left a backlog.
        let (due, backlogged) = (schedule.is_due(), backlog);
        // At the deadline's own time, as a replay of the trace (whose next
        // event fires it first) does; a wait cut short for the runner fires
        // nothing early, and a frame woken by a background message fires
        // it too (owner audit: steady output held it back).
        let input_first = matches!(first, Some(Msg::Input(..)));
        if let Some(t) = deadline_due(input_first, deadline, due_at, Instant::now()) {
            redraw |= editor.tick_at(t).needs_redraw();
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Later,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
            resumed |= handled.suspended;
        }
        // A take due from the last frame: now if no input is waiting, or
        // if it has waited RUN_DUE_MAX behind input.
        if schedule.begin(Instant::now(), input_first) {
            let (fx, ended) = take_runs(editor, workers.runner, workers.run_counts);
            redraw |= fx.needs_redraw();
            full_redraw |= ended;
            backlog = took(&mut schedule, workers.runner, workers.run_counts);
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Later,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
            resumed |= handled.suspended;
        }
        if picks.begin(Instant::now(), input_first) {
            redraw |= take_picks(editor, workers.picker, workers.pick_counts, &mut picks);
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Later,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
            resumed |= handled.suspended;
        }
        let mut next = first;
        while let Some(msg) = next.take() {
            match msg {
                Msg::Input(raw, read_at) => {
                    let dequeued = Instant::now();
                    if let Some(event) = convert(&raw) {
                        // The time it was read, not now (PLAN 2.8).
                        let t_ns = event_time(session, read_at);
                        let commits_before = editor.last_commit_ns();
                        let fx = editor.handle_at(&event, Timestamp::from_nanos(t_ns));
                        let commit = if fx.text && editor.last_commit_ns() != commits_before {
                            editor.last_commit_ns()
                        } else {
                            0
                        };
                        batch.push((read_at, dequeued, Instant::now(), commit));
                        redraw |= fx.needs_redraw();
                        // The terminal may have cut or reflowed what it
                        // showed, even if the size ends where it was (a
                        // shrink and a grow back in one batch): everything
                        // is written again (Stage 10b #10).
                        full_redraw |= fx.resize;
                        entries.push(TraceEntry { t_ns, event });
                    }
                }
                Msg::InputError(e) => return Err(e),
                Msg::Signal(SIGTSTP) => {
                    out.flush()?;
                    suspend()?;
                    full_redraw = true;
                    resumed = true;
                }
                Msg::Signal(SIGCONT) => {
                    full_redraw = true;
                    resumed = true;
                }
                // Only a wake-up: the resize itself comes from crossterm.
                Msg::Signal(SIGWINCH) => {}
                Msg::Signal(sig) => return Ok(Exit::Signal(sig)),
                Msg::Io(done) => redraw |= workers.io.complete(editor, done).needs_redraw(),
                // Resumed with the frame's other plugin work.
                Msg::Files(done) => workers.plugins.deliver_for(
                    editor,
                    done.owner,
                    done.ticket,
                    flash_core::IoAnswer::Fs(done.result),
                ),
                Msg::Procs(done) => {
                    workers
                        .plugins
                        .deliver_for(editor, done.owner, done.ticket, done.answer)
                }
                Msg::Job(owner, id, event) => workers.plugins.job_event(owner, id, event),
                Msg::Watch(owner, id, events) => workers.plugins.watch_event(owner, id, events),
                // Drawn at the frame's refresh.
                Msg::Term(flash_app::terminals::TermMsg::Wakeup(_)) => {}
                Msg::Term(flash_app::terminals::TermMsg::Exit(doc, code)) => {
                    redraw |= workers
                        .plugins
                        .terminal_exit(editor, doc, code)
                        .needs_redraw();
                }
                Msg::Search(done) => redraw |= editor.search_done(done).needs_redraw(),
                Msg::Syntax(done) => redraw |= editor.syntax_done(done).needs_redraw(),
                Msg::Lsp(event) => {
                    let fx = lsp_event(editor, workers.lsp, workers.lsp_times, event);
                    redraw |= fx.needs_redraw();
                }
                // As a runner wake: taken now unless this frame handled
                // keys or already took, else at the next frame's start.
                Msg::Picker => {
                    workers.picker_wakes.received();
                    if picks.woken(Instant::now(), !batch.is_empty()) {
                        let counts = &mut *workers.pick_counts;
                        redraw |= take_picks(editor, workers.picker, counts, &mut picks);
                    }
                }
                // A frame that handled keys or already took leaves the take
                // to a later frame (`schedule`), so a flood's output never
                // delays a key's frame and a frame takes at most once. The
                // wake is received: the runner queues no other wake until a
                // take clears its flag.
                Msg::Run => {
                    workers.wakes.received();
                    workers.runner.received();
                    if schedule.woken(Instant::now(), !batch.is_empty()) {
                        let (fx, ended) = take_runs(editor, workers.runner, workers.run_counts);
                        redraw |= fx.needs_redraw();
                        full_redraw |= ended;
                        backlog = took(&mut schedule, workers.runner, workers.run_counts);
                    }
                }
            }
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Later,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
            resumed |= handled.suspended;
            if editor.should_quit() {
                out.flush()?;
                return Ok(Exit::Quit);
            }
            if start.elapsed() < DRAIN_BUDGET {
                next = source.try_next()?;
            }
        }
        // Once a frame, before drawing: plugin tasks resumed and timers
        // run, within their frame budget (Stage 13a-2); what they ask for
        // is served below.
        // WASM plugins first: they take only their own answers and timers;
        // Luau then takes the rest.
        redraw |= workers.wasm_plugins.pump(editor).needs_redraw();
        redraw |= workers.plugins.resume_due(editor).needs_redraw();
        // Terminals that drew since the last frame (Stage 13d-2).
        redraw |= workers.plugins.refresh_terminals(editor).needs_redraw();
        // The syntax jobs for what the drained messages changed (and
        // anything they queued since).
        let requests_at = timed.then(Instant::now);
        let handled = handle_requests(
            editor,
            &mut workers,
            &mut out,
            settings,
            timed,
            Syntax::Build,
        )?;
        requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
        take += handled.take_ns;
        redraw |= handled.redraw;
        full_redraw |= handled.suspended;
        resumed |= handled.suspended;
        if editor.should_quit() {
            out.flush()?;
            return Ok(Exit::Quit);
        }
        if !panic_reported && term::worker_panicked() {
            panic_reported = true;
            redraw |= editor
                .notify("a background thread stopped; its message is printed on exit")
                .needs_redraw();
        }
        if resumed {
            redraw |= resync_size(editor, session, entries).needs_redraw();
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Build,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
        }
        if full_redraw {
            // After a suspend the screen is the shell's, and a run that
            // ended may have written on it: the next frame clears it and
            // writes everything.
            renderer.invalidate();
        }
        let (mut layout, mut flush, mut bytes, mut cells) = (0, 0, 0, 0);
        if redraw || full_redraw {
            let last = stages.last().map_or(0, |t| t.total);
            let t0 = Instant::now();
            let frame = renderer.frame(editor, last);
            let t1 = Instant::now();
            bytes = frame.len() as u64;
            out.write_all(frame)?;
            cells = renderer.stats().cells as u64;
            out.flush()?;
            layout = nanos(t1 - t0);
            flush = nanos(t1.elapsed());
        } else {
            out.flush()?;
        }
        let done = Instant::now();
        if redraw || full_redraw {
            // After the frame is out: no key waits on this step.
            workers.plugins.gc_step();
            // Each terminal's program sized to the pane laid out.
            workers.plugins.sync_terminal_sizes(editor);
        }
        if redraw || full_redraw {
            // Every frame written, once, with or without input events.
            stages.push_frame(Frame {
                layout,
                flush,
                bytes,
                cells,
                requests: Some(requests),
                take: Some(take),
                keys: batch.len() as u64,
            });
        }
        // Output waited at the frame's start, was taken in it, or is
        // still due after it (a wake deferred by this frame's keys).
        if due || schedule.took_this_frame() || schedule.is_due() {
            workers.run_counts.events_while_waiting += batch.len() as u64;
        }
        if backlogged {
            workers.run_counts.events_while_backlogged += batch.len() as u64;
        }
        for (read, dequeued, handled, commit) in batch.drain(..) {
            stages.push(Timing {
                total: nanos(done - read),
                queue: nanos(dequeued - read),
                command: nanos(handled - dequeued),
                commit,
            });
        }
        record(entries, recording);
    }
}

/// Takes what the runner has for the editor (Stage 11c-1): at most
/// [`RUN_TAKE_MAX`] bytes of compile output, then every finished filter.
/// Called at most once a frame, when [`RunSchedule`] says: for a
/// [`Msg::Run`] (in its frame, or a later one when its frame handled keys
/// or already took) or while [`Runner::has_more`] holds after such a
/// take. The runner's one-wake bound depends on it (a take
/// clears the wake flag only once compile output, its end and the filter
/// results are all taken).
///
/// Also returns whether a run ended (a compile's end or a filter's
/// result): its frame then redraws everything, because a run shares
/// Flash's terminal and may have written over the screen (`/dev/tty`).
fn take_runs(editor: &mut Editor, runner: &Runner, counts: &mut RunCounts) -> (Effects, bool) {
    counts.takes += 1;
    let mut ended = false;
    let taken = runner.take(RUN_TAKE_MAX);
    if let Some(waited) = taken.waited {
        let waited = nanos(waited);
        counts.output_waits += 1;
        counts.output_wait_total_ns += waited;
        counts.output_wait_max_ns = counts.output_wait_max_ns.max(waited);
    }
    let mut fx = taken.update.map_or_else(Effects::default, |update| {
        counts.bytes += update.text.len() as u64;
        ended |= update.end.is_some();
        editor.run_output(update)
    });
    for done in taken.filters {
        ended = true;
        fx = fx.or(editor.filter_done(done));
    }
    (fx, ended)
}

/// Takes what the picker worker has (Stage 11c-2): its match result, at
/// most [`flash_core::picker::PICKER_TAKE_ITEMS`] walk items and a
/// preview; the schedule learns whether items were left. Whether the
/// frame must redraw. An accept waiting for the match queues its open,
/// handled in the same step.
fn take_picks(
    editor: &mut Editor,
    worker: &PickerWorker,
    counts: &mut PickCounts,
    schedule: &mut RunSchedule,
) -> bool {
    let taken = worker.take();
    counts.takes += 1;
    counts.items += taken
        .items
        .iter()
        .map(|b| b.items.len() as u64)
        .sum::<u64>();
    counts.backlogged_takes += u64::from(taken.more);
    let mut fx = taken
        .matched
        .map_or_else(Effects::default, |done| editor.picker_matched(done));
    for batch in taken.items {
        fx = fx.or(editor.picker_items(batch.picker, batch.source, batch.items));
        if batch.cut {
            fx = fx.or(editor.picker_cut(batch.picker, batch.source));
        }
        if batch.done {
            fx = fx.or(editor.picker_listed(batch.picker, batch.source));
        }
    }
    if let Some(done) = taken.preview {
        fx = fx.or(editor.picker_preview(done));
    }
    schedule.took(Instant::now(), taken.more);
    fx.needs_redraw()
}

/// After a take: the schedule learns whether it left output behind (a
/// take is then due again), counted as a backlog; returns that.
fn took(schedule: &mut RunSchedule, runner: &Runner, counts: &mut RunCounts) -> bool {
    let backlog = runner.has_more();
    schedule.took(Instant::now(), backlog);
    counts.backlogged_takes += u64::from(backlog);
    backlog
}

/// Hands a language-server event to the editor (which drops anything
/// stale).
fn lsp_event(editor: &mut Editor, lsp: &Lsp, times: &mut LspTimes, event: LspEvent) -> Effects {
    match event {
        LspEvent::Attached { doc, session } => editor.lsp_attached(doc, session),
        LspEvent::Capabilities {
            doc,
            session,
            trigger_characters,
            resolve_provider,
        } => editor.lsp_capabilities(doc, session, trigger_characters, resolve_provider),
        LspEvent::Features {
            doc,
            session,
            features,
        } => editor.lsp_features(doc, session, features),
        LspEvent::DiagnosticsReady => {
            let batches = lsp.take_diagnostics();
            times.diagnostics(batches.len());
            batches.into_iter().fold(Effects::default(), |fx, batch| {
                fx.or(editor.lsp_diagnostics(batch))
            })
        }
        LspEvent::Reply(reply) => {
            let (id, at) = (reply.id, Instant::now());
            let (fx, outcome) = editor.lsp_reply_outcome(reply);
            times.answered(id, at, outcome);
            fx
        }
        LspEvent::Stopped { doc, session } => editor.lsp_stopped(doc, session),
        LspEvent::Status(message) => editor.notify(message),
        LspEvent::Failed { doc, why } => editor.lsp_failed(doc, why),
    }
}

/// Replays a trace headless: every event through the editor at its
/// recorded time, each frame rendered into a memory sink; prints one JSON
/// latency summary line. Searches and plugin requests run synchronously;
/// every other request is dropped: a replay touches no file but the
/// plugins' and never the terminal. Keys mean what a config and the init
/// script's plugins bind them to: `config` (or the default keymap) and
/// `init` (or none) are applied, and a mismatch with the recorded config
/// or init script is reported on stderr.
fn replay(trace_path: &Path, config: Option<PathBuf>, init: Option<&Path>) -> Result<(), String> {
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
    let (mut editor, _) = trace::start(reader.header(), text).map_err(at)?;
    let settings = Settings {
        config,
        tab_width: None,
        init: None,
    };
    flash_app::bundled::register(&mut editor);
    let (_, hash) = requests::load_config(&mut editor, &settings);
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
    // The init script given, as the session ran it: its plugin requests
    // are served here, synchronously (Stage 12c).
    let mut plugins = Plugins::default();
    // Bundled plugins' editable copies (owner 2026-12-03).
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
        // other request is dropped (owner review of 12c: a plugin request
        // that queues another is served in the same event).
        fx = fx.or(flash_app::replay::serve(&mut editor, &mut plugins));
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

/// The renderer's strategy: `FLASH_RENDER=full|rows|cells` (for
/// measurements; default cells, DECISIONS 044).
fn strategy_from_env() -> Strategy {
    env::var("FLASH_RENDER")
        .ok()
        .and_then(|s| Strategy::parse(&s))
        .unwrap_or_default()
}

/// Whether `a` and `b` name the same existing file: equal canonical paths
/// (symlinks resolved) or, on Unix, the same device and inode (hard links).
fn same_file(a: &Path, b: &Path) -> bool {
    if let (Ok(x), Ok(y)) = (fs::canonicalize(a), fs::canonicalize(b))
        && x == y
    {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(x), Ok(y)) = (fs::metadata(a), fs::metadata(b)) {
            return x.dev() == y.dev() && x.ino() == y.ino();
        }
    }
    false
}

fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")
}
