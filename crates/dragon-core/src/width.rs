//! Display width: how many terminal cells a grapheme occupies.
//!
//! Rules (DECISIONS 012): a tab advances to the next multiple of the tab
//! width; every other grapheme takes `UnicodeWidthStr::width` cells
//! (unicode-width 0.2), so CJK and ZWJ emoji take 2, combining sequences 1,
//! zero-width spaces 0, and control characters 1. Renderers draw a control
//! character as U+FFFD in its one cell, never raw.

use std::num::NonZeroU8;

use unicode_width::UnicodeWidthStr;

use crate::text::{Direction, Text, TextError};

/// Cells taken by `grapheme` when it starts at display column `column`.
#[inline]
pub fn grapheme_width(grapheme: &str, column: usize, tab_width: NonZeroU8) -> usize {
    if grapheme.len() == 1 {
        let b = grapheme.as_bytes()[0];
        if (0x20..=0x7E).contains(&b) {
            return 1;
        }
        if b == b'\t' {
            let tab = usize::from(tab_width.get());
            return tab - column % tab;
        }
        // Other control characters: as measured below, unchanged.
    }
    grapheme.width()
}

/// Display column of `offset` in its line: the summed widths of the
/// graphemes between the line's start and `offset`. If `offset` is inside a
/// cluster, that cluster is not counted. O(log n + column).
pub fn display_column(
    text: &Text,
    offset: usize,
    tab_width: NonZeroU8,
) -> Result<usize, TextError> {
    let line = text.line_of_offset(offset)?;
    let start = text.line_start(line)?;
    if start == offset {
        return Ok(0);
    }
    // Fast path: if every byte in `start..offset` is printable ASCII or a
    // tab AND the byte at `offset` (if any) is ASCII (so no combining mark
    // extends the final char across `offset`), every byte is a standalone
    // grapheme of width 1 (or a tab). Control characters (`\r`, which joins
    // a following `\n`) take the general path.
    let next_is_ascii = offset >= text.byte_len()
        || text
            .slice(offset..text.byte_len())
            .ok()
            .and_then(|s| s.chunks().next())
            .and_then(|c| c.as_bytes().first().copied())
            .is_some_and(|b| b.is_ascii());
    if next_is_ascii
        && let Ok(prefix) = text.slice(start..offset)
        && prefix
            .chunks()
            .all(|c| c.bytes().all(|b| b == b'\t' || (0x20..=0x7E).contains(&b)))
    {
        let tab = usize::from(tab_width.get());
        let mut column = 0usize;
        for chunk in prefix.chunks() {
            let bytes = chunk.as_bytes();
            if !bytes.contains(&b'\t') {
                column += bytes.len();
            } else {
                for &b in bytes {
                    if b == b'\t' {
                        column += tab - column % tab;
                    } else {
                        column += 1;
                    }
                }
            }
        }
        return Ok(column);
    }

    let (mut column, mut pos) = (0, start);
    for g in text.graphemes(start, Direction::Forward)? {
        if pos + g.len() > offset {
            break;
        }
        column += grapheme_width(&g, column, tab_width);
        pos += g.len();
    }
    Ok(column)
}
