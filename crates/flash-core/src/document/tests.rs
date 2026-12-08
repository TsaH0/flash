//! Hand-written cases for revisions, the revision log, and documents.

use std::num::NonZeroUsize;

use super::*;
use crate::{Assoc, ChangeSet, ChangeSetError};

fn rev(n: u64) -> Revision {
    Revision(n)
}

/// `n` single-character inserts at 0 on a text of length `len`, each as one
/// change set: lengths `len`, `len + 1`, ...
fn inserts(len: usize, n: usize) -> Vec<ChangeSet> {
    (0..n)
        .map(|i| ChangeSet::from_edits(len + i, [(0..0, "x")]).unwrap())
        .collect()
}

fn log_of(changes: &[ChangeSet], log: RevisionLog) -> RevisionLog {
    let mut log = log;
    for (i, c) in changes.iter().enumerate() {
        log.push(
            rev(i as u64 + 1),
            c.clone(),
            Text::from("x".repeat(c.len_before())),
        );
    }
    log
}

#[test]
fn map_from_current_is_identity() {
    let log = log_of(&inserts(5, 2), RevisionLog::new());
    let mut p = [0, 3, 7];
    log.map_from(rev(2), rev(2), &mut p, Assoc::After).unwrap();
    assert_eq!(p, [0, 3, 7]);
    let empty = RevisionLog::new();
    let mut q = [usize::MAX];
    empty
        .map_from(rev(0), rev(0), &mut q, Assoc::After)
        .unwrap();
    assert_eq!(q, [usize::MAX]);
}

#[test]
fn map_from_matches_sequential_map_pos() {
    // "hello world" → "hello, world" → "hey, world" → "hey, world!"
    let a = ChangeSet::from_edits(11, [(5..5, ",")]).unwrap();
    let b = ChangeSet::from_edits(12, [(2..5, "y")]).unwrap();
    let c = ChangeSet::from_edits(10, [(10..10, "!")]).unwrap();
    let log = log_of(&[a.clone(), b.clone(), c.clone()], RevisionLog::new());
    for assoc in [Assoc::Before, Assoc::After] {
        for from in 0..=3u64 {
            let chain = &[&a, &b, &c][from as usize..];
            let start = [0, 3, 5, 11];
            let mut p = start.map(|x| {
                // Positions are expressed in revision `from`'s text.
                [&a, &b, &c][..from as usize]
                    .iter()
                    .fold(x, |x, cs| cs.map_pos(x, assoc).unwrap())
            });
            let expected = p.map(|x| chain.iter().fold(x, |x, cs| cs.map_pos(x, assoc).unwrap()));
            log.map_from(rev(from), rev(3), &mut p, assoc).unwrap();
            assert_eq!(p, expected, "from {from}, {assoc:?}");
        }
    }
}

#[test]
fn map_from_future_rejected() {
    let log = log_of(&inserts(0, 1), RevisionLog::new());
    let mut p = [0];
    assert_eq!(
        log.map_from(rev(2), rev(1), &mut p, Assoc::After),
        Err(MapError::Future {
            from: rev(2),
            current: rev(1)
        })
    );
}

#[test]
fn log_bounds_and_eviction() {
    let three = NonZeroUsize::new(3).unwrap();
    let log = log_of(&inserts(0, 5), RevisionLog::with_limits(three, usize::MAX));
    assert_eq!(log.len(), 3);
    assert_eq!(log.oldest(rev(5)), rev(2));
    let mut p = [0, 2];
    log.map_from(rev(2), rev(5), &mut p, Assoc::After).unwrap();
    assert_eq!(p, [3, 5]);
    let mut q = [0];
    assert_eq!(
        log.map_from(rev(1), rev(5), &mut q, Assoc::After),
        Err(MapError::Evicted {
            from: rev(1),
            oldest: rev(2)
        })
    );
    assert_eq!(q, [0]);

    // Op bound: a 3-op change set, then a 7-op one that alone exceeds it.
    let small = ChangeSet::from_edits(4, [(1..1, "x")]).unwrap();
    let big =
        ChangeSet::from_edits(5, [(0..0, "a"), (2..2, "b"), (4..4, "c"), (5..5, "d")]).unwrap();
    assert_eq!((small.ops().len(), big.ops().len()), (3, 7));
    let hundred = NonZeroUsize::new(100).unwrap();
    let log = log_of(&[small, big], RevisionLog::with_limits(hundred, 4));
    assert_eq!(log.len(), 1);
    assert_eq!(log.oldest(rev(2)), rev(1));
    assert!(RevisionLog::new().is_empty());
    assert_eq!(RevisionLog::new().oldest(rev(7)), rev(7));
}

#[test]
fn map_from_error_leaves_positions() {
    let log = log_of(&inserts(2, 2), RevisionLog::new());
    let mut p = [1, 3];
    assert_eq!(
        log.map_from(rev(0), rev(2), &mut p, Assoc::After),
        Err(MapError::ChangeSet(ChangeSetError::PositionOutOfBounds {
            position: 3,
            len: 2
        }))
    );
    assert_eq!(p, [1, 3]);
    let mut unsorted = [2, 1];
    assert!(matches!(
        log.map_from(rev(0), rev(2), &mut unsorted, Assoc::After),
        Err(MapError::ChangeSet(ChangeSetError::UnsortedPositions {
            index: 1
        }))
    ));
    assert_eq!(unsorted, [2, 1]);
}

#[test]
fn revision_accessors() {
    assert_eq!(Revision::ZERO.get(), 0);
    assert_eq!(Revision::ZERO.next(), rev(1));
    assert!(rev(1) < rev(2));
}

// ---- Document ----

use slotmap::SlotMap;

use crate::editor::ViewId;
use crate::{Range, Selection, Text, TextError, Transaction, TransactionError};

/// `n` fresh view IDs.
fn view_ids(n: usize) -> Vec<ViewId> {
    let mut ids: SlotMap<ViewId, ()> = SlotMap::with_key();
    (0..n).map(|_| ids.insert(())).collect()
}

fn doc_with_views(s: &str, n: usize) -> (Document, Vec<ViewId>) {
    let mut doc = Document::new(Text::from(s), None);
    let views = view_ids(n);
    for &v in &views {
        doc.add_view(v);
    }
    (doc, views)
}

#[test]
fn commit_bumps_revision_and_logs() {
    let (mut doc, v) = doc_with_views("abc", 1);
    assert_eq!(doc.revision(), Revision::ZERO);
    let txn = Transaction::insert(doc.text(), doc.selection(v[0]).unwrap(), "x").unwrap();
    assert_eq!(doc.commit(v[0], txn), Ok(rev(1)));
    assert_eq!(doc.text().to_string(), "xabc");
    assert_eq!(doc.selection(v[0]), Some(&Selection::point(1)));
    assert_eq!(doc.revision(), rev(1));
    assert_eq!(doc.log().len(), 1);
    let txn = Transaction::backspace(doc.text(), doc.selection(v[0]).unwrap()).unwrap();
    assert_eq!(doc.commit(v[0], txn), Ok(rev(2)));
    assert_eq!(doc.text().to_string(), "abc");
    assert_eq!(doc.log().len(), 2);
}

#[test]
fn identity_commit_keeps_revision() {
    let (mut doc, v) = doc_with_views("abc", 2);
    let goal = Selection::single(Range::point(1).with_goal_column(Some(5)));
    doc.set_selection(v[1], goal.clone()).unwrap();
    let txn = Transaction::new(ChangeSet::identity(3), Some(Selection::point(2)));
    assert_eq!(doc.commit(v[0], txn), Ok(Revision::ZERO));
    assert_eq!(doc.selection(v[0]), Some(&Selection::point(2)));
    // Other views are untouched, goal column included.
    assert_eq!(doc.selection(v[1]), Some(&goal));
    assert!(doc.log().is_empty());
}

#[test]
fn commit_maps_other_views() {
    let (mut doc, v) = doc_with_views("abc", 3);
    doc.set_selection(v[1], Selection::point(3)).unwrap();
    doc.set_selection(v[2], Selection::single(Range::new(0, 2)))
        .unwrap();
    let txn = Transaction::insert(doc.text(), doc.selection(v[0]).unwrap(), "xy").unwrap();
    doc.commit(v[0], txn).unwrap();
    assert_eq!(doc.text().to_string(), "xyabc");
    assert_eq!(doc.selection(v[0]), Some(&Selection::point(2)));
    assert_eq!(doc.selection(v[1]), Some(&Selection::point(5)));
    // A range does not absorb text inserted at its start.
    assert_eq!(
        doc.selection(v[2]),
        Some(&Selection::single(Range::new(2, 4)))
    );
}

#[test]
fn failed_commit_changes_nothing() {
    let (mut doc, v) = doc_with_views("aé", 2);
    doc.set_selection(v[1], Selection::point(1)).unwrap();
    let before = doc.clone();
    let check = |doc: &Document| {
        assert_eq!(doc.text(), before.text());
        assert_eq!(doc.revision(), before.revision());
        assert_eq!(doc.log().len(), before.log().len());
        for &id in &v {
            assert_eq!(doc.selection(id), before.selection(id));
        }
    };
    // Change set of the wrong length.
    let wrong_len = Transaction::new(ChangeSet::identity(5), None);
    assert!(matches!(
        doc.commit(v[0], wrong_len),
        Err(CommitError::Transaction(TransactionError::ChangeSet(_)))
    ));
    check(&doc);
    // Change set splitting "é".
    let split = Transaction::new(ChangeSet::from_edits(3, [(2..2, "x")]).unwrap(), None);
    assert!(doc.commit(v[0], split).is_err());
    check(&doc);
    // A valid change set with a selection that is out of bounds afterwards.
    let bad_sel = Transaction::new(
        ChangeSet::from_edits(3, [(0..0, "x")]).unwrap(),
        Some(Selection::point(10)),
    );
    assert!(matches!(
        doc.commit(v[0], bad_sel),
        Err(CommitError::Transaction(TransactionError::Selection(_)))
    ));
    check(&doc);
}

#[test]
fn commit_unknown_view_rejected() {
    let (mut doc, _) = doc_with_views("abc", 1);
    let stranger = view_ids(2)[1];
    let txn = Transaction::new(ChangeSet::identity(3), None);
    assert_eq!(
        doc.commit(stranger, txn),
        Err(CommitError::NoSuchView(stranger))
    );
    assert_eq!(
        doc.set_selection(stranger, Selection::point(0)),
        Err(CommitError::NoSuchView(stranger))
    );
    assert_eq!(doc.selection(stranger), None);
}

#[test]
fn set_selection_validates() {
    let (mut doc, v) = doc_with_views("é", 1);
    assert_eq!(
        doc.set_selection(v[0], Selection::point(1)),
        Err(CommitError::Transaction(TransactionError::Selection(
            TextError::NotCharBoundary { offset: 1 }
        )))
    );
    assert_eq!(doc.selection(v[0]), Some(&Selection::point(0)));
}

#[test]
fn add_and_remove_views() {
    let (mut doc, v) = doc_with_views("abc", 2);
    assert_eq!(doc.views().count(), 2);
    assert!(doc.remove_view(v[0]));
    assert!(!doc.remove_view(v[0]));
    assert_eq!(doc.views().collect::<Vec<_>>(), [v[1]]);
    assert_eq!(doc.selection(v[0]), None);
}

#[test]
fn map_from_validates_against_text() {
    let (mut doc, v) = doc_with_views("é", 1);
    let txn = Transaction::insert(doc.text(), doc.selection(v[0]).unwrap(), "a").unwrap();
    doc.commit(v[0], txn).unwrap();
    // 0 at revision 0 maps (After) past the insert, to 1.
    let mut ok = [0, 2];
    doc.map_from(Revision::ZERO, &mut ok, Assoc::After).unwrap();
    assert_eq!(ok, [1, 3]);
    // 1 was inside "é" at revision 0: the error names it there.
    let mut bad = [0, 1];
    assert_eq!(
        doc.map_from(Revision::ZERO, &mut bad, Assoc::After),
        Err(MapError::Text(TextError::NotCharBoundary { offset: 1 }))
    );
    assert_eq!(bad, [0, 1]);
}

#[test]
fn line_ending_detection() {
    let detect = |s: &str| LineEnding::detect(&Text::from(s));
    assert_eq!(detect(""), LineEnding::Lf);
    assert_eq!(detect("a\nb"), LineEnding::Lf);
    assert_eq!(detect("a\r\nb\r\nc\n"), LineEnding::Crlf);
    assert_eq!(detect("a\r\nb\n"), LineEnding::Lf, "ties go to LF");
    assert_eq!(detect("\r\r\n"), LineEnding::Crlf);
    // Long enough to span many chunks (especially with `small-chunks`).
    // Ropey never splits a CRLF pair between chunks, so detection need not
    // see one split (it still handles a split if a rope ever makes one).
    let long = "abcdefg\r\n".repeat(500);
    assert_eq!(detect(&long), LineEnding::Crlf);
    let text = Text::from(long.as_str());
    let crlf_split = text
        .chunks()
        .scan(0, |end, c| {
            *end += c.len();
            Some(*end)
        })
        .any(|end| end < long.len() && long.as_bytes()[end - 1] == b'\r');
    assert!(!crlf_split, "ropey keeps each CRLF in one chunk");
    assert_eq!(LineEnding::Crlf.as_str(), "\r\n");
    assert_eq!(LineEnding::Lf.as_str(), "\n");
    assert_eq!(
        Document::new(Text::from(long), None).line_ending(),
        LineEnding::Crlf
    );
}

/// `RevisionLog::map_untouched` chains `ChangeSet::map_untouched` through
/// every entry after `from`, and gives `None` for an evicted or future
/// revision.
#[test]
fn log_maps_an_untouched_range_through_every_entry() {
    let three = NonZeroUsize::new(3).unwrap();
    // Five inserts at 0 on an empty text: lengths 1..=5.
    let log = log_of(&inserts(0, 5), RevisionLog::with_limits(three, usize::MAX));
    // At r2 (length 2), 1..2 is after every later insert at 0: shifted 3.
    assert_eq!(log.map_untouched(rev(2), rev(5), 1, 2), Some((4, 5)));
    assert_eq!(log.map_untouched(rev(5), rev(5), 1, 2), Some((1, 2)));
    // 0..1 has an insert at its start.
    assert_eq!(log.map_untouched(rev(2), rev(5), 0, 1), None);
    assert_eq!(log.map_untouched(rev(1), rev(5), 1, 1), None, "evicted");
    assert_eq!(log.map_untouched(rev(5), rev(4), 0, 0), None, "future");
    // Untouched through the first entries but not the last.
    let changes = [
        ChangeSet::from_edits(4, [(0..0, "x")]).unwrap(),
        ChangeSet::from_edits(5, [(5..5, "y")]).unwrap(),
        ChangeSet::from_edits(6, [(3..4, "")]).unwrap(),
    ];
    let two = log_of(&changes[..2], RevisionLog::new());
    assert_eq!(two.map_untouched(rev(0), rev(2), 2, 4), Some((3, 5)));
    let all = log_of(&changes, RevisionLog::new());
    assert_eq!(all.map_untouched(rev(0), rev(3), 2, 4), None);
    assert_eq!(all.map_untouched(rev(2), rev(3), 1, 2), Some((1, 2)));
}

/// Stage 8: markers follow every commit, undo, redo and history jump of
/// their document; an invalidated marker stays gone after undo.
#[test]
fn markers_follow_commits_and_history() {
    use crate::Owner;
    use crate::marker::{MarkerSpec, Namespace, OnDelete};
    let (mut doc, views) = doc_with_views("hello world", 1);
    let v = views[0];
    let ns = Namespace::at(1);
    let world = doc
        .add_marker(MarkerSpec::new(6, 11, ns, Owner::CONFIG))
        .unwrap();
    let hello = doc
        .add_marker(MarkerSpec {
            on_delete: OnDelete::Invalidate,
            ..MarkerSpec::new(0, 5, ns, Owner::CONFIG)
        })
        .unwrap();
    let range = |d: &Document, id| d.markers().get(id).map(|m| (m.start, m.end));
    // Insert "big " before "world".
    let txn = Transaction::new(ChangeSet::from_edits(11, [(6..6, "big ")]).unwrap(), None);
    doc.commit(v, txn).unwrap();
    assert_eq!(range(&doc, world), Some((10, 15)));
    doc.undo(v).unwrap();
    assert_eq!(range(&doc, world), Some((6, 11)));
    doc.redo(v).unwrap();
    assert_eq!(range(&doc, world), Some((10, 15)));
    // Delete "hello": the invalidating marker goes, and undo does not
    // bring it back.
    doc.checkpoint();
    let txn = Transaction::new(ChangeSet::from_edits(15, [(0..5, "")]).unwrap(), None);
    doc.commit(v, txn).unwrap();
    assert_eq!(range(&doc, hello), None);
    assert_eq!(range(&doc, world), Some((5, 10)));
    doc.undo(v).unwrap();
    assert_eq!(range(&doc, hello), None);
    assert_eq!(range(&doc, world), Some((10, 15)));
    // A jump to the root maps markers through each step in turn (Stage 8
    // review F1), as undoing them one by one does.
    doc.goto(v, NodeId::ROOT).unwrap();
    assert_eq!(range(&doc, world), Some((6, 11)));
    // Removal.
    assert!(doc.remove_marker(world));
    assert!(doc.markers().is_empty());
}

/// Review (Stage 8): commits `edits` in turn on a document of `s`, each
/// its own history node.
fn review_history(s: &str, edits: &[(std::ops::Range<usize>, &str)]) -> (Document, ViewId) {
    let (mut doc, views) = doc_with_views(s, 1);
    for (r, ins) in edits {
        doc.checkpoint();
        let len = doc.text().byte_len();
        let txn = Transaction::new(
            ChangeSet::from_edits(len, [(r.clone(), *ins)]).unwrap(),
            None,
        );
        doc.commit(views[0], txn).unwrap();
        doc.checkpoint();
    }
    (doc, views[0])
}

/// Review (Stage 8): a history jump maps markers through one composed
/// change set, while the changeset module says position trackers
/// (selections, markers) map "through each change set in order, never
/// through a composition". Jumping to the root must leave a marker where
/// undoing each step does. "aQb": delete "Q", then insert "Z" there; a
/// non-growing Collapse marker on "Z".
#[test]
fn review_goto_maps_markers_as_undoing_each_step_does() {
    use crate::Owner;
    use crate::marker::{MarkerSpec, Namespace};
    // Two documents with the same history and marker (built twice: a
    // clone takes a new marker tag, Stage 8 review F3).
    let make = || {
        let (mut doc, v) = review_history("aQb", &[(1..2, ""), (1..1, "Z")]);
        assert_eq!(doc.text().to_string(), "aZb");
        let id = doc
            .add_marker(MarkerSpec::new(1, 2, Namespace::at(1), Owner::CONFIG))
            .unwrap();
        (doc, v, id)
    };
    let (mut stepped, v, stepped_id) = make();
    let (mut jumped, w, jumped_id) = make();
    stepped.undo(v).unwrap();
    stepped.undo(v).unwrap();
    jumped.goto(w, NodeId::ROOT).unwrap();
    assert_eq!(stepped.text().to_string(), "aQb");
    assert_eq!(jumped.text().to_string(), "aQb");
    let range = |d: &Document, id| d.markers().get(id).map(|m| (m.start, m.end));
    assert_eq!(
        range(&jumped, jumped_id),
        range(&stepped, stepped_id),
        "goto(root) (left) vs undo twice (right)"
    );
}

/// Review (Stage 8): the same through deletions only. "ad": insert "b",
/// then "c" after it; an empty Invalidate marker between "b" and "c".
/// Undoing twice keeps it (each deletion only touches it); the jump's
/// composed deletion of "bc" holds it strictly inside and removes it.
#[test]
fn review_goto_invalidates_markers_as_undoing_each_step_does() {
    use crate::marker::{MarkerSpec, Namespace, OnDelete};
    use crate::{Assoc, Owner};
    let make = || {
        let (mut doc, v) = review_history("ad", &[(1..1, "b"), (2..2, "c")]);
        assert_eq!(doc.text().to_string(), "abcd");
        let id = doc
            .add_marker(MarkerSpec {
                start_gravity: Assoc::Before,
                end_gravity: Assoc::Before,
                on_delete: OnDelete::Invalidate,
                ..MarkerSpec::new(2, 2, Namespace::at(1), Owner::CONFIG)
            })
            .unwrap();
        (doc, v, id)
    };
    let (mut stepped, v, stepped_id) = make();
    let (mut jumped, w, jumped_id) = make();
    stepped.undo(v).unwrap();
    stepped.undo(v).unwrap();
    jumped.goto(w, NodeId::ROOT).unwrap();
    assert_eq!(jumped.text().to_string(), stepped.text().to_string());
    let range = |d: &Document, id| d.markers().get(id).map(|m| (m.start, m.end));
    assert_eq!(
        range(&jumped, jumped_id),
        range(&stepped, stepped_id),
        "goto(root) (left) vs undo twice (right)"
    );
}

/// Review (Stage 8): "an ID from one document never resolves in another".
/// A cloned document keeps its store's tag (documented: existing IDs
/// resolve in the copy), but markers added afterwards to the original and
/// to the copy get the same ID, so each copy's new handle resolves in the
/// other, to a different marker.
#[test]
fn review_markers_added_after_a_clone_have_distinct_ids() {
    use crate::Owner;
    use crate::marker::{MarkerSpec, Namespace};
    let (mut doc, _) = doc_with_views("abcdef", 1);
    let ns = Namespace::at(1);
    doc.add_marker(MarkerSpec::new(0, 1, ns, Owner::CONFIG))
        .unwrap();
    let mut copy = doc.clone();
    let in_doc = doc
        .add_marker(MarkerSpec::new(2, 3, ns, Owner::CONFIG))
        .unwrap();
    let in_copy = copy
        .add_marker(MarkerSpec::new(4, 6, ns, Owner::CONFIG))
        .unwrap();
    assert_ne!(
        in_doc, in_copy,
        "two different markers in two documents got the same ID"
    );
    assert_eq!(
        copy.markers().get(in_doc).map(|m| (m.start, m.end)),
        None,
        "the original's new marker resolves in the copy"
    );
}

/// The selection version counts a view's own selection changes: a
/// different selection set, or a commit on its behalf (edits, undo). An
/// equal selection, an identity commit that keeps it, and another view's
/// edit (which only maps it) do not count.
#[test]
fn selection_version_counts_only_a_views_own_changes() {
    let (mut doc, v) = doc_with_views("abc", 2);
    let version = |doc: &Document, i: usize| doc.selection_version(v[i]).unwrap();
    assert_eq!((version(&doc, 0), version(&doc, 1)), (0, 0));
    doc.set_selection(v[0], Selection::point(0)).unwrap();
    assert_eq!(version(&doc, 0), 0, "the same selection");
    doc.set_selection(v[0], Selection::point(2)).unwrap();
    assert_eq!(version(&doc, 0), 1);
    let keep = Transaction::new(ChangeSet::identity(3), None);
    doc.commit(v[0], keep).unwrap();
    assert_eq!(version(&doc, 0), 1, "an identity commit that keeps it");
    // v[1] edits: v[0]'s selection is mapped, not moved by v[0].
    let txn = Transaction::insert(doc.text(), doc.selection(v[1]).unwrap(), "x").unwrap();
    doc.commit(v[1], txn).unwrap();
    assert_eq!(doc.selection(v[0]), Some(&Selection::point(3)));
    assert_eq!((version(&doc, 0), version(&doc, 1)), (1, 1));
    doc.undo(v[0]).unwrap();
    assert_eq!(version(&doc, 0), 2, "undo on behalf of v[0]");
    assert_eq!(version(&doc, 1), 1);
    assert!(doc.remove_view(v[1]));
    assert_eq!(doc.selection_version(v[1]), None);
}

/// A selection from an older revision maps forward as a commit maps
/// other views' selections; an evicted revision gives `None`.
#[test]
fn map_selection_from_maps_like_a_commit_or_gives_none() {
    let log = RevisionLog::with_limits(NonZeroUsize::new(1).unwrap(), usize::MAX);
    let mut doc = Document::new(Text::from("abc needle"), None).with_log(log);
    let views = view_ids(1);
    doc.add_view(views[0]);
    let saved = Selection::single(Range::new(4, 10));
    let insert = |doc: &mut Document, s: &str| {
        let changes = ChangeSet::from_edits(doc.text().byte_len(), [(0..0, s)]).unwrap();
        doc.commit(views[0], Transaction::new(changes, None))
            .unwrap();
    };
    insert(&mut doc, "XYZ");
    assert_eq!(
        doc.map_selection_from(rev(0), &saved),
        Some(Selection::single(Range::new(7, 13)))
    );
    assert_eq!(doc.map_selection_from(rev(1), &saved), Some(saved.clone()));
    insert(&mut doc, "Q");
    assert_eq!(doc.map_selection_from(rev(0), &saved), None, "evicted");
}

#[test]
fn review_an_offset_inside_a_deleted_character_is_rejected() {
    // Owner review 4: offset 1 is inside `é` (bytes 0..2) at revision 0.
    // Before the edit it was rejected; once the `é` was deleted it mapped
    // to 0, a valid-looking cursor. Both mappings check the text at `from`.
    let (mut doc, v) = doc_with_views("éa", 1);
    let inside = Selection::point(1);
    assert_eq!(doc.map_selection_from(rev(0), &inside), None);
    let delete = ChangeSet::from_edits(3, [(0..2, "")]).unwrap();
    doc.commit(v[0], Transaction::new(delete, None)).unwrap();
    assert_eq!(doc.map_selection_from(rev(0), &inside), None);
    let mut positions = [1];
    assert_eq!(
        doc.map_from(rev(0), &mut positions, Assoc::After),
        Err(MapError::Text(TextError::NotCharBoundary { offset: 1 }))
    );
    assert_eq!(positions, [1], "unchanged on error");
    // A boundary at revision 0 still maps.
    assert_eq!(
        doc.map_selection_from(rev(0), &Selection::point(2)),
        Some(Selection::point(0))
    );
}

/// Owner audit: `append_untracked` left the history at the old length
/// (`reset_untracked` rebuilds it): an undo of an edit made before the
/// append failed with a length mismatch. A read-only document's history
/// starts over at the appended text; a writable one refuses the append.
#[test]
fn review_an_untracked_append_keeps_the_history_in_step() {
    let edit = |doc: &mut Document, v: ViewId| {
        let len = doc.text().byte_len();
        let insert = ChangeSet::from_edits(len, [(len..len, "x")]).unwrap();
        doc.commit(v, Transaction::new(insert, None)).unwrap();
    };
    // Edited, then made read-only (as an output pane is) and appended to.
    let (mut doc, v) = doc_with_views("ab", 1);
    edit(&mut doc, v[0]);
    doc.set_read_only(true);
    doc.append_untracked("cd");
    assert_eq!(doc.text().to_string(), "abxcd");
    doc.set_read_only(false);
    // Nothing from before the append to undo; never a length mismatch.
    let undone = doc.undo(v[0]);
    assert!(
        !matches!(undone, Err(CommitError::Transaction(_))),
        "{undone:?}"
    );
    assert_eq!(doc.text().to_string(), "abxcd");
    edit(&mut doc, v[0]);
    doc.undo(v[0]).unwrap();
    assert_eq!(doc.text().to_string(), "abxcd");
}

/// A writable document refuses an untracked append (its history would
/// no longer fit its text): a debug assertion, nothing done in release.
#[cfg(not(debug_assertions))]
#[test]
fn a_writable_document_refuses_an_untracked_append() {
    let (mut doc, v) = doc_with_views("ab", 1);
    let revision = doc.revision();
    assert_eq!(doc.append_untracked("cd"), revision);
    assert_eq!(doc.text().to_string(), "ab");
    let _ = v;
}

#[test]
fn a_read_only_document_refuses_commits() {
    let (mut doc, v) = doc_with_views("abc", 1);
    let txn = || Transaction::new(ChangeSet::from_edits(3, [(0..0, "x")]).unwrap(), None);
    doc.commit(v[0], txn()).unwrap();
    doc.undo(v[0]).unwrap();
    assert!(!doc.is_read_only());
    doc.set_read_only(true);
    assert!(doc.is_read_only());
    let (text, revision, head) = (doc.text().to_string(), doc.revision(), doc.history().head());
    assert_eq!(doc.commit(v[0], txn()), Err(CommitError::ReadOnly));
    assert_eq!(
        doc.commit_with(v[0], txn(), Record::step(Timestamp::ZERO)),
        Err(CommitError::ReadOnly)
    );
    assert_eq!(doc.undo(v[0]), Err(CommitError::ReadOnly));
    assert_eq!(doc.redo(v[0]), Err(CommitError::ReadOnly));
    assert_eq!(doc.goto(v[0], NodeId::ROOT), Err(CommitError::ReadOnly));
    assert_eq!(doc.text().to_string(), text);
    assert_eq!(doc.revision(), revision);
    assert_eq!(doc.history().head(), head);
    doc.set_read_only(false);
    doc.redo(v[0]).unwrap();
}

#[test]
fn append_untracked_maps_selections_and_leaves_no_history() {
    let (mut doc, v) = doc_with_views("abc", 2);
    // Only a read-only document (an output pane) is appended to.
    doc.set_read_only(true);
    doc.set_selection(v[0], Selection::single(Range::new(0, 1)))
        .unwrap();
    doc.set_selection(v[1], Selection::point(3)).unwrap();
    let id = doc
        .add_marker(MarkerSpec::new(
            1,
            2,
            crate::marker::Namespace::at(7),
            crate::editor::Owner::CONFIG,
        ))
        .expect("marker in range");
    let before = doc.revision();
    let rev = doc.append_untracked("def\n");
    assert_eq!(doc.text().to_string(), "abcdef\n");
    assert_eq!(rev, doc.revision());
    assert_eq!(rev, before.next());
    assert_eq!(
        doc.selection(v[0]),
        Some(&Selection::single(Range::new(0, 1)))
    );
    // A cursor at the very end stays: an output pane does not follow its
    // output (Stage 11c-1).
    assert_eq!(doc.selection(v[1]), Some(&Selection::point(3)));
    let m = doc.markers().get(id).unwrap();
    assert_eq!((m.start, m.end), (1, 2));
    assert_eq!(doc.history().len(), 1);
    assert_eq!(doc.history().head(), NodeId::ROOT);
    assert!(!doc.is_modified());
    // The empty piece changes nothing.
    assert_eq!(doc.append_untracked(""), rev);

    let rev2 = doc.reset_untracked("xy");
    assert_eq!(doc.text().to_string(), "xy");
    assert_eq!(rev2, rev.next());
    assert_eq!(doc.history().len(), 1);
    for &id in &v {
        doc.selection(id).unwrap().validate(doc.text()).unwrap();
    }
}

/// Owner audit: a jump over several history steps mapped other views'
/// selections through the steps composed, but markers through each step:
/// a cursor at 5, where one branch's text is replaced by another's, went
/// to 5 after the jump and to 8 when the same steps were taken one by
/// one. Selections now follow each step, as markers do.
#[test]
fn review_a_jump_maps_other_views_through_each_step() {
    let ins = |doc: &mut Document, v: ViewId, at: usize, s: &str| {
        let len = doc.text().byte_len();
        let c = ChangeSet::from_edits(len, [(at..at, s)]).unwrap();
        doc.commit(v, Transaction::new(c, None)).unwrap();
    };
    for b_at in 0..12 {
        let (mut doc, v) = doc_with_views("0123456789", 2);
        ins(&mut doc, v[0], 5, "abc");
        let n1 = doc.history().head();
        doc.undo(v[0]).unwrap();
        ins(&mut doc, v[0], 5, "XY");
        doc.set_selection(v[1], Selection::point(b_at)).unwrap();
        let mut stepwise = doc.clone();
        doc.goto(v[0], n1).unwrap();
        stepwise.undo(v[0]).unwrap();
        stepwise.goto(v[0], n1).unwrap();
        assert_eq!(doc.history().head(), stepwise.history().head());
        assert_eq!(
            doc.selection(v[1]),
            stepwise.selection(v[1]),
            "cursor at {b_at}"
        );
    }
}
