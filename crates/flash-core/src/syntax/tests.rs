//! Edit points, pending edits, and language detection (Stage 9).

use std::path::Path;

use super::*;
use crate::document::Document;
use crate::editor::{Editor, Owner, ViewId};
use crate::{ChangeSet, Text, Transaction};

fn edits(before: &str, changes: &ChangeSet) -> Vec<SyntaxEdit> {
    let old = Text::from(before);
    let mut new = old.clone();
    changes.apply(&mut new).unwrap();
    let mut out = Vec::new();
    edits_for(&old, changes, &new, &mut out);
    out
}

fn p(row: usize, column: usize) -> Point {
    Point { row, column }
}

#[test]
fn edit_points_of_one_insertion() {
    let c = ChangeSet::from_edits(5, [(4..4, "X\nY")]).unwrap();
    assert_eq!(
        edits("ab\ncd", &c),
        [SyntaxEdit {
            start_byte: 4,
            old_end_byte: 4,
            new_end_byte: 7,
            start: p(1, 1),
            old_end: p(1, 1),
            new_end: p(2, 1),
        }]
    );
}

#[test]
fn edit_points_of_a_deletion_across_lines() {
    let c = ChangeSet::from_edits(8, [(1..7, "")]).unwrap();
    assert_eq!(
        edits("ab\ncd\nef", &c),
        [SyntaxEdit {
            start_byte: 1,
            old_end_byte: 7,
            new_end_byte: 1,
            start: p(0, 1),
            old_end: p(2, 1),
            new_end: p(0, 1),
        }]
    );
}

/// The second group's positions are in the text with the first applied
/// (Tree-sitter applies edits one after another).
#[test]
fn edit_points_of_several_groups_are_sequential() {
    let c = ChangeSet::from_edits(7, [(1..1, "\n"), (5..6, "")]).unwrap();
    let e = edits("aaa\nbbb", &c);
    assert_eq!(e.len(), 2);
    assert_eq!(
        e[1],
        SyntaxEdit {
            start_byte: 6,
            old_end_byte: 7,
            new_end_byte: 6,
            start: p(2, 1),
            old_end: p(2, 2),
            new_end: p(2, 1),
        }
    );
}

#[test]
fn then_concatenates_or_resets() {
    let e = |n: usize| SyntaxEdit {
        start_byte: n,
        old_end_byte: n,
        new_end_byte: n + 1,
        start: p(0, n),
        old_end: p(0, n),
        new_end: p(0, n + 1),
    };
    let a = Edits::Incremental {
        base: Revision(3),
        edits: vec![e(1)],
    };
    let b = Edits::Incremental {
        base: Revision(5),
        edits: vec![e(2)],
    };
    assert_eq!(
        a.clone().then(b.clone(), true),
        Edits::Incremental {
            base: Revision(3),
            edits: vec![e(1), e(2)]
        }
    );
    assert_eq!(a.clone().then(b.clone(), false), Edits::Reset);
    assert_eq!(Edits::Reset.then(b, true), Edits::Reset);
    assert_eq!(a.then(Edits::Reset, true), Edits::Reset);
}

fn doc_with_language(s: &str) -> (Document, ViewId) {
    let mut doc = Document::new(Text::from(s), None);
    let mut views: slotmap::SlotMap<ViewId, ()> = slotmap::SlotMap::with_key();
    let v = views.insert(());
    doc.add_view(v);
    doc.set_language(Some(LanguageId::at(0)));
    doc.set_highlighted(true, 1);
    (doc, v)
}

fn insert_at(doc: &mut Document, v: ViewId, at: &[usize], s: &str) {
    let len = doc.text().byte_len();
    let c = ChangeSet::from_edits(len, at.iter().map(|&a| (a..a, s))).unwrap();
    doc.commit(v, Transaction::new(c, None)).unwrap();
}

#[test]
fn documents_record_edits_only_with_a_language() {
    let mut doc = Document::new(Text::from("abc"), None);
    let mut views: slotmap::SlotMap<ViewId, ()> = slotmap::SlotMap::with_key();
    let v = views.insert(());
    doc.add_view(v);
    insert_at(&mut doc, v, &[1], "x");
    assert_eq!(doc.language(), None);
    assert_eq!(doc.take_pending_edits(), Edits::Reset);

    let (mut doc, v) = doc_with_language("abc");
    // Nothing was ever submitted: the worker has no tree.
    assert_eq!(doc.take_pending_edits(), Edits::Reset);
    let base = doc.revision();
    insert_at(&mut doc, v, &[1], "x");
    insert_at(&mut doc, v, &[0], "\n");
    match doc.take_pending_edits() {
        Edits::Incremental { base: b, edits } => {
            assert_eq!(b, base);
            assert_eq!(edits.len(), 2);
            assert_eq!(edits[1].new_end, p(1, 0));
        }
        Edits::Reset => panic!("expected incremental edits"),
    }
    // Taken: nothing pending, based on the current revision.
    assert_eq!(
        doc.take_pending_edits(),
        Edits::Incremental {
            base: doc.revision(),
            edits: vec![]
        }
    );
    // Clearing the language stops recording.
    doc.set_language(None);
    insert_at(&mut doc, v, &[0], "y");
    assert_eq!(doc.take_pending_edits(), Edits::Reset);
}

#[test]
fn many_groups_reset_pending_edits() {
    let text = "a\n".repeat(5_000);
    let (mut doc, v) = doc_with_language(&text);
    doc.take_pending_edits();
    let at: Vec<usize> = (0..5_000).map(|i| i * 2).collect();
    insert_at(&mut doc, v, &at, "x");
    assert_eq!(doc.take_pending_edits(), Edits::Reset);
    // The undo of it is as many groups.
    doc.undo(v).unwrap();
    assert_eq!(doc.take_pending_edits(), Edits::Reset);
    // A small edit after it is incremental again.
    insert_at(&mut doc, v, &[0], "x");
    assert!(matches!(
        doc.take_pending_edits(),
        Edits::Incremental { edits, .. } if edits.len() == 1
    ));
}

fn editor_with_languages() -> Editor {
    let mut ed = Editor::new(80, 24);
    ed.register_language(
        LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    ed.register_language(
        LanguageInfo {
            name: "python".into(),
            extensions: vec!["py".into()],
            first_lines: vec!["#!/usr/bin/env python".into(), "#!/usr/bin/python".into()],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    ed
}

#[test]
fn detection_by_extension_then_first_line() {
    let ed = editor_with_languages();
    let name = |path: &str, text: &str| {
        ed.detect_language(Some(Path::new(path)), &Text::from(text))
            .and_then(|id| ed.language_info(id))
            .map(|info| info.name.clone())
    };
    assert_eq!(name("src/a.rs", ""), Some("rust".into()));
    assert_eq!(name("A.RS", ""), Some("rust".into()));
    assert_eq!(
        name("script", "#!/usr/bin/env python3\nprint(1)\n"),
        Some("python".into())
    );
    assert_eq!(name("notes.txt", "hello"), None);
    assert_eq!(ed.detect_language(None, &Text::from("fn main() {}")), None);
}

#[test]
fn opened_documents_get_their_language_and_the_command_changes_it() {
    let mut ed = editor_with_languages();
    let doc = ed.open(Text::from("fn main() {}\n"), Some("main.rs".into()));
    assert_eq!(ed.language_name(doc), Some("rust"));
    ed.set_language(doc, Some("python")).unwrap();
    assert_eq!(ed.language_name(doc), Some("python"));
    assert!(ed.set_language(doc, Some("cobol")).is_err());
    assert_eq!(ed.language_name(doc), Some("python"), "unchanged");
    ed.set_language(doc, None).unwrap();
    assert_eq!(ed.language_name(doc), None);

    // `:language` through the command line.
    ed.open_view(doc).unwrap();
    ed.command_line("language rust");
    assert_eq!(ed.language_name(doc), Some("rust"));
    ed.command_line("language none");
    assert_eq!(ed.language_name(doc), None);
}

/// The `syntax` option turns highlighting off and on; the document keeps
/// its language throughout (owner decision 2026-11-18).
#[test]
fn the_syntax_option_turns_highlighting_off_and_on() {
    use crate::editor::{OptionId, OptionValue, Scope};
    let mut ed = editor_with_languages();
    let doc = ed.open(Text::from(""), Some("main.rs".into()));
    assert!(ed.document(doc).unwrap().is_highlighted());
    ed.set_option(Scope::Global, OptionId::SYNTAX, OptionValue::Bool(false))
        .unwrap();
    assert!(!ed.document(doc).unwrap().is_highlighted());
    assert_eq!(ed.language_name(doc), Some("rust"));
    ed.set_option(Scope::Global, OptionId::SYNTAX, OptionValue::Bool(true))
        .unwrap();
    assert!(ed.document(doc).unwrap().is_highlighted());
    assert_eq!(ed.language_name(doc), Some("rust"));
}

/// A cached span across a window's edge keeps its parts outside the
/// window; past the cap only the new result is kept.
#[test]
fn an_install_replaces_spans_inside_its_windows_only() {
    use crate::marker::ScopeId;
    let span = |start, end, scope| SyntaxSpan {
        start,
        end,
        scope: ScopeId(scope),
    };
    let mut cache = SpanCache::default();
    cache.install(
        vec![span(0, 10, 1), span(20, 30, 1)],
        std::slice::from_ref(&(0..30)),
    );
    cache.install(vec![span(3, 4, 2)], &[3..5, 25..26, 40..40]);
    assert_eq!(
        cache.spans_in(0..100),
        [
            span(0, 3, 1),
            span(3, 4, 2),
            span(5, 10, 1),
            span(20, 25, 1),
            span(26, 30, 1),
        ]
    );
    let many: Vec<SyntaxSpan> = (0..cache::SPANS_KEPT_MAX)
        .map(|i| span(100 + 2 * i, 101 + 2 * i, 3))
        .collect();
    let all = 100..100 + 2 * cache::SPANS_KEPT_MAX;
    cache.install(many, std::slice::from_ref(&all));
    assert!(
        cache.spans_in(0..100).is_empty(),
        "over the cap: only the result"
    );
}

/// Owner syntax review: the points of a 7.8 MB deletion took 6–9 ms,
/// because the deleted bytes were scanned for line breaks. They come from
/// the line index: well under one pass over those bytes.
#[test]
fn review_edit_points_do_not_scan_the_deleted_bytes() {
    let s = "let x = 1;\n".repeat(700_000);
    let old = Text::from(s.as_str());
    let len = old.byte_len();
    let changes = ChangeSet::from_edits(len, [(5..len - 5, "")]).unwrap();
    let mut new = old.clone();
    changes.apply(&mut new).unwrap();
    let started = std::time::Instant::now();
    let newlines: usize = old
        .byte_chunks(5..len - 5)
        .map(|b| b.iter().filter(|&&c| c == b'\n').count())
        .sum();
    let scan = started.elapsed();
    assert_eq!(newlines, 700_000 - 1);
    let started = std::time::Instant::now();
    let mut out = Vec::new();
    edits_for(&old, &changes, &new, &mut out);
    let took = started.elapsed();
    assert_eq!(out[0].old_end.row, newlines);
    assert!(took * 10 < scan, "{took:?} against one scan of {scan:?}");
}
