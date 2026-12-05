// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Ported from Helix (https://github.com/helix-editor/helix), tag 25.07.1,
// commit a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b: helix-core/src/movement.rs
// (word_move, range_to_target, reached_target, is_word_boundary,
// is_long_word_boundary) and helix-core/src/chars.rs (categorize_char,
// char_is_punctuation). The full licence is in LICENSES/MPL-2.0.txt.

//! Word motion (Stage 11a): Helix's word scanner, on grapheme clusters
//! and byte offsets.
//!
//! A grapheme's [`Category`] is its first char's, by Helix's rule: a line
//! ending (`\n`, `\r`, so `\r\n` too), other whitespace, a word char
//! (alphanumeric or `_`), punctuation (the Unicode punctuation categories
//! and the math, currency and modifier symbols), or anything else
//! (`Unknown`, emoji for one). Helix categorises single chars, so a
//! combining mark splits a word there; here a whole cluster has one
//! category. Dragon's line model ends lines only at `\n` (DECISIONS 003),
//! so the line endings are `\n` and `\r`; Helix's other Unicode line
//! breaks are whitespace here.
//!
//! [`word_move`] is Helix's `word_move`: the selection a normal-mode word
//! key makes from a block cursor. [`word_start_after`] and
//! [`word_start_before`] are insertion points for insert mode: the next or
//! previous position where a word starts.

use std::borrow::Cow;

use unicode_general_category::{GeneralCategory, get_general_category};

use crate::Range;
use crate::text::{Direction, Graphemes, Text, TextError};

/// What a word motion goes to (Helix's `WordMotionTarget`, without the
/// sub-word and previous-end targets, which no key uses).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordTarget {
    NextWordStart,
    PrevWordStart,
    NextWordEnd,
    NextLongWordStart,
    PrevLongWordStart,
    NextLongWordEnd,
}

impl WordTarget {
    fn is_prev(self) -> bool {
        matches!(
            self,
            WordTarget::PrevWordStart | WordTarget::PrevLongWordStart
        )
    }

    fn is_long(self) -> bool {
        matches!(
            self,
            WordTarget::NextLongWordStart
                | WordTarget::PrevLongWordStart
                | WordTarget::NextLongWordEnd
        )
    }
}

/// A grapheme's category (Helix's `CharCategory`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Category {
    Eol,
    Whitespace,
    Word,
    Punctuation,
    Unknown,
}

/// The category of `grapheme`: its first char's.
pub(crate) fn category(grapheme: &str) -> Category {
    let Some(c) = grapheme.chars().next() else {
        return Category::Unknown;
    };
    if c == '\n' || c == '\r' {
        Category::Eol
    } else if c.is_whitespace() {
        Category::Whitespace
    } else if c.is_alphanumeric() || c == '_' {
        Category::Word
    } else if is_punctuation(c) {
        Category::Punctuation
    } else {
        Category::Unknown
    }
}

/// Helix's `char_is_punctuation`.
fn is_punctuation(c: char) -> bool {
    use GeneralCategory::*;
    matches!(
        get_general_category(c),
        OtherPunctuation
            | OpenPunctuation
            | ClosePunctuation
            | InitialPunctuation
            | FinalPunctuation
            | ConnectorPunctuation
            | DashPunctuation
            | MathSymbol
            | CurrencySymbol
            | ModifierSymbol
    )
}

/// A grapheme as the scanner sees it.
#[derive(Clone, Copy)]
struct G {
    cat: Category,
    /// Its first char is whitespace (line endings included).
    ws: bool,
}

impl G {
    fn of(g: &str) -> G {
        let cat = category(g);
        G {
            cat,
            ws: matches!(cat, Category::Eol | Category::Whitespace),
        }
    }
}

/// Helix's `reached_target` for the targets here.
fn reached(target: WordTarget, prev: G, next: G) -> bool {
    use Category::{Punctuation, Word};
    let boundary = if target.is_long() {
        !matches!(
            (prev.cat, next.cat),
            (Word, Punctuation) | (Punctuation, Word)
        ) && prev.cat != next.cat
    } else {
        prev.cat != next.cat
    };
    let eol = next.cat == Category::Eol;
    match target {
        WordTarget::NextWordStart | WordTarget::NextLongWordStart => boundary && (eol || !next.ws),
        WordTarget::NextWordEnd
        | WordTarget::NextLongWordEnd
        | WordTarget::PrevWordStart
        | WordTarget::PrevLongWordStart => boundary && (!prev.ws || eol),
    }
}

fn opposite(d: Direction) -> Direction {
    match d {
        Direction::Forward => Direction::Backward,
        Direction::Backward => Direction::Forward,
    }
}

/// The next grapheme from `it` and the boundary after it.
fn step(it: &mut Graphemes<'_>) -> Option<(G, usize)> {
    let g: Cow<'_, str> = it.next()?;
    Some((G::of(&g), Graphemes::position(it)))
}

/// `range` widened to grapheme boundaries, its direction kept: the lower
/// end down to its cluster's start, the upper end up to its cluster's
/// end; a point inside a cluster goes to the cluster's start. A selection
/// can end inside a cluster (a regex search matching the `a` of a
/// decomposed `á`); the scanner works on whole clusters (owner review of
/// 11a). O(log n).
pub fn align(text: &Text, range: Range) -> Result<Range, TextError> {
    let floor = |p: usize| -> Result<usize, TextError> {
        if text.is_grapheme_boundary(p) {
            Ok(p)
        } else {
            text.move_graphemes(p, 1, Direction::Backward)
        }
    };
    let ceil = |p: usize| -> Result<usize, TextError> {
        if text.is_grapheme_boundary(p) {
            Ok(p)
        } else {
            text.move_graphemes(p, 1, Direction::Forward)
        }
    };
    let (anchor, head) = (range.anchor(), range.head());
    text.check_offset(anchor)?;
    text.check_offset(head)?;
    Ok(match anchor.cmp(&head) {
        std::cmp::Ordering::Equal => Range::point(floor(head)?),
        std::cmp::Ordering::Less => Range::new(floor(anchor)?, ceil(head)?),
        std::cmp::Ordering::Greater => Range::new(ceil(anchor)?, floor(head)?),
    })
}

/// Helix's `word_move`: the selection a word key makes from `range` (a
/// block cursor's semantics), `count` times, stopping early when a step
/// changes nothing. `range` is first [aligned](align) to graphemes.
/// O(graphemes crossed · log n).
pub fn word_move(
    text: &Text,
    range: Range,
    target: WordTarget,
    count: usize,
) -> Result<Range, TextError> {
    let range = align(text, range)?;
    let (anchor, head) = (range.anchor(), range.head());
    let prev = target.is_prev();
    if (prev && head == 0) || (!prev && head == text.byte_len()) {
        return Ok(range);
    }
    let next_b = |p| text.move_graphemes(p, 1, Direction::Forward);
    let prev_b = |p| text.move_graphemes(p, 1, Direction::Backward);
    let mut r = match (prev, anchor < head) {
        (true, true) => (head, prev_b(head)?),
        (true, false) => (next_b(head)?, head),
        (false, true) => (prev_b(head)?, head),
        (false, false) => (head, next_b(head)?),
    };
    for _ in 0..count {
        let next = range_to_target(text, target, r)?;
        if next == r {
            break;
        }
        r = next;
    }
    Ok(Range::new(r.0, r.1))
}

/// Helix's `range_to_target`: from `(anchor, head)`, to the next target.
fn range_to_target(
    text: &Text,
    target: WordTarget,
    (mut anchor, mut head): (usize, usize),
) -> Result<(usize, usize), TextError> {
    let dir = if target.is_prev() {
        Direction::Backward
    } else {
        Direction::Forward
    };
    // The grapheme behind the head in the motion's direction.
    let mut prev_g = text
        .graphemes(head, opposite(dir))?
        .next()
        .map(|g| G::of(&g));
    let mut ahead = text.graphemes(head, dir)?;
    // Skip any initial line endings.
    let mut pending = None;
    while let Some((g, at)) = step(&mut ahead) {
        if g.cat == Category::Eol {
            prev_g = Some(g);
            head = at;
        } else {
            pending = Some((g, at));
            break;
        }
    }
    if prev_g.is_some_and(|p| p.cat == Category::Eol) {
        anchor = head;
    }
    let head_start = head;
    let mut next = pending;
    while let Some((g, at)) = next {
        if prev_g.is_none_or(|p| reached(target, p, g)) {
            if head == head_start {
                anchor = head;
            } else {
                break;
            }
        }
        prev_g = Some(g);
        head = at;
        next = step(&mut ahead);
    }
    Ok((anchor, head))
}

/// The next insertion point after `pos` where a word (a WORD if `long`)
/// starts, or the end of the text: a position with Helix's word-start
/// test true between the graphemes on either side of it.
pub fn word_start_after(text: &Text, pos: usize, long: bool) -> Result<usize, TextError> {
    let target = if long {
        WordTarget::NextLongWordStart
    } else {
        WordTarget::NextWordStart
    };
    let mut prev_g = text
        .graphemes(pos, Direction::Backward)?
        .next()
        .map(|g| G::of(&g));
    let mut it = text.graphemes(pos, Direction::Forward)?;
    let mut at = pos;
    while let Some((g, after)) = step(&mut it) {
        if at > pos && prev_g.is_some_and(|p| reached(target, p, g)) {
            return Ok(at);
        }
        prev_g = Some(g);
        at = after;
    }
    Ok(at)
}

/// The previous insertion point before `pos` where a word (a WORD if
/// `long`) starts, or the start of the text.
pub fn word_start_before(text: &Text, pos: usize, long: bool) -> Result<usize, TextError> {
    let target = if long {
        WordTarget::NextLongWordStart
    } else {
        WordTarget::NextWordStart
    };
    let mut it = text.graphemes(pos, Direction::Backward)?;
    // The grapheme after the candidate point, and where it starts.
    let Some((mut after, mut at)) = step(&mut it) else {
        return Ok(0);
    };
    while let Some((before, start)) = step(&mut it) {
        if reached(target, before, after) {
            return Ok(at);
        }
        after = before;
        at = start;
    }
    Ok(at)
}
