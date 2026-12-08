//! Motions: moving or extending every range of a selection.
//!
//! A motion computes a new head from a range's head. [`Movement::Move`]
//! replaces the range with a cursor at the new head; [`Movement::Extend`]
//! keeps the anchor and moves the head. Only vertical motion sets a goal
//! column on its result; every other motion clears it.
//!
//! Every motion reads only the text it moves over (plus an O(log n)
//! descent), never the whole document. Grapheme clusters are those of the
//! whole text ([`Text::graphemes`]). Heads need not be grapheme
//! boundaries; results are always char boundaries, and grapheme boundaries
//! whenever the head was one.
//!
//! # Word classes
//!
//! A grapheme's class is that of its first char: whitespace
//! (`char::is_whitespace`, so `\n`, `\r\n` and `\t` included), word
//! (alphanumeric or `_`), or punctuation (everything else). Forward word
//! motion skips the run of the head grapheme's class unless it is
//! whitespace, then skips whitespace: it lands on the start of the next
//! word. Backward word motion skips whitespace, then the run before it, and
//! lands on that run's start. Both stop at the edges of the text.
//!
//! # Vertical motion
//!
//! The goal is the range's remembered goal column, or the head's display
//! column (see [`crate::width`]). On the target line (clamped to the text),
//! the result is the start of the first grapheme of non-zero width whose
//! cells cover the goal, or the line's content end if none does.

use std::num::NonZeroU8;

use smallvec::SmallVec;

use crate::selection::{Range, Selection, normalise};
use crate::text::{Direction, Text, TextError};
use crate::width::{display_column, grapheme_width};

#[cfg(test)]
pub(crate) mod reference;

#[cfg(test)]
mod proptests;
#[cfg(test)]
mod tests;
pub mod word;
#[cfg(test)]
mod word_reference;
#[cfg(test)]
mod word_tests;

/// Whether a motion moves the whole range or only its head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Movement {
    /// Replace the range with a cursor at the new head.
    Move,
    /// Keep the anchor; move the head.
    Extend,
}

/// Where a motion takes a head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    /// `count` extended grapheme clusters, stopping at the text's edges.
    Grapheme { count: usize, direction: Direction },
    /// `count` words (see the module docs).
    Word { count: usize, direction: Direction },
    /// Start of the head's line.
    LineStart,
    /// The first character of the head's line that is not a space or a
    /// tab (vim's `^`); the end of the content on a blank line.
    /// O(indentation).
    LineFirstNonblank,
    /// End of the head's line content, before its terminator.
    LineEnd,
    /// The start of the last grapheme of the head's line content (vim's
    /// `$`, where a block cursor sits on the last character); the line
    /// start on an empty line. O(log n).
    LineLastChar,
    /// `count` lines up or down, keeping a goal display column.
    Vertical {
        count: usize,
        direction: Direction,
        tab_width: NonZeroU8,
    },
    /// `count` screen rows up or down: with a soft-wrapping view's
    /// [`Columns`] hints, by wrapped rows, keeping a goal column within
    /// the row; otherwise exactly [`Motion::Vertical`].
    Row {
        count: usize,
        direction: Direction,
        tab_width: NonZeroU8,
    },
    /// Offset 0.
    DocumentStart,
    /// The end of the text.
    DocumentEnd,
}

/// Faster answers about display columns on long lines, for vertical
/// motion: a view's [`Layout`](crate::layout::Layout). Every answer is an
/// optimisation only; `None` means "walk from the line start", and the
/// motion's result is the same either way.
pub trait Columns {
    /// The display column of `offset` (a char boundary of `text`).
    fn column(&mut self, text: &Text, offset: usize) -> Option<usize>;
    /// A grapheme boundary on `line` whose display column is at most
    /// `goal`, and that column.
    fn before(&mut self, text: &Text, line: usize, goal: usize) -> Option<(usize, usize)>;
    /// For [`Motion::Row`] when lines wrap: the new head and the goal
    /// column (within the row) after moving `count` wrapped rows from
    /// `head` with goal `goal`. `None`: rows are lines.
    fn row(
        &mut self,
        text: &Text,
        head: usize,
        count: usize,
        direction: Direction,
        goal: Option<usize>,
    ) -> Option<(usize, usize)> {
        let _ = (text, head, count, direction, goal);
        None
    }
    /// The line `count` lines from `line` in `direction`, counting only
    /// lines the view shows (folds hide some). `None`: every line shows.
    fn step_line(
        &mut self,
        text: &Text,
        line: usize,
        count: usize,
        direction: Direction,
    ) -> Option<usize> {
        let _ = (text, line, count, direction);
        None
    }
    /// On a line whose display columns are not its text's alone (it has
    /// inlays): the offset of the grapheme drawn over display column
    /// `goal`, or the line's end. `None`: the text's columns are the
    /// display's.
    fn target(&mut self, text: &Text, line: usize, goal: usize) -> Option<usize> {
        let _ = (text, line, goal);
        None
    }
}

/// No hints: walk every line from its start.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoColumns;

impl Columns for NoColumns {
    fn column(&mut self, _: &Text, _: usize) -> Option<usize> {
        None
    }
    fn before(&mut self, _: &Text, _: usize, _: usize) -> Option<(usize, usize)> {
        None
    }
}

impl Motion {
    /// Applies this motion to every range of `selection` and normalises the
    /// result (ranges that meet merge; the primary survives).
    ///
    /// Fails with the first invalid endpoint if `selection` is not valid for
    /// `text`.
    pub fn apply(
        self,
        text: &Text,
        selection: &Selection,
        movement: Movement,
    ) -> Result<Selection, TextError> {
        self.apply_with(text, selection, movement, &mut NoColumns)
    }

    /// [`apply`](Self::apply), with `columns` answering column questions
    /// on long lines (same result, less walking).
    pub fn apply_with(
        self,
        text: &Text,
        selection: &Selection,
        movement: Movement,
        columns: &mut dyn Columns,
    ) -> Result<Selection, TextError> {
        selection.validate(text)?;
        let ranges = selection
            .ranges()
            .iter()
            .map(|r| self.move_range(text, *r, movement, columns))
            .collect::<Result<SmallVec<[Range; 1]>, TextError>>()?;
        Ok(normalise(ranges, selection.primary_index()))
    }

    /// Applies this motion to one range. Fails if the anchor or head is not
    /// a valid position in `text`.
    pub fn apply_range(
        self,
        text: &Text,
        range: Range,
        movement: Movement,
    ) -> Result<Range, TextError> {
        self.apply_range_with(text, range, movement, &mut NoColumns)
    }

    /// [`apply_range`](Self::apply_range) with column hints.
    pub fn apply_range_with(
        self,
        text: &Text,
        range: Range,
        movement: Movement,
        columns: &mut dyn Columns,
    ) -> Result<Range, TextError> {
        text.check_offset(range.anchor())?;
        text.check_offset(range.head())?;
        self.move_range(text, range, movement, columns)
    }

    /// `range` must be valid for `text`.
    fn move_range(
        self,
        text: &Text,
        range: Range,
        movement: Movement,
        columns: &mut dyn Columns,
    ) -> Result<Range, TextError> {
        let (head, goal) = self.target(text, range, columns)?;
        let moved = match movement {
            Movement::Move => Range::point(head),
            Movement::Extend => Range::new(range.anchor(), head),
        };
        Ok(moved.with_goal_column(goal))
    }

    /// The new head and, for vertical motion, the goal column.
    fn target(
        self,
        text: &Text,
        range: Range,
        columns: &mut dyn Columns,
    ) -> Result<(usize, Option<usize>), TextError> {
        let head = range.head();
        Ok(match self {
            Motion::Grapheme { count, direction } => {
                (text.move_graphemes(head, count, direction)?, None)
            }
            Motion::Word { count, direction } => (word(text, head, count, direction)?, None),
            Motion::LineStart => (text.line_start(text.line_of_offset(head)?)?, None),
            Motion::LineFirstNonblank => {
                let line = text.line_range(text.line_of_offset(head)?)?;
                let mut pos = line.start;
                for g in text.graphemes(line.start, Direction::Forward)? {
                    if pos >= line.end || (g != " " && g != "\t") {
                        break;
                    }
                    pos += g.len();
                }
                (pos.min(line.end), None)
            }
            Motion::LineEnd => (text.line_range(text.line_of_offset(head)?)?.end, None),
            Motion::LineLastChar => {
                let line = text.line_range(text.line_of_offset(head)?)?;
                if line.is_empty() {
                    (line.start, None)
                } else {
                    let last = text.move_graphemes(line.end, 1, Direction::Backward)?;
                    (last.max(line.start), None)
                }
            }
            Motion::Vertical {
                count,
                direction,
                tab_width,
            } => {
                let (head, goal) = vertical(text, range, count, direction, tab_width, columns)?;
                (head, Some(goal))
            }
            Motion::Row {
                count,
                direction,
                tab_width,
            } => match columns
                .row(text, head, count, direction, range.goal_column())
                // A stale answer (not a boundary of this text) is ignored.
                .filter(|&(head, _)| text.is_grapheme_boundary(head))
            {
                Some((head, goal)) => (head, Some(goal)),
                None => {
                    let (head, goal) = vertical(text, range, count, direction, tab_width, columns)?;
                    (head, Some(goal))
                }
            },
            Motion::DocumentStart => (0, None),
            Motion::DocumentEnd => (text.byte_len(), None),
        })
    }
}

/// Word motion for insertion points (insert mode's word keys; Stage
/// 11a): `count` times to the next (previous) position where a word
/// starts, by the word scanner's own test ([`word::word_start_after`]),
/// or the text's end (start). O(log n + distance).
fn word(text: &Text, head: usize, count: usize, direction: Direction) -> Result<usize, TextError> {
    // A head inside a cluster scans from the cluster's start (forward) or
    // end (backward): no word starts inside a cluster, so the answer is
    // the same, and the scan never sees half a cluster (Stage 10b #15a).
    let mut pos = head;
    if count > 0 && !text.is_grapheme_boundary(head) {
        let other = match direction {
            Direction::Forward => Direction::Backward,
            Direction::Backward => Direction::Forward,
        };
        pos = text.move_graphemes(head, 1, other)?;
    }
    for _ in 0..count {
        let next = match direction {
            Direction::Forward => word::word_start_after(text, pos, false)?,
            Direction::Backward => word::word_start_before(text, pos, false)?,
        };
        if next == pos {
            break;
        }
        pos = next;
    }
    Ok(pos)
}

/// Vertical motion: the new head and the goal column. O(log n + columns
/// walked on the source and target lines, from `columns`' hints).
fn vertical(
    text: &Text,
    range: Range,
    count: usize,
    direction: Direction,
    tab_width: NonZeroU8,
    columns: &mut dyn Columns,
) -> Result<(usize, usize), TextError> {
    let head = range.head();
    let goal = match range.goal_column() {
        Some(goal) => goal,
        None => match columns.column(text, head) {
            Some(column) => column,
            None => display_column(text, head, tab_width)?,
        },
    };
    let line = text.line_of_offset(head)?;
    let last = text.line_count() - 1;
    let target = match columns.step_line(text, line, count, direction) {
        Some(target) => target.min(last),
        None => match direction {
            Direction::Forward => line.saturating_add(count).min(last),
            Direction::Backward => line.saturating_sub(count),
        },
    };
    if let Some(pos) = columns.target(text, target, goal) {
        return Ok((pos, goal));
    }
    let content = text.line_range(target)?;
    // A grapheme covering `goal` cannot start before a boundary whose
    // column is at most `goal`: the scan may start at one.
    let (mut column, mut pos) = columns
        .before(text, target, goal)
        // A hint is only an optimisation: one that is not a grapheme
        // boundary of this line (stale, from an older text) is ignored, not
        // an error (Stage 10b #15).
        .filter(|&(o, c)| {
            c <= goal && (content.start..=content.end).contains(&o) && text.is_grapheme_boundary(o)
        })
        .map_or((0, content.start), |(o, c)| (c, o));
    for g in text.graphemes(pos, Direction::Forward)? {
        if pos >= content.end {
            break;
        }
        let width = grapheme_width(&g, column, tab_width);
        if width > 0 && column <= goal && goal < column + width {
            return Ok((pos, goal));
        }
        column += width;
        pos += g.len();
    }
    Ok((content.end, goal))
}
