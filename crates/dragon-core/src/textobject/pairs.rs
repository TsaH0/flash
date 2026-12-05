// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Ported from Helix (https://github.com/helix-editor/helix), tag 25.07.1,
// commit a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b: helix-core/src/
// match_brackets.rs (the pairs, `get_pair`, the plain-text bracket match)
// and helix-core/src/surround.rs (`find_nth_pairs_pos`, the plain
// closest-pair search). Changed from Helix: byte
// offsets on `Text` instead of char indices on a rope, no syntax-tree
// paths (Dragon's core has no tree; DECISIONS 079), and `nth_pairs`
// without the range checks, for `m i`/`m a`. The full licence is in
// LICENSES/MPL-2.0.txt.

//! Bracket and surround pairs, by plain text.

use std::fmt;

use crate::editor::mode;
use crate::{Range, Text};

/// Helix's `BRACKETS`: pairs found by plain text.
const BRACKETS: [(char, char); 9] = [
    ('(', ')'),
    ('{', '}'),
    ('[', ']'),
    ('<', '>'),
    ('‘', '’'),
    ('“', '”'),
    ('«', '»'),
    ('「', '」'),
    ('（', '）'),
];

/// Helix's `PAIRS`: the brackets and the three quotes.
const QUOTES: [char; 3] = ['"', '\'', '`'];

/// Helix's `MAX_PLAINTEXT_SCAN`.
const MAX_PLAINTEXT_SCAN: usize = 10_000;

/// Why a surround pair was not found (Helix's `surround::Error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairError {
    NotFound,
    CursorOverlap,
    RangeExceedsText,
    AmbiguousPair,
}

impl fmt::Display for PairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotFound => "Surround pair not found around all cursors",
            Self::CursorOverlap => "Cursors overlap for a single surround pair range",
            Self::RangeExceedsText => "Cursor range exceeds text length",
            Self::AmbiguousPair => "Cursor on ambiguous surround pair",
        })
    }
}

impl std::error::Error for PairError {}

/// `ch`'s open and close chars; a char in no pair pairs with itself.
pub fn get_pair(ch: char) -> (char, char) {
    BRACKETS
        .iter()
        .copied()
        .find(|&(o, c)| o == ch || c == ch)
        .or_else(|| QUOTES.contains(&ch).then_some((ch, ch)))
        .unwrap_or((ch, ch))
}

fn is_open_bracket(ch: char) -> bool {
    BRACKETS.iter().any(|&(o, _)| o == ch)
}

fn is_close_bracket(ch: char) -> bool {
    BRACKETS.iter().any(|&(_, c)| c == ch)
}

/// The char starting at byte `pos`.
pub(crate) fn char_at(text: &Text, pos: usize) -> Option<char> {
    let (chunk, start) = text.chunk_containing(pos)?;
    chunk.get(pos - start..)?.chars().next()
}

/// The chars from byte `from` on, with their offsets.
pub(crate) fn chars_from(text: &Text, from: usize) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut at = from;
    let mut chunk: Option<(&str, usize)> = None;
    std::iter::from_fn(move || {
        loop {
            match chunk {
                Some((s, start)) if at < start + s.len() => {
                    let c = s.get(at - start..)?.chars().next()?;
                    let here = at;
                    at += c.len_utf8();
                    return Some((here, c));
                }
                _ => chunk = Some(text.chunk_containing(at)?),
            }
        }
    })
}

/// The chars before byte `before`, nearest first, with their offsets.
pub(crate) fn chars_before(text: &Text, before: usize) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut at = before;
    let mut chunk: Option<(&str, usize)> = None;
    std::iter::from_fn(move || {
        if at == 0 {
            return None;
        }
        loop {
            match chunk {
                Some((s, start)) if start < at && at <= start + s.len() => {
                    let c = s.get(..at - start)?.chars().next_back()?;
                    at -= c.len_utf8();
                    return Some((at, c));
                }
                _ => chunk = Some(text.chunk_containing(at - 1)?),
            }
        }
    })
}

/// `m m`: on a bracket, its match, scanning at most 10 000 chars (Helix's
/// `find_matching_bracket_plaintext`).
pub fn matching_bracket(text: &Text, pos: usize) -> Option<usize> {
    let bracket = char_at(text, pos)?;
    if !is_open_bracket(bracket) && !is_close_bracket(bracket) {
        return None;
    }
    let (open, close) = get_pair(bracket);
    let other = if bracket == open { close } else { open };
    let mut depth = 1;
    let step = |(at, c): (usize, char)| {
        if c == bracket {
            depth += 1;
        } else if c == other {
            if depth == 1 {
                return Some(at);
            }
            depth -= 1;
        }
        None
    };
    if bracket == open {
        chars_from(text, pos + bracket.len_utf8())
            .take(MAX_PLAINTEXT_SCAN)
            .find_map(step)
    } else {
        chars_before(text, pos)
            .take(MAX_PLAINTEXT_SCAN)
            .find_map(step)
    }
}

/// Helix's `find_nth_open_pair`: the `n`th unmatched `open` at or before
/// `pos`.
fn find_nth_open_pair(text: &Text, open: char, close: char, pos: usize, n: usize) -> Option<usize> {
    let first = char_at(text, pos)?;
    let mut chars = chars_before(text, pos + first.len_utf8());
    let (mut at, c) = chars.next()?;
    if c == open {
        return Some(at);
    }
    for _ in 0..n {
        let mut step_over = 0usize;
        loop {
            let (p, c) = chars.next()?;
            at = p;
            if c == close {
                step_over += 1;
            } else if c == open {
                if step_over == 0 {
                    break;
                }
                step_over -= 1;
            }
        }
    }
    Some(at)
}

/// Helix's `find_nth_close_pair`: the `n`th unmatched `close` at or after
/// `pos`.
pub(crate) fn find_nth_close_pair(
    text: &Text,
    open: char,
    close: char,
    pos: usize,
    n: usize,
) -> Option<usize> {
    let mut chars = chars_from(text, pos);
    let (mut at, c) = chars.next()?;
    if c == close {
        return Some(at);
    }
    for _ in 0..n {
        let mut step_over = 0usize;
        loop {
            let (p, c) = chars.next()?;
            at = p;
            if c == open {
                step_over += 1;
            } else if c == close {
                if step_over == 0 {
                    break;
                }
                step_over -= 1;
            }
        }
    }
    Some(at)
}

/// The `n`th `ch` before byte `pos` (Helix's `search::find_nth_prev`).
fn find_nth_prev(text: &Text, ch: char, pos: usize, n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    chars_before(text, pos)
        .filter(|&(_, c)| c == ch)
        .nth(n - 1)
        .map(|(at, _)| at)
}

/// The `n`th `ch` at or after byte `pos` (Helix's `search::find_nth_next`).
fn find_nth_next(text: &Text, ch: char, pos: usize, n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    chars_from(text, pos)
        .filter(|&(_, c)| c == ch)
        .nth(n - 1)
        .map(|(at, _)| at)
}

/// The `n`th pair of `open`/`close` around `pos` (the open and close
/// offsets), without Helix's range checks.
pub(crate) fn nth_pairs(
    text: &Text,
    open: char,
    close: char,
    pos: usize,
    n: usize,
) -> Option<(usize, usize)> {
    if open == close {
        Option::zip(
            find_nth_prev(text, open, pos, n),
            find_nth_next(text, close, pos, n),
        )
    } else {
        Option::zip(
            find_nth_open_pair(text, open, close, pos, n),
            find_nth_close_pair(text, open, close, pos, n),
        )
    }
}

/// Helix's `find_nth_pairs_pos`: the `n`th pair of `ch` around `r`'s
/// cursor, as (anchor, head) in `r`'s direction.
pub fn find_nth_pairs_pos(
    text: &Text,
    ch: char,
    r: Range,
    n: usize,
) -> Result<(usize, usize), PairError> {
    if chars_from(text, 0).nth(1).is_none() {
        return Err(PairError::NotFound);
    }
    if r.end() >= text.byte_len() {
        return Err(PairError::RangeExceedsText);
    }
    let (open, close) = get_pair(ch);
    let pos = mode::cursor_grapheme(text, r).map_err(|_| PairError::NotFound)?;
    if open == close && char_at(text, pos) == Some(open) {
        return Err(PairError::AmbiguousPair);
    }
    let (o, c) = nth_pairs(text, open, close, pos, n).ok_or(PairError::NotFound)?;
    Ok(oriented(r, o, c))
}

/// `(open, close)` as (anchor, head) in `r`'s direction.
pub(crate) fn oriented(r: Range, open: usize, close: usize) -> (usize, usize) {
    if r.head() < r.anchor() {
        (close, open)
    } else {
        (open, close)
    }
}

/// Helix's `find_nth_closest_pairs_plain`: the `skip`th bracket pair
/// enclosing `r`, as (anchor, head) in `r`'s direction.
///
/// Each close bracket that does not close the innermost open one is
/// matched by a backward search, as in Helix; those searches share what
/// they learn, so many unmatched closes cost O(scanned), not O(closes ×
/// scanned) (review of `411cae1`: 32 000 unmatched `)` took 1.6 s). See
/// [`OpenSearch`].
pub(crate) fn find_nth_closest_pairs(
    text: &Text,
    r: Range,
    mut skip: usize,
) -> Result<(usize, usize), PairError> {
    let mut stack: Vec<char> = Vec::with_capacity(2);
    let mut search = OpenSearch::default();
    let pos = r.start();
    let after_start = chars_from(text, pos)
        .next()
        .map_or(pos, |(at, c)| at + c.len_utf8());
    let before_end = chars_before(text, r.end()).next().map_or(0, |(at, _)| at);
    for (close_pos, ch) in chars_from(text, pos) {
        if is_open_bracket(ch) {
            stack.push(ch);
            continue;
        }
        if !is_close_bracket(ch) {
            continue;
        }
        let (open, close) = get_pair(ch);
        if stack.last() == Some(&open) {
            stack.pop();
            continue;
        }
        match search.open_for(text, open, close, close_pos) {
            Some(open_pos) if open_pos <= after_start && close_pos >= before_end => {
                if skip > 1 {
                    skip -= 1;
                    continue;
                }
                return Ok(oriented(r, open_pos, close_pos));
            }
            _ => continue,
        }
    }
    Err(PairError::NotFound)
}

/// Backward searches for the open bracket of a close one
/// ([`find_nth_open_pair`] with `n` = 1: nesting counts only that pair's
/// brackets), sharing results between searches:
/// - a close matched before is a balanced stretch for its pair, so a later
///   search reaching it jumps to its open bracket;
/// - a search that failed from a close fails from any later close of the
///   same pair that reaches it (the stretch before it never has an open
///   bracket at depth 0, and reaching it only adds depth).
#[derive(Default)]
struct OpenSearch {
    /// Close bracket offset → its open bracket's, per search that found it.
    matched: std::collections::HashMap<usize, usize>,
    /// Per close char, the latest close whose search failed.
    failed: Vec<(char, usize)>,
}

impl OpenSearch {
    fn open_for(
        &mut self,
        text: &Text,
        open: char,
        close: char,
        close_pos: usize,
    ) -> Option<usize> {
        let floor = self.failed.iter().find(|f| f.0 == close).map(|f| f.1);
        let mut depth = 0usize;
        let mut chars = chars_before(text, close_pos);
        while let Some((at, ch)) = chars.next() {
            if floor.is_some_and(|f| at <= f) {
                break;
            }
            if ch == close {
                match self.matched.get(&at) {
                    // Its stretch is balanced: continue before its open.
                    Some(&o) => chars = chars_before(text, o),
                    None => depth += 1,
                }
            } else if ch == open {
                if depth == 0 {
                    self.matched.insert(close_pos, at);
                    return Some(at);
                }
                depth -= 1;
            }
        }
        match self.failed.iter_mut().find(|f| f.0 == close) {
            Some(f) => f.1 = f.1.max(close_pos),
            None => self.failed.push((close, close_pos)),
        }
        None
    }
}

/// The search `find_nth_closest_pairs` replaced (a backward search per
/// unmatched close), for its equivalence test.
#[cfg(test)]
pub(crate) fn find_nth_closest_pairs_by_search(
    text: &Text,
    r: Range,
    mut skip: usize,
) -> Result<(usize, usize), PairError> {
    let mut stack: Vec<char> = Vec::with_capacity(2);
    let pos = r.start();
    let after_start = chars_from(text, pos)
        .next()
        .map_or(pos, |(at, c)| at + c.len_utf8());
    let before_end = chars_before(text, r.end()).next().map_or(0, |(at, _)| at);
    for (close_pos, ch) in chars_from(text, pos) {
        if is_open_bracket(ch) {
            stack.push(ch);
            continue;
        }
        if !is_close_bracket(ch) {
            continue;
        }
        let (open, close) = get_pair(ch);
        if stack.last() == Some(&open) {
            stack.pop();
            continue;
        }
        match find_nth_open_pair(text, open, close, close_pos, 1) {
            Some(open_pos) if open_pos <= after_start && close_pos >= before_end => {
                if skip > 1 {
                    skip -= 1;
                    continue;
                }
                return Ok(oriented(r, open_pos, close_pos));
            }
            _ => continue,
        }
    }
    Err(PairError::NotFound)
}

/// Helix's `get_surround_pos`: for each range, the pair of `ch` around it
/// (`None`: the closest bracket pair), `n` levels out, as two positions
/// (open, close) per range; two ranges resolving to one pair overlap.
pub fn surround_positions(
    text: &Text,
    sel: &crate::Selection,
    ch: Option<char>,
    n: usize,
) -> Result<Vec<usize>, PairError> {
    let mut out = Vec::with_capacity(sel.ranges().len() * 2);
    for &r in sel.ranges() {
        let (a, h) = match ch {
            Some(ch) => find_nth_pairs_pos(text, ch, r, n)?,
            None => find_nth_closest_pairs(text, r, n)?,
        };
        let (open, close) = (a.min(h), a.max(h));
        if out.contains(&open) || out.contains(&close) {
            return Err(PairError::CursorOverlap);
        }
        out.extend_from_slice(&[open, close]);
    }
    Ok(out)
}
