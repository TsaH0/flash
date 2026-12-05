// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Ported from Helix (https://github.com/helix-editor/helix), tag 25.07.1,
// commit a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b:
// helix-core/src/textobject.rs (`find_word_boundary`, `textobject_word`,
// `textobject_paragraph`, `textobject_pair_surround*`). Changed from
// Helix: byte offsets on `Text`, graphemes instead of chars for words, no
// syntax tree, and the owner's seek rule for pairs (`pair_seek`;
// DECISIONS 079). The full licence is in LICENSES/MPL-2.0.txt.

//! Text objects (Stage 11b-2): `m i`/`m a` over words, paragraphs and
//! pairs, `m m`, surround's pair search and paragraph motion. Pure
//! functions over [`Text`]; positions are byte offsets on grapheme
//! boundaries. Tree-sitter objects run on the syntax worker.

pub mod pairs;
pub mod paragraph;
#[cfg(test)]
mod tests;

use crate::editor::mode;
use crate::motion::word::{Category, category};
use crate::text::Direction;
use crate::{Range, Text, TextError};

/// Inside (`m i`) or around (`m a`) an object.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Object {
    Inside,
    Around,
}

/// The category of the grapheme at (`forward`) or before `pos`.
fn grapheme_category(text: &Text, pos: usize, forward: bool) -> Option<Category> {
    let direction = if forward {
        Direction::Forward
    } else {
        Direction::Backward
    };
    let g = text.graphemes(pos, direction).ok()?.next()?;
    Some(category(&g))
}

/// Helix's `find_word_boundary`, by grapheme.
fn word_boundary(text: &Text, pos: usize, forward: bool, long: bool) -> Result<usize, TextError> {
    let len = text.byte_len();
    let mut prev = if forward {
        if pos == 0 {
            Category::Whitespace
        } else {
            grapheme_category(text, pos, false).unwrap_or(Category::Whitespace)
        }
    } else if pos == len {
        Category::Whitespace
    } else {
        grapheme_category(text, pos, true).unwrap_or(Category::Whitespace)
    };
    let direction = if forward {
        Direction::Forward
    } else {
        Direction::Backward
    };
    let mut at = pos;
    for g in text.graphemes(pos, direction)? {
        let c = category(&g);
        if matches!(c, Category::Eol | Category::Whitespace) {
            return Ok(at);
        }
        if !long && c != prev && at != 0 && at != len {
            return Ok(at);
        }
        at = if forward { at + g.len() } else { at - g.len() };
        prev = c;
    }
    Ok(at)
}

/// The bytes of whitespace graphemes after (`forward`) or before `pos`.
fn whitespace_run(text: &Text, pos: usize, forward: bool) -> Result<usize, TextError> {
    let direction = if forward {
        Direction::Forward
    } else {
        Direction::Backward
    };
    Ok(text
        .graphemes(pos, direction)?
        .take_while(|g| category(g) == Category::Whitespace)
        .map(|g| g.len())
        .sum())
}

/// `m i w` / `m a w` (`long`: `W`): the cursor's word; around adds the
/// whitespace after it, or before it if there is none after.
pub fn word(text: &Text, r: Range, object: Object, long: bool) -> Result<Range, TextError> {
    let pos = mode::cursor_grapheme(text, r)?;
    let start = word_boundary(text, pos, false, long)?;
    let end = match grapheme_category(text, pos, true) {
        None | Some(Category::Whitespace | Category::Eol) => pos,
        _ => word_boundary(text, mode::next(text, pos), true, long)?,
    };
    if start == end {
        return Ok(Range::new(start, end));
    }
    Ok(match object {
        Object::Inside => Range::new(start, end),
        Object::Around => match whitespace_run(text, end, true)? {
            0 => Range::new(start - whitespace_run(text, start, false)?, end),
            n => Range::new(start, end + n),
        },
    })
}

/// Whether `line` is empty but for its line ending (Helix's
/// `rope_is_line_ending`, which `all` makes true for the empty last row
/// after a final line ending too).
pub(crate) fn blank(text: &Text, line: usize) -> bool {
    line < text.line_count() && text.line_range(line).is_ok_and(|r| r.is_empty())
}

/// The start of `line`, or the text's end past the last line (Helix's
/// `line_to_char`).
pub(crate) fn line_to_offset(text: &Text, line: usize) -> usize {
    if line >= text.line_count() {
        text.byte_len()
    } else {
        text.line_start(line).unwrap_or(text.byte_len())
    }
}

/// `m i p` / `m a p`: `count` paragraphs from the cursor's; around keeps
/// the empty lines after them (Helix's `textobject_paragraph`, its quirks
/// included: `next_line_empty` reads the previous line).
pub fn paragraph(text: &Text, r: Range, object: Object, count: usize) -> Result<Range, TextError> {
    let cursor = mode::cursor_grapheme(text, r)?;
    let n = text.line_count();
    let mut line = text.line_of_offset(cursor)?;
    let prev_line_empty = blank(text, line.saturating_sub(1));
    let curr_line_empty = blank(text, line);
    let next_line_empty = blank(text, line.saturating_sub(1));
    let last_char = mode::prev(text, line_to_offset(text, line + 1)) == cursor;
    let prev_empty_to_line = prev_line_empty && !curr_line_empty;
    let curr_empty_to_line = curr_line_empty && !next_line_empty;

    let back = |mut line_back: usize| {
        while line_back > 0 && blank(text, line_back - 1) {
            line_back -= 1;
        }
        while line_back > 0 && !blank(text, line_back - 1) {
            line_back -= 1;
        }
        line_back
    };
    let mut line_back = line;
    if prev_empty_to_line || curr_empty_to_line {
        line_back += 1;
    }
    if !(curr_empty_to_line && last_char) {
        line_back = back(line_back);
    }
    if curr_empty_to_line && last_char {
        line += 1;
    }
    let mut count_done = 0;
    for _ in 0..count {
        // Past the last line every step does nothing (review of
        // `c084354`: a huge count kept looping).
        if line >= n {
            break;
        }
        let mut done = false;
        while line < n && !blank(text, line) {
            line += 1;
            done = true;
        }
        while line < n && blank(text, line) {
            line += 1;
        }
        count_done += usize::from(done);
    }
    if count_done != count && line >= n {
        line_back = back(line_back);
    }
    if object == Object::Inside {
        while line > 0 && blank(text, line - 1) {
            line -= 1;
        }
    }
    Ok(Range::new(
        line_to_offset(text, line_back),
        line_to_offset(text, line),
    ))
}

/// A pair's (anchor, head) turned into the object (Helix's
/// `textobject_pair_surround_impl`).
fn pair_object(text: &Text, (anchor, head): (usize, usize), object: Object) -> Range {
    match (object, anchor < head) {
        (Object::Inside, true) => Range::new(mode::next(text, anchor), head),
        (Object::Inside, false) => Range::new(anchor, mode::next(text, head)),
        (Object::Around, true) => Range::new(anchor, mode::next(text, head)),
        (Object::Around, false) => Range::new(mode::next(text, anchor), head),
    }
}

/// `m i (` / `m a "` (any char): the `count`th pair of `ch` around the
/// cursor, else the owner's seek: the next pair after the cursor on its
/// line, never one before it. Brackets nest (Helix's search, across
/// lines); a char that pairs with itself pairs left to right on the
/// cursor's line, skipping one escaped by an odd run of backslashes, and a
/// cursor on either delimiter belongs to its pair. `None`: no pair.
pub fn pair_seek(
    text: &Text,
    r: Range,
    object: Object,
    ch: char,
    count: usize,
) -> Result<Option<Range>, TextError> {
    let (open, close) = pairs::get_pair(ch);
    let cursor = mode::cursor_grapheme(text, r)?;
    let found = if open == close {
        quote_pair(text, cursor, open)?
    } else {
        match pairs::nth_pairs(text, open, close, cursor, count.max(1)) {
            Some(p) => Some(p),
            None => seek_bracket(text, cursor, open, close)?,
        }
    };
    Ok(found.map(|(o, c)| pair_object(text, pairs::oriented(r, o, c), object)))
}

/// The first `open` after `cursor` on its line that has its `close` (by
/// nesting, across lines), with that close.
///
/// One pass with a stack of the open brackets not yet closed: an opener's
/// close does not depend on the openers before it, so this finds what
/// searching from each opener in turn would, in O(scanned) instead of
/// O(openers × scanned) (review of `8fb3eda`: 16 000 unmatched `(` took
/// 140 ms). It stops once the leftmost candidate closed so far has no
/// open candidate left of it, or past the line with no candidate open.
pub(crate) fn seek_bracket(
    text: &Text,
    cursor: usize,
    open: char,
    close: char,
) -> Result<Option<(usize, usize)>, TextError> {
    let line_end = text.line_range(text.line_of_offset(cursor)?)?.end;
    let start = mode::next(text, cursor);
    // Offsets of the open brackets not yet closed, ascending: the
    // candidates (on the cursor's line) are at the bottom.
    let mut stack: Vec<usize> = Vec::new();
    let mut best: Option<(usize, usize)> = None;
    for (at, c) in pairs::chars_from(text, start) {
        if c == open {
            stack.push(at);
        } else if c == close {
            match stack.pop() {
                Some(o) if o < line_end && best.is_none_or(|b| o < b.0) => best = Some((o, at)),
                _ => {}
            }
        }
        let first_open = stack.first().copied();
        let done = match best {
            Some(b) => first_open.is_none_or(|f| f > b.0),
            None => at >= line_end && first_open.is_none_or(|f| f >= line_end),
        };
        if done {
            break;
        }
    }
    Ok(best)
}

/// The searches `seek_bracket` replaced (one forward search per opener),
/// for its equivalence test.
#[cfg(test)]
pub(crate) fn seek_bracket_by_search(
    text: &Text,
    cursor: usize,
    open: char,
    close: char,
) -> Result<Option<(usize, usize)>, TextError> {
    let line_end = text.line_range(text.line_of_offset(cursor)?)?.end;
    let start = mode::next(text, cursor);
    Ok(pairs::chars_from(text, start)
        .take_while(|&(at, _)| at < line_end)
        .filter(|&(_, c)| c == open)
        .find_map(|(at, _)| pairs::find_nth_close_pair(text, open, close, at, 1).map(|c| (at, c))))
}

/// The pair of `q` (a char that pairs with itself) for `cursor` on its
/// line: the one it is in or on, else the next after it.
fn quote_pair(text: &Text, cursor: usize, q: char) -> Result<Option<(usize, usize)>, TextError> {
    let line = text.line_range(text.line_of_offset(cursor)?)?;
    let mut delimiters = Vec::new();
    let mut backslashes = 0usize;
    for (at, c) in pairs::chars_from(text, line.start).take_while(|&(at, _)| at < line.end) {
        if c == q && (q == '\\' || backslashes.is_multiple_of(2)) {
            delimiters.push(at);
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
    }
    let mut pairs = delimiters.as_chunks::<2>().0.iter().map(|p| (p[0], p[1]));
    let mut after = None;
    for (o, c) in pairs.by_ref() {
        if o <= cursor && cursor <= c {
            return Ok(Some((o, c)));
        }
        if o > cursor {
            after = Some((o, c));
            break;
        }
    }
    Ok(after)
}

/// `m i m` / `m a m`: the `count`th bracket pair enclosing `r` (plain text;
/// Helix uses the syntax tree when it has one).
pub fn closest_pair(
    text: &Text,
    r: Range,
    object: Object,
    count: usize,
) -> Result<Option<Range>, TextError> {
    Ok(pairs::find_nth_closest_pairs(text, r, count.max(1))
        .ok()
        .map(|p| pair_object(text, p, object)))
}
