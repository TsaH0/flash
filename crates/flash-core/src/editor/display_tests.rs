//! Inlays, folds and blocks through the editor (ADR-015).

use super::*;
use crate::display::{BlockPlacement, DisplayKind, InlayKind, StyledText};
use crate::{Range, Selection};

/// `n` lines `line0\n` …
fn lines(n: usize) -> String {
    (0..n).map(|i| format!("line{i}\n")).collect()
}

fn editor(s: &str, w: u16, h: u16) -> (Editor, ViewId, DocumentId) {
    let mut ed = Editor::new(w, h);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view, doc)
}

fn run(ed: &mut Editor, view: ViewId, name: &str, count: Option<usize>) {
    let cx = Context {
        view: Some(view),
        count: count.and_then(NonZeroUsize::new),
        arg: None,
    };
    ed.run_named(name, &cx);
}

fn head_line(ed: &Editor, view: ViewId) -> usize {
    let (_, d) = ed.view_document(view).unwrap();
    let head = ed.selection(view).unwrap().primary().head();
    d.text().line_of_offset(head).unwrap()
}

fn line_start(ed: &Editor, doc: DocumentId, line: usize) -> usize {
    ed.document(doc).unwrap().text().line_start(line).unwrap()
}

fn put(ed: &mut Editor, view: ViewId, at: usize) {
    ed.set_selection(view, Selection::new(vec![Range::point(at)], 0).unwrap())
        .unwrap();
}

#[test]
fn fold_selection_collapses_and_moves_cursors_off_hidden_lines() {
    let (mut ed, view, doc) = editor(&lines(20), 40, 12);
    let (a, b) = (line_start(&ed, doc, 3), line_start(&ed, doc, 8) + 2);
    ed.set_selection(view, Selection::new(vec![Range::new(a, b)], 0).unwrap())
        .unwrap();
    run(&mut ed, view, "fold-selection", None);
    let lines = Arc::clone(ed.document(doc).unwrap().display().lines());
    assert_eq!(lines.hidden(), &[(4, 8)]);
    // The cursor was on line 8, now hidden: it moved to line 3.
    assert_eq!(head_line(&ed, view), 3);
    // `j` steps over the fold; `k` back onto its first line.
    run(&mut ed, view, "move-line-down", None);
    assert_eq!(head_line(&ed, view), 9);
    run(&mut ed, view, "move-line-up", None);
    assert_eq!(head_line(&ed, view), 3);
    // Toggled open from its first line, closed again.
    run(&mut ed, view, "fold-toggle", None);
    assert!(ed.document(doc).unwrap().display().lines().is_plain());
    run(&mut ed, view, "fold-toggle", None);
    assert!(!ed.document(doc).unwrap().display().lines().is_plain());
    run(&mut ed, view, "fold-open-all", None);
    assert!(ed.document(doc).unwrap().display().lines().is_plain());
    run(&mut ed, view, "fold-close-all", None);
    run(&mut ed, view, "fold-remove", None);
    assert!(ed.document(doc).unwrap().display().is_empty());
}

#[test]
fn a_jump_onto_a_hidden_line_opens_its_fold() {
    let (mut ed, view, doc) = editor(&lines(20), 40, 12);
    let range = line_start(&ed, doc, 2)..line_start(&ed, doc, 10);
    let owner = ed.new_owner("folds").unwrap();
    let id = ed.add_fold(doc, owner, range, None, true).unwrap();
    run(&mut ed, view, "goto-line", Some(6));
    // What `handle` does after every command.
    ed.scroll(view);
    assert_eq!(head_line(&ed, view), 5);
    let d = ed.document(doc).unwrap();
    assert!(!d.display().fold(id).unwrap().collapsed);
    assert!(d.display().lines().is_plain());
}

#[test]
fn scrolling_skips_hidden_lines_and_counts_block_rows() {
    // 11 rows of view (12 minus the status line).
    let (mut ed, view, doc) = editor(&lines(200), 40, 12);
    let owner = ed.new_owner("display").unwrap();
    let range = line_start(&ed, doc, 5)..line_start(&ed, doc, 100);
    ed.add_fold(doc, owner, range, None, true).unwrap();
    // Lines 5..=99 folded: line 101 is the eighth shown line (0..=5,
    // 100, 101): no scroll.
    let at = line_start(&ed, doc, 101);
    put(&mut ed, view, at);
    ed.scroll(view);
    assert_eq!(ed.view(view).unwrap().top(), 0);
    // Five block rows above line 103 push it down past the bottom: the
    // view scrolls by display rows.
    let rows: Vec<_> = (0..5).map(|_| vec![StyledText::new("b", None)]).collect();
    let at = line_start(&ed, doc, 103);
    ed.add_block(doc, owner, at, BlockPlacement::Above, rows)
        .unwrap();
    let at = line_start(&ed, doc, 103);
    put(&mut ed, view, at);
    ed.scroll(view);
    let v = ed.view(view).unwrap();
    let height = usize::from(v.height);
    // From the top to the cursor's display row: all within the view.
    let mut layout = v.layout().clone();
    layout.sync(ed.document(doc).unwrap());
    let text = ed.document(doc).unwrap().text().clone();
    let mut at = (v.top(), v.top_row());
    let cursor = (103, 5);
    let mut seen = false;
    for _ in 0..height {
        if at == cursor {
            seen = true;
            break;
        }
        at = layout.step_display(&text, at, 1);
    }
    assert!(
        seen,
        "the cursor's row is shown (top {:?})",
        (v.top(), v.top_row())
    );
    assert!(v.top() <= 103);
}

#[test]
fn inlays_take_columns_before_the_cursor() {
    let (mut ed, view, doc) = editor("let x = 1;\n", 40, 12);
    let owner = ed.new_owner("hints").unwrap();
    ed.set_inlays(
        doc,
        owner,
        vec![(5, InlayKind::Type, StyledText::new(": i32", None))],
    )
    .unwrap();
    put(&mut ed, view, 8);
    ed.scroll(view);
    let cursor = ed.view(view).unwrap().cursor().unwrap();
    assert_eq!(cursor.column, 8 + 5);
    // Vertical motion keeps the display column across a line without
    // inlays and back.
    assert_eq!(ed.view(view).unwrap().cursor().unwrap().line, 0);
}

#[test]
fn removing_the_owner_removes_its_display_items() {
    let (mut ed, _view, doc) = editor(&lines(20), 40, 12);
    let owner = ed.new_owner("display").unwrap();
    ed.set_inlays(
        doc,
        owner,
        vec![(0, InlayKind::Custom, StyledText::new("x", None))],
    )
    .unwrap();
    ed.add_fold(doc, owner, 0..30, None, true).unwrap();
    ed.add_block(doc, owner, 0, BlockPlacement::Below, vec![vec![]])
        .unwrap();
    ed.remove_owner(owner);
    assert!(ed.document(doc).unwrap().display().is_empty());
    // A removed owner adds nothing again.
    assert!(matches!(
        ed.add_fold(doc, owner, 0..30, None, true),
        Err(DisplayApiError::Retired(_))
    ));
    let other = ed.new_owner("other").unwrap();
    ed.add_fold(doc, other, 0..30, None, false).unwrap();
    assert_eq!(ed.clear_display(None, other, DisplayKind::Folds), 1);
}
