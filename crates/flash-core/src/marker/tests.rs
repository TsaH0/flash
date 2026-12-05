//! Marker semantics, case by case.

use super::*;

const NS: Namespace = Namespace::at(7);

fn text(s: &str) -> Text {
    Text::from(s)
}

fn spec(start: usize, end: usize) -> MarkerSpec {
    MarkerSpec::new(start, end, NS, Owner::CONFIG)
}

fn with(start: usize, end: usize, sg: Assoc, eg: Assoc, on_delete: OnDelete) -> MarkerSpec {
    MarkerSpec {
        start_gravity: sg,
        end_gravity: eg,
        on_delete,
        ..spec(start, end)
    }
}

fn change(len: usize, edits: &[(std::ops::Range<usize>, &str)]) -> ChangeSet {
    ChangeSet::from_edits(len, edits.iter().map(|(r, s)| (r.clone(), *s))).unwrap()
}

fn range(m: &Markers, id: MarkerId) -> Option<(usize, usize)> {
    m.get(id).map(|k| (k.start, k.end))
}

fn in_range(m: &Markers, a: usize, b: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    m.for_each_in(a..=b, |k| out.push((k.start, k.end)));
    out
}

#[test]
fn invalid_ranges_are_refused() {
    let t = text("aé");
    let mut m = Markers::default();
    for (s, e) in [(2, 1), (0, 4), (2, 2), (0, 2)] {
        assert_eq!(
            m.add(&t, spec(s, e)),
            Err(MarkerError::InvalidRange { start: s, end: e }),
            "{s}..={e}"
        );
    }
    assert!(m.is_empty());
    assert!(
        m.add_all(&t, [spec(0, 1), spec(1, 2)]).is_err(),
        "all or none"
    );
    assert!(m.is_empty());
    m.add(&t, spec(1, 3)).unwrap();
    assert_eq!(m.len(), 1);
}

#[test]
fn each_end_follows_its_gravity_at_an_insertion() {
    let t = text("abcdef");
    let mut m = Markers::default();
    // Non-growing (start After, end Before), growing, and both Before.
    let inner = m.add(&t, spec(2, 4)).unwrap();
    let outer = m
        .add(
            &t,
            with(2, 4, Assoc::Before, Assoc::After, OnDelete::Collapse),
        )
        .unwrap();
    let left = m
        .add(
            &t,
            with(2, 4, Assoc::Before, Assoc::Before, OnDelete::Collapse),
        )
        .unwrap();
    // Insert "XY" at 2 and "Z" at 4.
    m.map(&change(6, &[(2..2, "XY"), (4..4, "Z")]));
    assert_eq!(range(&m, inner), Some((4, 6)));
    assert_eq!(range(&m, outer), Some((2, 7)));
    assert_eq!(range(&m, left), Some((2, 6)));
}

#[test]
fn text_inserted_inside_is_inside() {
    let t = text("abcdef");
    let mut m = Markers::default();
    let id = m.add(&t, spec(1, 5)).unwrap();
    m.map(&change(6, &[(3..3, "123")]));
    assert_eq!(range(&m, id), Some((1, 8)));
}

#[test]
fn deleting_all_of_a_marker_collapses_or_invalidates_it() {
    let t = text("abcdefgh");
    let mut m = Markers::default();
    let collapse = m.add(&t, spec(2, 5)).unwrap();
    let invalid = m
        .add(
            &t,
            with(2, 5, Assoc::After, Assoc::Before, OnDelete::Invalidate),
        )
        .unwrap();
    // Partly deleted: both stay, shorter.
    let partly = m
        .add(
            &t,
            with(4, 7, Assoc::After, Assoc::Before, OnDelete::Invalidate),
        )
        .unwrap();
    m.map(&change(8, &[(1..6, "")]));
    assert_eq!(range(&m, collapse), Some((1, 1)));
    assert_eq!(range(&m, invalid), None);
    assert_eq!(range(&m, partly), Some((1, 2)));
    assert_eq!(m.len(), 2);
}

#[test]
fn an_empty_marker_is_invalidated_only_strictly_inside_a_deletion() {
    let t = text("abcdefgh");
    let mut m = Markers::default();
    let inv = |p| with(p, p, Assoc::Before, Assoc::Before, OnDelete::Invalidate);
    let edge_left = m.add(&t, inv(2)).unwrap();
    let inside = m.add(&t, inv(4)).unwrap();
    let edge_right = m.add(&t, inv(6)).unwrap();
    m.map(&change(8, &[(2..6, "")]));
    assert_eq!(range(&m, edge_left), Some((2, 2)));
    assert_eq!(range(&m, inside), None);
    assert_eq!(range(&m, edge_right), Some((2, 2)));
}

#[test]
fn a_replacement_counts_as_deleting_the_text() {
    let t = text("abcdefgh");
    let mut m = Markers::default();
    let id = m
        .add(
            &t,
            with(3, 5, Assoc::After, Assoc::Before, OnDelete::Invalidate),
        )
        .unwrap();
    m.map(&change(8, &[(2..6, "XY")]));
    assert_eq!(range(&m, id), None);
}

#[test]
fn crossing_ends_meet_at_the_start() {
    let t = text("abc");
    let mut m = Markers::default();
    // Empty, start After / end Before, at an insertion point.
    let id = m.add(&t, spec(1, 1)).unwrap();
    m.map(&change(3, &[(1..1, "XYZ")]));
    assert_eq!(range(&m, id), Some((4, 4)));
}

#[test]
fn markers_stay_sorted_after_a_change_reorders_them() {
    let t = text("abcdefgh");
    let mut m = Markers::default();
    // Start After at 3 and start Before at 4, both inside a replacement:
    // the first moves to its right edge, the second to its left.
    let a = m
        .add(
            &t,
            with(3, 7, Assoc::After, Assoc::After, OnDelete::Collapse),
        )
        .unwrap();
    let b = m
        .add(
            &t,
            with(4, 7, Assoc::Before, Assoc::After, OnDelete::Collapse),
        )
        .unwrap();
    m.map(&change(8, &[(2..6, "XY")]));
    assert_eq!(range(&m, a), Some((4, 5)));
    assert_eq!(range(&m, b), Some((2, 5)));
    let order: Vec<MarkerId> = m.iter().map(|k| k.id).collect();
    assert_eq!(order, [b, a]);
}

#[test]
fn queries_include_touching_and_empty_markers() {
    let t = text("0123456789");
    let mut m = Markers::default();
    m.add_all(
        &t,
        [spec(0, 2), spec(2, 2), spec(3, 5), spec(6, 9), spec(9, 10)],
    )
    .unwrap();
    assert_eq!(in_range(&m, 2, 3), [(0, 2), (2, 2), (3, 5)]);
    assert_eq!(in_range(&m, 10, 10), [(9, 10)]);
    assert_eq!(in_range(&m, 5, 6), [(3, 5), (6, 9)]);
    assert!(in_range(&Markers::default(), 0, 10).is_empty());
}

#[test]
fn remove_and_remove_where() {
    let t = text("0123456789");
    let mut m = Markers::default();
    let other = Namespace::at(8);
    let a = m.add(&t, spec(1, 2)).unwrap();
    let b = m
        .add(
            &t,
            MarkerSpec {
                data: 42,
                namespace: other,
                ..spec(3, 4)
            },
        )
        .unwrap();
    let c = m.add(&t, spec(5, 6)).unwrap();
    assert!(m.remove(a));
    assert!(!m.remove(a), "already gone");
    assert_eq!(m.get(b).map(|k| (k.data, k.namespace)), Some((42, other)));
    assert_eq!(m.remove_where(|k| k.namespace == NS), 1);
    assert_eq!(m.get(c), None);
    assert_eq!(range(&m, b), Some((3, 4)));
    assert_eq!(in_range(&m, 0, 10), [(3, 4)]);
}

#[test]
fn the_identity_changes_nothing() {
    let t = text("abc");
    let mut m = Markers::default();
    let id = m.add(&t, spec(1, 2)).unwrap();
    m.map(&ChangeSet::identity(3));
    assert_eq!(range(&m, id), Some((1, 2)));
}

/// Review (Stage 8): `OnDelete::Collapse` says a marker whose text the
/// change deletes "stays, empty, where the text was", and
/// `a_replacement_counts_as_deleting_the_text` says a replacement deletes
/// it. A Collapse marker replaced exactly must then be empty, as the same
/// marker strictly inside the replacement is.
#[test]
fn review_a_collapse_marker_replaced_exactly_is_empty() {
    let t = text("abcdefgh");
    let mut m = Markers::default();
    let exact = m.add(&t, spec(2, 6)).unwrap();
    let inside = m.add(&t, spec(3, 5)).unwrap();
    let invalid = m
        .add(
            &t,
            with(2, 6, Assoc::After, Assoc::Before, OnDelete::Invalidate),
        )
        .unwrap();
    m.map(&change(8, &[(2..6, "XY")]));
    assert_eq!(range(&m, invalid), None, "the change deleted all its text");
    let inside = range(&m, inside).unwrap();
    assert_eq!(inside.0, inside.1, "strictly inside: collapsed");
    let exact = range(&m, exact).unwrap();
    assert_eq!(
        exact.0, exact.1,
        "a Collapse marker whose whole text was replaced should be empty, got {exact:?}"
    );
}

/// Stage 11c-1: a batch after every marker is appended; the chunks
/// before the last one are left as they were (no rebuild).
#[test]
fn a_batch_after_every_marker_is_appended() {
    let t = text(&"x".repeat(100));
    let mut m = Markers::with_chunk_max(4);
    let first = m.add_all(&t, (0..10).map(|i| spec(i, i + 1))).unwrap();
    let before: Vec<ChunkKey> = m.order.clone();
    let second = m
        .add_all(&t, (0..10).map(|i| spec(20 + i, 21 + i)))
        .unwrap();
    m.assert_consistent();
    let n = before.len();
    assert_eq!(
        m.order[..n - 1],
        before[..n - 1],
        "earlier chunks untouched"
    );
    for (i, &id) in first.iter().chain(&second).enumerate() {
        let at = if i < 10 { i } else { 10 + i };
        assert_eq!(range(&m, id), Some((at, at + 1)), "marker {i}");
    }
    assert_eq!(in_range(&m, 9, 20), [(8, 9), (9, 10), (20, 21)]);
}

/// The append path folds the last chunk's pending shift in first: an
/// edit before the markers, then a batch after them.
#[test]
fn an_append_after_a_shift_keeps_both_positions() {
    let t = text(&"x".repeat(50));
    let mut m = Markers::with_chunk_max(8);
    let old = m.add_all(&t, [spec(10, 12), spec(20, 22)]).unwrap();
    m.map(&change(50, &[(0..0, "abc")]));
    let t = text(&"x".repeat(53));
    let new = m.add_all(&t, [spec(40, 41), spec(30, 31)]).unwrap();
    m.assert_consistent();
    assert_eq!(range(&m, old[0]), Some((13, 15)));
    assert_eq!(range(&m, old[1]), Some((23, 25)));
    assert_eq!(range(&m, new[0]), Some((40, 41)));
    assert_eq!(range(&m, new[1]), Some((30, 31)));
    assert_eq!(in_range(&m, 24, 35), [(23, 25), (30, 31)]);
}

/// A batch with any marker at or before the last one is rebuilt into
/// order, ties included (a reused key may sort before the last one).
#[test]
fn a_batch_not_after_every_marker_is_rebuilt() {
    let t = text(&"x".repeat(100));
    let mut m = Markers::with_chunk_max(4);
    let ids = m
        .add_all(&t, (0..12).map(|i| spec(i * 5, i * 5 + 1)))
        .unwrap();
    m.remove(ids[3]);
    let tie = m.add_all(&t, [spec(55, 56), spec(90, 91)]).unwrap();
    m.assert_consistent();
    let inside = m.add_all(&t, [spec(80, 80), spec(2, 3)]).unwrap();
    m.assert_consistent();
    assert_eq!(m.len(), 15);
    assert_eq!(range(&m, tie[0]), Some((55, 56)));
    assert_eq!(range(&m, inside[1]), Some((2, 3)));
    assert_eq!(in_range(&m, 54, 81), [(55, 56), (55, 56), (80, 80)]);
}

// ---- Stage 13c-1 T1: decorations beside markers ----

fn decor_sign() -> Decor {
    Decor {
        sign: Some(Sign {
            ch: '+',
            scope: ScopeId(1),
        }),
        line_scope: Some(ScopeId(2)),
        text: Some(("note".into(), ScopeId(3))),
    }
}

#[test]
fn decorations_go_with_their_marker_and_signs_are_counted() {
    let text = Text::from("aa\nbb\ncc\n");
    let mut m = Markers::default();
    let a = m.add(&text, spec(0, 0)).unwrap();
    let b = m.add(&text, spec(3, 3)).unwrap();
    assert!(m.set_decor(a, decor_sign()));
    assert!(m.set_decor(b, decor_sign()));
    assert_eq!(m.signs(), 2);
    assert_eq!(
        m.decor(a).unwrap().text.as_ref().unwrap().0.as_ref(),
        "note"
    );
    // Replacing a decoration without a sign takes it off the count.
    m.set_decor(b, Decor::default());
    assert_eq!(m.signs(), 1);
    m.set_decor(b, decor_sign());
    assert!(m.remove(a));
    assert_eq!((m.signs(), m.decor(a).is_none()), (1, true));
    assert_eq!(m.remove_where(|_| true), 1);
    assert_eq!(m.signs(), 0);
}

#[test]
fn an_invalidated_marker_drops_its_sign() {
    let t = text("aa\nbb\ncc\n");
    let mut m = Markers::default();
    let id = m
        .add(
            &t,
            MarkerSpec {
                on_delete: OnDelete::Invalidate,
                ..spec(3, 5)
            },
        )
        .unwrap();
    m.set_decor(id, decor_sign());
    assert_eq!(m.signs(), 1);
    // "bb\n" deleted: the marker's text goes, so does it and its sign.
    m.map(&change(9, &[(3..6, "")]));
    assert_eq!((m.signs(), m.decor(id).is_none()), (0, true));
}

// ---- Stage 13c-3 D9: read-only markers ----

#[test]
fn a_read_only_marker_blocks_changes_inside_it_but_not_at_its_ends() {
    use crate::{ChangeSet, Owner};
    let text = Text::from("> prompt| rest");
    let mut m = Markers::default();
    let ns = Namespace::at(1);
    let id = m
        .add(
            &text,
            MarkerSpec {
                read_only: true,
                ..MarkerSpec::new(0, 8, ns, Owner::BUILTIN)
            },
        )
        .unwrap();
    assert!(m.is_read_only(id));
    let edit = |from: usize, to: usize, s: &str| {
        ChangeSet::from_edits(text.byte_len(), [(from..to, s)]).unwrap()
    };
    assert!(m.blocks(&edit(3, 3, "x")), "an insert inside");
    assert!(m.blocks(&edit(7, 9, "")), "a delete across its end");
    assert!(m.blocks(&edit(0, 14, "all")), "a replace of everything");
    assert!(!m.blocks(&edit(8, 8, "typed")), "an insert at its end");
    assert!(!m.blocks(&edit(0, 0, "x")), "an insert at its start");
    assert!(!m.blocks(&edit(9, 14, "")), "a delete after it");
    // Gone with its marker.
    m.remove(id);
    assert!(!m.blocks(&edit(3, 3, "x")));
}
