//! One line's content, or one wrapped row of it, with the selections,
//! highlights and markers it is drawn in.

use std::num::NonZeroU8;
use std::ops::Range as Span;

use flash_core::syntax::SyntaxSpan;
use flash_core::theme::{Style, UiStyles};
use flash_core::width::grapheme_width;
use flash_core::{Direction, Document, Editor, RenderWhitespace, Selection, Text};

use super::cells::put_grapheme;
use crate::grid::Grid;

/// A decorated byte range and the style it is drawn in.
pub(super) type Decoration = (Span<usize>, Style);

/// One span to draw: a line's content or one wrapped row.
pub(super) struct SpanRow {
    pub(super) content: Span<usize>,
    /// The span ends the line: a secondary cursor at its end is drawn
    /// after it.
    pub(super) eol: bool,
    /// The screen cell of the span's left edge (column `left`).
    pub(super) at: (u16, u16),
    pub(super) left: usize,
    pub(super) width: usize,
    pub(super) tab: NonZeroU8,
    /// A grapheme boundary in the span (or its start) at or before
    /// `left`, and its logical column: where walking starts.
    pub(super) from: (usize, usize),
}

/// What a position is drawn as besides its text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    Selection { primary: bool },
    Cursor,
}

/// The decorated markers of `doc` touching `range`, with their scopes'
/// styles, sorted by start, into `out`. An empty one (a point diagnostic)
/// is drawn over the grapheme at its position, or at a line end over the
/// one before it, and on an empty line not at all (it was drawn nowhere).
/// O(log markers + hits).
pub(super) fn decorated(
    editor: &Editor,
    doc: &Document,
    range: Span<usize>,
    out: &mut Vec<Decoration>,
) {
    out.clear();
    if doc.markers().is_empty() {
        return;
    }
    let text = doc.text();
    doc.markers().for_each_in(range.start..=range.end, |m| {
        let Some(scope) = m.decoration else {
            return;
        };
        let span = if m.start < m.end {
            m.start..m.end
        } else if byte_at(text, m.start).is_some_and(|b| !is_line_break(b)) {
            // One byte: the grapheme containing it is drawn.
            m.start..m.start + 1
        } else if m.start > 0 && byte_at(text, m.start - 1).is_some_and(|b| !is_line_break(b)) {
            // Still sorted: markers come in order of start, then end, so
            // every one before this empty one starts before `m.start`.
            m.start - 1..m.start
        } else {
            return;
        };
        out.push((span, editor.scope_style(scope)));
    });
}

/// The byte at `offset`, if it is inside the text. O(log n).
fn byte_at(text: &Text, offset: usize) -> Option<u8> {
    let (chunk, start) = text.chunk_containing(offset)?;
    chunk.as_bytes().get(offset - start).copied()
}

fn is_line_break(b: u8) -> bool {
    b == b'\n' || b == b'\r'
}

/// What a span is styled with besides the text and selection: search
/// matches, decorations, and syntax highlights, all sorted.
pub(super) struct Paint<'a> {
    pub(super) matches: &'a [Span<usize>],
    pub(super) occurrences: &'a [Span<usize>],
    pub(super) decorations: &'a [Decoration],
    pub(super) syntax: &'a [SyntaxSpan],
    /// For the highlights' scope styles (a table read each).
    pub(super) editor: &'a Editor,
    /// Whether cursors are blocks over their cursor grapheme (normal
    /// mode), else at the head.
    pub(super) block: bool,
    pub(super) thin_caret: Option<usize>,
    /// Ranges briefly highlighted after a yank in this view.
    pub(super) yanked: &'a [flash_core::Range],
    /// How strongly they show (1 to 0 as the flash fades).
    pub(super) yank_strength: f32,
    /// Jump-label letters by offset, sorted: drawn over the grapheme
    /// starting there.
    pub(super) labels: &'a [(usize, char)],
    /// Draw vertical indent guides (`│`) in leading whitespace.
    pub(super) indent_guides: bool,
    /// Visible whitespace mode (`none`, `trailing`, `all`).
    pub(super) render_whitespace: RenderWhitespace,
}

/// Draws `s`: the cells from logical column `s.left`, `s.width` wide.
/// O(log n + log k + columns from `s.from` to `left + width`, times the
/// decorations on the span, plus the highlights before the left edge).
pub(super) fn draw_span(
    grid: &mut Grid,
    text: &Text,
    selection: &Selection,
    paint: &Paint<'_>,
    s: &SpanRow,
    ui: &UiStyles,
) -> Option<usize> {
    let (matches, decorations) = (paint.matches, paint.decorations);
    let (x0, y) = s.at;
    let content = s.content.clone();
    let (from, from_column) = if content.contains(&s.from.0) || s.from.0 == content.end {
        s.from
    } else {
        (content.start, 0)
    };
    let Ok(graphemes) = text.graphemes(from, Direction::Forward) else {
        return None;
    };
    let ranges = selection.ranges();
    let primary = selection.primary_index();
    // First range that can touch this span.
    let mut next = ranges.partition_point(|r| r.end() < content.start);
    // Where a secondary range's cursor is drawn, as the primary's is
    // (`Editor::cursor_position`): with a block, the cursor grapheme (a
    // forward range's last grapheme), else the head. One slot per range
    // `mark` looks at, so each is found once: O(log n).
    let block = paint.block;
    let mut cursors = [(usize::MAX, 0usize); 2];
    let mut cursor_of = |i: usize, r: flash_core::Range| -> usize {
        let slot = i % 2;
        if cursors[slot].0 != i {
            let at = if block && r.head() > r.anchor() {
                text.move_graphemes(r.head(), 1, Direction::Backward)
                    .map_or(r.head(), |p| p.max(r.anchor()))
            } else {
                r.head()
            };
            cursors[slot] = (i, at);
        }
        cursors[slot].1
    };
    let mut mark = |pos: usize| {
        while next < ranges.len() && ranges[next].end() < pos {
            next += 1;
        }
        // At most two ranges involve `pos`: one ending there, one starting
        // there. A secondary cursor is drawn over its own selection.
        for (i, &r) in ranges.iter().enumerate().skip(next).take(2) {
            if i != primary && cursor_of(i, r) == pos {
                return Mark::Cursor;
            }
            if i == primary && paint.thin_caret == Some(pos) {
                continue;
            }
            if !r.is_empty() && r.start() <= pos && pos < r.end() {
                return Mark::Selection {
                    primary: i == primary,
                };
            }
        }
        Mark::None
    };
    let mut next_match = 0;
    let mut in_match = |pos: usize| {
        while next_match < matches.len() && matches[next_match].end <= pos {
            next_match += 1;
        }
        matches
            .get(next_match)
            .is_some_and(|m| m.start <= pos && pos < m.end)
    };
    // The highlight containing a position, walking forward (positions
    // only grow).
    let mut next_syntax = 0;
    let syntax = paint.syntax;
    let mut syntax_at = |pos: usize| {
        while next_syntax < syntax.len() && syntax[next_syntax].end <= pos {
            next_syntax += 1;
        }
        syntax
            .get(next_syntax)
            .filter(|h| h.start <= pos)
            .map(|h| paint.editor.scope_style(h.scope))
    };
    let mut next_yank = paint.yanked.partition_point(|r| r.end() <= from);
    let mut in_yank = |pos: usize| {
        while next_yank < paint.yanked.len() && paint.yanked[next_yank].end() <= pos {
            next_yank += 1;
        }
        paint
            .yanked
            .get(next_yank)
            .is_some_and(|r| r.start() <= pos)
    };
    let mut next_occ = if paint.occurrences.is_empty() {
        0
    } else {
        paint.occurrences.partition_point(|r| r.end <= from)
    };
    let mut in_occ = |pos: usize| {
        while next_occ < paint.occurrences.len() && paint.occurrences[next_occ].end <= pos {
            next_occ += 1;
        }
        paint
            .occurrences
            .get(next_occ)
            .is_some_and(|r| r.contains(&pos))
    };
    // Syntax, decorations, search, selection/cursor, then the yank flash. A
    // decoration styles a grapheme if it covers any of its `len` bytes (one
    // that starts inside a cluster, on a combining mark, is drawn).
    let mut first_decor = 0;
    let mut style_at = |m: Mark,
                        matched: bool,
                        occ: bool,
                        pos: usize,
                        len: usize,
                        highlight: Option<Style>,
                        yanked: bool| {
        let mut base = ui.text;
        if let Some(h) = highlight {
            base = base.patch(h);
        }
        while first_decor < decorations.len() && decorations[first_decor].0.end <= pos {
            first_decor += 1;
        }
        let end = pos + len.max(1);
        for (r, style) in decorations[first_decor..]
            .iter()
            .take_while(|(r, _)| r.start < end)
        {
            if pos < r.end {
                base = base.patch(*style);
            }
        }
        // The cursor word and all its occurrences on screen.
        if occ {
            base = base.patch(ui.cursor_word);
        }
        if matched {
            base = base.patch(ui.search);
        }
        let selected = match m {
            Mark::None => base,
            Mark::Selection { primary: true } => base.patch(ui.primary_selection),
            Mark::Selection { primary: false } => base.patch(ui.selection),
            Mark::Cursor => base.patch(ui.cursor),
        };
        if yanked {
            ui.yank.faded_over(selected, paint.yank_strength)
        } else {
            selected
        }
    };
    let (left, tab) = (s.left, s.tab);
    let right = left.saturating_add(s.width);
    let x_right = x0 + s.width as u16;
    let (mut column, mut pos) = (from_column, from);
    let labels = paint.labels;
    let mut next_label = 0;
    let tab_cols = usize::from(tab.get());
    let mut in_leading_ws = paint.indent_guides && from == content.start;
    let trailing_ws_start = if paint.render_whitespace == RenderWhitespace::Trailing {
        // Scan backward from `content.end`: O(trailing whitespace) instead of O(line).
        let mut start = content.end;
        if let Ok(mut back) = text.graphemes(content.end, Direction::Backward) {
            while start > content.start {
                let Some(g) = back.next() else {
                    break;
                };
                if g == " " || g == "\t" {
                    start = back.position().max(content.start);
                } else {
                    break;
                }
            }
        }
        start
    } else {
        content.end
    };
    for g in graphemes {
        if pos >= content.end || column >= right {
            break;
        }
        let cells = grapheme_width(&g, column, tab);
        let end = column + cells;
        if (end <= left && cells > 0) || (column < left && cells == 0) {
            column = end;
            pos += g.len();
            continue;
        }
        let style = style_at(
            mark(pos),
            in_match(pos),
            in_occ(pos),
            pos,
            g.len(),
            syntax_at(pos),
            in_yank(pos),
        );
        let x = x0 + (column.max(left) - left) as u16;
        let visible = end.min(right) - column.max(left);
        while next_label < labels.len() && labels[next_label].0 < pos {
            next_label += 1;
        }
        let label = labels.get(next_label).filter(|&&(at, _)| at == pos);
        if let Some(&(_, letter)) = label.filter(|_| cells > 0) {
            // A label letter in the grapheme's first visible cell, blanks
            // in the rest.
            let style = ui.text.patch(ui.jump_label);
            let mut buf = [0u8; 4];
            grid.put(x, y, x_right, letter.encode_utf8(&mut buf), 1, style, false);
            grid.fill(x + 1, y, x + visible as u16, style);
        } else if g == "\t" || column < left || end > right {
            // A tab, or a grapheme cut by an edge: its visible cells as
            // blanks (or indent guide / visible tab arrow when enabled).
            grid.fill(x, y, x + visible as u16, style);
            if g == "\t" && column >= left && visible > 0 {
                let show_ws = paint.render_whitespace == RenderWhitespace::All
                    || (paint.render_whitespace == RenderWhitespace::Trailing
                        && pos >= trailing_ws_start);
                if show_ws {
                    grid.put(x, y, x_right, "→", 1, style.patch(ui.whitespace), false);
                } else if in_leading_ws && column > 0 && column % tab_cols == 0 {
                    grid.put(x, y, x_right, "│", 1, style.patch(ui.indent_guide), false);
                }
            }
        } else if cells > 0 {
            if g == " " {
                let show_ws = paint.render_whitespace == RenderWhitespace::All
                    || (paint.render_whitespace == RenderWhitespace::Trailing
                        && pos >= trailing_ws_start);
                if show_ws {
                    grid.put(x, y, x_right, "·", 1, style.patch(ui.whitespace), false);
                } else if in_leading_ws && column > 0 && column % tab_cols == 0 {
                    grid.put(x, y, x_right, "│", 1, style.patch(ui.indent_guide), false);
                } else {
                    put_grapheme(grid, x, y, x_right, &g, cells, style);
                }
            } else {
                in_leading_ws = false;
                put_grapheme(grid, x, y, x_right, &g, cells, style);
            }
        }
        column = end;
        pos += g.len();
    }
    // A secondary cursor (or a selection) at the end of the line.
    if s.eol && pos == content.end && (left..right).contains(&column) {
        let m = mark(content.end);
        let yanked = in_yank(content.end);
        if m != Mark::None || yanked {
            let x = x0 + (column - left) as u16;
            grid.put(
                x,
                y,
                x_right,
                " ",
                1,
                style_at(m, false, in_occ(content.end), content.end, 1, None, yanked),
                false,
            );
        }
    }
    if pos == content.end {
        column.checked_sub(left)
    } else {
        None
    }
}
