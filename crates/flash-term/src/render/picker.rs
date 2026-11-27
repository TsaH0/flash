//! The open picker (Stage 11c-2, DECISIONS 103): a box over the views,
//! inset one cell from the area above the status line, drawn in the
//! popup's styles. Its first row is the query (`> ` then the input) with
//! `matched/total` right-aligned, then a rule, then the rows, the current
//! one in `ui.selection` and the characters matching the query in
//! `ui.picker.match`. At 72 columns and wider (and unless `C-t` hid it)
//! the right half previews the current item: an open document's text,
//! plain, with the target line centered. A box too small for its border
//! or inset drops them, so even a 20 × 4 terminal shows the query.

use std::num::NonZeroU8;

use flash_core::Editor;
use flash_core::Text;
use flash_core::picker::{PREVIEW_MIN_WIDTH, PickTarget, Picker, PickerItem, Preview};
use flash_core::theme::{Attributes, Style, UiStyles};
use unicode_segmentation::UnicodeSegmentation;

use super::{put_grapheme, put_text, text_cells, text_width};
use crate::grid::Grid;

/// Where the box's parts go.
struct Frame {
    /// The box, border included.
    x: u16,
    y: u16,
    right: u16,
    bottom: u16,
    bordered: bool,
}

impl Frame {
    /// The box in a `width` × `rows` area: inset one cell when there is
    /// room for the inset, the border and three rows inside, bordered
    /// when there is room for the border and one row inside.
    fn of(width: u16, rows: u16) -> Option<Frame> {
        if width == 0 || rows == 0 {
            return None;
        }
        let inset = u16::from(width >= 7 && rows >= 7);
        let (w, h) = (width - 2 * inset, rows - 2 * inset);
        Some(Frame {
            x: inset,
            y: inset,
            right: inset + w,
            bottom: inset + h,
            bordered: w >= 5 && h >= 3,
        })
    }

    /// The cells inside the border: x, right, top, bottom (exclusive).
    fn inner(&self) -> (u16, u16, u16, u16) {
        let b = u16::from(self.bordered);
        (self.x + b, self.right - b, self.y + b, self.bottom - b)
    }
}

/// Draws the open picker over `width` × `rows` cells (the area above the
/// status line); the query's cursor cell, if one is drawn.
pub(super) fn draw_picker(
    grid: &mut Grid,
    editor: &Editor,
    (width, rows): (u16, u16),
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let picker = editor.picker()?;
    let frame = Frame::of(width, rows)?;
    let (left, right, top, bottom) = frame.inner();
    for y in frame.y..frame.bottom {
        grid.fill(frame.x, y, frame.right, ui.popup);
    }
    let preview = picker.preview_shown() && frame.right - frame.x >= PREVIEW_MIN_WIDTH;
    // The list's columns, and the preview's separator column.
    let split = preview.then(|| left + (right - left) / 2 - 1);
    if frame.bordered {
        draw_border(grid, &frame, split, ui.popup_border);
    }
    let cursor = draw_query(grid, picker, (left, right, top), ui);
    // The rule under the query, then the rows.
    let mut body = top + 1;
    if body < bottom && frame.bordered {
        let (l, r) = ("├", "┤");
        grid.put(frame.x, body, frame.right, l, 1, ui.popup_border, false);
        for x in left..right {
            let c = if Some(x) == split { "┬" } else { "─" };
            grid.put(x, body, right, c, 1, ui.popup_border, false);
        }
        grid.put(
            frame.right - 1,
            body,
            frame.right,
            r,
            1,
            ui.popup_border,
            false,
        );
        body += 1;
    }
    let list_right = split.unwrap_or(right);
    draw_rows(grid, picker, (left, list_right, body, bottom), ui);
    if let Some(sep) = split {
        for y in body..bottom {
            grid.put(sep, y, right, "│", 1, ui.popup_border, false);
        }
        if let Some(item) = picker.item(picker.cursor()) {
            draw_preview(
                grid,
                editor,
                picker,
                item,
                (sep + 2, right, body, bottom),
                ui,
            );
        }
    }
    cursor
}

fn draw_border(grid: &mut Grid, frame: &Frame, split: Option<u16>, style: Style) {
    let (x, right) = (frame.x, frame.right);
    let last = frame.bottom - 1;
    for (y, (l, mid, r)) in [(frame.y, ("╭", "─", "╮")), (last, ("╰", "┴", "╯"))] {
        grid.put(x, y, right, l, 1, style, false);
        for bx in x + 1..right - 1 {
            // The separator meets the bottom edge (the top is the query's).
            let c = if y == last && Some(bx) == split {
                mid
            } else {
                "─"
            };
            grid.put(bx, y, right, c, 1, style, false);
        }
        grid.put(right - 1, y, right, r, 1, style, false);
    }
    for y in frame.y + 1..last {
        grid.put(x, y, right, "│", 1, style, false);
        grid.put(right - 1, y, right, "│", 1, style, false);
    }
}

/// The query row: `> ` and the input, scrolled to keep the cursor in
/// view; `matched/total` right-aligned when it fits after the input. The
/// cursor's cell.
fn draw_query(
    grid: &mut Grid,
    picker: &Picker,
    (left, right, y): (u16, u16, u16),
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let cols = usize::from(right.saturating_sub(left));
    if cols == 0 {
        return None;
    }
    let query = picker.query();
    let line = format!("> {query}");
    let at = text_width(&format!("> {}", &query[..picker.query_cursor()]));
    let skip = if at >= cols { at + 1 - cols } else { 0 };
    put_text(grid, left, y, cols as u16, &line, skip, ui.popup);
    let count = format!(
        "{}/{}{}",
        picker.matched(),
        picker.total(),
        if picker.cut() { " listing stopped" } else { "" }
    );
    // One blank cell before the border, two after the input.
    let used = text_width(&line).saturating_sub(skip);
    let cells = count.len();
    if used + 2 + cells < cols {
        let x = right - 1 - cells as u16;
        put_text(grid, x, y, cells as u16, &count, 0, ui.popup);
    }
    Some((left + (at - skip).min(cols - 1) as u16, y))
}

/// The rows from `top`, a page at a time as Helix scrolls: the page that
/// holds the cursor.
fn draw_rows(
    grid: &mut Grid,
    picker: &Picker,
    (left, right, top, bottom): (u16, u16, u16, u16),
    ui: &UiStyles,
) {
    let height = usize::from(bottom.saturating_sub(top));
    if height == 0 || right <= left {
        return;
    }
    let cursor = picker.cursor();
    let first = cursor - cursor % height;
    for (i, row) in picker.rows().iter().enumerate().skip(first).take(height) {
        let Some(item) = picker.item(i) else {
            continue;
        };
        let y = top + (i - first) as u16;
        let style = if i == cursor {
            ui.popup.patch(ui.selection)
        } else {
            ui.popup
        };
        grid.fill(left, y, right, style);
        let x = draw_label(grid, item, &row.highlights, (left, right, y), style, ui);
        // The detail, dimmed, two cells after the label.
        if !item.detail.is_empty() && x + 2 < right {
            let dim = style.patch(Style {
                attributes: Attributes::DIM,
                ..Style::default()
            });
            let first_line = item.detail.lines().next().unwrap_or("");
            put_text(grid, x + 2, y, right - x - 2, first_line, 0, dim);
        }
    }
}

/// The label from `left`, the graphemes holding a highlighted byte in
/// `ui.picker.match`; the column after it.
fn draw_label(
    grid: &mut Grid,
    item: &PickerItem,
    highlights: &[u32],
    (left, right, y): (u16, u16, u16),
    style: Style,
    ui: &UiStyles,
) -> u16 {
    let matched = style.patch(ui.picker_match);
    let mut x = left;
    for (at, g) in item.label.grapheme_indices(true) {
        let cells = text_cells(g);
        if usize::from(x) + cells > usize::from(right) {
            break;
        }
        let end = (at + g.len()) as u32;
        let i = highlights.partition_point(|&h| h < at as u32);
        let hit = highlights.get(i).is_some_and(|&h| h < end);
        if cells > 0 {
            put_grapheme(
                grid,
                x,
                y,
                right,
                g,
                cells,
                if hit { matched } else { style },
            );
        }
        x += cells as u16;
    }
    x
}

/// The preview of `item` in the cells `left..right` × `top..bottom`: an
/// open document's or a read file's lines, its target line centered
/// (kept from scrolling above the first line), or a read file's
/// placeholder (`<Binary file>` and the rest) in the middle. A file not
/// read yet shows nothing.
fn draw_preview(
    grid: &mut Grid,
    editor: &Editor,
    picker: &Picker,
    item: &PickerItem,
    (left, right, top, bottom): (u16, u16, u16, u16),
    ui: &UiStyles,
) {
    let height = usize::from(bottom.saturating_sub(top));
    if height == 0 || right <= left {
        return;
    }
    let (text, line) = match preview_of(editor, picker, &item.target) {
        Some(Shown::Lines(text, at)) => (text, at),
        Some(Shown::Placeholder(alt)) => {
            let cells = text_width(alt).min(usize::from(right - left)) as u16;
            let x = left + (right - left - cells) / 2;
            put_text(grid, x, top + (bottom - top) / 2, cells, alt, 0, ui.popup);
            return;
        }
        None => return,
    };
    let first = line.saturating_sub(height / 2);
    let tab = usize::from(Editor::DEFAULT_TAB_WIDTH.get());
    for (i, n) in (first..text.line_count()).take(height).enumerate() {
        let Ok(content) = text.line(n) else {
            break;
        };
        let shown = expand_tabs(&content.to_string(), tab);
        put_text(
            grid,
            left,
            top + i as u16,
            right - left,
            &shown,
            0,
            ui.popup,
        );
    }
}

/// What a preview shows.
enum Shown<'a> {
    /// Text, and the line to center.
    Lines(&'a Text, usize),
    Placeholder(&'static str),
}

/// What `target` previews: an open document at its place, or the read
/// file (at its line, for a place in a file not open).
fn preview_of<'a>(
    editor: &'a Editor,
    picker: &'a Picker,
    target: &PickTarget,
) -> Option<Shown<'a>> {
    let in_doc = |doc, at: usize| {
        let text = editor.document(doc)?.text();
        let line = text.line_of_offset(at.min(text.byte_len())).unwrap_or(0);
        Some(Shown::Lines(text, line))
    };
    let in_file = |path: &std::path::Path, line: usize| match picker.preview_of(path)? {
        Preview::Text(text) => Some(Shown::Lines(text, line)),
        other => other.placeholder().map(Shown::Placeholder),
    };
    match target {
        PickTarget::Document(doc) => {
            // Where the focused view (else any view) has its cursor.
            let views = editor.views().filter(|(_, v)| v.doc() == *doc);
            let view = editor
                .focus()
                .filter(|&f| editor.view(f).is_some_and(|v| v.doc() == *doc))
                .or_else(|| views.map(|(id, _)| id).next());
            let at = view
                .and_then(|v| editor.selection(v))
                .map_or(0, |s| s.primary().head());
            in_doc(*doc, at)
        }
        PickTarget::Jump { doc, selection, .. } => in_doc(*doc, selection.primary().head()),
        PickTarget::Place {
            open: Some((doc, _)),
            range,
            ..
        } => in_doc(*doc, range.start),
        PickTarget::Place {
            path,
            open: None,
            line_col,
            ..
        } => in_file(
            path,
            line_col.map_or(0, |lc| lc.line.saturating_sub(1) as usize),
        ),
        PickTarget::Path(path) => in_file(path, 0),
        PickTarget::Command(_) => None,
    }
}

/// `s` with each tab replaced by spaces to the next multiple of `tab`
/// cells.
fn expand_tabs(s: &str, tab: usize) -> String {
    if !s.contains('\t') {
        return s.to_owned();
    }
    let tab = NonZeroU8::new(tab.min(255) as u8).map_or(4, |t| usize::from(t.get()));
    let mut out = String::with_capacity(s.len());
    let mut column = 0;
    for g in s.graphemes(true) {
        if g == "\t" {
            let n = tab - column % tab;
            out.extend(std::iter::repeat_n(' ', n));
            column += n;
        } else {
            out.push_str(g);
            column += text_cells(g);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_expand_to_the_next_stop() {
        assert_eq!(expand_tabs("a\tb", 4), "a   b");
        assert_eq!(expand_tabs("\t\tx", 2), "    x");
        assert_eq!(expand_tabs("plain", 4), "plain");
    }

    #[test]
    fn frames_drop_the_inset_then_the_border() {
        let f = Frame::of(80, 23).unwrap();
        assert_eq!(
            (f.x, f.y, f.right, f.bottom, f.bordered),
            (1, 1, 79, 22, true)
        );
        let f = Frame::of(20, 3).unwrap();
        assert_eq!(
            (f.x, f.y, f.right, f.bottom, f.bordered),
            (0, 0, 20, 3, true)
        );
        let f = Frame::of(20, 2).unwrap();
        assert!(!f.bordered);
        assert!(Frame::of(1, 0).is_none());
    }
}
