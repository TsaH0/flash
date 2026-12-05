// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Ported from Helix (https://github.com/helix-editor/helix), tag 25.07.1,
// commit a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b: helix-core/src/movement.rs
// (word_move, range_to_target, reached_target, is_word_boundary,
// is_long_word_boundary) and helix-core/src/chars.rs (categorize_char,
// char_is_punctuation). The full licence is in LICENSES/MPL-2.0.txt.

//! A naive model of [`super::word`] for property tests: the same Helix
//! structure over a `Vec` of the whole string's graphemes, with indices
//! instead of rope iterators.

use unicode_segmentation::UnicodeSegmentation;

use super::word::{Category, WordTarget, category};

struct G {
    cat: Category,
    ws: bool,
}

fn of(g: &str) -> G {
    let cat = category(g);
    G {
        ws: matches!(cat, Category::Eol | Category::Whitespace),
        cat,
    }
}

fn is_prev(t: WordTarget) -> bool {
    matches!(t, WordTarget::PrevWordStart | WordTarget::PrevLongWordStart)
}

fn reached(t: WordTarget, p: &G, n: &G) -> bool {
    use Category::{Punctuation, Word};
    let long = matches!(
        t,
        WordTarget::NextLongWordStart | WordTarget::PrevLongWordStart | WordTarget::NextLongWordEnd
    );
    let boundary = if long {
        !matches!((p.cat, n.cat), (Word, Punctuation) | (Punctuation, Word)) && p.cat != n.cat
    } else {
        p.cat != n.cat
    };
    let eol = n.cat == Category::Eol;
    match t {
        WordTarget::NextWordStart | WordTarget::NextLongWordStart => boundary && (eol || !n.ws),
        _ => boundary && (!p.ws || eol),
    }
}

/// `word_move` on byte offsets of `s` (grapheme boundaries), returning
/// `(anchor, head)`.
pub(crate) fn word_move_ref(
    s: &str,
    anchor: usize,
    head: usize,
    t: WordTarget,
    count: usize,
) -> (usize, usize) {
    // Grapheme boundaries: bounds[i] is where grapheme i starts.
    let gs: Vec<&str> = s.graphemes(true).collect();
    let mut bounds = vec![0];
    for g in &gs {
        bounds.push(bounds.last().unwrap() + g.len());
    }
    let idx = |b: usize| bounds.iter().position(|&x| x == b).expect("a boundary");
    let n = gs.len();
    let prev = is_prev(t);
    let (a, h) = (idx(anchor), idx(head));
    if (prev && h == 0) || (!prev && h == n) {
        return (anchor, head);
    }
    let mut r = if prev {
        if a < h { (h, h - 1) } else { (h + 1, h) }
    } else if a < h {
        (h - 1, h)
    } else {
        (h, h + 1)
    };
    for _ in 0..count {
        let next = to_target(&gs, t, r);
        if next == r {
            break;
        }
        r = next;
    }
    (bounds[r.0], bounds[r.1])
}

/// Helix's `range_to_target` over grapheme indices.
fn to_target(gs: &[&str], t: WordTarget, (mut anchor, mut head): (usize, usize)) -> (usize, usize) {
    let prev = is_prev(t);
    // The grapheme "behind" the head in the motion's direction, and the
    // ones ahead, in order.
    let mut prev_g: Option<G> = if prev {
        gs.get(head).map(|g| of(g))
    } else {
        head.checked_sub(1).map(|i| of(gs[i]))
    };
    let ahead: Vec<usize> = if prev {
        (0..head).rev().collect()
    } else {
        (head..gs.len()).collect()
    };
    let step = |h: usize| if prev { h - 1 } else { h + 1 };
    let mut i = 0;
    while i < ahead.len() && category(gs[ahead[i]]) == Category::Eol {
        prev_g = Some(of(gs[ahead[i]]));
        head = step(head);
        i += 1;
    }
    if prev_g.as_ref().is_some_and(|p| p.cat == Category::Eol) {
        anchor = head;
    }
    let head_start = head;
    while i < ahead.len() {
        let next = of(gs[ahead[i]]);
        if prev_g.as_ref().is_none_or(|p| reached(t, p, &next)) {
            if head == head_start {
                anchor = head;
            } else {
                break;
            }
        }
        prev_g = Some(next);
        head = step(head);
        i += 1;
    }
    (anchor, head)
}
