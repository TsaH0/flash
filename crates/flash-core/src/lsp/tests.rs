//! Position conversion for one line (Stage 10.4).

use super::{
    CompletionItem, has_lone_cr, lone_crs, lone_crs_after, matching, matching_cloned,
    offset_of_position,
};
use crate::Text;
use proptest::prelude::*;

/// [`offset_of_position`] of a text without a lone CR: both ways agree.
fn off(t: &Text, line: u32, character: u32, utf16: bool) -> usize {
    let fast = offset_of_position(t, line, character, utf16, false);
    assert_eq!(offset_of_position(t, line, character, utf16, true), fast);
    fast
}

#[test]
fn completion_prefix_spans_chunks_but_not_separators() {
    let source = format!("skip.{}\r\n!界_9", "é_a".repeat(3000));
    let t = Text::from(source.as_str());
    for at in [
        0,
        5,
        6,
        7,
        source.find('\r').unwrap(),
        source.len(),
        source.len() + 1,
    ] {
        let expected = source.get(..at).map_or(at, |s| {
            s.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_')
                .len()
        });
        assert_eq!(super::word_start(&t, at), expected, "offset {at}");
    }
}

/// A text of many chunks with CRs, CRLFs and LFs, some CRs at its end.
fn crs_text(seed: u64, len: usize) -> String {
    let mut x = seed;
    let mut s = String::new();
    while s.len() < len {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        s.push_str(["ab", "\r", "\n", "\r\n", "é", "\r\r"][(x >> 33) as usize % 6]);
    }
    s
}

#[test]
fn lone_crs_counts_a_range_across_chunks() {
    for seed in 0..4 {
        let s = crs_text(seed, 20_000);
        let t = Text::from(s.as_str());
        let b = s.as_bytes();
        let naive = |r: std::ops::Range<usize>| {
            r.filter(|&p| b[p] == b'\r' && b.get(p + 1) != Some(&b'\n'))
                .count()
        };
        assert_eq!(lone_crs(&t, 0..s.len()), naive(0..s.len()));
        assert_eq!(has_lone_cr(&t), naive(0..s.len()) > 0);
        for (a, z) in [
            (0, 0),
            (1, 2),
            (3_000, 3_001),
            (4_095, 8_193),
            (19_000, 30_000),
        ] {
            let z = z.min(s.len());
            assert_eq!(lone_crs(&t, a..z), naive(a..z), "seed {seed} {a}..{z}");
        }
    }
    assert_eq!(lone_crs(&Text::from("a\r"), 0..2), 1);
    assert!(has_lone_cr(&Text::from("a\r")));
    assert!(!has_lone_cr(&Text::from("a\r\nb\n")));
}

fn lone_crs_in(s: &str) -> usize {
    lone_crs(&Text::from(s), 0..s.len())
}

/// The count after `edits` (ranges in `before`), from the edited windows.
fn updated(before: &str, edits: &[(std::ops::Range<usize>, &str)]) -> (String, usize) {
    let changes = crate::ChangeSet::from_edits(before.len(), edits.iter().cloned()).unwrap();
    let mut after = before.to_owned();
    for (r, t) in edits.iter().rev() {
        after.replace_range(r.clone(), t);
    }
    let count = lone_crs_after(
        &Text::from(before),
        &changes,
        &Text::from(after.as_str()),
        lone_crs_in(before),
    );
    (after, count)
}

#[test]
fn the_lone_cr_count_follows_each_edit() {
    type Edits<'a> = &'a [(std::ops::Range<usize>, &'a str)];
    // (before, edits, lone CRs after)
    let cases: &[(&str, Edits, usize)] = &[
        // Enter in a CRLF text, at a line end and at the start.
        ("a\r\nb", &[(1..1, "\r\n")], 0),
        ("a\r\nb", &[(0..0, "\r\n")], 0),
        // Parting a CR from its LF, by an insert or a deletion.
        ("a\r\nb", &[(2..2, "x")], 1),
        ("a\r\nb", &[(2..3, "")], 1),
        // A CR inserted before an existing LF is not lone.
        ("a\nb", &[(1..1, "\r")], 0),
        ("a\nb", &[(1..1, "\r\r")], 1),
        // Removing or completing a lone CR.
        ("a\rb\rc", &[(1..2, "")], 1),
        ("a\rb", &[(2..2, "\n")], 0),
        ("a\rb", &[(2..3, "\n")], 0),
        // A trailing CR is lone; touching edits share a window.
        ("ab", &[(2..2, "\r")], 1),
        ("a\rb\r", &[(1..2, "\r\n"), (2..4, "")], 0),
        ("\r\r", &[(0..1, ""), (1..1, "\n")], 1), // "\n\r"
    ];
    for &(before, edits, want) in cases {
        let (after, got) = updated(before, edits);
        assert_eq!(lone_crs_in(&after), want, "{before:?} {edits:?}");
        assert_eq!(got, want, "{before:?} {edits:?} -> {after:?}");
    }
}

proptest! {
    /// The count updated from the edited windows is the whole text's
    /// recount, also for edits that touch each other.
    #[test]
    fn the_updated_lone_cr_count_is_a_recount(
        s in proptest::collection::vec(
            proptest::sample::select(vec!["a", "\n", "\r", "\r\n"]), 0..30,
        ).prop_map(|v| v.concat()),
        raw in proptest::collection::vec(
            (0..40usize, 0..3usize, proptest::sample::select(vec!["", "x", "\n", "\r", "\r\n", "\n\r"])),
            0..8,
        ),
    ) {
        let mut edits: Vec<(std::ops::Range<usize>, &str)> = Vec::new();
        let mut pts: Vec<(usize, usize, &str)> = raw
            .into_iter()
            .map(|(a, n, t)| (a.min(s.len()), (a + n).min(s.len()), t))
            .collect();
        pts.sort_by_key(|p| (p.0, p.1));
        for (a, b, t) in pts {
            if edits.last().is_none_or(|(r, _)| a >= r.end) {
                edits.push((a..b, t));
            }
        }
        if crate::ChangeSet::from_edits(s.len(), edits.iter().cloned()).is_err() {
            return Ok(());
        }
        let (after, got) = updated(&s, &edits);
        prop_assert_eq!(got, lone_crs_in(&after), "{:?} {:?} -> {:?}", s, edits, after);
    }
}

#[test]
fn utf16_positions_count_astral_chars_as_two_units() {
    let t = Text::from("x\n😀ab\r\nz");
    // Line 1 starts at byte 2; 😀 is 4 bytes and 2 UTF-16 units.
    assert_eq!(off(&t, 1, 0, true), 2);
    assert_eq!(off(&t, 1, 2, true), 6);
    assert_eq!(off(&t, 1, 3, true), 7);
    // Inside the surrogate pair: the char's start.
    assert_eq!(off(&t, 1, 1, true), 2);
    // Past the content: before CRLF.
    assert_eq!(off(&t, 1, 99, true), 8);
    assert_eq!(off(&t, 2, 1, true), 11);
}

#[test]
fn utf8_positions_are_bytes_rounded_down_to_a_char() {
    let t = Text::from("é😀\n");
    assert_eq!(off(&t, 0, 2, false), 2);
    assert_eq!(off(&t, 0, 3, false), 2, "inside 😀");
    assert_eq!(off(&t, 0, 6, false), 6);
    assert_eq!(off(&t, 0, 7, false), 6, "line end");
}

#[test]
fn a_line_past_the_last_is_the_end_of_the_text() {
    let t = Text::from("ab\n");
    assert_eq!(off(&t, 1, 0, true), 3, "the empty last line");
    assert_eq!(off(&t, 5, 0, true), 3);
    assert_eq!(off(&Text::from(""), 0, 4, true), 0);
}

fn item(label: &str) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        filter: label.into(),
        insert: label.into(),
        replace: None,
        additional: vec![],
        kind: None,
        detail: None,
        label_detail: None,
        label_description: None,
        resolve_data: None,
        resolved: true,
    }
}

/// Review of the completion speedups (2026-12-08): live filtering runs
/// on every key over the server's whole list. It ranks as [`matching`]
/// does, and a kept item shares the server's raw JSON (kept for
/// `completionItem/resolve`) with the list instead of copying it.
#[test]
fn matching_cloned_ranks_as_matching_and_shares_resolve_data() {
    let items: Vec<CompletionItem> = ["len", "Length", "is_empty", "lean", "Ünïcode", "ünï"]
        .into_iter()
        .map(|label| {
            let mut it = item(label);
            it.resolve_data = Some(std::sync::Arc::new(serde_json::json!({ "label": label })));
            it.resolved = false;
            it
        })
        .collect();
    for word in ["", "le", "LE", "ln", "ün", "ÜN", "x"] {
        let kept = matching_cloned(&items, word);
        assert_eq!(kept, matching(items.clone(), word), "word {word:?}");
        for it in &kept {
            let source = items.iter().find(|i| i.label == it.label).unwrap();
            let (a, b) = (it.resolve_data.as_ref(), source.resolve_data.as_ref());
            assert!(
                std::sync::Arc::ptr_eq(a.unwrap(), b.unwrap()),
                "{}",
                it.label
            );
        }
    }
}

/// Review follow-up (Stage 10): servers send every candidate in scope
/// (rust-analyzer does) and leave filtering to the client. The items kept
/// match the word before the cursor: exact-case prefix first, then any
/// case, then the word's letters in order, each group in the server's
/// order; the filter text is matched, not the label.
#[test]
fn matching_ranks_prefix_then_any_case_then_letters_in_order() {
    let mut filtered = item("FilteredAs");
    filtered.filter = "matchbox".into();
    let items = vec![
        item("self::"),
        item("my_attach"),
        item("MATCHES"),
        item("match"),
        item("x"),
        filtered,
        item("matches!"),
    ];
    let labels = |items: Vec<CompletionItem>| -> Vec<String> {
        items.into_iter().map(|i| i.label).collect()
    };
    assert_eq!(
        labels(matching(items.clone(), "matc")),
        ["match", "FilteredAs", "matches!", "MATCHES", "my_attach"]
    );
    assert_eq!(labels(matching(items.clone(), "")).len(), items.len());
    assert!(matching(items, "matcz").is_empty());
}
