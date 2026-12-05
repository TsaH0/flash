//! Editor data for plugins that needs a worker (Stage 13c D8): the syntax
//! node at an offset, from the syntax worker's tree, and language-server
//! calls (document symbols, a custom request). Diagnostics are read at
//! once ([`Editor::diagnostics_of`]).
//!
//! A plugin's language-server call is outside the editor's own calls
//! (one at a time, each replacing the last): it neither cancels them nor
//! is cancelled by them, and every outcome is answered, so a task waiting
//! on one always resumes.

use std::sync::Arc;

use super::{DocumentId, Editor, Effects, IoAnswer, Owner, Request, ViewId};
use crate::syntax::{ObjectAnswer, ObjectKind, ObjectQuery, SyntaxDone, SyntaxJob};

/// A plugin's node question in flight: its query's ID and whom to answer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NodeAsk {
    id: u64,
    owner: Owner,
    ticket: u64,
    doc: DocumentId,
}

/// Node questions in flight at once, at most (a newer one past this
/// answers none).
const MAX_NODE_ASKS: usize = 64;

/// A plugin's language-server call in flight.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LspAsk {
    id: u64,
    owner: Owner,
    ticket: u64,
}

/// Plugin language-server calls in flight at once, at most.
const MAX_LSP_ASKS: usize = 32;

impl Editor {
    /// Asks the syntax worker for the named nodes around `offset` in
    /// `view`'s document, for `owner`'s `ticket`: answered with
    /// [`IoAnswer::Node`], `None` if the document has no syntax tree.
    pub fn ask_plugin_syntax_node(
        &mut self,
        owner: Owner,
        ticket: u64,
        view: ViewId,
        offset: usize,
    ) -> Effects {
        let none = |ed: &mut Editor| {
            ed.plugin_io_answer(owner, ticket, IoAnswer::Node(None));
            Effects::default()
        };
        let Some(doc) = self.views.get(view).map(|v| v.doc) else {
            return none(self);
        };
        let Some(document) = self.documents.get(doc) else {
            return none(self);
        };
        let Some(language) = document
            .syntax_state()
            .and_then(|s| self.language_info(s.language))
            .map(|i| i.name.clone())
        else {
            return none(self);
        };
        if offset > document.text().byte_len() || self.node_asks.len() >= MAX_NODE_ASKS {
            return none(self);
        }
        let revision = document.revision();
        let id = self.next_object_request;
        self.next_object_request += 1;
        let job = self.next_syntax_job;
        self.next_syntax_job += 1;
        let Some(document) = self.documents.get_mut(doc) else {
            return none(self);
        };
        let edits = document.take_pending_edits();
        let text = document.text().clone();
        self.node_asks.push(NodeAsk {
            id,
            owner,
            ticket,
            doc,
        });
        self.requests.push(Request::Syntax(SyntaxJob {
            doc,
            job,
            revision,
            language: Arc::from(language.as_str()),
            edits,
            text,
            windows: Vec::new(),
            objects: Some(Box::new(ObjectQuery {
                id,
                object: "",
                kind: ObjectKind::Node,
                ranges: vec![(offset, offset)],
                count: 1,
            })),
        }));
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// `done`'s answer to a plugin's node question, if it is one: answered
    /// (whatever the document's revision now; the nodes are for the text
    /// the plugin asked about).
    pub(crate) fn plugin_node_done(&mut self, done: &SyntaxDone, answer: &ObjectAnswer) -> bool {
        let Some(i) = self.node_asks.iter().position(|a| a.id == answer.id) else {
            return false;
        };
        let ask = self.node_asks.swap_remove(i);
        let nodes = (ask.doc == done.doc && self.syntax_session_has(done))
            .then(|| answer.nodes.clone())
            .filter(|n| !n.is_empty());
        self.plugin_io_answer(ask.owner, ask.ticket, IoAnswer::Node(nodes));
        true
    }

    /// Drops `owner`'s node questions and language-server calls (an
    /// unload).
    pub(crate) fn remove_node_asks(&mut self, owner: Owner) {
        self.node_asks.retain(|a| a.owner != owner);
        self.lsp_asks.retain(|a| a.owner != owner);
    }

    /// Asks `view`'s document's server `kind` (a plugin kind) at `offset`
    /// for `owner`'s `ticket`: answered with [`IoAnswer::Lsp`], an error
    /// at once if the document has no running server.
    pub fn ask_plugin_lsp(
        &mut self,
        owner: Owner,
        ticket: u64,
        view: ViewId,
        offset: usize,
        kind: crate::lsp::CallKind,
    ) -> Effects {
        let fail = |ed: &mut Editor, why: &str| {
            ed.plugin_io_answer(owner, ticket, IoAnswer::Lsp(Err(why.to_owned())));
            Effects::default()
        };
        if !kind.is_plugin() {
            return fail(self, "not a plugin call");
        }
        if self.lsp_asks.len() >= MAX_LSP_ASKS {
            return fail(self, "too many language-server calls in flight");
        }
        let Some(doc) = self.views.get(view).map(|v| v.doc) else {
            return fail(self, "no such view");
        };
        let Some(document) = self.documents.get_mut(doc) else {
            return fail(self, "no such view");
        };
        if offset > document.text().byte_len() {
            return fail(self, "offset past the end");
        }
        let revision = document.revision();
        let text = document.text().clone();
        let lone_crs = document.lone_crs();
        let Some(lsp) = document.lsp_state_mut() else {
            return fail(self, "no language server for this document");
        };
        if lsp.session.is_none() {
            let why = match &lsp.failed {
                Some(why) => format!("{}: not running ({why})", lsp.server),
                None => format!("{}: starting", lsp.server),
            };
            return fail(self, &why);
        }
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
        self.lsp_asks.push(LspAsk { id, owner, ticket });
        self.requests.push(Request::LspCall(crate::lsp::Call {
            id,
            doc,
            revision,
            offset,
            kind,
        }));
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// `reply`, if it answers a plugin's call: answered (`None` if not).
    pub(crate) fn plugin_lsp_reply(
        &mut self,
        reply: crate::lsp::Reply,
    ) -> Option<crate::lsp::Reply> {
        use crate::lsp::ReplyBody;
        let Some(i) = self.lsp_asks.iter().position(|a| a.id == reply.id) else {
            return Some(reply);
        };
        let ask = self.lsp_asks.swap_remove(i);
        let answer = match reply.body {
            ReplyBody::Symbols(symbols) => Ok(PluginLsp::Symbols(symbols)),
            ReplyBody::Json(value) => Ok(PluginLsp::Json(value)),
            ReplyBody::Failed(why) => Err(why),
            ReplyBody::TimedOut => Err("the language server did not answer in time".to_owned()),
            _ => Err("an unexpected answer".to_owned()),
        };
        self.plugin_io_answer(ask.owner, ask.ticket, IoAnswer::Lsp(answer));
        None
    }

    /// The frontend could not send plugin call `id` (the server's queue is
    /// full): it is answered with `why`.
    pub fn plugin_lsp_refused(&mut self, id: u64, why: &str) {
        if let Some(i) = self.lsp_asks.iter().position(|a| a.id == id) {
            let ask = self.lsp_asks.swap_remove(i);
            self.plugin_io_answer(ask.owner, ask.ticket, IoAnswer::Lsp(Err(why.to_owned())));
        }
    }
}

/// What a plugin's language-server call answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginLsp {
    Symbols(Vec<crate::lsp::Symbol>),
    Json(serde_json::Value),
}
