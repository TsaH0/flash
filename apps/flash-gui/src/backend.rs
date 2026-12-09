//! The editor and its workers for the GUI: the same workers the terminal
//! binary runs (`flash_app`, `flash_syntax`, `flash_lsp`), each message
//! handled as `apps/flash`'s main loop handles it, with every worker's
//! send waking the `winit` event loop through its proxy.

use std::env;
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use flash_app::files::{Done as FilesDone, Files};
use flash_app::io::{Done as IoDone, Io};
use flash_app::picker::PickerWorker;
use flash_app::plugins::Plugins;
use flash_app::procs::{Done as ProcsDone, Jobs, Procs};
use flash_app::requests::{self, Outcome, Settings};
use flash_app::runner::Runner;
use flash_app::searcher::Searcher;
use flash_app::terminals::{TermMsg, Terminals};
use flash_app::wasm_plugins::WasmPlugins;
use flash_app::watch::Watcher;
use flash_core::{
    ClipboardReader, Context, Document, Editor, Effects, Event, IoAnswer, Owner, RUN_TAKE_MAX,
    Request, Timestamp, file,
};
use flash_lsp::{Lsp, LspEvent};
use flash_syntax::SyntaxWorker;
use winit::event_loop::EventLoopProxy;

/// How long quitting waits for saves still running (as `apps/flash`).
const IO_EXIT_WAIT: Duration = Duration::from_secs(30);
/// How long quitting waits for language servers to exit (as `apps/flash`).
const LSP_EXIT_WAIT: Duration = Duration::from_secs(2);

/// Sent to the event loop when a worker has something for the editor.
#[derive(Debug, Clone, Copy)]
pub struct GuiWake;

enum Msg {
    Io(IoDone),
    Search(flash_core::SearchDone),
    Syntax(flash_core::syntax::SyntaxDone),
    Lsp(LspEvent),
    Run,
    Picker,
    Files(FilesDone),
    Procs(ProcsDone),
    Job(Owner, u64, flash_core::procjob::JobEvent),
    Watch(Owner, u64, Vec<flash_core::fsjob::WatchEvent>),
    Term(TermMsg),
}

pub struct Backend {
    pub editor: Editor,
    session: Instant,
    settings: Settings,
    rx: mpsc::Receiver<Msg>,
    /// `None` only once [`Backend::shutdown`] has finished it.
    io: Option<Io>,
    searcher: Searcher,
    syntax: SyntaxWorker,
    lsp: Lsp,
    picker: PickerWorker,
    runner: Runner,
    plugins: Plugins,
    /// The plugin-first feature layer (keymaps, pickers, chrome), as in
    /// `apps/flash`.
    wasm_plugins: WasmPlugins,
    files: Files,
    /// Writes `+` and `*`; reads go through `clipboard_read`.
    clipboard: Option<arboard::Clipboard>,
    /// The reader the editor reads `+` and `*` through, also used for
    /// `Ctrl+Shift+V` ([`crate::clipboard`]).
    clipboard_read: ClipboardReader,
    /// The last runner (picker) take left output behind: take again
    /// without waiting for a wake (the workers send none until a take
    /// clears their flag).
    run_backlog: bool,
    pick_backlog: bool,
}

impl Backend {
    pub fn start(
        path: Option<&Path>,
        settings: Settings,
        (cols, rows): (u16, u16),
        proxy: EventLoopProxy<GuiWake>,
    ) -> Result<Self, String> {
        // As `apps/flash`'s `initial_document`: a file that is not there
        // yet is a new document with that path; any other error stops.
        let initial = match path {
            None => None,
            Some(p) => match file::load(p) {
                Ok(loaded) => Some(Document::from_loaded(loaded, p.to_path_buf())),
                Err(file::LoadError::NotFound) => None,
                Err(e) => return Err(format!("{}: {e}", p.display())),
            },
        };

        let mut editor = Editor::new_minimal(cols, rows);
        // Before the config and plugins run: they may read `+`.
        let clipboard_read = crate::clipboard::system();
        editor.set_clipboard_reader(Some(clipboard_read.clone()));
        editor.set_home_dir(
            env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(Into::into),
        );
        editor.set_working_dir(env::current_dir().ok());
        for info in flash_syntax::languages() {
            editor
                .register_language(info, Owner::BUILTIN)
                .expect("the built-in owner is never retired");
        }
        flash_app::bundled::register(&mut editor);
        // Errors in the config are reported in the editor, as in the TUI.
        let _ = requests::load_config(&mut editor, &settings);
        let document = match initial {
            Some(doc) => doc,
            None => editor.new_document(path.map(Path::to_path_buf)),
        };
        editor.open_document(document);

        // After the config: booting re-applies it, so its bindings to WASM
        // commands resolve (as in `apps/flash`).
        let mut wasm_plugins = WasmPlugins::default();
        wasm_plugins.boot(&mut editor);
        let mut plugins = Plugins::default();
        // Bundled plugins' editable copies (owner 2026-12-03).
        plugins.set_plugin_dir(flash_app::plugins::plugin_dir());
        plugins.load_init(&mut editor, settings.init.as_deref());
        plugins.serve_startup(&mut editor);

        let (tx, rx) = mpsc::channel::<Msg>();
        // `mpsc::Sender` is `Send + Sync`: each worker gets a clone.
        let sender = || {
            let tx = tx.clone();
            let proxy = proxy.clone();
            move |msg: Msg| {
                let sent = tx.send(msg).is_ok();
                if sent {
                    let _ = proxy.send_event(GuiWake);
                }
                sent
            }
        };

        let searcher = {
            let send = sender();
            Searcher::spawn(move |done| send(Msg::Search(done)))
                .map_err(|e| format!("search thread: {e}"))?
        };
        let syntax = {
            let send = sender();
            SyntaxWorker::spawn(move |done| send(Msg::Syntax(done)))
                .map_err(|e| format!("syntax thread: {e}"))?
        };
        let lsp = {
            let send = sender();
            Lsp::spawn(
                move |event| send(Msg::Lsp(event)),
                flash_lsp::Options::default(),
            )
            .map_err(|e| format!("language server thread: {e}"))?
        };
        let picker = {
            let send = sender();
            PickerWorker::spawn(move || send(Msg::Picker))
                .map_err(|e| format!("picker thread: {e}"))?
        };
        let io = {
            let send = sender();
            Io::spawn(move |done| send(Msg::Io(done))).map_err(|e| format!("I/O thread: {e}"))?
        };
        let files = {
            let send = sender();
            Files::spawn(move |done| send(Msg::Files(done)))
                .map_err(|e| format!("plugin files thread: {e}"))?
        };
        {
            let send = sender();
            plugins.set_procs(Procs::new(move |done| send(Msg::Procs(done))));
            let send = sender();
            plugins.set_jobs(Jobs::new(move |owner, id, event| {
                send(Msg::Job(owner, id, event))
            }));
            let send = sender();
            match Watcher::spawn(move |owner, id, events| send(Msg::Watch(owner, id, events))) {
                Ok(watcher) => plugins.set_watcher(watcher),
                Err(e) => {
                    editor.notify(format_args!("file watching is off: {e}"));
                }
            }
            let send = sender();
            plugins.set_terminals(Terminals::new(move |msg| send(Msg::Term(msg))));
        }
        let runner = {
            let send = sender();
            Runner::new(move || send(Msg::Run))
        };

        let mut backend = Self {
            editor,
            session: Instant::now(),
            settings,
            rx,
            io: Some(io),
            searcher,
            syntax,
            lsp,
            picker,
            runner,
            plugins,
            wasm_plugins,
            files,
            clipboard: arboard::Clipboard::new().ok(),
            clipboard_read,
            run_backlog: false,
            pick_backlog: false,
        };
        backend.dispatch_requests();
        Ok(backend)
    }

    fn now(&self) -> Timestamp {
        Timestamp::from_nanos(u64::try_from(self.session.elapsed().as_nanos()).unwrap_or(u64::MAX))
    }

    /// Feeds one event to the editor and serves what it asked for;
    /// whether the screen changed.
    pub fn handle_event(&mut self, event: &Event) -> bool {
        let now = self.now();
        let redraw = self.editor.handle_at(event, now).needs_redraw();
        self.dispatch_requests() | redraw
    }

    /// Runs command `name` (`count` times where it takes a count).
    pub fn run_named(&mut self, name: &str, count: usize) -> bool {
        let cx = Context {
            count: std::num::NonZeroUsize::new(count),
            ..Context::default()
        };
        let redraw = self.editor.run_named(name, &cx).needs_redraw();
        self.dispatch_requests() | redraw
    }

    /// Pastes the system clipboard's text; why not, when it cannot be
    /// read.
    pub fn paste_clipboard(&mut self) -> bool {
        match (self.clipboard_read)() {
            Ok(text) if text.is_empty() => false,
            Ok(text) => self.handle_event(&Event::Paste { text }),
            Err(e) => self.editor.notify(e).needs_redraw(),
        }
    }

    /// Once a frame, before drawing: every worker message waiting, a
    /// backlog left by the last take, fired timers, and plugin work, as
    /// the terminal binary's frame does; whether the screen changed.
    pub fn drain_background(&mut self) -> bool {
        let mut redraw = false;
        let mut run = std::mem::take(&mut self.run_backlog);
        let mut pick = std::mem::take(&mut self.pick_backlog);
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Run => {
                    self.runner.received();
                    run = true;
                }
                Msg::Picker => pick = true,
                msg => redraw |= self.apply(msg).needs_redraw(),
            }
        }
        // One take each a frame (`apps/flash`'s schedule).
        if run {
            redraw |= self.take_runs().needs_redraw();
            self.run_backlog = self.runner.has_more();
        }
        if pick {
            let (fx, more) = self.take_picks();
            redraw |= fx.needs_redraw();
            self.pick_backlog = more;
        }
        if let Some(deadline) = self.editor.deadline() {
            let now = self.now();
            if now >= deadline {
                redraw |= self.editor.tick_at(now).needs_redraw();
            }
        }
        redraw |= self.wasm_plugins.pump(&mut self.editor).needs_redraw();
        redraw |= self.plugins.resume_due(&mut self.editor).needs_redraw();
        redraw |= self
            .plugins
            .refresh_terminals(&mut self.editor)
            .needs_redraw();
        redraw |= self.dispatch_requests();
        redraw
    }

    /// Whether work is left for the next frame without any wake: a
    /// backlog, or plugin tasks ready to resume.
    pub fn has_work(&self) -> bool {
        self.run_backlog || self.pick_backlog || self.plugins.has_work(&self.editor)
    }

    /// After a frame is drawn: a garbage-collection step, and each
    /// terminal sized to its pane.
    pub fn post_frame(&mut self) {
        self.plugins.gc_step();
        self.plugins.sync_terminal_sizes(&self.editor);
    }

    /// When the editor's next timer is due.
    pub fn next_deadline(&self) -> Option<Instant> {
        let deadline = self.editor.deadline()?;
        let left = deadline.as_nanos().saturating_sub(self.now().as_nanos());
        Some(Instant::now() + Duration::from_nanos(left))
    }

    /// Quitting: saves still running finish (at most [`IO_EXIT_WAIT`]),
    /// then the language servers are asked to exit. Returns a warning if
    /// a save may be incomplete.
    pub fn shutdown(&mut self) -> Option<String> {
        let io = self.io.take()?;
        let rx = &self.rx;
        let finished = io.finish(
            &mut self.editor,
            |left| {
                let until = Instant::now() + left;
                loop {
                    let wait = until.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(wait) {
                        Ok(Msg::Io(done)) => return Some(done),
                        Ok(_) => {}
                        Err(_) => return None,
                    }
                }
            },
            IO_EXIT_WAIT,
        );
        self.lsp.shutdown(LSP_EXIT_WAIT);
        (!finished).then(|| {
            format!("a save was still running after {IO_EXIT_WAIT:?}; it may be incomplete")
        })
    }

    fn apply(&mut self, msg: Msg) -> Effects {
        match msg {
            Msg::Io(done) => match &mut self.io {
                Some(io) => io.complete(&mut self.editor, done),
                None => Effects::default(),
            },
            Msg::Search(done) => self.editor.search_done(done),
            Msg::Syntax(done) => self.editor.syntax_done(done),
            Msg::Lsp(event) => match event {
                LspEvent::Attached { doc, session } => self.editor.lsp_attached(doc, session),
                LspEvent::Capabilities {
                    doc,
                    session,
                    trigger_characters,
                    resolve_provider,
                } => self.editor.lsp_capabilities(
                    doc,
                    session,
                    trigger_characters,
                    resolve_provider,
                ),
                LspEvent::Features {
                    doc,
                    session,
                    features,
                } => self.editor.lsp_features(doc, session, features),
                LspEvent::DiagnosticsReady => {
                    let batches = self.lsp.take_diagnostics();
                    batches.into_iter().fold(Effects::default(), |fx, batch| {
                        fx.or(self.editor.lsp_diagnostics(batch))
                    })
                }
                LspEvent::Reply(reply) => self.editor.lsp_reply_outcome(reply).0,
                LspEvent::Stopped { doc, session } => self.editor.lsp_stopped(doc, session),
                LspEvent::Status(message) => self.editor.notify(message),
                LspEvent::Failed { doc, why } => self.editor.lsp_failed(doc, why),
            },
            // Resumed with the frame's other plugin work.
            Msg::Files(done) => {
                self.plugins.deliver_for(
                    &mut self.editor,
                    done.owner,
                    done.ticket,
                    IoAnswer::Fs(done.result),
                );
                Effects::default()
            }
            Msg::Procs(done) => {
                self.plugins.deliver_for(
                    &mut self.editor,
                    done.owner,
                    done.ticket,
                    done.answer,
                );
                Effects::default()
            }
            Msg::Job(owner, id, event) => {
                self.plugins.job_event(owner, id, event);
                Effects::default()
            }
            Msg::Watch(owner, id, events) => {
                self.plugins.watch_event(owner, id, events);
                Effects::default()
            }
            // Drawn at the frame's refresh.
            Msg::Term(TermMsg::Wakeup(_)) => Effects::default(),
            Msg::Term(TermMsg::Exit(doc, code)) => {
                self.plugins.terminal_exit(&mut self.editor, doc, code)
            }
            // Taken once a frame in `drain_background`.
            Msg::Run | Msg::Picker => Effects::default(),
        }
    }

    fn take_runs(&mut self) -> Effects {
        let taken = self.runner.take(RUN_TAKE_MAX);
        let mut fx = taken
            .update
            .map_or_else(Effects::default, |u| self.editor.run_output(u));
        for done in taken.filters {
            fx = fx.or(self.editor.filter_done(done));
        }
        fx
    }

    fn take_picks(&mut self) -> (Effects, bool) {
        let taken = self.picker.take();
        let mut fx = taken
            .matched
            .map_or_else(Effects::default, |done| self.editor.picker_matched(done));
        for batch in taken.items {
            fx = fx.or(self
                .editor
                .picker_items(batch.picker, batch.source, batch.items));
            if batch.cut {
                fx = fx.or(self.editor.picker_cut(batch.picker, batch.source));
            }
            if batch.done {
                fx = fx.or(self.editor.picker_listed(batch.picker, batch.source));
            }
        }
        if let Some(done) = taken.preview {
            fx = fx.or(self.editor.picker_preview(done));
        }
        (fx, taken.more)
    }

    /// Serves the editor's requests as `apps/flash`'s `handle_requests`
    /// does, but the clipboard goes to the system's (not OSC 52), and
    /// suspending is not offered. Whether the screen changed.
    fn dispatch_requests(&mut self) -> bool {
        let mut redraw = false;
        let mut sink = io::sink();
        for _ in 0..flash_app::replay::ROUNDS {
            let requests = self.editor.take_requests();
            if requests.is_empty() {
                break;
            }
            let mut served_plugin = false;
            for request in requests {
                let request = match request {
                    Request::Search(job) => {
                        self.searcher.submit(job);
                        continue;
                    }
                    Request::Syntax(job) => {
                        self.syntax.submit(job);
                        continue;
                    }
                    Request::SyntaxClose(doc) => {
                        self.syntax.close(doc);
                        continue;
                    }
                    Request::Compile(job) => {
                        self.runner.compile(job);
                        continue;
                    }
                    Request::Filter(job) => {
                        self.runner.filter(job);
                        continue;
                    }
                    Request::StopRun(id) => {
                        self.runner.stop(id);
                        continue;
                    }
                    Request::PickerMatch(job) => {
                        self.picker.submit_match(job);
                        continue;
                    }
                    Request::PickerWalk(job) => {
                        self.picker.submit_walk(job);
                        continue;
                    }
                    Request::PickerPreview(job) => {
                        self.picker.submit_preview(job);
                        continue;
                    }
                    Request::PickerSearch(job) => {
                        self.picker.submit_search(job);
                        continue;
                    }
                    Request::TerminalInput { doc, bytes } => {
                        self.plugins.terminal_write(doc, bytes);
                        continue;
                    }
                    Request::TerminalClose { doc } => {
                        self.plugins.terminal_close(doc);
                        continue;
                    }
                    Request::Clipboard { text } => {
                        let set = self
                            .clipboard
                            .as_mut()
                            .is_some_and(|cb| cb.set_text(text).is_ok());
                        if !set {
                            redraw |= self
                                .editor
                                .notify("the system clipboard is not available")
                                .needs_redraw();
                        }
                        continue;
                    }
                    other => other,
                };
                let call = match &request {
                    Request::LspCall(c) => Some(c.id),
                    _ => None,
                };
                let request = match self.lsp.handle(request) {
                    flash_lsp::Handled::Queued => continue,
                    flash_lsp::Handled::Busy { .. } => {
                        if let Some(id) = call {
                            self.editor.plugin_lsp_refused(id, "language server busy");
                        }
                        redraw |= self.editor.notify("language server busy").needs_redraw();
                        continue;
                    }
                    flash_lsp::Handled::NotLsp(request) => request,
                };
                let request = match &mut self.io {
                    Some(io) => match io.submit(&mut self.editor, request) {
                        Ok(fx) => {
                            redraw |= fx.needs_redraw();
                            continue;
                        }
                        Err(request) => request,
                    },
                    None => request,
                };
                let request = match request {
                    Request::Plugin { by, op } => {
                        served_plugin = true;
                        redraw |= self.plugins.serve(&mut self.editor, by, op).needs_redraw();
                        continue;
                    }
                    Request::PluginIo { by, ticket, op } => {
                        redraw |= self
                            .plugins
                            .serve_io(&mut self.editor, by, ticket, op, Some(&self.files))
                            .needs_redraw();
                        continue;
                    }
                    other => other,
                };
                match requests::execute(&mut self.editor, request, &mut sink, &self.settings) {
                    Ok(Outcome::Done(fx)) => redraw |= fx.needs_redraw(),
                    Ok(Outcome::Suspend) => {
                        redraw |= self
                            .editor
                            .notify("suspend is not available in the GUI")
                            .needs_redraw();
                    }
                    Err(e) => redraw |= self.editor.notify(e).needs_redraw(),
                }
            }
            if !served_plugin {
                break;
            }
        }
        // A `:set` or a config reload of a limit option applies before the
        // next plugin entry.
        self.plugins.sync_limits(&self.editor);
        self.plugins.sync_working_dir(&self.editor);
        redraw
    }
}
