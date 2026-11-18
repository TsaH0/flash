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
    /// The server session the document is open on (`None`: not yet).
    pub(crate) session: Option<u64>,
    /// The installed diagnostics' severities and messages, by the index
    /// their markers carry as data.
    pub(crate) messages: Vec<(Severity, String)>,
}

impl DocLsp {
    pub(crate) fn new(server: String, path: std::path::PathBuf) -> DocLsp {
        DocLsp {
            server,
            path,
            pending: Vec::new(),
            full: false,
            session: None,
            messages: Vec::new(),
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

/// How bad a diagnostic is (LSP `DiagnosticSeverity`; absent: error).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    /// The theme scope its marker is drawn in.
    pub fn scope(self) -> &'static str {
        match self {
            Severity::Error => "diagnostic.error",
            Severity::Warning => "diagnostic.warning",
            Severity::Info => "diagnostic.info",
            Severity::Hint => "diagnostic.hint",
        }
    }

    /// Its name on the status line.
    pub fn name(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
            Severity::Hint => "hint",
        }
    }
}

/// One diagnostic, in bytes of the text at its batch's revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub start: usize,
    pub end: usize,
    pub severity: Severity,
    pub message: String,
}

/// Most diagnostics kept from one batch (the rest are dropped, and
/// counted).
pub const MAX_DIAGNOSTICS: usize = 10_000;

/// A server's diagnostics for a document: all of them, replacing the
/// last batch. Only a batch for the document's current revision and
/// server session is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostics {
    pub doc: crate::editor::DocumentId,
    /// The server process the batch came from ([`crate::Editor::lsp_attached`]).
    pub session: u64,
    pub revision: Revision,
    pub items: Vec<Diagnostic>,
    /// Items past [`MAX_DIAGNOSTICS`], dropped.
    pub dropped: usize,
}

/// What a call asks the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallKind {
    Definition,
    Hover,
    Completion,
}

/// A request to a document's server about the byte `offset` of its text
/// at `revision` (the frontend syncs the document first).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// Editor-wide, increasing: replies are matched to it.
    pub id: u64,
    pub doc: crate::editor::DocumentId,
    pub revision: Revision,
    pub offset: usize,
    pub kind: CallKind,
}

/// Where a definition is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: std::path::PathBuf,
    /// The byte offset in a document open on the server, converted against
    /// its text at `revision`; `None` for a file not open (convert `line`
    /// and `character` once it is loaded).
    pub open: Option<(crate::editor::DocumentId, Revision, usize)>,
    pub line: u32,
    pub character: u32,
    /// Whether `character` counts UTF-16 units (else bytes).
    pub utf16: bool,
}

/// A completion item, plain text (no snippets are asked for).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub insert: String,
    /// Bytes of the call's text the insertion replaces (the item's
    /// `textEdit` range), if the server gave one.
    pub replace: Option<(usize, usize)>,
}

/// A call's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyBody {
    Definition(Option<Location>),
    /// Plain text (Markdown shown as written).
    Hover(Option<String>),
    Completion(Vec<CompletionItem>),
    /// The server failed, timed out, restarted, or the call was stale.
    Failed(String),
}

/// The answer to [`Call`] `id`, from server session `session`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub id: u64,
    pub session: u64,
    pub doc: crate::editor::DocumentId,
    pub revision: Revision,
    pub body: ReplyBody,
}
