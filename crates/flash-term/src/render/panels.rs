//! Plugin panels (floats, docks and full-screen ones) and terminal screens.

use flash_core::theme::UiStyles;
use flash_core::{Editor, Rect};

use super::Scratch;
use super::cells::{put_grapheme, put_text, text_width};
use super::view::draw_pane;
use crate::grid::Grid;

/// A terminal's screen in `rect`: top-left aligned, clipped, the rest
/// blank, each cell's colors over `ui.text` (its default colors are the
/// text's). Returns where its cursor is, if shown and inside `rect`.
pub(super) fn draw_terminal(
    grid: &mut Grid,
    screen: &flash_core::term::TermScreen,
    rect: Rect,
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let right = rect.x + rect.width;
    for y in 0..rect.height {
        let row = rect.y + y;
        grid.fill(rect.x, row, right, ui.text);
        if y >= screen.rows {
            continue;
        }
        let mut x = 0;
        while x < screen.cols.min(rect.width) {
            let Some(cell) = screen.cell(x, y) else {
                break;
            };
            let cells = if cell.wide { 2 } else { 1 };
            let style = ui.text.patch(cell.style);
            if cell.symbol.is_empty() || cell.symbol == " " {
                grid.fill(rect.x + x, row, (rect.x + x + cells).min(right), style);
            } else if x + cells <= rect.width {
                put_grapheme(
                    grid,
                    rect.x + x,
                    row,
                    right,
                    &cell.symbol,
                    usize::from(cells),
                    style,
                );
            } else {
                // A wide cell cut by the pane's edge.
                grid.fill(rect.x + x, row, right, style);
            }
            x += cells;
        }
    }
    let (cx, cy) = screen.cursor?;
    (cx < rect.width && cy < rect.height).then_some((rect.x + cx, rect.y + cy))
}

/// The panels: each dock's title row, border and hairlines around its
/// panes; each float's frame (cleared to `ui.popup`), title and header
/// in its top border, footer in its bottom one, hairlines with their
/// junctions, then its panes. Returns where the focused pane's cursor is,
/// if a pane has the focus.
pub(super) fn draw_panels(
    grid: &mut Grid,
    scratch: &mut Scratch,
    editor: &Editor,
    use_layout: bool,
    ui: &UiStyles,
    height: u16,
) -> Option<(u16, u16)> {
    let focus = editor.focus();
    let mut cursor = None;
    let rows = height.saturating_sub(editor.bottom_rows());
    for panel in editor.panels() {
        let Some(frame) = panel.frame else {
            continue;
        };
        if frame.y >= rows {
            continue;
        }
        let border = ui.panel_border;
        let right = frame.x + frame.width;
        let bottom = (frame.y + frame.height).min(rows);
        match panel.kind {
            flash_core::PanelKind::Dock { side, .. } => {
                // The title row across the dock; a side dock's border
                // column faces the tiles.
                for x in frame.x..right {
                    grid.put(x, frame.y, right, "─", 1, border, false);
                }
                rail(grid, frame.x, frame.y, right, panel.title, panel.header, ui);
                let column = match side {
                    flash_core::DockSide::Left => Some(right - 1),
                    flash_core::DockSide::Right => Some(frame.x),
                    flash_core::DockSide::Bottom => None,
                };
                if let Some(cx) = column {
                    for y in frame.y + 1..bottom {
                        grid.put(cx, y, cx + 1, "│", 1, border, false);
                    }
                }
                for &hx in panel.hairlines {
                    for y in frame.y + 1..bottom {
                        grid.put(hx, y, hx + 1, "│", 1, border, false);
                    }
                }
            }
            flash_core::PanelKind::Full { .. } => {
                // No frame: the text's background, the title and header
                // on the first row, the footer on the last, hairlines
                // between the panes.
                for y in frame.y..bottom {
                    grid.fill(frame.x, y, right, ui.text);
                }
                let last = frame.y + frame.height - 1;
                let mut x = frame.x + 1;
                for (text, style) in [
                    (panel.title, ui.panel_title),
                    (panel.header, ui.panel_border),
                ] {
                    let room = usize::from(right.saturating_sub(x));
                    let cells = text_width(text).min(room) as u16;
                    if cells > 0 {
                        put_text(grid, x, frame.y, cells, text, 0, style);
                        x = x.saturating_add(cells + 2);
                    }
                }
                for &hx in panel.hairlines {
                    for y in frame.y + 1..last.min(rows) {
                        grid.put(hx, y, hx + 1, "│", 1, border, false);
                    }
                }
                if last < rows && !panel.footer.is_empty() {
                    let room = usize::from(frame.width.saturating_sub(2));
                    let cells = text_width(panel.footer).min(room) as u16;
                    put_text(
                        grid,
                        frame.x + 1,
                        last,
                        cells,
                        panel.footer,
                        0,
                        ui.panel_footer,
                    );
                }
            }
            flash_core::PanelKind::Float { .. } => {
                for y in frame.y..bottom {
                    grid.fill(frame.x, y, right, ui.popup);
                }
                let last = frame.y + frame.height - 1;
                for x in frame.x + 1..right - 1 {
                    grid.put(x, frame.y, right, "─", 1, border, false);
                    if last < rows {
                        grid.put(x, last, right, "─", 1, border, false);
                    }
                }
                grid.put(frame.x, frame.y, right, "╭", 1, border, false);
                grid.put(right - 1, frame.y, right, "╮", 1, border, false);
                for y in frame.y + 1..last.min(rows) {
                    grid.put(frame.x, y, right, "│", 1, border, false);
                    grid.put(right - 1, y, right, "│", 1, border, false);
                }
                if last < rows {
                    grid.put(frame.x, last, right, "╰", 1, border, false);
                    grid.put(right - 1, last, right, "╯", 1, border, false);
                }
                for &hx in panel.hairlines {
                    grid.put(hx, frame.y, hx + 1, "┬", 1, border, false);
                    for y in frame.y + 1..last.min(rows) {
                        grid.put(hx, y, hx + 1, "│", 1, border, false);
                    }
                    if last < rows {
                        grid.put(hx, last, hx + 1, "┴", 1, border, false);
                    }
                }
                rail(
                    grid,
                    frame.x + 1,
                    frame.y,
                    right - 1,
                    panel.title,
                    panel.header,
                    ui,
                );
                if last < rows && !panel.footer.is_empty() {
                    let cells =
                        text_width(panel.footer).min(usize::from(frame.width.saturating_sub(6)));
                    if cells > 0 {
                        put_text(grid, frame.x + 2, last, 1, " ", 0, border);
                        put_text(
                            grid,
                            frame.x + 3,
                            last,
                            cells as u16,
                            panel.footer,
                            0,
                            ui.panel_footer,
                        );
                        put_text(grid, frame.x + 3 + cells as u16, last, 1, " ", 0, border);
                    }
                }
            }
        }
        for &(id, rect) in panel.panes {
            let Some(rect) = rect else {
                continue;
            };
            let rect = Rect {
                height: rect.height.min(rows.saturating_sub(rect.y)),
                ..rect
            };
            let at = draw_pane(grid, scratch, editor, id, rect, use_layout, ui);
            if focus == Some(id) {
                cursor = at;
            }
        }
    }
    cursor
}

/// `─ title ─ header ` from `x` in row `y`, clipped before `right`: the
/// title in `ui.panel.title`, the header in the border's style.
fn rail(grid: &mut Grid, x: u16, y: u16, right: u16, title: &str, header: &str, ui: &UiStyles) {
    let room = usize::from(right.saturating_sub(x));
    let mut at = x;
    let mut put = |grid: &mut Grid, s: &str, style| {
        let left = usize::from(right.saturating_sub(at)).min(room);
        let cells = text_width(s).min(left);
        if cells > 0 {
            put_text(grid, at, y, cells as u16, s, 0, style);
            at += cells as u16;
        }
    };
    if !title.is_empty() {
        put(grid, "─ ", ui.panel_border);
        put(grid, title, ui.panel_title);
        put(grid, " ", ui.panel_border);
    }
    if !header.is_empty() {
        put(grid, "─ ", ui.panel_border);
        put(grid, header, ui.panel_border);
        put(grid, " ", ui.panel_border);
    }
}
