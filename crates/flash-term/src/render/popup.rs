//! The popup at the cursor: hover text, and the completion list with its
//! details.

use flash_core::Editor;
use flash_core::lsp::{CompletionItem, completion_kind_name, completion_kind_scope};
use flash_core::theme::{Attributes, Color, Style, UiStyles};

use super::borders::border_chars;
use super::cells::{put_text, text_width};
use crate::grid::Grid;

/// Most rows and text columns the popup takes.
const POPUP_ROWS: usize = 10;

const POPUP_COLUMNS: usize = 80;

/// Draws [`Editor::popup`] (hover text, or the completion list with its
/// selected item kept in view) in a box of `ui.popup` cells with a rounded
/// `ui.popup.border` border, inside the `width` × `rows` text area: below
/// the cursor's row if it fits there, else on the side with more room;
/// left-aligned with the cursor, moved left to stay on screen. Without
/// room for a border and one line (three rows on neither side, or fewer
/// than five columns), the box is drawn without one. O(popup lines).
pub(super) fn draw_popup(
    grid: &mut Grid,
    editor: &Editor,
    (cx, cy): (u16, u16),
    (width, rows): (u16, u16),
    ui: &UiStyles,
) {
    let Some(popup) = editor.popup() else {
        return;
    };
    if let Some((items, selected)) = popup.completion_items() {
        draw_completion_popup(grid, editor, items, selected, (cx, cy), (width, rows), ui);
        return;
    }
    let lines = popup.lines();
    if lines.is_empty() || width < 3 || cy >= rows {
        return;
    }
    let below = usize::from(rows - cy - 1);
    let above = usize::from(cy);
    let popup_box = border_chars(editor.popup_border());
    let bordered = popup_box.is_some() && width >= 5 && below.max(above) >= 3;
    // Rows and columns the frame takes: the border, and a space each side.
    let (frame_rows, pad) = if bordered { (2, 2) } else { (0, 1) };
    let want = lines.len().min(POPUP_ROWS) + frame_rows;
    let (top, height) = if below >= want || below >= above {
        (cy + 1, want.min(below))
    } else {
        let height = want.min(above);
        (cy - height as u16, height)
    };
    if height <= frame_rows {
        return;
    }
    let shown = height - frame_rows;
    let inner = lines
        .iter()
        .map(|l| text_width(l))
        .max()
        .unwrap_or(0)
        .clamp(1, POPUP_COLUMNS);
    let w = (inner + 2 * pad).min(usize::from(width)) as u16;
    let x = cx.min(width - w);
    let right = x + w;
    let selected = popup.selected();
    let first = selected.map_or(0, |s| s.saturating_sub(shown - 1));
    let body = if bordered { top + 1 } else { top };
    for (i, line) in lines.iter().skip(first).take(shown).enumerate() {
        let y = body + i as u16;
        let style = if selected == Some(first + i) {
            ui.popup_selected
        } else {
            ui.popup
        };
        let (left, end) = if bordered {
            (x + 1, right - 1)
        } else {
            (x, right)
        };
        grid.fill(left, y, end, style);
        put_text(grid, x + pad as u16, y, w - 2 * pad as u16, line, 0, style);
        if bordered && let Some(b) = popup_box {
            grid.put(x, y, right, b.v, 1, ui.popup_border, false);
            grid.put(right - 1, y, right, b.v, 1, ui.popup_border, false);
        }
    }
    if bordered && let Some(b) = popup_box {
        let bottom = top + height as u16 - 1;
        for (y, (l, r)) in [(top, (b.tl, b.tr)), (bottom, (b.bl, b.br))] {
            grid.put(x, y, right, l, 1, ui.popup_border, false);
            for bx in x + 1..right - 1 {
                grid.put(bx, y, right, b.h, 1, ui.popup_border, false);
            }
            grid.put(right - 1, y, right, r, 1, ui.popup_border, false);
        }
    }
}

/// The secondary hint shown beside a completion item's kind (e.g., an
/// auto-import path or type signature).
fn completion_info(item: &CompletionItem) -> Option<&str> {
    item.label_detail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.label_description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            item.detail
                .as_deref()
                .and_then(|d| d.lines().next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

/// Draws a Helix-style completion popup with aligned columns:
/// `<label>  <kind>  <detail/import>` when kind or detail metadata is present,
/// falling back to a compact `<label>` box when items carry only labels.
fn draw_completion_popup(
    grid: &mut Grid,
    editor: &Editor,
    items: &[CompletionItem],
    selected: usize,
    (cx, cy): (u16, u16),
    (width, rows): (u16, u16),
    ui: &UiStyles,
) {
    if items.is_empty() || width < 3 || cy >= rows {
        return;
    }
    let below = usize::from(rows - cy - 1);
    let above = usize::from(cy);
    let popup_box = border_chars(editor.popup_border());
    let bordered = popup_box.is_some() && width >= 5 && below.max(above) >= 3;
    let (frame_rows, pad) = if bordered { (2, 2) } else { (0, 1) };
    let want = items.len().min(POPUP_ROWS) + frame_rows;
    let (top, height) = if below >= want || below >= above {
        (cy + 1, want.min(below))
    } else {
        let height = want.min(above);
        (cy - height as u16, height)
    };
    if height <= frame_rows {
        return;
    }
    let shown = height - frame_rows;
    let first = selected.saturating_sub(shown - 1);
    let visible = &items[first..(first + shown).min(items.len())];

    let max_inner = POPUP_COLUMNS.min(usize::from(width).saturating_sub(2 * pad));
    if max_inner == 0 {
        return;
    }
    let raw_label_w = visible
        .iter()
        .map(|it| text_width(&it.label))
        .max()
        .unwrap_or(1)
        .max(1);
    let raw_kind_w = visible
        .iter()
        .filter_map(|it| it.kind.map(completion_kind_name))
        .map(text_width)
        .max()
        .unwrap_or(0);
    let raw_info_w = visible
        .iter()
        .filter_map(completion_info)
        .map(text_width)
        .max()
        .unwrap_or(0);

    // Budget columns within `max_inner`: label first, then kind, then info.
    let (label_w, kind_w, info_w) = if raw_kind_w == 0 && raw_info_w == 0 {
        (raw_label_w.min(max_inner), 0, 0)
    } else {
        let kind_w = if raw_kind_w > 0 && max_inner >= raw_kind_w + 4 {
            raw_kind_w
        } else {
            0
        };
        let label_cap = if kind_w > 0 {
            max_inner.saturating_sub(kind_w + 2).clamp(1, 40)
        } else {
            max_inner.clamp(1, 44)
        };
        let label_w = raw_label_w.min(label_cap);
        let used = label_w + if kind_w > 0 { 2 + kind_w } else { 0 };
        let rem = max_inner.saturating_sub(used);
        let info_w = if raw_info_w > 0 && rem >= 6 {
            raw_info_w.min(rem - 2).min(36)
        } else {
            0
        };
        (label_w, kind_w, info_w)
    };

    let inner = (label_w
        + if kind_w > 0 { 2 + kind_w } else { 0 }
        + if info_w > 0 { 2 + info_w } else { 0 })
    .clamp(1, max_inner);
    let w = (inner + 2 * pad).min(usize::from(width)) as u16;
    let x = cx.min(width - w);
    let right = x + w;
    let body = if bordered { top + 1 } else { top };
    let content_x = x + pad as u16;
    let theme = editor.theme();

    for (i, item) in visible.iter().enumerate() {
        let y = body + i as u16;
        let is_selected = selected == first + i;
        let row_style = if is_selected {
            ui.popup_selected
        } else {
            ui.popup
        };
        let (left, end) = if bordered {
            (x + 1, right - 1)
        } else {
            (x, right)
        };
        grid.fill(left, y, end, row_style);

        // Column 1: label
        put_text(
            grid,
            content_x,
            y,
            label_w as u16,
            &item.label,
            0,
            row_style,
        );

        // Column 2: Helix-style completion kind, color-coded from syntax theme
        let mut cursor_x = content_x + label_w as u16;
        if kind_w > 0 {
            cursor_x += 2;
            if let Some(k) = item.kind {
                let kind_style = if is_selected {
                    row_style
                } else {
                    let fg_only = theme
                        .get(completion_kind_scope(k))
                        .map(|s| Style {
                            fg: s.fg,
                            bg: Color::Reset,
                            attributes: Attributes::NONE,
                        })
                        .unwrap_or_default();
                    row_style.patch(fg_only)
                };
                put_text(
                    grid,
                    cursor_x,
                    y,
                    kind_w as u16,
                    completion_kind_name(k),
                    0,
                    kind_style,
                );
            }
            cursor_x += kind_w as u16;
        }

        // Column 3: dimmed detail / auto-import path
        if info_w > 0 {
            cursor_x += 2;
            if let Some(info) = completion_info(item) {
                let info_style = row_style.patch(Style {
                    attributes: Attributes::DIM,
                    ..Style::default()
                });
                put_text(grid, cursor_x, y, info_w as u16, info, 0, info_style);
            }
        }

        if bordered && let Some(b) = popup_box {
            grid.put(x, y, right, b.v, 1, ui.popup_border, false);
            grid.put(right - 1, y, right, b.v, 1, ui.popup_border, false);
        }
    }
    if bordered && let Some(b) = popup_box {
        let bottom = top + height as u16 - 1;
        for (y, (l, r)) in [(top, (b.tl, b.tr)), (bottom, (b.bl, b.br))] {
            grid.put(x, y, right, l, 1, ui.popup_border, false);
            for bx in x + 1..right - 1 {
                grid.put(bx, y, right, b.h, 1, ui.popup_border, false);
            }
            grid.put(right - 1, y, right, r, 1, ui.popup_border, false);
        }
    }
}
