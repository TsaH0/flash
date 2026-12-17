//! One view: its gutter and its text's rows, and where its cursor is.

use flash_core::theme::{Style, UiStyles};
use flash_core::{CursorShape, Editor, Layout, Rect, ViewId};

use super::Scratch;
use super::gutter::{
    diag_sign_for_line, draw_eol_text, draw_label, draw_sign, inline_diag_for_line, line_blocks,
    line_decor,
};
use super::highlight;
use super::highlight::Window;
use super::panels::draw_terminal;
use super::span::{Paint, SpanRow, decorated, draw_span};
use crate::grid::{Block, Grid};

/// [`draw_view`], then the cursor's row in `ui.cursor-line` where the
/// view's `cursor-line` is on.
pub(super) fn draw_pane(
    grid: &mut Grid,
    scratch: &mut Scratch,
    editor: &Editor,
    id: ViewId,
    rect: Rect,
    use_layout: bool,
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    // A terminal pane draws its program's screen.
    if let Some(screen) = editor
        .view(id)
        .and_then(|v| editor.terminal_screen(v.doc()))
    {
        return draw_terminal(grid, screen, rect, ui);
    }
    let at = draw_view(grid, scratch, editor, id, rect, use_layout, ui);
    if let Some((_, y)) = at
        && editor.view(id).is_some_and(|v| v.options().cursor_line)
    {
        grid.patch(rect.x, y, rect.x + rect.width, ui.cursor_line);
    }
    at
}

/// Draws view `id` into `rect` (its gutter, then its text to the right);
/// returns its primary cursor's cell if it is inside the rectangle.
fn draw_view(
    grid: &mut Grid,
    scratch: &mut Scratch,
    editor: &Editor,
    id: ViewId,
    rect: Rect,
    use_layout: bool,
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let Scratch {
        rows,
        highlights,
        occurrences,
        decorations,
        decorated: collected,
        frames,
    } = scratch;
    let (view, doc) = editor.view_document(id)?;
    // Jump labels shown in this view; none: no allocation.
    let label_cells: Vec<(usize, char)> = editor
        .jump_labels()
        .filter(|l| l.view == id)
        .map(|l| l.cells(doc.text()))
        .unwrap_or_default();
    // The gutter's columns, then the text's: every width below is the text
    // width the core lays out and scrolls with. Resolved once for the
    // frame; rows are labelled from it.
    let labels = editor.gutter(id)?;
    let geometry = labels.geometry;
    // The sign column first, then the line numbers.
    let sign_x = rect.x;
    let signs = labels.signs;
    let gutter_x = rect.x + signs;
    let gutter = geometry.gutter - signs;
    let rect = Rect {
        x: rect.x + geometry.gutter,
        width: geometry.text_width,
        ..rect
    };
    for y in 0..rect.height {
        draw_sign(grid, sign_x, rect.y + y, signs, None, ui);
        if gutter > 0 {
            draw_label(grid, gutter_x, rect.y + y, gutter, None, ui);
        }
    }
    let selection = doc.selection(id)?;
    let yanked = editor.yank_highlight(id);
    let yank_strength = editor.yank_strength(id);
    let text = doc.text();
    let tab = view.options().tab_width;
    let cols = usize::from(rect.width);
    let height = usize::from(rect.height);
    // The primary cursor: the block's grapheme in normal mode.
    let head = editor
        .cursor_position(id)
        .unwrap_or_else(|| selection.primary().head());
    // Without the cache (tests), a fresh layout lays every line out from
    // its start: its marks are never current.
    let fresh = Layout::new(view.layout().config());
    let layout = if use_layout { view.layout() } else { &fresh };
    let current = use_layout && layout.revision() == doc.revision();
    let cursor_at = match view.cursor().filter(|c| current && c.offset == head) {
        Some(c) => Some(*c),
        // O(length of the head's line).
        None => Layout::locate_from_start(layout.config(), text, head),
    };
    let highlight = editor.search_highlight();
    let occurrence = (editor.focus() == Some(id))
        .then(|| editor.cursor_occurrences())
        .flatten();
    let block = editor.block_cursor(id);
    // Don't paint a solid selection cell beneath the focused terminal
    // beam or underline, regardless of which mode requested it.
    let thin_caret = (editor.focus() == Some(id)
        && editor.cursor_shape(Some(id)) != CursorShape::Block
        && editor.prompt().is_none()
        && editor.picker().is_none())
    .then_some(head);
    let span = |content, eol, row: usize, left, from| SpanRow {
        content,
        eol,
        at: (rect.x, rect.y + row as u16),
        left,
        width: cols,
        tab,
        from,
    };
    // Decorated lines on screen: each line takes at least a row, so the
    // screen's height in lines bounds them.
    let decor = line_decor(editor, doc, view.top()..view.top() + height);
    // Helix-style inline diagnostics and gutter signs for visible lines.
    let line_diags = editor.line_diagnostics(view.doc(), view.top()..view.top() + height);
    let blocks = line_blocks(editor, doc, view.top()..view.top() + height);
    // The line on each row drawn, to place the blocks; only with some.
    let mut shown: Vec<usize> = Vec::new();
    let cursor_line = cursor_at.map(|c| c.line);
    let view_opts = *view.options();
    let mut cell = None;
    if view.options().soft_wrap {
        let mut y = 0;
        let mut line = view.top();
        let mut first = view.top_row();
        while y < height && line < text.line_count() {
            rows.clear();
            rows.extend(layout.rows(doc, line, first).take(height - y));
            let window = match (rows.first(), rows.last()) {
                (Some(a), Some(b)) => Window::Rows {
                    start: a.start,
                    end: b.end,
                },
                _ => Window::Rows { start: 0, end: 0 },
            };
            let matches = highlights.matches(highlight, text, view.doc(), doc.revision(), window);
            let occ = occurrences.matches(occurrence, text, view.doc(), doc.revision(), window);
            if let (Some(a), Some(b)) = (rows.first(), rows.last()) {
                decorated(editor, doc, a.start..b.end, decorations);
                *collected += decorations.len();
            }
            let syntax = match (rows.first(), rows.last()) {
                (Some(a), Some(b)) => doc.syntax_spans(a.start..b.end),
                _ => &[],
            };
            for r in rows.iter() {
                if let Some(c) = cursor_at.filter(|c| c.line == line && c.row == r.index) {
                    let x = c.visual_column();
                    if x < cols {
                        cell = Some((rect.x + x as u16, rect.y + y as u16));
                    }
                }
                let d = decor.get(&line);
                let sign = d
                    .and_then(|d| d.sign)
                    .or_else(|| {
                        diag_sign_for_line(&line_diags, line, view_opts.diagnostic_signs, ui)
                    })
                    .filter(|_| r.index == 0);
                draw_sign(grid, sign_x, rect.y + y as u16, signs, sign, ui);
                if gutter > 0 {
                    let label = labels.label(line, r.index);
                    draw_label(grid, gutter_x, rect.y + y as u16, gutter, label, ui);
                }
                let s = span(r.start..r.end, r.last, y, r.column, (r.start, r.column));
                let paint = Paint {
                    matches,
                    occurrences: occ,
                    decorations,
                    syntax,
                    editor,
                    block,
                    thin_caret,
                    yanked,
                    yank_strength,
                    labels: &label_cells,
                    indent_guides: view_opts.indent_guides && r.index == 0,
                    render_whitespace: view_opts.render_whitespace,
                };
                let eol_col = draw_span(grid, text, selection, &paint, &s, ui);
                let row_y = rect.y + y as u16;
                if let Some(bg) = d.and_then(|d| d.background) {
                    grid.underlay(rect.x, row_y, rect.x + rect.width, bg.bg, ui.text.bg);
                }
                if view_opts.color_column > 0 {
                    let target_col = usize::from(view_opts.color_column).saturating_sub(1);
                    if let Some(rx) = target_col.checked_sub(r.column)
                        && rx < cols
                    {
                        let gx = rect.x + rx as u16;
                        grid.underlay(gx, row_y, gx + 1, ui.ruler.bg, ui.text.bg);
                    }
                }
                if r.last {
                    let eol_diag = if d.and_then(|d| d.text.as_ref()).is_none() {
                        inline_diag_for_line(
                            editor,
                            &line_diags,
                            line,
                            cursor_line,
                            view_opts.inline_diagnostics,
                            ui,
                        )
                    } else {
                        None
                    };
                    let eol_text: Option<(&str, Style)> = d
                        .and_then(|d| d.text.as_ref().map(|(t, st)| (t.as_str(), *st)))
                        .or_else(|| eol_diag.as_ref().map(|(t, st)| (t.as_str(), *st)));
                    if let (Some((t, style)), Some(end)) = (eol_text, eol_col) {
                        draw_eol_text(grid, rect.x, row_y, end, rect.x + rect.width, t, style);
                    }
                }
                if !blocks.is_empty() {
                    shown.push(line);
                }
                y += 1;
            }
            line += 1;
            first = 0;
        }
    } else {
        for row in 0..height {
            let line = view.top() + row;
            let Ok(content) = text.line_range(line) else {
                break;
            };
            if !blocks.is_empty() {
                shown.push(line);
            }
            let d = decor.get(&line);
            let sign = d
                .and_then(|d| d.sign)
                .or_else(|| diag_sign_for_line(&line_diags, line, view_opts.diagnostic_signs, ui));
            draw_sign(grid, sign_x, rect.y + row as u16, signs, sign, ui);
            if gutter > 0 {
                let label = labels.label(line, 0);
                draw_label(grid, gutter_x, rect.y + row as u16, gutter, label, ui);
            }
            // Long lines start drawing at the layout's last mark before
            // the left column.
            let from = layout.start_before(doc, line, view.left());
            let window = Window::Line {
                from: from.0,
                column: from.1,
                end: content.end,
                left: view.left(),
                width: cols,
                tab,
            };
            let matches = highlights.matches(highlight, text, view.doc(), doc.revision(), window);
            // Only the markers touching the visible bytes: a long line's
            // rest is not drawn (O(visible columns) to find its end).
            let visible = if doc.markers().is_empty() {
                from.0..from.0
            } else {
                highlight::bytes_of(text, window)
            };
            decorated(editor, doc, visible, decorations);
            *collected += decorations.len();
            let syntax = doc.syntax_spans(from.0..content.end);
            let s = span(content, true, row, view.left(), from);
            let paint = Paint {
                matches,
                occurrences: occurrences.matches(
                    occurrence,
                    text,
                    view.doc(),
                    doc.revision(),
                    window,
                ),
                decorations,
                syntax,
                editor,
                block,
                thin_caret,
                yanked,
                yank_strength,
                labels: &label_cells,
                indent_guides: view_opts.indent_guides,
                render_whitespace: view_opts.render_whitespace,
            };
            let eol_col = draw_span(grid, text, selection, &paint, &s, ui);
            let row_y = rect.y + row as u16;
            if let Some(bg) = d.and_then(|d| d.background) {
                grid.underlay(rect.x, row_y, rect.x + rect.width, bg.bg, ui.text.bg);
            }
            if view_opts.color_column > 0 {
                let target_col = usize::from(view_opts.color_column).saturating_sub(1);
                if let Some(rx) = target_col.checked_sub(view.left())
                    && rx < cols
                {
                    let gx = rect.x + rx as u16;
                    grid.underlay(gx, row_y, gx + 1, ui.ruler.bg, ui.text.bg);
                }
            }
            let eol_diag = if d.and_then(|d| d.text.as_ref()).is_none() {
                inline_diag_for_line(
                    editor,
                    &line_diags,
                    line,
                    cursor_line,
                    view_opts.inline_diagnostics,
                    ui,
                )
            } else {
                None
            };
            let eol_text: Option<(&str, Style)> = d
                .and_then(|d| d.text.as_ref().map(|(t, st)| (t.as_str(), *st)))
                .or_else(|| eol_diag.as_ref().map(|(t, st)| (t.as_str(), *st)));
            // Reuses the visual end column measured by `draw_span` (O(1) extra work).
            if let (Some((t, style)), Some(x)) = (eol_text, eol_col) {
                draw_eol_text(grid, rect.x, row_y, x, rect.x + rect.width, t, style);
            }
        }
        if let Some(c) = cursor_at {
            let x = c.column.checked_sub(view.left()).filter(|&x| x < cols);
            let y = c.line.checked_sub(view.top()).filter(|&y| y < height);
            if let (Some(x), Some(y)) = (x, y) {
                cell = Some((rect.x + x as u16, rect.y + y as u16));
            }
        }
    }
    for (first, last, style) in blocks {
        let top = shown.partition_point(|&l| l < first);
        let header = shown.partition_point(|&l| l <= first) - top;
        let end = shown.partition_point(|&l| l <= last);
        if top == end {
            continue;
        }
        let (x, width) = (sign_x, geometry.gutter + rect.width);
        if !*frames {
            for y in top..top + header {
                grid.underlay(x, rect.y + y as u16, x + width, style.bg, ui.text.bg);
            }
        }
        grid.blocks.push(Block {
            x,
            y: rect.y + top as u16,
            width,
            height: (end - top) as u16,
            header: header as u16,
            ends: shown[end - 1] == last,
            above: top > 0,
            below: end < height,
            style,
        });
    }
    cell
}
