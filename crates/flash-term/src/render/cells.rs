//! Putting text into the grid by grapheme cluster, measured as it is drawn.

use std::num::NonZeroU8;

use flash_core::theme::{Attributes, Color, Style};
use flash_core::width::grapheme_width;
use unicode_segmentation::UnicodeSegmentation;

use crate::grid::Grid;

/// Characters that reorder text on screen (bidirectional embeddings,
/// overrides, isolates, marks). Zero-width, so dropping them keeps columns.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Puts one grapheme of `cells` cells (never raw control characters).
pub(super) fn put_grapheme(
    grid: &mut Grid,
    x: u16,
    y: u16,
    right: u16,
    g: &str,
    cells: usize,
    style: Style,
) {
    if g.len() == 1 && (0x20..=0x7E).contains(&g.as_bytes()[0]) {
        grid.put(x, y, right, g, cells, style, false);
        return;
    }
    if g.chars().any(char::is_control) {
        // Every control grapheme other than tab (handled by the caller) is
        // one cell wide for unicode-width: draw it as one U+FFFD.
        grid.put(x, y, right, "\u{fffd}", 1, style, false);
        grid.fill(
            x.saturating_add(1),
            y,
            x.saturating_add(cells as u16).min(right),
            style,
        );
        return;
    }
    let stripped: String;
    let sym = if g.chars().any(is_bidi_control) {
        stripped = g.chars().filter(|&c| !is_bidi_control(c)).collect();
        if stripped.is_empty() {
            grid.fill(x, y, x.saturating_add(cells as u16).min(right), style);
            return;
        }
        stripped.as_str()
    } else {
        g
    };
    // Terminals may disagree on this cluster's width: the cursor is
    // placed explicitly after it, and the cells a per-char terminal
    // draws past it are repainted.
    if let Some(spill) = disputed_spill(sym, cells) {
        grid.put_disputed(x, y, right, sym, cells, style, spill);
    } else {
        grid.put(x, y, right, sym, cells, style, false);
    }
}

/// If terminals may draw cluster `g` other than `cells` wide, returns the
/// extra cells a per-char terminal may spill past `cells`: a terminal that
/// does not join clusters draws the sum of its chars' widths; one that sizes
/// a cluster by its first char draws that char's width (a regional-indicator
/// flag: 1, where `unicode-width` says 2).
fn disputed_spill(g: &str, cells: usize) -> Option<usize> {
    let mut chars = g.chars();
    let first = chars.next()?;
    chars.next()?;
    let mut buf = [0; 4];
    let first_w = grapheme_width(first.encode_utf8(&mut buf), 0, NonZeroU8::MIN);
    let per_char = per_char_width(g);
    if per_char != cells || first_w != cells {
        Some(per_char.saturating_sub(cells))
    } else {
        None
    }
}

/// The width of `g` summed per char: what a terminal that does not join
/// clusters (ZWJ sequences, some emoji) draws.
fn per_char_width(g: &str) -> usize {
    let mut buf = [0; 4];
    g.chars()
        .map(|c| grapheme_width(c.encode_utf8(&mut buf), 0, NonZeroU8::MIN))
        .sum()
}

/// Puts `s` (without its first `skip` cells) at `(x, y)`, at most `width`
/// cells, by grapheme cluster: control characters as U+FFFD, bidi
/// controls dropped, disputed clusters marked as the text area's are.
pub(super) fn put_text(
    grid: &mut Grid,
    x: u16,
    y: u16,
    width: u16,
    s: &str,
    skip: usize,
    style: Style,
) {
    let right = x + width;
    let mut column = 0usize;
    for g in s.graphemes(true) {
        let cells = text_cells(g);
        let end = column + cells;
        if end > skip + usize::from(width) {
            break;
        }
        if column >= skip && cells > 0 {
            let cx = x + (column - skip) as u16;
            put_grapheme(grid, cx, y, right, g, cells, style);
        }
        column = end;
    }
}

/// The cells grapheme `g` takes in status and prompt text: as in the text
/// area, a control grapheme one cell (drawn as U+FFFD).
pub(super) fn text_cells(g: &str) -> usize {
    if g.chars().any(char::is_control) {
        1
    } else {
        grapheme_width(g, 0, NonZeroU8::MIN)
    }
}

/// Display width of `s` by grapheme cluster, as [`put_text`] draws it.
pub(super) fn text_width(s: &str) -> usize {
    s.graphemes(true).map(text_cells).sum()
}

/// Bold, patched over a style.
pub(super) const BOLD: Style = Style {
    fg: Color::Reset,
    bg: Color::Reset,
    attributes: Attributes::BOLD,
};

/// Dim, patched over a style.
pub(super) const DIM: Style = Style {
    fg: Color::Reset,
    bg: Color::Reset,
    attributes: Attributes::DIM,
};
