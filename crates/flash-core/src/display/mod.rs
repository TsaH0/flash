//! What a document shows besides its text (ADR-015): inlays (virtual
//! text inside a line), folds (lines collapsed under their first) and
//! blocks (virtual rows above or below a line).
//!
//! Plugins contribute them; each carries its owner, so removing the owner
//! removes them. They live on the [`Document`](crate::Document) and follow
//! its edits as markers do: every commit maps their positions through the
//! change set before it returns, so there is nothing to sync later.
//!
//! # How they show
//!
//! - An *inlay* at offset `p` is drawn just before the grapheme at `p` (at
//!   a line's end: after its last grapheme). It takes display columns: a
//!   cursor at `p` is drawn after it, and soft wrap counts its cells.
//! - A collapsed *fold* over `start..end` hides the lines after
//!   `start`'s line, through `end`'s line; its placeholder is drawn after
//!   the first line's text. A fold within one line hides nothing. A
//!   cursor moved onto a hidden line opens the folds hiding it.
//! - A *block* adds rows of styled virtual text above or below its line;
//!   a hidden line's blocks are hidden with it.
//!
//! The view's [`Layout`](crate::Layout) reads all three: columns and row
//! breaks include inlays; [`DisplayLines`] answers which lines are hidden
//! and how many block rows each line has.

use std::num::NonZeroU8;
use std::ops::Range;
use std::sync::Arc;

use compact_str::CompactString;
use unicode_segmentation::UnicodeSegmentation;

use crate::changeset::{Assoc, ChangeSet};
use crate::editor::Owner;
use crate::marker::ScopeId;
use crate::text::Text;
use crate::width::grapheme_width;

#[cfg(test)]
mod proptests;
#[cfg(test)]
mod tests;

/// The longest virtual text of one inlay, placeholder or block line, in
/// bytes; longer text is cut at a char boundary.
pub const MAX_VIRTUAL_TEXT: usize = 512;

/// The most rows one block may have.
pub const MAX_BLOCK_ROWS: usize = 64;

/// The most inlays, folds and blocks a document holds (each).
pub const MAX_DISPLAY_ITEMS: usize = 100_000;

/// The default fold placeholder.
pub const FOLD_PLACEHOLDER: &str = " ⋯ ";

/// An inlay of one document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InlayId(pub u64);

/// A fold of one document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FoldId(pub u64);

/// A block of one document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub u64);

/// What an inlay says; it decides which way it moves when text is
/// inserted right at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InlayKind {
    /// A type after a name: stays with the text before it.
    #[default]
    Type,
    /// A parameter name before an argument: moves with the text after it.
    Parameter,
    /// Who changed a line last: stays with the text before it.
    Blame,
    /// Anything else: stays with the text before it.
    Custom,
}

impl InlayKind {
    fn assoc(self) -> Assoc {
        match self {
            InlayKind::Parameter => Assoc::After,
            _ => Assoc::Before,
        }
    }

    /// From the ABI's and the Luau API's names.
    pub fn parse(s: &str) -> Option<InlayKind> {
        Some(match s {
            "type" => InlayKind::Type,
            "parameter" => InlayKind::Parameter,
            "blame" => InlayKind::Blame,
            "custom" => InlayKind::Custom,
            _ => return None,
        })
    }
}

/// A run of virtual text in one style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledText {
    pub text: CompactString,
    /// Drawn in this scope's style; the text's own style if `None`.
    pub scope: Option<ScopeId>,
}

impl StyledText {
    pub fn new(text: &str, scope: Option<ScopeId>) -> StyledText {
        StyledText {
            text: sanitize(text),
            scope,
        }
    }
}

/// One row of a block.
pub type StyledLine = Vec<StyledText>;

/// Where a block's rows go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockPlacement {
    Above,
    Below,
}

impl BlockPlacement {
    pub fn parse(s: &str) -> Option<BlockPlacement> {
        match s {
            "above" => Some(BlockPlacement::Above),
            "below" => Some(BlockPlacement::Below),
            _ => None,
        }
    }
}

/// An inlay as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inlay {
    pub id: InlayId,
    pub owner: Owner,
    pub offset: usize,
    pub text: StyledText,
    /// Its display width in cells.
    pub width: usize,
    pub kind: InlayKind,
}

/// A fold as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    pub id: FoldId,
    pub owner: Owner,
    pub range: Range<usize>,
    pub placeholder: StyledText,
    pub collapsed: bool,
}

/// A block as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub id: BlockId,
    pub owner: Owner,
    /// Its line's start (the line is the one holding this offset).
    pub anchor: usize,
    pub placement: BlockPlacement,
    pub lines: Arc<[StyledLine]>,
}

/// Why a display item was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayError {
    /// Not a char boundary of the text, or past its end.
    InvalidOffset(usize),
    /// `start > end` or an end that is not a char boundary.
    InvalidRange(Range<usize>),
    /// A block with no rows or more than [`MAX_BLOCK_ROWS`].
    BlockRows(usize),
    /// The document holds [`MAX_DISPLAY_ITEMS`] of this kind already.
    Full,
}

impl std::fmt::Display for DisplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DisplayError::InvalidOffset(o) => write!(f, "invalid offset {o}"),
            DisplayError::InvalidRange(r) => write!(f, "invalid range {}..{}", r.start, r.end),
            DisplayError::BlockRows(n) => {
                write!(f, "a block has 1 to {MAX_BLOCK_ROWS} rows, not {n}")
            }
            DisplayError::Full => write!(f, "too many display items in this document"),
        }
    }
}

impl std::error::Error for DisplayError {}

/// `s` cut to [`MAX_VIRTUAL_TEXT`] bytes with every control character
/// (tabs and line breaks included) drawn as a space.
fn sanitize(s: &str) -> CompactString {
    let mut end = s.len().min(MAX_VIRTUAL_TEXT);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end]
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The cells `s` takes (no tabs: [`sanitize`]d).
pub fn text_width(s: &str) -> usize {
    let mut column = 0;
    for g in s.graphemes(true) {
        column += grapheme_width(g, column, NonZeroU8::MIN);
    }
    column
}

/// A place on screen relative to the document: a shown line, a display
/// row of it (its block rows above count first) and a column in that row.
/// Ordered as drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DisplayPoint {
    pub line: usize,
    pub row: usize,
    pub column: usize,
}

/// Which lines show and what each adds: derived from a document's folds
/// and blocks for one text, rebuilt when either changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisplayLines {
    /// Hidden lines, as sorted, disjoint, non-adjacent inclusive ranges.
    hidden: Vec<(usize, usize)>,
    /// Collapsed folds' first lines with their placeholders, sorted by
    /// line (the outermost fold's first if several start on one line).
    heads: Vec<(usize, FoldId, StyledText)>,
    /// Block rows by line: `(line, above, below)`, sorted by line, for
    /// shown lines only.
    rows: Vec<(usize, u16, u16)>,
    /// Blocks by line, in placement then insertion order.
    blocks: Vec<(usize, BlockPlacement, BlockId)>,
}

impl DisplayLines {
    /// Whether nothing is hidden and no line has block rows.
    pub fn is_plain(&self) -> bool {
        self.hidden.is_empty() && self.rows.is_empty()
    }

    /// Whether `line` is hidden by a collapsed fold. O(log folds).
    pub fn is_hidden(&self, line: usize) -> bool {
        self.hidden_range(line).is_some()
    }

    /// The hidden run holding `line`, if any.
    fn hidden_range(&self, line: usize) -> Option<(usize, usize)> {
        let i = self.hidden.partition_point(|&(_, end)| end < line);
        self.hidden
            .get(i)
            .copied()
            .filter(|&(start, _)| start <= line)
    }

    /// The first shown line at or after `line` (`None` past the last
    /// shown line before `line_count`).
    pub fn shown_at_or_after(&self, line: usize, line_count: usize) -> Option<usize> {
        let at = self.hidden_range(line).map_or(line, |(_, end)| end + 1);
        (at < line_count).then_some(at)
    }

    /// The last shown line at or before `line`. Line 0 is never hidden
    /// (a fold hides only lines after its first).
    pub fn shown_at_or_before(&self, line: usize) -> usize {
        self.hidden_range(line)
            .map_or(line, |(start, _)| start.saturating_sub(1))
    }

    /// The line `count` shown lines from `line` in `direction`, stopping
    /// at the first and last shown lines.
    pub fn step_shown(&self, line: usize, count: usize, forward: bool, line_count: usize) -> usize {
        let mut at = if forward {
            self.shown_at_or_after(line, line_count).unwrap_or(line)
        } else {
            self.shown_at_or_before(line)
        };
        for _ in 0..count {
            let next = if forward {
                match self.shown_at_or_after(at + 1, line_count) {
                    Some(next) => next,
                    None => break,
                }
            } else {
                if at == 0 {
                    break;
                }
                self.shown_at_or_before(at - 1)
            };
            at = next;
        }
        at
    }

    /// Block rows above and below `line` (0 for a hidden line).
    pub fn block_rows(&self, line: usize) -> (usize, usize) {
        let i = self.rows.partition_point(|&(l, ..)| l < line);
        match self.rows.get(i) {
            Some(&(l, above, below)) if l == line => (usize::from(above), usize::from(below)),
            _ => (0, 0),
        }
    }

    /// The blocks of `line`, above ones first.
    pub fn blocks_of(&self, line: usize) -> impl Iterator<Item = (BlockPlacement, BlockId)> + '_ {
        let i = self.blocks.partition_point(|&(l, ..)| l < line);
        self.blocks[i..]
            .iter()
            .take_while(move |&&(l, ..)| l == line)
            .map(|&(_, placement, id)| (placement, id))
    }

    /// The placeholder drawn after `line`'s text if a collapsed fold
    /// starts there.
    pub fn fold_head(&self, line: usize) -> Option<(FoldId, &StyledText)> {
        let i = self.heads.partition_point(|&(l, ..)| l < line);
        self.heads
            .get(i)
            .filter(|&&(l, ..)| l == line)
            .map(|(_, id, text)| (*id, text))
    }

    /// The hidden runs, as inclusive line ranges.
    pub fn hidden(&self) -> &[(usize, usize)] {
        &self.hidden
    }
}

/// The line data of a document with no folds or blocks, shared: an empty
/// one costs no allocation (a layout is made per cursor query).
pub(crate) fn plain_lines() -> Arc<DisplayLines> {
    static PLAIN: std::sync::LazyLock<Arc<DisplayLines>> = std::sync::LazyLock::new(Arc::default);
    Arc::clone(&PLAIN)
}

/// No inlays, shared (see [`plain_lines`]).
pub(crate) fn no_inlays() -> Arc<[(usize, usize)]> {
    static NONE: std::sync::LazyLock<Arc<[(usize, usize)]>> =
        std::sync::LazyLock::new(|| Arc::from([]));
    Arc::clone(&NONE)
}

/// A document's inlays, folds and blocks.
#[derive(Debug, Clone)]
pub struct DisplayLayers {
    /// Sorted by offset (then ID): the order mapping keeps.
    inlays: Vec<Inlay>,
    folds: Vec<Fold>,
    blocks: Vec<Block>,
    next_id: u64,
    /// Bumped on every change to the layers (not to the text).
    epoch: u64,
    /// Derived from the folds and blocks for the current text.
    lines: Arc<DisplayLines>,
}

impl Default for DisplayLayers {
    fn default() -> Self {
        DisplayLayers {
            inlays: Vec::new(),
            folds: Vec::new(),
            blocks: Vec::new(),
            next_id: 0,
            epoch: 0,
            lines: plain_lines(),
        }
    }
}

impl PartialEq for DisplayLayers {
    fn eq(&self, other: &Self) -> bool {
        self.inlays == other.inlays && self.folds == other.folds && self.blocks == other.blocks
    }
}

impl DisplayLayers {
    /// Whether the document shows nothing but its text.
    pub fn is_empty(&self) -> bool {
        self.inlays.is_empty() && self.folds.is_empty() && self.blocks.is_empty()
    }

    /// Changes whenever an item is added, removed or changed; not on text
    /// edits (positions then map, and the revision changes).
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn inlays(&self) -> &[Inlay] {
        &self.inlays
    }

    pub fn folds(&self) -> &[Fold] {
        &self.folds
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn block(&self, id: BlockId) -> Option<&Block> {
        self.blocks.iter().find(|b| b.id == id)
    }

    pub fn fold(&self, id: FoldId) -> Option<&Fold> {
        self.folds.iter().find(|f| f.id == id)
    }

    /// The derived line data for the current text.
    pub fn lines(&self) -> &Arc<DisplayLines> {
        &self.lines
    }

    /// The inlays at offsets in `range` (inclusive of its end: an inlay
    /// at a line's end belongs to it), in order.
    pub fn inlays_in(&self, range: Range<usize>) -> &[Inlay] {
        let a = self.inlays.partition_point(|i| i.offset < range.start);
        let b = self.inlays.partition_point(|i| i.offset <= range.end);
        &self.inlays[a..b.max(a)]
    }

    fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.epoch += 1;
        self.next_id
    }

    fn check_offset(text: &Text, offset: usize) -> Result<(), DisplayError> {
        text.check_offset(offset)
            .map_err(|_| DisplayError::InvalidOffset(offset))
    }

    /// Adds an inlay at `offset`.
    pub fn add_inlay(
        &mut self,
        text: &Text,
        owner: Owner,
        offset: usize,
        kind: InlayKind,
        content: StyledText,
    ) -> Result<InlayId, DisplayError> {
        Self::check_offset(text, offset)?;
        if self.inlays.len() >= MAX_DISPLAY_ITEMS {
            return Err(DisplayError::Full);
        }
        let id = InlayId(self.next());
        let width = text_width(&content.text);
        let at = self.inlays.partition_point(|i| i.offset <= offset);
        self.inlays.insert(
            at,
            Inlay {
                id,
                owner,
                offset,
                text: content,
                width,
                kind,
            },
        );
        Ok(id)
    }

    /// Replaces `owner`'s inlays with `inlays` (`(offset, kind, text)`):
    /// all, or none if any offset is invalid.
    pub fn set_inlays(
        &mut self,
        text: &Text,
        owner: Owner,
        inlays: Vec<(usize, InlayKind, StyledText)>,
    ) -> Result<Vec<InlayId>, DisplayError> {
        for (offset, ..) in &inlays {
            Self::check_offset(text, *offset)?;
        }
        let kept = self.inlays.iter().filter(|i| i.owner != owner).count();
        if kept + inlays.len() > MAX_DISPLAY_ITEMS {
            return Err(DisplayError::Full);
        }
        self.inlays.retain(|i| i.owner != owner);
        let mut ids = Vec::with_capacity(inlays.len());
        for (offset, kind, content) in inlays {
            let id = InlayId(self.next());
            ids.push(id);
            let width = text_width(&content.text);
            self.inlays.push(Inlay {
                id,
                owner,
                offset,
                text: content,
                width,
                kind,
            });
        }
        self.inlays.sort_by_key(|i| (i.offset, i.id));
        self.epoch += 1;
        Ok(ids)
    }

    pub fn remove_inlay(&mut self, id: InlayId) -> bool {
        let before = self.inlays.len();
        self.inlays.retain(|i| i.id != id);
        self.changed(before != self.inlays.len())
    }

    /// Adds a fold over `range`, collapsed or not.
    pub fn add_fold(
        &mut self,
        text: &Text,
        owner: Owner,
        range: Range<usize>,
        placeholder: Option<StyledText>,
        collapsed: bool,
    ) -> Result<FoldId, DisplayError> {
        if range.start > range.end
            || text.check_offset(range.start).is_err()
            || text.check_offset(range.end).is_err()
        {
            return Err(DisplayError::InvalidRange(range));
        }
        if self.folds.len() >= MAX_DISPLAY_ITEMS {
            return Err(DisplayError::Full);
        }
        let id = FoldId(self.next());
        self.folds.push(Fold {
            id,
            owner,
            range,
            placeholder: placeholder.unwrap_or_else(|| StyledText::new(FOLD_PLACEHOLDER, None)),
            collapsed,
        });
        self.rebuild(text);
        Ok(id)
    }

    /// Adds several folds at once (one rebuild): all, or none if any
    /// range is invalid or they do not fit.
    pub fn add_folds(
        &mut self,
        text: &Text,
        owner: Owner,
        folds: Vec<(Range<usize>, Option<StyledText>, bool)>,
    ) -> Result<Vec<FoldId>, DisplayError> {
        if let Some((range, ..)) = folds.iter().find(|(r, ..)| {
            r.start > r.end
                || text.check_offset(r.start).is_err()
                || text.check_offset(r.end).is_err()
        }) {
            return Err(DisplayError::InvalidRange(range.clone()));
        }
        if self.folds.len() + folds.len() > MAX_DISPLAY_ITEMS {
            return Err(DisplayError::Full);
        }
        let mut ids = Vec::with_capacity(folds.len());
        for (range, placeholder, collapsed) in folds {
            let id = FoldId(self.next());
            ids.push(id);
            self.folds.push(Fold {
                id,
                owner,
                range,
                placeholder: placeholder.unwrap_or_else(|| StyledText::new(FOLD_PLACEHOLDER, None)),
                collapsed,
            });
        }
        if !ids.is_empty() {
            self.rebuild(text);
        }
        Ok(ids)
    }

    pub fn remove_fold(&mut self, text: &Text, id: FoldId) -> bool {
        let before = self.folds.len();
        self.folds.retain(|f| f.id != id);
        let changed = self.changed(before != self.folds.len());
        if changed {
            self.rebuild(text);
        }
        changed
    }

    /// Sets whether fold `id` is collapsed. `false` if there is no such
    /// fold.
    pub fn set_collapsed(&mut self, text: &Text, id: FoldId, collapsed: bool) -> bool {
        let Some(fold) = self.folds.iter_mut().find(|f| f.id == id) else {
            return false;
        };
        if fold.collapsed != collapsed {
            fold.collapsed = collapsed;
            self.epoch += 1;
            self.rebuild(text);
        }
        true
    }

    /// The innermost fold (shortest range) whose lines hold `line`
    /// (from its first line to its last), if any.
    pub fn fold_at_line(&self, text: &Text, line: usize) -> Option<FoldId> {
        self.folds
            .iter()
            .filter(|f| {
                let (a, b) = fold_lines(text, &f.range);
                a <= line && line <= b && a < b
            })
            .min_by_key(|f| f.range.end - f.range.start)
            .map(|f| f.id)
    }

    /// Opens every collapsed fold hiding `line`. Whether any opened.
    pub fn reveal_line(&mut self, text: &Text, line: usize) -> bool {
        if !self.lines.is_hidden(line) {
            return false;
        }
        let mut opened = false;
        for f in &mut self.folds {
            let (a, b) = fold_lines(text, &f.range);
            if f.collapsed && a < line && line <= b {
                f.collapsed = false;
                opened = true;
            }
        }
        if opened {
            self.epoch += 1;
            self.rebuild(text);
        }
        opened
    }

    /// Adds a block of `lines` above or below the line holding `offset`.
    pub fn add_block(
        &mut self,
        text: &Text,
        owner: Owner,
        offset: usize,
        placement: BlockPlacement,
        lines: Vec<StyledLine>,
    ) -> Result<BlockId, DisplayError> {
        Self::check_offset(text, offset)?;
        if lines.is_empty() || lines.len() > MAX_BLOCK_ROWS {
            return Err(DisplayError::BlockRows(lines.len()));
        }
        if self.blocks.len() >= MAX_DISPLAY_ITEMS {
            return Err(DisplayError::Full);
        }
        let line = text.line_of_offset(offset).unwrap_or(0);
        let anchor = text.line_start(line).unwrap_or(0);
        let id = BlockId(self.next());
        self.blocks.push(Block {
            id,
            owner,
            anchor,
            placement,
            lines: lines.into(),
        });
        self.rebuild(text);
        Ok(id)
    }

    pub fn remove_block(&mut self, text: &Text, id: BlockId) -> bool {
        let before = self.blocks.len();
        self.blocks.retain(|b| b.id != id);
        let changed = self.changed(before != self.blocks.len());
        if changed {
            self.rebuild(text);
        }
        changed
    }

    /// Removes everything `owner` contributed. The number removed.
    pub fn remove_owner(&mut self, text: &Text, owner: Owner) -> usize {
        let before = self.inlays.len() + self.folds.len() + self.blocks.len();
        self.inlays.retain(|i| i.owner != owner);
        self.folds.retain(|f| f.owner != owner);
        self.blocks.retain(|b| b.owner != owner);
        let removed = before - (self.inlays.len() + self.folds.len() + self.blocks.len());
        if self.changed(removed > 0) {
            self.rebuild(text);
        }
        removed
    }

    /// Removes `owner`'s inlays, folds or blocks only.
    pub fn clear_owner(&mut self, text: &Text, owner: Owner, what: DisplayKind) -> usize {
        let removed = match what {
            DisplayKind::Inlays => {
                let before = self.inlays.len();
                self.inlays.retain(|i| i.owner != owner);
                before - self.inlays.len()
            }
            DisplayKind::Folds => {
                let before = self.folds.len();
                self.folds.retain(|f| f.owner != owner);
                before - self.folds.len()
            }
            DisplayKind::Blocks => {
                let before = self.blocks.len();
                self.blocks.retain(|b| b.owner != owner);
                before - self.blocks.len()
            }
        };
        if self.changed(removed > 0) && what != DisplayKind::Inlays {
            self.rebuild(text);
        }
        removed
    }

    fn changed(&mut self, changed: bool) -> bool {
        if changed {
            self.epoch += 1;
        }
        changed
    }

    /// Maps every position through `changes` (valid for the text before
    /// it). A fold whose whole text was deleted goes. Call
    /// [`settle`](Self::settle) with the final text after the last step.
    /// O(items · log edits).
    pub(crate) fn map(&mut self, changes: &ChangeSet) {
        if self.is_empty() {
            return;
        }
        let map = |pos: usize, assoc: Assoc| changes.map_pos(pos, assoc).unwrap_or(pos);
        for inlay in &mut self.inlays {
            inlay.offset = map(inlay.offset, inlay.kind.assoc());
        }
        // Mapping is monotone per gravity; mixed gravities can swap ties.
        if !self.inlays.is_sorted_by_key(|i| i.offset) {
            self.inlays.sort_by_key(|i| (i.offset, i.id));
        }
        let before = self.folds.len();
        self.folds.retain_mut(|f| {
            let was_empty = f.range.is_empty();
            let start = map(f.range.start, Assoc::After);
            let end = map(f.range.end, Assoc::Before).max(start);
            f.range = start..end;
            was_empty || start < end
        });
        if before != self.folds.len() {
            self.epoch += 1;
        }
        for block in &mut self.blocks {
            block.anchor = map(block.anchor, Assoc::Before);
        }
    }

    /// After [`map`](Self::map): puts every block at its line's start in
    /// `text` (the text after the change) and rebuilds the line data.
    pub(crate) fn settle(&mut self, text: &Text) {
        if self.folds.is_empty() && self.blocks.is_empty() {
            // The last fold may just have gone: no line stays hidden.
            if !self.lines.is_plain() || !self.lines.heads.is_empty() {
                self.lines = plain_lines();
            }
            return;
        }
        for block in &mut self.blocks {
            block.anchor = text
                .line_of_offset(block.anchor.min(text.byte_len()))
                .and_then(|l| text.line_start(l))
                .unwrap_or(0);
        }
        self.rebuild(text);
    }

    /// Recomputes [`DisplayLines`] for `text`. O(items · log n).
    fn rebuild(&mut self, text: &Text) {
        if self.folds.is_empty() && self.blocks.is_empty() {
            if !self.lines.is_plain() || !self.lines.heads.is_empty() {
                self.lines = plain_lines();
            }
            return;
        }
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut heads: Vec<(usize, FoldId, StyledText, usize)> = Vec::new();
        for f in self.folds.iter().filter(|f| f.collapsed) {
            let (a, b) = fold_lines(text, &f.range);
            if a < b {
                runs.push((a + 1, b));
                heads.push((a, f.id, f.placeholder.clone(), b));
            }
        }
        runs.sort_unstable();
        let mut hidden: Vec<(usize, usize)> = Vec::with_capacity(runs.len());
        for (start, end) in runs {
            match hidden.last_mut() {
                Some(last) if start <= last.1 + 1 => last.1 = last.1.max(end),
                _ => hidden.push((start, end)),
            }
        }
        let is_hidden = |line: usize| {
            let i = hidden.partition_point(|&(_, end)| end < line);
            hidden.get(i).is_some_and(|&(start, _)| start <= line)
        };
        // A head inside another fold's hidden lines is not drawn; of the
        // heads on one line, the fold reaching furthest wins.
        heads.retain(|(line, ..)| !is_hidden(*line));
        heads.sort_by(|a, b| a.0.cmp(&b.0).then(b.3.cmp(&a.3)));
        heads.dedup_by_key(|h| h.0);
        let mut blocks: Vec<(usize, BlockPlacement, BlockId)> = Vec::new();
        let mut rows: Vec<(usize, u16, u16)> = Vec::new();
        for b in &self.blocks {
            let line = text.line_of_offset(b.anchor).unwrap_or(0);
            if is_hidden(line) {
                continue;
            }
            blocks.push((line, b.placement, b.id));
        }
        blocks.sort_by_key(|&(line, placement, id)| (line, placement == BlockPlacement::Below, id));
        for &(line, placement, id) in &blocks {
            let n = self
                .blocks
                .iter()
                .find(|b| b.id == id)
                .map_or(0, |b| b.lines.len()) as u16;
            if rows.last().is_none_or(|r| r.0 != line) {
                rows.push((line, 0, 0));
            }
            let r = rows.last_mut().expect("pushed above");
            match placement {
                BlockPlacement::Above => r.1 += n,
                BlockPlacement::Below => r.2 += n,
            }
        }
        self.lines = Arc::new(DisplayLines {
            hidden,
            heads: heads.into_iter().map(|(l, id, t, _)| (l, id, t)).collect(),
            rows,
            blocks,
        });
    }
}

/// The first and last lines of a fold's range. An end at a line's start
/// (past its predecessor's terminator) holds none of that line.
pub(crate) fn fold_lines(text: &Text, range: &Range<usize>) -> (usize, usize) {
    let a = text.line_of_offset(range.start).unwrap_or(0);
    let mut b = text.line_of_offset(range.end).unwrap_or(a);
    if b > a && text.line_start(b).is_ok_and(|s| s == range.end) {
        b -= 1;
    }
    (a, b.max(a))
}

/// Which kind of display item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayKind {
    Inlays,
    Folds,
    Blocks,
}
