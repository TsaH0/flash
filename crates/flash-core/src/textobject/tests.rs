//! Helix 25.07.1's own tests for text objects, pairs and paragraph moves
//! (`core-textobject.rs.txt`, `core-movement.rs.txt`), translated to byte
//! offsets, plus the owner's seek rule (Stage 11b-2, DECISIONS 079).
//! Cases where the seek rule changes Helix's answer say so.

use super::pairs::{PairError, find_nth_pairs_pos, matching_bracket};
use super::paragraph::{next_paragraph, prev_paragraph};
use super::*;
use crate::{Range, Text};

/// Helix's test notation: `#[` and `]#` around the range, `|` at the
/// head (`#[ab|]#` forward, `#[|ab]#` backward, `#[|]#` a point).
fn parse(marked: &str) -> (String, Range) {
    let open = marked.find("#[").expect("#[");
    let close = marked.find("]#").expect("]#");
    let inner = &marked[open + 2..close];
    let bar = inner.find('|').expect("|");
    let body = inner.replace('|', "");
    let text = format!("{}{}{}", &marked[..open], body, &marked[close + 2..]);
    let (start, end) = (open, open + body.len());
    let range = if bar == 0 && !body.is_empty() {
        Range::new(end, start)
    } else {
        Range::new(start, end)
    };
    (text, range)
}

/// (cursor, object, expected (anchor, head)) cases for one sample.
type WordCases<'a> = &'a [(usize, Object, (usize, usize))];
/// The same, with the pair char and the count.
type PairCases<'a> = &'a [(usize, Object, (usize, usize), char, usize)];

fn print(text: &str, r: Range) -> String {
    let (s, e) = (r.start(), r.end());
    if r.head() < r.anchor() {
        format!("{}#[|{}]#{}", &text[..s], &text[s..e], &text[e..])
    } else {
        format!("{}#[{}|]#{}", &text[..s], &text[s..e], &text[e..])
    }
}

#[test]
fn notation_round_trips() {
    for m in ["#[|]#", "a#[b|]#c", "a#[|bc]#", "#[ab\n|]#"] {
        let (t, r) = parse(m);
        assert_eq!(print(&t, r), m);
    }
}

#[test]
fn helix_word_objects() {
    use Object::{Around, Inside};
    let tests: &[(&str, WordCases)] = &[
        (
            "cursor at beginning of doc",
            &[(0, Inside, (0, 6)), (0, Around, (0, 7))],
        ),
        (
            "cursor at middle of word",
            &[
                (13, Inside, (10, 16)),
                (10, Inside, (10, 16)),
                (15, Inside, (10, 16)),
                (13, Around, (10, 17)),
                (10, Around, (10, 17)),
                (15, Around, (10, 17)),
            ],
        ),
        (
            "cursor between word whitespace",
            &[(6, Inside, (6, 6)), (6, Around, (6, 6))],
        ),
        (
            "cursor on word before newline\n",
            &[
                (22, Inside, (22, 29)),
                (28, Inside, (22, 29)),
                (25, Inside, (22, 29)),
                (22, Around, (21, 29)),
                (28, Around, (21, 29)),
                (25, Around, (21, 29)),
            ],
        ),
        (
            "cursor on newline\nnext line",
            &[(17, Inside, (17, 17)), (17, Around, (17, 17))],
        ),
        (
            "cursor on word after newline\nnext line",
            &[
                (29, Inside, (29, 33)),
                (30, Inside, (29, 33)),
                (32, Inside, (29, 33)),
                (29, Around, (29, 34)),
                (30, Around, (29, 34)),
                (32, Around, (29, 34)),
            ],
        ),
        (
            "cursor on #$%:;* punctuation",
            &[
                (13, Inside, (10, 16)),
                (10, Inside, (10, 16)),
                (15, Inside, (10, 16)),
                (13, Around, (10, 17)),
                (10, Around, (10, 17)),
                (15, Around, (10, 17)),
            ],
        ),
        (
            "cursor on punc%^#$:;.tuation",
            &[
                (14, Inside, (14, 21)),
                (20, Inside, (14, 21)),
                (17, Inside, (14, 21)),
                (14, Around, (14, 21)),
                (20, Around, (14, 21)),
                (17, Around, (14, 21)),
            ],
        ),
        (
            "cursor in   extra whitespace",
            &[
                (9, Inside, (9, 9)),
                (10, Inside, (10, 10)),
                (11, Inside, (11, 11)),
                (9, Around, (9, 9)),
                (10, Around, (10, 10)),
                (11, Around, (11, 11)),
            ],
        ),
        (
            "cursor on word   with extra whitespace",
            &[(11, Inside, (10, 14)), (11, Around, (10, 17))],
        ),
        (
            "cursor at end with extra   whitespace",
            &[(28, Inside, (27, 37)), (28, Around, (24, 37))],
        ),
        (
            "cursor at end of doc",
            &[(19, Inside, (17, 20)), (19, Around, (16, 20))],
        ),
    ];
    for &(sample, cases) in tests {
        let text = Text::from(sample);
        for &(pos, object, (a, h)) in cases {
            let got = word(&text, Range::new(pos, pos + 1), object, false).unwrap();
            assert_eq!(got, Range::new(a, h), "{sample:?} at {pos} {object:?}");
        }
    }
}

#[test]
fn word_objects_are_grapheme_aware() {
    // `é` decomposed: two chars, one grapheme, one word.
    let text = Text::from("ab e\u{301}x cd");
    let got = word(&text, Range::new(3, 4), Object::Inside, false).unwrap();
    assert_eq!((got.start(), got.end()), (3, 7));
}

#[test]
fn helix_paragraph_objects() {
    let inside1 = [
        ("#[|]#", "#[|]#"),
        ("firs#[t|]#\n\nparagraph\n\n", "#[first\n|]#\nparagraph\n\n"),
        (
            "second\n\npa#[r|]#agraph\n\n",
            "second\n\n#[paragraph\n|]#\n",
        ),
        ("#[f|]#irst char\n\n", "#[first char\n|]#\n"),
        ("last char\n#[\n|]#", "#[last char\n|]#\n"),
        (
            "empty to line\n#[\n|]#paragraph boundary\n\n",
            "empty to line\n\n#[paragraph boundary\n|]#\n",
        ),
        (
            "line to empty\n\n#[p|]#aragraph boundary\n\n",
            "line to empty\n\n#[paragraph boundary\n|]#\n",
        ),
    ];
    let inside2 = [
        (
            "last two\n\n#[p|]#aragraph\n\nwithout whitespaces\n\n",
            "last two\n\n#[paragraph\n\nwithout whitespaces\n|]#\n",
        ),
        (
            "last two\n#[\n|]#paragraph\n\nwithout whitespaces\n\n",
            "last two\n\n#[paragraph\n\nwithout whitespaces\n|]#\n",
        ),
    ];
    let around1 = [
        ("#[|]#", "#[|]#"),
        ("firs#[t|]#\n\nparagraph\n\n", "#[first\n\n|]#paragraph\n\n"),
        (
            "second\n\npa#[r|]#agraph\n\n",
            "second\n\n#[paragraph\n\n|]#",
        ),
        ("#[f|]#irst char\n\n", "#[first char\n\n|]#"),
        ("last char\n#[\n|]#", "#[last char\n\n|]#"),
        (
            "empty to line\n#[\n|]#paragraph boundary\n\n",
            "empty to line\n\n#[paragraph boundary\n\n|]#",
        ),
        (
            "line to empty\n\n#[p|]#aragraph boundary\n\n",
            "line to empty\n\n#[paragraph boundary\n\n|]#",
        ),
    ];
    for (cases, object, count) in [
        (&inside1[..], Object::Inside, 1),
        (&inside2[..], Object::Inside, 2),
        (&around1[..], Object::Around, 1),
    ] {
        for &(before, expected) in cases {
            let (s, r) = parse(before);
            let text = Text::from(s.as_str());
            let got = paragraph(&text, r, object, count).unwrap();
            assert_eq!(print(&s, got), expected, "{before:?} {object:?} {count}");
        }
    }
}

#[test]
fn helix_pair_objects_with_the_seek_rule() {
    use Object::{Around, Inside};
    // (cursor, object, expected (anchor, head), char, count). Cases where
    // the seek rule differs from Helix are marked: Helix leaves the range.
    let tests: &[(&str, PairCases)] = &[
        (
            "simple (single) surround pairs",
            &[
                // seek: Helix (3, 3)
                (3, Inside, (8, 14), '(', 1),
                (7, Inside, (8, 14), ')', 1),
                (10, Inside, (8, 14), '(', 1),
                (14, Inside, (8, 14), ')', 1),
                // seek: Helix (3, 3)
                (3, Around, (7, 15), '(', 1),
                (7, Around, (7, 15), ')', 1),
                (10, Around, (7, 15), '(', 1),
                (14, Around, (7, 15), ')', 1),
            ],
        ),
        (
            "samexx 'single' surround pairs",
            &[
                // seek: Helix (3, 3)
                (3, Inside, (8, 14), '\'', 1),
                // on a delimiter, its pair: Helix (7, 7)
                (7, Inside, (8, 14), '\'', 1),
                (10, Inside, (8, 14), '\'', 1),
                // on a delimiter, its pair: Helix (14, 14)
                (14, Inside, (8, 14), '\'', 1),
                (3, Around, (7, 15), '\'', 1),
                (7, Around, (7, 15), '\'', 1),
                (10, Around, (7, 15), '\'', 1),
                (14, Around, (7, 15), '\'', 1),
            ],
        ),
        (
            "(nested (surround (pairs)) 3 levels)",
            &[
                (0, Inside, (1, 35), '(', 1),
                (6, Inside, (1, 35), ')', 1),
                (8, Inside, (9, 25), '(', 1),
                (8, Inside, (9, 35), ')', 2),
                (20, Inside, (9, 25), '(', 2),
                (20, Inside, (1, 35), ')', 3),
                (0, Around, (0, 36), '(', 1),
                (6, Around, (0, 36), ')', 1),
                (8, Around, (8, 26), '(', 1),
                (8, Around, (8, 36), ')', 2),
                (20, Around, (8, 26), '(', 2),
                (20, Around, (0, 36), ')', 3),
            ],
        ),
        (
            "(mixed {surround [pair] same} line)",
            &[
                (2, Inside, (1, 34), '(', 1),
                (9, Inside, (8, 28), '{', 1),
                (18, Inside, (18, 22), '[', 1),
                (2, Around, (0, 35), '(', 1),
                (9, Around, (7, 29), '{', 1),
                (18, Around, (17, 23), '[', 1),
            ],
        ),
        (
            "(stepped (surround) pairs (should) skip)",
            &[(22, Inside, (1, 39), '(', 1), (22, Around, (0, 40), '(', 1)],
        ),
        (
            "[surround pairs{\non different]\nlines}",
            &[
                (7, Inside, (1, 29), '[', 1),
                (15, Inside, (16, 36), '{', 1),
                (7, Around, (0, 30), '[', 1),
                (15, Around, (15, 37), '{', 1),
            ],
        ),
    ];
    for &(sample, cases) in tests {
        let text = Text::from(sample);
        for &(pos, object, (a, h), ch, count) in cases {
            let got = pair_seek(&text, Range::point(pos), object, ch, count)
                .unwrap()
                .unwrap_or(Range::point(pos));
            assert_eq!(
                got,
                Range::new(a, h),
                "{sample:?} at {pos} {object:?} {ch:?} {count}"
            );
        }
    }
}

fn seek(s: &str, pos: usize, object: Object, ch: char) -> Option<String> {
    let text = Text::from(s);
    pair_seek(&text, Range::new(pos, pos + 1), object, ch, 1)
        .unwrap()
        .map(|r| s[r.start()..r.end()].to_owned())
}

/// Review Focus 1: the seek never looks back.
#[test]
fn seek_skips_back() {
    assert_eq!(seek("(a) x (b)", 4, Object::Inside, '('), Some("b".into()));
    assert_eq!(
        seek("(a) x (b)", 4, Object::Around, '('),
        Some("(b)".into())
    );
    assert_eq!(
        seek("(a) x", 4, Object::Inside, '('),
        None,
        "only one before"
    );
}

#[test]
fn seek_stays_on_the_line() {
    assert_eq!(seek("x\n(b)", 0, Object::Inside, '('), None);
    assert_eq!(seek("x \"\n\"", 0, Object::Inside, '"'), None, "quotes too");
}

#[test]
fn inside_wins_over_seek() {
    assert_eq!(
        seek("((a) x (b))", 5, Object::Inside, '('),
        Some("(a) x (b)".into())
    );
}

#[test]
fn nested_count() {
    let text = Text::from("((a))");
    let r = pair_seek(&text, Range::new(2, 3), Object::Inside, '(', 2)
        .unwrap()
        .unwrap();
    assert_eq!((r.start(), r.end()), (1, 4));
}

#[test]
fn quotes_by_parity() {
    let s = r#"a "b" c "d""#;
    assert_eq!(
        seek(s, 6, Object::Inside, '"'),
        Some("d".into()),
        "after `c`: seek"
    );
    assert_eq!(
        seek(s, 4, Object::Inside, '"'),
        Some("b".into()),
        "on the closing quote"
    );
    assert_eq!(
        seek(s, 2, Object::Inside, '"'),
        Some("b".into()),
        "on the opening quote"
    );
    assert_eq!(seek(s, 3, Object::Inside, '"'), Some("b".into()), "inside");
    assert_eq!(seek(s, 8, Object::Around, '"'), Some("\"d\"".into()));
    assert_eq!(
        seek(r#"a "b"#, 0, Object::Inside, '"'),
        None,
        "an unpaired quote"
    );
}

#[test]
fn quotes_skip_escapes() {
    let s = r#""a\"b" c"#;
    assert_eq!(seek(s, 1, Object::Inside, '"'), Some(r#"a\"b"#.into()));
    // An even run of backslashes does not escape: `"a\\"` ends at the quote.
    let s = r#""a\\" c "d""#;
    assert_eq!(seek(s, 1, Object::Inside, '"'), Some(r#"a\\"#.into()));
    assert_eq!(seek(s, 6, Object::Inside, '"'), Some("d".into()));
}

#[test]
fn no_pair_on_the_line() {
    assert_eq!(seek("abc def", 1, Object::Inside, '('), None);
    assert_eq!(seek("abc def", 1, Object::Inside, '"'), None);
}

#[test]
fn closest_pair_is_brackets_only() {
    let text = Text::from(r#"("x")"#);
    let r = closest_pair(&text, Range::new(2, 3), Object::Inside, 1)
        .unwrap()
        .unwrap();
    assert_eq!(
        (r.start(), r.end()),
        (1, 4),
        "the parentheses, not the quotes"
    );
    let r = closest_pair(&text, Range::new(2, 3), Object::Around, 1)
        .unwrap()
        .unwrap();
    assert_eq!((r.start(), r.end()), (0, 5));
    assert_eq!(
        closest_pair(&Text::from("abc"), Range::new(1, 2), Object::Inside, 1).unwrap(),
        None
    );
}

#[test]
fn matching_brackets_plain_text() {
    let text = Text::from("a (b [c] d) e");
    assert_eq!(matching_bracket(&text, 2), Some(10));
    assert_eq!(matching_bracket(&text, 10), Some(2));
    assert_eq!(matching_bracket(&text, 5), Some(7));
    assert_eq!(matching_bracket(&text, 0), None, "not on a bracket");
    // Helix's MAX_PLAINTEXT_SCAN: at most 10 000 chars after the bracket.
    let at = |gap: usize| {
        let s = format!("({})", "x".repeat(gap));
        matching_bracket(&Text::from(s.as_str()), 0)
    };
    assert_eq!(at(9_999), Some(10_000));
    assert_eq!(at(10_000), None);
}

#[test]
fn same_char_pairs_refuse_a_cursor_on_one_for_surround() {
    // Surround keeps Helix's rule (only `m i`/`m a` take the seek rule).
    let text = Text::from(r#"x "a" y"#);
    assert_eq!(
        find_nth_pairs_pos(&text, '"', Range::new(2, 3), 1),
        Err(PairError::AmbiguousPair)
    );
    assert_eq!(
        find_nth_pairs_pos(&text, '"', Range::new(3, 4), 1),
        Ok((2, 4))
    );
}

#[test]
fn helix_paragraph_moves() {
    let prev1 = [
        ("#[|]#", "#[|]#"),
        ("#[s|]#tart at\nfirst char\n", "#[|s]#tart at\nfirst char\n"),
        ("start at\nlast char#[\n|]#", "#[|start at\nlast char\n]#"),
        (
            "goto\nfirst\n\n#[p|]#aragraph",
            "#[|goto\nfirst\n\n]#paragraph",
        ),
        (
            "goto\nfirst\n#[\n|]#paragraph",
            "#[|goto\nfirst\n\n]#paragraph",
        ),
        (
            "goto\nsecond\n\np#[a|]#ragraph",
            "goto\nsecond\n\n#[|pa]#ragraph",
        ),
        (
            "here\n\nhave\nmultiple\nparagraph\n\n\n\n\n#[|]#",
            "here\n\n#[|have\nmultiple\nparagraph\n\n\n\n\n]#",
        ),
    ];
    let prev2 = [
        (
            "on#[e|]#\n\ntwo\n\nthree\n\n",
            "#[|one]#\n\ntwo\n\nthree\n\n",
        ),
        (
            "one\n\ntwo\n\nth#[r|]#ee\n\n",
            "one\n\n#[|two\n\nthr]#ee\n\n",
        ),
    ];
    let prev_extend = [
        (
            "one\n\n#[|two\n\n]#three\n\n",
            "#[|one\n\ntwo\n\n]#three\n\n",
        ),
        (
            "#[|one\n\ntwo\n\n]#three\n\n",
            "#[|one\n\ntwo\n\n]#three\n\n",
        ),
    ];
    let next1 = [
        ("#[|]#", "#[|]#"),
        ("#[s|]#tart at\nfirst char\n", "#[start at\nfirst char\n|]#"),
        ("start at\nlast char#[\n|]#", "start at\nlast char#[\n|]#"),
        (
            "a\nb\n\n#[g|]#oto\nthird\n\nparagraph",
            "a\nb\n\n#[goto\nthird\n\n|]#paragraph",
        ),
        (
            "a\nb\n#[\n|]#goto\nthird\n\nparagraph",
            "a\nb\n\n#[goto\nthird\n\n|]#paragraph",
        ),
        // Helix's own literal here expects "a\nb#[\n\n|]#goto…", whose text
        // has one newline fewer than its input, so no reading of the
        // notation can satisfy it; this is `move_next_paragraph` traced by
        // hand on the input (the cursor on line 1's newline, to line 4).
        (
            "a\nb#[\n|]#\n\ngoto\nsecond\n\nparagraph",
            "a\nb#[\n\n\n|]#goto\nsecond\n\nparagraph",
        ),
        (
            "here\n\nhave\n#[m|]#ultiple\nparagraph\n\n\n\n\n",
            "here\n\nhave\n#[multiple\nparagraph\n\n\n\n\n|]#",
        ),
        (
            "#[t|]#ext\n\n\nafter two blank lines\n\nmore text\n",
            "#[text\n\n\n|]#after two blank lines\n\nmore text\n",
        ),
        (
            "#[text\n\n\n|]#after two blank lines\n\nmore text\n",
            "text\n\n\n#[after two blank lines\n\n|]#more text\n",
        ),
    ];
    let next2 = [
        (
            "one\n\ntwo\n\nth#[r|]#ee\n\n",
            "one\n\ntwo\n\nth#[ree\n\n|]#",
        ),
        (
            "on#[e|]#\n\ntwo\n\nthree\n\n",
            "on#[e\n\ntwo\n\n|]#three\n\n",
        ),
    ];
    let next_extend = [
        (
            "one\n\n#[two\n\n|]#three\n\n",
            "one\n\n#[two\n\nthree\n\n|]#",
        ),
        (
            "one\n\n#[two\n\nthree\n\n|]#",
            "one\n\n#[two\n\nthree\n\n|]#",
        ),
    ];
    type Move = fn(&Text, Range, usize, bool) -> Result<Range, crate::TextError>;
    type Run<'a> = (&'a [(&'a str, &'a str)], Move, usize, bool);
    let runs: [Run; 6] = [
        (&prev1, prev_paragraph, 1, false),
        (&prev2, prev_paragraph, 2, false),
        (&prev_extend, prev_paragraph, 1, true),
        (&next1, next_paragraph, 1, false),
        (&next2, next_paragraph, 2, false),
        (&next_extend, next_paragraph, 1, true),
    ];
    for (cases, f, count, extend) in runs {
        for &(before, expected) in cases {
            let (s, r) = parse(before);
            let text = Text::from(s.as_str());
            let got = f(&text, r, count, extend).unwrap();
            assert_eq!(
                print(&s, got),
                expected,
                "{before:?} count {count} extend {extend}"
            );
        }
    }
}

/// Review of `9a8af5b`: `seek_bracket` searched forward from each opener
/// on the line in turn, quadratic in unmatched openers (16 000 `(` took
/// 140 ms in release). One pass with a stack finds the same pair.
mod seek_bracket_one_pass {
    use super::super::{seek_bracket, seek_bracket_by_search};
    use crate::Text;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn equals_searching_from_each_opener(
            s in "[()x\\n]{1,40}",
            cursor in any::<prop::sample::Index>(),
        ) {
            let text = Text::from(s.as_str());
            let cursor = cursor.index(s.len());
            prop_assert_eq!(
                seek_bracket(&text, cursor, '(', ')').unwrap(),
                seek_bracket_by_search(&text, cursor, '(', ')').unwrap()
            );
        }
    }

    #[test]
    fn many_unmatched_openers() {
        let s = format!("x{}\n", "(".repeat(16_000));
        let text = Text::from(s.as_str());
        assert_eq!(seek_bracket(&text, 0, '(', ')').unwrap(), None);
        // The last opener closed on the next line: still found, by nesting.
        let s = format!("x{}\n)", "(".repeat(16_000));
        let text = Text::from(s.as_str());
        assert_eq!(
            seek_bracket(&text, 0, '(', ')').unwrap(),
            Some((16_000, 16_002))
        );
        // Candidates only on the cursor's line.
        assert_eq!(
            seek_bracket(&Text::from("x\n()"), 0, '(', ')').unwrap(),
            None
        );
        assert_eq!(
            seek_bracket(&Text::from("x((a)\n)"), 0, '(', ')').unwrap(),
            Some((1, 6))
        );
    }
}

/// Review of `b0e476b`: the closest-pair search (`m i m`, `m d m`) ran a
/// backward search per unmatched close, quadratic (32 000 `)` took 1.6 s
/// in release). The searches now share results; this checks it against
/// the old one.
mod closest_pairs_shared_searches {
    use super::super::pairs::{find_nth_closest_pairs, find_nth_closest_pairs_by_search};
    use crate::{Range, Text};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn equals_a_search_per_close(
            s in "[()\\[\\]{}x\\n]{1,48}",
            a in any::<prop::sample::Index>(),
            h in any::<prop::sample::Index>(),
            skip in 1usize..4,
        ) {
            let text = Text::from(s.as_str());
            let r = Range::new(a.index(s.len()), h.index(s.len() + 1));
            prop_assert_eq!(
                find_nth_closest_pairs(&text, r, skip),
                find_nth_closest_pairs_by_search(&text, r, skip)
            );
        }
    }

    proptest! {
        /// Parens only: deep nesting and many failed searches.
        #[test]
        fn equals_a_search_per_close_on_parens(
            s in "[()x]{1,48}",
            a in any::<prop::sample::Index>(),
            h in any::<prop::sample::Index>(),
            skip in 1usize..4,
        ) {
            let text = Text::from(s.as_str());
            let r = Range::new(a.index(s.len()), h.index(s.len() + 1));
            prop_assert_eq!(
                find_nth_closest_pairs(&text, r, skip),
                find_nth_closest_pairs_by_search(&text, r, skip)
            );
        }
    }

    #[test]
    fn many_unmatched_closes_and_mixed_pairs() {
        let s = format!("x{}\n", ")".repeat(32_000));
        let text = Text::from(s.as_str());
        assert!(find_nth_closest_pairs(&text, Range::new(0, 1), 1).is_err());
        // Mixed pairs: `( [ ) ] )` around nothing; `( x )` found.
        for (s, r) in [("( [ ) ] )", Range::new(2, 3)), ("(x)", Range::new(1, 2))] {
            let text = Text::from(s);
            assert_eq!(
                find_nth_closest_pairs(&text, r, 1),
                find_nth_closest_pairs_by_search(&text, r, 1),
                "{s}"
            );
        }
    }
}

/// Review of `26d75ed` (Medium): a counted paragraph object kept looping
/// after the text's end (`100000000 m i p` took 54 ms in release and
/// gave `m i p`'s range). It stops once there is nothing left: even the
/// largest count ends at once.
#[test]
fn review_a_huge_paragraph_count_stops_at_the_end() {
    for s in ["abc\n", "a\n\nb\n\nc", ""] {
        let text = Text::from(s);
        for object in [Object::Inside, Object::Around] {
            let r = Range::new(0, s.len().min(1));
            assert_eq!(
                paragraph(&text, r, object, usize::MAX).unwrap(),
                paragraph(&text, r, object, 3).unwrap(),
                "{s:?} {object:?}"
            );
        }
    }
}
