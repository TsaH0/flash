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

use crate::changeset::{ChangeSet, Op};
use crate::document::Revision;
use crate::text::Text;

/// A language server: how to run it, and which files mark a workspace
/// root (searched upwards from a document's file; the outermost match).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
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
    /// The lone CRs in `before` ([`Document::lone_crs`] then), so its
    /// positions convert without a scan.
    ///
    /// [`Document::lone_crs`]: crate::document::Document::lone_crs
    pub before_lone_crs: usize,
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
    /// The server's whole configuration when attached: a reload that
    /// changes any of it reattaches (Stage 10b).
    pub(crate) config: ServerConfig,
    pub(crate) path: std::path::PathBuf,
    /// The language ID it was opened with: with the path, the attachment's
    /// identity, so a language change reattaches (the server's process is
    /// keyed by its configuration and root alone; Stage 10b owner review).
    pub(crate) language: String,
    /// This attachment's number (the editor's, never reused): replies and
    /// diagnostics for an earlier attachment of the document are stale
    /// even on the same server session (owner review of 10b).
    pub(crate) attachment: u64,
    pending: Vec<Change>,
    full: bool,
    /// The server session the document is open on (`None`: not yet).
    pub(crate) session: Option<u64>,
    /// Why its server gave up for good, if it did (until a session
    /// attaches it again).
    pub(crate) failed: Option<String>,
    /// The installed diagnostics' severities and messages, by the index
    /// their markers carry as data.
    pub(crate) messages: Vec<(Severity, String)>,
    /// The latest batch that came while a view of the document was in an
    /// insert mode, shown once none is (owner, 2026-11-30).
    pub(crate) held: Option<Diagnostics>,
    /// Completion trigger characters advertised by the server's
    /// `completionProvider.triggerCharacters`.
    pub(crate) trigger_characters: Vec<String>,
    /// Whether the server supports `completionItem/resolve` (for lazy
    /// auto-import `additionalTextEdits` and detail resolution).
    pub(crate) resolve_provider: bool,
    /// Semantic tokens, folding and linked editing (ADR-021).
    pub(crate) features: ServerFeatures,
    /// When semantic tokens and folding ranges are next asked for (after
    /// typing pauses), and the revision they were last asked at.
    pub(crate) refresh_due: Option<crate::document::Timestamp>,
    pub(crate) refreshed: Option<Revision>,
}

impl DocLsp {
    pub(crate) fn new(
        config: ServerConfig,
        path: std::path::PathBuf,
        language: String,
        attachment: u64,
    ) -> DocLsp {
        DocLsp {
            server: config.name.clone(),
            config,
            path,
            language,
            attachment,
            pending: Vec::new(),
            full: false,
            session: None,
            failed: None,
            messages: Vec::new(),
            held: None,
            trigger_characters: Vec::new(),
            resolve_provider: false,
            features: ServerFeatures::default(),
            refresh_due: None,
            refreshed: None,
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
    /// The attachment it is for ([`Request::LspAttach`](crate::Request::LspAttach)'s
    /// `attachment`).
    pub attachment: u64,
    pub revision: Revision,
    pub items: Vec<Diagnostic>,
    /// Items past [`MAX_DIAGNOSTICS`], dropped.
    pub dropped: usize,
}

/// What a call asks the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallKind {
    Definition,
    Hover,
    Completion,
    /// `completionItem/resolve` for lazy auto-import (`additionalTextEdits`)
    /// and detail/documentation resolution.
    CompletionResolve {
        item: Box<serde_json::Value>,
    },
    /// `textDocument/references` at the offset, the declaration included
    /// (Stage 11c-2, as Helix).
    References,
    /// `textDocument/documentSymbol` (the offset is not used).
    DocumentSymbols,
    /// `workspace/symbol` for `query`, asked of the document's server.
    WorkspaceSymbols {
        query: String,
    },
    /// A plugin's `textDocument/documentSymbol` (Stage 13c): answered as
    /// [`DocumentSymbols`](CallKind::DocumentSymbols), but it neither
    /// cancels the editor's own call nor is cancelled by it.
    PluginSymbols,
    /// A plugin's request `method` with `params` (Stage 13c), answered with
    /// the raw result ([`ReplyBody::Json`]). The client adds
    /// `textDocument` to an object `params` without one, and `position`
    /// (the call's offset, in the server's encoding) when `position` is
    /// set. It cancels nothing and is not cancelled.
    PluginRequest {
        method: String,
        params: serde_json::Value,
        position: bool,
    },
    /// `textDocument/semanticTokens/full`, or `full/delta` against the
    /// server's last answer for the document when it offers deltas
    /// (ADR-021; the offset is not used). Answered with the whole
    /// document's tokens ([`ReplyBody::SemanticTokens`]) either way.
    SemanticTokens,
    /// `textDocument/foldingRange` (ADR-021; the offset is not used).
    FoldingRanges,
    /// `textDocument/linkedEditingRange` at the offset (ADR-021).
    LinkedEditing,
}

impl CallKind {
    /// A plugin's call: outside the editor's one-at-a-time calls.
    pub fn is_plugin(&self) -> bool {
        matches!(
            self,
            CallKind::PluginSymbols | CallKind::PluginRequest { .. }
        )
    }

    /// A background `completionItem/resolve` call: replaces only another
    /// resolve call, never clobbering `Completion`, `Hover`, or navigation.
    pub fn is_resolve(&self) -> bool {
        matches!(self, CallKind::CompletionResolve { .. })
    }

    /// A call the editor makes on its own as text changes (ADR-021):
    /// semantic tokens, folding ranges, linked editing ranges. One
    /// replaces only an earlier call of its own kind for its document;
    /// it neither cancels the user's calls nor is cancelled by them.
    pub fn is_background(&self) -> bool {
        matches!(
            self,
            CallKind::SemanticTokens | CallKind::FoldingRanges | CallKind::LinkedEditing
        )
    }
}

/// A server's semantic-token legend (`semanticTokensProvider.legend`):
/// a token's type is an index into `types`, and its modifiers a bit set
/// over `modifiers` (ADR-021).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SemanticLegend {
    pub types: Vec<String>,
    pub modifiers: Vec<String>,
}

/// What a server offers besides completion, as negotiated during
/// `initialize` (ADR-021).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerFeatures {
    /// `semanticTokensProvider` with `full`: its legend.
    pub semantic_tokens: Option<std::sync::Arc<SemanticLegend>>,
    /// `full.delta`: later answers come as edits to the last one.
    pub semantic_delta: bool,
    pub folding_ranges: bool,
    pub linked_editing: bool,
}

impl ServerFeatures {
    /// Whether the server offers any of them.
    pub fn any(&self) -> bool {
        self.semantic_tokens.is_some() || self.folding_ranges || self.linked_editing
    }
}

/// The most semantic tokens kept from one answer (the rest are dropped).
pub const MAX_SEMANTIC_TOKENS: usize = 500_000;

/// One semantic token, in bytes of the text at its reply's revision:
/// `ty` indexes the legend's types, `modifiers` is a bit set over its
/// modifiers. Never empty; tokens come sorted and do not overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemanticToken {
    pub start: usize,
    pub end: usize,
    pub ty: u32,
    pub modifiers: u32,
}

/// A folding range, in bytes of the text at its reply's revision: from
/// the end of its first line's content (or `startCharacter`) to the end
/// of its last line's (or `endCharacter`), so a fold over it hides the
/// lines after the first through the last (ADR-015).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldingRange {
    pub start: usize,
    pub end: usize,
    /// `comment`, `imports`, `region`, or another the server names.
    pub kind: Option<String>,
    /// What to show for it collapsed (`collapsedText`), if the server
    /// gave it.
    pub collapsed_text: Option<String>,
}

/// The most folding ranges kept from one answer.
pub const MAX_FOLDING_RANGES: usize = 20_000;

/// Ranges that change together (`textDocument/linkedEditingRange`), in
/// bytes of the text at the reply's revision, sorted and disjoint; and
/// the pattern their content must keep matching, if the server gave one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkedRanges {
    pub ranges: Vec<(usize, usize)>,
    pub word_pattern: Option<String>,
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

/// Where a definition, reference or symbol is.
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
    /// The range's end, where it is selected (a reference, a symbol's
    /// name; Stage 11c-2): its line and character, and in an open
    /// document its offset, converted as `open`'s. `None`: a cursor.
    pub end: Option<LocationEnd>,
}

/// The end of a [`Location`]'s range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocationEnd {
    pub line: u32,
    pub character: u32,
    pub offset: Option<usize>,
}

/// A document or workspace symbol (Stage 11c-2): its name, its LSP
/// `SymbolKind`, the symbol it is in (a nested symbol's parent, or a
/// flat one's `containerName`), its name's place, and the place of all
/// of it (a function's whole body: what a picker's preview highlights).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: u32,
    pub container: Option<String>,
    pub location: Location,
    /// The whole symbol: a nested `DocumentSymbol`'s `range`, a flat
    /// `SymbolInformation`'s location. `None` if the server gave none.
    pub extent: Option<Location>,
}

/// Helix's word for an LSP `SymbolKind` (`display_symbol_kind`).
pub fn symbol_kind_name(kind: u32) -> &'static str {
    const NAMES: [&str; 26] = [
        "file",
        "module",
        "namespace",
        "package",
        "class",
        "method",
        "property",
        "field",
        "construct",
        "enum",
        "interface",
        "function",
        "variable",
        "constant",
        "string",
        "number",
        "boolean",
        "array",
        "object",
        "key",
        "null",
        "enummem",
        "struct",
        "event",
        "operator",
        "typeparam",
    ];
    kind.checked_sub(1)
        .and_then(|i| NAMES.get(i as usize))
        .copied()
        .unwrap_or("symbol")
}

/// Helix-style display name for an LSP `CompletionItemKind` (1..=25).
pub fn completion_kind_name(kind: u32) -> &'static str {
    const NAMES: [&str; 25] = [
        "text",
        "method",
        "function",
        "constructor",
        "field",
        "variable",
        "class",
        "interface",
        "module",
        "property",
        "unit",
        "value",
        "enum",
        "keyword",
        "snippet",
        "color",
        "file",
        "reference",
        "folder",
        "enum_member",
        "constant",
        "struct",
        "event",
        "operator",
        "type_param",
    ];
    kind.checked_sub(1)
        .and_then(|i| NAMES.get(i as usize))
        .copied()
        .unwrap_or("")
}

/// Theme syntax scope for colorizing an LSP `CompletionItemKind` in the
/// completion popup.
pub fn completion_kind_scope(kind: u32) -> &'static str {
    match kind {
        2 => "syntax.function.method",
        3 => "syntax.function",
        4 => "syntax.constructor",
        5 | 10 => "syntax.variable.other.member",
        6 => "syntax.variable",
        7 | 8 | 13 | 22 | 25 => "syntax.type",
        9 => "syntax.namespace",
        11 | 12 | 20 | 21 => "syntax.constant",
        14 => "syntax.keyword",
        15 => "syntax.special",
        24 => "syntax.operator",
        _ => "ui.popup",
    }
}

/// A completion item, plain text (no snippets are asked for).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    /// What the typed word is matched against (`filterText`, else the
    /// label).
    pub filter: String,
    pub insert: String,
    /// Bytes of the call's text the insertion replaces (the item's
    /// `textEdit` range), if the server gave one.
    pub replace: Option<(usize, usize)>,
    /// Additional edits (e.g. auto-imports), in the same snapshot as `replace`.
    pub additional: Vec<(std::ops::Range<usize>, String)>,
    /// LSP `CompletionItemKind` (1..=25), e.g. 3 = function, 6 = variable.
    pub kind: Option<u32>,
    /// Optional short type signature or auto-import module path (`detail`).
    pub detail: Option<String>,
    /// Optional `labelDetails.detail` (e.g. `(use std::io::Write)` or `(&self)`).
    pub label_detail: Option<String>,
    /// Optional `labelDetails.description` (e.g. crate/module qualifier).
    pub label_description: Option<String>,
    /// Raw LSP `CompletionItem` JSON kept for lazy `completionItem/resolve`
    /// (auto-imports and details) when the server advertises `resolveProvider`.
    /// Shared: a list re-filtered on each key copies only the pointer.
    pub resolve_data: Option<std::sync::Arc<serde_json::Value>>,
    /// Whether this item has already been resolved (or needs no resolution).
    pub resolved: bool,
}

/// A call's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyBody {
    Definition(Option<Location>),
    /// References (Stage 11c-2), in the server's order.
    Locations(Vec<Location>),
    /// Document or workspace symbols, flattened, in the server's order.
    Symbols(Vec<Symbol>),
    /// Plain text (Markdown shown as written).
    Hover(Option<String>),
    /// The items that match the word before the call's offset, in the
    /// order to show them ([`matching`]): the editor uses them as given.
    Completion(Vec<CompletionItem>),
    /// The resolved completion item from `completionItem/resolve` (carrying
    /// lazy `additionalTextEdits` for auto-imports and extra details).
    /// Boxed: an item is large, and every reply would carry its size.
    ResolvedCompletion(Box<CompletionItem>),
    /// A plugin request's result as the server gave it (Stage 13c).
    Json(serde_json::Value),
    /// The whole document's semantic tokens (ADR-021), decoded with the
    /// server's legend, which comes along.
    SemanticTokens {
        legend: std::sync::Arc<SemanticLegend>,
        tokens: Vec<SemanticToken>,
    },
    /// The document's folding ranges (ADR-021), in the server's order.
    FoldingRanges(Vec<FoldingRange>),
    /// The ranges linked with the call's offset (ADR-021); none if the
    /// server found none.
    LinkedEditing(LinkedRanges),
    /// The server failed or restarted, or the call was stale or could
    /// not be sent.
    Failed(String),
    /// No answer in time (the request was cancelled on the server).
    TimedOut,
}

/// What became of a reply ([`crate::Editor::lsp_reply_outcome`]), for
/// measuring the servers apart from what the editor shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyOutcome {
    /// Current, with something to show or a cursor moved.
    Used,
    /// Current, but nothing in it (no definition, hover, or completions).
    Empty,
    /// Not the outstanding call, another session, older text, or the
    /// cursor or focus moved: dropped.
    Stale,
    /// The server answered with an error, or the call failed.
    Failed,
    TimedOut,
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

/// Whether `text` has a lone CR: a `\r` not followed by `\n`. The
/// protocol ends a line there and Flash's line model does not (DECISIONS
/// 003), so LSP positions in such a text need [`lsp_line_start`]. O(n).
pub fn has_lone_cr(text: &Text) -> bool {
    lone_crs(text, 0..text.byte_len()) > 0
}

/// The lone CRs ([`has_lone_cr`]) at byte offsets in `range` of `text`
/// (clamped to it); the byte after the range decides the last one.
/// O(range length), searching each chunk for CRs.
pub fn lone_crs(text: &Text, range: std::ops::Range<usize>) -> usize {
    let len = text.byte_len();
    let (start, end) = (range.start.min(len), range.end.min(len));
    if start >= end {
        return 0;
    }
    let mut count = 0;
    // A CR ended the previous chunk: the next byte decides it.
    let mut pending = false;
    let mut pos = start;
    for chunk in text.byte_chunks(start..(end + 1).min(len)) {
        if pending && !chunk.is_empty() {
            count += usize::from(chunk[0] != b'\n');
            pending = false;
        }
        // Only CRs at offsets before `end` count.
        let counted = &chunk[..chunk.len().min(end.saturating_sub(pos))];
        let mut i = 0;
        while let Some(j) = counted[i..].iter().position(|&b| b == b'\r') {
            let at = i + j;
            match chunk.get(at + 1) {
                Some(&next) => count += usize::from(next != b'\n'),
                None => pending = true,
            }
            i = at + 1;
        }
        pos += chunk.len();
    }
    // A CR at the text's end has nothing after it.
    count + usize::from(pending)
}

/// The lone CRs in `after`, the text `changes` makes of `before`, given
/// `count`, the number in `before`. Whether a CR is lone depends on it
/// and the next byte, so only CRs at deleted bytes or the byte before an
/// edit can change: those are recounted in `before`, and the inserted
/// bytes and the byte before them in `after` (windows of touching edits
/// are joined, so none is counted twice). O(edits + edited bytes): how a
/// document keeps its count exact on every commit, for LSP positions.
pub fn lone_crs_after(before: &Text, changes: &ChangeSet, after: &Text, count: usize) -> usize {
    let (mut removed, mut added) = (0, 0);
    // Where each text's windows so far end, and the positions reached.
    let (mut before_end, mut after_end) = (0, 0);
    let (mut old, mut new) = (0, 0);
    for op in changes.ops() {
        match op {
            Op::Retain(n) => {
                old += n;
                new += n;
            }
            Op::Delete(n) => {
                let start = old.saturating_sub(1).max(before_end);
                before_end = before_end.max(old + n);
                removed += lone_crs(before, start..before_end);
                // The byte before the cut now has another after it.
                let start = new.saturating_sub(1).max(after_end);
                after_end = after_end.max(new);
                added += lone_crs(after, start..after_end);
                old += n;
            }
            Op::Insert(s) => {
                let start = old.saturating_sub(1).max(before_end);
                before_end = before_end.max(old);
                removed += lone_crs(before, start..before_end);
                let start = new.saturating_sub(1).max(after_end);
                after_end = after_end.max(new + s.len());
                added += lone_crs(after, start..after_end);
                new += s.len();
            }
        }
    }
    debug_assert!(removed <= count, "{removed} lone CRs removed of {count}");
    count.saturating_sub(removed) + added
}

/// The protocol's line (`\n`, `\r\n` and a lone `\r` end one) holding
/// byte `offset` of `text`, and that line's start. An offset between a CR
/// and its LF is on the CR's line. O(offset): for texts with a lone CR.
pub fn lsp_line_start(text: &Text, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.byte_len());
    let (mut line, mut start) = (0, 0);
    let mut after_cr = false;
    for (at, &b) in text.byte_chunks(0..offset).flatten().enumerate() {
        if after_cr && b != b'\n' {
            line += 1;
            start = at;
        }
        after_cr = b == b'\r';
        if b == b'\n' {
            line += 1;
            start = at + 1;
        }
    }
    let lf_next = text
        .byte_chunks(offset..(offset + 1).min(text.byte_len()))
        .flatten()
        .next()
        == Some(&b'\n');
    if after_cr && !lf_next {
        line += 1;
        start = offset;
    }
    (line, start)
}

/// The start of the protocol's line `line` of `text`, or `None` past the
/// last. O(that start).
fn lsp_line_offset(text: &Text, line: usize) -> Option<usize> {
    if line == 0 {
        return Some(0);
    }
    let mut seen = 0;
    let mut after_cr = false;
    for (at, &b) in text.byte_chunks(0..text.byte_len()).flatten().enumerate() {
        if after_cr && b != b'\n' {
            seen += 1;
            if seen == line {
                return Some(at);
            }
        }
        after_cr = b == b'\r';
        if b == b'\n' {
            seen += 1;
            if seen == line {
                return Some(at + 1);
            }
        }
    }
    (after_cr && seen + 1 == line).then_some(text.byte_len())
}

/// The byte offset of LSP position (`line`, `character`) in `text`:
/// `character` counts UTF-16 units if `utf16`, else bytes. A line past the
/// last is the end of the text; a character past the line's content is
/// its end (before its terminator); one inside a char rounds down to the
/// char's start. `lone_cr`: the text may have a lone CR, which ends a line
/// for the protocol ([`has_lone_cr`]); then the lines are counted from the
/// start, else only the one line is converted.
pub fn offset_of_position(
    text: &Text,
    line: u32,
    character: u32,
    utf16: bool,
    lone_cr: bool,
) -> usize {
    if lone_cr {
        let Some(start) = lsp_line_offset(text, line as usize) else {
            return text.byte_len();
        };
        let mut units = 0usize;
        let mut offset = start;
        let Ok(rest) = text.slice(start..text.byte_len()) else {
            return start;
        };
        for chunk in rest.chunks() {
            for c in chunk.chars() {
                let width = if utf16 { c.len_utf16() } else { c.len_utf8() };
                if c == '\n' || c == '\r' || units + width > character as usize {
                    return offset;
                }
                units += width;
                offset += c.len_utf8();
            }
        }
        return offset;
    }
    let line = line as usize;
    if line >= text.line_count() {
        return text.byte_len();
    }
    let Ok(range) = text.line_range(line) else {
        return text.byte_len();
    };
    if !utf16 {
        // UTF-8 columns already count bytes. Only an offset inside a
        // multibyte character needs to move (at most three bytes).
        let mut offset = range.start + (character as usize).min(range.len());
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        return offset;
    }
    let Ok(content) = text.slice(range.clone()) else {
        return range.start;
    };
    let mut units = 0usize;
    let mut offset = range.start;
    for chunk in content.chunks() {
        for c in chunk.chars() {
            let width = c.len_utf16();
            if units + width > character as usize {
                return offset;
            }
            units += width;
            offset += c.len_utf8();
        }
    }
    offset
}

/// What the popup shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupContent {
    /// Hover text, shown as written (Markdown is not rendered).
    Hover(String),
    /// Completion items (currently visible filtered slice, full server
    /// list for instant client-side filtering while typing, original word
    /// start offset, and the selected index).
    Completion {
        items: Vec<CompletionItem>,
        all_items: Vec<CompletionItem>,
        word_start: usize,
        origin_revision: Revision,
        origin_at: usize,
        selected: usize,
    },
}

/// The popup (one at a time): its content, and what it was shown for. It
/// is shown only while its view has focus, the document is at the same
/// revision, and the primary cursor is where it was
/// ([`crate::Editor::popup`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Popup {
    pub(crate) view: crate::editor::ViewId,
    pub(crate) doc: crate::editor::DocumentId,
    pub(crate) revision: Revision,
    /// The primary cursor's offset it was asked at (the anchor).
    pub(crate) at: usize,
    /// The view's mode when it was asked: shown only in that mode
    /// (review of `8fb3eda`: a completion list in normal mode took `ret`).
    pub(crate) mode: crate::editor::ModeId,
    pub(crate) content: PopupContent,
}

impl Popup {
    pub fn view(&self) -> crate::editor::ViewId {
        self.view
    }

    /// The byte offset it belongs to (the cursor's when it was asked).
    pub fn anchor(&self) -> usize {
        self.at
    }

    pub fn content(&self) -> &PopupContent {
        &self.content
    }

    /// The lines it shows: hover text by line, or each item's label.
    pub fn lines(&self) -> Vec<&str> {
        match &self.content {
            PopupContent::Hover(text) => text.lines().collect(),
            PopupContent::Completion { items, .. } => {
                items.iter().map(|i| i.label.as_str()).collect()
            }
        }
    }

    /// The selected line, for a completion list.
    pub fn selected(&self) -> Option<usize> {
        match &self.content {
            PopupContent::Completion { selected, .. } => Some(*selected),
            PopupContent::Hover(_) => None,
        }
    }

    /// The completion items and selected index, if this is a completion popup.
    pub fn completion_items(&self) -> Option<(&[CompletionItem], usize)> {
        match &self.content {
            PopupContent::Completion {
                items, selected, ..
            } => Some((items.as_slice(), *selected)),
            PopupContent::Hover(_) => None,
        }
    }
}

/// The items whose filter text matches `word` (the word before the
/// cursor; empty keeps all): those starting with it, then those starting
/// with it in any case, then those holding its letters in order (any
/// case); each group in the server's order. O(items · filter length).
pub fn matching(items: Vec<CompletionItem>, word: &str) -> Vec<CompletionItem> {
    if word.is_empty() {
        return items;
    }
    let lower = word.to_lowercase();
    let mut ranked: Vec<(u8, CompletionItem)> = items
        .into_iter()
        .filter_map(|i| Some((match_rank(&i.filter, word, &lower)?, i)))
        .collect();
    // Stable: the server's order within a group.
    ranked.sort_by_key(|(r, _)| *r);
    ranked.into_iter().map(|(_, i)| i).collect()
}

/// [`matching`] over borrowed items: only the matches are cloned (a
/// completion list re-filtered on each key keeps the server's full list).
pub fn matching_cloned(items: &[CompletionItem], word: &str) -> Vec<CompletionItem> {
    if word.is_empty() {
        return items.to_vec();
    }
    let lower = word.to_lowercase();
    let mut ranked: Vec<(u8, &CompletionItem)> = items
        .iter()
        .filter_map(|i| Some((match_rank(&i.filter, word, &lower)?, i)))
        .collect();
    ranked.sort_by_key(|(r, _)| *r);
    ranked.into_iter().map(|(_, i)| i.clone()).collect()
}

/// [`matching`]'s group for filter text `filter` against `word` (`lower`:
/// it lowercased): 0 starts with it, 1 in any case, 2 holds its letters
/// in order; `None` does not match. An empty word matches all as 0.
pub fn match_rank(filter: &str, word: &str, lower: &str) -> Option<u8> {
    if filter.starts_with(word) {
        return Some(0);
    }
    // Zero-allocation ASCII fast path (covers virtually all code identifiers).
    if filter.is_ascii() && lower.is_ascii() {
        let fb = filter.as_bytes();
        let lb = lower.as_bytes();
        if fb.len() < lb.len() {
            return None;
        }
        if fb[..lb.len()]
            .iter()
            .zip(lb.iter())
            .all(|(&a, &b)| a.to_ascii_lowercase() == b)
        {
            return Some(1);
        }
        let mut idx = 0;
        for &target in lb {
            let mut found = false;
            while idx < fb.len() {
                let c = fb[idx].to_ascii_lowercase();
                idx += 1;
                if c == target {
                    found = true;
                    break;
                }
            }
            if !found {
                return None;
            }
        }
        return Some(2);
    }
    let f = filter.to_lowercase();
    if f.starts_with(lower) {
        return Some(1);
    }
    let mut letters = f.chars();
    lower.chars().all(|c| letters.any(|l| l == c)).then_some(2)
}

/// The start of the word (letters, digits, `_`) that ends at `at`.
pub fn word_start(text: &Text, at: usize) -> usize {
    // Scan borrowed chunks backwards: a short identifier at the end of
    // a huge line should not require copying the line prefix.
    let mut pos = at;
    while pos > 0 {
        let Some((chunk, base)) = text.chunk_containing(pos - 1) else {
            return at;
        };
        let Some(before) = chunk.get(..pos - base) else {
            return at; // Not a UTF-8 boundary.
        };
        for (i, c) in before.char_indices().rev() {
            if !(c.is_alphanumeric() || c == '_') {
                return base + i + c.len_utf8();
            }
        }
        pos = base;
    }
    0
}

#[cfg(test)]
mod tests;
