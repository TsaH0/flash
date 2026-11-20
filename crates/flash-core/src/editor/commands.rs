//! Commands that reach outside the core (files, the system clipboard,
//! suspend) or ask the user first (the prompt), plus the register.
//!
//! The core never performs I/O: these commands queue a [`Request`] and
//! the frontend carries it out, reporting back through
//! [`Editor::saved`] and [`Editor::opened`]. A replayed trace performs no
//! requests, so it can never write a file.

use std::path::{Path, PathBuf};

use super::prompt::{Prompt, PromptKind};
use super::{Context, DocumentId, Editor, EditorError, Effects, OptionError, Scope, ViewId};
use crate::document::{Document, NodeId};
use crate::file::{DiskState, LoadError, Loaded, SaveError, SaveMethod, Saved};
use crate::text::Text;
use crate::transaction::Transaction;

/// Something the editor needs the frontend to do.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Request {
    /// Save `doc` to `path` (`file::save` with the document's text, BOM,
    /// and disk state), then call [`Editor::saved`]. `force` skips the
    /// conflict check (the user said to overwrite).
    Save {
        doc: DocumentId,
        path: PathBuf,
        force: bool,
    },
    /// Load `path` (`file::load`), then call [`Editor::opened`].
    Open { path: PathBuf },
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
    /// [`Editor::syntax_done`] (Stage 9).
    Syntax(crate::syntax::SyntaxJob),
    /// Forget the syntax worker's tree for this document (closed, or its
    /// language changed).
    SyntaxClose(DocumentId),
    /// Open `doc` (at `path`, in `language`, its text at `revision`) on
    /// `server`, starting the server for the file's workspace root if
    /// needed (Stage 10). A document already attached is moved: closed on
    /// its server and opened again there if it is the same one (a
    /// save-as), else detached from the old one first (Stage 10b).
    LspAttach {
        doc: DocumentId,
        server: Box<crate::lsp::ServerConfig>,
        path: PathBuf,
        language: String,
        text: Text,
        revision: crate::document::Revision,
        /// The attachment's number: the manager stamps the document's
        /// diagnostics with it (owner review of 10b).
        attachment: u64,
    },
    /// Bring `doc`'s server up to `revision` (`text` is the text there).
    LspSync {
        doc: DocumentId,
        sync: crate::lsp::Sync,
        text: Text,
        revision: crate::document::Revision,
    },
    /// Close `doc` on its server (closed, its language or path changed,
    /// or `lsp` turned off).
    LspDetach { doc: DocumentId },
    /// Ask `call.doc`'s server (definition, hover, completion); the answer
    /// goes to [`Editor::lsp_reply`].
    LspCall(crate::lsp::Call),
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
    /// The disk state the conflict check compares against: the document's,
    /// if `path` is where it was loaded from or last saved to; `None` for a
    /// new path (which must not exist yet).
    pub expected: Option<DiskState>,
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

/// A quit waiting for a save (Stage 7c follow-up review F2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuitAfter {
    /// `:wq`: quit once this document's save succeeds. A conflict keeps
    /// it while the overwrite question is open; a failure, a declined
    /// overwrite, or a cancelled save-as cancels it.
    Save(DocumentId),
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
        self.queue_lsp_syncs();
        std::mem::take(&mut self.requests)
    }

    /// The requests waiting to be taken.
    pub fn requests(&self) -> &[Request] {
        &self.requests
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

    /// Starts saving `doc` to `path`: the text, BOM, and expected disk
    /// state to hand to `file::save` on another thread. Ends the open undo
    /// group, so typing during the save starts a new node and the snapshot's
    /// node keeps exactly the text being written. `None` if `doc` is gone.
    pub fn save_snapshot(&mut self, doc: DocumentId, path: &Path) -> Option<SaveSnapshot> {
        let d = self.documents.get_mut(doc)?;
        d.checkpoint();
        d.save_started(d.history().head());
        Some(SaveSnapshot {
            text: d.text().clone(),
            bom: d.bom(),
            expected: if d.path() == Some(path) {
                d.disk().copied()
            } else {
                None
            },
            node: d.history().head(),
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
        // A save under another path (save-as) re-detects the language
        // and reattaches the language server (Stage 10).
        let mut relocated = false;
        // What closing a prompt the conflict question replaced did.
        let mut closed = Effects::default();
        let message = match result {
            Ok(saved) => {
                document.mark_saved_node(path.clone(), saved.disk, node);
                relocated = true;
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
                    "saved {}{how}, {} bytes{sync}",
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
        let fx = closed.or(Effects {
            message: self.report(Some(message).filter(|m| !m.is_empty())),
            prompt: true,
            text: true,
            ..Effects::default()
        });
        // `:wq` (or a quit waiting for saves): quit once the save it waits
        // for went through, asking if anything is still unsaved.
        let waiting = match self.quit_after {
            Some(QuitAfter::Save(d)) => d == doc,
            Some(QuitAfter::Saves) => true,
            None => false,
        };
        if waiting {
            match &outcome {
                Outcome::Saved => {
                    self.quit_after = None;
                    return fx.or(self.quit_command());
                }
                // The overwrite question decides.
                Outcome::Conflict => {}
                Outcome::Failed => self.quit_after = None,
            }
        }
        fx
    }

    /// Reports the outcome of a [`Request::Open`] of `path`: opens the
    /// file in a new focused view, a missing file as a new empty document,
    /// or shows the error.
    pub fn opened(&mut self, path: PathBuf, result: Result<Loaded, LoadError>) -> Effects {
        let (view, message) = match result {
            Ok(loaded) => {
                let view = self.open_document(Document::from_loaded(loaded, path.clone()));
                (Some(view), None)
            }
            Err(LoadError::NotFound) => {
                let message = format!("{}: new file", display(&path));
                let view = self.open_document(self.new_document(Some(path.clone())));
                (Some(view), Some(message))
            }
            Err(e) => (None, Some(format!("{}: {e}", display(&path)))),
        };
        let mut fx = Effects {
            text: true,
            selection: true,
            scroll: true,
            message: self.report(message),
            ..Effects::default()
        };
        // A definition waiting for this file (Stage 10); a failed load
        // drops it.
        fx = fx.or(self.lsp_opened(&path, view));
        if let Some(view) = self.focus {
            fx.scroll |= self.scroll(view);
        }
        fx
    }

    // ---- key commands ----

    pub(crate) fn request(&mut self, request: Request) {
        self.requests.push(request);
    }

    pub(crate) fn open_prompt(&mut self, kind: PromptKind, label: impl Into<String>) -> Effects {
        let closed = self.show_prompt(Prompt::new(kind, label, String::new()));
        closed.or(Effects {
            prompt: true,
            message: self.report(None::<String>),
            ..Effects::default()
        })
    }

    /// Shows `prompt`. A prompt already open is first closed as Esc closes
    /// it, so what it stood for ends with it: a search puts the selection
    /// back, a declined save-as or overwrite drops the `:wq` waiting on it
    /// (Stage 10b #5). Returns what closing it did.
    fn show_prompt(&mut self, prompt: Prompt) -> Effects {
        let closed = if self.prompt.is_some() {
            self.answer(false)
        } else {
            Effects::default()
        };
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
            .filter(|d| d.is_modified() && !d.is_being_saved())
            .count();
        if modified == 0 {
            if self.documents.values().any(|d| d.is_modified()) {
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
    /// document. Closing a document's last view closes the document;
    /// closing the editor's last view quits.
    pub(crate) fn close_view_command(&mut self, view: ViewId) -> Effects {
        let Ok(doc) = self.view_doc_id(view) else {
            return Effects::default();
        };
        let document = &self.documents[doc];
        if document.views().count() == 1 && document.is_modified() {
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
        if self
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

    /// Copies every range's text into the register (and the system
    /// clipboard, joined by the document's line ending); `cut` also
    /// deletes it, as its own undo step.
    pub(crate) fn copy(&mut self, view: ViewId, cut: bool) -> Effects {
        let Ok(doc) = self.view_doc_id(view) else {
            return Effects::default();
        };
        let document = &self.documents[doc];
        let Some(selection) = document.selection(view) else {
            return Effects::default();
        };
        if selection.ranges().iter().all(|r| r.is_empty()) {
            return Effects {
                message: self.report(Some("nothing selected")),
                ..Effects::default()
            };
        }
        let text = document.text();
        let pieces: Vec<String> = selection
            .ranges()
            .iter()
            .map(|r| {
                text.slice(r.start()..r.end())
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            })
            .collect();
        let joined = pieces.join(document.line_ending().as_str());
        let n = pieces.len();
        self.register = pieces;
        self.request(Request::Clipboard { text: joined });
        let s = if n == 1 { "" } else { "s" };
        let message = format!("{} {n} selection{s}", if cut { "cut" } else { "copied" });
        let mut fx = Effects::default();
        if cut {
            // The delete first: it reports its own result, which would
            // clear a message set before it (Stage 10b #13). Its error,
            // if any, is the message.
            let edit = self.edit(view, false, |t, sel, _| Transaction::delete(t, sel));
            fx.text |= edit.text;
            fx.selection |= edit.selection;
            fx.message |= edit.message;
            if !self.message.is_empty() {
                return fx;
            }
        }
        fx.message |= self.report(Some(message));
        fx
    }

    /// Pastes the register: piece `i` at range `i` when the counts match,
    /// else all pieces joined at every range. Its own undo step.
    pub(crate) fn paste_register(&mut self, view: ViewId) -> Effects {
        if self.register.is_empty() {
            return Effects {
                message: self.report(Some("nothing to paste")),
                ..Effects::default()
            };
        }
        let register = std::mem::take(&mut self.register);
        let fx = self.edit(view, false, |t, sel, ending| {
            let k = sel.ranges().len();
            if register.len() == k {
                Transaction::paste(t, sel, &register)
            } else {
                let joined = register.join(ending.as_str());
                Transaction::paste(t, sel, &vec![joined; k])
            }
        });
        self.register = register;
        fx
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

    /// Runs a command line: `name [argument]`, with the aliases `w`
    /// (save), `q`, `q!`, `wq`, `o`/`e` (open), `set` and `setlocal`
    /// (`name value`; without a value, show it).
    pub(crate) fn command_line(&mut self, line: &str) -> Effects {
        let line = line.trim();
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
            "wq" => {
                self.quit_after = self
                    .focus
                    .and_then(|v| self.view_doc_id(v).ok())
                    .map(QuitAfter::Save);
                self.run_named("save", &cx(arg))
            }
            "o" | "e" => self.run_named("open", &cx(arg)),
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
        // and say why, rather than accepting the last valid prefix
        // searched for while typing (Stage 7c review R7).
        if yes && matches!(prompt.kind(), PromptKind::Search { .. }) {
            if let Some(error) = self.invalid_search_draft(prompt.input()) {
                self.prompt = Some(prompt);
                fx.message = self.report(Some(error));
                return fx;
            }
        }
        let input = prompt.input().to_owned();
        match prompt.into_kind() {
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
            PromptKind::Open if !input.is_empty() => {
                self.request(Request::Open { path: input.into() });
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
            // other prompt (it used to reopen it; Stage 10b).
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
                // original (Stage 7c review R1).
                if self.documents.contains_key(doc) {
                    self.request(Request::Save {
                        doc,
                        path,
                        force: true,
                    });
                }
            }
            PromptKind::Quit => return self.quit_now(),
            PromptKind::CloseView(view) => {
                let closed = self.close_view_now(view);
                fx.text |= closed.text;
                fx.quit |= closed.quit;
            }
        }
        fx
    }

    /// Cancels a quit waiting for `doc`'s save (or for saves in general).
    fn cancel_quit_after(&mut self, doc: DocumentId) {
        if matches!(self.quit_after, Some(QuitAfter::Saves))
            || self.quit_after == Some(QuitAfter::Save(doc))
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
