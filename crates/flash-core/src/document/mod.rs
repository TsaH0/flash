//! Documents: text plus the revision state that tracks its changes.
//!
//! A [`Document`] owns its text, its revision counter, the bounded
//! [`RevisionLog`], and the selection of every view showing it.
//! [`Document::commit`] is the only way the text changes (PLAN 2.6, Stage
//! 4): it validates the transaction and every view's new selection first,
//! and only then applies the text, bumps the revision, and logs the change
//! set. Invariant: every view's selection is valid for the text
//! (DECISIONS 014).
//!
//! Every effective commit is also recorded in the document's branching
//! [`History`]. [`Document::undo`], [`Document::redo`], and
//! [`Document::goto`] commit the stored change sets through the same path,
//! so they bump the revision, enter the log, and map other views like any
//! edit (PLAN Stage 5).

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use slotmap::SecondaryMap;
use smallvec::SmallVec;

use crate::changeset::{Assoc, ChangeSet, ChangeSetBuilder, ChangeSetError, Op};
use crate::display::DisplayLayers;
use crate::editor::ViewId;
use crate::file::{DiskState, Loaded};
use crate::lsp::{Change, DocLsp};
use crate::marker::{Marker, MarkerError, MarkerId, MarkerSpec, Markers};
use crate::selection::Selection;
use crate::syntax::{DocSyntax, Edits, LanguageId, SyntaxSpan};
use crate::text::Text;
use crate::transaction::{Transaction, TransactionError};

mod history;
mod revision;

pub(crate) use history::ReplayId;
pub use history::{History, Node, NodeId, Record, Timestamp, UndoGroupId};
use history::{Path as HistoryPath, Plan, edit_bytes};
pub use revision::{Anchor, AnchorRange, MapError, NonOverlapError, Revision, RevisionLog};

#[cfg(test)]
mod history_proptests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod proptests;
#[cfg(test)]
mod tests;

/// The line terminator a document uses for new lines. Detected at open;
/// the text itself is never normalised (DECISIONS 003).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

/// Counts `"\n"` and `"\r\n"` terminators, and lone CRs (a `"\r"` not
/// before `"\n"`, which end a line for LSP), over text fed in pieces (a
/// terminator split across two pieces counts once, as `"\r\n"`): the one
/// rule for the dominant line ending and a document's lone-CR count, used
/// by [`Document::new`] and by loading a file.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct EndingCount {
    lf: usize,
    crlf: usize,
    /// Lone CRs before the last byte fed (a CR there is decided next).
    lone_cr: usize,
    /// The last byte fed so far (0 before any).
    last: u8,
}

impl EndingCount {
    /// Counts the terminators in `piece`, the next part of the text.
    pub(crate) fn add(&mut self, piece: &str) {
        let bytes = piece.as_bytes();
        for (i, _) in piece.match_indices('\n') {
            let before = if i == 0 { self.last } else { bytes[i - 1] };
            if before == b'\r' {
                self.crlf += 1;
            } else {
                self.lf += 1;
            }
        }
        // Each CR followed by something other than an LF, the one ending
        // the last piece included; one ending this piece waits.
        if self.last == b'\r' && bytes.first().is_some_and(|&b| b != b'\n') {
            self.lone_cr += 1;
        }
        for (i, _) in piece.match_indices('\r') {
            if bytes.get(i + 1).is_some_and(|&b| b != b'\n') {
                self.lone_cr += 1;
            }
        }
        if let Some(&b) = bytes.last() {
            self.last = b;
        }
    }

    /// The lone CRs in everything fed (a CR at the end has nothing after).
    pub(crate) fn lone_crs(&self) -> usize {
        self.lone_cr + usize::from(self.last == b'\r')
    }

    /// Every CR fed: each ends a CRLF or is lone.
    pub(crate) fn crs(&self) -> usize {
        self.crlf + self.lone_crs()
    }

    /// `Crlf` if there were more `"\r\n"` than lone `"\n"`, else `Lf`.
    pub(crate) fn dominant(&self) -> LineEnding {
        if self.crlf > self.lf {
            LineEnding::Crlf
        } else {
            LineEnding::Lf
        }
    }
}

impl LineEnding {
    /// The dominant terminator of `text`: `Crlf` if it has more `"\r\n"`
    /// than lone `"\n"`, otherwise `Lf` (also for text with no newline).
    /// One pass over the chunks; O(n).
    pub fn detect(text: &Text) -> LineEnding {
        let mut count = EndingCount::default();
        for chunk in text.chunks() {
            count.add(chunk);
        }
        count.dominant()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::Crlf => "\r\n",
        }
    }
}

/// One open text, its revision state, and the selections of its views.
#[derive(Debug, Clone)]
pub struct Document {
    text: Text,
    /// The lone CRs in `text` (a `"\r"` not before `"\n"`: a line end for
    /// LSP, not for Flash). Counted at load, kept exact by every change
    /// from its edited bytes ([`crate::lsp::lone_crs_after`]), and handed
    /// with the text to the language-server thread, so positions in it
    /// are converted without scanning for one.
    lone_crs: usize,
    /// Every CR in `text`, so a change to a text without one (most) that
    /// inserts none skips the lone-CR windows: no rope reads per commit.
    crs: usize,
    revision: Revision,
    log: RevisionLog,
    path: Option<PathBuf>,
    line_ending: LineEnding,
    selections: SecondaryMap<ViewId, Selection>,
    /// Per view: how many times the view's own actions changed its
    /// selection ([`Document::selection_version`]).
    selection_versions: SecondaryMap<ViewId, u64>,
    history: History,
    /// The file as last loaded or saved; `None` if not on disk yet.
    disk: Option<DiskState>,
    /// Whether the file had a UTF-8 BOM (written back on save).
    bom: bool,
    /// The history node whose text is on disk (or was opened).
    saved: NodeId,
    /// The history node each save in progress is writing, one entry per
    /// save (two saves may be in flight at once; Stage 10b #6).
    saving: Vec<NodeId>,
    /// Ranges that follow the text's edits (Stage 8).
    markers: Markers,
    /// Inlays, folds and blocks (ADR-015); they follow the edits too.
    display: DisplayLayers,
    /// Semantic highlights from its server and plugins (ADR-021).
    semantic: crate::semantic::SemanticLayers,
    /// Where its text can fold, by source (ADR-021).
    fold_ranges: crate::semantic::FoldRanges,
    /// The document's language (detected or chosen), whether or not it
    /// is highlighted (Stage 9; LSP keys on it too).
    language: Option<LanguageId>,
    /// The highlighting session (edits for the parser, cached spans), if
    /// the document is highlighted.
    syntax: Option<DocSyntax>,
    /// The language server attachment and its change log (Stage 10).
    lsp: Option<DocLsp>,
    /// Refuses every edit and history move (the compilation output).
    read_only: bool,
    /// A name to show instead of a path (`*compilation*`).
    name: Option<String>,
}

/// What a commit does to history.
enum Step {
    /// Record the commit (an ordinary edit).
    Record(Record),
    /// Move the head along a path (undo, redo, jump); record nothing.
    /// `steps`: for a jump of more than one step, each step's change set,
    /// which markers are mapped through in order (a composition can merge
    /// separate edits and map positions differently: changeset docs).
    Move {
        path: HistoryPath,
        steps: Vec<ChangeSet>,
    },
}

impl Document {
    /// A document at revision 0 with no views; detects the line ending.
    /// Not on disk (no [`DiskState`]) and unmodified.
    pub fn new(text: Text, path: Option<PathBuf>) -> Document {
        let mut count = EndingCount::default();
        for chunk in text.chunks() {
            count.add(chunk);
        }
        Document::build(
            text,
            path,
            count.dominant(),
            (count.lone_crs(), count.crs()),
        )
    }

    /// [`Document::new`] with a known line ending (no detection pass; the
    /// lone CRs are still counted, O(n)).
    pub fn with_line_ending(
        text: Text,
        path: Option<PathBuf>,
        line_ending: LineEnding,
    ) -> Document {
        let mut count = EndingCount::default();
        for chunk in text.chunks() {
            count.add(chunk);
        }
        Document::build(text, path, line_ending, (count.lone_crs(), count.crs()))
    }

    fn build(
        text: Text,
        path: Option<PathBuf>,
        line_ending: LineEnding,
        (lone_crs, crs): (usize, usize),
    ) -> Document {
        Document {
            lone_crs,
            crs,
            line_ending,
            history: History::new(text.byte_len()),
            text,
            revision: Revision::ZERO,
            log: RevisionLog::new(),
            path,
            selections: SecondaryMap::new(),
            selection_versions: SecondaryMap::new(),
            disk: None,
            bom: false,
            saved: NodeId::ROOT,
            saving: Vec::new(),
            markers: Markers::default(),
            display: DisplayLayers::default(),
            semantic: crate::semantic::SemanticLayers::default(),
            fold_ranges: crate::semantic::FoldRanges::default(),
            language: None,
            syntax: None,
            lsp: None,
            read_only: false,
            name: None,
        }
    }

    /// A document for a file loaded from `path`, unmodified.
    pub fn from_loaded(loaded: Loaded, path: PathBuf) -> Document {
        let counts = (loaded.lone_crs, loaded.crs);
        let mut doc = Document::build(loaded.text, Some(path), loaded.line_ending, counts);
        doc.disk = Some(loaded.disk);
        doc.bom = loaded.bom;
        doc
    }

    /// Replaces the (empty) revision log, e.g. to change its bounds.
    pub fn with_log(mut self, log: RevisionLog) -> Document {
        self.log = log;
        self
    }

    pub fn text(&self) -> &Text {
        &self.text
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// The lone CRs in the text (a `"\r"` not before `"\n"`), exact.
    pub fn lone_crs(&self) -> usize {
        self.lone_crs
    }

    pub fn log(&self) -> &RevisionLog {
        &self.log
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Makes a relative path absolute against `base` (`.` parts dropped):
    /// the same file, named so it stays that file when the working
    /// directory changes (`:cd`).
    pub fn anchor_path(&mut self, base: &Path) {
        if let Some(p) = self.path.as_mut().filter(|p| p.is_relative()) {
            *p = base.join(&*p).components().collect();
        }
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    /// Whether commits, undo, redo and goto are refused.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub(crate) fn set_read_only(&mut self, on: bool) {
        self.read_only = on;
    }

    /// The name shown instead of a path, if any.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub(crate) fn set_name(&mut self, name: Option<String>) {
        self.name = name;
    }

    /// The undo tree.
    pub fn history(&self) -> &History {
        &self.history
    }

    /// The file as last loaded or saved, for the save-time conflict check;
    /// `None` if the document has never been on disk.
    pub fn disk(&self) -> Option<&DiskState> {
        self.disk.as_ref()
    }

    /// Whether the file had a UTF-8 BOM.
    pub fn bom(&self) -> bool {
        self.bom
    }

    /// Takes the file's BOM and line ending as they are on disk now (a
    /// reload: the next save writes what the file has, not what it had).
    pub(crate) fn set_file_format(&mut self, bom: bool, line_ending: LineEnding) {
        self.bom = bom;
        self.line_ending = line_ending;
    }

    /// Whether the text differs from the saved (or opened) state: the
    /// history head and the saved node, each walked up past nodes whose
    /// change is the identity (a typing group that cancelled out: `x`, then
    /// Backspace), do not end at the same node. That covers one being an
    /// ancestor of the other (Stage 10b) and siblings that both cancelled
    /// out (owner review). Undoing back to the saved state makes the
    /// document unmodified again. O(identity nodes above the two), usually
    /// none.
    pub fn is_modified(&self) -> bool {
        let (head, saved) = (self.history.head(), self.saved);
        head != saved && self.past_identities(head) != self.past_identities(saved)
    }

    /// The first node at or above `node` whose change is not the identity
    /// (or the root): the same text as `node`.
    fn past_identities(&self, mut node: NodeId) -> NodeId {
        while let Some(n) = self.history.node(node) {
            match n.parent() {
                Some(parent) if n.forward().is_identity() => node = parent,
                _ => break,
            }
        }
        node
    }

    /// The history node the most recently started save still in progress
    /// is writing, if any.
    pub fn saving(&self) -> Option<NodeId> {
        self.saving.last().copied()
    }

    /// Whether a save in progress is writing exactly the current text: if
    /// it succeeds, the document will be unmodified.
    pub fn is_being_saved(&self) -> bool {
        self.saving.contains(&self.history.head())
    }

    /// A save of `node`'s text started.
    pub(crate) fn save_started(&mut self, node: NodeId) {
        self.saving.push(node);
    }

    /// A save of `node`'s text finished (however it ended). A node with no
    /// save in progress (a save done synchronously) changes nothing.
    pub(crate) fn save_finished(&mut self, node: NodeId) {
        if let Some(i) = self.saving.iter().position(|&n| n == node) {
            self.saving.remove(i);
        }
    }

    /// Records a successful save of the current text to `path`. Ends the
    /// open undo group, so a later edit makes the document modified
    /// instead of merging into the saved node.
    pub fn mark_saved(&mut self, path: PathBuf, disk: DiskState) {
        let head = self.history.head();
        self.mark_saved_node(path, disk, head);
    }

    /// Records a successful save of history node `node`'s text to `path`:
    /// a save that ran while the user kept editing wrote the text of the
    /// node current when it started, not the head's. Ends the open undo
    /// group if `node` is the head. A node that does not exist is ignored
    /// (the document stays modified).
    pub fn mark_saved_node(&mut self, path: PathBuf, disk: DiskState, node: NodeId) {
        if self.history.node(node).is_none() {
            return;
        }
        if node == self.history.head() {
            self.history.close_group();
        }
        self.saved = node;
        self.path = Some(path);
        self.disk = Some(disk);
    }

    /// Sets the longest pause between typing commits of one undo step.
    pub fn set_group_pause(&mut self, pause: Duration) {
        self.history.set_group_pause(pause);
    }

    /// Sets the most bytes one undo group may insert and delete (0: every
    /// commit is its own undo step).
    pub fn set_group_max_bytes(&mut self, max: usize) {
        self.history.set_group_max_bytes(max);
    }

    /// Ends the open undo group: the next commit starts a new undo step.
    /// A replay's merge is not a group and stays (Stage 11b-1 T6).
    pub fn checkpoint(&mut self) {
        self.history.close_group();
    }

    /// Until [`end_replay`](Self::end_replay), every commit to this
    /// document, from any view, merges into one history node. The first
    /// commit's view becomes the node's snapshot pane, and the node's
    /// `before` is that view's selection before the commit. A history move
    /// (undo, redo, goto) closes the node; the next commit opens another.
    pub(crate) fn begin_replay(&mut self, replay: ReplayId) {
        self.history.begin_replay(replay);
    }

    /// Closes the merge. The node's `after` becomes the snapshot pane's
    /// current selection. If that pane is gone, it is its selection after
    /// its last commit in the replay, mapped through each later commit
    /// that merged into the node.
    pub(crate) fn end_replay(&mut self, replay: ReplayId) {
        let after = self
            .history
            .replay_snapshot(replay)
            .and_then(|v| self.selections.get(v))
            .cloned();
        self.history.end_replay(replay, after);
    }

    /// The selection of `view`, or `None` if `view` does not show this
    /// document.
    pub fn selection(&self, view: ViewId) -> Option<&Selection> {
        self.selections.get(view)
    }

    /// A number that changes whenever `view`'s own actions change its
    /// selection: [`set_selection`](Self::set_selection) with a different
    /// selection, or a commit on behalf of `view` that changes the text or
    /// its selection (edits, undo, redo). Mapping through another view's
    /// edit does not change it. A late result (a background search) uses
    /// it to tell whether the user moved the selection since it started.
    pub fn selection_version(&self, view: ViewId) -> Option<u64> {
        self.selection_versions.get(view).copied()
    }

    fn bump_selection_version(&mut self, view: ViewId) {
        if let Some(v) = self.selection_versions.get_mut(view) {
            *v = v.wrapping_add(1);
        }
    }

    /// The document's language (detected or chosen), highlighted or not.
    pub fn language(&self) -> Option<LanguageId> {
        self.language
    }

    /// Whether the document is highlighted (parsed): it has a language,
    /// the `syntax` option is on, and it is within `syntax-max-bytes`.
    pub fn is_highlighted(&self) -> bool {
        self.syntax.is_some()
    }

    /// Sets the language. A change ends the highlighting session (the
    /// editor starts a new one if the document is to be highlighted).
    pub(crate) fn set_language(&mut self, language: Option<LanguageId>) {
        if self.language != language {
            self.language = language;
            self.syntax = None;
        }
    }

    /// Starts a highlighting session (accepting results of jobs from
    /// `first_job` on) if `on` and there is a language and none is
    /// running; ends it if not `on`. Whether it changed.
    pub(crate) fn set_highlighted(&mut self, on: bool, first_job: u64) -> bool {
        match (on, self.language, self.syntax.is_some()) {
            (true, Some(language), false) => {
                self.syntax = Some(DocSyntax::new(language, first_job));
                true
            }
            (false, _, true) => {
                self.syntax = None;
                true
            }
            _ => false,
        }
    }

    /// The edits since the last parse job, for a job at the current
    /// revision ([`Edits::Reset`] without a language or a tree).
    pub(crate) fn take_pending_edits(&mut self) -> Edits {
        let revision = self.revision;
        self.syntax
            .as_mut()
            .map_or(Edits::Reset, |s| s.take(revision))
    }

    /// The cached highlights overlapping `range`, sorted and disjoint
    /// (empty without a language or a result yet). O(log spans).
    pub fn syntax_spans(&self, range: std::ops::Range<usize>) -> &[SyntaxSpan] {
        self.syntax
            .as_ref()
            .map_or(&[], |s| s.cache.spans_in(range))
    }

    /// The name of the server the document is attached to, if any.
    pub fn lsp_server(&self) -> Option<&str> {
        self.lsp.as_ref().map(|l| l.server.as_str())
    }

    /// The number of the document's language-server attachment, if it
    /// has one ([`Diagnostics::attachment`](crate::lsp::Diagnostics)).
    pub fn lsp_attachment(&self) -> Option<u64> {
        self.lsp.as_ref().map(|l| l.attachment)
    }

    pub(crate) fn lsp_state(&self) -> Option<&DocLsp> {
        self.lsp.as_ref()
    }

    pub(crate) fn lsp_state_mut(&mut self) -> Option<&mut DocLsp> {
        self.lsp.as_mut()
    }

    pub(crate) fn set_lsp(&mut self, lsp: Option<DocLsp>) {
        self.lsp = lsp;
    }

    pub(crate) fn syntax_state(&self) -> Option<&DocSyntax> {
        self.syntax.as_ref()
    }

    pub(crate) fn syntax_state_mut(&mut self) -> Option<&mut DocSyntax> {
        self.syntax.as_mut()
    }

    /// The document's markers.
    pub fn markers(&self) -> &Markers {
        &self.markers
    }

    /// Adds a marker if its range is valid for the text (see
    /// [`crate::marker`]). It follows every commit from now on.
    pub fn add_marker(&mut self, spec: MarkerSpec) -> Result<MarkerId, MarkerError> {
        self.markers.add(&self.text, spec)
    }

    /// Adds many markers: all, or none if any range is invalid.
    pub fn add_markers(
        &mut self,
        specs: impl IntoIterator<Item = MarkerSpec>,
    ) -> Result<Vec<MarkerId>, MarkerError> {
        self.markers.add_all(&self.text, specs)
    }

    /// Sets marker `id`'s decoration (Stage 13c); whether it is here.
    pub fn set_marker_decor(&mut self, id: MarkerId, decor: crate::marker::Decor) -> bool {
        self.markers.set_decor(id, decor)
    }

    /// Removes a marker; whether it was there.
    pub fn remove_marker(&mut self, id: MarkerId) -> bool {
        self.markers.remove(id)
    }

    /// Removes every marker `remove` says to; how many.
    pub fn remove_markers_where(&mut self, remove: impl FnMut(&Marker) -> bool) -> usize {
        self.markers.remove_where(remove)
    }

    /// The document's inlays, folds and blocks (ADR-015).
    pub fn display(&self) -> &DisplayLayers {
        &self.display
    }

    /// Its semantic highlights (ADR-021).
    pub fn semantic(&self) -> &crate::semantic::SemanticLayers {
        &self.semantic
    }

    /// The semantic highlights drawn that overlap `range`, in order.
    pub fn semantic_spans(
        &self,
        range: std::ops::Range<usize>,
    ) -> Vec<crate::semantic::SemanticSpan> {
        self.semantic.spans_in(range)
    }

    /// The semantic highlights to change, with the text's length they
    /// must fit.
    pub(crate) fn semantic_mut(&mut self) -> (&mut crate::semantic::SemanticLayers, usize) {
        (&mut self.semantic, self.text.byte_len())
    }

    /// Where its text can fold, by source (ADR-021).
    pub fn fold_ranges(&self) -> &crate::semantic::FoldRanges {
        &self.fold_ranges
    }

    pub(crate) fn fold_ranges_mut(&mut self) -> (&mut crate::semantic::FoldRanges, usize) {
        (&mut self.fold_ranges, self.text.byte_len())
    }

    /// The display layers to change, with the text they must be valid
    /// for.
    pub fn display_mut(&mut self) -> (&mut DisplayLayers, &Text) {
        (&mut self.display, &self.text)
    }

    /// The views showing this document.
    pub fn views(&self) -> impl Iterator<Item = ViewId> + '_ {
        self.selections.keys()
    }

    /// Replaces the selection of `view` if it is valid for the text. A
    /// selection change ends the open undo group.
    pub fn set_selection(&mut self, view: ViewId, selection: Selection) -> Result<(), CommitError> {
        let slot = self
            .selections
            .get_mut(view)
            .ok_or(CommitError::NoSuchView(view))?;
        selection
            .validate(&self.text)
            .map_err(TransactionError::from)?;
        let changed = *slot != selection;
        *slot = selection;
        if changed {
            self.bump_selection_version(view);
        }
        self.history.close_group();
        Ok(())
    }

    /// Commits `txn` on behalf of `view` as its own undo step, at the
    /// latest time history has seen. See [`commit_with`](Self::commit_with).
    pub fn commit(&mut self, view: ViewId, txn: Transaction) -> Result<Revision, CommitError> {
        let time = self.history.latest_time();
        self.commit_with(view, txn, Record::step(time))
    }

    /// Commits `txn` on behalf of `view`: the only way the text changes.
    ///
    /// Validates the change set and `view`'s new selection (the
    /// transaction's, or the current one mapped), maps every other view's
    /// selection, and prepares the history change, before changing
    /// anything. Then applies the text, stores the selections, and, unless
    /// the change set is the identity, increments the revision, moves the
    /// change set into the log, and records it in history as `record` says
    /// (a new node, or merged into the open group). Returns the document's
    /// revision afterwards. On error nothing changes.
    ///
    /// An identity change set leaves other views' selections (and their goal
    /// columns) untouched and records nothing; it ends the open undo group
    /// unless `record.group` is set. O(ops · log n + Σ k over views), plus
    /// the group's ops when merging.
    pub fn commit_with(
        &mut self,
        view: ViewId,
        txn: Transaction,
        record: Record,
    ) -> Result<Revision, CommitError> {
        self.commit_step(view, txn, Step::Record(record))
    }

    /// Undoes the head node on behalf of `view`: commits its inverse, with
    /// `view` getting the selection stored before the node; other views are
    /// mapped through the inverse. Returns the revision afterwards, or
    /// `None` at the root (nothing changes). A one-step [`goto`](Self::goto).
    pub fn undo(&mut self, view: ViewId) -> Result<Option<Revision>, CommitError> {
        self.check_writable(view)?;
        match self.history.head_node().parent() {
            Some(parent) => self.goto(view, parent),
            None => Ok(None),
        }
    }

    /// Redoes the head's last child (the branch last created or visited) on
    /// behalf of `view`, which gets the selection stored after it. `None`
    /// if the head has no children. A one-step [`goto`](Self::goto).
    pub fn redo(&mut self, view: ViewId) -> Result<Option<Revision>, CommitError> {
        self.check_writable(view)?;
        match self.history.head_node().last_child() {
            Some(child) => self.goto(view, child),
            None => Ok(None),
        }
    }

    /// Moves to node `target` on behalf of `view`: the inverses up to the
    /// common ancestor and the forwards down to `target`, composed into one
    /// change set and committed once (one revision; atomic). `view` gets
    /// the selection undo or redo of the last step would give it. `None` if
    /// `target` is the head. The steps are composed by reference; they are
    /// copied only when markers must be mapped through each in turn.
    pub fn goto(&mut self, view: ViewId, target: NodeId) -> Result<Option<Revision>, CommitError> {
        self.check_writable(view)?;
        if self.history.node(target).is_none() {
            return Err(CommitError::NoSuchNode(target));
        }
        if target == self.history.head() {
            return Ok(None);
        }
        let path = self.history.path_to(target);
        let nodes = self.history.node_store();
        let mut steps = path
            .up
            .iter()
            .map(|u| nodes[u.index()].inverse())
            .chain(path.down.iter().map(|d| nodes[d.index()].forward()));
        // `target` is not the head, so the path has a step and an end.
        let (Some(first), Some(selection)) = (
            steps.next(),
            path.down
                .last()
                .map(|d| nodes[d.index()].after())
                .or_else(|| path.up.last().map(|u| nodes[u.index()].before())),
        ) else {
            return Ok(None);
        };
        let several = path.up.len() + path.down.len() > 1;
        // Markers and other views' selections follow each step in turn
        // (owner audit: selections through the composed steps landed
        // elsewhere than markers did).
        let keep = several && (!self.markers.is_empty() || self.selections.len() > 1);
        let mut kept: Vec<ChangeSet> = Vec::new();
        if keep {
            kept.push(first.clone());
        }
        let mut changes = first.clone();
        for c in steps {
            changes = changes.compose(c).map_err(unreachable_algebra)?;
            if keep {
                kept.push(c.clone());
            }
        }
        let txn = Transaction::new(changes, Some(selection.clone()));
        self.commit_step(view, txn, Step::Move { path, steps: kept })
            .map(Some)
    }

    /// The commit machinery shared by edits and history moves.
    fn commit_step(
        &mut self,
        view: ViewId,
        txn: Transaction,
        mut step: Step,
    ) -> Result<Revision, CommitError> {
        if self.read_only {
            return Err(CommitError::ReadOnly);
        }
        let marker_steps = match &mut step {
            Step::Move { steps, .. } => std::mem::take(steps),
            Step::Record(_) => Vec::new(),
        };
        let current = self
            .selections
            .get(view)
            .ok_or(CommitError::NoSuchView(view))?;
        let origin = txn.prepare(&self.text, current)?;
        let changes = txn.into_changes();
        if self.markers.blocks(&changes) {
            return Err(CommitError::ReadOnlyRange);
        }
        let identity = changes.is_identity();
        let own_change = !identity || origin != *current;
        let mut mapped: SmallVec<[(ViewId, Selection); 4]> = SmallVec::new();
        if !identity {
            for (id, selection) in &self.selections {
                if id == view {
                    continue;
                }
                // A jump: through each step, as the markers below.
                let stepped = if marker_steps.is_empty() {
                    selection.map(&changes)
                } else {
                    marker_steps
                        .iter()
                        .try_fold(selection.clone(), |s, step| s.map(step))
                };
                match stepped {
                    Ok(s) => mapped.push((id, s)),
                    Err(e) => {
                        // Selections are valid for the text and the change
                        // set fits it, so mapping cannot fail.
                        debug_assert!(false, "valid selection failed to map: {e}");
                        return Err(TransactionError::from(e).into());
                    }
                }
            }
        }
        let plan = match step {
            Step::Move { path, .. } => Plan::Move(path),
            Step::Record(record) if identity => Plan::Nothing {
                keep_open: record.group,
            },
            Step::Record(record) => self.plan_record(view, current, &origin, &changes, record)?,
        };
        // The text before, for the parser's edit points (O(1) snapshot).
        let before = self.text.clone();
        // Validated by `prepare` above: once per commit, not three times.
        if let Err(e) = changes.apply_validated(&mut self.text) {
            debug_assert!(false, "change set failed after validation: {e}");
            return Err(TransactionError::from(e).into());
        }
        let before_lone_crs = self.lone_crs;
        self.count_crs(&before, &changes);
        self.selections[view] = origin;
        if own_change {
            self.bump_selection_version(view);
        }
        for (id, selection) in mapped {
            self.selections[id] = selection;
        }
        if !identity {
            // Markers were valid for the text before; the change set is
            // too, so mapping cannot fail (O(markers · log groups)). A
            // jump maps them through each step, in order.
            if marker_steps.is_empty() {
                self.markers.map(&changes);
                self.display.map(&changes);
                self.semantic.map(&changes);
                self.fold_ranges.map(&changes);
            } else {
                for step in &marker_steps {
                    self.markers.map(step);
                    self.display.map(step);
                    self.semantic.map(step);
                    self.fold_ranges.map(step);
                }
            }
            self.display.settle(&self.text);
            if let Some(syntax) = &mut self.syntax {
                syntax.record(&before, &changes, &self.text);
            }
            self.revision = self.revision.next();
            if let Some(lsp) = &mut self.lsp {
                lsp.record(Change {
                    revision: self.revision,
                    before: before.clone(),
                    before_lone_crs,
                    changes: changes.clone(),
                });
            }
            self.log.push(self.revision, changes, before);
        }
        self.history.apply(plan);
        Ok(self.revision)
    }

    /// The history change for recording `changes` (valid for the current
    /// text, not the identity) from `view`, whose selection goes from
    /// `before` to `after`. Pure: computes the inverse against the text
    /// before it changes, and the compositions for a merge.
    fn plan_record(
        &self,
        view: ViewId,
        before: &Selection,
        after: &Selection,
        changes: &ChangeSet,
        record: Record,
    ) -> Result<Plan, CommitError> {
        // Validated by `Transaction::prepare` in `commit_step`.
        let inverse = changes
            .invert_validated(&self.text)
            .map_err(unreachable_algebra)?;
        let time = self.history.clamp(record.time);
        let bytes = edit_bytes(changes);
        if self.history.merges(view, record, bytes) {
            let head = self.history.head_node();
            let forward = head
                .forward()
                .compose(changes)
                .map_err(unreachable_algebra)?;
            let inverse = inverse
                .compose(head.inverse())
                .map_err(unreachable_algebra)?;
            // A replay's node keeps its snapshot pane's selection: another
            // pane's commit maps it, as a live pane's would be, so it stays
            // valid if that pane has closed (DECISIONS 078).
            let after = match self.history.open_replay_snapshot() {
                Some(snapshot) if snapshot != view => {
                    head.after().map(changes).map_err(TransactionError::from)?
                }
                _ => after.clone(),
            };
            Ok(Plan::Merge {
                forward,
                inverse,
                after,
                time,
                bytes,
            })
        } else {
            Ok(Plan::Push {
                forward: changes.clone(),
                inverse,
                before: before.clone(),
                after: after.clone(),
                time,
                view,
                group: record.group,
                bytes,
            })
        }
    }

    fn check_writable(&self, view: ViewId) -> Result<(), CommitError> {
        if self.read_only {
            return Err(CommitError::ReadOnly);
        }
        self.check_view(view)
    }

    fn check_view(&self, view: ViewId) -> Result<(), CommitError> {
        if self.selections.contains_key(view) {
            Ok(())
        } else {
            Err(CommitError::NoSuchView(view))
        }
    }

    /// The text at revision `from`: the current text, or the log's
    /// snapshot. `None` if `from` is evicted or in the future.
    pub(crate) fn text_at(&self, from: Revision) -> Option<&Text> {
        if from == self.revision {
            Some(&self.text)
        } else {
            self.log.text_at(from, self.revision)
        }
    }

    /// `selection`, valid for the text at revision `from`, mapped to the
    /// current text the way a commit maps other views' selections
    /// ([`Selection::map`] through each logged change set). `None` if
    /// `from` is evicted or in the future, or the selection does not fit
    /// the text at `from` (checked against that text: an offset inside a
    /// character deleted since would otherwise map to a valid one).
    pub fn map_selection_from(&self, from: Revision, selection: &Selection) -> Option<Selection> {
        selection.validate(self.text_at(from)?).ok()?;
        let mut mapped = selection.clone();
        for changes in self.log.after(from, self.revision).ok()? {
            mapped = mapped.map(changes).ok()?;
        }
        mapped.validate(&self.text).ok()?;
        Some(mapped)
    }

    /// Maps `positions` (sorted, offsets in the text at revision `from`) to
    /// the current text through the revision log
    /// ([`RevisionLog::map_from`]). Every input must be a valid offset in
    /// the text at `from`, and every result one in the current text:
    /// [`MapError::Text`] otherwise. On error `positions` is unchanged.
    pub fn map_from(
        &self,
        from: Revision,
        positions: &mut [usize],
        assoc: Assoc,
    ) -> Result<(), MapError> {
        // An evicted or future `from` is reported by the log's map below.
        if let Some(text) = self.text_at(from) {
            for &p in positions.iter() {
                text.check_offset(p).map_err(MapError::Text)?;
            }
        }
        let mut scratch: SmallVec<[usize; 8]> = SmallVec::from_slice(positions);
        self.log
            .map_from(from, self.revision, &mut scratch, assoc)?;
        for &p in &scratch {
            self.text.check_offset(p).map_err(MapError::Text)?;
        }
        positions.copy_from_slice(&scratch);
        Ok(())
    }

    /// The length of the text at revision `from`, while the log holds it
    /// (or `from` is the current revision).
    pub fn text_len_at(&self, from: Revision) -> Option<usize> {
        self.text_at(from).map(Text::byte_len)
    }

    /// Where `anchor` is in the current text ([`map_from`](Self::map_from)
    /// of its offset, with its gravity). ADR-016.
    pub fn resolve_anchor(&self, anchor: Anchor) -> Result<usize, MapError> {
        let mut at = [anchor.offset];
        self.map_from(anchor.revision, &mut at, anchor.assoc)?;
        Ok(at[0])
    }

    /// Where `range` is in the current text: text inserted at either edge
    /// stays outside it; deleted over whole, it is empty.
    pub fn resolve_range(&self, range: AnchorRange) -> Result<(usize, usize), MapError> {
        let (mut start, mut end) = ([range.start], [range.end]);
        self.map_from(range.revision, &mut start, Assoc::After)?;
        self.map_from(range.revision, &mut end, Assoc::Before)?;
        Ok((start[0], end[0].max(start[0])))
    }

    /// `changes`, built against the text at revision `from`, moved to the
    /// current text if no change since touched any of its edits
    /// ([`RevisionLog::map_non_overlapping`]): each edit keeps its text and
    /// shifts with what was inserted or deleted before it. ADR-016.
    pub fn map_changes_from(
        &self,
        from: Revision,
        changes: &ChangeSet,
    ) -> Result<ChangeSet, NonOverlapError> {
        if from == self.revision {
            return Ok(changes.clone());
        }
        let old = self
            .text_at(from)
            .ok_or(NonOverlapError::Map(MapError::Evicted {
                from,
                oldest: self.log.oldest(self.revision),
            }))?;
        let invalid = |e| NonOverlapError::Map(MapError::ChangeSet(e));
        changes.validate(old).map_err(invalid)?;
        let edits = edits_of(changes);
        let spans: Vec<(usize, usize)> = edits.iter().map(|e| (e.0, e.1)).collect();
        let mapped = self.log.map_non_overlapping(from, self.revision, &spans)?;
        ChangeSet::from_edits(
            self.text.byte_len(),
            mapped
                .iter()
                .zip(&edits)
                .map(|(&(a, b), e)| (a..b, e.2.as_str())),
        )
        .map_err(invalid)
    }

    /// Whether committing `txn` for `view` would succeed, without changing
    /// anything: the checks [`commit`](Self::commit) makes before it
    /// changes the text.
    pub fn check_commit(&self, view: ViewId, txn: &Transaction) -> Result<(), CommitError> {
        self.check_writable(view)?;
        let current = &self.selections[view];
        txn.prepare(&self.text, current)?;
        if self.markers.blocks(txn.changes()) {
            return Err(CommitError::ReadOnlyRange);
        }
        Ok(())
    }

    /// Puts the history's head in `batch` if a commit since the history
    /// had `len` nodes recorded it.
    pub(crate) fn tag_batch(&mut self, len: usize, batch: UndoGroupId) -> bool {
        self.history.tag_new_head(len, batch)
    }

    /// Appends `piece` at the end without a view and without history; maps
    /// the markers; advances the revision. Every view's selection stays
    /// where it was, a cursor at the very end included: an output pane
    /// does not follow its output (Stage 11c-1, Emacs's default). An empty
    /// `piece` changes nothing.
    ///
    /// Only for a read-only document, whose history then starts over at
    /// the new text (as [`reset_untracked`](Self::reset_untracked)'s does):
    /// an older node's inverse no longer fits it (owner audit: an undo
    /// failed with a length mismatch). A writable document's history and
    /// saved state would be wrong either way, so it refuses: a debug
    /// assertion, nothing done in release.
    pub(crate) fn append_untracked(&mut self, piece: &str) -> Revision {
        if !self.read_only {
            debug_assert!(false, "an untracked append to a writable document");
            return self.revision;
        }
        if piece.is_empty() {
            return self.revision;
        }
        let len = self.text.byte_len();
        let mut b = ChangeSetBuilder::new(len);
        b.retain(len).insert(piece);
        let revision =
            self.apply_untracked(b.finish().expect("a change set that fits the text"), false);
        self.history = History::new(self.text.byte_len());
        self.saved = NodeId::ROOT;
        self.saving.clear();
        revision
    }

    /// Replaces the whole text with `text`; history reset to one root node.
    pub(crate) fn reset_untracked(&mut self, text: &str) -> Revision {
        let len = self.text.byte_len();
        let changes = ChangeSet::from_edits(len, [(0..len, text)])
            .expect("a replacement of the whole text fits");
        let revision = self.apply_untracked(changes, true);
        self.history = History::new(self.text.byte_len());
        self.saved = NodeId::ROOT;
        self.saving.clear();
        revision
    }

    /// Applies `changes` (valid for the text) outside history: markers,
    /// syntax and the log follow it, as in a commit, and with
    /// `map_selections` the selections. Without it the change must only
    /// insert at the end, so every selection still fits the text.
    fn apply_untracked(&mut self, changes: ChangeSet, map_selections: bool) -> Revision {
        if changes.is_identity() {
            return self.revision;
        }
        let before = self.text.clone();
        let mut mapped: SmallVec<[(ViewId, Selection); 4]> = SmallVec::new();
        if map_selections {
            for (id, selection) in &self.selections {
                match selection.map(&changes) {
                    Ok(s) => mapped.push((id, s)),
                    Err(e) => {
                        debug_assert!(false, "valid selection failed to map: {e}");
                        mapped.push((id, Selection::point(0)));
                    }
                }
            }
        }
        if let Err(e) = changes.apply_validated(&mut self.text) {
            debug_assert!(false, "change set failed after validation: {e}");
            return self.revision;
        }
        let before_lone_crs = self.lone_crs;
        self.count_crs(&before, &changes);
        for (id, selection) in mapped {
            self.selections[id] = selection;
        }
        self.markers.map(&changes);
        self.display.map(&changes);
        self.semantic.map(&changes);
        self.fold_ranges.map(&changes);
        self.display.settle(&self.text);
        if let Some(syntax) = &mut self.syntax {
            syntax.record(&before, &changes, &self.text);
        }
        self.revision = self.revision.next();
        if let Some(lsp) = &mut self.lsp {
            lsp.record(Change {
                revision: self.revision,
                before: before.clone(),
                before_lone_crs,
                changes: changes.clone(),
            });
        }
        self.log.push(self.revision, changes, before);
        self.revision
    }

    /// Updates the CR and lone-CR counts for `changes`, just applied to
    /// `before`. O(ops + inserted bytes) while the text has no CR (no rope
    /// reads); else also the deleted bytes and the lone-CR windows.
    fn count_crs(&mut self, before: &Text, changes: &ChangeSet) {
        let mut crs = self.crs;
        let mut old = 0;
        for op in changes.ops() {
            match op {
                Op::Retain(n) => old += n,
                Op::Insert(s) => crs += s.bytes().filter(|&b| b == b'\r').count(),
                Op::Delete(n) => {
                    // Only a text with a CR can lose one.
                    if self.crs > 0 {
                        let cut = before.byte_chunks(old..old + n).flatten();
                        crs -= cut.filter(|&&b| b == b'\r').count();
                    }
                    old += n;
                }
            }
        }
        self.lone_crs = if crs == 0 {
            0
        } else {
            crate::lsp::lone_crs_after(before, changes, &self.text, self.lone_crs)
        };
        self.crs = crs;
    }

    /// Starts tracking a selection for `view`, at offset 0.
    pub(crate) fn add_view(&mut self, view: ViewId) {
        self.selections.insert(view, Selection::point(0));
        self.selection_versions.insert(view, 0);
    }

    /// Stops tracking `view`; `false` if it was not tracked. Ends the open
    /// undo group if it was `view`'s.
    pub(crate) fn remove_view(&mut self, view: ViewId) -> bool {
        if self.history.open_group() == Some(view) {
            self.history.close_group();
        }
        self.selection_versions.remove(view);
        self.selections.remove(view).is_some()
    }
}

/// Converts an error that the history's construction rules out: inverting
/// a validated change set, or composing change sets whose lengths chain.
fn unreachable_algebra(e: ChangeSetError) -> CommitError {
    debug_assert!(false, "history algebra failed: {e}");
    CommitError::Transaction(TransactionError::ChangeSet(e))
}

/// Error returned by [`Document::commit`] and [`Document::set_selection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommitError {
    /// The view does not show this document.
    NoSuchView(ViewId),
    /// No history node has this ID.
    NoSuchNode(NodeId),
    /// The transaction or selection does not fit the text.
    Transaction(TransactionError),
    /// The document is read-only.
    ReadOnly,
    /// The change touches a read-only range (a marker's; Stage 13c).
    ReadOnlyRange,
}

impl From<TransactionError> for CommitError {
    fn from(e: TransactionError) -> Self {
        CommitError::Transaction(e)
    }
}

impl fmt::Display for CommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchView(v) => write!(f, "view {v:?} does not show this document"),
            Self::NoSuchNode(n) => write!(f, "no history node {}", n.index()),
            Self::Transaction(e) => e.fmt(f),
            Self::ReadOnly => f.write_str("document is read-only"),
            Self::ReadOnlyRange => f.write_str("that text is read-only"),
        }
    }
}

impl std::error::Error for CommitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transaction(e) => Some(e),
            Self::NoSuchView(_) | Self::NoSuchNode(_) | Self::ReadOnly | Self::ReadOnlyRange => {
                None
            }
        }
    }
}

/// The edits of `changes`: `(start, end, text)` in the text before it,
/// sorted, a deletion and an insertion at one place joined.
pub(crate) fn edits_of(changes: &ChangeSet) -> Vec<(usize, usize, compact_str::CompactString)> {
    let mut out: Vec<(usize, usize, compact_str::CompactString)> = Vec::new();
    let (mut pos, mut open) = (0, false);
    for op in changes.ops() {
        match op {
            Op::Retain(n) => {
                pos += n;
                open = false;
            }
            Op::Delete(n) => {
                match out.last_mut().filter(|_| open) {
                    Some(e) => e.1 += n,
                    None => out.push((pos, pos + n, Default::default())),
                }
                pos += n;
                open = true;
            }
            Op::Insert(t) => {
                match out.last_mut().filter(|_| open) {
                    Some(e) => e.2.push_str(t),
                    None => out.push((pos, pos, t.clone())),
                }
                open = true;
            }
        }
    }
    out
}
