//! `edits_for` against a naive model over `String`s (Stage 9).

use proptest::prelude::*;

use super::*;
use crate::strategies::{edits_for as random_edits, text_strategy};
use crate::{ChangeSet, Text};

/// The point of byte `at` of `s`: `\n`s before it, bytes since the last.
fn point(s: &str, at: usize) -> Point {
    let before = &s[..at];
    let row = before.matches('\n').count();
    let column = at - before.rfind('\n').map_or(0, |i| i + 1);
    Point { row, column }
}

/// Applies the change's groups one at a time to a `String`, recording the
/// edit as Tree-sitter sees it at each step.
fn naive(before: &str, changes: &ChangeSet) -> Vec<SyntaxEdit> {
    let mut groups = Vec::new();
    changes.groups_into(&mut groups);
    let mut text = Text::from(before);
    changes.apply(&mut text).unwrap();
    let after = text.to_string();
    let mut s = before.to_owned();
    let mut out = Vec::new();
    for g in groups {
        let start = g.new;
        let old_end = g.new + g.deleted;
        let inserted = &after[g.new..g.new + g.inserted];
        let edit_start = point(&s, start);
        let edit_old_end = point(&s, old_end);
        s.replace_range(start..old_end, inserted);
        out.push(SyntaxEdit {
            start_byte: start,
            old_end_byte: old_end,
            new_end_byte: start + g.inserted,
            start: edit_start,
            old_end: edit_old_end,
            new_end: point(&s, start + g.inserted),
        });
    }
    assert_eq!(s, after);
    out
}

fn text_and_edits() -> impl Strategy<Value = (String, Vec<(std::ops::Range<usize>, String)>)> {
    text_strategy(16).prop_flat_map(|s| {
        let e = random_edits(&s);
        (Just(s), e)
    })
}

proptest! {
    #[test]
    fn edit_points_match_a_naive_model((s, raw) in text_and_edits()) {
        let changes = ChangeSet::from_edits(s.len(), raw).unwrap();
        let old = Text::from(s.as_str());
        let mut new = old.clone();
        changes.apply(&mut new).unwrap();
        let mut got = Vec::new();
        edits_for(&old, &changes, &new, &mut got);
        prop_assert_eq!(got, naive(&s, &changes));
    }
}
