//! The picker (Stage 11c-2, DECISIONS 103): a query line, a ranked list
//! of items and a preview, opened by `space f`, `space b`, `space /` and
//! the rest. This module holds the picker's state and the jobs it hands
//! the frontend; the editor drives it (`editor/picker.rs`).
//!
//! Items live in an append-only list of `Arc` chunks, so a match job is a
//! snapshot that costs one clone per chunk. Ranking runs off the main
//! thread (`flash-pick`, the binary's picker worker); a result is kept
//! only if it is for the current query and covers at least as many items
//! as the one shown. Only a query change cancels a running match: new
//! items wait for it to finish, then are matched with the rest.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::LineCol;
use crate::document::Revision;
use crate::editor::{DocumentId, PromptKind};
use crate::text::Text;

/// Rows a result set holds (matches past them are counted, not kept).
pub const PICKER_ROWS: usize = 2000;
/// Items a picker holds; a walk or search that reaches it stops.
pub const PICKER_ITEMS_MAX: usize = 1_000_000;
/// Items a walk or search hands over at a time (a waiting match or
/// preview runs between two batches).
pub const PICKER_BATCH: usize = 1_024;
/// Untaken items the worker holds; a walk or search waits while it is
/// full.
pub const PICKER_PENDING_ITEMS: usize = 65_536;
/// New items the main loop takes in one frame.
pub const PICKER_TAKE_ITEMS: usize = 8_192;
/// The largest file previewed (Helix's `MAX_FILE_SIZE_FOR_PREVIEW`).
pub const PREVIEW_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// File previews a picker keeps.
pub const PREVIEWS_KEPT: usize = 16;
/// The text bytes a picker's kept previews may hold together (owner
/// review of 12c: sixteen 10 MiB files were 160 MiB per picker, kept
/// while it is closed). The newest is always kept.
pub const PREVIEWS_KEPT_BYTES: usize = 2 * PREVIEW_MAX_BYTES as usize;
/// The narrowest picker box with a preview (Helix's
/// `MIN_AREA_WIDTH_FOR_PREVIEW`).
pub const PREVIEW_MIN_WIDTH: u16 = 72;

/// Where the picker goes. A box ([`PickerFrame::of`]) is in the
/// `width` × `rows` cells above the status line: inset one cell when
/// there is room for the inset, the border and three rows inside (7 × 7),
/// bordered when there is room for the border and one row inside (5 × 3).
/// A minibuffer ([`PickerFrame::minibuffer`]) is the last rows of the
/// screen: the query, then the list, the status line right above them
/// and the preview above that. The renderer draws it and the editor
/// sizes pages and asks for previews from it, so the two agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PickerFrame {
    /// The box, border included (`right` and `bottom` exclusive).
    pub x: u16,
    pub y: u16,
    pub right: u16,
    pub bottom: u16,
    pub bordered: bool,
    /// The minibuffer layout: no border, the preview above.
    pub minibuffer: bool,
    /// Whether the look shows a preview at all.
    pub preview: bool,
}

/// The fewest rows a minibuffer's preview gets (above the status line).
pub const MINIBUFFER_PREVIEW_MIN_ROWS: u16 = 3;
/// The narrowest minibuffer with a preview above it.
pub const MINIBUFFER_PREVIEW_MIN_WIDTH: u16 = 20;

impl PickerFrame {
    pub fn of(width: u16, rows: u16) -> Option<PickerFrame> {
        if width == 0 || rows == 0 {
            return None;
        }
        let inset = u16::from(width >= 7 && rows >= 7);
        let (w, h) = (width - 2 * inset, rows - 2 * inset);
        Some(PickerFrame {
            x: inset,
            y: inset,
            right: inset + w,
            bottom: inset + h,
            bordered: w >= 5 && h >= 3,
            minibuffer: false,
            preview: true,
        })
    }

    /// The minibuffer on a `width` × `height` screen: the query row and
    /// up to `list` rows under it at the bottom, leaving at least two
    /// rows above (a text row and the status line).
    pub fn minibuffer(width: u16, height: u16, list: u16) -> Option<PickerFrame> {
        if width == 0 || height == 0 {
            return None;
        }
        let list = list.min(height.saturating_sub(3));
        Some(PickerFrame {
            x: 0,
            y: height - 1 - list,
            right: width,
            bottom: height,
            bordered: false,
            minibuffer: true,
            preview: true,
        })
    }

    /// The cells inside the border: x, right, top, bottom (exclusive).
    pub fn inner(&self) -> (u16, u16, u16, u16) {
        let b = u16::from(self.bordered);
        (self.x + b, self.right - b, self.y + b, self.bottom - b)
    }

    /// Whether there is room for a preview: beside a box's list, or above
    /// a minibuffer's status line.
    pub fn has_preview_room(&self) -> bool {
        if !self.preview {
            return false;
        }
        if self.minibuffer {
            return self.right - self.x >= MINIBUFFER_PREVIEW_MIN_WIDTH
                && self.y > MINIBUFFER_PREVIEW_MIN_ROWS;
        }
        self.right - self.x >= PREVIEW_MIN_WIDTH
    }

    /// A minibuffer's preview: the rows above its status line (`0..y-1`).
    pub fn preview_rows(&self) -> u16 {
        self.y.saturating_sub(1)
    }

    /// The list's rows: inside the border, less the query line and (in a
    /// bordered box) its rule.
    pub fn list_rows(&self) -> u16 {
        let (_, _, top, bottom) = self.inner();
        bottom.saturating_sub(top + 1 + u16::from(self.bordered))
    }
}

/// A picker, editor-wide and increasing: results name the one they are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PickerId(pub u64);

/// What a picker lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    /// `space f` (from the workspace root) or `space F` (`here`: from
    /// Flash's working directory).
    Files {
        here: bool,
    },
    Buffers,
    Jumps,
    Symbols,
    WorkspaceSymbols,
    Diagnostics,
    WorkspaceDiagnostics,
    GlobalSearch,
    Commands,
    References,
    /// A plugin's list (`ed:pick`, Stage 13c D5); its title is the
    /// editor's [`picker_title`](crate::Editor::picker_title).
    Plugin,
}

impl PickerKind {
    /// The name a frontend shows for the picker (its box's title).
    pub fn title(self) -> &'static str {
        match self {
            PickerKind::Files { here: false } => "Files",
            PickerKind::Files { here: true } => "Files (cwd)",
            PickerKind::Buffers => "Buffers",
            PickerKind::Jumps => "Jumplist",
            PickerKind::Symbols => "Symbols",
            PickerKind::WorkspaceSymbols => "Workspace symbols",
            PickerKind::Diagnostics => "Diagnostics",
            PickerKind::WorkspaceDiagnostics => "Workspace diagnostics",
            PickerKind::GlobalSearch => "Global search",
            PickerKind::Commands => "Commands",
            PickerKind::Plugin => "Pick",
            PickerKind::References => "References",
        }
    }

    /// A picker whose query goes to its source (a language server, the
    /// global search) rather than the matcher: its items are the source's
    /// answer to the query asked, replaced for each new query.
    pub fn is_dynamic(self) -> bool {
        matches!(
            self,
            PickerKind::WorkspaceSymbols | PickerKind::GlobalSearch
        )
    }
}

/// One entry: `label` is matched and shown, `detail` only shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerItem {
    pub label: String,
    pub detail: String,
    pub target: PickTarget,
}

impl AsRef<str> for PickerItem {
    fn as_ref(&self) -> &str {
        &self.label
    }
}

/// What accepting an item opens or runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickTarget {
    /// A file, opened (or shown, if open).
    Path(PathBuf),
    /// A range in a file: in `open`'s document at that revision if it is
    /// open, else at `line_col` once the file is loaded.
    Place {
        path: PathBuf,
        open: Option<(DocumentId, Revision)>,
        range: std::ops::Range<usize>,
        line_col: Option<LineCol>,
    },
    /// An open document.
    Document(DocumentId),
    /// A jumplist entry. Both preview and accept resolve its live marker.
    Jump {
        doc: DocumentId,
        marker: crate::marker::MarkerId,
        view: crate::ViewId,
    },
    /// A named command, run as if typed with no count.
    Command(String),
    /// A language server's place (a symbol's name, a reference): its
    /// range selected, the cursor at its start (Stage 11c-2). The second
    /// is a symbol's whole extent, which the preview highlights.
    Lsp(crate::lsp::Location, Option<Box<crate::lsp::Location>>),
    /// Item `n` of a plugin's list: accepting it answers the plugin.
    Plugin(usize),
}

/// A picker's items: append-only chunks.
#[derive(Debug, Clone, Default)]
pub struct Items {
    chunks: Vec<Arc<[PickerItem]>>,
    starts: Vec<usize>,
    len: usize,
}

impl Items {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The chunks, for a match job (one `Arc` clone each).
    pub fn chunks(&self) -> &[Arc<[PickerItem]>] {
        &self.chunks
    }

    /// Item `i`, counted across the chunks. O(log chunks).
    pub fn get(&self, i: usize) -> Option<&PickerItem> {
        if i >= self.len {
            return None;
        }
        let ci = self.starts.partition_point(|&s| s <= i).checked_sub(1)?;
        self.chunks[ci].get(i - self.starts[ci])
    }

    /// Appends `batch` as one chunk, up to [`PICKER_ITEMS_MAX`] in all;
    /// whether all of it fit.
    pub(crate) fn push(&mut self, mut batch: Vec<PickerItem>) -> bool {
        let room = PICKER_ITEMS_MAX - self.len;
        let fit = batch.len() <= room;
        batch.truncate(room);
        if !batch.is_empty() {
            self.starts.push(self.len);
            self.len += batch.len();
            self.chunks.push(batch.into());
        }
        fit
    }
}

/// A ranking to run: `query` over the `items` snapshot.
#[derive(Debug, Clone)]
pub struct MatchJob {
    pub picker: PickerId,
    pub query_generation: u64,
    /// The item set ranked: it changes when the items are replaced (a
    /// dynamic picker's new answer), not when items are appended.
    pub items_generation: u64,
    pub query: String,
    pub items: Vec<Arc<[PickerItem]>>,
    pub limit: usize,
    /// Set when a newer query makes this job useless.
    pub cancel: Arc<AtomicBool>,
}

/// Jobs are equal if they rank the same query over the same chunks.
impl PartialEq for MatchJob {
    fn eq(&self, other: &Self) -> bool {
        self.picker == other.picker
            && self.query_generation == other.query_generation
            && self.items_generation == other.items_generation
            && self.query == other.query
            && self.limit == other.limit
            && self.items.len() == other.items.len()
            && self
                .items
                .iter()
                .zip(&other.items)
                .all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

impl Eq for MatchJob {}

/// A ranking done: the best rows of the `covered` first items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchDone {
    pub picker: PickerId,
    pub query_generation: u64,
    pub items_generation: u64,
    pub covered: usize,
    pub rows: Vec<PickerRow>,
    pub matched: usize,
}

/// A shown row: an item and its matched bytes' offsets in the label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerRow {
    pub item: u32,
    pub highlights: Vec<u32>,
}

/// A file walk for a files picker: the files under `root` (`here`:
/// Flash's working directory; else the workspace root found from it),
/// handed back in batches through [`crate::Editor::picker_items`] with
/// `source`. Stops when `cancel` is set (the picker closed).
#[derive(Debug, Clone)]
pub struct WalkJob {
    pub picker: PickerId,
    pub source: u64,
    pub root: PathBuf,
    pub here: bool,
    pub cancel: Arc<AtomicBool>,
}

impl PartialEq for WalkJob {
    fn eq(&self, other: &Self) -> bool {
        self.picker == other.picker
            && self.source == other.source
            && self.root == other.root
            && self.here == other.here
            && Arc::ptr_eq(&self.cancel, &other.cancel)
    }
}

impl Eq for WalkJob {}

/// Results a global search lists at most (DECISIONS 103).
pub const PICKER_SEARCH_MAX: usize = 100_000;

/// An open document's text, searched instead of its file (unsaved edits
/// are found), with what a result in it is converted against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenText {
    pub path: PathBuf,
    pub doc: DocumentId,
    pub revision: Revision,
    pub text: Text,
}

/// A global search (`space /`): the lines matching `matcher` in the files
/// under `root` the file walk lists, open documents from memory; handed
/// back in batches through [`crate::Editor::picker_items`] with `source`,
/// at most `limit`. Stops when `cancel` is set (a newer query, the picker
/// closed).
#[derive(Debug, Clone)]
pub struct SearchFilesJob {
    pub picker: PickerId,
    pub source: u64,
    pub matcher: crate::search::Matcher,
    pub root: PathBuf,
    pub open: Vec<OpenText>,
    pub limit: usize,
    pub cancel: Arc<AtomicBool>,
}

impl PartialEq for SearchFilesJob {
    fn eq(&self, other: &Self) -> bool {
        self.picker == other.picker
            && self.source == other.source
            && self.matcher.pattern() == other.matcher.pattern()
            && self.root == other.root
            && self.open == other.open
            && self.limit == other.limit
            && Arc::ptr_eq(&self.cancel, &other.cancel)
    }
}

impl Eq for SearchFilesJob {}

/// A file to read for the preview, answered through
/// [`crate::Editor::picker_preview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewJob {
    pub picker: PickerId,
    pub path: PathBuf,
    /// The language to highlight it in, if any (Stage 13e).
    pub language: Option<Arc<str>>,
    /// A plugin item's own preview to highlight, by item, instead of a
    /// file to read (`path` is then empty).
    pub text: Option<(usize, Text)>,
}

/// The largest preview highlighted (it is parsed whole, on the picker
/// worker, before the next match).
pub const PREVIEW_HIGHLIGHT_MAX_BYTES: usize = 512 * 1024;

/// A preview's highlights, as the worker made them: spans indexing
/// `captures` (mapped to theme scopes by the editor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewSyntax {
    pub language: Arc<str>,
    pub captures: Arc<[String]>,
    pub spans: Vec<crate::syntax::Span>,
}

/// A file's preview (the placeholders are Helix's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    Text(Text),
    /// Over [`PREVIEW_MAX_BYTES`].
    TooLarge,
    /// A NUL in its first KiB, or not UTF-8.
    Binary,
    NotFound,
    Directory,
    /// A FIFO, device or socket: never opened (an open of a FIFO waits
    /// for a writer).
    NotAFile,
}

impl Preview {
    /// What is shown instead of text.
    pub fn placeholder(&self) -> Option<&'static str> {
        match self {
            Preview::Text(_) => None,
            Preview::TooLarge => Some("<File too large to preview>"),
            Preview::Binary => Some("<Binary file>"),
            Preview::NotFound => Some("<File not found>"),
            Preview::Directory => Some("<Directory>"),
            Preview::NotAFile => Some("<Not a regular file>"),
        }
    }
}

/// A preview read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewDone {
    pub picker: PickerId,
    pub path: PathBuf,
    pub preview: Preview,
    /// Its highlights, if its language has them (Stage 13e).
    pub syntax: Option<PreviewSyntax>,
    /// The plugin item whose preview this highlights, if it is one.
    pub item: Option<usize>,
}

/// The job running for a picker, as the picker knows it.
#[derive(Debug, Clone)]
struct Running {
    query_generation: u64,
    items_generation: u64,
    cancel: Arc<AtomicBool>,
}

/// An open (or the last closed) picker.
#[derive(Debug, Clone)]
pub struct Picker {
    id: PickerId,
    kind: PickerKind,
    pub(crate) query: crate::editor::Prompt,
    query_generation: u64,
    items: Items,
    /// The walk or search feeding it (batches from another are dropped).
    source: u64,
    /// The shown result: its rows, its count, the items it covered and
    /// its query generation.
    rows: Vec<PickerRow>,
    matched: usize,
    covered: usize,
    shown_generation: Option<u64>,
    cursor: usize,
    preview: bool,
    running: Option<Running>,
    /// A match is owed (the query or the items changed since the last).
    wanted: bool,
    /// The walk or search stopped at [`PICKER_ITEMS_MAX`].
    cut: bool,
    /// The walk or search feeding it, stopped when it closes, and
    /// whether it is still listing (more items may come).
    feeding: Option<Arc<AtomicBool>>,
    listing: bool,
    /// A dynamic picker's query generation when its current source was
    /// asked, and the one its items answer (`None`: not answered yet).
    asked: u64,
    answered: Option<u64>,
    /// Bumped when the items are replaced: a ranking of the old set is
    /// dropped even if it is for the current query.
    items_generation: u64,
    /// File previews read, with their highlights, newest last, and the
    /// one asked for.
    previews: VecDeque<(PathBuf, Preview, Vec<crate::syntax::SyntaxSpan>)>,
    preview_asked: Option<PathBuf>,
}

impl Picker {
    pub(crate) fn new(id: PickerId, kind: PickerKind, items: Vec<PickerItem>) -> Picker {
        let mut all = Items::default();
        let cut = !all.push(items);
        Picker {
            id,
            kind,
            query: crate::editor::Prompt::new(PromptKind::Picker, "", String::new()),
            query_generation: 0,
            items: all,
            source: 0,
            rows: Vec::new(),
            matched: 0,
            covered: 0,
            shown_generation: None,
            cursor: 0,
            preview: true,
            running: None,
            wanted: true,
            cut,
            feeding: None,
            listing: false,
            asked: 0,
            answered: None,
            items_generation: 0,
            previews: VecDeque::new(),
            preview_asked: None,
        }
    }

    pub fn id(&self) -> PickerId {
        self.id
    }

    pub fn kind(&self) -> PickerKind {
        self.kind
    }

    pub fn query(&self) -> &str {
        self.query.input()
    }

    /// The query's cursor, a byte offset in [`query`](Self::query).
    pub fn query_cursor(&self) -> usize {
        self.query.cursor()
    }

    /// The generation of the walk or search whose batches it takes.
    pub fn source(&self) -> u64 {
        self.source
    }

    pub fn rows(&self) -> &[PickerRow] {
        &self.rows
    }

    /// The current row's index in [`rows`](Self::rows).
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The item shown on row `row`.
    pub fn item(&self, row: usize) -> Option<&PickerItem> {
        self.items.get(self.rows.get(row)?.item as usize)
    }

    /// Items that match the query (shown or not).
    pub fn matched(&self) -> usize {
        self.matched
    }

    /// Items listed so far.
    pub fn total(&self) -> usize {
        self.items.len()
    }

    /// Whether the listing stopped at [`PICKER_ITEMS_MAX`].
    pub fn cut(&self) -> bool {
        self.cut
    }

    pub fn preview_shown(&self) -> bool {
        self.preview
    }

    pub(crate) fn toggle_preview(&mut self) {
        self.preview = !self.preview;
    }

    /// The preview read for `path`, if one is kept.
    pub fn preview_of(&self, path: &Path) -> Option<&Preview> {
        self.previews
            .iter()
            .find(|(p, _, _)| p == path)
            .map(|(_, preview, _)| preview)
    }

    /// The highlights of the preview read for `path` (Stage 13e).
    pub fn preview_spans(&self, path: &Path) -> &[crate::syntax::SyntaxSpan] {
        self.previews
            .iter()
            .find(|(p, _, _)| p == path)
            .map_or(&[], |(_, _, spans)| spans)
    }

    /// The file the current row previews, if it is not open.
    fn preview_path(&self) -> Option<&Path> {
        match &self.item(self.cursor)?.target {
            PickTarget::Path(path)
            | PickTarget::Place {
                path, open: None, ..
            } => Some(path),
            PickTarget::Lsp(l, _) if l.open.is_none() => Some(&l.path),
            _ => None,
        }
    }

    /// The preview to read now (`shown`: the preview has room): the
    /// current row's file, unless it is kept or already asked for.
    pub(crate) fn preview_job(&mut self, shown: bool) -> Option<PreviewJob> {
        if !shown || !self.preview {
            return None;
        }
        let path = self.preview_path()?;
        if self.preview_of(path).is_some() || self.preview_asked.as_deref() == Some(path) {
            return None;
        }
        let path = path.to_owned();
        self.preview_asked = Some(path.clone());
        Some(PreviewJob {
            picker: self.id,
            path,
            language: None,
            text: None,
        })
    }

    /// Keeps a read preview (at most [`PREVIEWS_KEPT`] of them holding at
    /// most [`PREVIEWS_KEPT_BYTES`] of text, the oldest dropped); whether
    /// the current row shows it.
    pub(crate) fn preview_done(
        &mut self,
        done: PreviewDone,
        spans: Vec<crate::syntax::SyntaxSpan>,
    ) -> bool {
        if self.preview_asked.as_ref() == Some(&done.path) {
            self.preview_asked = None;
        }
        self.previews.retain(|(p, _, _)| *p != done.path);
        let bytes = |p: &Preview| match p {
            Preview::Text(text) => text.byte_len(),
            _ => 0,
        };
        let mut total = bytes(&done.preview)
            + self
                .previews
                .iter()
                .map(|(_, p, _)| bytes(p))
                .sum::<usize>();
        while total > PREVIEWS_KEPT_BYTES || self.previews.len() >= PREVIEWS_KEPT {
            let Some((_, old, _)) = self.previews.pop_front() else {
                break;
            };
            total -= bytes(&old);
        }
        let current = self.preview_path() == Some(done.path.as_path());
        self.previews.push_back((done.path, done.preview, spans));
        current
    }

    /// Starts a new walk or search feeding it: batches from older ones
    /// are dropped and the older one is stopped. Its source and stop flag.
    pub(crate) fn feed(&mut self) -> (u64, Arc<AtomicBool>) {
        if let Some(old) = self.feeding.take() {
            old.store(true, Ordering::Relaxed);
        }
        self.source += 1;
        self.listing = true;
        self.asked = self.query_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.feeding = Some(Arc::clone(&cancel));
        (self.source, cancel)
    }

    /// The walk or search `source` listed everything; whether it was the
    /// current one.
    pub(crate) fn listed(&mut self, source: u64) -> bool {
        let current = source == self.source && self.listing;
        self.listing &= !current;
        current
    }

    /// Replaces every item with `items` from `source` (a dynamic
    /// picker's answer for a new query). Whether `source` was current.
    pub(crate) fn replace_items(&mut self, source: u64, items: Vec<PickerItem>) -> bool {
        if source != self.source {
            return false;
        }
        if let Some(r) = self.running.take() {
            r.cancel.store(true, Ordering::Relaxed);
        }
        self.items = Items::default();
        self.cut = !self.items.push(items);
        self.answered = Some(self.asked);
        self.items_generation += 1;
        self.rows.clear();
        self.matched = 0;
        self.covered = 0;
        self.shown_generation = None;
        self.cursor = 0;
        self.wanted = true;
        true
    }

    /// The walk or search `source` stopped at its limit: the count says
    /// `listing stopped`.
    pub(crate) fn mark_cut(&mut self, source: u64) {
        if source == self.source {
            self.cut = true;
        }
    }

    /// Whether a walk or search may still add items.
    pub fn listing(&self) -> bool {
        self.listing
    }

    /// What a frontend shows instead of rows when there are none: while a
    /// walk, search or language server is listing, `Searching…`; once a
    /// match came back empty, `No matches` (`No items` if there was
    /// nothing to match). Nothing while a dynamic picker's query is not
    /// asked yet (or its ask failed), for its empty query, or before the
    /// first match is answered.
    pub fn empty_note(&self) -> Option<&'static str> {
        if !self.rows.is_empty() {
            return None;
        }
        if self.listing {
            return Some("Searching…");
        }
        let unasked = self.rows_stale() || (self.kind.is_dynamic() && self.query().is_empty());
        if unasked || self.shown_generation.is_none() {
            return None;
        }
        Some(if self.items.is_empty() {
            "No items"
        } else {
            "No matches"
        })
    }

    /// Whether the shown rows answer another query: a dynamic picker's
    /// items are its source's answer to the query asked, which may not be
    /// the query now (an answer is due, or the ask failed).
    pub(crate) fn rows_stale(&self) -> bool {
        self.kind.is_dynamic() && self.answered != Some(self.query_generation)
    }

    /// Whether the shown rows are final for the current query: no more
    /// items can come and the shown result covers them all. An accept
    /// waiting for a row gives up only then.
    pub(crate) fn settled(&self) -> bool {
        self.current_shown() && !self.listing && self.covered >= self.items.len()
    }

    pub(crate) fn current_row(&self) -> Option<&PickerItem> {
        self.current_shown()
            .then(|| self.item(self.cursor))
            .flatten()
    }

    /// Whether the shown rows are for the current query.
    pub(crate) fn current_shown(&self) -> bool {
        self.shown_generation == Some(self.query_generation)
    }

    /// The query changed: cancels the running match; one is owed.
    pub(crate) fn query_changed(&mut self) {
        self.query_generation += 1;
        if let Some(r) = self.running.take() {
            r.cancel.store(true, Ordering::Relaxed);
        }
        self.wanted = true;
    }

    /// Appends a batch from `source` (dropped if not current); whether
    /// it was taken.
    pub(crate) fn add_items(&mut self, source: u64, batch: Vec<PickerItem>) -> bool {
        if source != self.source || batch.is_empty() {
            return false;
        }
        self.cut |= !self.items.push(batch);
        self.wanted = true;
        true
    }

    /// The match to run now, if one is owed and none for this query runs
    /// (new items wait for the running one).
    pub(crate) fn job(&mut self) -> Option<MatchJob> {
        if !self.wanted || self.running.is_some() {
            return None;
        }
        self.wanted = false;
        let cancel = Arc::new(AtomicBool::new(false));
        self.running = Some(Running {
            query_generation: self.query_generation,
            items_generation: self.items_generation,
            cancel: Arc::clone(&cancel),
        });
        Some(MatchJob {
            picker: self.id,
            query_generation: self.query_generation,
            items_generation: self.items_generation,
            // A dynamic picker's query goes to its source, not the matcher
            // (Helix's workspace symbols: the name column is not filtered).
            query: if self.kind.is_dynamic() {
                String::new()
            } else {
                self.query.input().to_owned()
            },
            items: self.items.chunks().to_vec(),
            limit: PICKER_ROWS,
            cancel,
        })
    }

    /// Takes `done` if it is for the current query and covers at least as
    /// many items as the shown result; whether it changed what is shown.
    pub(crate) fn matched_done(&mut self, done: MatchDone) -> bool {
        // Only the running job's own result ends it: a ranking of another
        // query or item set leaves it marked, so appended items keep
        // waiting for it.
        if self.running.as_ref().is_some_and(|r| {
            r.query_generation == done.query_generation
                && r.items_generation == done.items_generation
        }) {
            self.running = None;
        }
        let current = done.query_generation == self.query_generation
            && done.items_generation == self.items_generation;
        let fuller =
            self.shown_generation != Some(done.query_generation) || done.covered >= self.covered;
        if !current || !fuller {
            return false;
        }
        // More results for the same query keep the current row on its
        // item; a new query starts at the best row (Helix resets the
        // cursor on every query change).
        let same_query = self.shown_generation == Some(done.query_generation);
        let kept = self
            .rows
            .get(self.cursor)
            .map(|r| r.item)
            .filter(|_| same_query);
        self.rows = done.rows;
        self.matched = done.matched;
        self.covered = done.covered;
        self.shown_generation = Some(done.query_generation);
        self.cursor = kept
            .and_then(|item| self.rows.iter().position(|r| r.item == item))
            .unwrap_or(0);
        if self.covered < self.items.len() {
            self.wanted = true;
        }
        true
    }

    /// Moves the cursor `by` rows, wrapping (Helix's `move_by`).
    pub(crate) fn move_by(&mut self, by: isize) {
        let len = self.rows.len();
        if len == 0 {
            return;
        }
        let len = len as isize;
        self.cursor = (self.cursor as isize + by).rem_euclid(len) as usize;
    }

    /// Moves the cursor `by` rows, stopping at the ends (paging).
    pub(crate) fn page(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(1) as isize;
        self.cursor = (self.cursor as isize + by).clamp(0, last.max(0)) as usize;
    }

    pub(crate) fn first_row(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn last_row(&mut self) {
        self.cursor = self.rows.len().saturating_sub(1);
    }

    /// Cancels the running match and the walk or search feeding it (the
    /// picker closed); a reopened picker keeps the items it had.
    pub(crate) fn stop(&mut self) {
        if let Some(r) = self.running.take() {
            r.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(f) = self.feeding.take() {
            f.store(true, Ordering::Relaxed);
        }
        // A stopped walk or search does not resume: a reopened picker
        // lists what it had.
        self.listing = false;
        self.preview_asked = None;
        // Not kept while closed: a reopened picker reads its files again,
        // so it shows what they hold now (owner review of 12c).
        self.previews.clear();
    }

    /// Reopened (`space '`): its last result shows, and a match is owed
    /// in case it was cut short.
    pub(crate) fn reopened(&mut self, id: PickerId) {
        self.id = id;
        self.running = None;
        self.wanted = true;
    }
}
