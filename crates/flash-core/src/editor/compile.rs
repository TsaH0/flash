//! The compile runner's editor side (Stage 11c-1; DECISIONS 092-094):
//! `space x`, the read-only `*compilation*` document, recompile and stop,
//! and its error lines with `ret`, `] q` and `[ q`, like Emacs's
//! `M-x compile` and `next-error`.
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

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::builtin::Body;
use super::prompt::{PromptKind, ShellAction};
use super::{
    DocumentId, Editor, EditorError, EditorEvent, Effects, LineCol, OpenTarget, Owner, Place,
    Request, ViewId,
};
use crate::Assoc;
use crate::marker::{MarkerId, MarkerSpec, Namespace, OnDelete, ScopeId};
use crate::run::{
    CompileJob, ERROR_SCAN_MAX, RUN_OUTPUT_CAP, RunEnd, RunExit, RunId, RunUpdate, format_elapsed,
    parse_error_prefix,
};
use crate::selection::Selection;

/// The output document's name (shown where a path would be).
pub(crate) const COMPILATION_NAME: &str = "*compilation*";

/// The namespace of the output's error markers.
pub(crate) const COMPILE_NAMESPACE: &str = "compile";

/// What a shell command says during a macro replay, which cannot wait
/// for it (as tree-sitter objects, DECISIONS 079).
pub(super) const REFUSED_IN_MACRO: &str = "shell commands do not run in macros";

/// The decoration of the output's error lines, and of the current one.
const ERROR_SCOPE: &str = "ui.compile.error";
const CURRENT_SCOPE: &str = "ui.compile.current";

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
    /// More of the open line came than `pending_line` keeps (from then on
    /// none of it is kept), and whether that more began with a digit.
    pending_cut: Option<bool>,
    /// The output line `pending_line` belongs to (the header's lines come
    /// first, never parsed: one, unless the directory has a newline).
    open_line: usize,
    /// The error lines found so far, in output order.
    errors: Vec<OutputError>,
    /// The error `] q` / `[ q` / `ret` last went to.
    current: Option<usize>,
    /// Each path text the run's error lines named, and its file: each is
    /// resolved once, and the errors naming it share one copy of it.
    paths: HashMap<Box<str>, Rc<Path>>,
}

#[cfg(test)]
impl Compilation {
    /// The errors' files, in output order (tests).
    pub(super) fn error_paths(&self) -> impl Iterator<Item = &Path> {
        self.errors.iter().map(|e| &*e.path)
    }
}

/// An output line that names a place.
#[derive(Debug, Clone)]
pub(crate) struct OutputError {
    /// The output line.
    line: usize,
    /// The file: a relative path joined to the run's directory, shared
    /// with the errors before and after it that name the same file.
    path: Rc<Path>,
    line_no: u32,
    col: Option<u32>,
    /// The line's decoration (`ui.compile.error`, or `ui.compile.current`).
    marker: MarkerId,
}

/// A place found in a line of output, before its marker exists.
struct Found {
    line: usize,
    path: Rc<Path>,
    at: LineCol,
}

impl Compilation {
    /// Takes `text`, the next piece of output: each line it completes is
    /// parsed once, from its first [`ERROR_SCAN_MAX`] bytes, and the
    /// places found are returned.
    fn take_lines(&mut self, text: &str) -> Vec<Found> {
        let mut found = Vec::new();
        for segment in text.split_inclusive('\n') {
            let (body, done) = match segment.strip_suffix('\n') {
                Some(body) => (body, true),
                None => (segment, false),
            };
            if self.pending_cut.is_none() {
                let room = ERROR_SCAN_MAX.saturating_sub(self.pending_line.len());
                let mut end = body.len().min(room);
                while !body.is_char_boundary(end) {
                    end -= 1;
                }
                // Empty, the room is the whole cap, so an open line's first
                // character always fits: the line stays non-empty while open.
                self.pending_line.push_str(&body[..end]);
                if end < body.len() {
                    self.pending_cut = Some(body.as_bytes()[end].is_ascii_digit());
                }
            }
            if !done {
                continue;
            }
            let line = &self.pending_line;
            let (line, digit_follows) = match (self.pending_cut, line.strip_suffix('\r')) {
                (None, Some(body)) => (body, false),
                (cut, _) => (line.as_str(), cut == Some(true)),
            };
            if let Some(place) = parse_error_prefix(line, digit_follows) {
                let path = match self.paths.get(place.path) {
                    Some(path) => Rc::clone(path),
                    None => {
                        let path: Rc<Path> = error_path(&self.dir, place.path).into();
                        self.paths.insert(place.path.into(), Rc::clone(&path));
                        path
                    }
                };
                found.push(Found {
                    line: self.open_line,
                    path,
                    at: LineCol {
                        line: place.line,
                        col: place.col,
                    },
                });
            }
            self.pending_line.clear();
            self.pending_cut = None;
            self.open_line += 1;
        }
        found
    }
}

/// An error's file: `path` as it is if absolute, else joined to the run's
/// directory `dir`, without `.` components.
fn error_path(dir: &Path, path: &str) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        dir.join(path).components().collect()
    }
}

/// An error line's marker over `range` (a line's content) in `ns`,
/// decorated with `decoration`.
fn line_marker(range: Range<usize>, ns: Namespace, decoration: ScopeId) -> MarkerSpec {
    MarkerSpec {
        start_gravity: Assoc::After,
        end_gravity: Assoc::Before,
        on_delete: OnDelete::Invalidate,
        decoration: Some(decoration),
        ..MarkerSpec::new(range.start, range.end, ns, Owner::BUILTIN)
    }
}

/// The finish line's text for `end`, of a run in `dir`.
fn finish_text(end: &RunEnd, dir: &Path) -> String {
    let t = format_elapsed(end.elapsed);
    match &end.exit {
        RunExit::Code(0) => format!("finished in {t}"),
        RunExit::Code(n) => format!("exited with status {n} in {t}"),
        RunExit::Stopped => format!("stopped in {t}"),
        RunExit::Signal(n) => format!("killed by signal {n} in {t}"),
        RunExit::SpawnFailed(e) => format!("could not start sh in {}: {e}", dir.display()),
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

    /// A new run's number: compiles and filters share the count.
    pub(super) fn next_run_id(&mut self) -> RunId {
        let id = RunId(self.next_run);
        self.next_run += 1;
        id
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

    /// `ret` in the output pane: the error on the cursor's line.
    fn compile_goto_error(&mut self) -> Effects {
        let line = self
            .focus
            .filter(|&v| {
                self.views
                    .get(v)
                    .is_some_and(|v| self.is_compilation(v.doc))
            })
            .and_then(|v| {
                let at = self.cursor_position(v)?;
                self.view_document(v)?.1.text().line_of_offset(at).ok()
            });
        let index = line.and_then(|line| {
            let c = self.compilation.as_ref()?;
            c.errors.binary_search_by_key(&line, |e| e.line).ok()
        });
        match index {
            Some(index) => self.visit_error(index),
            None => self.notify("no error on this line"),
        }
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
        let id = self.next_run_id();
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
        let ns = self.namespace(COMPILE_NAMESPACE);
        let mut markers = false;
        if let Some(d) = self.documents.get_mut(doc) {
            // The old run's error lines go with its text.
            markers = d.remove_markers_where(|m| Some(m.namespace) == ns) > 0;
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
        // A load still under way for the last run's errors is superseded.
        self.error_visit += 1;
        self.compilation = Some(Compilation {
            id,
            doc,
            command: command.clone(),
            dir: dir.clone(),
            running: true,
            pending_line: String::new(),
            pending_cut: None,
            open_line: first.matches('\n').count(),
            errors: Vec::new(),
            current: None,
            paths: HashMap::new(),
        });
        self.request(Request::Compile(CompileJob { id, command, dir }));
        let resize = self.show_compilation(doc);
        Effects {
            text: true,
            selection: true,
            scroll: true,
            resize,
            requests: true,
            markers,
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
        let mut found = c.take_lines(&piece);
        let mut message = None;
        if let Some(end) = &update.end {
            c.running = false;
            // The end closes the open line, which is parsed then unless
            // the cap cut it (the place may have gone on: `x.c:1` of
            // `x.c:12`); the cut note and the finish line are not.
            if !c.pending_line.is_empty() {
                piece.push('\n');
                if end.dropped == 0 {
                    found.extend(c.take_lines("\n"));
                }
            }
            if end.dropped > 0 {
                piece.push_str(&format!(
                    "output cut at {} MiB: {} bytes not shown\n",
                    RUN_OUTPUT_CAP >> 20,
                    end.dropped
                ));
            }
            let finish = finish_text(end, &c.dir);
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
        let markers = self.add_errors(doc, found);
        Effects {
            text: changed && self.shown(doc),
            message: message.is_some() && self.report(message),
            markers,
            ..Effects::default()
        }
    }

    /// Records the errors `found` in `doc`'s output, each line decorated
    /// with `ui.compile.error`. Whether a marker was added.
    fn add_errors(&mut self, doc: DocumentId, found: Vec<Found>) -> bool {
        if found.is_empty() {
            return false;
        }
        // The namespace and the scope once, not per line.
        let Some(ns) = self.namespace(COMPILE_NAMESPACE) else {
            return false;
        };
        let decoration = self.scope(ERROR_SCOPE);
        let Some(text) = self.documents.get(doc).map(|d| d.text()) else {
            return false;
        };
        // Found in output order: the lines' ranges in one pass over the
        // text just appended.
        let lines: Vec<usize> = found.iter().map(|f| f.line).collect();
        let specs: Vec<MarkerSpec> = text
            .line_ranges(&lines)
            .into_iter()
            .flatten()
            .map(|range| line_marker(range, ns, decoration))
            .collect();
        if specs.is_empty() || specs.len() != found.len() {
            debug_assert!(specs.is_empty(), "an error line outside the output");
            return false;
        }
        let ids = match self.add_markers(doc, specs) {
            Ok(ids) => ids,
            Err(e) => {
                debug_assert!(false, "error markers refused: {e}");
                return false;
            }
        };
        let Some(c) = self.compilation.as_mut() else {
            return false;
        };
        c.errors
            .extend(found.into_iter().zip(ids).map(|(f, marker)| OutputError {
                line: f.line,
                path: f.path,
                line_no: f.at.line,
                col: f.at.col,
                marker,
            }));
        true
    }

    /// A marker over output line `line` of `doc`, decorated with `scope`.
    /// `None` if the line or the namespace is gone.
    fn error_spec(&mut self, doc: DocumentId, line: usize, scope: &str) -> Option<MarkerSpec> {
        let ns = self.namespace(COMPILE_NAMESPACE)?;
        let range = self.documents.get(doc)?.text().line_range(line).ok()?;
        let decoration = self.scope(scope);
        Some(line_marker(range, ns, decoration))
    }

    /// Redraws error `index` of the compilation with `scope`: its marker
    /// is replaced (a marker's decoration is fixed).
    fn decorate_error(&mut self, index: usize, scope: &str) {
        let Some((doc, line, old)) = self.compilation.as_ref().and_then(|c| {
            let e = c.errors.get(index)?;
            Some((c.doc, e.line, e.marker))
        }) else {
            return;
        };
        self.remove_marker(doc, old);
        let Some(spec) = self.error_spec(doc, line, scope) else {
            return;
        };
        match self.add_marker(doc, spec) {
            Ok(id) => {
                if let Some(e) = self
                    .compilation
                    .as_mut()
                    .and_then(|c| c.errors.get_mut(index))
                {
                    e.marker = id;
                }
            }
            Err(e) => debug_assert!(false, "error marker refused: {e}"),
        }
    }

    /// `] q` (`forward`) and `[ q`: the next or the previous error of the
    /// last compile.
    fn step_error(&mut self, forward: bool) -> Effects {
        let Some(c) = self
            .compilation
            .as_ref()
            .filter(|c| self.documents.contains_key(c.doc))
        else {
            return self.notify("no compilation output");
        };
        let next = if forward {
            Some(c.current.map_or(0, |i| i + 1)).filter(|&i| i < c.errors.len())
        } else {
            c.current.and_then(|i| i.checked_sub(1))
        };
        match next {
            Some(index) => self.visit_error(index),
            None if forward => self.notify("no more errors"),
            None => self.notify("no earlier errors"),
        }
    }

    /// Goes to error `index`: it becomes the current error, the output
    /// panes' cursors go to its line (the pane shown again if hidden), and
    /// its file is shown at its place in the source pane (decision 6),
    /// which takes the focus. A file not open yet is loaded
    /// ([`Request::Open`] with [`OpenTarget::at`]).
    fn visit_error(&mut self, index: usize) -> Effects {
        let Some(c) = self.compilation.as_mut() else {
            return Effects::default();
        };
        let Some(e) = c.errors.get(index) else {
            return Effects::default();
        };
        let (doc, line, path) = (c.doc, e.line, Rc::clone(&e.path));
        let at = LineCol {
            line: e.line_no,
            col: e.col,
        };
        let old = c.current.replace(index);
        if let Some(old) = old.filter(|&o| o != index) {
            self.decorate_error(old, ERROR_SCOPE);
        }
        self.decorate_error(index, CURRENT_SCOPE);
        self.error_visit += 1;
        let target = self.error_target(at);
        let mut fx = Effects {
            text: true,
            selection: true,
            scroll: true,
            markers: true,
            ..Effects::default()
        };
        if let Some(source) = target.origin.filter(|_| target.place == Place::Focused) {
            if self.focus != Some(source) {
                let _ = self.set_focus(source);
            }
        }
        fx.resize |= self.show_compilation(doc);
        if let Some(start) = self
            .documents
            .get(doc)
            .and_then(|d| d.text().line_start(line).ok())
        {
            let views: Vec<ViewId> = self.documents[doc].views().collect();
            for v in views {
                let _ = self.set_selection(v, Selection::point(start));
            }
        }
        match self.document_at(&path) {
            Some(file) => match self.show_at(file, target, at) {
                Ok(_) => fx.resize = true,
                Err(e) => return fx.or(self.notify(e)),
            },
            None => {
                self.request(Request::Open {
                    path: path.to_path_buf(),
                    target,
                });
                fx.requests = true;
            }
        }
        fx
    }

    /// Where an error's file opens (decision 6): in the source pane, the
    /// last focused pane not showing `*compilation*` if it is still on
    /// screen, else the first such pane on screen; else in a split above
    /// the output pane.
    fn error_target(&self, at: LineCol) -> OpenTarget {
        let source = self.source_view.filter(|&v| self.is_source(v)).or_else(|| {
            self.tiles
                .iter()
                .map(|&(v, _)| v)
                .find(|&v| self.is_source(v))
        });
        match source {
            Some(v) => OpenTarget {
                origin: Some(v),
                place: Place::Focused,
                at: Some(at),
                visit: Some(self.error_visit),
            },
            None => OpenTarget {
                origin: self
                    .focus
                    .filter(|&f| self.tiling.contains(f))
                    .or_else(|| self.tiles.first().map(|&(v, _)| v)),
                place: Place::Above,
                at: Some(at),
                visit: Some(self.error_visit),
            },
        }
    }

    /// Whether `view` can show an error's file: on screen, not showing
    /// `*compilation*`.
    fn is_source(&self, view: ViewId) -> bool {
        self.tiling.contains(view)
            && self
                .views
                .get(view)
                .is_some_and(|v| !self.is_compilation(v.doc))
    }

    /// Shows `doc` where `target` says with the cursor at `at`, clamped
    /// ([`LineCol`]). In place, the source pane must still be one (else
    /// [`error_target`](Self::error_target) picks again) and takes the
    /// focus; a source pane showing `doc` already keeps its view.
    pub(crate) fn show_at(
        &mut self,
        doc: DocumentId,
        target: OpenTarget,
        at: LineCol,
    ) -> Result<ViewId, EditorError> {
        let target = match target.place {
            Place::Focused if !target.origin.is_some_and(|o| self.is_source(o)) => {
                self.error_target(at)
            }
            _ => target,
        };
        let view = match (target.place, target.origin) {
            (Place::Focused, Some(source)) => {
                self.set_focus(source)?;
                if self.views.get(source).is_some_and(|v| v.doc == doc) {
                    source
                } else {
                    self.place_document(doc, target)?
                }
            }
            _ => self.place_document(doc, target)?,
        };
        let offset = at.offset_in(self.documents[doc].text());
        self.set_selection(view, Selection::point(offset))?;
        Ok(view)
    }

    /// The open document of file `path`: paths compared with relative ones
    /// under the working directory, without `.` components (the core reads
    /// no files, so links are not followed).
    fn document_at(&self, path: &Path) -> Option<DocumentId> {
        let want = self.absolute(path);
        self.documents
            .iter()
            .find(|(_, d)| d.path().is_some_and(|p| self.absolute(p) == want))
            .map(|(id, _)| id)
    }

    fn absolute(&self, path: &Path) -> PathBuf {
        match &self.working_dir {
            Some(base) if path.is_relative() => base.join(path).components().collect(),
            _ => path.components().collect(),
        }
    }

    /// Where a command typed now runs: the focused document's directory,
    /// relative paths under the working directory; else the working
    /// directory. In the output pane, the last run's directory.
    pub(super) fn run_dir(&self) -> PathBuf {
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
    (
        "next-error",
        "Go to the next error of the last compile, in the source pane (] q).",
        |ed, _| ed.step_error(true),
    ),
    (
        "previous-error",
        "Go to the previous error of the last compile, in the source pane ([ q).",
        |ed, _| ed.step_error(false),
    ),
];
