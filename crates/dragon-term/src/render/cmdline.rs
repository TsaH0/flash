//! Configurable TUI command-line overlays with
//! selectable placement, border glyphs, and live typing suggestions.

use dragon_core::theme::{Attributes, Color, Style, UiStyles};
use dragon_core::{CmdlineBorder, CmdlinePosition, CmdlineStyle, Editor, Prompt, PromptKind};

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
    ml: &'static str,
    mr: &'static str,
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
            ml: "├",
            mr: "┤",
        },
        CmdlineBorder::Single => BorderChars {
            tl: "┌",
            tr: "┐",
            bl: "└",
            br: "┘",
            h: "─",
            v: "│",
            ml: "├",
            mr: "┤",
        },
        CmdlineBorder::Double => BorderChars {
            tl: "╔",
            tr: "╗",
            bl: "╚",
            br: "╝",
            h: "═",
            v: "║",
            ml: "╠",
            mr: "╣",
        },
        CmdlineBorder::Heavy => BorderChars {
            tl: "┏",
            tr: "┓",
            bl: "┗",
            br: "┛",
            h: "━",
            v: "┃",
            ml: "┣",
            mr: "┫",
        },
        CmdlineBorder::None => return None,
    })
}

fn prompt_title(prompt: &Prompt) -> &'static str {
    match prompt.kind() {
        PromptKind::Command => " Command ",
        PromptKind::Search { backward: false } => " Search ",
        PromptKind::Search { backward: true } => " Search Back ",
        PromptKind::Regex(_) => " Regex ",
        PromptKind::Shell(_) => " Shell ",
        PromptKind::Open => " Open ",
        PromptKind::SaveAs(_) => " Save As ",
        k if k.is_question() => " Confirm ",
        _ => " Prompt ",
    }
}

/// Draws a command-line overlay when configured, returning its cursor cell.
pub(super) fn draw_cmdline(
    grid: &mut Grid,
    editor: &Editor,
    (width, text_rows): (u16, u16),
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let prompt = editor.prompt()?;
    let appearance = editor.cmdline_appearance(prompt);
    let style = appearance
        .as_ref()
        .and_then(|a| a.resolved_style())
        .unwrap_or_else(|| editor.prompt_style(prompt.kind()));
    let docked = style == CmdlineStyle::Minimal;
    let plain = docked || style == CmdlineStyle::Zed;
    if width < 20 || text_rows < 3 {
        return None;
    }

    let (suggestions, selected) = editor.command_suggestions();
    let max_rows = appearance
        .as_ref()
        .and_then(|a| a.max_suggestions)
        .unwrap_or(ROWS_MAX)
        .min(32);
    let shown = suggestions.len().min(max_rows);
    let border_kind = appearance
        .as_ref()
        .and_then(|a| a.resolved_border())
        .unwrap_or_else(|| editor.cmdline_border());
    let border = if docked {
        None
    } else {
        border_chars(border_kind)
    };
    let has_border = border.is_some();

    let (box_x, box_y, box_w, box_h, sug_rows) = match style {
        CmdlineStyle::Minimal => {
            let w = width.min(72);
            let count = usize::from(text_rows - 1).min(shown);
            let h = 1 + count as u16;
            (0, text_rows - h, w, h, count)
        }
        CmdlineStyle::Zed => {
            let w = (width - 2).min(64);
            let chrome = if has_border { 4 } else { 1 };
            let count = usize::from(text_rows.saturating_sub(chrome + 1)).min(shown);
            let h = 1
                + count as u16
                + if has_border {
                    2 + u16::from(count > 0)
                } else {
                    0
                };
            ((width - w) / 2, 1.min(text_rows - h), w, h, count)
        }
        CmdlineStyle::Flow => {
            // Flow Control style: wide top-anchored command palette + live list.
            let w = width.min(104);
            let x = (width - w) / 2;
            let max_sugs =
                usize::from(text_rows.saturating_sub(if has_border { 4 } else { 2 })).min(shown);
            let extra = if max_sugs > 0 {
                max_sugs as u16 + u16::from(has_border)
            } else {
                0
            };
            let h = (if has_border { 3 } else { 1 } + extra).min(text_rows);
            (x, 0u16, w, h, max_sugs)
        }
        CmdlineStyle::Noice => {
            let pos = appearance.as_ref().and_then(|a| a.resolved_position()).unwrap_or_else(|| editor.cmdline_position());
            let w = match pos {
                CmdlinePosition::TopRight => (width / 2).clamp(28.min(width), 58.min(width)),
                _ => ((width * 3) / 5).clamp(32.min(width), 78.min(width)),
            };
            let max_sugs =
                usize::from(text_rows.saturating_sub(if has_border { 5 } else { 3 })).min(shown);
            let extra = if max_sugs > 0 {
                max_sugs as u16 + u16::from(has_border)
            } else {
                0
            };
            let h = (if has_border { 3 } else { 1 } + extra).min(text_rows);
            let x = match pos {
                CmdlinePosition::TopRight => width.saturating_sub(w + 1),
                _ => (width - w) / 2,
            };
            let y = match pos {
                CmdlinePosition::Center => (text_rows / 5).min(text_rows.saturating_sub(h)),
                CmdlinePosition::TopRight | CmdlinePosition::Top => {
                    1u16.min(text_rows.saturating_sub(h))
                }
                CmdlinePosition::Bottom => text_rows.saturating_sub(h + 1),
            };
            (x, y, w, h, max_sugs)
        }
        _ => return None,
    };

    let right = (box_x + box_w).min(width);
    let bottom = (box_y + box_h).min(text_rows);

    // Fill background.
    for y in box_y..bottom {
        grid.fill(box_x, y, right, ui.popup);
    }

    // Optional border & title.
    let (inner_x, inner_right, input_y) = if let Some(b) = &border {
        let bs = appearance.as_ref().and_then(|a| a.accent).map_or(ui.popup_border, |c| ui.popup_border.patch(Style { fg: c.to_color(), bg: Color::Reset, attributes: Attributes::default() }));
        grid.put(box_x, box_y, right, b.tl, 1, bs, false);
        for x in (box_x + 1)..right.saturating_sub(1) {
            grid.put(x, box_y, right, b.h, 1, bs, false);
        }
        grid.put(right - 1, box_y, right, b.tr, 1, bs, false);

        for y in (box_y + 1)..bottom.saturating_sub(1) {
            grid.put(box_x, y, right, b.v, 1, bs, false);
            grid.put(right - 1, y, right, b.v, 1, bs, false);
        }
        if bottom > box_y + 1 {
            let by = bottom - 1;
            grid.put(box_x, by, right, b.bl, 1, bs, false);
            for x in (box_x + 1)..right.saturating_sub(1) {
                grid.put(x, by, right, b.h, 1, bs, false);
            }
            grid.put(right - 1, by, right, b.br, 1, bs, false);
        }

        let zed_command =
            style == CmdlineStyle::Zed && matches!(prompt.kind(), PromptKind::Command);
        let custom_title = appearance.as_ref().and_then(|a| a.title.as_deref());
        let title = custom_title.unwrap_or(if zed_command {
            " COMMAND PALETTE "
        } else {
            prompt_title(prompt)
        });
        let tw = text_width(title).min(usize::from(box_w.saturating_sub(4))) as u16;
        if (custom_title.is_some() || !plain || zed_command) && tw > 0 {
            put_text(grid, box_x + 2, box_y, tw, title, 0, ui.popup.patch(BOLD));
        }
        if let Some(footer) = appearance.as_ref().and_then(|a| a.footer.as_deref())
            && bottom > box_y + 1
        {
            let fw = text_width(footer).min(usize::from(box_w.saturating_sub(4))) as u16;
            if fw > 0 {
                put_text(grid, right.saturating_sub(fw + 2), bottom - 1, fw, footer, 0, ui.popup.patch(DIM));
            }
        }

        (box_x + 2, right.saturating_sub(2), box_y + 1)
    } else {
        let y = if docked { bottom - 1 } else { box_y };
        (box_x + 1, right.saturating_sub(1), y)
    };

    // Prompt input line (with optional plugin prefix).
    let (line, at) = if let Some(prefix) = appearance.as_ref().and_then(|a| a.prefix.as_deref()) {
        let mut s_line = String::with_capacity(prefix.len() + prompt.input().len());
        s_line.push_str(prefix);
        s_line.push_str(prompt.input());
        let at_col = text_width(prefix) + text_width(&prompt.input()[..prompt.cursor()]);
        (s_line, at_col)
    } else {
        prompt_line(prompt)
    };
    let cols = usize::from(inner_right.saturating_sub(inner_x)).max(1);
    let skip = if at >= cols { at + 1 - cols } else { 0 };
    put_text(grid, inner_x, input_y, cols as u16, &line, skip, ui.popup);

    let cursor_x = inner_x + (at - skip).min(cols - 1) as u16;
    let cursor_y = input_y;
    if plain && matches!(prompt.kind(), PromptKind::Command) && prompt.input().is_empty() {
        let start = cursor_x + 1;
        let hint = appearance.as_ref().and_then(|a| a.placeholder.as_deref()).unwrap_or("Type a command…");
        if usize::from(inner_right.saturating_sub(start)) >= text_width(hint) {
            put_text(
                grid,
                start,
                input_y,
                inner_right - start,
                hint,
                0,
                ui.popup.patch(DIM),
            );
        }
    }

    // Live suggestions dropdown rows.
    if sug_rows > 0 {
        let mut sy = if docked { box_y } else { input_y + 1 };
        if let Some(b) = &border
            && sy < bottom.saturating_sub(1)
        {
            let bs = appearance.as_ref().and_then(|a| a.accent).map_or(ui.popup_border, |c| ui.popup_border.patch(Style { fg: c.to_color(), bg: Color::Reset, attributes: Attributes::default() }));
            grid.put(box_x, sy, right, b.ml, 1, bs, false);
            for x in (box_x + 1)..right.saturating_sub(1) {
                grid.put(x, sy, right, b.h, 1, bs, false);
            }
            grid.put(right - 1, sy, right, b.mr, 1, bs, false);
            if style == CmdlineStyle::Zed && box_w >= 26 {
                put_text(grid, box_x + 2, sy, 9, " MATCHES ", 0, ui.popup.patch(DIM));
                let count = format!(" {} ", suggestions.len());
                let n = count.len() as u16;
                put_text(grid, right - n - 2, sy, n, &count, 0, ui.popup.patch(BOLD));
            }
            sy += 1;
        }
        // The first row shown: the selected suggestion stays in view.
        let first = selected.map_or(0, |i| (i + 1).saturating_sub(sug_rows));
        let row_left = if has_border { box_x + 1 } else { box_x };
        let row_right = if has_border {
            right.saturating_sub(1)
        } else {
            right
        };
        let row_w = row_right.saturating_sub(row_left);
        // Align descriptions across visible rows into one clean column.
        let max_name_col = usize::from(row_w.saturating_sub(4));
        let aligned_name_w = suggestions
            .iter()
            .skip(first)
            .take(sug_rows)
            .map(|s| text_width(&s.label))
            .max()
            .unwrap_or(0)
            .min(max_name_col.min(usize::from(row_w) / 2)) as u16;

        for (i, sug) in suggestions.iter().enumerate().skip(first).take(sug_rows) {
            let is_selected = selected == Some(i);
            if sy >= bottom.saturating_sub(u16::from(has_border)) {
                break;
            }
            let row_style = if is_selected {
                ui.popup_selected
            } else {
                ui.popup
            };
            grid.fill(row_left, sy, row_right, row_style);
            let marker_w = (if docked { 1u16 } else { 2 }).min(row_w);
            if style == CmdlineStyle::Zed && is_selected {
                put_text(grid, row_left, sy, 1, "▏", 0, row_style.patch(BOLD));
            } else if !plain && is_selected {
                put_text(grid, row_left, sy, marker_w, "▸", 0, row_style.patch(BOLD));
            }
            let name_col = (row_left + marker_w).min(row_right);
            let name_room = row_right.saturating_sub(name_col);
            let label_w = text_width(&sug.label) as u16;
            // A row with a description keeps its name in the shared column
            // (cut, `…` in its last cell); one without may use the row.
            let show_doc = (!plain || row_w >= 30) && !sug.doc.is_empty();
            let cut = show_doc && label_w > aligned_name_w && aligned_name_w > 1;
            let name_w = if cut { aligned_name_w } else { label_w }.min(name_room);
            let cut = cut && name_w > 1;
            if cut {
                put_text(grid, name_col + name_w - 1, sy, 1, "…", 0, row_style);
            }
            let shown_w = if cut { name_w - 1 } else { name_w };
            if shown_w > 0 {
                put_text(
                    grid,
                    name_col,
                    sy,
                    shown_w,
                    &sug.label,
                    0,
                    if is_selected {
                        row_style.patch(BOLD)
                    } else {
                        row_style
                    },
                );
            }
            let desc_x = name_col
                .saturating_add(name_w.max(aligned_name_w))
                .saturating_add(2);
            if desc_x.saturating_add(4) < row_right && show_doc {
                let avail = row_right.saturating_sub(desc_x + 1);
                put_text(grid, desc_x, sy, avail, &sug.doc, 0, row_style.patch(DIM));
            }
            sy += 1;
        }
    }

    Some((cursor_x, cursor_y))
}
