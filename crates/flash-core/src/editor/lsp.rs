//! Language servers through the editor (PLAN Stage 10): which server a
//! document is attached to, and the requests that attach, sync and
//! detach it. The transport is `flash-lsp`'s; this is plain data.
//!
//! A document is attached when the `lsp` option is on, it has a path (a
//! server names documents by file URI) and a language, and a server is
//! configured for that language (`[languages.<name>] language-servers`,
//! the first one: one server per language in this stage). Its language
//! is the detected or chosen one whatever its highlighting (`syntax` off
//! and `syntax-max-bytes` do not detach it). A change of language, of
//! path (save-as), of the option, or of the configuration detaches it
//! and attaches it again as it should be.

use super::{DocumentId, Editor, Effects, OptionId, OptionValue, Owner, Request, ViewId};
use crate::Assoc;
use crate::lsp::{Diagnostics, DocLsp, MAX_DIAGNOSTICS, ServerConfig, Severity};
use crate::marker::{MarkerSpec, OnDelete};

/// The namespace of language servers' diagnostic markers (the built-ins'
/// from startup, like `mark`).
pub const LSP_NAMESPACE: &str = "lsp";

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
        let wanted = match (&language, document.path(), self.lsp_enabled(doc)) {
            (Some(language), Some(path), true) => self
                .lsp_servers_for(language)
                .into_iter()
                .next()
                .map(|server| (server, path.to_path_buf())),
            _ => None,
        };
        let current = document
            .lsp_state()
            .map(|l| (l.server.clone(), l.path.clone()));
        let same = match (&wanted, &current) {
            (Some((server, path)), Some((name, at))) => server.name == *name && path == at,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if current.is_some() {
            self.requests.push(Request::LspDetach { doc });
            self.clear_diagnostics(doc);
        }
        let Some(document) = self.documents.get_mut(doc) else {
            return;
        };
        match wanted {
            Some((server, path)) => {
                document.set_lsp(Some(DocLsp::new(server.name.clone(), path.clone())));
                self.requests.push(Request::LspAttach {
                    doc,
                    server: Box::new(server),
                    path,
                    language: language.unwrap_or_default(),
                    text: document.text().clone(),
                    revision: document.revision(),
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
        if lsp.session == Some(session) {
            return Effects::default();
        }
        lsp.session = Some(session);
        self.clear_diagnostics(doc)
    }

    /// Installs a diagnostics batch as markers in the `lsp` namespace,
    /// replacing the document's previous ones, if it is current: the
    /// document is attached, the batch is from its server session, and
    /// for its current revision (owner decision: version-matched only).
    /// Each marker does not grow at its edges and is removed when its text
    /// is deleted; it is drawn in `diagnostic.<severity>`. At most
    /// [`MAX_DIAGNOSTICS`] are kept (the transport caps them too).
    pub fn lsp_diagnostics(&mut self, batch: Diagnostics) -> Effects {
        let Some(document) = self.documents.get(batch.doc) else {
            return Effects::default();
        };
        let current = document
            .lsp_state()
            .is_some_and(|l| l.session == Some(batch.session))
            && document.revision() == batch.revision;
        if !current {
            return Effects::default();
        }
        let len = document.text().byte_len();
        let Some(ns) = self.namespace(LSP_NAMESPACE) else {
            return Effects::default();
        };
        let n = batch.items.len().min(MAX_DIAGNOSTICS);
        let mut specs = Vec::with_capacity(n);
        let mut messages = Vec::with_capacity(n);
        for (i, d) in batch.items.into_iter().take(n).enumerate() {
            let decoration = Some(self.scope(d.severity.scope()));
            let start = d.start.min(len);
            specs.push(MarkerSpec {
                start_gravity: Assoc::After,
                end_gravity: Assoc::Before,
                on_delete: OnDelete::Invalidate,
                data: i as u64,
                decoration,
                ..MarkerSpec::new(start, d.end.clamp(start, len), ns, Owner::BUILTIN)
            });
            messages.push((d.severity, d.message));
        }
        let mut fx = self.clear_diagnostics(batch.doc);
        let Some(document) = self.documents.get_mut(batch.doc) else {
            return fx;
        };
        // All or none: positions off a char boundary (a server's bad
        // range) refuse the batch.
        if document.add_markers(specs).is_ok() {
            if let Some(lsp) = document.lsp_state_mut() {
                lsp.messages = messages;
            }
            fx.markers = true;
        }
        fx
    }

    /// Removes `doc`'s diagnostic markers.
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
        }
        Effects {
            markers: removed > 0,
            ..Effects::default()
        }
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

    /// Makes `doc`'s next sync send its whole text (the frontend could not
    /// queue an incremental one, or its server restarted).
    pub fn lsp_resync(&mut self, doc: DocumentId) {
        if let Some(lsp) = self.documents.get_mut(doc).and_then(|d| d.lsp_state_mut()) {
            lsp.request_full();
        }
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
                    revision: document.revision(),
                });
            }
        }
    }
}
