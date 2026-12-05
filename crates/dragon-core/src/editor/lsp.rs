//! Language servers through the editor (PLAN Stage 10): which server a
//! document is attached to, and the requests that attach, sync and
//! detach it. The transport is `dragon-lsp`'s; this is plain data.
//!
//! A document is attached when the `lsp` option is on, it has a path (a
//! server names documents by file URI) and a language, and a server is
//! configured for that language (`[languages.<name>] language-servers`,
//! the first one: one server per language in this stage). Its language
//! is the detected or chosen one whatever its highlighting (`syntax` off
//! and `syntax-max-bytes` do not detach it). A change of language, of
//! path (save-as), of the option, or of the configuration detaches it
//! and attaches it again as it should be.

use std::path::PathBuf;

use super::{
    DocumentId, Editor, Effects, ModeId, OpenTarget, OptionId, OptionValue, Owner, Request, ViewId,
};
use crate::document::{Document, Revision};
use crate::lsp::{
    Call, CallKind, Diagnostics, DocLsp, Location, MAX_DIAGNOSTICS, Popup, PopupContent, Reply,
    ReplyBody, ReplyOutcome, ServerConfig, Severity,
};
use crate::marker::{MarkerSpec, OnDelete};
use crate::{Assoc, ChangeSet, Range, Selection, Transaction};

/// The call waiting for its reply: what it was asked for, so the reply
/// can be checked against what is current (session, revision, view,
/// cursor) before it is used.
#[derive(Debug, Clone)]
pub(crate) struct PendingCall {
    id: u64,
    kind: CallKind,
    view: ViewId,
    doc: DocumentId,
    revision: Revision,
    at: usize,
    session: u64,
    attachment: u64,
    /// Asked by `auto-completion`, not a key: no message for an empty
    /// answer, a failure, or no server.
    auto: bool,
    /// The view's mode when asked: hover and completion answers are shown
    /// only if it is still the view's mode.
    mode: ModeId,
    /// A workspace symbol call's picker and the source its answer fills
    /// (Stage 11c-2).
    picker: Option<(crate::picker::PickerId, u64)>,
}

impl PendingCall {
    pub(crate) fn kind(&self) -> &CallKind {
        &self.kind
    }
}

/// A definition in a file being loaded: where to put the cursor once it
/// is open.
#[derive(Debug, Clone)]
pub(crate) struct PendingGoto {
    /// The navigation that asked: a newer one supersedes it.
    visit: u64,
    path: PathBuf,
    line: u32,
    character: u32,
    utf16: bool,
}

/// The namespace of language servers' diagnostic markers (the built-ins'
/// from startup, like `mark`).
pub const LSP_NAMESPACE: &str = "lsp";

/// Summary of the most severe LSP diagnostic on a single line, for
/// Helix-style inline diagnostics next to lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineDiagnostic {
    pub severity: Severity,
    pub message: String,
    /// Total diagnostics on this line (when > 1, renderers can show `(+N)`).
    pub count: usize,
}

fn severity_rank(s: Severity) -> u8 {
    match s {
        Severity::Error => 3,
        Severity::Warning => 2,
        Severity::Info => 1,
        Severity::Hint => 0,
    }
}

impl Editor {
    /// The servers configured for `language`, in order: the user's
    /// `[languages.<language>]` if it has one, else the defaults'; each
    /// name resolved in the user's `[language-server.<name>]`, else the
    /// defaults' (a user's definition replaces the default as a whole).
    pub fn lsp_servers_for(&self, language: &str) -> Vec<ServerConfig> {
        let names = self.lsp_languages[1]
            .get(language)
            .or_else(|| self.lsp_languages[0].get(language));
        names
            .into_iter()
            .flatten()
            .filter_map(|n| {
                self.lsp_servers[1]
                    .get(n)
                    .or_else(|| self.lsp_servers[0].get(n))
                    .cloned()
            })
            .collect()
    }

    fn lsp_enabled(&self, doc: DocumentId) -> bool {
        self.options.get(OptionId::LSP, None, Some(doc)) == Some(OptionValue::Bool(true))
    }

    /// Attaches `doc` to the server it should have, detaching it from the
    /// one it has if that differs (or its path changed). Queues
    /// [`Request::LspDetach`] and [`Request::LspAttach`] as needed.
    pub(crate) fn apply_lsp(&mut self, doc: DocumentId) {
        let Some(document) = self.documents.get(doc) else {
            return;
        };
        let language = document
            .language()
            .and_then(|l| self.language_info(l))
            .map(|i| i.name.clone());
        // Absolute against the editor's own directory: the server would
        // resolve a relative path against the process's, which a `:cd`
        // finishing on the I/O worker may already have moved; and `:cd`
        // anchors the document's path to this same absolute one, so the
        // attachment is not seen as moved (review of DECISIONS 170).
        let wanted = match (&language, document.path(), self.lsp_enabled(doc)) {
            (Some(language), Some(path), true) => self
                .lsp_servers_for(language)
                .into_iter()
                .next()
                .map(|server| (server, self.absolute(path))),
            _ => None,
        };
        let current = document
            .lsp_state()
            .map(|l| (l.config.clone(), l.path.clone(), l.language.clone()));
        // The whole configuration: a changed command, args or roots is a
        // different server (Stage 10b). The path and the language: a
        // different attachment, maybe on the same server (owner review).
        let same = match (&wanted, &current) {
            (Some((server, path)), Some((config, at, was))) => {
                server == config && path == at && language.as_ref() == Some(was)
            }
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if current.is_some() {
            // A reattach moves the document itself (on the same server if
            // it can, so a save-as does not restart it; Stage 10b): only
            // a document leaving its server is detached.
            if wanted.is_none() {
                self.requests.push(Request::LspDetach { doc });
            }
            self.clear_diagnostics(doc);
            // What was asked of the old attachment is answered for it, not
            // for the new one, even on the same server session.
            if self.lsp_call.as_ref().is_some_and(|c| c.doc == doc) {
                self.lsp_call = None;
            }
            if self.popup.as_ref().is_some_and(|p| p.doc == doc) {
                self.close_popup();
            }
        }
        let Some(document) = self.documents.get_mut(doc) else {
            return;
        };
        match wanted {
            Some((server, path)) => {
                let language = language.unwrap_or_default();
                let attachment = self.next_lsp_attachment;
                self.next_lsp_attachment += 1;
                document.set_lsp(Some(DocLsp::new(
                    server.clone(),
                    path.clone(),
                    language.clone(),
                    attachment,
                )));
                self.requests.push(Request::LspAttach {
                    doc,
                    server: Box::new(server),
                    path,
                    language,
                    text: document.text().clone(),
                    lone_crs: document.lone_crs(),
                    revision: document.revision(),
                    attachment,
                });
            }
            None => document.set_lsp(None),
        }
    }

    /// `doc` is open on server session `session` (a start or a restart):
    /// replies and diagnostics from any other session are stale, and the
    /// previous session's diagnostics are cleared. Ignored if `doc` is not
    /// attached.
    pub fn lsp_attached(&mut self, doc: DocumentId, session: u64) -> Effects {
        let Some(lsp) = self.documents.get_mut(doc).and_then(|d| d.lsp_state_mut()) else {
            return Effects::default();
        };
        lsp.failed = None;
        if lsp.session == Some(session) {
            return Effects::default();
        }
        lsp.session = Some(session);
        self.clear_diagnostics(doc)
    }

    /// `doc`'s server gave up for good (`why`, already on the status
    /// line): requests say so instead of waiting for it to start, until a
    /// session attaches the document again (a reload that changes the
    /// server's configuration reattaches it). Ignored if `doc` is not
    /// attached.
    pub fn lsp_failed(&mut self, doc: DocumentId, why: String) -> Effects {
        let Some(lsp) = self.documents.get_mut(doc).and_then(|d| d.lsp_state_mut()) else {
            return Effects::default();
        };
        lsp.failed = Some(why);
        if lsp.session.take().is_none() {
            return Effects::default();
        }
        self.clear_diagnostics(doc)
    }

    /// Session `session` ended for `doc` (its server crashed, stopped, or
    /// did not start in time): until a new session attaches it, its
    /// replies and diagnostics are stale, and the old session's
    /// diagnostics are cleared. Ignored for any other session.
    pub fn lsp_stopped(&mut self, doc: DocumentId, session: u64) -> Effects {
        let Some(lsp) = self.documents.get_mut(doc).and_then(|d| d.lsp_state_mut()) else {
            return Effects::default();
        };
        if lsp.session != Some(session) {
            return Effects::default();
        }
        lsp.session = None;
        self.clear_diagnostics(doc)
    }

    /// Installs a diagnostics batch as markers in the `lsp` namespace,
    /// replacing the document's previous ones, if it is current: the
    /// document is attached, the batch is from its server session, and
    /// for its current revision (owner decision: version-matched only).
    /// Each marker does not grow at its edges and is removed when its text
    /// is deleted; it is drawn in `diagnostic.<severity>`. At most
    /// [`MAX_DIAGNOSTICS`] are kept (the transport caps them too).
    ///
    /// While a view of the document is in an insert mode, the batch is
    /// held instead, and shown when none is (owner, 2026-11-30: a word
    /// being typed turned red at each prefix; Neovim's default).
    pub fn lsp_diagnostics(&mut self, batch: Diagnostics) -> Effects {
        let Some(document) = self.documents.get(batch.doc) else {
            return Effects::default();
        };
        let current = document
            .lsp_state()
            .is_some_and(|l| l.session == Some(batch.session) && l.attachment == batch.attachment)
            && document.revision() == batch.revision;
        if !current {
            return Effects::default();
        }
        if self.inserting_in(batch.doc) {
            if let Some(lsp) = self
                .documents
                .get_mut(batch.doc)
                .and_then(|d| d.lsp_state_mut())
            {
                lsp.held = Some(batch);
            }
            return Effects::default();
        }
        let Some(document) = self.documents.get(batch.doc) else {
            return Effects::default();
        };
        let text = document.text().clone();
        let len = text.byte_len();
        let Some(ns) = self.namespace(LSP_NAMESPACE) else {
            return Effects::default();
        };
        let n = batch.items.len().min(MAX_DIAGNOSTICS);
        let mut specs = Vec::with_capacity(n);
        let mut messages = Vec::with_capacity(n);
        for (i, d) in batch.items.into_iter().take(n).enumerate() {
            let decoration = Some(self.scope(d.severity.scope()));
            // On character boundaries (start back, end on), so one bad
            // range from a server does not refuse the batch (owner audit).
            let start = text.floor_char_boundary(d.start.min(len));
            let mut end = d.end.clamp(start, len);
            while !text.is_char_boundary(end) {
                end += 1;
            }
            specs.push(MarkerSpec {
                start_gravity: Assoc::After,
                end_gravity: Assoc::Before,
                on_delete: OnDelete::Invalidate,
                data: i as u64,
                decoration,
                ..MarkerSpec::new(start, end, ns, Owner::BUILTIN)
            });
            messages.push((d.severity, d.message));
        }
        // The old ones are removed only once the new ones are in: a batch
        // that is refused leaves them (owner audit).
        let old: Vec<_> = self
            .documents
            .get(batch.doc)
            .map(|d| {
                d.markers()
                    .iter()
                    .filter(|m| m.namespace == ns)
                    .map(|m| m.id)
                    .collect()
            })
            .unwrap_or_default();
        let Some(document) = self.documents.get_mut(batch.doc) else {
            return Effects::default();
        };
        if document.add_markers(specs).is_err() {
            return Effects::default();
        }
        let old: std::collections::HashSet<_> = old.into_iter().collect();
        let removed = document.remove_markers_where(|m| old.contains(&m.id));
        let added = !messages.is_empty();
        if let Some(lsp) = document.lsp_state_mut() {
            lsp.messages = messages;
        }
        let fx = Effects {
            markers: removed > 0 || added,
            ..Effects::default()
        };
        // Delivered now when the frontend hands a batch over between
        // operations (no key need follow); inside one, at its end.
        if removed > 0 || added {
            let doc = batch.doc;
            return fx.or(self.delivering(|ed| {
                ed.emit(super::EditorEvent::DiagnosticsChanged { doc });
                Effects::default()
            }));
        }
        fx
    }

    /// Whether a view of `doc` is in an insert mode (one whose unbound
    /// keys insert).
    fn inserting_in(&self, doc: DocumentId) -> bool {
        self.documents.get(doc).is_some_and(|d| {
            d.views().any(|v| {
                self.views
                    .get(v)
                    .is_some_and(|v| self.modes.flags(v.mode).insert_unbound)
            })
        })
    }

    /// Shows `doc`'s held diagnostics batch once no view of it is in an
    /// insert mode; dropped if the text changed since it was made.
    pub(crate) fn release_held_diagnostics(&mut self, doc: DocumentId) -> Effects {
        if self.inserting_in(doc) {
            return Effects::default();
        }
        let held = self
            .documents
            .get_mut(doc)
            .and_then(|d| d.lsp_state_mut())
            .and_then(|l| l.held.take());
        held.map_or_else(Effects::default, |b| self.lsp_diagnostics(b))
    }

    /// Removes `doc`'s diagnostic markers, and a held batch.
    fn clear_diagnostics(&mut self, doc: DocumentId) -> Effects {
        let Some(ns) = self.namespace(LSP_NAMESPACE) else {
            return Effects::default();
        };
        let Some(document) = self.documents.get_mut(doc) else {
            return Effects::default();
        };
        let removed = document.remove_markers_where(|m| m.namespace == ns);
        if let Some(lsp) = document.lsp_state_mut() {
            lsp.messages.clear();
            lsp.held = None;
        }
        let fx = Effects {
            markers: removed > 0,
            ..Effects::default()
        };
        if removed > 0 {
            return fx.or(self.delivering(|ed| {
                ed.emit(super::EditorEvent::DiagnosticsChanged { doc });
                Effects::default()
            }));
        }
        fx
    }

    /// `doc`'s diagnostics as they stand now (their markers mapped through
    /// the edits since), by start: (start, end, severity, message). At
    /// most [`MAX_DIAGNOSTICS`](crate::lsp::MAX_DIAGNOSTICS) (Stage 13c,
    /// for plugins).
    pub fn diagnostics_of(&self, doc: DocumentId) -> Vec<(usize, usize, Severity, &str)> {
        let mut out = Vec::new();
        let (Some(ns), Some(document)) = (self.namespace(LSP_NAMESPACE), self.documents.get(doc))
        else {
            return out;
        };
        let Some(lsp) = document.lsp_state() else {
            return out;
        };
        document
            .markers()
            .for_each_in(0..=document.text().byte_len(), |m| {
                if m.namespace != ns || out.len() >= crate::lsp::MAX_DIAGNOSTICS {
                    return;
                }
                if let Some((severity, message)) = lsp.messages.get(m.data as usize) {
                    out.push((m.start, m.end, *severity, message.as_str()));
                }
            });
        out
    }

    /// The diagnostic under `view`'s primary cursor (the first, by
    /// start), for the status line. O(log markers + hits).
    pub fn diagnostic_at(&self, view: ViewId) -> Option<(Severity, &str)> {
        let ns = self.namespace(LSP_NAMESPACE)?;
        let (_, document) = self.view_document(view)?;
        let head = self.cursor_position(view)?;
        let lsp = document.lsp_state()?;
        let mut found = None;
        document.markers().for_each_in(head..=head, |m| {
            let inside = m.start <= head && (head < m.end || m.start == m.end);
            if found.is_none() && m.namespace == ns && inside {
                found = Some(m.data as usize);
            }
        });
        lsp.messages
            .get(found?)
            .map(|(severity, message)| (*severity, message.as_str()))
    }

    /// The most severe diagnostic on each visible line in `lines` of `doc`,
    /// along with the total diagnostic count on that line (for Helix-style
    /// inline diagnostics and gutter signs). O(log markers + visible hits).
    pub fn line_diagnostics(
        &self,
        doc: DocumentId,
        lines: std::ops::Range<usize>,
    ) -> std::collections::BTreeMap<usize, LineDiagnostic> {
        let mut out: std::collections::BTreeMap<usize, LineDiagnostic> =
            std::collections::BTreeMap::new();
        if lines.is_empty() {
            return out;
        }
        let (Some(ns), Some(document)) = (self.namespace(LSP_NAMESPACE), self.documents.get(doc))
        else {
            return out;
        };
        let Some(lsp) = document.lsp_state() else {
            return out;
        };
        if lsp.messages.is_empty() {
            return out;
        }
        let text = document.text();
        let line_count = text.line_count();
        if lines.start >= line_count {
            return out;
        }
        let last = lines.end.min(line_count).saturating_sub(1);
        let (Ok(a), Ok(b)) = (text.line_range(lines.start), text.line_range(last)) else {
            return out;
        };
        document.markers().for_each_in(a.start..=b.end, |m| {
            if m.namespace != ns {
                return;
            }
            let Some((severity, message)) = lsp.messages.get(m.data as usize) else {
                return;
            };
            let Ok(line) = text.line_of_offset(m.start) else {
                return;
            };
            if line < lines.start || line >= lines.end {
                return;
            }
            let first = message
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .to_owned();
            match out.get_mut(&line) {
                Some(entry) => {
                    entry.count += 1;
                    if severity_rank(*severity) > severity_rank(entry.severity) {
                        entry.severity = *severity;
                        entry.message = first;
                    }
                }
                None => {
                    out.insert(
                        line,
                        LineDiagnostic {
                            severity: *severity,
                            message: first,
                            count: 1,
                        },
                    );
                }
            }
        });
        out
    }

    /// How many of `doc`'s diagnostics are errors and how many warnings,
    /// for the status line. O(diagnostics).
    pub fn diagnostic_counts(&self, doc: DocumentId) -> (usize, usize) {
        let Some(lsp) = self.documents.get(doc).and_then(|d| d.lsp_state()) else {
            return (0, 0);
        };
        lsp.messages
            .iter()
            .fold((0, 0), |(e, w), (severity, _)| match severity {
                Severity::Error => (e + 1, w),
                Severity::Warning => (e, w + 1),
                _ => (e, w),
            })
    }

    /// Queues a [`Request::LspSync`] for each attached document with
    /// commits since its last one. O(documents).
    pub(crate) fn queue_lsp_syncs(&mut self) {
        for (doc, document) in &mut self.documents {
            if let Some(sync) = document.lsp_state_mut().and_then(|l| l.take()) {
                self.requests.push(Request::LspSync {
                    doc,
                    sync,
                    text: document.text().clone(),
                    lone_crs: document.lone_crs(),
                    revision: document.revision(),
                });
            }
        }
    }
}

// ---- calls, replies, the popup (Stage 10.4) ----

impl Editor {
    /// Asks `view`'s document's server `kind` at the primary cursor. The
    /// document's pending changes are queued first, so the server has the
    /// call's revision when the call arrives. A new call replaces the
    /// outstanding one (its reply is then dropped). Completion is refused
    /// for several cursors (owner).
    pub(crate) fn lsp_request(&mut self, view: ViewId, kind: CallKind) -> Effects {
        self.lsp_request_as(view, kind, false)
    }

    /// [`lsp_request`](Self::lsp_request); `auto`: asked by
    /// `auto-completion`, so every refusal is quiet.
    pub(crate) fn lsp_request_as(&mut self, view: ViewId, kind: CallKind, auto: bool) -> Effects {
        let quiet = |ed: &mut Editor, message: &str| {
            if auto {
                Effects::default()
            } else {
                ed.notify(message.to_owned())
            }
        };
        let Some((doc, mode)) = self.views.get(view).map(|v| (v.doc, v.mode)) else {
            return Effects::default();
        };
        let Some(at) = self.cursor_position(view) else {
            return Effects::default();
        };
        let Some(document) = self.documents.get_mut(doc) else {
            return Effects::default();
        };
        let cursors = document.selection(view).map_or(0, |s| s.ranges().len());
        if kind == CallKind::Completion && cursors > 1 {
            return quiet(self, "completion works with one cursor");
        }
        let revision = document.revision();
        let text = document.text().clone();
        let lone_crs = document.lone_crs();
        let Some(lsp) = document.lsp_state_mut() else {
            return quiet(self, "no language server for this document");
        };
        let attachment = lsp.attachment;
        let Some(session) = lsp.session else {
            let message = match &lsp.failed {
                Some(why) => format!("{}: not running ({why})", lsp.server),
                None => format!("{}: starting", lsp.server),
            };
            return quiet(self, &message);
        };
        if let Some(sync) = lsp.take() {
            self.requests.push(Request::LspSync {
                doc,
                sync,
                text,
                lone_crs,
                revision,
            });
        }
        let id = self.next_lsp_call;
        self.next_lsp_call += 1;
        self.requests.push(Request::LspCall(Call {
            id,
            doc,
            revision,
            offset: at,
            kind: kind.clone(),
        }));
        self.plugins.lsp_call = self.acting();
        self.lsp_call = Some(PendingCall {
            id,
            kind,
            view,
            doc,
            revision,
            at,
            session,
            attachment,
            auto,
            mode,
            picker: None,
        });
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// Uses the answer to the outstanding call if it is still current: the
    /// same server session, and the document at the call's revision; hover
    /// and completion also need the call's view focused and its primary
    /// cursor where it was (owner). Anything else is dropped, never
    /// remapped.
    pub fn lsp_reply(&mut self, reply: Reply) -> Effects {
        self.lsp_reply_outcome(reply).0
    }

    /// [`Editor::lsp_reply`], also saying what became of the reply.
    pub fn lsp_reply_outcome(&mut self, reply: Reply) -> (Effects, ReplyOutcome) {
        // A plugin's call is answered to its task (Stage 13c).
        let Some(reply) = self.plugin_lsp_reply(reply) else {
            return (Effects::default(), ReplyOutcome::Stale);
        };
        // The answer acts with the authority of whoever asked: a plugin's
        // definition opens no file (owner review of 12c).
        let asker = self.plugins.lsp_call;
        self.acting_as(asker, |ed| ed.lsp_reply_as_asked(reply))
    }

    fn lsp_reply_as_asked(&mut self, reply: Reply) -> (Effects, ReplyOutcome) {
        let stale = (Effects::default(), ReplyOutcome::Stale);
        let Some(call) = self.lsp_call.take_if(|c| c.id == reply.id) else {
            return stale;
        };
        // A picker's places are tagged with the call's revision and mapped
        // forward when used, so its answer stays good after an edit; the
        // others are about the text as it was asked.
        let mapped = matches!(
            call.kind,
            CallKind::References | CallKind::DocumentSymbols | CallKind::WorkspaceSymbols { .. }
        );
        let current = self.documents.get(call.doc).is_some_and(|d| {
            (mapped || d.revision() == call.revision)
                && d.lsp_state().map(|l| (l.session, l.attachment))
                    == Some((Some(call.session), call.attachment))
        });
        if !current
            || reply.session != call.session
            || reply.doc != call.doc
            || reply.revision != call.revision
        {
            return stale;
        }
        // Not under a prompt or question: its keys are the prompt's.
        let in_place = self.prompt.is_none()
            && self.focus == Some(call.view)
            && self.views.get(call.view).map(|v| v.mode) == Some(call.mode)
            && self.cursor_position(call.view) == Some(call.at);
        use ReplyOutcome::{Empty, Failed, TimedOut, Used};
        // Nobody pressed a key for an automatic ask: nothing to report.
        if call.auto {
            match &reply.body {
                ReplyBody::Failed(_) => return (Effects::default(), Failed),
                ReplyBody::TimedOut => return (Effects::default(), TimedOut),
                ReplyBody::Completion(items) if items.is_empty() => {
                    return (Effects::default(), Empty);
                }
                _ => {}
            }
        }
        match reply.body {
            // A workspace symbol picker waiting for this answer stops
            // waiting: an accept settles against what it has.
            ReplyBody::Failed(why) => {
                let fx = self.notify(format_args!("language server: {why}"));
                (fx.or(self.picker_call_ended(call.picker)), Failed)
            }
            ReplyBody::TimedOut => {
                let fx = self.notify("language server: no answer in time");
                (fx.or(self.picker_call_ended(call.picker)), TimedOut)
            }
            ReplyBody::Definition(None) => (self.notify("no definition found"), Empty),
            ReplyBody::Definition(Some(location)) => (self.goto_location(location), Used),
            ReplyBody::Locations(locations) => self.references_answered(locations),
            ReplyBody::Symbols(symbols) => match call.picker {
                Some((picker, source)) => {
                    let n = symbols.len();
                    let fx = self.workspace_symbols_answered(picker, source, symbols);
                    (fx, if n == 0 { Empty } else { Used })
                }
                None if symbols.is_empty() => (self.notify("no symbols found"), Empty),
                None => (self.symbols_answered(symbols), Used),
            },
            ReplyBody::Hover(_) | ReplyBody::Completion(_) if !in_place => stale,
            ReplyBody::Hover(text) => match text.filter(|t| !t.trim().is_empty()) {
                Some(text) => (self.show_popup(&call, PopupContent::Hover(text)), Used),
                None => (self.notify("no hover information"), Empty),
            },
            // Already matched against the word before the cursor (off the
            // main thread); the reply is used only at the call's revision
            // and cursor, so that word is still the same.
            ReplyBody::Completion(items) => {
                if items.is_empty() {
                    return (self.notify("no completions"), Empty);
                }
                debug_assert_eq!(call.kind, CallKind::Completion);
                let fx = self.show_popup(&call, PopupContent::Completion { items, selected: 0 });
                (fx, Used)
            }
            // Only a plugin's call is answered so, and those go first.
            ReplyBody::Json(_) => stale,
        }
    }

    fn show_popup(&mut self, call: &PendingCall, content: PopupContent) -> Effects {
        self.popup = Some(Popup {
            view: call.view,
            doc: call.doc,
            revision: call.revision,
            at: call.at,
            mode: call.mode,
            content,
        });
        Effects {
            popup: true,
            ..Effects::default()
        }
    }

    /// The popup, if it is still current: its view focused, showing its
    /// document at the same revision, the primary cursor where it was.
    pub fn popup(&self) -> Option<&Popup> {
        let p = self.popup.as_ref()?;
        let current = self.prompt.is_none()
            && self.focus == Some(p.view)
            && self
                .views
                .get(p.view)
                .is_some_and(|v| v.doc == p.doc && v.mode == p.mode)
            && self
                .documents
                .get(p.doc)
                .is_some_and(|d| d.revision() == p.revision)
            && self.cursor_position(p.view) == Some(p.at);
        current.then_some(p)
    }

    /// Drops the popup if it is no longer current. Returns whether it did.
    pub(crate) fn drop_stale_popup(&mut self) -> bool {
        if self.popup.is_some() && self.popup().is_none() {
            self.popup = None;
            true
        } else {
            false
        }
    }

    /// Closes the popup. Returns whether one was open.
    pub(crate) fn close_popup(&mut self) -> bool {
        self.popup.take().is_some()
    }

    /// Whether the completion list is open (its key layer resolves first).
    /// Ends `view`'s outstanding hover or completion call (its answer is
    /// then stale), its popup, and a pending automatic ask: `view` left the
    /// mode they were for.
    pub(crate) fn end_mode_calls(&mut self, view: ViewId) {
        if self.lsp_call.as_ref().is_some_and(|c| {
            c.view == view && matches!(c.kind, CallKind::Hover | CallKind::Completion)
        }) {
            self.lsp_call = None;
        }
        if self.popup.as_ref().is_some_and(|p| p.view == view) {
            self.popup = None;
        }
        self.drop_auto_completion(view);
    }

    pub(crate) fn completion_open(&self) -> bool {
        self.popup()
            .is_some_and(|p| matches!(p.content, PopupContent::Completion { .. }))
    }

    /// Whether hover text is shown (the next key dismisses it).
    pub(crate) fn hover_open(&self) -> bool {
        self.popup
            .as_ref()
            .is_some_and(|p| matches!(p.content, PopupContent::Hover(_)))
    }

    /// Selects the next (`forward`) or previous completion item, wrapping.
    pub(crate) fn completion_select(&mut self, forward: bool) -> Effects {
        if !self.completion_open() {
            return Effects::default();
        }
        if let Some(Popup {
            content: PopupContent::Completion { items, selected },
            ..
        }) = self.popup.as_mut()
        {
            let n = items.len().max(1);
            *selected = if forward {
                (*selected + 1) % n
            } else {
                (*selected + n - 1) % n
            };
        }
        Effects {
            popup: true,
            ..Effects::default()
        }
    }

    /// Inserts the selected completion item: it replaces its edit range,
    /// or the word before the cursor, as one transaction with checkpoints
    /// on both sides, so one undo removes it (owner). The list closes.
    pub(crate) fn completion_accept(&mut self) -> Effects {
        if self.popup().is_none() {
            return Effects::default();
        }
        let popup = self.popup.take().expect("checked current popup");
        // The accepted text is not typing: no automatic ask after it
        // (review of `411cae1`: the next `ret` accepted a second item).
        self.completion_accepted = true;
        let fx = Effects {
            popup: true,
            ..Effects::default()
        };
        let PopupContent::Completion { items, selected } = popup.content else {
            return fx;
        };
        let Some(item) = items.get(selected) else {
            return fx;
        };
        let view = popup.view;
        let Some(document) = self.documents.get(popup.doc) else {
            return fx;
        };
        let text = document.text();
        if document
            .selection(view)
            .is_none_or(|s| s.ranges().len() != 1)
        {
            return fx.or(self.notify("completion works with one cursor"));
        }
        let (start, end) = item
            .replace
            .unwrap_or_else(|| (crate::lsp::word_start(text, popup.at), popup.at));
        let valid = start <= end
            && end <= text.byte_len()
            && text.is_char_boundary(start)
            && text.is_char_boundary(end);
        if !valid {
            return fx.or(self.notify("the completion's range is outside the text"));
        }
        let len = text.byte_len();
        let mut edits = vec![(start..end, item.insert.as_str())];
        for (range, insert) in &item.additional {
            if range.start > range.end
                || range.end > len
                || !text.is_char_boundary(range.start)
                || !text.is_char_boundary(range.end)
            {
                return fx.or(self.notify("the completion's range is outside the text"));
            }
            edits.push((range.clone(), insert.as_str()));
        }
        edits.sort_unstable_by_key(|(r, _)| r.start);
        if edits.windows(2).any(|w| w[0].0.start == w[1].0.start) {
            return fx.or(self.notify("completion edits overlap"));
        }
        let Ok(changes) = ChangeSet::from_edits(len, edits.iter().cloned()) else {
            return fx.or(self.notify("completion edits overlap"));
        };
        // Earlier edits move the primary insertion; later edits don't.
        let mut after = start;
        for (r, insert) in edits.iter().take_while(|(r, _)| r.start < start) {
            after = after - r.len() + insert.len();
        }
        let cursor = Selection::point(after + item.insert.len());
        let _ = self.checkpoint(view);
        let result = self.commit(view, Transaction::new(changes, Some(cursor)));
        let _ = self.checkpoint(view);
        match result {
            Ok(_) => fx.or(Effects {
                text: true,
                selection: true,
                ..Effects::default()
            }),
            Err(e) => fx.or(self.notify(e)),
        }
    }

    /// Moves to a definition: in a document open in the editor, now; else
    /// once its file has loaded ([`Editor::opened`]).
    pub(super) fn goto_location(&mut self, location: Location) -> Effects {
        // An LSP jump is saved on the jumplist first (Helix's
        // `jump_to_location`).
        if let Some(view) = self.focus {
            self.push_jump(view);
        }
        // Supersedes a load still under way for an older jump or error
        // visit (owner review 5).
        self.navigation += 1;
        self.lsp_goto = None;
        let open = location.open.and_then(|(doc, revision, offset)| {
            let document = self.documents.get(doc)?;
            Some(if document.revision() == revision {
                (doc, offset)
            } else {
                (
                    doc,
                    position_in(document, location.line, location.character, location.utf16),
                )
            })
        });
        let open = open.or_else(|| {
            let doc = self.document_at(&location.path)?;
            let document = self.documents.get(doc)?;
            let at = position_in(document, location.line, location.character, location.utf16);
            Some((doc, at))
        });
        if let Some((doc, at)) = open {
            return self.move_to(doc, at);
        }
        self.lsp_goto = Some(PendingGoto {
            visit: self.navigation,
            path: location.path.clone(),
            line: location.line,
            character: location.character,
            utf16: location.utf16,
        });
        self.request(Request::Open {
            path: location.path,
            target: OpenTarget {
                visit: Some(self.navigation),
                ..OpenTarget::default()
            },
        });
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// Where `location` is in a document open now: its document and byte
    /// range (start..end; the start alone without an end). Converted
    /// offsets are used at their revision; after an edit, or for a
    /// document opened since, the line and character are converted
    /// against its text now.
    pub(super) fn lsp_range_now(
        &self,
        location: &Location,
    ) -> Option<(DocumentId, std::ops::Range<usize>)> {
        let end_of = |document: &Document| {
            location
                .end
                .map(|e| position_in(document, e.line, e.character, location.utf16))
        };
        if let Some((doc, revision, start)) = location.open
            && let Some(document) = self.documents.get(doc)
        {
            // Mapped through the edits since (an insertion at the start
            // goes before the range, one at the end after it).
            let end = location.end.and_then(|e| e.offset).unwrap_or(start);
            let mut s = [start];
            let mut e = [end];
            if document.map_from(revision, &mut s, Assoc::After).is_ok()
                && document.map_from(revision, &mut e, Assoc::Before).is_ok()
            {
                return Some((doc, s[0]..e[0].max(s[0])));
            }
            // The history no longer reaches the answer's revision: its
            // line and character, read against the text now.
            let start = position_in(document, location.line, location.character, location.utf16);
            let end = end_of(document).unwrap_or(start);
            return Some((doc, start..end.max(start)));
        }
        let doc = self.document_at(&location.path)?;
        let document = self.documents.get(doc)?;
        let start = position_in(document, location.line, location.character, location.utf16);
        let end = end_of(document).unwrap_or(start);
        Some((doc, start..end.max(start)))
    }

    /// `location`'s file is being opened for navigation `self.navigation`:
    /// once it loads, the cursor goes to the location's start
    /// ([`lsp_opened`](Self::lsp_opened)).
    pub(super) fn await_lsp_goto(&mut self, location: &Location) {
        self.lsp_goto = Some(PendingGoto {
            visit: self.navigation,
            path: location.path.clone(),
            line: location.line,
            character: location.character,
            utf16: location.utf16,
        });
    }

    /// Whether a location is waiting for `path` to load for `visit`.
    pub(super) fn lsp_goto_waits(&self, path: &std::path::Path, visit: Option<u64>) -> bool {
        self.lsp_goto
            .as_ref()
            .is_some_and(|g| g.path == path && Some(g.visit) == visit)
    }

    /// The outstanding call's answer fills picker `picker`'s `source`.
    pub(super) fn attach_call_to_picker(&mut self, picker: crate::picker::PickerId, source: u64) {
        if let Some(call) = self.lsp_call.as_mut() {
            call.picker = Some((picker, source));
        }
    }

    /// A file just opened in `view`: if a definition was waiting for it,
    /// moves the cursor there (one line converted).
    pub(crate) fn lsp_opened(&mut self, path: &std::path::Path, view: Option<ViewId>) -> Effects {
        let visit = self.navigation;
        let Some(goto) = self
            .lsp_goto
            .take_if(|g| g.path == path && g.visit == visit)
        else {
            return Effects::default();
        };
        let Some((doc, at)) = view.and_then(|v| {
            let (v, d) = self.view_document(v)?;
            let at = position_in(d, goto.line, goto.character, goto.utf16);
            Some((v.doc, at))
        }) else {
            return Effects::default();
        };
        self.move_to(doc, at)
    }

    /// Puts the primary cursor of a view of `doc` at `at` (the focused
    /// view if it shows `doc`, else one on screen, else a new view), and
    /// focuses that view.
    fn move_to(&mut self, doc: DocumentId, at: usize) -> Effects {
        let shown = |v: ViewId| self.views.get(v).is_some_and(|view| view.doc == doc);
        let view = self
            .focus
            .filter(|&v| shown(v))
            .or_else(|| self.tiles.iter().map(|&(v, _)| v).find(|&v| shown(v)))
            .or_else(|| {
                self.views
                    .iter()
                    .find(|(_, view)| view.doc == doc)
                    .map(|(v, _)| v)
            });
        let view = match view {
            Some(v) => v,
            None => match self.open_view(doc) {
                Ok(v) => v,
                Err(e) => return self.notify(e),
            },
        };
        let _ = self.set_focus(view);
        let Some(text) = self.documents.get(doc).map(|d| d.text().clone()) else {
            return Effects::default();
        };
        let at = text.floor_char_boundary(at);
        let mut fx = self.reselect(view, |_, _| Ok::<_, String>(Selection::point(at)));
        fx = fx.or(self.enforce_min(view));
        fx.selection = true;
        fx.scroll |= self.scroll(view);
        fx
    }
}

/// Which diagnostic a jump goes to (Stage 11b-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagnosticJump {
    First,
    Last,
    /// The first starting after the cursor.
    Next,
    /// The last starting before it, selected end to start.
    Prev,
}

impl Editor {
    /// `[ D`, `] D`, `] d`, `[ d`: selects a diagnostic of `view`'s
    /// document as Helix 25.07.1's `goto_*_diag` do (in select mode too:
    /// the selection is replaced). None there: nothing changes, quietly.
    pub(crate) fn goto_diagnostic(&mut self, view: ViewId, which: DiagnosticJump) -> Effects {
        let Some(ns) = self.namespace(LSP_NAMESPACE) else {
            return Effects::default();
        };
        let found = (|| {
            let (_, document) = self.view_document(view)?;
            let text = document.text();
            let cursor =
                super::mode::cursor_grapheme(text, *document.selection(view)?.primary()).ok()?;
            let mut diagnostics = document.markers().iter().filter(|m| m.namespace == ns);
            match which {
                DiagnosticJump::First => diagnostics.next().map(|m| Range::new(m.start, m.end)),
                DiagnosticJump::Last => diagnostics.last().map(|m| Range::new(m.start, m.end)),
                DiagnosticJump::Next => diagnostics
                    .find(|m| m.start > cursor)
                    .map(|m| Range::new(m.start, m.end)),
                DiagnosticJump::Prev => diagnostics
                    .filter(|m| m.start < cursor)
                    .last()
                    .map(|m| Range::new(m.end, m.start)),
            }
        })();
        let Some(range) = found else {
            return Effects::default();
        };
        match self.set_selection(view, Selection::single(range)) {
            Ok(()) => Effects {
                selection: true,
                ..Effects::default()
            },
            Err(e) => self.notify(e),
        }
    }
}

pub(super) const DIAGNOSTIC_COMMANDS: &[(&str, &str, super::builtin::Body)] = &[
    (
        "goto-first-diag",
        "Select the first diagnostic ([ D).",
        |ed, cx| {
            super::builtin::on_view(ed, cx, |ed, v| ed.goto_diagnostic(v, DiagnosticJump::First))
        },
    ),
    (
        "goto-last-diag",
        "Select the last diagnostic (] D).",
        |ed, cx| {
            super::builtin::on_view(ed, cx, |ed, v| ed.goto_diagnostic(v, DiagnosticJump::Last))
        },
    ),
    (
        "goto-next-diag",
        "Select the next diagnostic after the cursor (] d).",
        |ed, cx| {
            super::builtin::on_view(ed, cx, |ed, v| ed.goto_diagnostic(v, DiagnosticJump::Next))
        },
    ),
    (
        "goto-prev-diag",
        "Select the previous diagnostic before the cursor ([ d).",
        |ed, cx| {
            super::builtin::on_view(ed, cx, |ed, v| ed.goto_diagnostic(v, DiagnosticJump::Prev))
        },
    ),
];

/// The offset of LSP position (`line`, `character`) in `document`'s text,
/// with the lone-CR count the document keeps: one line converted unless
/// the text has a lone CR, and no scan for one on the main thread.
fn position_in(document: &Document, line: u32, character: u32, utf16: bool) -> usize {
    crate::lsp::offset_of_position(
        document.text(),
        line,
        character,
        utf16,
        document.lone_crs() > 0,
    )
}
