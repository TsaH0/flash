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

// ADR-016: proposals mapped over unrelated edits, multi-document batches
// undone together, anchors.

use crate::{Anchor, AnchorRange, Assoc, ChangeSet, DocProposal, ProposalMode};

fn edit(ed: &Editor, v: ViewId, at: std::ops::Range<usize>, s: &str) -> Transaction {
    let len = ed.view_document(v).unwrap().1.text().byte_len();
    Transaction::new(ChangeSet::from_edits(len, [(at, s)]).unwrap(), None)
}

#[test]
fn a_mapped_proposal_survives_an_edit_elsewhere() {
    let (mut ed, v) = editor("fn a() {}\nfn b() {}\n");
    let r0 = revision(&ed, v);
    // Built at r0: replaces `b` with `bee`.
    let late = edit(&ed, v, 13..14, "bee");
    // Typed since, before it: shifts it.
    let typed = edit(&ed, v, 0..0, "// x\n");
    ed.commit(v, typed).unwrap();
    assert_eq!(
        ed.propose(v, r0, late.clone()).unwrap_err(),
        ProposeError::Stale {
            expected: r0,
            current: revision(&ed, v)
        },
        "strict by default"
    );
    ed.propose_with(v, r0, late, ProposalMode::MapNonOverlapping)
        .unwrap();
    assert_eq!(text(&ed, v), "// x\nfn a() {}\nfn bee() {}\n");
}

#[test]
fn a_mapped_proposal_an_edit_touched_is_a_conflict() {
    let (mut ed, v) = editor("abcdef");
    let r0 = revision(&ed, v);
    let late = edit(&ed, v, 2..4, "XY");
    let typed = edit(&ed, v, 3..3, "!");
    ed.commit(v, typed).unwrap();
    let (before, rev) = (text(&ed, v), revision(&ed, v));
    assert_eq!(
        ed.propose_with(v, r0, late, ProposalMode::MapNonOverlapping),
        Err(ProposeError::Conflict { start: 2, end: 4 })
    );
    assert_eq!((text(&ed, v), revision(&ed, v)), (before, rev));
}

fn cx(v: ViewId) -> Context<'static> {
    Context {
        view: Some(v),
        count: None,
        arg: None,
    }
}

fn two_docs() -> (Editor, ViewId, ViewId, DocumentId, DocumentId) {
    let mut ed = Editor::new(80, 24);
    let a = ed.open(Text::from("alpha\n"), None);
    let va = ed.open_view(a).unwrap();
    let b = ed.open(Text::from("beta\n"), None);
    let vb = ed.open_view(b).unwrap();
    (ed, va, vb, a, b)
}

fn rename(ed: &Editor, doc: DocumentId, at: std::ops::Range<usize>, s: &str) -> DocProposal {
    let d = ed.document(doc).unwrap();
    DocProposal {
        doc,
        expected: d.revision(),
        changes: ChangeSet::from_edits(d.text().byte_len(), [(at, s)]).unwrap(),
    }
}

fn doc_text(ed: &Editor, doc: DocumentId) -> String {
    ed.document(doc).unwrap().text().to_string()
}

#[test]
fn a_batch_commits_everywhere_and_undoes_together() {
    let (mut ed, va, vb, a, b) = two_docs();
    let batch = vec![rename(&ed, a, 0..5, "ALPHA"), rename(&ed, b, 0..4, "BETA")];
    let group = ed.propose_batch(batch, ProposalMode::Strict).unwrap();
    assert_eq!(
        (doc_text(&ed, a), doc_text(&ed, b)),
        ("ALPHA\n".into(), "BETA\n".into())
    );
    let h = ed.document(b).unwrap().history();
    assert_eq!(h.node(h.head()).unwrap().batch(), Some(group));
    // Undo in one buffer undoes both; redo redoes both.
    ed.run_named("undo", &cx(vb));
    assert_eq!(
        (doc_text(&ed, a), doc_text(&ed, b)),
        ("alpha\n".into(), "beta\n".into())
    );
    ed.run_named("redo", &cx(va));
    assert_eq!(
        (doc_text(&ed, a), doc_text(&ed, b)),
        ("ALPHA\n".into(), "BETA\n".into())
    );
    // Edited since in one: the group refuses; undo-local undoes the other.
    let typed = edit(&ed, va, 0..0, "x");
    ed.commit(va, typed).unwrap();
    ed.run_named("undo", &cx(vb));
    assert_eq!(doc_text(&ed, b), "BETA\n", "refused: a diverged");
    assert!(ed.message().contains("undo-local"), "{}", ed.message());
    ed.run_named("undo-local", &cx(vb));
    assert_eq!(
        (doc_text(&ed, a), doc_text(&ed, b)),
        ("xALPHA\n".into(), "beta\n".into())
    );
}

#[test]
fn a_batch_with_one_bad_proposal_commits_nothing() {
    let (mut ed, _va, _vb, a, b) = two_docs();
    let good = rename(&ed, a, 0..5, "ALPHA");
    let stale = rename(&ed, b, 0..4, "BETA");
    // Stale in b: b was edited since.
    let vb = ed.document(b).unwrap().views().next().unwrap();
    let typed = edit(&ed, vb, 0..0, "!");
    ed.commit(vb, typed).unwrap();
    let before = (doc_text(&ed, a), doc_text(&ed, b));
    let err = ed
        .propose_batch(vec![good.clone(), stale.clone()], ProposalMode::Strict)
        .unwrap_err();
    assert!(
        matches!(err, BatchProposeError::Proposal { doc, error: ProposeError::Stale { .. } } if doc == b)
    );
    assert_eq!((doc_text(&ed, a), doc_text(&ed, b)), before);
    // Mapped, the insertion before `beta` touches its start: a conflict.
    let err = ed
        .propose_batch(vec![good.clone(), stale], ProposalMode::MapNonOverlapping)
        .unwrap_err();
    assert!(matches!(
        err,
        BatchProposeError::Proposal {
            error: ProposeError::Conflict { .. },
            ..
        }
    ));
    assert_eq!(
        ed.propose_batch(vec![good.clone(), good], ProposalMode::Strict),
        Err(BatchProposeError::Duplicate(a))
    );
    assert_eq!(
        ed.propose_batch(vec![], ProposalMode::Strict),
        Err(BatchProposeError::Empty)
    );
}

#[test]
fn anchors_follow_edits() {
    let (mut ed, v) = editor("hello world");
    let r0 = revision(&ed, v);
    let typed = edit(&ed, v, 0..0, ">> ");
    ed.commit(v, typed).unwrap();
    let typed = edit(&ed, v, 9..9, "!");
    ed.commit(v, typed).unwrap();
    let doc = ed.view_document(v).unwrap().1;
    let world = Anchor {
        revision: r0,
        offset: 6,
        assoc: Assoc::After,
    };
    assert_eq!(doc.resolve_anchor(world), Ok(10));
    // `hello` with text typed right at its end: kept outside.
    let hello = AnchorRange {
        revision: r0,
        start: 0,
        end: 5,
    };
    assert_eq!(doc.resolve_range(hello), Ok((3, 8)));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Two edits in disjoint places: one committed, the other proposed
    /// at the old revision with mapping, give the text of applying both;
    /// touching ones conflict and change nothing.
    #[test]
    fn mapped_proposals_match_applying_both(
        s in "[a-c\n]{0,24}",
        a in (any::<usize>(), any::<usize>(), "[x\n]{0,3}"),
        b in (any::<usize>(), any::<usize>(), "[y]{0,3}"),
    ) {
        let (mut ed, v) = editor(&s);
        let r0 = revision(&ed, v);
        let span = |(p, q, _): &(usize, usize, String)| {
            let (p, q) = (p % (s.len() + 1), q % (s.len() + 1));
            (p.min(q), p.max(q))
        };
        let (sa, sb) = (span(&a), span(&b));
        let first = edit(&ed, v, sa.0..sa.1, &a.2);
        let late = edit(&ed, v, sb.0..sb.1, &b.2);
        ed.commit(v, first).unwrap();
        let (mid, rev) = (text(&ed, v), revision(&ed, v));
        // Apart: neither touches nor is next to the other.
        let apart = sa.1 < sb.0 || sb.1 < sa.0;
        match ed.propose_with(v, r0, late, ProposalMode::MapNonOverlapping) {
            // `b` changes nothing: there is nothing to touch.
            Ok(_) if sb.0 == sb.1 && b.2.is_empty() => {
                prop_assert_eq!(text(&ed, v), mid);
            }
            // `a` changed nothing: no revision since, `b` commits as is.
            Ok(_) if sa.0 == sa.1 && a.2.is_empty() => {
                prop_assert_eq!(text(&ed, v), format!("{}{}{}", &s[..sb.0], b.2, &s[sb.1..]));
            }
            Ok(_) => {
                prop_assert!(sa.1 <= sb.0 || sb.1 <= sa.0, "overlapping edits mapped");
                let (lo, hi) = if sa <= sb { ((sa, &a.2), (sb, &b.2)) } else { ((sb, &b.2), (sa, &a.2)) };
                let both = format!(
                    "{}{}{}{}{}",
                    &s[..lo.0.0], lo.1, &s[lo.0.1..hi.0.0], hi.1, &s[hi.0.1..]
                );
                prop_assert_eq!(text(&ed, v), both);
            }
            Err(e) => {
                prop_assert!(matches!(e, ProposeError::Conflict { .. }), "{:?}", e);
                prop_assert!(!apart, "apart edits conflicted: {:?} {:?}", sa, sb);
                prop_assert_eq!((text(&ed, v), revision(&ed, v)), (mid, rev));
            }
        }
    }

    /// A batch to three documents, undone, restores each byte for byte.
    #[test]
    fn a_batch_undone_restores_every_document(
        texts in prop::collection::vec("[a-z\n]{0,12}", 3),
        cuts in prop::collection::vec((any::<usize>(), any::<usize>(), "[A-Z]{1,4}"), 3),
    ) {
        let mut ed = Editor::new(80, 24);
        let docs: Vec<DocumentId> = texts
            .iter()
            .map(|t| {
                let d = ed.open(Text::from(t.as_str()), None);
                ed.open_view(d).unwrap();
                d
            })
            .collect();
        let batch = docs
            .iter()
            .zip(&texts)
            .zip(&cuts)
            .map(|((&d, t), (p, q, ins))| {
                let (p, q) = (p % (t.len() + 1), q % (t.len() + 1));
                rename(&ed, d, p.min(q)..p.max(q), ins)
            })
            .collect();
        ed.propose_batch(batch, ProposalMode::Strict).unwrap();
        let v = ed.document(docs[1]).unwrap().views().next().unwrap();
        ed.run_named("undo", &cx(v));
        for (d, t) in docs.iter().zip(&texts) {
            prop_assert_eq!(&doc_text(&ed, *d), t);
        }
    }
}
