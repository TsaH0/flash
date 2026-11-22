//! The compile runner's editor side (Stage 11c-1; DECISIONS 092, 093):
//! `space x`, the read-only `*compilation*` document, recompile and stop,
//! like Emacs's `M-x compile`.
//!
//! The core runs nothing. Starting a run queues [`Request::Compile`];
//! the frontend's runner sends the output back through
//! [`Editor::run_output`] in pieces, the last carrying the run's end.
//! One compile runs at a time: starting another while one runs asks
//! first, and on yes queues [`Request::StopRun`] for the old one, whose
//! later output is ignored by its id.
//!
//! The output is written with [`Document::append_untracked`]: no undo
//! history, no modified state, and no view follows it (Emacs's default,
//! `compilation-scroll-output` nil). A new run replaces the text with
//! [`Document::reset_untracked`], so the history keeps one root node.
//!
//! [`Document::append_untracked`]: crate::Document::append_untracked
//! [`Document::reset_untracked`]: crate::Document::reset_untracked

use std::path::{Path, PathBuf};

use super::builtin::Body;
use super::prompt::{PromptKind, ShellAction};
use super::{DocumentId, Editor, EditorEvent, Effects, Request, ViewId};
use crate::run::{
    CompileJob, ERROR_SCAN_MAX, FilterDone, RUN_OUTPUT_CAP, RunEnd, RunExit, RunId, RunUpdate,
    format_elapsed,
};
use crate::selection::Selection;

/// The output document's name (shown where a path would be).
pub(crate) const COMPILATION_NAME: &str = "*compilation*";

/// What a shell command says during a macro replay, which cannot wait
/// for it (as tree-sitter objects, DECISIONS 079).
const REFUSED_IN_MACRO: &str = "shell commands do not run in macros";

/// The last compile: the one running, or the one that ran.
#[derive(Debug, Clone)]
pub(crate) struct Compilation {
    id: RunId,
    doc: DocumentId,
    command: String,
    dir: PathBuf,
    running: bool,
    /// The output's last line while its newline has not arrived, kept up
    /// to [`ERROR_SCAN_MAX`] bytes: empty exactly when the output so far
    /// ends with a newline (or is empty).
    pending_line: String,
}

impl Compilation {
    /// Notes `text`, the next piece of output, for the line it leaves
    /// open.
    fn note_output(&mut self, text: &str) {
        let tail = match text.rfind('\n') {
            Some(at) => {
                self.pending_line.clear();
                &text[at + 1..]
            }
            None => text,
        };
        let room = ERROR_SCAN_MAX.saturating_sub(self.pending_line.len());
        let mut end = tail.len().min(room);
        while !tail.is_char_boundary(end) {
            end -= 1;
        }
        // Empty, the room is the whole cap, so an open line's first
        // character always fits: the line stays non-empty while open.
        self.pending_line.push_str(&tail[..end]);
    }
}

/// The finish line's text for `end`.
fn finish_text(end: &RunEnd) -> String {
    let t = format_elapsed(end.elapsed);
    match &end.exit {
        RunExit::Code(0) => format!("finished in {t}"),
        RunExit::Code(n) => format!("exited with status {n} in {t}"),
        RunExit::Stopped => format!("stopped in {t}"),
        RunExit::Signal(n) => format!("killed by signal {n} in {t}"),
        RunExit::SpawnFailed(e) => format!("could not start sh: {e}"),
    }
}

impl Editor {
    /// Sets Flash's working directory: where a command runs when the
    /// focused document has no directory, and what a relative document
    /// path is relative to (the frontend sets it; the core reads no
    /// environment).
    pub fn set_working_dir(&mut self, dir: Option<PathBuf>) {
        self.working_dir = dir;
    }

    /// The `*compilation*` document, once a compile has run (shown or
    /// not).
    pub fn compilation_doc(&self) -> Option<DocumentId> {
        self.compilation
            .as_ref()
            .map(|c| c.doc)
            .filter(|&d| self.documents.contains_key(d))
    }

    /// The compile running, if one is.
    pub fn compile_running(&self) -> Option<RunId> {
        self.compilation
            .as_ref()
            .filter(|c| c.running)
            .map(|c| c.id)
    }

    /// Takes output of a compile ([`Request::Compile`]): appended to
    /// `*compilation*`, and with the run's end, the cut note if output
    /// was dropped and the finish line, which the status line repeats.
    /// Updates of any run but the one running are ignored.
    pub fn run_output(&mut self, update: RunUpdate) -> Effects {
        self.delivering(|ed| ed.apply_run_output(update))
    }

    /// A selection filter's result ([`Request::Filter`]). Filters arrive
    /// in Stage 11c-1 Task 5; until then every result is ignored.
    pub fn filter_done(&mut self, _done: FilterDone) -> Effects {
        Effects::default()
    }

    /// Whether `doc` is the compilation's output.
    pub(crate) fn is_compilation(&self, doc: DocumentId) -> bool {
        self.compilation.as_ref().is_some_and(|c| c.doc == doc)
    }

    /// Whether the compilation key layer applies: the focused view shows
    /// `*compilation*` in normal mode and no prompt is open.
    pub(crate) fn compilation_layer(&self) -> bool {
        self.prompt.is_none()
            && self
                .focus
                .and_then(|f| self.views.get(f))
                .is_some_and(|v| v.mode == super::ModeId::NORMAL && self.is_compilation(v.doc))
    }

    /// `space x`: asks for a command, the last one already typed.
    fn compile_prompt(&mut self) -> Effects {
        let last = self
            .compilation
            .as_ref()
            .map(|c| c.command.clone())
            .unwrap_or_default();
        self.open_prompt_with(PromptKind::Shell(ShellAction::Compile), "compile: ", last)
    }

    /// Enter in the compile prompt: runs `command` in the focused
    /// document's directory, else the working directory (decision 7).
    /// In the output pane, that is the last run's directory.
    pub(crate) fn compile_command(&mut self, command: &str) -> Effects {
        let dir = self.run_dir();
        self.request_compile(command.to_owned(), dir)
    }

    /// `R`, `:recompile`: the last command again, in its directory.
    fn recompile(&mut self) -> Effects {
        match &self.compilation {
            Some(c) => {
                let (command, dir) = (c.command.clone(), c.dir.clone());
                self.request_compile(command, dir)
            }
            None if self.replaying() => self.notify(REFUSED_IN_MACRO),
            None => self.notify("no command to run again"),
        }
    }

    /// `C-c` in the output pane, `:compile-stop`.
    fn compile_stop(&mut self) -> Effects {
        match self.compile_running() {
            Some(id) => {
                self.request(Request::StopRun(id));
                Effects {
                    requests: true,
                    ..Effects::default()
                }
            }
            None => self.notify("no command is running"),
        }
    }

    /// `ret` in the output pane. Error lines are found in Task 4.
    fn compile_goto_error(&mut self) -> Effects {
        self.notify("no error on this line")
    }

    /// Runs `command` in `dir`, asking first if a compile is running.
    fn request_compile(&mut self, command: String, dir: PathBuf) -> Effects {
        if self.replaying() {
            return self.notify(REFUSED_IN_MACRO);
        }
        if self.compile_running().is_some() {
            return self.open_prompt(
                PromptKind::StopRun { command, dir },
                "a command is running; stop it? (y/n) ",
            );
        }
        self.start_compile(command, dir)
    }

    /// Yes to the stop-first question: the running compile is stopped,
    /// then `command` runs.
    pub(crate) fn stop_and_compile(&mut self, command: String, dir: PathBuf) -> Effects {
        if self.replaying() {
            return self.notify(REFUSED_IN_MACRO);
        }
        if let Some(id) = self.compile_running() {
            self.request(Request::StopRun(id));
        }
        self.start_compile(command, dir)
    }

    /// Queues the compile, writes the first line into `*compilation*`
    /// (made, or emptied, for it), and shows the output pane below the
    /// focused pane without focusing it (decision 6).
    fn start_compile(&mut self, command: String, dir: PathBuf) -> Effects {
        let id = RunId(self.next_run);
        self.next_run += 1;
        let first = format!("$ {command}  # in {}\n", self.shown_dir(&dir));
        let doc = match self.compilation_doc() {
            Some(doc) => doc,
            None => {
                let mut document = self.new_document(None);
                document.set_name(Some(COMPILATION_NAME.to_owned()));
                document.set_read_only(true);
                self.insert_document(document)
            }
        };
        let mut views = Vec::new();
        if let Some(d) = self.documents.get_mut(doc) {
            let from = d.revision();
            let to = d.reset_untracked(&first);
            views.extend(d.views());
            // Every view of it starts at the top, as the new text does.
            for &v in &views {
                let _ = d.set_selection(v, Selection::point(0));
            }
            self.emit(EditorEvent::DocumentChanged { doc, from, to });
        }
        for &v in &views {
            if let Some(view) = self.views.get_mut(v) {
                (view.top, view.top_row, view.left) = (0, 0, 0);
            }
            self.emit(EditorEvent::SelectionChanged { view: v });
        }
        self.compilation = Some(Compilation {
            id,
            doc,
            command: command.clone(),
            dir: dir.clone(),
            running: true,
            pending_line: String::new(),
        });
        self.request(Request::Compile(CompileJob { id, command, dir }));
        let resize = self.show_compilation(doc);
        Effects {
            text: true,
            selection: true,
            scroll: true,
            resize,
            requests: true,
            ..Effects::default()
        }
    }

    /// Shows `doc` in a pane split below the focused one unless a pane
    /// shows it already; focus stays. A view of it off screen is reused.
    /// Returns whether the panes changed.
    fn show_compilation(&mut self, doc: DocumentId) -> bool {
        if self.shown(doc) {
            return false;
        }
        let hidden = self
            .views
            .iter()
            .find(|(_, v)| v.doc == doc)
            .map(|(id, _)| id);
        let view = match hidden {
            Some(view) => view,
            None => match self.new_view(doc) {
                Ok(view) => view,
                Err(_) => return false,
            },
        };
        let at = self.focus.filter(|&f| self.tiling.contains(f));
        match at {
            Some(at) if self.tiling.split(at, view, false) => {}
            _ => {
                self.tiling.set_only(view);
                self.focus_to(Some(view));
            }
        }
        self.relayout();
        if hidden.is_none() {
            self.emit(EditorEvent::ViewOpened { view });
        }
        self.enforce_min(view);
        true
    }

    /// Whether a pane on screen shows `doc`.
    fn shown(&self, doc: DocumentId) -> bool {
        self.tiles
            .iter()
            .any(|&(v, _)| self.views.get(v).is_some_and(|v| v.doc == doc))
    }

    fn apply_run_output(&mut self, update: RunUpdate) -> Effects {
        let Some(c) = self
            .compilation
            .as_mut()
            .filter(|c| c.running && c.id == update.id)
        else {
            return Effects::default();
        };
        let doc = c.doc;
        let mut piece = update.text;
        c.note_output(&piece);
        let mut message = None;
        if let Some(end) = &update.end {
            c.running = false;
            if !c.pending_line.is_empty() {
                piece.push('\n');
                c.pending_line.clear();
            }
            if end.dropped > 0 {
                piece.push_str(&format!(
                    "output cut at {} MiB: {} bytes not shown\n",
                    RUN_OUTPUT_CAP >> 20,
                    end.dropped
                ));
            }
            let finish = finish_text(end);
            message = Some(format!("{}: {finish}", c.command));
            piece.push_str(&finish);
            piece.push('\n');
        }
        let mut changed = false;
        if let Some(d) = self.documents.get_mut(doc) {
            let from = d.revision();
            let to = d.append_untracked(&piece);
            if to != from {
                changed = true;
                self.emit(EditorEvent::DocumentChanged { doc, from, to });
            }
        }
        Effects {
            text: changed && self.shown(doc),
            message: message.is_some() && self.report(message),
            ..Effects::default()
        }
    }

    /// Where a command typed now runs: the focused document's directory,
    /// relative paths under the working directory; else the working
    /// directory. In the output pane, the last run's directory.
    fn run_dir(&self) -> PathBuf {
        let focused = self.focus.and_then(|v| self.views.get(v)).map(|v| v.doc);
        if let Some(c) = self.compilation.as_ref().filter(|c| Some(c.doc) == focused) {
            return c.dir.clone();
        }
        let parent = focused
            .and_then(|d| self.documents.get(d))
            .and_then(|d| d.path())
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty());
        match (parent, &self.working_dir) {
            (Some(p), Some(base)) if p.is_relative() => base.join(p),
            (Some(p), _) => p.to_path_buf(),
            (None, Some(base)) => base.clone(),
            (None, None) => PathBuf::from("."),
        }
    }

    /// `dir` as the first line shows it: the home directory as `~`.
    fn shown_dir(&self, dir: &Path) -> String {
        match self.home_dir.as_deref().map(|home| dir.strip_prefix(home)) {
            Some(Ok(rest)) if rest.as_os_str().is_empty() => "~".to_owned(),
            Some(Ok(rest)) => format!("~/{}", rest.display()),
            _ => dir.display().to_string(),
        }
    }

    /// What a refused commit to `view`'s document says: a read-only
    /// document by name (`*compilation* is read-only`).
    pub(crate) fn commit_error_text(
        &self,
        view: ViewId,
        error: &crate::document::CommitError,
    ) -> String {
        let name = self
            .views
            .get(view)
            .and_then(|v| self.documents.get(v.doc))
            .and_then(|d| {
                d.name()
                    .map(str::to_owned)
                    .or_else(|| d.path().map(|p| p.display().to_string()))
            });
        match (error, name) {
            (crate::document::CommitError::ReadOnly, Some(name)) => {
                format!("{name} is read-only")
            }
            _ => error.to_string(),
        }
    }
}

/// The compile commands (decision 1).
pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "compile",
        "Run a shell command; its output fills *compilation* (space x).",
        |ed, _| ed.compile_prompt(),
    ),
    (
        "recompile",
        "Run the last compile's command again, in its directory.",
        |ed, _| ed.recompile(),
    ),
    (
        "compile-stop",
        "Stop the running compile (SIGTERM, then SIGKILL after 2 s).",
        |ed, _| ed.compile_stop(),
    ),
    (
        "compile-goto-error",
        "Open the error named on the cursor's line of *compilation*.",
        |ed, _| ed.compile_goto_error(),
    ),
];
