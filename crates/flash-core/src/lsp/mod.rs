//! Language servers, as the editor sees them (PLAN Stage 10): plain data,
//! no transport.
//!
//! The `flash-lsp` crate runs the servers (processes, framing, JSON-RPC,
//! position encodings). The core decides which server a document is
//! attached to (its language, the `lsp` option, a path to name it by),
//! keeps the changes of each attached document's commits until the
//! frontend takes them ([`crate::Request::LspSync`]), and checks every
//! reply against what is current before using it.
//!
//! # The change log
//!
//! Every commit of an attached document (edits, undo, redo, history
//! jumps) appends a [`Change`]: the new revision, an O(1) snapshot of the
//! text before it, and its change set. The LSP threads turn each into
//! `contentChanges` in descending order of position against `before`,
//! converting positions to the negotiated encoding there, off the main
//! thread. Past [`MAX_PENDING_CHANGES`] the log is dropped and the next
//! sync sends the whole text ([`Sync::Full`]): an update is never skipped.

use std::fmt;

use crate::changeset::ChangeSet;
use crate::document::Revision;
use crate::text::Text;

/// A language server: how to run it, and which files mark a workspace
/// root (searched upwards from a document's file; the outermost match).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub roots: Vec<String>,
}

/// One commit of an attached document.
#[derive(Clone)]
pub struct Change {
    /// The revision the commit made (the LSP document version).
    pub revision: Revision,
    /// The text before it.
    pub before: Text,
    pub changes: ChangeSet,
}

impl fmt::Debug for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Change")
            .field("revision", &self.revision)
            .field("changes", &self.changes)
            .finish_non_exhaustive()
    }
}

/// Changes are equal if they are the same commit (the text before follows
/// from it).
impl PartialEq for Change {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision && self.changes == other.changes
    }
}

impl Eq for Change {}

/// How a document's server is brought up to date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sync {
    /// These commits, in order.
    Incremental(Vec<Change>),
    /// The whole current text (too many changes, or the frontend asked).
    Full,
}

/// Commits kept for one document before the next sync is a full one.
pub const MAX_PENDING_CHANGES: usize = 256;

/// A document's attachment: its server, the path it was attached under,
/// and the commits since the last sync.
#[derive(Debug, Clone)]
pub(crate) struct DocLsp {
    pub(crate) server: String,
    pub(crate) path: std::path::PathBuf,
    pending: Vec<Change>,
    full: bool,
}

impl DocLsp {
    pub(crate) fn new(server: String, path: std::path::PathBuf) -> DocLsp {
        DocLsp {
            server,
            path,
            pending: Vec::new(),
            full: false,
        }
    }

    /// Records one commit (O(1) besides the change set's clone).
    pub(crate) fn record(&mut self, change: Change) {
        if self.full {
            return;
        }
        if self.pending.len() >= MAX_PENDING_CHANGES {
            self.pending = Vec::new();
            self.full = true;
        } else {
            self.pending.push(change);
        }
    }

    /// The next sync sends the whole text.
    pub(crate) fn request_full(&mut self) {
        self.pending = Vec::new();
        self.full = true;
    }

    /// What to send, if anything.
    pub(crate) fn take(&mut self) -> Option<Sync> {
        if std::mem::take(&mut self.full) {
            return Some(Sync::Full);
        }
        if self.pending.is_empty() {
            return None;
        }
        Some(Sync::Incremental(std::mem::take(&mut self.pending)))
    }
}
