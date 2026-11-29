//! Editor data for plugins that needs a worker (Stage 13c D8): the syntax
//! node at an offset, from the syntax worker's tree. Diagnostics are read
//! at once ([`Editor::diagnostics_of`]).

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

    /// Drops `owner`'s node questions (an unload).
    pub(crate) fn remove_node_asks(&mut self, owner: Owner) {
        self.node_asks.retain(|a| a.owner != owner);
    }
}
