//! The open picker (look): a box over the views, inset one cell from the
//! area above the status line, drawn in the popup's styles, the picker's
//! name in its top border. Its first row is the query (`> ` then the input)
//! with `matched/total` right-aligned and dimmed, then a rule, then the
//! rows: the current one marked `▸` and in `ui.selection`, the characters
//! matching the query in `ui.picker.match`, a note (`No matches`,
//! `Searching…`) when there are none, and a scroll thumb on the list's
//! right edge when they take more than a page. At 72 columns and wider (and
//! unless `C-t` hid it) the right half previews the current item under its
//! name: an open document's text, with the target line centered and
//! highlighted for an item that names a line (a jump, a place, a language
//! server location), or all of a symbol's lines (a function's body, `space
//! s`). A box too small for its border or inset drops them, so even a 20 ×
//! 4 terminal shows the query.

use flash_core::Text;
use flash_core::picker::{PickTarget, Picker, PickerFrame, PickerItem, Preview};
use flash_core::syntax::SyntaxSpan;
use flash_core::theme::{Style, UiStyles};
use flash_core::{Direction, Editor, PickerCount};
use unicode_segmentation::UnicodeSegmentation;

use super::cells::{BOLD, DIM, put_grapheme, put_text, text_cells, text_width};
use crate::grid::Grid;

/// The query row's look: the prefix (a plugin's `prompt`), where the
/// count goes, the prefix's style; the rows' marker.
struct Look<'a> {
    prompt: &'a str,
    count: PickerCount,
    label: Style,
    marker: &'a str,
}

/// A minibuffer preview replaces every row, including the status line.
pub(super) fn full_preview<'a>(picker: &'a Picker, frame: &PickerFrame) -> Option<&'a PickerItem> {
    if frame.minibuffer && picker.preview_shown() && frame.has_preview_room() {
        picker.item(picker.cursor())
    } else {
        None
    }
}

/// Draws the open picker in the look a
/// plugin set ([`Editor::picker_appearance`]): a box over the views, or
/// minibuffer rows at the bottom; the query's cursor cell, if one is
/// drawn.
pub(super) fn draw_picker(
    grid: &mut Grid,
    editor: &Editor,
    frame: PickerFrame,
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let picker = editor.picker()?;
    let appearance = editor.picker_appearance();
    let look = Look {
        prompt: appearance.map_or("> ", |a| a.prompt_for(editor.picker_title())),
        count: appearance.map_or(PickerCount::Right, |a| a.count()),
        label: if frame.minibuffer {
            ui.prompt_label
        } else {
            ui.popup.patch(ui.picker_match)
        },
        marker: appearance.map_or("▸", |a| a.marker()),
    };
    if frame.minibuffer {
        return draw_minibuffer(grid, editor, picker, &frame, &look, ui);
    }
    let (left, right, top, bottom) = frame.inner();
    for y in frame.y..frame.bottom {
        grid.fill(frame.x, y, frame.right, ui.popup);
    }
    let preview = picker.preview_shown() && frame.has_preview_room();
    // The list's columns, and the preview's separator column.
    let split = preview.then(|| left + (right - left) / 2 - 1);
    if frame.bordered {
        draw_border(grid, &frame, split, ui.popup_border);
        let title = ui.popup.patch(BOLD);
        draw_title(
            grid,
            frame.x + 1,
            frame.right - 1,
            frame.y,
            editor.picker_title(),
            title,
            ui,
        );
    }
    let cursor = draw_query(grid, picker, (left, right, top), &look, ui);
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
        // Section captions live in the divider so they never cost a result row.
        draw_title(
            grid,
            left,
            split.unwrap_or(right),
            body,
            "RESULTS",
            ui.popup.patch(DIM),
            ui,
        );
        // The previewed item's name on the rule, over the preview.
        if let Some((sep, item)) = split.zip(picker.item(picker.cursor())) {
            let name = preview_title(editor, item);
            draw_title(grid, sep + 1, right, body, &name, ui.popup, ui);
        }
        body += 1;
    }
    let list_right = split.unwrap_or(right);
    draw_rows(
        grid,
        picker,
        (left, list_right, body, bottom),
        look.marker,
        ui,
    );
    if let Some(sep) = split {
        for y in body..bottom {
            grid.put(sep, y, right, "│", 1, ui.popup_border, false);
        }
    }
    // The scroll thumb on the list's right edge: the separator, else the
    // border.
    let edge = split.or(frame.bordered.then(|| frame.right - 1));
    if let Some(edge) = edge {
        draw_thumb(grid, picker, edge, (body, bottom), ui);
    }
    if let Some(sep) = split
        && let Some(item) = picker.item(picker.cursor())
    {
        draw_preview(
            grid,
            editor,
            picker,
            item,
            (sep + 2, right, body, bottom),
            ui,
        );
    }
    cursor
}

/// The minibuffer: the query on the frame's first row and the list under
/// it, both in the prompt's style, the current row in
/// `ui.minibuffer.selected`; the preview (when there is room) over the
/// rows above the status line, as a window showing the item, and the
/// status line naming it.
fn draw_minibuffer(
    grid: &mut Grid,
    editor: &Editor,
    picker: &Picker,
    frame: &PickerFrame,
    look: &Look<'_>,
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let (left, right) = (frame.x, frame.right);
    if let Some(item) = full_preview(picker, frame) {
        let rows = frame.preview_rows();
        for y in 0..rows {
            grid.fill(left, y, right, ui.text);
        }
        let mut window = *ui;
        window.popup = ui.text;
        draw_preview(grid, editor, picker, item, (left, right, 0, rows), &window);
        let name = preview_title(editor, item);
        grid.fill(left, rows, right, ui.statusline);
        let cells = text_width(&name).min(usize::from(right - left).saturating_sub(2)) as u16;
        put_text(
            grid,
            left + 1,
            rows,
            cells,
            &name,
            0,
            ui.statusline.patch(BOLD),
        );
    }
    let mut mini = *ui;
    mini.popup = ui.prompt;
    mini.selection = ui.minibuffer_selected;
    for y in frame.y..frame.bottom {
        grid.fill(left, y, right, mini.popup);
    }
    let cursor = draw_query(grid, picker, (left, right, frame.y), look, &mini);
    draw_rows(
        grid,
        picker,
        (left, right, frame.y + 1, frame.bottom),
        look.marker,
        &mini,
    );
    cursor
}

/// `─ name ` on a border row from `x`, within `x..right` (dropped if it
/// does not fit with a cell to spare): the name in `style`, the leading
/// rule and spaces in the border's style.
fn draw_title(
    grid: &mut Grid,
    x: u16,
    right: u16,
    y: u16,
    name: &str,
    style: Style,
    ui: &UiStyles,
) {
    let room = usize::from(right.saturating_sub(x));
    let cells = text_width(name);
    if name.is_empty() || cells + 4 > room {
        return;
    }
    put_text(grid, x, y, 2, "─ ", 0, ui.popup_border);
    put_text(grid, x + 2, y, cells as u16, name, 0, style);
    put_text(grid, x + 2 + cells as u16, y, 1, " ", 0, ui.popup_border);
}

/// The preview's name: the target's path (relative to Flash's working
/// directory when under it), else its document's name, else the label.
pub fn preview_title(editor: &Editor, item: &PickerItem) -> String {
    let doc = match &item.target {
        PickTarget::Document(doc) | PickTarget::Jump { doc, .. } => Some(*doc),
        PickTarget::Place {
            open: Some((doc, _)),
            ..
        } => Some(*doc),
        _ => None,
    };
    let path = match &item.target {
        PickTarget::Place { path, .. } | PickTarget::Path(path) => Some(path.as_path()),
        PickTarget::Lsp(l, _) => Some(l.path.as_path()),
        _ => None,
    };
    let path = path.or_else(|| editor.document(doc?)?.path());
    if let Some(path) = path {
        return super::display_path(editor, path).display().to_string();
    }
    doc.and_then(|d| editor.document(d)?.name().map(str::to_owned))
        .unwrap_or_else(|| item.label.clone())
}

/// The list's scroll thumb on column `x`, rows `top..bottom`, when the
/// rows take more than one page: its length the page's share of them,
/// its place the page's among the pages (the list scrolls a page at a
/// time).
fn draw_thumb(grid: &mut Grid, picker: &Picker, x: u16, (top, bottom): (u16, u16), ui: &UiStyles) {
    let height = usize::from(bottom.saturating_sub(top));
    let rows = picker.rows().len();
    if height == 0 || rows <= height {
        return;
    }
    // The first page at the top, the last at the bottom.
    let pages = rows.div_ceil(height);
    let page = (picker.cursor() / height).min(pages - 1);
    let length = (height * height / rows).clamp(1, height);
    let at = page * (height - length) / (pages - 1);
    for y in top + at as u16..top + (at + length) as u16 {
        grid.put(x, y, x + 1, "┃", 1, ui.popup, false);
    }
}

fn draw_border(grid: &mut Grid, frame: &PickerFrame, split: Option<u16>, style: Style) {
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

/// The query row: the prefix (`> `) and the input, scrolled to keep the
/// cursor in view; `matched/total` right-aligned when it fits after the
/// input, or before the prefix (`look.count`). The cursor's cell.
fn draw_query(
    grid: &mut Grid,
    picker: &Picker,
    (left, right, y): (u16, u16, u16),
    look: &Look<'_>,
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let cols = usize::from(right.saturating_sub(left));
    if cols == 0 {
        return None;
    }
    let query = picker.query();
    let count = format!(
        "{}/{}{}",
        picker.matched(),
        picker.total(),
        if picker.cut() { " listing stopped" } else { "" }
    );
    let lead = if look.count == PickerCount::Left {
        format!("{count:<7} ")
    } else {
        String::new()
    };
    let prefix = look.prompt;
    let line = format!("{lead}{prefix}{query}");
    let at = text_width(&lead) + text_width(prefix) + text_width(&query[..picker.query_cursor()]);
    let skip = if at >= cols { at + 1 - cols } else { 0 };
    put_text(grid, left, y, cols as u16, &line, skip, ui.popup);
    // The count before the prefix dimmed, the prefix in its accent,
    // while they are in view.
    if skip == 0 {
        let lw = text_width(&lead);
        put_text(
            grid,
            left,
            y,
            lw.min(cols) as u16,
            &lead,
            0,
            ui.popup.patch(DIM),
        );
        let label = prefix.trim_end();
        let room = cols.saturating_sub(lw);
        let pw = text_width(label).min(room) as u16;
        put_text(
            grid,
            left + lw.min(cols) as u16,
            y,
            pw,
            label,
            0,
            look.label,
        );
    }
    if look.count == PickerCount::Right {
        // One blank cell before the border, two after the input.
        let used = text_width(&line).saturating_sub(skip);
        let cells = count.len();
        if used + 2 + cells < cols {
            let x = right - 1 - cells as u16;
            put_text(grid, x, y, cells as u16, &count, 0, ui.popup.patch(DIM));
        }
    }
    Some((left + (at - skip).min(cols - 1) as u16, y))
}

/// The rows from `top`, a page at a time as Helix scrolls: the page that
/// holds the cursor; the picker's empty note centered instead when there
/// are none.
fn draw_rows(
    grid: &mut Grid,
    picker: &Picker,
    (left, right, top, bottom): (u16, u16, u16, u16),
    marker: &str,
    ui: &UiStyles,
) {
    // Cells before a row's label: the current row's marker and a space
    // (none without a marker: the row's highlight marks it).
    let height = usize::from(bottom.saturating_sub(top));
    if height == 0 || right <= left {
        return;
    }
    let width = right - left;
    let mut marker_width = 0;
    for g in marker.graphemes(true) {
        marker_width += text_cells(g);
        if marker_width >= usize::from(width) {
            break;
        }
    }
    let marker_width = marker_width.min(usize::from(width)) as u16;
    let indent = marker_width
        .saturating_add(u16::from(!marker.is_empty()))
        .min(width);
    if let Some(note) = picker.empty_note() {
        let cells = text_width(note).min(usize::from(right - left)) as u16;
        let x = left + (right - left - cells) / 2;
        let y = top + (bottom - top - 1) / 2;
        put_text(grid, x, y, cells, note, 0, ui.popup.patch(DIM));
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
        // The current row is marked in the match accent.
        if i == cursor && marker_width > 0 {
            put_text(
                grid,
                left,
                y,
                marker_width,
                marker,
                0,
                style.patch(ui.picker_match),
            );
        }
        let label_x = left + indent;
        let x = draw_label(grid, item, &row.highlights, (label_x, right, y), style, ui);
        // The detail, dimmed, two cells after the label.
        if !item.detail.is_empty() && x.saturating_add(2) < right {
            let dim = style.patch(DIM);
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
/// open document's or a read file's lines, its target lines centered if
/// they fit, else shown from the first (kept from scrolling above the
/// document's first line), or a read file's placeholder (`<Binary file>`
/// and the rest) in the middle. A file not read yet shows nothing.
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
    let (text, lines, tab, doc, own) = match preview_of(editor, picker, &item.target) {
        Some(Shown::Lines {
            text,
            lines,
            tab,
            doc,
            spans,
        }) => (text, lines, usize::from(tab.get()), doc, spans),
        Some(Shown::Placeholder(alt)) => {
            let cells = text_width(alt).min(usize::from(right - left)) as u16;
            let x = left + (right - left - cells) / 2;
            put_text(grid, x, top + (bottom - top) / 2, cells, alt, 0, ui.popup);
            return;
        }
        None => return,
    };
    // Centered if they fit (one line: half a preview above it), else
    // from the first.
    let span = lines.end() - lines.start() + 1;
    let first = lines
        .start()
        .saturating_sub((height + 1).saturating_sub(span) / 2);
    // An item that names a line highlights it (not a buffer or a file).
    let highlight = matches!(
        item.target,
        PickTarget::Jump { .. } | PickTarget::Place { .. } | PickTarget::Lsp(..)
    );
    let cells = usize::from(right - left);
    for (i, n) in (first..text.line_count()).take(height).enumerate() {
        let y = top + i as u16;
        let lit = highlight && lines.contains(&n);
        let style = if lit {
            let style = ui.popup.patch(ui.selection);
            grid.fill(left, y, right, style);
            style
        } else {
            ui.popup
        };
        if let Ok(range) = text.line_range(n) {
            let spans = match doc {
                Some(d) => d.syntax_spans(range),
                None => spans_in(own, range),
            };
            let mut i = 0;
            visit_line(text, n, cells, tab, |at, col, g, width| {
                while i < spans.len() && spans[i].end <= at {
                    i += 1;
                }
                let mut ink = spans
                    .get(i)
                    .filter(|s| s.start <= at)
                    .map_or(style, |s| style.patch(editor.scope_style(s.scope)));
                if lit {
                    ink.bg = style.bg;
                }
                let x = left + col as u16;
                if g == "\t" {
                    grid.fill(x, y, x.saturating_add(width as u16).min(right), ink);
                } else if width <= cells - col && width > 0 {
                    put_grapheme(grid, x, y, right, g, width, ink);
                }
            });
        }
    }
}

/// The spans of sorted, disjoint `list` that overlap `range`.
fn spans_in(list: &[SyntaxSpan], range: std::ops::Range<usize>) -> &[SyntaxSpan] {
    let lo = list.partition_point(|s| s.end <= range.start);
    let hi = lo + list[lo..].partition_point(|s| s.start < range.end);
    &list[lo..hi]
}

/// What a preview shows.
enum Shown<'a> {
    /// Text, and the lines to center (the target's: one, or a symbol's
    /// all); its highlights are the document's, or `spans` (a file not
    /// open, a plugin item's text).
    Lines {
        text: &'a Text,
        doc: Option<&'a flash_core::Document>,
        spans: &'a [SyntaxSpan],
        lines: std::ops::RangeInclusive<usize>,
        tab: std::num::NonZeroU8,
    },
    Placeholder(&'static str),
}

/// What `target` (the current row's) previews: an open document at its
/// place ([`Editor::picker_preview_place`], as accepting finds it), or the
/// read file (at its line, for a place in a file not open).
fn preview_of<'a>(
    editor: &'a Editor,
    picker: &'a Picker,
    target: &PickTarget,
) -> Option<Shown<'a>> {
    if let Some((doc, span, view)) = editor.picker_preview_place() {
        let document = editor.document(doc)?;
        let text = document.text();
        let line = text.line_of_offset(span.start).unwrap_or(0);
        // The line of the span's last byte: an end at a line's start does
        // not take that line.
        let last = match span.end.checked_sub(1) {
            Some(end) if !span.is_empty() => text.line_of_offset(end).unwrap_or(line),
            _ => line,
        };
        let tab = match editor
            .options()
            .get(flash_core::OptionId::TAB_WIDTH, view, Some(doc))
        {
            Some(flash_core::OptionValue::Int(n)) => {
                u8::try_from(n).ok().and_then(std::num::NonZeroU8::new)
            }
            _ => None,
        }
        .unwrap_or_else(|| editor.tab_width());
        return Some(Shown::Lines {
            text,
            doc: Some(document),
            spans: &[],
            lines: line..=last.max(line),
            tab,
        });
    }
    // A plugin's item: its own text.
    if let Some(text) = editor.picker_preview_text() {
        return Some(Shown::Lines {
            text,
            doc: None,
            spans: editor.picker_preview_text_spans(),
            lines: 0..=0,
            tab: editor.tab_width(),
        });
    }
    let in_file = |path: &std::path::Path, lines| match picker.preview_of(path)? {
        Preview::Text(text) => Some(Shown::Lines {
            text,
            doc: None,
            spans: picker.preview_spans(path),
            lines,
            tab: editor.tab_width(),
        }),
        other => other.placeholder().map(Shown::Placeholder),
    };
    match target {
        PickTarget::Place {
            path,
            open: None,
            line_col,
            ..
        } => {
            let line = line_col.map_or(0, |lc| lc.line.saturating_sub(1) as usize);
            in_file(path, line..=line)
        }
        PickTarget::Path(path) => in_file(path, 0..=0),
        PickTarget::Lsp(l, extent) => in_file(&l.path, lsp_lines(l, extent.as_deref())),
        _ => None,
    }
}

/// The lines a language server place previews in a file not open: a
/// symbol's whole extent (but not a line its range only ends at the
/// start of), else the place's own line.
fn lsp_lines(
    l: &flash_core::lsp::Location,
    extent: Option<&flash_core::lsp::Location>,
) -> std::ops::RangeInclusive<usize> {
    let Some(e) = extent else {
        return l.line as usize..=l.line as usize;
    };
    let last = e.end.map_or(e.line, |end| {
        if end.character == 0 && end.line > e.line {
            end.line - 1
        } else {
            end.line
        }
    });
    e.line as usize..=last.max(e.line) as usize
}

/// The first `cells` columns of `text`'s line `n`, tabs expanded to the
/// next multiple of `tab`: read grapheme by grapheme from the line's
/// start, stopping once the columns are filled, so a megabyte line costs
/// what is shown. `None` past the last line.
fn visit_line(
    text: &Text,
    n: usize,
    cells: usize,
    tab: usize,
    mut draw: impl FnMut(usize, usize, &str, usize),
) -> Option<()> {
    let range = text.line_range(n).ok()?;
    let tab = tab.clamp(1, 255);
    let (mut at, mut column) = (range.start, 0);
    let graphemes = text.graphemes(range.start, Direction::Forward).ok()?;
    for g in graphemes {
        if at >= range.end || column >= cells {
            break;
        }
        let width = if g == "\t" {
            tab - column % tab
        } else {
            text_cells(&g)
        };
        draw(at, column, &g, width);
        column += width;
        at += g.len();
    }
    Some(())
}

#[cfg(test)]
fn visible_line(text: &Text, n: usize, cells: usize, tab: usize) -> Option<String> {
    let mut out = String::new();
    visit_line(text, n, cells, tab, |_, _, g, width| {
        if g == "\t" {
            out.extend(std::iter::repeat_n(' ', width));
        } else {
            out.push_str(g);
        }
    })?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_expand_to_the_next_stop() {
        let text = Text::from("a\tb\n\t\tx\nplain");
        assert_eq!(visible_line(&text, 0, 80, 4).unwrap(), "a   b");
        assert_eq!(visible_line(&text, 1, 80, 2).unwrap(), "    x");
        assert_eq!(visible_line(&text, 2, 80, 4).unwrap(), "plain");
        assert!(visible_line(&text, 3, 80, 4).is_none());
    }

    /// Regression: an 8 MiB line of tabs held a query's redraw for 1.7 s in
    /// a debug build; only the shown columns are read now.
    #[test]
    fn a_huge_line_costs_only_its_visible_columns() {
        let line = "x\t".repeat(4 << 20);
        let text = Text::from(format!("{line}\nnext\n"));
        let start = std::time::Instant::now();
        let shown = visible_line(&text, 0, 37, 4).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_millis(50));
        assert!(shown.starts_with("x   x   "));
        assert!(text_width(&shown) <= 37 + 3, "{shown:?}");
        assert_eq!(visible_line(&text, 1, 37, 4).unwrap(), "next");
    }

    #[test]
    fn frames_drop_the_inset_then_the_border() {
        let f = PickerFrame::of(80, 23).unwrap();
        assert_eq!(
            (f.x, f.y, f.right, f.bottom, f.bordered),
            (1, 1, 79, 22, true)
        );
        let f = PickerFrame::of(20, 3).unwrap();
        assert_eq!(
            (f.x, f.y, f.right, f.bottom, f.bordered),
            (0, 0, 20, 3, true)
        );
        let f = PickerFrame::of(20, 2).unwrap();
        assert!(!f.bordered);
        assert!(PickerFrame::of(1, 0).is_none());
    }
}
