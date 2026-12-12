//! The command line's one look, as Helix's: the prompt on the bottom row
//! and its live suggestions in a menu right above it. A plugin's
//! [`CmdlineAppearance`] sets the menu's border, title, footer and accent,
//! the prompt's prefix and placeholder, and how many rows are shown.

use flash_core::theme::{Attributes, Color, Style, UiStyles};
use flash_core::{CmdlineAppearance, CmdlineBorder, Editor, Prompt};

use super::{prompt_line, put_text, text_width};
use crate::grid::Grid;

const BOLD: Style = Style {
    fg: Color::Reset,
    bg: Color::Reset,
    attributes: Attributes::BOLD,
};

/// The most suggestion rows shown; the list scrolls to the selected one.
const ROWS_MAX: usize = 8;

const DIM: Style = Style {
    fg: Color::Reset,
    bg: Color::Reset,
    attributes: Attributes::DIM,
};

struct BorderChars {
    tl: &'static str,
    tr: &'static str,
    bl: &'static str,
    br: &'static str,
    h: &'static str,
    v: &'static str,
}

fn border_chars(border: CmdlineBorder) -> Option<BorderChars> {
    Some(match border {
        CmdlineBorder::Rounded => BorderChars {
            tl: "╭",
            tr: "╮",
            bl: "╰",
            br: "╯",
            h: "─",
            v: "│",
        },
        CmdlineBorder::Single => BorderChars {
            tl: "┌",
            tr: "┐",
            bl: "└",
            br: "┘",
            h: "─",
            v: "│",
        },
        CmdlineBorder::Double => BorderChars {
            tl: "╔",
            tr: "╗",
            bl: "╚",
            br: "╝",
            h: "═",
            v: "║",
        },
        CmdlineBorder::Heavy => BorderChars {
            tl: "┏",
            tr: "┓",
            bl: "┗",
            br: "┛",
            h: "━",
            v: "┃",
        },
        CmdlineBorder::None => return None,
    })
}

/// The prompt row's text and the cursor's column in it: the plugin's
/// prefix in place of the prompt's label, when it gives one.
pub(super) fn prompt_text(prompt: &Prompt, appearance: Option<&CmdlineAppearance>) -> (String, usize) {
    match appearance.and_then(|a| a.prefix.as_deref()) {
        Some(prefix) => {
            let mut line = String::with_capacity(prefix.len() + prompt.input().len());
            line.push_str(prefix);
            line.push_str(prompt.input());
            let at = text_width(prefix) + text_width(&prompt.input()[..prompt.cursor()]);
            (line, at)
        }
        None => prompt_line(prompt),
    }
}

/// The suggestion menu: its rows end right above the prompt's row
/// (`text_rows`), from the left edge, each a name then its description in
/// one shared column; the selected one stays in view.
pub(super) fn draw_menu(
    grid: &mut Grid,
    editor: &Editor,
    appearance: Option<&CmdlineAppearance>,
    (width, text_rows): (u16, u16),
    ui: &UiStyles,
) {
    if width < 20 || text_rows < 3 {
        return;
    }
    let (suggestions, selected) = editor.command_suggestions();
    let border = border_chars(
        appearance
            .and_then(CmdlineAppearance::resolved_border)
            .unwrap_or_else(|| editor.cmdline_border()),
    );
    let chrome = if border.is_some() { 2 } else { 0 };
    let rows = suggestions
        .len()
        .min(appearance.and_then(|a| a.max_suggestions).unwrap_or(ROWS_MAX))
        .min(32)
        .min(usize::from(text_rows.saturating_sub(chrome)));
    if rows == 0 {
        return;
    }
    let box_w = width.min(96);
    let box_h = rows as u16 + chrome;
    let (box_x, box_y) = (0, text_rows - box_h);
    let (right, bottom) = (box_x + box_w, text_rows);
    for y in box_y..bottom {
        grid.fill(box_x, y, right, ui.popup);
    }

    let (row_left, row_right, mut sy) = if let Some(b) = &border {
        let bs = appearance.and_then(|a| a.accent).map_or(ui.popup_border, |c| {
            ui.popup_border.patch(Style {
                fg: c.to_color(),
                bg: Color::Reset,
                attributes: Attributes::default(),
            })
        });
        grid.put(box_x, box_y, right, b.tl, 1, bs, false);
        for x in (box_x + 1)..right - 1 {
            grid.put(x, box_y, right, b.h, 1, bs, false);
        }
        grid.put(right - 1, box_y, right, b.tr, 1, bs, false);
        for y in (box_y + 1)..bottom - 1 {
            grid.put(box_x, y, right, b.v, 1, bs, false);
            grid.put(right - 1, y, right, b.v, 1, bs, false);
        }
        grid.put(box_x, bottom - 1, right, b.bl, 1, bs, false);
        for x in (box_x + 1)..right - 1 {
            grid.put(x, bottom - 1, right, b.h, 1, bs, false);
        }
        grid.put(right - 1, bottom - 1, right, b.br, 1, bs, false);
        let room = usize::from(box_w.saturating_sub(4));
        if let Some(title) = appearance.and_then(|a| a.title.as_deref()) {
            let tw = text_width(title).min(room) as u16;
            put_text(grid, box_x + 2, box_y, tw, title, 0, ui.popup.patch(BOLD));
        }
        if let Some(footer) = appearance.and_then(|a| a.footer.as_deref()) {
            let fw = text_width(footer).min(room) as u16;
            let y = bottom - 1;
            put_text(grid, right - fw - 2, y, fw, footer, 0, ui.popup.patch(DIM));
        }
        (box_x + 1, right - 1, box_y + 1)
    } else {
        (box_x, right, box_y)
    };

    // The first row shown: the selected suggestion stays in view.
    let first = selected.map_or(0, |i| (i + 1).saturating_sub(rows));
    let row_w = row_right - row_left;
    // One column for the names (at most half the row), then descriptions.
    let name_w = suggestions
        .iter()
        .skip(first)
        .take(rows)
        .map(|s| text_width(&s.label))
        .max()
        .unwrap_or(0)
        .min(usize::from(row_w) / 2) as u16;
    for (i, sug) in suggestions.iter().enumerate().skip(first).take(rows) {
        let row_style = if selected == Some(i) {
            ui.popup_selected
        } else {
            ui.popup
        };
        grid.fill(row_left, sy, row_right, row_style);
        // A cell of padding, the name (cut with `…` past its column), two
        // cells, the description dimmed.
        let name_x = row_left + 1;
        let label_w = text_width(&sug.label) as u16;
        let cut = label_w > name_w && name_w > 1;
        let shown = if cut { name_w - 1 } else { label_w.min(name_w) };
        put_text(grid, name_x, sy, shown, &sug.label, 0, row_style);
        if cut {
            put_text(grid, name_x + shown, sy, 1, "…", 0, row_style);
        }
        let desc_x = name_x + name_w + 2;
        if !sug.doc.is_empty() && desc_x + 4 < row_right {
            let room = row_right - desc_x - 1;
            put_text(grid, desc_x, sy, room, &sug.doc, 0, row_style.patch(DIM));
        }
        sy += 1;
    }
}

/// A minibuffer's suggestion rows under the prompt (`layout =
/// "minibuffer"`): as many as there are, at most the plugin's
/// `max_suggestions` (default 10), leaving two rows above the prompt
/// (a text row and the status line).
pub(super) fn minibuffer_rows(
    editor: &Editor,
    appearance: Option<&CmdlineAppearance>,
    height: u16,
) -> u16 {
    let (suggestions, _) = editor.command_suggestions();
    let most = appearance
        .and_then(|a| a.max_suggestions)
        .unwrap_or(MINIBUFFER_ROWS)
        .min(32);
    suggestions
        .len()
        .min(most)
        .min(usize::from(height.saturating_sub(3))) as u16
}

/// The default most rows of a minibuffer's suggestions.
const MINIBUFFER_ROWS: usize = 10;

/// The suggestions as minibuffer rows `top..bottom` across the screen:
/// each a name then its description dimmed in one shared column, the
/// selected one in `ui.minibuffer.selected` and kept in view.
pub(super) fn draw_minibuffer_rows(
    grid: &mut Grid,
    editor: &Editor,
    _appearance: Option<&CmdlineAppearance>,
    (width, top, bottom): (u16, u16, u16),
    ui: &UiStyles,
) {
    let (suggestions, selected) = editor.command_suggestions();
    let rows = usize::from(bottom.saturating_sub(top));
    if rows == 0 || width == 0 {
        return;
    }
    let first = selected.map_or(0, |i| (i + 1).saturating_sub(rows));
    let name_w = suggestions
        .iter()
        .skip(first)
        .take(rows)
        .map(|s| text_width(&s.label))
        .max()
        .unwrap_or(0)
        .min(usize::from(width) / 2) as u16;
    for y in top..bottom {
        grid.fill(0, y, width, ui.prompt);
    }
    for (row, (i, sug)) in suggestions.iter().enumerate().skip(first).take(rows).enumerate() {
        let y = top + row as u16;
        let style = if selected == Some(i) {
            ui.prompt.patch(ui.minibuffer_selected)
        } else {
            ui.prompt
        };
        grid.fill(0, y, width, style);
        let label_w = text_width(&sug.label) as u16;
        let cut = label_w > name_w && name_w > 1;
        let shown = if cut { name_w - 1 } else { label_w.min(name_w) };
        put_text(grid, 0, y, shown, &sug.label, 0, style);
        if cut {
            put_text(grid, shown, y, 1, "…", 0, style);
        }
        let desc_x = name_w + 2;
        if !sug.doc.is_empty() && desc_x + 4 < width {
            let room = width - desc_x;
            put_text(grid, desc_x, y, room, &sug.doc, 0, style.patch(DIM));
        }
    }
}
