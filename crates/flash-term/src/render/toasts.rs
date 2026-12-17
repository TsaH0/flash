//! Toasts: short messages over a corner of the views.

use flash_core::theme::{Style, UiStyles};
use flash_core::{CmdlineBorder, Editor, ToastBorder, ToastIcons, ToastPosition};

use super::borders::{BorderGlyphs, border_chars};
use super::cells::{put_text, text_width};
use crate::grid::Grid;

/// Draws [`Editor::toasts`] at the configured `toast-position`, honoring
/// `toast-icons` and `toast-border`. With default `toast-border = "auto"` and
/// plain legacy toasts (`level == None`), draws single-row pills bottom-right.
pub(super) fn draw_toasts(
    grid: &mut Grid,
    editor: &Editor,
    (width, rows): (u16, u16),
    ui: &UiStyles,
) {
    if width == 0 || rows == 0 {
        return;
    }
    let pos = editor.toast_position();
    let icons = editor.toast_icons();
    let box_chars = match editor.toast_border() {
        ToastBorder::Auto | ToastBorder::None => None,
        ToastBorder::Rounded => border_chars(CmdlineBorder::Rounded),
        ToastBorder::Single => border_chars(CmdlineBorder::Single),
        ToastBorder::Double => border_chars(CmdlineBorder::Double),
        ToastBorder::Heavy => border_chars(CmdlineBorder::Heavy),
    };
    let card_h: u16 = if box_chars.is_some() && rows >= 3 && width >= 6 {
        3
    } else {
        1
    };
    let mut cursor_y: u16 = match pos {
        ToastPosition::BottomRight | ToastPosition::BottomLeft => rows,
        ToastPosition::TopRight | ToastPosition::TopLeft | ToastPosition::TopCenter => 0,
    };

    for t in editor.toasts().iter().rev() {
        let y_top = match pos {
            ToastPosition::BottomRight | ToastPosition::BottomLeft => {
                let Some(next) = cursor_y.checked_sub(card_h) else {
                    break;
                };
                cursor_y = next;
                next
            }
            ToastPosition::TopRight | ToastPosition::TopLeft | ToastPosition::TopCenter => {
                if cursor_y.saturating_add(card_h) > rows {
                    break;
                }
                let y = cursor_y;
                cursor_y = cursor_y.saturating_add(card_h);
                y
            }
        };
        let show_icon = match icons {
            ToastIcons::On => true,
            ToastIcons::Off => false,
            ToastIcons::Auto => t.level.is_some() || t.title.is_some(),
        };
        let icon_prefix = if show_icon {
            let lvl = t.level.unwrap_or(flash_core::ToastLevel::Info);
            format!("{} ", lvl.icon())
        } else {
            String::new()
        };
        let title_prefix = match &t.title {
            Some(title) if !title.is_empty() => format!("{title}: "),
            _ => String::new(),
        };
        let body = format!(" {icon_prefix}{title_prefix}{} ", t.text);
        let style = editor.scope_style(t.scope);

        if card_h == 3
            && let Some(BorderGlyphs {
                tl,
                tr,
                bl,
                br,
                h: hz,
                v: vt,
            }) = box_chars
        {
            let inner = text_width(&body).min(usize::from(width.saturating_sub(2))) as u16;
            if inner == 0 {
                continue;
            }
            let total_w = inner + 2;
            let x = match pos {
                ToastPosition::BottomRight | ToastPosition::TopRight => width - total_w,
                ToastPosition::BottomLeft | ToastPosition::TopLeft => 0,
                ToastPosition::TopCenter => (width - total_w) / 2,
            };
            let right = x + total_w;
            let bstyle = ui.toast_border.patch(Style {
                fg: style.fg,
                bg: style.bg,
                attributes: flash_core::theme::Attributes::NONE,
            });
            grid.put(x, y_top, right, tl, 1, bstyle, false);
            for bx in x + 1..right - 1 {
                grid.put(bx, y_top, right, hz, 1, bstyle, false);
            }
            grid.put(right - 1, y_top, right, tr, 1, bstyle, false);

            let mid = y_top + 1;
            grid.put(x, mid, right, vt, 1, bstyle, false);
            grid.fill(x + 1, mid, right - 1, style);
            put_text(grid, x + 1, mid, inner, &body, 0, style);
            grid.put(right - 1, mid, right, vt, 1, bstyle, false);

            let bot = y_top + 2;
            grid.put(x, bot, right, bl, 1, bstyle, false);
            for bx in x + 1..right - 1 {
                grid.put(bx, bot, right, hz, 1, bstyle, false);
            }
            grid.put(right - 1, bot, right, br, 1, bstyle, false);
        } else {
            let cells = text_width(&body).min(usize::from(width)) as u16;
            if cells == 0 {
                continue;
            }
            let x = match pos {
                ToastPosition::BottomRight | ToastPosition::TopRight => width - cells,
                ToastPosition::BottomLeft | ToastPosition::TopLeft => 0,
                ToastPosition::TopCenter => (width - cells) / 2,
            };
            grid.fill(x, y_top, x + cells, style);
            put_text(grid, x, y_top, cells, &body, 0, style);
        }
    }
}
