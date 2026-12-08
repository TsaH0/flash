//! Multibuffers (ADR-018): excerpts of other documents, edited in place.

use std::path::PathBuf;

use super::test_keys::press;
use super::*;
use crate::{ChangeSet, Range, Selection, Transaction};

fn text(ed: &Editor, doc: DocumentId) -> String {
    ed.document(doc).unwrap().text().to_string()
}

fn blocks(ed: &Editor, doc: DocumentId) -> usize {
    ed.document(doc).unwrap().display().blocks().len()
}

/// Two files, a multibuffer showing line 1 of `a` and line 0 of `b`.
fn scene() -> (
    Editor,
    DocumentId,
    DocumentId,
    DocumentId,
    Owner,
    MultiBufferId,
) {
    let mut ed = Editor::new(80, 24);
    let a = ed.open(
        Text::from("a0\na1\na2\na3\n"),
        Some(PathBuf::from("/w/a.rs")),
    );
    let b = ed.open(Text::from("b0\nb1"), Some(PathBuf::from("/w/b.rs")));
    let owner = ed.new_owner("excerpts").unwrap();
    let mb = ed.create_multibuffer(owner, "[review]").unwrap();
    ed.push_excerpt(mb, owner, ExcerptSource::Document(a), 1, 1, 0)
        .unwrap();
    ed.push_excerpt(mb, owner, ExcerptSource::Document(b), 0, 0, 0)
        .unwrap();
    let m = ed.multibuffer_document(mb).unwrap();
    (ed, a, b, m, owner, mb)
}

#[test]
fn excerpts_show_their_lines_under_headers() {
    let (ed, _, _, m, _, _) = scene();
    assert_eq!(text(&ed, m), "a1\nb0\n");
    assert_eq!(blocks(&ed, m), 2);
    assert_eq!(ed.document(m).unwrap().name(), Some("[review]"));
}

#[test]
fn edits_go_to_their_sources_and_undo_together() {
    let (mut ed, a, b, m, _, _) = scene();
    let v = ed.open_view(m).unwrap();
    // A cursor in each excerpt; one keystroke types in both files.
    ed.set_selection(
        v,
        Selection::new(vec![Range::new(0, 0), Range::new(3, 3)], 0).unwrap(),
    )
    .unwrap();
    press(&mut ed, "i X esc");
    assert_eq!(text(&ed, m), "Xa1\nXb0\n");
    assert_eq!(text(&ed, a), "a0\nXa1\na2\na3\n");
    assert_eq!(text(&ed, b), "Xb0\nb1");
    // Undone from one of the files: both files, and the multibuffer.
    let va = ed.open_view(a).unwrap();
    press(&mut ed, "u");
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(text(&ed, a), "a0\na1\na2\na3\n");
    assert_eq!(text(&ed, b), "b0\nb1");
    assert_eq!(text(&ed, m), "a1\nb0\n");
}

#[test]
fn edits_elsewhere_show_in_the_multibuffer() {
    let (mut ed, a, b, m, owner, mb) = scene();
    let va = ed.open_view(a).unwrap();
    // A line above the excerpt moves it; a change in it shows.
    let edit = ChangeSet::from_edits(12, [(0..0, "new\n"), (3..4, "A")]).unwrap();
    ed.commit(va, Transaction::new(edit, None)).unwrap();
    ed.flush_events();
    assert_eq!(text(&ed, m), "A1\nb0\n");
    // Text typed at the end of a file without a final break is the
    // excerpt's own once it reaches there.
    ed.push_excerpt(mb, owner, ExcerptSource::Document(b), 1, 1, 0)
        .unwrap();
    let vb = ed.open_view(b).unwrap();
    let edit = ChangeSet::from_edits(5, [(2..2, "?"), (5..5, "!")]).unwrap();
    ed.commit(vb, Transaction::new(edit, None)).unwrap();
    ed.flush_events();
    assert_eq!(text(&ed, m), "A1\nb0?\nb1!\n");
    assert_eq!(
        ed.excerpt_source(m, 4),
        Some((b, 1)),
        "offsets map to the source"
    );
}

#[test]
fn nothing_crosses_an_excerpts_edge() {
    let (mut ed, a, _, m, _, _) = scene();
    let v = ed.open_view(m).unwrap();
    // The separator is read-only: joining the excerpts is refused.
    let join = ChangeSet::from_edits(6, [(2..3, "")]).unwrap();
    assert!(matches!(
        ed.commit(v, Transaction::new(join, None)),
        Err(EditorError::Commit(crate::CommitError::ReadOnlyRange))
    ));
    // Text past the last separator belongs to no file: undone.
    let past = ChangeSet::from_edits(6, [(6..6, "zz")]).unwrap();
    ed.commit(v, Transaction::new(past, None)).unwrap();
    ed.flush_events();
    assert_eq!(text(&ed, m), "a1\nb0\n");
    assert_eq!(text(&ed, a), "a0\na1\na2\na3\n");
    assert!(ed.message().contains("no excerpt"), "{}", ed.message());
}

#[test]
fn touching_spans_widen_one_excerpt() {
    let (mut ed, a, _, m, owner, mb) = scene();
    let (first, _) = ed
        .push_excerpt(mb, owner, ExcerptSource::Document(a), 2, 2, 0)
        .unwrap();
    let (again, _) = ed
        .push_excerpt(mb, owner, ExcerptSource::Document(a), 1, 1, 1)
        .unwrap();
    assert_eq!(first, again);
    assert_eq!(text(&ed, m), "a0\na1\na2\nb0\n");
    assert_eq!(blocks(&ed, m), 2);
    // Only the owner changes it; clearing empties it.
    let other = ed.new_owner("other").unwrap();
    assert_eq!(
        ed.clear_multibuffer(mb, other),
        Err(MultiBufferError::NotOwner)
    );
    ed.clear_multibuffer(mb, owner).unwrap();
    assert_eq!(text(&ed, m), "");
    assert_eq!(blocks(&ed, m), 0);
}

#[test]
fn a_file_not_open_shows_once_loaded() {
    let (mut ed, _, _, m, owner, mb) = scene();
    ed.take_requests();
    ed.push_excerpt(
        mb,
        owner,
        ExcerptSource::Path(PathBuf::from("/w/c.rs")),
        1,
        1,
        0,
    )
    .unwrap();
    let opens: Vec<Place> = ed
        .take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Open { target, .. } => Some(target.place),
            _ => None,
        })
        .collect();
    assert_eq!(opens, [Place::Background]);
    ed.flush_events();
    assert_eq!(text(&ed, m), "a1\nb0\n");
    ed.open(Text::from("c0\nc1\n"), Some(PathBuf::from("/w/c.rs")));
    ed.flush_events();
    assert_eq!(text(&ed, m), "a1\nb0\nc1\n");
}

#[test]
fn closed_sources_and_owners_take_their_excerpts() {
    let (mut ed, a, b, m, owner, mb) = scene();
    ed.close_document(a).unwrap();
    ed.flush_events();
    assert_eq!(text(&ed, m), "b0\n");
    assert_eq!(
        ed.push_excerpt(mb, owner, ExcerptSource::Document(m), 0, 0, 0)
            .map(|_| ()),
        Err(MultiBufferError::Nested)
    );
    ed.remove_owner(owner);
    assert!(ed.document(m).is_none(), "its buffer closed with it");
    assert_eq!(ed.multibuffer_document(mb), None);
    assert!(ed.document(b).is_some());
}

#[test]
fn ret_goes_to_the_source() {
    let mut ed = Editor::new(80, 24);
    let a = ed.open(Text::from("a0\na1\na2\n"), Some(PathBuf::from("/w/a.rs")));
    let mb = ed.create_multibuffer(Owner::BUILTIN, "[m]").unwrap();
    ed.push_excerpt(mb, Owner::BUILTIN, ExcerptSource::Document(a), 2, 2, 0)
        .unwrap();
    let m = ed.multibuffer_document(mb).unwrap();
    let v = ed.open_view(m).unwrap();
    ed.set_selection(v, Selection::point(1)).unwrap();
    ed.run_named("multibuffer-goto-source", &Context::default());
    let f = ed.focus().unwrap();
    assert_eq!(ed.view(f).unwrap().doc(), a);
    assert_eq!(ed.selection(f).unwrap().primary().head(), 7);
}

#[test]
fn undo_in_the_multibuffer_reaches_the_sources() {
    let (mut ed, a, b, m, _, _) = scene();
    let v = ed.open_view(m).unwrap();
    ed.set_selection(v, Selection::point(3)).unwrap();
    press(&mut ed, "i Y esc");
    assert_eq!(text(&ed, b), "Yb0\nb1");
    press(&mut ed, "u");
    assert_eq!(text(&ed, m), "a1\nb0\n");
    assert_eq!(text(&ed, b), "b0\nb1");
    press(&mut ed, "U");
    assert_eq!(text(&ed, b), "Yb0\nb1");
    assert_eq!(text(&ed, a), "a0\na1\na2\na3\n");
}
