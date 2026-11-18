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

use super::{DocumentId, Editor, OptionId, OptionValue, Request};
use crate::lsp::{DocLsp, ServerConfig};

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
