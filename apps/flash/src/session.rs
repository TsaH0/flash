//! One editing session: starts the workers and the terminal, runs the event
//! loop, and puts everything away again.

use std::fs::File;
use std::io::{BufWriter, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use std::{env, io, thread};

use crossterm::{event as ct, terminal};
use flash_app::io::{Done, Io};
use flash_app::latency::{
    LspTimes, MAX_SAMPLES, PickCounts, RunCounts, Stages, WakeCount, event_time,
};
use flash_app::picker::PickerWorker;
use flash_app::plugins::Plugins;
use flash_app::requests::{self, Settings};
use flash_app::runner::Runner;
use flash_app::searcher::Searcher;
use flash_app::source::{Polled, Source, Threaded, Waker};
use flash_app::wasm_plugins::WasmPlugins;
use flash_core::trace::{TRACE_VERSION, TraceEntry, TraceHeader, TraceSource, TraceWriter};
use flash_core::{Document, Editor, Effects, Event, Owner, Timestamp, file, trace};
use flash_lsp::{Lsp, LspEvent};
use flash_syntax::SyntaxWorker;
use flash_term::terminal as term;
use signal_hook::consts::signal::{SIGCONT, SIGHUP, SIGINT, SIGSTOP, SIGTERM, SIGTSTP, SIGWINCH};
use signal_hook::iterator::Signals;

use super::append_line;
use super::event_loop::{Workers, event_loop};

/// How long exit waits for a save still being written.
const IO_EXIT_WAIT: Duration = Duration::from_secs(30);

/// How long quitting waits for the language servers to stop (each is
/// killed a second after `exit`).
const LSP_EXIT_WAIT: Duration = Duration::from_secs(2);

/// How the editor ended.
pub(super) enum Exit {
    Quit,
    /// Terminated by this signal (exit status 128 + signal).
    Signal(i32),
}

/// One message to the main loop.
pub(super) enum Msg {
    Input(ct::Event, Instant),
    InputError(io::Error),
    Signal(i32),
    /// A save or open finished on the I/O worker.
    Io(Done),
    /// A search finished on the search worker.
    Search(flash_core::SearchDone),
    /// A parse and highlight finished on the syntax worker.
    Syntax(flash_core::syntax::SyntaxDone),
    /// From the language servers.
    Lsp(LspEvent),
    /// The runner has output or results: at most one is queued at a time.
    Run,
    /// The picker worker has a result: at most one is queued at a time.
    Picker,
    /// A plugin's file operation finished.
    Files(flash_app::files::Done),
    /// A plugin's program finished.
    Procs(flash_app::procs::Done),
    /// A plugin job's output or exit.
    Job(Owner, u64, flash_core::procjob::JobEvent),
    /// A plugin watch's batch of events.
    Watch(Owner, u64, Vec<flash_core::fsjob::WatchEvent>),
    /// A plugin terminal drew or its program ended.
    Term(flash_app::terminals::TermMsg),
}

pub(super) fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// The document to start with, before the config is read.
enum Initial {
    /// A file, loaded with the line ending it has.
    Loaded(Box<Document>),
    /// A new empty document (a scratch one, or a file that does not exist
    /// yet), made once the config has set the default line ending
    /// ([`Editor::new_document`]).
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

pub(super) fn run(path: Option<&Path>, settings: &Settings) -> Result<Exit, String> {
    // An output file replaces what is there: never the document, the config
    // or the init script.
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
                && flash_app::files::same_file(Path::new(&out), input)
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
    editor.set_clipboard_reader(flash_app::clipboard::enable());
    // `~` in a file name (`g f`); a replay leaves it literal, so it does
    // not depend on the machine.
    editor.set_home_dir(
        env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(Into::into),
    );
    // Where a command runs when the focused document has no directory.
    editor.set_working_dir(env::current_dir().ok());
    // Languages parsed on the syntax worker.
    for info in flash_syntax::languages() {
        editor
            .register_language(info, Owner::BUILTIN)
            .expect("the built-in owner is never retired");
    }
    // The bundled plugins, before the config: an entry for one needs no
    // path.
    flash_app::bundled::register(&mut editor);
    let (_, config_hash) = requests::load_config(&mut editor, settings);
    let document = match initial {
        Initial::Loaded(document) => *document,
        Initial::New(path) => editor.new_document(path),
    };

    // The trace's header describes the starting document as it was read; it
    // is written once the init script's plugins have loaded, so its
    // fingerprint covers them.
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
    // Bundled plugins' editable copies.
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
    // Where keys come from: a poll on the main thread over the terminal and
    // a wake pipe the senders write to, or (`FLASH_INPUT=thread`) an input
    // thread and the channel.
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
    // started only for documents attached with `lsp` on.
    let lsp = {
        let send = sender(&tx);
        Lsp::spawn(
            move |event| send(Msg::Lsp(event)),
            flash_lsp::Options::default(),
        )
        .map_err(|e| format!("language server thread: {e}"))?
    };
    // Picker ranking, walks, searches and previews, latest wins; one wake
    // queued at most, counted as the runner's are.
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
    // Saves and opens run here, off the main loop.
    let mut io_worker = {
        let send = sender(&tx);
        Io::spawn(move |done| send(Msg::Io(done))).map_err(|e| format!("I/O thread: {e}"))?
    };
    // Plugins' file operations.
    let files_worker = {
        let send = sender(&tx);
        flash_app::files::Files::spawn(move |done| send(Msg::Files(done)))
            .map_err(|e| format!("plugin files thread: {e}"))?
    };
    // Plugin programs, each on a thread of its own; until here (startup)
    // they run at once.
    {
        let send = sender(&tx);
        plugins.set_procs(flash_app::procs::Procs::new(move |done| {
            send(Msg::Procs(done))
        }));
        let send = sender(&tx);
        plugins.set_jobs(flash_app::procs::Jobs::new(move |owner, id, event| {
            send(Msg::Job(owner, id, event))
        }));
        // File watches: without inotify, `ed:watch` says so.
        let send = sender(&tx);
        match flash_app::watch::Watcher::spawn(move |owner, id, events| {
            send(Msg::Watch(owner, id, events))
        }) {
            Ok(watcher) => plugins.set_watcher(watcher),
            Err(e) => {
                editor.notify(format_args!("file watching is off: {e}"));
            }
        }
        // Plugin terminals.
        let send = sender(&tx);
        plugins.set_terminals(flash_app::terminals::Terminals::new(move |msg| {
            send(Msg::Term(msg))
        }));
    }
    // Shell runs. Its wake runs under the runner's lock: the send never
    // blocks and never calls back into the runner. Each wake is counted as
    // it is sent and as the main loop receives it.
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
    // last timing, for the status readout.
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
    // What the runner's output did to the frames.
    let mut run_counts = RunCounts::default();
    // What the picker worker's results did.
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
    // a save still being written finishes before the process exits, with a
    // line saying so.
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
        // the ones it asked for (a missing plugin was reported as
        // measured).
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
pub(super) fn suspend() -> io::Result<()> {
    term::restore();
    signal_hook::low_level::raise(SIGSTOP)?;
    term::enter()
}

/// After the process was stopped and continued: a resize while it was
/// stopped went to the foreground job (the shell), never here, so the
/// terminal is asked for its size again. A changed size is handled as a
/// [`Event::Resize`] and recorded like any input.
pub(super) fn resync_size(
    editor: &mut Editor,
    session: Instant,
    entries: &mut Vec<TraceEntry>,
) -> Effects {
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
pub(super) struct Recording {
    writer: Option<TraceWriter<BufWriter<File>>>,
    error: Option<String>,
}

/// Writes `entries` to the trace (after the frame is flushed, so
/// recording is not in the latency). A write error stops recording.
pub(super) fn record(entries: &mut Vec<TraceEntry>, recording: &mut Recording) {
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
