//! Revision-checked proposals (Stage 12a T3, DECISIONS 125).

use proptest::prelude::*;

use super::*;
use crate::{CommitError, Text, Transaction};

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn revision(ed: &Editor, v: ViewId) -> Revision {
    ed.view_document(v).unwrap().1.revision()
}

fn history_len(ed: &Editor, v: ViewId) -> usize {
    ed.view_document(v).unwrap().1.history().len()
}

/// Inserting `s` at every head of `v`, built against the text as it is.
fn insert(ed: &Editor, v: ViewId, s: &str) -> Transaction {
    let doc = ed.view_document(v).unwrap().1;
    Transaction::insert(doc.text(), ed.selection(v).unwrap(), s).unwrap()
}

#[test]
fn a_proposal_at_the_current_revision_commits() {
    let (mut ed, v) = editor("abc");
    let r0 = revision(&ed, v);
    let txn = insert(&ed, v, "x");
    let r1 = ed.propose(v, r0, txn).unwrap();
    assert!(r1 > r0);
    assert_eq!(revision(&ed, v), r1);
    // At the head of the Normal-mode block range over `a`.
    assert_eq!(text(&ed, v), "axbc");
    assert_eq!(history_len(&ed, v), 2, "one undo step");
    ed.undo(v).unwrap();
    assert_eq!(text(&ed, v), "abc");
}

#[test]
fn a_stale_proposal_is_refused_and_changes_nothing() {
    let (mut ed, v) = editor("abc");
    let r0 = revision(&ed, v);
    let typed = insert(&ed, v, "1");
    ed.commit(v, typed).unwrap();
    let (r1, before, selection, history) = (
        revision(&ed, v),
        text(&ed, v),
        ed.selection(v).unwrap().clone(),
        history_len(&ed, v),
    );
    let late = insert(&ed, v, "2");
    assert_eq!(
        ed.propose(v, r0, late),
        Err(ProposeError::Stale {
            expected: r0,
            current: r1
        })
    );
    assert_eq!(text(&ed, v), before);
    assert_eq!(ed.selection(v).unwrap(), &selection);
    assert_eq!(revision(&ed, v), r1);
    assert_eq!(history_len(&ed, v), history);
    let shown = ProposeError::Stale {
        expected: r0,
        current: r1,
    }
    .to_string();
    assert!(shown.contains("stale"), "{shown}");
}

#[test]
fn a_proposal_after_undo_to_the_same_text_is_stale() {
    let (mut ed, v) = editor("abc");
    let r1 = revision(&ed, v);
    let read = text(&ed, v);
    let typed = insert(&ed, v, "z");
    ed.commit(v, typed).unwrap();
    ed.undo(v).unwrap();
    assert_eq!(text(&ed, v), read, "the text is back");
    let current = revision(&ed, v);
    assert_ne!(current, r1, "but the revision moved on");
    let txn = insert(&ed, v, "y");
    assert_eq!(
        ed.propose(v, r1, txn),
        Err(ProposeError::Stale {
            expected: r1,
            current
        })
    );
    assert_eq!(text(&ed, v), "abc");
}

#[test]
fn an_invalid_proposal_is_an_editor_error_not_a_partial_commit() {
    let (mut ed, v) = editor("abc");
    let r0 = revision(&ed, v);
    // Built for a longer text: its change set does not fit this one.
    let other = Text::from("abcdef");
    let sel = crate::Selection::single(crate::Range::point(6));
    let txn = Transaction::insert(&other, &sel, "!").unwrap();
    assert!(matches!(
        ed.propose(v, r0, txn),
        Err(ProposeError::Editor(EditorError::Commit(
            CommitError::Transaction(_)
        )))
    ));
    assert_eq!(text(&ed, v), "abc");
    assert_eq!(revision(&ed, v), r0);
    let gone = ViewId::default();
    let txn = insert(&ed, v, "x");
    assert_eq!(
        ed.propose(gone, r0, txn),
        Err(ProposeError::Editor(EditorError::NoSuchView(gone)))
    );
}

proptest! {
    // `PROPTEST_CASES` sets the count (256 by default).
    #![proptest_config(ProptestConfig::default())]
    #[test]
    fn proposals_commit_only_at_their_revision(
        steps in prop::collection::vec((any::<bool>(), any::<prop::sample::Index>()), 1..40),
    ) {
        let (mut ed, v) = editor("");
        let mut seen = vec![revision(&ed, v)];
        for (propose, pick) in steps {
            let current = revision(&ed, v);
            let before = text(&ed, v);
            let txn = insert(&ed, v, "a");
            if propose {
                let expected = *pick.get(&seen);
                match ed.propose(v, expected, txn) {
                    Ok(r) => {
                        prop_assert_eq!(expected, current);
                        prop_assert!(r > current);
                        prop_assert_eq!(text(&ed, v).len(), before.len() + 1);
                    }
                    Err(e) => {
                        prop_assert_ne!(expected, current);
                        prop_assert_eq!(e, ProposeError::Stale { expected, current });
                        prop_assert_eq!(revision(&ed, v), current);
                        prop_assert_eq!(text(&ed, v), before);
                    }
                }
            } else {
                ed.commit(v, txn).unwrap();
            }
            seen.push(revision(&ed, v));
        }
    }
}
