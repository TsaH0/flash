//! Commands that reach outside the core (files, the system clipboard,
//! suspend) or ask the user first (the prompt), plus the register.
//!
//! The core never performs I/O: these commands queue a [`Request`] and
//! the frontend carries it out, reporting back through
//! [`Editor::saved`] and [`Editor::opened`]. A replayed trace performs no
//! requests, so it can never write a file.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::mode::ModeId;
use super::prompt::{Prompt, PromptKind};
use super::{Context, DocumentId, Editor, EditorError, Effects, OptionError, Scope, ViewId};
use crate::document::{Document, NodeId, Revision, Timestamp};
use crate::file::{DiskState, LoadError, Loaded, SaveError, SaveMethod, Saved};
use crate::text::Text;
use crate::transaction::Transaction;
use crate::{ChangeSet, Range, Selection};

/// The yank flash (a smooth fade, not a blink): held at full strength, then
/// eased out, redrawn about every frame meanwhile.
const YANK_FLASH_HOLD: Duration = Duration::from_millis(120);
const YANK_FLASH_FADE: Duration = Duration::from_millis(280);
const YANK_FLASH_FRAME: Duration = Duration::from_millis(16);

/// The copied ranges in their original view and text revision.
#[derive(Debug, Clone)]
pub(super) struct YankFlash {
    view: ViewId,
    doc: DocumentId,
    revision: Revision,
    ranges: Vec<Range>,
    start: Timestamp,
    pub(super) due: Timestamp,
}

impl YankFlash {
    /// Its strength at `now`: 1 while held, then eased out (smoothstep)
    /// to 0 at `due`.
    fn strength(&self, now: Timestamp) -> f32 {
        let elapsed = now.as_nanos().saturating_sub(self.start.as_nanos());
        let hold = YANK_FLASH_HOLD.as_nanos() as u64;
        if elapsed <= hold {
            return 1.0;
        }
        let t = ((elapsed - hold) as f64 / YANK_FLASH_FADE.as_nanos() as f64).min(1.0);
        (1.0 - t * t * (3.0 - 2.0 * t)) as f32
    }

    /// Whether its fade has begun by `now` (each frame is drawn).
    pub(super) fn fading(&self, now: Timestamp) -> bool {
        now >= self.start.saturating_add(YANK_FLASH_HOLD)
    }

    /// When it next needs drawing: the fade's start, then every frame
    /// until `due`.
    pub(super) fn next_frame(&self, now: Timestamp) -> Timestamp {
        let fade = self.start.saturating_add(YANK_FLASH_HOLD);
        if now < fade {
            return fade;
        }
        now.saturating_add(YANK_FLASH_FRAME).min(self.due)
    }
}

/// Where an opened file goes ([`Request::Open`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenTarget {
    /// The view that asked (a split goes beside it).
    pub origin: Option<ViewId>,
    pub place: Place,
    /// Where the cursor goes (an error's place). With it, a missing file is
    /// reported (`{path}: no such file`) and nothing opens; without it, a
    /// missing file opens as a new one.
    pub at: Option<LineCol>,
    /// The navigation that asked (an error visit or a language-server
    /// jump): a load that comes back after a newer navigation or a newer
    /// run is dropped.
    pub visit: Option<u64>,
}

/// A place in a file: 1-based, the column counting characters. A line past
/// the last goes to the last line (the one before a final line break), a
/// column past the line's end to its last character; no column is the
/// line's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCol {
    pub line: u32,
    pub col: Option<u32>,
}

impl LineCol {
    /// The byte offset in `text` this place lands on, clamped.
    pub(crate) fn offset_in(self, text: &Text) -> usize {
        let last = text.line_count() - 1;
        // The empty line after a final line break is not a line of the
        // file (as Helix's `goto_line`).
        let last = match text.line_range(last) {
            Ok(r) if r.is_empty() && last > 0 => last - 1,
            _ => last,
        };
        let line = (self.line.saturating_sub(1) as usize).min(last);
        let Ok(range) = text.line_range(line) else {
            return 0;
        };
        let Ok(slice) = text.slice(range.clone()) else {
            return range.start;
        };
        let want = self.col.unwrap_or(1).saturating_sub(1) as usize;
        let (mut at, mut seen, mut last_char) = (range.start, 0, range.start);
        for chunk in slice.chunks() {
            for (i, _) in chunk.char_indices() {
                if seen == want {
                    return at + i;
                }
                last_char = at + i;
                seen += 1;
            }
            at += chunk.len();
        }
        last_char
    }
}

/// In the focused tile, or in a split: stacked (`vertical: false`, `C-w f`)
/// or side by side (`vertical: true`, `C-w F`), or stacked above the origin
/// (an error opened while the output pane is the only pane).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    #[default]
    Focused,
    Split {
        vertical: bool,
    },
    Above,
}

/// Something the editor needs the frontend to do.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Request {
    /// Bytes for terminal `doc`'s program: keys typed in its pane, a paste,
    /// a plugin's `terminal_send`.
    TerminalInput { doc: DocumentId, bytes: Vec<u8> },
    /// Terminal `doc`'s buffer closed, or a plugin killed its program: the
    /// program goes.
    TerminalClose { doc: DocumentId },
    /// Read `doc`'s file at `path` again, then call [`Editor::reloaded`].
    /// `force` reloads over unsaved changes.
    Reload {
        doc: DocumentId,
        path: PathBuf,
        force: bool,
    },
    /// Save `doc` to `path` (`file::save` with the document's text, BOM,
    /// and disk state), then call [`Editor::saved`]. `force` skips the
    /// conflict check (the user said to overwrite). Saves of one document
    /// must be reported in the order they were asked for: `:wq` counts on
    /// it to tell its own save from earlier ones.
    Save {
        doc: DocumentId,
        path: PathBuf,
        force: bool,
    },
    /// Load `path` (`file::load`), then call [`Editor::opened_at`] with
    /// `target`, which says where the file goes.
    Open { path: PathBuf, target: OpenTarget },
    /// `:cd`: make `path` (`..` and links resolved; a directory) the
    /// process's working directory, then call [`Editor::dir_changed`]. In
    /// order with saves and opens: one asked before it names its file from
    /// the old directory.
    ChangeDir { path: PathBuf },
    /// List the subdirectories of `dir` (names, at most
    /// [`DIR_LIST_MAX`](super::DIR_LIST_MAX); links to directories count)
    /// for `:cd`'s suggestions, then call [`Editor::dir_listed`]. Before
    /// the next key, so a Tab typed at once finds them.
    ListDir { dir: PathBuf },
    /// Put `text` on the system clipboard (OSC 52).
    Clipboard { text: String },
    /// Suspend the process (restore the terminal, stop, resume).
    Suspend,
    /// Read the user's config file again and pass it to
    /// [`Editor::load_config`].
    LoadConfig,
    /// Run this search (any thread: [`SearchJob::run`](super::SearchJob::run))
    /// and pass the result to [`Editor::search_done`].
    Search(super::SearchJob),
    /// Parse and highlight on the syntax worker, then pass the result to
    /// [`Editor::syntax_done`].
    Syntax(crate::syntax::SyntaxJob),
    /// Forget the syntax worker's tree for this document (closed, or its
    /// language changed).
    SyntaxClose(DocumentId),
    /// Open `doc` (at `path`, in `language`, its text at `revision`) on
    /// `server`, starting the server for the file's workspace root if
    /// needed. A document already attached is moved: closed on its server
    /// and opened again there if it is the same one (a save-as), else
    /// detached from the old one first.
    LspAttach {
        doc: DocumentId,
        server: Box<crate::lsp::ServerConfig>,
        path: PathBuf,
        language: String,
        text: Text,
        /// The lone CRs in `text` ([`crate::Document::lone_crs`]).
        lone_crs: usize,
        revision: crate::document::Revision,
        /// The attachment's number: the manager stamps the document's
        /// diagnostics with it.
        attachment: u64,
    },
    /// Bring `doc`'s server up to `revision` (`text` is the text there).
    LspSync {
        doc: DocumentId,
        sync: crate::lsp::Sync,
        text: Text,
        /// The lone CRs in `text` ([`crate::Document::lone_crs`]).
        lone_crs: usize,
        revision: crate::document::Revision,
    },
    /// Close `doc` on its server (closed, its language or path changed,
    /// or `lsp` turned off).
    LspDetach { doc: DocumentId },
    /// Ask `call.doc`'s server (definition, hover, completion); the answer
    /// goes to [`Editor::lsp_reply`].
    LspCall(crate::lsp::Call),
    /// Rank a picker's items against its query: latest wins; the answer
    /// goes to [`Editor::picker_matched`].
    PickerMatch(crate::picker::MatchJob),
    /// List files for a files picker: batches go to
    /// [`Editor::picker_items`] with the job's source.
    PickerWalk(crate::picker::WalkJob),
    /// Read a file for the picker's preview, then call
    /// [`Editor::picker_preview`].
    PickerPreview(crate::picker::PreviewJob),
    /// Search files for a global search picker: batches go to
    /// [`Editor::picker_items`] with the job's source.
    PickerSearch(crate::picker::SearchFilesJob),
    /// Run this compile (`sh -c` in its own process group, stdout and
    /// stderr merged) and pass its output to [`Editor::run_output`]. A
    /// compile already running is stopped first.
    Compile(crate::run::CompileJob),
    /// Run this selection filter and pass its result to
    /// [`Editor::filter_done`].
    Filter(crate::run::FilterJob),
    /// Stop this run: SIGTERM to its process group, SIGKILL after
    /// [`STOP_GRACE`](crate::run::STOP_GRACE). Its end is still reported.
    StopRun(crate::run::RunId),
    /// A plugin lifecycle operation, asked for while `by` was acting: the
    /// frontend's plugin host serves it and decides whether `by` may.
    Plugin { by: super::Owner, op: PluginOp },
    /// A plugin task's file operation or open: the frontend checks `by`'s
    /// grants, does it, and hands the result to the plugin host for
    /// `ticket`.
    PluginIo {
        by: super::Owner,
        ticket: u64,
        op: PluginIoOp,
    },
}

/// What [`Request::PluginIo`] asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginIoOp {
    Fs(crate::fsjob::FsOpKind),
    /// Open `path` into a buffer, at `place`, through an `open:` grant.
    Open {
        path: PathBuf,
        place: Place,
    },
    /// Run a program through a `run:` grant.
    Run(Box<crate::procjob::RunJob>),
    /// Start a long-lived program (a job; the request's ticket is its ID):
    /// its output and exit come back as job events.
    Spawn(Box<crate::procjob::RunJob>),
    /// Read secret `name` through a `secret:` grant.
    Secret {
        name: String,
    },
    /// An HTTP request through a `net:` grant.
    Http(Box<crate::netjob::HttpJob>),
    /// Watch `path` (a file, or a directory's entries) through an `fs.read`
    /// grant; the request's ticket is the watch's ID, its events come back
    /// as watch events.
    Watch {
        path: PathBuf,
    },
    /// Start a program in a pseudo-terminal for a terminal buffer, through
    /// a `run:` grant; the request's ticket is its exit's job ID.
    Terminal(Box<crate::term::TermJob>),
    /// End the asking plugin's running programs (`ed:run`'s; not its jobs
    /// or terminals). Nothing is answered: each run's own answer says it
    /// was killed.
    StopRuns,
}

/// What [`Request::Plugin`] asks the plugin host for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginOp {
    /// Read the file at `path` and load it as a plugin named by its stem.
    Load { path: PathBuf },
    /// Unload the plugin `name` and everything it registered.
    Unload { name: String },
    /// Read plugin `name`'s file again and reload it (compiled first).
    Reload { name: String },
    /// Say which plugins are loaded.
    List,
    /// Evaluate Luau `code` as the user (`:lua`; Emacs's eval-expression):
    /// in the init script's globals if one is loaded, else as plugin
    /// `user`. Only the user may ask.
    Eval { code: String },
    /// Load lazy plugin `name` (a stub of its command `command` ran), then
    /// run `command` with the stub's context. Anyone may ask: it does what
    /// running the command would.
    Activate {
        name: String,
        command: String,
        arg: Option<String>,
        count: Option<usize>,
        view: Option<ViewId>,
    },
}

/// What a save off the main thread writes: taken by
/// [`Editor::save_snapshot`] when the save starts, reported back with
/// [`Editor::saved_node`].
#[derive(Debug, Clone)]
pub struct SaveSnapshot {
    /// The text to write (an O(1) snapshot; `Send`).
    pub text: Text,
    /// Whether to write a UTF-8 BOM.
    pub bom: bool,
    /// The document's own file (where it was loaded from or last saved
    /// to) and its disk state then. The save compares against it if its
    /// path names that file under any spelling
    /// ([`file::save_document`](crate::file::save_document)); otherwise
    /// the path must not exist yet. `None`: never on disk.
    pub own: Option<(PathBuf, DiskState)>,
    /// The history node whose text this is.
    pub node: NodeId,
}

/// How a save ended, for a quit waiting on it.
enum Outcome {
    Saved,
    Conflict,
    Failed,
}

fn display(path: &Path) -> String {
    path.display().to_string()
}

/// A quit waiting for a save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuitAfter {
    /// `:wq`: quit once this document's save succeeds. A conflict keeps it
    /// while the overwrite question is open; a failure, a declined
    /// overwrite, or a cancelled save-as cancels it. `ahead` saves of the
    /// document asked before `:wq` report first and are not its save.
    Save { doc: DocumentId, ahead: usize },
    /// `:wq`'s save conflicted and the overwrite question is open: no save
    /// quits; yes arms `Save` for the forced save, no cancels.
    Asking(DocumentId),
    /// Quit was asked while saves were writing every modified document:
    /// quit (or ask) when one succeeds; a failure cancels it.
    Saves,
}

impl Editor {
    /// Takes the requests queued since the last call.
    /// Syntax jobs for the documents whose highlights are out of date are
    /// queued first ([`Editor::queue_syntax_jobs`]).
    pub fn take_requests(&mut self) -> Vec<Request> {
        self.queue_syntax_jobs();
        self.take_requests_except_syntax()
    }

    /// [`take_requests`](Self::take_requests) without building syntax
    /// jobs: a frontend that handles several messages before drawing a
    /// frame takes these after each message (saves, suspends, language
    /// server syncs and picker jobs go out in order) and calls
    /// `take_requests` once before drawing, so a burst of keys builds one
    /// syntax job per changed document, not one per key.
    pub fn take_requests_except_syntax(&mut self) -> Vec<Request> {
        self.queue_lsp_syncs();
        self.queue_picker_job();
        std::mem::take(&mut self.requests)
    }

    /// The requests waiting to be taken.
    pub fn requests(&self) -> &[Request] {
        &self.requests
    }

    /// Shows `doc` where `target` says: in the focused tile (a view of it
    /// that is off screen, else a new one), or in a new view splitting
    /// `target.origin` (if it still exists and is shown, else the focused
    /// view). A split takes the focus unless the user moved it away from a
    /// live origin meanwhile.
    pub(crate) fn place_document(
        &mut self,
        doc: DocumentId,
        target: OpenTarget,
    ) -> Result<ViewId, EditorError> {
        match target.place {
            Place::Focused => {
                let on_screen: Vec<ViewId> = self.tiles.iter().map(|&(v, _)| v).collect();
                let reuse = self
                    .views
                    .iter()
                    .find(|(id, v)| v.doc == doc && !on_screen.contains(id))
                    .map(|(id, _)| id);
                // A load that finished after the focus left the pane that
                // asked goes to that pane, and the focus stays where the
                // user put it.
                let origin = target
                    .origin
                    .filter(|&o| self.focus != Some(o) && self.tiling.contains(o));
                if let Some(origin) = origin {
                    let view = match reuse {
                        Some(v) => v,
                        None => self.new_view(doc)?,
                    };
                    if self.tiling.replace(origin, view) {
                        self.move_jumps(origin, view);
                    }
                    self.relayout();
                    if reuse.is_none() {
                        self.emit(super::EditorEvent::ViewOpened { view });
                    }
                    self.enforce_min(view);
                    return Ok(view);
                }
                match reuse {
                    Some(v) => self.set_focus(v).map(|()| v),
                    None => self.open_view(doc),
                }
            }
            Place::Split { .. } | Place::Above => {
                let (vertical, above) = match target.place {
                    Place::Split { vertical } => (vertical, false),
                    _ => (false, true),
                };
                let origin = target.origin.filter(|&o| self.views.contains_key(o));
                // From a panel's pane: beside the tile it came from.
                let at = origin
                    .filter(|&o| self.tiling.contains(o))
                    .or(self.tile_focus());
                let keep = self.focus.filter(|&f| origin.is_some_and(|o| o != f));
                let view = self.new_view(doc)?;
                match at {
                    Some(at) if self.tiling.split_beside(at, view, vertical, above) => {}
                    _ => self.tiling.set_only(view),
                }
                self.focus_to(Some(keep.unwrap_or(view)));
                self.relayout();
                self.emit(super::EditorEvent::ViewOpened { view });
                self.enforce_min(view);
                Ok(view)
            }
        }
    }

    /// Opens `document` in a new view and focuses it.
    pub fn open_document(&mut self, document: Document) -> ViewId {
        let doc = self.insert_document(document);
        // The document was just inserted, so opening a view cannot fail.
        match self.open_view(doc) {
            Ok(view) => view,
            Err(e) => unreachable!("fresh document rejected: {e}"),
        }
    }

    /// Starts saving `doc`: the text, BOM, and the document's own file and
    /// disk state, to hand to `file::save_document` on another thread with
    /// the path to save to. Ends the open undo group, so typing during the
    /// save starts a new node and the snapshot's node keeps exactly the
    /// text being written. `None` if `doc` is gone.
    pub fn save_snapshot(&mut self, doc: DocumentId) -> Option<SaveSnapshot> {
        self.begin_save(doc, Path::new(""))?.ok()
    }

    /// [`Editor::save_snapshot`] for a save of `doc` to `path`, writing
    /// what a plugin that claimed its saves gives
    /// ([`Editor::claim_saves`]) in place of its text. `Err`: that plugin
    /// refused, and the save already failed (reported as a failed save,
    /// so a `:wq` does not quit); nothing is to be written.
    pub fn begin_save(
        &mut self,
        doc: DocumentId,
        path: &Path,
    ) -> Option<Result<SaveSnapshot, Effects>> {
        let claimed = match self.save_text(doc)? {
            Ok(claimed) => claimed,
            Err(message) => {
                let error = crate::file::SaveError::Io {
                    phase: crate::file::Phase::Write,
                    kind: std::io::ErrorKind::Other,
                    message,
                };
                return Some(Err(self.saved(doc, path.to_path_buf(), Err(error))));
            }
        };
        let d = self.documents.get_mut(doc)?;
        d.checkpoint();
        d.save_started(d.history().head());
        Some(Ok(SaveSnapshot {
            bom: claimed.is_none() && d.bom(),
            text: claimed.unwrap_or_else(|| d.text().clone()),
            own: d.path().map(Path::to_path_buf).zip(d.disk().copied()),
            node: d.history().head(),
        }))
    }

    /// What a save of `doc` writes in place of its text: `Ok(None)` its
    /// own text; `Ok(Some)` the text the plugin that claimed its saves
    /// gave; `Err` that plugin's refusal. `None` if `doc` is gone.
    pub fn save_text(&mut self, doc: DocumentId) -> Option<Result<Option<Text>, String>> {
        if !self.documents.contains_key(doc) {
            return None;
        }
        Some(match self.claimed_save_text(doc) {
            None => Ok(None),
            Some(Ok(text)) => Ok(Some(Text::from(text.as_str()))),
            Some(Err(e)) => Err(e),
        })
    }

    /// Reports the outcome of a [`Request::Save`] of `doc` to `path`,
    /// written from the current text (a save done synchronously). See
    /// [`Editor::saved_node`].
    pub fn saved(
        &mut self,
        doc: DocumentId,
        path: PathBuf,
        result: Result<Saved, SaveError>,
    ) -> Effects {
        let Some(node) = self.documents.get(doc).map(|d| d.history().head()) else {
            // Closed while saving: the file is written, nothing to record.
            return Effects::default();
        };
        self.saved_node(doc, path, node, result)
    }

    /// Reports the outcome of saving history node `node`'s text of `doc`
    /// to `path` (from a [`SaveSnapshot`]). On success the document
    /// records the path and disk state, and is unmodified while its head is
    /// `node`. A [`SaveError::Conflict`] asks whether to overwrite. The
    /// message says what happened (including an in-place save).
    pub fn saved_node(
        &mut self,
        doc: DocumentId,
        path: PathBuf,
        node: NodeId,
        result: Result<Saved, SaveError>,
    ) -> Effects {
        if let Some(owed) = self.saves_owed.get_mut(doc) {
            *owed = owed.saturating_sub(1);
        }
        let Some(document) = self.documents.get_mut(doc) else {
            // Closed while saving: the file is written, nothing to record.
            return Effects::default();
        };
        document.save_finished(node);
        let outcome = match &result {
            Ok(_) => Outcome::Saved,
            Err(SaveError::Conflict) => Outcome::Conflict,
            Err(_) => Outcome::Failed,
        };
        // A save under another path (save-as) re-detects the language and
        // reattaches the language server.
        let mut relocated = false;
        // A `saved` event for plugins.
        let mut saved_event = false;
        // What closing a prompt the conflict question replaced did.
        let mut closed = Effects::default();
        let message = match result {
            Ok(saved) => {
                // A read-only document (the compilation output) is
                // exported: the file is a copy, and the live document keeps
                // no path, so opening the file later shows the file, not
                // the next run's output.
                let verb = if document.is_read_only() {
                    "wrote"
                } else {
                    document.mark_saved_node(path.clone(), saved.disk, node);
                    relocated = true;
                    saved_event = true;
                    "saved"
                };
                let how = match saved.method {
                    SaveMethod::Atomic => String::new(),
                    SaveMethod::InPlaceHardLinks(n) => {
                        format!(" in place (the file has {n} hard links)")
                    }
                    SaveMethod::InPlaceOwnership => {
                        " in place (to keep the file's owner)".to_owned()
                    }
                    SaveMethod::InPlaceDirectory => {
                        " in place (the directory does not allow replacing it)".to_owned()
                    }
                };
                let sync = if saved.dir_synced {
                    ""
                } else {
                    "; the directory could not be flushed"
                };
                format!(
                    "{verb} {}{how}, {} bytes{sync}",
                    display(&path),
                    saved.disk.size
                )
            }
            Err(SaveError::Conflict) => {
                let label = format!("{} changed on disk; overwrite it? (y/n) ", display(&path));
                let kind = PromptKind::Overwrite { doc, path };
                // The same question already open stays (and the `:wq`
                // waiting on it).
                if self.prompt.as_ref().map(Prompt::kind) != Some(&kind) {
                    closed = self.show_prompt(Prompt::new(kind, label, String::new()));
                }
                String::new()
            }
            Err(e) => format!("{}: {e}", display(&path)),
        };
        if relocated {
            self.apply_language(doc);
        }
        // Delivered now when the answer comes between operations, as a
        // diagnostics batch is (a hook waiting on the save ran only at the
        // next key); inside one, at its end.
        if saved_event {
            closed = closed.or(self.delivering(|ed| {
                ed.emit(super::EditorEvent::Saved { doc });
                Effects::default()
            }));
        }
        let fx = closed.or(Effects {
            message: self.report(Some(message).filter(|m| !m.is_empty())),
            prompt: true,
            text: true,
            ..Effects::default()
        });
        // `:wq` (or a quit waiting for saves): quit once the save it waits
        // for went through, asking if anything is still unsaved.
        // A save asked before `:wq` reports first and is not its save.
        let waiting = match &mut self.quit_after {
            Some(QuitAfter::Save { doc: d, ahead }) if *d == doc => match ahead.checked_sub(1) {
                Some(left) => {
                    *ahead = left;
                    false
                }
                None => true,
            },
            Some(QuitAfter::Save { .. } | QuitAfter::Asking(_)) | None => false,
            Some(QuitAfter::Saves) => true,
        };
        if waiting {
            match &outcome {
                Outcome::Saved => {
                    self.quit_after = None;
                    return fx.or(self.quit_command());
                }
                // The overwrite question decides; until it is answered no
                // other save of the document quits.
                Outcome::Conflict => {
                    if matches!(self.quit_after, Some(QuitAfter::Save { .. })) {
                        self.quit_after = Some(QuitAfter::Asking(doc));
                    }
                }
                Outcome::Failed => self.quit_after = None,
            }
        }
        fx
    }

    /// Reports the outcome of a [`Request::Open`] of `path` opened in
    /// place: [`opened_at`](Self::opened_at) with the default target.
    pub fn opened(&mut self, path: PathBuf, result: Result<Loaded, LoadError>) -> Effects {
        self.opened_at(path, OpenTarget::default(), result)
    }

    /// Reports the outcome of a [`Request::Open`] of `path`: opens the
    /// file (a missing file as a new empty document) where `target` says,
    /// or shows the error. With [`OpenTarget::at`] (an error's place) the
    /// cursor goes there, and a missing file is reported, not made.
    pub fn opened_at(
        &mut self,
        path: PathBuf,
        target: OpenTarget,
        result: Result<Loaded, LoadError>,
    ) -> Effects {
        // Hooks hear of the new view now, not at the next key.
        self.delivering(|ed| ed.place_loaded(path, target, result))
    }

    fn place_loaded(
        &mut self,
        path: PathBuf,
        target: OpenTarget,
        result: Result<Loaded, LoadError>,
    ) -> Effects {
        // An error's file whose visit was superseded (another error
        // visited, or a new run started) while it loaded: nothing opens.
        if target.visit.is_some_and(|v| v != self.navigation) {
            return Effects::default();
        }
        // Another load of this file finished first (two `C-w f` before
        // either completed), or it is open under another spelling: show
        // that document, so the panes share its text and history.
        let picker = self.picker_open.filter(|p| Some(p.visit) == target.visit);
        if let Some(p) = picker {
            self.picker_open = None;
            if self.picker().map(|open| open.id()) != Some(p.picker) {
                return Effects::default();
            }
        }
        let open = self.document_at(&path);
        let (document, message) = match (open, result) {
            (Some(_), Ok(_) | Err(LoadError::NotFound)) => (None, None),
            (None, Ok(loaded)) => (Some(Document::from_loaded(loaded, path.clone())), None),
            // An error's file is never made up.
            (None, Err(LoadError::NotFound)) if target.at.is_some() || picker.is_some() => {
                (None, Some(format!("{}: no such file", display(&path))))
            }
            (None, Err(LoadError::NotFound)) => (
                Some(self.new_document(Some(path.clone()))),
                Some(format!("{}: new file", display(&path))),
            ),
            (_, Err(e)) => (None, Some(format!("{}: {e}", display(&path)))),
        };
        let doc = match document {
            Some(d) => Some(self.insert_document(d)),
            None => open.filter(|_| message.is_none()),
        };
        // A place picked (an error's line, or a language server's place
        // waiting for this file) is recorded in the jumplist once it opens.
        if picker.is_some()
            && doc.is_some()
            && (target.at.is_some() || self.lsp_goto_waits(&path, target.visit))
            && let Some(origin) = target.origin
        {
            self.push_jump(origin);
        }
        let view = doc.and_then(|doc| match target.at {
            Some(at) => self.show_at(doc, target, at).ok(),
            None => self.place_document(doc, target).ok(),
        });
        let mut fx = Effects {
            text: true,
            selection: true,
            scroll: true,
            message: self.report(message),
            ..Effects::default()
        };
        // A global search result selects its whole line, as Helix.
        if let Some(v) = view
            && picker.is_some_and(|p| p.whole_line)
        {
            fx = fx.or(self.select_cursor_line(v));
        }
        if view.is_some() && picker.is_some_and(|p| p.close) {
            fx = fx.or(self.close_picker());
        }
        // A definition waiting for this file; a failed load drops it.
        fx = fx.or(self.lsp_opened(&path, view));
        if let Some(view) = self.focus {
            fx.scroll |= self.scroll(view);
        }
        fx
    }

    /// The open document of file `path`: paths compared with relative ones
    /// under the working directory, without `.` components (the core reads
    /// no files, so links and `..` are not resolved).
    pub(crate) fn document_at(&self, path: &Path) -> Option<DocumentId> {
        let want = self.absolute(path);
        self.documents
            .iter()
            .find(|(_, d)| d.path().is_some_and(|p| self.absolute(p) == want))
            .map(|(id, _)| id)
    }

    pub(super) fn absolute(&self, path: &Path) -> PathBuf {
        match &self.working_dir {
            Some(base) if path.is_relative() => base.join(path).components().collect(),
            _ => path.components().collect(),
        }
    }

    // ---- key commands ----

    pub(crate) fn request(&mut self, request: Request) {
        // A plugin's code may not reach files or the system clipboard
        // through the editor's own commands: no saving to another path, no
        // opening, no OSC 52.
        if let Some(plugin) = self.plugin_acting()
            && let Some(refusal) = self.refused_to_plugin(plugin, &request)
        {
            self.notify(refusal);
            return;
        }
        if let Request::Save { doc, .. } = &request
            && let Some(owed) = self.saves_owed.entry(*doc)
        {
            *owed.or_insert(0) += 1;
        }
        self.requests.push(request);
    }

    /// Takes only the plugin requests queued, leaving the others for the
    /// frontend's loop (a plugin host serving its startup loads).
    pub fn take_plugin_requests(&mut self) -> Vec<(super::Owner, PluginOp)> {
        let (plugin, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.requests)
            .into_iter()
            .partition(|r| matches!(r, Request::Plugin { .. }));
        self.requests = rest;
        plugin
            .into_iter()
            .filter_map(|r| match r {
                Request::Plugin { by, op } => Some((by, op)),
                _ => None,
            })
            .collect()
    }

    /// The plugin whose code is running, if any: an owner from
    /// [`Editor::new_owner`] acting, not the user's or the built-ins'.
    pub(crate) fn plugin_acting(&self) -> Option<super::Owner> {
        let owner = self.acting();
        super::owner::is_plugin(owner).then_some(owner)
    }

    /// Why `plugin` may not have `request` done, if it may not: this is
    /// where the external effects are dispatched, so the check is here.
    /// Saving to the document's own path and shell commands and the system
    /// clipboard need a grant; opening files through the editor's commands
    /// and writing other paths are never a plugin's (it opens through
    /// `ed:open` and its `open:` grant).
    fn refused_to_plugin(&self, plugin: super::Owner, request: &Request) -> Option<String> {
        use super::Capability;
        let name = self.owner_name(plugin).unwrap_or("?");
        let never = |what: &str| Some(format!("plugin {name} may not {what}"));
        let unless = |capability: Capability| {
            (!self.plugin_may(plugin, capability.clone())).then(|| self.refusal(plugin, capability))
        };
        match request {
            // Its own path however spelled: `ed:path` gives it absolute
            // though the file was opened by a relative one.
            Request::Save { doc, path, .. }
                if self
                    .documents
                    .get(*doc)
                    .and_then(|d| d.path())
                    .is_none_or(|own| self.absolute(own) != self.absolute(path)) =>
            {
                never("write other files")
            }
            Request::Save { .. } => unless(Capability::Save),
            Request::Open { .. } => never("open files"),
            Request::ChangeDir { .. } => never("change the working directory"),
            // A `clipboard` grant (the explorer's `Y`).
            Request::Clipboard { .. } => unless(Capability::Clipboard),
            Request::Compile(_) | Request::Filter(_) => unless(Capability::Shell),
            _ => None,
        }
    }

    pub(crate) fn open_prompt(&mut self, kind: PromptKind, label: impl Into<String>) -> Effects {
        self.open_prompt_with(kind, label, String::new())
    }

    /// [`open_prompt`](Self::open_prompt) with `input` already typed, the
    /// cursor after it (`space v`'s `s/` or `%s/`).
    pub(crate) fn open_prompt_with(
        &mut self,
        kind: PromptKind,
        label: impl Into<String>,
        input: String,
    ) -> Effects {
        let closed = self.show_prompt(Prompt::new(kind, label, input));
        closed.or(Effects {
            prompt: true,
            message: self.report(None::<String>),
            ..Effects::default()
        })
    }

    /// Shows `prompt`. A prompt already open is first closed as Esc closes
    /// it, so what it stood for ends with it: a search puts the selection
    /// back, a declined save-as or overwrite drops the `:wq` waiting on it.
    /// A tree-sitter object answer still pending is dropped: the user moved
    /// on. Returns what closing it did.
    fn show_prompt(&mut self, prompt: Prompt) -> Effects {
        let closed = if self.prompt.is_some() {
            self.answer(false)
        } else {
            Effects::default()
        };
        self.object_request = None;
        self.prompt = Some(prompt);
        closed
    }

    /// Saves `view`'s document to its path, or asks for one.
    pub(crate) fn save(&mut self, view: ViewId) -> Effects {
        let Ok(doc) = self.view_doc_id(view) else {
            return Effects::default();
        };
        match self.documents[doc].path().map(Path::to_path_buf) {
            Some(path) => {
                self.request(Request::Save {
                    doc,
                    path,
                    force: false,
                });
                Effects::default()
            }
            None => self.open_prompt(PromptKind::SaveAs(doc), "save as: "),
        }
    }

    /// Saves every modified document with a path, and says which have none.
    pub(crate) fn save_all(&mut self) -> Effects {
        let modified: Vec<(super::DocumentId, Option<PathBuf>)> = self
            .documents
            .iter()
            .filter(|(_, d)| !d.is_read_only() && d.is_modified() && !d.is_being_saved())
            .map(|(id, d)| (id, d.path().map(Path::to_path_buf)))
            .collect();
        let mut unnamed = 0;
        for (doc, path) in modified {
            match path {
                Some(path) => self.request(Request::Save {
                    doc,
                    path,
                    force: false,
                }),
                None => unnamed += 1,
            }
        }
        if unnamed > 0 {
            let s = if unnamed == 1 { " has" } else { "s have" };
            return self.notify(format_args!("{unnamed} unsaved document{s} no path"));
        }
        Effects::default()
    }

    /// Asks for a path to open.
    pub(crate) fn open_command(&mut self) -> Effects {
        self.open_prompt(PromptKind::Open, "open: ")
    }

    /// Quits, asking first if any document is modified.
    ///
    /// A modified document whose current text a save in progress is
    /// writing does not count: quit waits for that save (and asks or quits
    /// when it reports back, as `:wq` does).
    pub(crate) fn quit_command(&mut self) -> Effects {
        let modified = self
            .documents
            .values()
            .filter(|d| !d.is_read_only() && d.is_modified() && !d.is_being_saved())
            .count();
        if modified == 0 {
            if self
                .documents
                .values()
                .any(|d| !d.is_read_only() && d.is_modified())
            {
                self.quit_after = Some(QuitAfter::Saves);
                return self.notify("waiting for the save to finish before quitting");
            }
            return self.quit_now();
        }
        let s = if modified == 1 { "" } else { "s" };
        self.open_prompt(
            PromptKind::Quit,
            format!("{modified} document{s} with unsaved changes; quit anyway? (y/n) "),
        )
    }

    pub(crate) fn quit_now(&mut self) -> Effects {
        self.quit = true;
        Effects {
            quit: true,
            ..Effects::default()
        }
    }

    /// Closes `view`, asking first if it is the last view of a modified
    /// document. Closing a document's last view closes the document,
    /// except `*compilation*`, which stays hidden; closing the editor's
    /// last view quits.
    pub(crate) fn close_view_command(&mut self, view: ViewId) -> Effects {
        let Ok(doc) = self.view_doc_id(view) else {
            return Effects::default();
        };
        let document = &self.documents[doc];
        if document.views().count() == 1 && !document.is_read_only() && document.is_modified() {
            let name = document
                .path()
                .map(display)
                .unwrap_or_else(|| "this document".to_owned());
            return self.open_prompt(
                PromptKind::CloseView(view),
                format!("{name} has unsaved changes; close it anyway? (y/n) "),
            );
        }
        self.close_view_now(view)
    }

    fn close_view_now(&mut self, view: ViewId) -> Effects {
        let Ok(doc) = self.view_doc_id(view) else {
            return Effects::default();
        };
        let _ = self.close_view(view);
        // `*compilation*` stays, hidden, with its run.
        if !self.is_compilation(doc)
            && self
                .documents
                .get(doc)
                .is_some_and(|d| d.views().next().is_none())
        {
            let _ = self.close_document(doc);
        }
        if self.views.is_empty() {
            return self.quit_now();
        }
        Effects {
            text: true,
            selection: true,
            scroll: true,
            ..Effects::default()
        }
    }

    /// Focuses the next (or previous) view.
    pub(crate) fn cycle_view(&mut self, forward: bool) -> Effects {
        let ids: Vec<ViewId> = self.views.keys().collect();
        let Some(i) = self.focus.and_then(|f| ids.iter().position(|&v| v == f)) else {
            return Effects::default();
        };
        if ids.len() < 2 {
            return Effects::default();
        }
        let next = if forward {
            (i + 1) % ids.len()
        } else {
            (i + ids.len() - 1) % ids.len()
        };
        let _ = self.set_focus(ids[next]);
        Effects {
            text: true,
            selection: true,
            scroll: true,
            ..Effects::default()
        }
    }

    pub(crate) fn suspend(&mut self) -> Effects {
        self.request(Request::Suspend);
        Effects::default()
    }

    /// `y` (or `space y` with `+`): every range's text into `register`;
    /// with `primary_only` (`space Y`), the primary range's (Helix's
    /// `yank_impl` and `yank_primary_selection_impl`). Select mode ends.
    pub(crate) fn yank(&mut self, view: ViewId, register: char, primary_only: bool) -> Effects {
        let Some(pieces) = self.fragments(view, primary_only) else {
            return Effects::default();
        };
        if pieces.iter().all(String::is_empty) {
            return Effects {
                message: self.report(Some("nothing selected")),
                ..Effects::default()
            };
        }
        let n = pieces.len();
        let written = self.write_register(register, pieces);
        let flash = written.is_ok() && register != '_';
        if flash {
            let ranges = self.selection(view).map(|selection| {
                if primary_only {
                    vec![*selection.primary()]
                } else {
                    selection.ranges().to_vec()
                }
            });
            self.flash_yank(view, ranges.unwrap_or_default());
        }
        let message = match written {
            Ok(()) if primary_only => format!("yanked primary selection to register {register}"),
            Ok(()) => {
                let s = if n == 1 { "" } else { "s" };
                format!("yanked {n} selection{s} to register {register}")
            }
            Err(e) => e.to_string(),
        };
        let fx = Effects {
            message: self.report(Some(message)),
            requests: !self.requests.is_empty(),
            yank_flash: flash,
            ..Effects::default()
        };
        fx.or(self.exit_select(view))
    }

    /// Briefly highlights `ranges` of `view` as text just copied.
    pub fn flash_yank(&mut self, view: ViewId, ranges: Vec<Range>) -> Effects {
        self.plugins.yank_flash = self.acting();
        self.yank_flash = self.view_document(view).map(|(v, doc)| YankFlash {
            view,
            doc: v.doc(),
            revision: doc.revision(),
            ranges,
            start: self.now,
            due: self
                .now
                .saturating_add(YANK_FLASH_HOLD)
                .saturating_add(YANK_FLASH_FADE),
        });
        Effects {
            yank_flash: true,
            ..Effects::default()
        }
    }

    /// How strongly the yank flash shows now, from 1 (just yanked) to 0
    /// (gone): what [`yank_highlight`](Self::yank_highlight)'s ranges are
    /// drawn at.
    pub fn yank_strength(&self, view: ViewId) -> f32 {
        self.yank_flash
            .as_ref()
            .filter(|f| f.view == view)
            .map_or(0.0, |f| f.strength(self.now))
    }

    /// The ranges briefly highlighted after a yank in this view.
    pub fn yank_highlight(&self, view: ViewId) -> &[Range] {
        let Some(flash) = self.yank_flash.as_ref().filter(|f| f.view == view) else {
            return &[];
        };
        if self
            .view_document(view)
            .is_some_and(|(v, doc)| v.doc() == flash.doc && doc.revision() == flash.revision)
        {
            &flash.ranges
        } else {
            &[]
        }
    }

    /// `d`/`c` (and `A-d`/`A-c` without `yank`): the selections go to the
    /// running command's register (unless it is `_`), then are deleted.
    /// `d` ends select mode. `c` enters insert mode, or, when every range
    /// is whole lines, opens a line in their place (Helix's
    /// `delete_selection_impl`).
    pub(crate) fn delete_selection(&mut self, view: ViewId, change: bool, yank: bool) -> Effects {
        let register = self.take_register();
        let Some((_, doc)) = self.view_document(view) else {
            return Effects::default();
        };
        let linewise = doc
            .selection(view)
            .is_some_and(|s| selection_is_linewise(doc.text(), s));
        let mut yanked = None;
        if yank && register != '_' {
            let Some(pieces) = self.fragments(view, false) else {
                return Effects::default();
            };
            let n = pieces.len();
            if let Err(e) = self.write_register(register, pieces) {
                return self.notify(e);
            }
            yanked = Some(n);
        }
        // `c` enters insert mode first (the mode change closes the undo
        // group), then deletes as a typing edit: what is typed next joins
        // the deletion's undo step, as in Helix, where the whole insert is
        // one step.
        let mut fx = if change {
            self.set_mode(view, ModeId::INSERT)
        } else {
            Effects::default()
        };
        fx = fx.or(if change && linewise {
            // Whole lines become one line each, with the first one's indent
            // (with `auto-indent`), the cursor after it (Helix opens a line
            // above the deleted ones).
            let indents: Vec<String> = match self.view_document(view) {
                Some((_, doc)) => doc.selection(view).map_or_else(Vec::new, |s| {
                    s.ranges()
                        .iter()
                        .map(|r| self.changed_line_indent(view, doc.text(), r.start()))
                        .collect()
                }),
                None => Vec::new(),
            };
            self.edit(view, true, |t, sel, ending| {
                let e = ending.as_str();
                let lines: Vec<String> = (0..sel.ranges().len())
                    .map(|i| format!("{}{e}", indents.get(i).map_or("", String::as_str)))
                    .collect();
                let mut cursors = Vec::with_capacity(sel.ranges().len());
                let mut shift = 0isize;
                for (r, line) in sel.ranges().iter().zip(&lines) {
                    let indent = line.len() - e.len();
                    cursors.push(Range::point((r.start() as isize + shift) as usize + indent));
                    shift += line.len() as isize - (r.end() - r.start()) as isize;
                }
                let edits = sel
                    .ranges()
                    .iter()
                    .zip(&lines)
                    .map(|(r, line)| (r.start()..r.end(), line.as_str()));
                let changes = ChangeSet::from_edits(t.byte_len(), edits)
                    .map_err(crate::transaction::TransactionError::from)?;
                let cursors = Selection::new(cursors, sel.primary_index()).ok();
                Ok(Transaction::new(changes, cursors))
            })
        } else {
            self.edit(view, change, |t, sel, _| Transaction::delete(t, sel))
        });
        // Say what was cut, after the delete, which reports its own result;
        // an error from the delete stays the message.
        if let Some(n) = yanked.filter(|_| self.message.is_empty()) {
            let s = if n == 1 { "" } else { "s" };
            fx.message |= self.report(Some(format!("cut {n} selection{s} to register {register}")));
        }
        if change {
            fx
        } else {
            fx.or(self.exit_select(view))
        }
    }

    /// Pastes `register` `count` times, as Helix's `paste_impl`: piece `i`
    /// at range `i`, the last piece repeated for any further ranges; at
    /// each range's start (`Before`), end (`After`) or cursor (`Cursor`),
    /// or, when any piece ends with a line ending, line-wise at the start
    /// of the range's line or the next one. Line endings become the
    /// document's. In normal mode the pasted text is selected. Its own
    /// undo step.
    pub(crate) fn paste(
        &mut self,
        view: ViewId,
        register: char,
        at: Paste,
        count: usize,
    ) -> Effects {
        let values = match self.read_register(register, view) {
            Ok(v) if !v.is_empty() => v,
            Ok(_) => return Effects::default(),
            Err(e) => return self.notify(e),
        };
        let Some(v) = self.views.get(view) else {
            return Effects::default();
        };
        let mode = v.mode;
        let block = self.block_cursor(view);
        let insert = self.modes.flags(mode).insert_unbound;
        if insert {
            let _ = self.checkpoint(view);
        }
        const MAX_REPEAT_BYTES: usize = 64 << 20;
        let reps = count.max(1);
        if values.iter().any(|v| {
            v.len()
                .saturating_mul(2)
                .checked_mul(reps)
                .is_none_or(|n| n > MAX_REPEAT_BYTES)
        }) {
            return self.notify("repeat too large");
        }
        // A line ending is `\n` or `\r\n`; a lone `\r` is content.
        let linewise = values.iter().any(|v| v.ends_with('\n'));
        let fx = self.edit(view, false, |text, sel, ending| {
            let pieces: Vec<String> = values
                .iter()
                .map(|v| with_line_ending(v, ending.as_str()).repeat(reps))
                .collect();
            let last = pieces.last().cloned().unwrap_or_default();
            let mut edits = Vec::with_capacity(sel.ranges().len());
            let mut ranges = Vec::with_capacity(sel.ranges().len());
            let mut offset = 0;
            // A line-wise paste after an unterminated last line starts a
            // line of its own (Helix joins it).
            let mut unterminated = linewise && text.byte_len() > 0 && !ends_with_line_break(text);
            for (i, r) in sel.ranges().iter().enumerate() {
                let pos = match (at, linewise) {
                    (Paste::Before, true) => text.line_start(text.line_of_offset(r.start())?)?,
                    (Paste::After, true) => {
                        let last_grapheme = if r.end() > r.start() {
                            super::mode::prev(text, r.end())
                        } else {
                            r.end()
                        };
                        let line = text.line_of_offset(last_grapheme)?;
                        if line + 1 < text.line_count() {
                            text.line_start(line + 1)?
                        } else {
                            text.byte_len()
                        }
                    }
                    (Paste::Before, false) => r.start(),
                    (Paste::After, false) => r.end(),
                    (Paste::Cursor, _) if block => super::mode::cursor_grapheme(text, *r)?,
                    (Paste::Cursor, _) => r.head(),
                };
                let mut piece = pieces.get(i).unwrap_or(&last).clone();
                let mut separator = 0;
                if unterminated && at == Paste::After && pos == text.byte_len() {
                    separator = ending.as_str().len();
                    piece.insert_str(0, ending.as_str());
                    unterminated = !piece.ends_with('\n');
                }
                let anchor = offset + pos + separator;
                let head = offset + pos + piece.len();
                ranges.push(if r.head() < r.anchor() {
                    Range::new(head, anchor)
                } else {
                    Range::new(anchor, head)
                });
                offset += piece.len();
                edits.push((pos..pos, piece));
            }
            let changes = ChangeSet::from_edits(text.byte_len(), edits)
                .map_err(crate::transaction::TransactionError::from)?;
            let selection = (mode == ModeId::NORMAL)
                .then(|| Selection::new(ranges, sel.primary_index()).ok())
                .flatten();
            Ok(Transaction::new(changes, selection))
        });
        if insert {
            let _ = self.checkpoint(view);
        }
        fx
    }

    /// `R`: each non-empty selection becomes the register's piece for it
    /// (the last repeated), `count` times, as one step; select mode ends
    /// (Helix's `replace_with_yanked_impl`).
    pub(crate) fn replace_with_yanked(
        &mut self,
        view: ViewId,
        register: char,
        count: usize,
    ) -> Effects {
        let values = match self.read_register(register, view) {
            Ok(v) if !v.is_empty() => v,
            Ok(_) => return Effects::default(),
            Err(e) => return self.notify(e),
        };
        const MAX_REPEAT_BYTES: usize = 64 << 20;
        let reps = count.max(1);
        if values.iter().any(|v| {
            v.len()
                .saturating_mul(2)
                .checked_mul(reps)
                .is_none_or(|n| n > MAX_REPEAT_BYTES)
        }) {
            return self.notify("repeat too large");
        }
        let fx = self.edit(view, false, |text, sel, ending| {
            let pieces: Vec<String> = values
                .iter()
                .map(|v| with_line_ending(v, ending.as_str()).repeat(reps))
                .collect();
            let last = pieces.last().cloned().unwrap_or_default();
            // Empty ranges take no piece (Helix skips them before taking
            // the next).
            let edits = sel
                .ranges()
                .iter()
                .filter(|r| !r.is_empty())
                .enumerate()
                .map(|(i, r)| (r.start()..r.end(), pieces.get(i).unwrap_or(&last).clone()));
            let changes = ChangeSet::from_edits(text.byte_len(), edits)
                .map_err(crate::transaction::TransactionError::from)?;
            Ok(Transaction::new(changes, None))
        });
        fx.or(self.exit_select(view))
    }

    /// Leaves select (extend) mode for normal mode, if `view` is in it.
    pub(crate) fn exit_select(&mut self, view: ViewId) -> Effects {
        if self
            .views
            .get(view)
            .is_some_and(|v| v.mode == ModeId::EXTEND)
        {
            self.set_mode(view, ModeId::NORMAL)
        } else {
            Effects::default()
        }
    }

    /// The text of every range of `view` (or the primary's alone).
    pub(super) fn fragments(&self, view: ViewId, primary_only: bool) -> Option<Vec<String>> {
        let (_, doc) = self.view_document(view)?;
        let selection = doc.selection(view)?;
        let text = doc.text();
        let piece = |r: &Range| {
            text.slice(r.start()..r.end())
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        Some(if primary_only {
            vec![piece(selection.primary())]
        } else {
            selection.ranges().iter().map(piece).collect()
        })
    }

    /// Handles an event while the prompt is open.
    /// Applies `edit` to the open prompt's input.
    pub(crate) fn prompt_edit(&mut self, edit: fn(&mut Prompt)) -> Effects {
        match self.prompt.as_mut() {
            Some(p) if !p.kind().is_question() => {
                edit(p);
                Effects {
                    prompt: true,
                    ..Effects::default()
                }
            }
            _ => Effects::default(),
        }
    }

    /// Saves the focused document (to `path`, if given) and quits once
    /// that succeeds.
    pub(crate) fn save_quit(&mut self, path: Option<&str>) -> Effects {
        self.quit_after = self
            .focus
            .and_then(|v| self.view_doc_id(v).ok())
            .map(|doc| QuitAfter::Save {
                doc,
                ahead: self.saves_owed.get(doc).copied().unwrap_or(0),
            });
        self.run_named(
            "save",
            &Context {
                view: None,
                count: None,
                arg: path,
            },
        )
    }

    /// Runs a command line: `name [argument]`, with the aliases `w`
    /// (save), `q`, `q!`, `wq`, `o`/`e` (open), `set` and `setlocal`
    /// (`name value`; without a value, show it).
    pub(crate) fn command_line(&mut self, line: &str) -> Effects {
        let line = line.trim();
        if let Some(fx) = self.handle_line(line) {
            return fx;
        }
        // `s/pattern/replacement/` and `%s/…/…/` (any delimiter that is
        // not a letter, digit, or space).
        let substitution = |rest: &str| {
            rest.chars()
                .next()
                .is_some_and(|c| !c.is_alphanumeric() && !c.is_whitespace())
        };
        if let Some(view) = self.focus {
            if let Some(spec) = line.strip_prefix("%s").filter(|r| substitution(r)) {
                return self.replace(view, true, spec);
            }
            if let Some(spec) = line.strip_prefix('s').filter(|r| substitution(r)) {
                return self.replace(view, false, spec);
            }
        }
        let (name, arg) = match line.split_once(' ') {
            Some((name, arg)) => (name, Some(arg.trim()).filter(|a| !a.is_empty())),
            None => (line, None),
        };
        let cx = |arg| Context {
            view: None,
            count: None,
            arg,
        };
        match name {
            "" => Effects::default(),
            "w" => self.run_named("save", &cx(arg)),
            "q" => self.run_named("quit", &cx(None)),
            "q!" => self.run_named("quit-force", &cx(None)),
            "wq" => self.save_quit(arg),
            "o" | "e" => self.run_named("open", &cx(arg)),
            "cd" => self.run_named("change-current-directory", &cx(arg)),
            "pwd" => self.run_named("show-directory", &cx(None)),
            "noh" | "nohlsearch" => self.run_named("search-clear", &cx(None)),
            "sp" => self.run_named("split", &cx(None)),
            "vs" => self.run_named("vsplit", &cx(None)),
            "on" => self.run_named("only", &cx(None)),
            "set" | "setlocal" => {
                let scope = if name == "set" {
                    Scope::Global
                } else {
                    match self.focus {
                        Some(v) => Scope::View(v),
                        None => return self.notify("setlocal: no view"),
                    }
                };
                let (option, value) = match arg.and_then(|a| a.split_once(' ')) {
                    Some((o, v)) => (o, Some(v.trim())),
                    None => (arg.unwrap_or(""), None),
                };
                match value {
                    Some(value) => match self.set_option_text(scope, option, value) {
                        Ok(()) => self.notify(format_args!("{option} = {value}")),
                        Err(e) => self.notify(e),
                    },
                    None => match self.options.id(option) {
                        Some(id) => {
                            let value = self.option(id, self.focus);
                            let shown =
                                value.map_or_else(String::new, |v| self.options.format(id, v));
                            self.notify(format_args!("{option} = {shown}"))
                        }
                        None => self.notify(OptionError::Unknown(option.to_owned())),
                    },
                }
            }
            _ => self.run_named(name, &cx(arg)),
        }
    }

    /// Closes the prompt with `yes` (Enter, `y`) or no (Esc, `n`) and acts
    /// on it.
    pub(crate) fn answer(&mut self, yes: bool) -> Effects {
        let Some(prompt) = self.prompt.take() else {
            return Effects::default();
        };
        let mut fx = Effects {
            prompt: true,
            ..Effects::default()
        };
        // Enter on a search pattern that does not compile: keep the prompt
        // and say why, rather than accepting the last valid prefix searched
        // for while typing.
        if yes
            && matches!(prompt.kind(), PromptKind::Search { .. })
            && let Some(error) = self.invalid_search_draft(prompt.input())
        {
            self.prompt = Some(prompt);
            fx.message = self.report(Some(error));
            return fx;
        }
        let input = prompt.input().to_owned();
        match prompt.into_kind() {
            // Answered to the plugin's task, Esc included.
            kind @ (PromptKind::Plugin { .. } | PromptKind::PluginConfirm { .. }) => {
                self.plugin_prompt_answered(&kind, yes, &input);
                fx.requests = true;
            }
            PromptKind::Search { .. } => {
                fx = fx.or(self.search_closed(yes));
            }
            kind if !yes => {
                // Declining `:wq`'s overwrite or save-as cancels its quit.
                if let PromptKind::SaveAs(doc) | PromptKind::Overwrite { doc, .. } = kind {
                    self.cancel_quit_after(doc);
                }
                fx.message = self.report(None::<String>);
            }
            PromptKind::ForCommand { id, by } => {
                let cx = Context {
                    arg: Some(&input),
                    ..Context::default()
                };
                fx = fx.or(self.acting_as(by, |ed| ed.run(id, &cx)));
            }
            PromptKind::Open if !input.is_empty() => {
                self.request(Request::Open {
                    path: input.into(),
                    target: OpenTarget::default(),
                });
            }
            PromptKind::SaveAs(doc) if !input.is_empty() => {
                self.request(Request::Save {
                    doc,
                    path: input.into(),
                    force: false,
                });
            }
            PromptKind::Command => {
                fx = fx.or(self.command_line(&input));
            }
            // Enter on an empty pattern closes the prompt, as in every
            // other prompt.
            PromptKind::Regex(_) if input.is_empty() => {}
            PromptKind::Regex(action) => {
                if let Some(view) = self.focus {
                    fx = fx.or(self.regex_command(view, action, Some(&input)));
                }
            }
            PromptKind::Open => {}
            // Enter on an empty save-as: nothing saved, so no quit.
            PromptKind::SaveAs(doc) => self.cancel_quit_after(doc),
            PromptKind::Overwrite { doc, path } => {
                // The destination that conflicted, not the document's own
                // path: a save-as must not turn into a forced save of the
                // original.
                if self.documents.contains_key(doc) {
                    // `:wq` waits for this save, after any still owed.
                    if self.quit_after == Some(QuitAfter::Asking(doc)) {
                        self.quit_after = Some(QuitAfter::Save {
                            doc,
                            ahead: self.saves_owed.get(doc).copied().unwrap_or(0),
                        });
                    }
                    self.request(Request::Save {
                        doc,
                        path,
                        force: true,
                    });
                }
            }
            PromptKind::Shell(action) if !input.trim().is_empty() => {
                fx = fx.or(match action {
                    super::ShellAction::Compile => self.compile_command(input.trim()),
                    action => self.filter_command(action, input.trim()),
                });
            }
            // Enter on an empty command runs nothing (Helix).
            PromptKind::Shell(_) => {}
            PromptKind::StopRun { command, dir } => {
                fx = fx.or(self.stop_and_compile(command, dir));
            }
            PromptKind::Quit => return self.quit_now(),
            PromptKind::CloseView(view) => {
                let closed = self.close_view_now(view);
                fx.text |= closed.text;
                fx.quit |= closed.quit;
            }
            // A picker's query is never the editor's prompt.
            PromptKind::Picker => {}
        }
        fx
    }

    /// Cancels a quit waiting for `doc`'s save (or for saves in general).
    fn cancel_quit_after(&mut self, doc: DocumentId) {
        if matches!(self.quit_after, Some(QuitAfter::Saves))
            || matches!(self.quit_after, Some(QuitAfter::Save { doc: d, .. } | QuitAfter::Asking(d)) if d == doc)
        {
            self.quit_after = None;
        }
    }

    pub(crate) fn view_doc_id(&self, view: ViewId) -> Result<DocumentId, EditorError> {
        self.views
            .get(view)
            .map(|v| v.doc)
            .ok_or(EditorError::NoSuchView(view))
    }
}

/// Where [`Editor::paste`] puts each piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Paste {
    Before,
    After,
    Cursor,
}

/// `s` with every line ending (`\r\n`, `\n`) written as `ending`. A lone
/// `\r` is content, as everywhere in `Text`.
fn with_line_ending(s: &str, ending: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                out.push_str(ending);
            }
            '\n' => out.push_str(ending),
            c => out.push(c),
        }
    }
    out
}

/// Whether `text` ends with a line break (`\n` or `\r\n`): its last
/// line, the row after the break, is empty.
fn ends_with_line_break(text: &crate::Text) -> bool {
    let last = text.line_count() - 1;
    last > 0 && text.line_range(last).is_ok_and(|r| r.is_empty())
}

/// Whether every range is whole lines: it spans a line break, starts at a
/// line's start and ends at the next line's start or the text's end
/// (Helix's `selection_is_linewise`).
fn selection_is_linewise(text: &crate::Text, selection: &Selection) -> bool {
    selection.ranges().iter().all(|r| {
        let whole = || -> Result<bool, crate::TextError> {
            let start_line = text.line_of_offset(r.start())?;
            if r.is_empty() || start_line == text.line_of_offset(r.end())? {
                return Ok(false);
            }
            let end_line = text.line_of_offset(super::mode::prev(text, r.end()))?;
            let end = if end_line + 1 < text.line_count() {
                text.line_start(end_line + 1)?
            } else {
                text.byte_len()
            };
            Ok(text.line_start(start_line)? == r.start() && end == r.end())
        };
        whole().unwrap_or(false)
    })
}
