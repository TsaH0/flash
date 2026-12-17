//! The picker in the editor. Its keys (`[keys.picker]`), the pickers that
//! need no I/O (buffers, the jumplist, diagnostics, the command palette,
//! the last picker), accepting an item, and the match jobs and their
//! results (`picker/mod.rs` holds the state).

use std::path::{Path, PathBuf};

use super::builtin::Body;
use super::commands::{OpenTarget, Place};
use super::lsp::LSP_NAMESPACE;
use super::{Context, DocumentId, Editor, Effects, ModeId, Request, Timestamp, ViewId, key_name};
use crate::lsp::{CallKind, Location, Severity, Symbol};
use crate::picker::{MatchDone, PickTarget, Picker, PickerFrame, PickerId, PickerItem, PickerKind};
use crate::selection::{Range, Selection};

/// What `space j` and the rest say during a macro replay.
pub(super) const REFUSED_IN_MACRO: &str = "pickers do not run in macros";

/// How long a dynamic workspace symbol or global grep query rests before
/// it is dispatched.
const REQUERY_DELAY: std::time::Duration = std::time::Duration::from_millis(75);

/// An accepted item whose file is loading: for navigation `visit`, from
/// picker `picker`; `close`: the picker closes once it opens;
/// `whole_line`: the line the cursor lands on is selected (a global
/// search result, as Helix).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PickerOpen {
    pub(super) visit: u64,
    pub(super) picker: PickerId,
    pub(super) close: bool,
    pub(super) whole_line: bool,
}

/// How an item is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Accept {
    Close,
    Stay,
    Split { vertical: bool },
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "picker-files",
        "Pick a file under the workspace root: the nearest directory up from \
         Flash's working directory with a .git, .jj, .hg, .pijul or .svn \
         (space f).",
        |ed, _| ed.open_files_picker(false),
    ),
    (
        "picker-files-here",
        "Pick a file under Flash's working directory (space F).",
        |ed, _| ed.open_files_picker(true),
    ),
    (
        "picker-symbols",
        "Pick a symbol of the focused document (language server; space s).",
        |ed, _| ed.ask_for_picker(CallKind::DocumentSymbols),
    ),
    (
        "picker-workspace-symbols",
        "Pick a symbol of the workspace; the query is asked of the language server \
         (space S).",
        |ed, _| ed.open_workspace_symbols_picker(),
    ),
    (
        "goto-references",
        "List the references to the symbol under the cursor, its declaration \
         included, and go to one (language server; g r).",
        |ed, _| ed.ask_for_picker(CallKind::References),
    ),
    (
        "picker-global-search",
        "Search the files under the working directory for a pattern (a regex, \
         case-insensitive unless it has an uppercase letter); pick a matching \
         line (space /). An argument is the pattern to start with.",
        |ed, cx| {
            let fx = ed.open_global_search();
            match cx.arg {
                Some(query) => fx.or(ed.picker_type(query)),
                None => fx,
            }
        },
    ),
    (
        "picker-buffers",
        "Pick an open buffer, most recently focused first (space b).",
        |ed, _| ed.open_buffers_picker(),
    ),
    (
        "picker-jumps",
        "Pick an entry of the focused pane's jumplist, newest first (space j).",
        |ed, _| ed.open_jumps_picker(),
    ),
    (
        "picker-diagnostics",
        "Pick a diagnostic of the focused document, errors first (space d).",
        |ed, _| ed.open_diagnostics_picker(false),
    ),
    (
        "picker-workspace-diagnostics",
        "Pick a diagnostic of any open document, errors first (space D).",
        |ed, _| ed.open_diagnostics_picker(true),
    ),
    (
        "picker-commands",
        "Pick a command to run, with its keys and what it does (space ?).",
        |ed, _| ed.open_commands_picker(),
    ),
    (
        "picker-last",
        "Reopen the last picker with its query and items (space ').",
        |ed, _| ed.reopen_last_picker(),
    ),
    ("picker-next", "Picker: the next row, wrapping.", |ed, _| {
        ed.picker_cursor(|p| p.move_by(1))
    }),
    (
        "picker-previous",
        "Picker: the previous row, wrapping.",
        |ed, _| ed.picker_cursor(|p| p.move_by(-1)),
    ),
    (
        "picker-page-down",
        "Picker: a page down, stopping at the last row.",
        |ed, _| {
            let page = ed.picker_page();
            ed.picker_cursor(|p| p.page(page))
        },
    ),
    (
        "picker-page-up",
        "Picker: a page up, stopping at the first row.",
        |ed, _| {
            let page = ed.picker_page();
            ed.picker_cursor(|p| p.page(-page))
        },
    ),
    ("picker-first", "Picker: the first row.", |ed, _| {
        ed.picker_cursor(Picker::first_row)
    }),
    ("picker-last-row", "Picker: the last row.", |ed, _| {
        ed.picker_cursor(Picker::last_row)
    }),
    (
        "picker-accept",
        "Picker: open the current row's item and close.",
        |ed, _| ed.picker_accept(Accept::Close),
    ),
    (
        "picker-accept-stay",
        "Picker: open the current row's item and stay open.",
        |ed, _| ed.picker_accept(Accept::Stay),
    ),
    (
        "picker-accept-split",
        "Picker: open the current row's item in a horizontal split.",
        |ed, _| ed.picker_accept(Accept::Split { vertical: false }),
    ),
    (
        "picker-accept-vsplit",
        "Picker: open the current row's item in a vertical split.",
        |ed, _| ed.picker_accept(Accept::Split { vertical: true }),
    ),
    (
        "picker-toggle-preview",
        "Picker: show or hide the preview.",
        |ed, _| ed.picker_cursor(Picker::toggle_preview),
    ),
    (
        "picker-close",
        "Picker: close it (space ' reopens it).",
        |ed, _| ed.close_picker(),
    ),
    (
        "picker-backspace",
        "Picker: delete the query's char before the cursor.",
        |ed, _| ed.picker_edit(|q| q.backspace()),
    ),
    (
        "picker-delete",
        "Picker: delete the query's char after the cursor.",
        |ed, _| ed.picker_edit(|q| q.delete()),
    ),
    (
        "picker-left",
        "Picker: move the query's cursor left.",
        |ed, _| ed.picker_edit(|q| q.left()),
    ),
    (
        "picker-right",
        "Picker: move the query's cursor right.",
        |ed, _| ed.picker_edit(|q| q.right()),
    ),
];

fn shown() -> Effects {
    Effects {
        picker: true,
        ..Effects::default()
    }
}

impl Editor {
    /// The open picker, for drawing.
    pub fn picker(&self) -> Option<&Picker> {
        self.picker.as_ref()
    }

    /// A ranking finished (the frontend's picker worker). Kept if it is
    /// for the open picker's current query and covers at least as many
    /// items as the result shown.
    pub fn picker_matched(&mut self, done: MatchDone) -> Effects {
        match self.picker.as_mut() {
            Some(p) if p.id() == done.picker => {
                if !p.matched_done(done) {
                    return Effects::default();
                }
                // An accept pressed while this match ran (decision 6). With
                // no row it waits until the rows are final (the walk or
                // search ended and its last items are matched).
                let owed = self.picker_accept_owed.filter(|&(id, _, _)| {
                    id == p.id()
                        && p.current_shown()
                        && !p.rows_stale()
                        && (p.current_row().is_some() || p.settled())
                });
                match owed {
                    Some((_, how, by)) => {
                        self.picker_accept_owed = None;
                        self.acting_as(by, |ed| ed.picker_accept(how)).or(shown())
                    }
                    None => shown(),
                }
            }
            _ => Effects::default(),
        }
    }

    /// Items for the open picker `picker` from its walk or search
    /// `source` (a batch from an older one is dropped).
    pub fn picker_items(
        &mut self,
        picker: PickerId,
        source: u64,
        batch: Vec<PickerItem>,
    ) -> Effects {
        match self.picker.as_mut() {
            Some(p) if p.id() == picker => {
                if p.add_items(source, batch) {
                    shown()
                } else {
                    Effects::default()
                }
            }
            _ => Effects::default(),
        }
    }

    /// The walk or search `source` of picker `picker` listed everything.
    /// An accept still waiting for a row is spent if the shown result
    /// already covers every item (it then does nothing); otherwise the
    /// match owed for the last items decides.
    pub fn picker_listed(&mut self, picker: PickerId, source: u64) -> Effects {
        let Some(p) = self.picker.as_mut().filter(|p| p.id() == picker) else {
            return Effects::default();
        };
        if !p.listed(source) {
            return Effects::default();
        }
        let Some((_, how, by)) = self.picker_accept_owed.filter(|&(id, _, _)| id == picker) else {
            return Effects::default();
        };
        // The rows answer another query and nothing more comes for this
        // one (a dynamic picker's ask failed): the accept is spent.
        if p.rows_stale() {
            self.picker_accept_owed = None;
            return Effects::default();
        }
        // Its last items may not be matched yet: then the match owed for
        // them decides.
        if p.current_row().is_some() || p.settled() {
            self.acting_as(by, |ed| ed.picker_accept(how))
        } else {
            Effects::default()
        }
    }

    /// Queues the open picker's owed match and the current row's file
    /// preview (from `take_requests`).
    pub(super) fn queue_picker_job(&mut self) {
        let shown = self.picker_frame().is_some_and(|f| f.has_preview_room());
        let Some(p) = self.picker.as_mut() else {
            return;
        };
        if let Some(job) = p.job() {
            self.requests.push(Request::PickerMatch(job));
        }
        if let Some(mut job) = p.preview_job(shown) {
            // Highlighted as the file would be if it were open.
            job.language = self.preview_language(Some(&job.path), None);
            self.requests.push(Request::PickerPreview(job));
        }
        // A plugin item's preview, highlighted in the language it names.
        if shown && let Some(job) = self.plugin_preview_job() {
            self.requests.push(Request::PickerPreview(job));
        }
    }

    /// A file preview read for picker `done.picker` (dropped if that
    /// picker is no longer open).
    pub fn picker_preview(&mut self, mut done: crate::picker::PreviewDone) -> Effects {
        if self.picker.as_ref().is_none_or(|p| p.id() != done.picker) {
            return Effects::default();
        }
        let spans = self.preview_spans(done.syntax.take());
        if let Some(item) = done.item {
            return self.plugin_preview_done(done.picker, item, spans);
        }
        let current = self
            .picker
            .as_mut()
            .is_some_and(|p| p.preview_done(done, spans));
        if current { shown() } else { Effects::default() }
    }

    /// `space f` / `space F`: a files picker fed by a walk from the
    /// workspace root or (`here`) Flash's working directory.
    fn open_files_picker(&mut self, here: bool) -> Effects {
        let fx = self.open_picker(PickerKind::Files { here }, Vec::new());
        let Some(p) = self.picker.as_mut() else {
            return fx;
        };
        let (source, cancel) = p.feed();
        let job = crate::picker::WalkJob {
            picker: p.id(),
            source,
            root: self
                .working_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from(".")),
            here,
            cancel,
        };
        self.requests.push(Request::PickerWalk(job));
        fx.or(Effects {
            requests: true,
            ..Effects::default()
        })
    }

    /// Records that the focused view's document was focused now.
    pub(super) fn stamp_focus(&mut self) {
        if let Some(doc) = self.focus.and_then(|v| self.views.get(v)).map(|v| v.doc) {
            self.focus_clock += 1;
            self.focused_at.insert(doc, self.focus_clock);
        }
    }

    /// Opens a picker of `kind` over `items`, replacing an open one.
    pub(crate) fn open_picker(&mut self, kind: PickerKind, items: Vec<PickerItem>) -> Effects {
        if self.replaying() {
            return self.notify(REFUSED_IN_MACRO);
        }
        let mut fx = shown();
        fx.popup |= self.close_popup();
        self.close_picker();
        let id = PickerId(self.next_picker);
        self.next_picker += 1;
        self.picker = Some(Picker::new(id, kind, items));
        self.plugins.picker = self.acting();
        fx
    }

    /// Closes the open picker, keeping it for `space '`.
    pub(super) fn close_picker(&mut self) -> Effects {
        self.picker_accept_owed = None;
        match self.picker.take() {
            Some(mut p) => {
                p.stop();
                // A plugin's picker answers none, and is not kept: its
                // answer is given.
                if p.kind() == PickerKind::Plugin {
                    self.end_plugin_pick(p.id(), None);
                } else {
                    self.last_picker = Some(p);
                }
                shown()
            }
            None => Effects::default(),
        }
    }

    fn reopen_last_picker(&mut self) -> Effects {
        if self.replaying() {
            return self.notify(REFUSED_IN_MACRO);
        }
        let Some(mut p) = self.last_picker.take() else {
            return self.notify("no picker to reopen");
        };
        let mut fx = shown();
        fx.popup |= self.close_popup();
        let id = PickerId(self.next_picker);
        self.next_picker += 1;
        p.reopened(id);
        self.picker = Some(p);
        // Reopened now: whoever acts now owns it.
        self.plugins.picker = self.acting();
        fx
    }

    /// Typed into the open picker's query.
    pub(super) fn picker_type(&mut self, s: &str) -> Effects {
        self.picker_edit(|q| q.insert(s))
    }

    /// Edits the open picker's query; a changed query is matched anew.
    fn picker_edit(&mut self, edit: impl FnOnce(&mut super::Prompt)) -> Effects {
        let Some(p) = self.picker.as_mut() else {
            return Effects::default();
        };
        let before = p.query.input().to_owned();
        edit(&mut p.query);
        if p.query.input() != before {
            p.query_changed();
            self.picker_accept_owed = None;
            // A workspace symbol picker asks its server again once the
            // query has not changed for `REQUERY_DELAY`.
            if p.kind().is_dynamic() {
                // A new source: an answer still due for the older query is
                // dropped when it lands.
                p.feed();
                let due = self.now.saturating_add(REQUERY_DELAY);
                self.picker_requery = Some((p.id(), due));
            }
        }
        shown()
    }

    fn picker_cursor(&mut self, move_it: impl FnOnce(&mut Picker)) -> Effects {
        match self.picker.as_mut() {
            Some(p) => {
                move_it(p);
                shown()
            }
            None => Effects::default(),
        }
    }

    /// Picker geometry for a terminal grid with the status line excluded.
    /// Where the picker goes on a `width` × `height` screen, in the look
    /// a plugin set ([`picker_appearance`](Self::picker_appearance)).
    pub fn picker_frame_for_grid(&self, width: u16, height: u16) -> Option<PickerFrame> {
        let look = self.picker_appearance();
        let mut frame = match look {
            Some(a) if a.minibuffer() => PickerFrame::minibuffer(width, height, a.rows())?,
            _ => PickerFrame::of(width, height.saturating_sub(self.bottom_rows()))?,
        };
        frame.preview = look.is_none_or(|a| a.preview());
        Some(frame)
    }

    pub(super) fn picker_frame(&self) -> Option<PickerFrame> {
        self.picker_frame_for_grid(self.screen.0, self.screen.1)
    }

    fn picker_page(&self) -> isize {
        self.picker_frame().map_or(1, |f| f.list_rows().max(1)) as isize
    }

    /// Opens the current row's item as `how` says. An item whose target is
    /// gone says so, and the picker stays open.
    fn picker_accept(&mut self, how: Accept) -> Effects {
        self.picker_accept_owed = None;
        let Some(p) = self.picker.as_ref() else {
            return Effects::default();
        };
        // The rows shown are for an older query (or a dynamic picker's
        // answer to one), or none is shown while more may come: accept
        // once the current query has a row (a fast `abc ret`, `ret` on 0/0
        // during a walk, `ret` before the server's answer), or does
        // nothing once its rows are final.
        // A dynamic picker's rows answering another query, with no ask
        // under way for this one, are never opened.
        let stale = p.rows_stale();
        if stale && !p.listing() {
            return Effects::default();
        }
        if !p.current_shown() || stale || (p.current_row().is_none() && !p.settled()) {
            self.picker_accept_owed = Some((p.id(), how, self.acting()));
            return Effects::default();
        }
        let Some(target) = p.current_row().map(|i| i.target.clone()) else {
            return Effects::default();
        };
        let place = match how {
            Accept::Split { vertical } => Place::Split { vertical },
            Accept::Close | Accept::Stay => Place::Focused,
        };
        // A plugin's item answers the plugin, and the picker closes.
        if let PickTarget::Plugin(i) = target {
            let id = p.id();
            self.end_plugin_pick(id, Some(i));
            return self.close_picker();
        }
        // A command runs with the picker closed, as if typed.
        if let PickTarget::Command(name) = &target {
            let fx = self.close_picker();
            return fx.or(self.run_named(name, &Context::default()));
        }
        self.navigation += 1;
        self.picker_open = None;
        let pending = match &target {
            PickTarget::Path(path) => Some((path.clone(), None)),
            PickTarget::Place {
                open: None,
                path,
                line_col,
                ..
            } => Some((path.clone(), *line_col)),
            // A file not open: loaded, then the cursor goes to the
            // location's start as for a definition.
            PickTarget::Lsp(location, _) if self.lsp_range_now(location).is_none() => {
                self.await_lsp_goto(location);
                Some((location.path.clone(), None))
            }
            _ => None,
        };
        if let Some((path, at)) = pending {
            let id = self.picker.as_ref().expect("selected picker item").id();
            let whole_line =
                self.picker.as_ref().map(Picker::kind) == Some(PickerKind::GlobalSearch);
            self.picker_open = Some(PickerOpen {
                visit: self.navigation,
                picker: id,
                close: how != Accept::Stay,
                whole_line,
            });
            return self.request_open(path, place, self.focus, at);
        }
        let opened = self.open_target(target, place);
        let Ok(mut fx) = opened else {
            return opened.unwrap_or_else(|fx| fx);
        };
        if how != Accept::Stay {
            fx = fx.or(self.close_picker());
        }
        fx.or(shown())
    }

    /// Shows `target` (`Err`: it is gone, said on the status line).
    fn open_target(&mut self, target: PickTarget, place: Place) -> Result<Effects, Effects> {
        let origin = self.focus;
        match target {
            PickTarget::Document(doc) => {
                let view = self.view_for(doc, place)?;
                Ok(self.focused_on(view))
            }
            PickTarget::Jump {
                doc,
                marker,
                view: source,
                ..
            } => {
                let Some(selection) = self.resolve_picker_jump(source, doc, marker) else {
                    return Err(self.notify("that jump is gone"));
                };
                let view = self.view_for(doc, place)?;
                Ok(self.select_in(view, selection))
            }
            PickTarget::Place {
                open: Some((doc, revision)),
                range,
                ..
            } if self.documents.contains_key(doc) => {
                // Mapped through the edits since: text inserted at the start
                // goes before the range, at its end after it (a whole-line
                // result does not take the next line's new text).
                let document = &self.documents[doc];
                let mut start = [range.start];
                let mut end = [range.end];
                if document
                    .map_from(revision, &mut start, crate::Assoc::After)
                    .and_then(|()| document.map_from(revision, &mut end, crate::Assoc::Before))
                    .is_err()
                {
                    return Err(self.notify("that location is stale"));
                }
                let ends = [start[0], end[0].max(start[0])];
                if let Some(v) = origin {
                    self.push_jump(v);
                }
                let view = self.view_for(doc, place)?;
                Ok(self.select_in(view, Selection::single(Range::new(ends[0], ends[1]))))
            }
            PickTarget::Place { .. } => Err(self.notify("that location is gone")),
            PickTarget::Lsp(location, _) => {
                let Some((doc, range)) = self.lsp_range_now(&location) else {
                    return Err(self.notify("that location is gone"));
                };
                if let Some(v) = origin {
                    self.push_jump(v);
                }
                let view = self.view_for(doc, place)?;
                // The cursor at the start, as Helix flips the range.
                let selection = Selection::single(Range::new(range.end, range.start));
                Ok(self.select_in(view, selection))
            }
            PickTarget::Path(_) => unreachable!("file opens are asynchronous"),
            PickTarget::Command(_) | PickTarget::Plugin(_) => Ok(Effects::default()),
        }
    }

    fn request_open(
        &mut self,
        path: PathBuf,
        place: Place,
        origin: Option<ViewId>,
        at: Option<crate::LineCol>,
    ) -> Effects {
        self.request(Request::Open {
            path,
            target: OpenTarget {
                origin,
                place,
                at,
                visit: Some(self.navigation),
            },
        });
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// The view `doc` is shown in for `place`: the focused view if it
    /// already shows it, else as [`Editor::place_document`] places it.
    fn view_for(&mut self, doc: DocumentId, place: Place) -> Result<ViewId, Effects> {
        if !self.documents.contains_key(doc) {
            return Err(self.notify("that buffer is closed"));
        }
        if place == Place::Focused
            && let Some(v) = self
                .focus
                .filter(|&v| self.views.get(v).is_some_and(|v| v.doc == doc))
        {
            return Ok(v);
        }
        let target = OpenTarget {
            origin: self.focus,
            place,
            at: None,
            visit: None,
        };
        self.place_document(doc, target).map_err(|e| self.notify(e))
    }

    fn focused_on(&mut self, view: ViewId) -> Effects {
        let mut fx = Effects {
            selection: true,
            ..Effects::default()
        };
        fx.scroll |= self.scroll(view);
        fx
    }

    /// Selects the whole line `view`'s cursor is on, its terminator
    /// included (a global search result, as Helix).
    pub(super) fn select_cursor_line(&mut self, view: ViewId) -> Effects {
        let Some(at) = self.cursor_position(view) else {
            return Effects::default();
        };
        let Some(range) = self.view_document(view).and_then(|(_, d)| {
            let text = d.text();
            text.line_range_with_terminator(text.line_of_offset(at).ok()?)
                .ok()
        }) else {
            return Effects::default();
        };
        self.select_in(view, Selection::single(Range::new(range.start, range.end)))
    }

    fn select_in(&mut self, view: ViewId, selection: Selection) -> Effects {
        let mut fx = self.reselect(view, |_, _| Ok::<_, String>(selection));
        fx = fx.or(self.enforce_min(view));
        fx.selection = true;
        fx.scroll |= self.scroll(view);
        fx
    }

    /// `path` as items show it: relative to Flash's working directory
    /// when inside it.
    pub(super) fn shown_path(&self, path: &Path) -> String {
        self.working_dir
            .as_deref()
            .and_then(|dir| path.strip_prefix(dir).ok())
            .unwrap_or(path)
            .display()
            .to_string()
    }

    fn document_label(&self, doc: DocumentId) -> String {
        let Some(d) = self.documents.get(doc) else {
            return String::new();
        };
        match (d.path(), d.name()) {
            (Some(path), _) => self.shown_path(path),
            (None, Some(name)) => name.to_owned(),
            (None, None) => "[scratch]".to_owned(),
        }
    }

    /// `space s` / `g r`: asks the focused document's server; the answer
    /// opens the picker ([`symbols_answered`](Self::symbols_answered),
    /// [`references_answered`](Self::references_answered)).
    fn ask_for_picker(&mut self, kind: CallKind) -> Effects {
        if self.replaying() {
            return self.notify(REFUSED_IN_MACRO);
        }
        let Some(view) = self.focus else {
            return Effects::default();
        };
        self.lsp_request(view, kind)
    }

    /// `space S`: opens the picker at once and asks the server for the
    /// empty query; each query change asks again after the debounce.
    /// Without a server the status line says so and nothing opens.
    fn open_workspace_symbols_picker(&mut self) -> Effects {
        if self.replaying() {
            return self.notify(REFUSED_IN_MACRO);
        }
        let Some(view) = self.focus else {
            return Effects::default();
        };
        let asked = self.next_lsp_call;
        let call = self.lsp_request(
            view,
            CallKind::WorkspaceSymbols {
                query: String::new(),
            },
        );
        if self.next_lsp_call == asked {
            return call;
        }
        let fx = call.or(self.open_picker(PickerKind::WorkspaceSymbols, Vec::new()));
        self.feed_from_call();
        fx
    }

    /// The outstanding call fills the open picker (a new source, its items
    /// awaited).
    fn feed_from_call(&mut self) {
        if let Some(p) = self.picker.as_mut() {
            let (source, _) = p.feed();
            let id = p.id();
            self.attach_call_to_picker(id, source);
        }
    }

    /// The workspace symbol query due by `now` is asked.
    pub(super) fn fire_picker_requery(&mut self, now: Timestamp) -> Effects {
        let Some((id, _)) = self.picker_requery.take_if(|(_, due)| *due <= now) else {
            return Effects::default();
        };
        let Some(query) = self
            .picker
            .as_ref()
            .filter(|p| p.id() == id)
            .map(|p| p.query().to_owned())
        else {
            return Effects::default();
        };
        if self.picker.as_ref().map(Picker::kind) == Some(PickerKind::GlobalSearch) {
            return self.start_global_search(&query);
        }
        let Some(view) = self.focus else {
            return Effects::default();
        };
        let asked = self.next_lsp_call;
        let fx = self.lsp_request(view, CallKind::WorkspaceSymbols { query });
        if self.next_lsp_call == asked {
            // Not asked (the server stopped; the status line says why):
            // the listing ends, so an accept settles.
            let source = self.picker.as_mut().map(|p| p.feed().0);
            return fx.or(self.picker_call_ended(source.map(|s| (id, s))));
        }
        self.feed_from_call();
        fx
    }

    /// `space /`: an empty global search picker; a query is searched for
    /// [`REQUERY_DELAY`] after it last changed.
    fn open_global_search(&mut self) -> Effects {
        let fx = self.open_picker(PickerKind::GlobalSearch, Vec::new());
        // Nothing is asked for the empty query, and nothing will come.
        if let Some(p) = self.picker.as_mut() {
            let (source, _) = p.feed();
            p.replace_items(source, Vec::new());
            p.listed(source);
        }
        fx
    }

    /// Searches for `query` from Flash's working directory (Helix's
    /// `global_search`): the old search stops and its results go. A
    /// pattern that does not compile says so; the empty query searches
    /// nothing.
    fn start_global_search(&mut self, query: &str) -> Effects {
        let root = self
            .working_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("."));
        let open: Vec<crate::picker::OpenText> = self
            .documents
            .iter()
            .filter_map(|(doc, d)| {
                Some(crate::picker::OpenText {
                    path: self.absolute(d.path()?),
                    doc,
                    revision: d.revision(),
                    text: d.text().clone(),
                })
            })
            .collect();
        let matcher = if query.is_empty() {
            None
        } else {
            match crate::search::Matcher::new(&crate::search::line_pattern(query)) {
                Ok(m) => Some(m),
                Err(e) => {
                    let fx = self.notify(e.to_string());
                    let Some(p) = self.picker.as_mut() else {
                        return fx;
                    };
                    // Nothing is searched: the listing ends, and the old
                    // results (another query's) are never opened.
                    let (source, _) = p.feed();
                    let id = p.id();
                    return fx.or(self.picker_listed(id, source));
                }
            }
        };
        let Some(p) = self.picker.as_mut() else {
            return Effects::default();
        };
        let (source, cancel) = p.feed();
        p.replace_items(source, Vec::new());
        let id = p.id();
        let Some(matcher) = matcher else {
            return shown().or(self.picker_listed(id, source));
        };
        self.requests
            .push(Request::PickerSearch(crate::picker::SearchFilesJob {
                picker: id,
                source,
                matcher,
                root,
                open,
                limit: crate::picker::PICKER_SEARCH_MAX,
                cancel,
            }));
        shown().or(Effects {
            requests: true,
            ..Effects::default()
        })
    }

    /// The walk or search `source` of picker `picker` stopped at its
    /// limit.
    pub fn picker_cut(&mut self, picker: PickerId, source: u64) -> Effects {
        match self.picker.as_mut() {
            Some(p) if p.id() == picker => {
                p.mark_cut(source);
                shown()
            }
            _ => Effects::default(),
        }
    }

    /// A workspace symbol call for `picker` ended without symbols: its
    /// listing ends, so an accept settles.
    pub(super) fn picker_call_ended(&mut self, picker: Option<(PickerId, u64)>) -> Effects {
        match picker {
            Some((id, source)) => self.picker_listed(id, source),
            None => Effects::default(),
        }
    }

    /// `space s`'s answer: the picker of the document's symbols.
    pub(super) fn symbols_answered(&mut self, symbols: Vec<Symbol>) -> Effects {
        let items = symbols
            .into_iter()
            .map(|s| self.symbol_item(s, false))
            .collect();
        self.open_picker(PickerKind::Symbols, items)
    }

    /// `space S`'s answer for `source`: the picker's items replaced.
    pub(super) fn workspace_symbols_answered(
        &mut self,
        picker: PickerId,
        source: u64,
        symbols: Vec<Symbol>,
    ) -> Effects {
        let items: Vec<PickerItem> = symbols
            .into_iter()
            .map(|s| self.symbol_item(s, true))
            .collect();
        let replaced = self
            .picker
            .as_mut()
            .filter(|p| p.id() == picker)
            .is_some_and(|p| p.replace_items(source, items));
        if !replaced {
            return Effects::default();
        }
        shown().or(self.picker_listed(picker, source))
    }

    /// `g r`'s answer: none says so, one is gone to, more are picked
    /// from (Helix's `goto_impl`).
    pub(super) fn references_answered(
        &mut self,
        locations: Vec<Location>,
    ) -> (Effects, crate::lsp::ReplyOutcome) {
        use crate::lsp::ReplyOutcome::{Empty, Used};
        match locations.len() {
            0 => (self.notify("no references found"), Empty),
            1 => {
                let location = locations.into_iter().next().expect("one");
                (self.goto_lsp_range(location), Used)
            }
            _ => {
                let items = locations
                    .into_iter()
                    .map(|l| self.reference_item(l))
                    .collect();
                (self.open_picker(PickerKind::References, items), Used)
            }
        }
    }

    /// Goes to `location` with its range selected, the cursor at its
    /// start (Helix's `jump_to_location`), recording the jump; a file not
    /// open is loaded and the cursor put at the start.
    fn goto_lsp_range(&mut self, location: Location) -> Effects {
        let Some((doc, range)) = self.lsp_range_now(&location) else {
            return self.goto_location(location);
        };
        if let Some(v) = self.focus {
            self.push_jump(v);
        }
        self.navigation += 1;
        match self.view_for(doc, Place::Focused) {
            Ok(view) => {
                let selection = Selection::single(Range::new(range.end, range.start));
                self.select_in(view, selection)
            }
            Err(fx) => fx,
        }
    }

    /// A symbol's row: its name (matched), then its kind, container and,
    /// for the workspace, its file.
    fn symbol_item(&self, symbol: Symbol, workspace: bool) -> PickerItem {
        let mut detail = crate::lsp::symbol_kind_name(symbol.kind).to_owned();
        if let Some(container) = symbol.container.filter(|c| !c.is_empty()) {
            detail.push_str("  ");
            detail.push_str(&container);
        }
        if workspace {
            detail.push_str("  ");
            detail.push_str(&self.shown_path(&symbol.location.path));
        }
        PickerItem {
            label: symbol.name,
            detail,
            target: PickTarget::Lsp(symbol.location, symbol.extent.map(Box::new)),
        }
    }

    /// A reference's row: `path:line` (matched), then the line's text if
    /// its document is open.
    fn reference_item(&self, location: Location) -> PickerItem {
        let label = format!("{}:{}", self.shown_path(&location.path), location.line + 1);
        let detail = self
            .lsp_range_now(&location)
            .and_then(|(doc, range)| {
                let text = self.documents.get(doc)?.text();
                let line = text.line_of_offset(range.start).ok()?;
                Some(text.line(line).ok()?.to_string().trim().to_owned())
            })
            .unwrap_or_default();
        PickerItem {
            label,
            detail,
            target: PickTarget::Lsp(location, None),
        }
    }

    fn open_buffers_picker(&mut self) -> Effects {
        self.stamp_focus();
        let mut docs: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|&(id, d)| {
                d.path().is_some()
                    || self.scratch_listed(id)
                    || self.views.values().any(|v| v.doc == id)
            })
            .filter(|&(id, _)| !self.scratch_unlisted(id))
            .map(|(id, _)| id)
            .collect();
        docs.sort_by_key(|&d| std::cmp::Reverse(self.focused_at.get(d).copied().unwrap_or(0)));
        let items = docs
            .into_iter()
            .map(|doc| PickerItem {
                label: self.document_label(doc),
                detail: if self.documents[doc].is_modified() {
                    "+".to_owned()
                } else {
                    String::new()
                },
                target: PickTarget::Document(doc),
            })
            .collect();
        self.open_picker(PickerKind::Buffers, items)
    }

    fn open_jumps_picker(&mut self) -> Effects {
        let Some(view) = self.focus else {
            return Effects::default();
        };
        let items = self
            .jump_entries(view)
            .into_iter()
            .filter_map(|(doc, selection, marker)| {
                let text = self.documents.get(doc)?.text();
                let at = self.range_cursor(view, text, *selection.primary())?;
                let line = text.line_of_offset(at).ok()?;
                let content = text.line(line).ok()?.to_string();
                Some(PickerItem {
                    label: format!("{}:{}", self.document_label(doc), line + 1),
                    detail: content.trim().to_owned(),
                    target: PickTarget::Jump { doc, marker, view },
                })
            })
            .collect();
        self.open_picker(PickerKind::Jumps, items)
    }

    fn open_diagnostics_picker(&mut self, workspace: bool) -> Effects {
        let docs: Vec<DocumentId> = if workspace {
            self.documents.iter().map(|(id, _)| id).collect()
        } else {
            self.focus
                .and_then(|v| self.views.get(v))
                .map(|v| v.doc)
                .into_iter()
                .collect()
        };
        let Some(ns) = self.namespace(LSP_NAMESPACE) else {
            return self.open_picker(kind_of(workspace), Vec::new());
        };
        // (severity rank, doc order, start, item)
        let mut found: Vec<(u8, usize, usize, PickerItem)> = Vec::new();
        for (order, &doc) in docs.iter().enumerate() {
            let Some(d) = self.documents.get(doc) else {
                continue;
            };
            let Some(lsp) = d.lsp_state() else {
                continue;
            };
            let text = d.text();
            let path = d.path().map(Path::to_path_buf).unwrap_or_default();
            let prefix = if workspace {
                format!("{}:", self.document_label(doc))
            } else {
                String::new()
            };
            // Markers arrive in ascending byte order. Count only the gap
            // since the previous diagnostic on this line.
            let mut previous = None;
            d.markers().for_each_in(0..=text.byte_len(), |m| {
                if m.namespace != ns {
                    return;
                }
                let Some((severity, message)) = lsp.messages.get(m.data as usize) else {
                    return;
                };
                let line = text.line_of_offset(m.start).unwrap_or(0);
                let (from, col) = previous
                    .filter(|&(l, _, _)| l == line)
                    .map(|(_, at, col)| (at, col))
                    .unwrap_or_else(|| (text.line_start(line).unwrap_or(0), 0));
                let col = col
                    + text
                        .byte_chunks(from..m.start)
                        .flatten()
                        .filter(|&&b| b & 0xc0 != 0x80)
                        .count();
                previous = Some((line, m.start, col));
                found.push((
                    rank(*severity),
                    order,
                    m.start,
                    PickerItem {
                        label: message.clone(),
                        detail: format!("{prefix}{}:{} {}", line + 1, col + 1, name(*severity)),
                        target: PickTarget::Place {
                            path: path.clone(),
                            open: Some((doc, d.revision())),
                            range: m.start..m.end,
                            line_col: None,
                        },
                    },
                ));
            });
        }
        found.sort_by_key(|&(severity, order, start, _)| (severity, order, start));
        let items = found.into_iter().map(|(.., item)| item).collect();
        self.open_picker(kind_of(workspace), items)
    }

    /// The first key sequence bound to `command` (with no argument) in
    /// `mode`, as [`key_name`] writes keys: for hints that follow the
    /// user's keymap. `None` if the command is unknown or unbound.
    pub fn key_for(&self, mode: ModeId, command: &str) -> Option<String> {
        let id = self.commands.iter().find(|info| info.name == command)?.id;
        let bindings = self.keymap.bindings(mode);
        let (seq, _) = bindings
            .iter()
            .find(|(_, a)| a.command == id && a.arg.is_none())?;
        Some(
            seq.iter()
                .map(|&k| key_name(k))
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    fn open_commands_picker(&mut self) -> Effects {
        let mode = self
            .focus
            .and_then(|v| self.views.get(v))
            .map_or(ModeId::NORMAL, |v| v.mode);
        let bindings = self.keymap.bindings(mode);
        let items = self
            .commands
            .iter()
            .map(|info| {
                let keys: Vec<String> = bindings
                    .iter()
                    .filter(|(_, a)| a.command == info.id && a.arg.is_none())
                    .map(|(seq, _)| {
                        seq.iter()
                            .map(|&k| key_name(k))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect();
                let detail = if keys.is_empty() {
                    info.doc.to_owned()
                } else {
                    format!("{}  {}", keys.join(", "), info.doc)
                };
                PickerItem {
                    label: info.name.to_owned(),
                    detail,
                    target: PickTarget::Command(info.name.to_owned()),
                }
            })
            .collect();
        self.open_picker(PickerKind::Commands, items)
    }

    /// Where the open picker's current row previews an open document: the
    /// document, the bytes its preview shows and highlights (empty at the
    /// place for most rows; a symbol's whole extent, so a function's lines
    /// all show as the one picked), and the view whose options it is drawn
    /// with (the focused view if it shows the document, else any). A place
    /// found at an earlier revision is mapped to the current text, as
    /// accepting it is (the preview showed the old offset's line). `None`
    /// for a file preview, a command, or no picker.
    pub fn picker_preview_place(
        &self,
    ) -> Option<(DocumentId, std::ops::Range<usize>, Option<ViewId>)> {
        let picker = self.picker.as_ref()?;
        let item = picker.item(picker.cursor())?;
        let view_of = |doc| {
            self.focus
                .filter(|&v| self.views.get(v).is_some_and(|v| v.doc == doc))
                .or_else(|| {
                    self.views
                        .iter()
                        .find(|(_, v)| v.doc == doc)
                        .map(|(id, _)| id)
                })
        };
        let mapped = |doc: DocumentId, revision, at: usize| {
            let mut at = [at];
            self.documents
                .get(doc)?
                .map_from(revision, &mut at, crate::Assoc::After)
                .ok()?;
            Some(at[0])
        };
        let (doc, span) = match item.target {
            PickTarget::Document(doc) => {
                // Where the focused view (else any view) has its cursor.
                let at = view_of(doc).and_then(|v| self.cursor_position(v));
                let at = at.unwrap_or(0);
                (doc, at..at)
            }
            PickTarget::Jump { doc, marker, view } => {
                let at = self.picker_jump_cursor(view, doc, marker)?;
                (doc, at..at)
            }
            PickTarget::Place {
                open: Some((doc, revision)),
                ref range,
                ..
            } => {
                let at = mapped(doc, revision, range.start)?;
                (doc, at..at)
            }
            // As accepting it finds it: in an open document, mapped. A
            // symbol shows all of itself if its extent is in that document.
            PickTarget::Lsp(ref l, ref extent) => {
                let (doc, range) = self.lsp_range_now(l)?;
                let whole = extent
                    .as_deref()
                    .and_then(|e| self.lsp_range_now(e))
                    .filter(|&(d, _)| d == doc);
                match whole {
                    Some((_, whole)) => (doc, whole),
                    None => (doc, range.start..range.start),
                }
            }
            _ => return None,
        };
        let len = self.documents.get(doc)?.text().byte_len();
        let span = span.start.min(len)..span.end.min(len);
        Some((doc, span, view_of(doc)))
    }
}

fn kind_of(workspace: bool) -> PickerKind {
    if workspace {
        PickerKind::WorkspaceDiagnostics
    } else {
        PickerKind::Diagnostics
    }
}

fn rank(s: Severity) -> u8 {
    match s {
        Severity::Error => 0,
        Severity::Warning => 1,
        Severity::Info => 2,
        Severity::Hint => 3,
    }
}

fn name(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "info",
        Severity::Hint => "hint",
    }
}
