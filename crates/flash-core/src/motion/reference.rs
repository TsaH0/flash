//! Naive `String` model for word and vertical motion: whole-string grapheme
//! segmentation and the `RefText` line model, no rope, no laziness.

use std::num::NonZeroU8;

use unicode_segmentation::UnicodeSegmentation;

use crate::text::Direction;
use crate::text::reference::RefText;
use crate::width::grapheme_width;

/// Word motion from `head`, a grapheme boundary of `s`: insertion points
/// (Stage 11a), `count` times to the next (previous) word start or the
/// text's edge. A word start is a boundary between two graphemes where
/// the categories differ and the second is a line ending or not
/// whitespace (the word scanner's test, written out here over the whole
/// string).
pub(crate) fn word_naive(s: &str, head: usize, count: usize, dir: Direction) -> usize {
    use crate::motion::word::{Category, category};
    let gs: Vec<&str> = s.graphemes(true).collect();
    let mut starts = vec![0];
    let mut at = 0;
    for w in gs.windows(2) {
        at += w[0].len();
        let (p, n) = (category(w[0]), category(w[1]));
        let ws = matches!(n, Category::Whitespace);
        if p != n && !ws {
            starts.push(at);
        }
    }
    starts.push(s.len());
    let mut pos = head;
    for _ in 0..count {
        let next = match dir {
            Direction::Forward => starts.iter().copied().find(|&q| q > pos),
            Direction::Backward => starts.iter().rev().copied().find(|&q| q < pos),
        };
        match next {
            Some(q) => pos = q,
            None => break,
        }
    }
    pos
}

fn column_naive(s: &str, from: usize, to: usize, tab: NonZeroU8) -> usize {
    s[from..to]
        .graphemes(true)
        .fold(0, |col, g| col + grapheme_width(g, col, tab))
}

/// Vertical motion from `head` (a grapheme boundary): new head and goal.
pub(crate) fn vertical_naive(
    s: &str,
    head: usize,
    goal: Option<usize>,
    count: usize,
    dir: Direction,
    tab: NonZeroU8,
) -> (usize, usize) {
    let t = RefText::new(s);
    let line = t.line_of_offset(head).unwrap();
    let goal = goal.unwrap_or_else(|| column_naive(s, t.line_start(line).unwrap(), head, tab));
    let target = match dir {
        Direction::Forward => (line + count).min(t.line_count() - 1),
        Direction::Backward => line.saturating_sub(count),
    };
    let content = t.line_range(target).unwrap();
    let mut col = 0;
    for (off, g) in s[content.clone()].grapheme_indices(true) {
        let w = grapheme_width(g, col, tab);
        if w > 0 && col <= goal && goal < col + w {
            return (content.start + off, goal);
        }
        col += w;
    }
    (content.end, goal)
}
