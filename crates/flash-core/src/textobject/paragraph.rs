// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Ported from Helix (https://github.com/helix-editor/helix), tag 25.07.1,
// commit a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b: helix-core/src/
// movement.rs (`move_prev_paragraph`, `move_next_paragraph`). Changed from
// Helix: byte offsets on `Text`. The full licence is in
// LICENSES/MPL-2.0.txt.

//! `[ p` / `] p`: to the previous or next paragraph, `count` times.

use super::{blank, line_to_offset};
use crate::editor::mode;
use crate::{Range, Text, TextError};

/// `[ p`: the previous paragraph's start; `extend` keeps the anchor.
pub fn prev_paragraph(
    text: &Text,
    r: Range,
    count: usize,
    extend: bool,
) -> Result<Range, TextError> {
    let cursor = mode::cursor_grapheme(text, r)?;
    let mut line = text.line_of_offset(cursor)?;
    let first_char = text.line_start(line)? == cursor;
    let prev_line_empty = blank(text, line.saturating_sub(1));
    let curr_line_empty = blank(text, line);
    let prev_empty_to_line = prev_line_empty && !curr_line_empty;
    if prev_empty_to_line && !first_char {
        line += 1;
    }
    let mut last_line = line;
    for _ in 0..count {
        while line > 0 && blank(text, line - 1) {
            line -= 1;
        }
        while line > 0 && !blank(text, line - 1) {
            line -= 1;
        }
        if line == last_line {
            break;
        }
        last_line = line;
    }
    let head = line_to_offset(text, line);
    let anchor = if !extend {
        if prev_empty_to_line && first_char {
            cursor
        } else {
            r.head()
        }
    } else {
        mode::put_cursor(text, r, head)?.anchor()
    };
    Ok(Range::new(anchor, head))
}

/// `] p`: the next paragraph's start; `extend` keeps the anchor.
pub fn next_paragraph(
    text: &Text,
    r: Range,
    count: usize,
    extend: bool,
) -> Result<Range, TextError> {
    let cursor = mode::cursor_grapheme(text, r)?;
    let n = text.line_count();
    let mut line = text.line_of_offset(cursor)?;
    let last_char = mode::prev(text, line_to_offset(text, line + 1)) == cursor;
    let curr_line_empty = blank(text, line);
    let next_line_empty = blank(text, n.saturating_sub(1).min(line + 1));
    let curr_empty_to_line = curr_line_empty && !next_line_empty;
    if curr_empty_to_line && last_char {
        line += 1;
    }
    let mut last_line = line;
    for _ in 0..count {
        while line < n && !blank(text, line) {
            line += 1;
        }
        while line < n && blank(text, line) {
            line += 1;
        }
        if line == last_line {
            break;
        }
        last_line = line;
    }
    let head = line_to_offset(text, line);
    let anchor = if !extend {
        if curr_empty_to_line && last_char {
            r.head()
        } else {
            cursor
        }
    } else {
        mode::put_cursor(text, r, head)?.anchor()
    };
    Ok(Range::new(anchor, head))
}
