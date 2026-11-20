//! Stage 11a T2: the word scanner against the design's tables
//! (docs/superpowers/specs/2026-11-21-stage-11a-design.md §4.2, computed
//! with a direct port of Helix 25.07.1) and against the reference model.

use proptest::prelude::*;

use super::word::{
    Category, WordTarget, align, category, word_move, word_start_after, word_start_before,
};
use super::word_reference::word_move_ref;
use crate::Range;
use crate::strategies::text_strategy;
use crate::text::Text;
use crate::text::reference::RefText;

use WordTarget::*;

/// From `start`, each target in turn gives the range after it.
fn case(text: &str, start: (usize, usize), steps: &[(WordTarget, (usize, usize))]) {
    let t = Text::from(text);
    let mut r = Range::new(start.0, start.1);
    for (i, &(target, want)) in steps.iter().enumerate() {
        r = word_move(&t, r, target, 1).unwrap();
        assert_eq!(
            (r.anchor(), r.head()),
            want,
            "{text:?} from {start:?}, step {i} ({target:?})"
        );
    }
}

#[test]
fn normal_mode_endpoints() {
    case(
        "a b",
        (0, 1),
        &[(NextWordStart, (0, 2)), (NextWordStart, (2, 3))],
    );
    case("a+b", (0, 1), &[(NextWordStart, (1, 2))]);
    case("ab cd", (1, 2), &[(NextWordStart, (1, 3))]);
    case(
        "foo.bar baz",
        (0, 1),
        &[
            (NextWordStart, (0, 3)),
            (NextWordStart, (3, 4)),
            (NextWordStart, (4, 8)),
        ],
    );
    case(
        "ab\ncd",
        (0, 1),
        &[(NextWordStart, (0, 2)), (NextWordStart, (3, 5))],
    );
    case("a\n\nb", (0, 1), &[(NextWordStart, (3, 4))]);
    case(
        "ab",
        (0, 1),
        &[(NextWordStart, (0, 2)), (NextWordStart, (0, 2))],
    );
    case("ab ", (0, 1), &[(NextWordStart, (0, 3))]);
    case(
        "ab cd",
        (0, 1),
        &[(NextWordEnd, (0, 2)), (NextWordEnd, (2, 5))],
    );
    case("a b", (0, 1), &[(NextWordEnd, (1, 3))]);
    case(
        "ab\n\ncd",
        (0, 1),
        &[(NextWordEnd, (0, 2)), (NextWordEnd, (4, 6))],
    );
    case(
        "ab cd",
        (4, 5),
        &[(PrevWordStart, (5, 3)), (PrevWordStart, (3, 0))],
    );
    case("a b", (2, 3), &[(PrevWordStart, (2, 0))]);
    case(
        "x\n    foo",
        (6, 7),
        &[(PrevWordStart, (6, 2)), (PrevWordStart, (1, 0))],
    );
    case("x\n\n\nfoo", (4, 5), &[(PrevWordStart, (1, 0))]);
    case(
        "x\n  \nfoo",
        (5, 6),
        &[(PrevWordStart, (4, 2)), (PrevWordStart, (1, 0))],
    );
    case("foo.bar baz", (0, 1), &[(NextLongWordStart, (0, 8))]);
    case("foo.bar baz", (0, 1), &[(NextLongWordEnd, (0, 7))]);
    case("a+b c", (4, 5), &[(PrevLongWordStart, (4, 0))]);
    case("é b", (0, 2), &[(NextWordStart, (0, 3))]);
    case("日本 語", (0, 3), &[(NextWordStart, (0, 7))]);
    case("日本 語", (7, 10), &[(PrevWordStart, (7, 0))]);
    case("e\u{301} b", (0, 3), &[(NextWordStart, (0, 4))]);
    case(
        "ab\r\ncd",
        (0, 1),
        &[(NextWordStart, (0, 2)), (NextWordStart, (4, 6))],
    );
}

/// Review Focus 3: a count past the last word stops at the end.
#[test]
fn a_count_past_the_last_word_stops_at_the_end() {
    let t = Text::from("ab cd ef");
    let r = word_move(&t, Range::new(3, 4), NextWordStart, 9).unwrap();
    assert_eq!((r.anchor(), r.head()), (6, 8));
    let again = word_move(&t, r, NextWordStart, 1).unwrap();
    assert_eq!((again.anchor(), again.head()), (6, 8));
}

#[test]
fn categories_follow_helix() {
    assert_eq!(category("."), Category::Punctuation);
    assert_eq!(category("+"), Category::Punctuation, "Sm");
    assert_eq!(category("$"), Category::Punctuation, "Sc");
    assert_eq!(category("😀"), Category::Unknown, "So");
    assert_eq!(category("\r\n"), Category::Eol);
    assert_eq!(category("\r"), Category::Eol);
    assert_eq!(category("\t"), Category::Whitespace);
    assert_eq!(category("e\u{301}"), Category::Word);
    assert_eq!(category("_"), Category::Word);
    // `.` then the emoji: a boundary right after the cursor, so `w` from
    // `.` selects the emoji (as `a+b` selects `+`).
    case("a.😀b", (1, 2), &[(NextWordStart, (2, 6))]);
}

fn walk(
    text: &str,
    from: usize,
    n: usize,
    f: fn(&Text, usize, bool) -> Result<usize, crate::text::TextError>,
) -> Vec<usize> {
    let t = Text::from(text);
    let mut p = from;
    (0..n)
        .map(|_| {
            p = f(&t, p, false).unwrap();
            p
        })
        .collect()
}

#[test]
fn insertion_boundaries() {
    assert_eq!(walk("a b", 0, 2, word_start_after), [2, 3]);
    assert_eq!(walk("a b", 3, 2, word_start_before), [2, 0]);
    assert_eq!(walk("foo.bar baz", 0, 4, word_start_after), [3, 4, 8, 11]);
    assert_eq!(walk("foo.bar baz", 11, 4, word_start_before), [8, 4, 3, 0]);
    assert_eq!(walk("ab\ncd", 0, 3, word_start_after), [2, 3, 5]);
    assert_eq!(walk("ab\ncd", 5, 3, word_start_before), [3, 2, 0]);
    assert_eq!(walk("x\n  \nfoo", 0, 3, word_start_after), [1, 4, 5]);
    assert_eq!(walk("a  b", 0, 2, word_start_after), [3, 4]);
    // At the edges they stay.
    assert_eq!(walk("ab", 2, 1, word_start_after), [2]);
    assert_eq!(walk("ab", 0, 1, word_start_before), [0]);
    // Long words: punctuation joins the word.
    let t = Text::from("foo.bar baz");
    assert_eq!(word_start_after(&t, 0, true).unwrap(), 8);
}

const TARGETS: [WordTarget; 6] = [
    NextWordStart,
    PrevWordStart,
    NextWordEnd,
    NextLongWordStart,
    PrevLongWordStart,
    NextLongWordEnd,
];

proptest! {
    #[test]
    fn scanner_matches_reference(s in text_strategy(20), count in 1usize..=3) {
        let t = Text::from(s.as_str());
        let bounds = RefText::new(&s).grapheme_boundaries();
        // `word_move` reads the anchor only through `anchor < head`, so a
        // point, an anchor before the head and one after it cover every
        // start.
        let len = s.len();
        for &h in &bounds {
            for a in [h, 0, len] {
                for target in TARGETS {
                    let got = word_move(&t, Range::new(a, h), target, count).unwrap();
                    let want = word_move_ref(&s, a, h, target, count);
                    prop_assert_eq!((got.anchor(), got.head()), want, "{:?} from ({}, {}) x{}", target, a, h, count);
                    prop_assert!(bounds.contains(&got.anchor()) && bounds.contains(&got.head()));
                }
            }
        }
    }
}

/// Owner's review of 11a (P2): ends inside a cluster widen outward, the
/// direction kept; a point goes to its cluster's start.
#[test]
fn align_widens_to_whole_clusters() {
    let t = Text::from("a\u{301} b\r\nc");
    let a = |anchor, head| {
        let r = align(&t, Range::new(anchor, head)).unwrap();
        (r.anchor(), r.head())
    };
    assert_eq!(a(0, 1), (0, 3), "forward: the end up");
    assert_eq!(a(1, 0), (3, 0), "backward: the anchor up");
    assert_eq!(a(1, 1), (0, 0), "a point: the cluster's start");
    assert_eq!(a(4, 6), (4, 7), "an end inside the CRLF");
    assert_eq!(a(6, 6), (5, 5));
    assert_eq!(a(0, 4), (0, 4), "aligned: unchanged");
}
