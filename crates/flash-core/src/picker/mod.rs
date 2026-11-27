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

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::LineCol;
use crate::document::Revision;
use crate::editor::{DocumentId, PromptKind};
use crate::selection::Selection;

/// Rows a result set holds (matches past them are counted, not kept).
pub const PICKER_ROWS: usize = 2000;
/// Items a picker holds; a walk or search that reaches it stops.
pub const PICKER_ITEMS_MAX: usize = 1_000_000;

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
    /// A jumplist entry. `selection` is for display; `marker` identifies the live entry.
    Jump {
        doc: DocumentId,
        selection: Selection,
        marker: crate::marker::MarkerId,
        view: crate::ViewId,
    },
    /// A named command, run as if typed with no count.
    Command(String),
}

/// A picker's items: append-only chunks.
#[derive(Debug, Clone, Default)]
pub struct Items {
    chunks: Vec<Arc<[PickerItem]>>,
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

    /// Item `i`, counted across the chunks. O(chunks).
    pub fn get(&self, mut i: usize) -> Option<&PickerItem> {
        for chunk in &self.chunks {
            if i < chunk.len() {
                return chunk.get(i);
            }
            i -= chunk.len();
        }
        None
    }

    /// Appends `batch` as one chunk, up to [`PICKER_ITEMS_MAX`] in all;
    /// whether all of it fit.
    pub(crate) fn push(&mut self, mut batch: Vec<PickerItem>) -> bool {
        let room = PICKER_ITEMS_MAX - self.len;
        let fit = batch.len() <= room;
        batch.truncate(room);
        if !batch.is_empty() {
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

/// The job running for a picker, as the picker knows it.
#[derive(Debug, Clone)]
struct Running {
    query_generation: u64,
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
            cancel: Arc::clone(&cancel),
        });
        Some(MatchJob {
            picker: self.id,
            query_generation: self.query_generation,
            query: self.query.input().to_owned(),
            items: self.items.chunks().to_vec(),
            limit: PICKER_ROWS,
            cancel,
        })
    }

    /// Takes `done` if it is for the current query and covers at least as
    /// many items as the shown result; whether it changed what is shown.
    pub(crate) fn matched_done(&mut self, done: MatchDone) -> bool {
        if self
            .running
            .as_ref()
            .is_some_and(|r| r.query_generation == done.query_generation)
        {
            self.running = None;
        }
        let current = done.query_generation == self.query_generation;
        let fuller =
            self.shown_generation != Some(done.query_generation) || done.covered >= self.covered;
        if !current || !fuller {
            return false;
        }
        // The current row stays on its item if it is still shown.
        let kept = self.rows.get(self.cursor).map(|r| r.item);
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

    /// Cancels the running match (the picker closed).
    pub(crate) fn stop(&mut self) {
        if let Some(r) = self.running.take() {
            r.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Reopened (`space '`): its last result shows, and a match is owed
    /// in case it was cut short.
    pub(crate) fn reopened(&mut self, id: PickerId) {
        self.id = id;
        self.running = None;
        self.wanted = true;
    }
}
