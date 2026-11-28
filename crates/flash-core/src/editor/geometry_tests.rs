//! Stage 11a T4: line numbers and one text width (design §4.1).

use super::gutter::{Geometry, file_lines};
use super::test_keys::press;
use super::*;
use crate::syntax::LanguageInfo;
use crate::{ChangeSet, Range, Transaction};

/// `n` lines ("x\n" each) and then `rest`, in one editor `width` wide,
/// with `line-numbers` set to `numbers`.
fn editor(width: u16, n: usize, rest: &str, numbers: &str) -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(width, 24);
    let text = "x\n".repeat(n) + rest;
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    ed.command_line(&format!("set line-numbers {numbers}"));
    (ed, doc, view)
}

fn geo(ed: &Editor, view: ViewId) -> (u16, u16) {
    let g = ed.geometry(view).unwrap();
    (g.gutter, g.text_width)
}

/// Inserts one line at the start of `view`'s document.
fn insert_line(ed: &mut Editor, view: ViewId) {
    let doc = ed.view(view).unwrap().doc();
    let len = ed.document(doc).unwrap().text().byte_len();
    let c = ChangeSet::from_edits(len, [(0..0, "x\n")]).unwrap();
    ed.commit(view, Transaction::new(c, None)).unwrap();
}

#[test]
fn the_synthetic_last_row_is_not_counted() {
    assert_eq!(file_lines(&Text::from("a\nb\n")), 2);
    assert_eq!(file_lines(&Text::from("a\r\nb\r\n")), 2);
    assert_eq!(file_lines(&Text::from("a\nb\r")), 2);
    assert_eq!(file_lines(&Text::from("a\nb")), 2);
    assert_eq!(file_lines(&Text::from("")), 1);
    assert_eq!(file_lines(&Text::from("\n")), 1);
}

#[test]
fn off_has_no_gutter() {
    let (ed, _, v) = editor(80, 999, "", "off");
    assert_eq!(
        ed.geometry(v),
        Some(Geometry {
            gutter: 0,
            text_width: 80
        })
    );
}

#[test]
fn the_gutter_shows_at_gutter_plus_8_and_hides_below() {
    // 999 lines: 3 digits, a 4-column gutter, shown from 12 columns.
    let (mut ed, _, v) = editor(12, 999, "", "absolute");
    assert_eq!(geo(&ed, v), (4, 8));
    ed.handle(&Event::Resize {
        width: 11,
        height: 24,
    });
    assert_eq!(geo(&ed, v), (0, 11));
    ed.handle(&Event::Resize {
        width: 12,
        height: 24,
    });
    assert_eq!(geo(&ed, v), (4, 8));
    // By a split: each pane's own width decides.
    ed.handle(&Event::Resize {
        width: 24,
        height: 24,
    });
    ed.command_line("vsplit");
    for &(view, rect) in ed.tiles() {
        let want = if rect.width >= 12 {
            (4, rect.width - 4)
        } else {
            (0, rect.width)
        };
        assert_eq!(geo(&ed, view), want, "a pane {} wide", rect.width);
    }
    assert!(
        ed.tiles().iter().any(|(_, r)| r.width < 12),
        "one pane is under 12"
    );
}

/// The owner's test: a pane fixed at 12 columns; growing from 999 to 1,000
/// lines hides the gutter (5 + 8 > 12), and undo brings it back.
#[test]
fn fixed_width_digit_growth_hides_and_restores_the_gutter() {
    let (mut ed, _, v) = editor(12, 999, "", "absolute");
    assert_eq!(geo(&ed, v), (4, 8));
    insert_line(&mut ed, v);
    assert_eq!(geo(&ed, v), (0, 12));
    ed.undo(v).unwrap();
    assert_eq!(geo(&ed, v), (4, 8));
}

#[test]
fn sibling_panes_follow_999_to_1000_by_edit_and_undo() {
    // The last line holds both cursors at column 35: visible at text
    // width 36, not at 35 unless the pane scrolls.
    let (mut ed, doc, a) = editor(81, 998, &"y".repeat(60), "absolute");
    ed.command_line("vsplit");
    let b = ed.focus().unwrap();
    let last = ed.document(doc).unwrap().text().byte_len() - 60;
    for v in [a, b] {
        ed.set_selection(v, Selection::single(Range::new(last + 35, last + 36)))
            .unwrap();
    }
    let visible = |ed: &Editor, v: ViewId| {
        let view = ed.view(v).unwrap();
        let column = view.cursor().unwrap().column;
        let width = usize::from(ed.geometry(v).unwrap().text_width);
        view.left() <= column && column < view.left() + width
    };
    assert_eq!((geo(&ed, a).0, geo(&ed, b).0), (4, 4));
    ed.set_focus(a).unwrap();
    insert_line(&mut ed, a);
    assert_eq!((geo(&ed, a).0, geo(&ed, b).0), (5, 5));
    assert!(
        visible(&ed, a) && visible(&ed, b),
        "both panes keep their cursor on screen"
    );
    ed.undo(a).unwrap();
    assert_eq!((geo(&ed, a).0, geo(&ed, b).0), (4, 4));
    assert!(visible(&ed, a) && visible(&ed, b));
}

#[test]
fn layout_wraps_at_the_text_width() {
    let (mut ed, doc, v) = editor(20, 99, &"z".repeat(40), "absolute");
    ed.command_line("set soft-wrap true");
    // 100 lines: 3 digits, a 4-column gutter, 16 columns of text.
    assert_eq!(geo(&ed, v), (4, 16));
    let document = ed.document(doc).unwrap();
    let view = ed.view(v).unwrap();
    let rows: Vec<(usize, usize)> = view
        .layout()
        .rows(document, 99, 0)
        .map(|r| (r.start, r.end))
        .collect();
    let start = 2 * 99;
    assert_eq!(rows[0], (start, start + 16), "rows break at the text width");
}

/// Review Focus 1: double-width graphemes at the minimum text width.
#[test]
fn wide_graphemes_at_the_minimum_width() {
    let (mut ed, doc, v) = editor(12, 998, &"日".repeat(9), "absolute");
    ed.command_line("set soft-wrap true");
    assert_eq!(geo(&ed, v), (4, 8));
    let document = ed.document(doc).unwrap();
    let rows: Vec<usize> = ed
        .view(v)
        .unwrap()
        .layout()
        .rows(document, 998, 0)
        .map(|r| (r.end - r.start) / 3)
        .collect();
    assert_eq!(rows, [4, 4, 1]);
}

/// Review Focus 5: a tab-indented line at text width 8, wrap off.
#[test]
fn tabs_scroll_at_the_text_width() {
    let (mut ed, doc, v) = editor(12, 998, &("\t".repeat(10) + "x\n"), "absolute");
    assert_eq!(geo(&ed, v), (4, 8));
    let start = ed.document(doc).unwrap().text().line_start(998).unwrap();
    ed.set_selection(v, Selection::single(Range::new(start, start + 1)))
        .unwrap();
    for _ in 0..10 {
        press(&mut ed, "l");
        let view = ed.view(v).unwrap();
        let column = view.cursor().unwrap().column;
        assert!(
            view.left() <= column && column < view.left() + 8,
            "{column} from {}",
            view.left()
        );
    }
}

/// With wrap off the layout configuration does not change with the text
/// width, so the syntax key must hold the width itself: a gutter turned
/// off in a wide view (whose windows grow with its width) asks for the
/// bytes now shown without any scroll.
#[test]
fn a_gutter_toggle_queues_syntax_windows_with_wrap_off() {
    let mut ed = Editor::new(400, 24);
    ed.register_language(
        LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    let text = "x".repeat(200_000) + "\n";
    let doc = ed.open(Text::from(text), Some("main.rs".into()));
    let v = ed.open_view(doc).unwrap();
    ed.command_line("set line-numbers absolute");
    ed.set_selection(v, Selection::single(Range::new(150_000, 150_001)))
        .unwrap();
    let end = |ed: &mut Editor| {
        ed.take_requests()
            .into_iter()
            .filter_map(|r| match r {
                Request::Syntax(j) => j.windows.iter().map(|w| w.end).max(),
                _ => None,
            })
            .max()
    };
    let before = end(&mut ed).expect("a first job");
    let left = ed.view(v).unwrap().left();
    ed.command_line("set line-numbers off");
    assert_eq!(ed.view(v).unwrap().left(), left, "nothing scrolled");
    let after = end(&mut ed);
    assert!(
        after.is_some_and(|a| a > before),
        "{after:?} after {before}"
    );
}

/// Labels per visual row (design §4.1).
#[test]
fn row_label_rules() {
    use super::gutter::Label;
    let lab = |number, current| Some(Label { number, current });
    let (mut ed, doc, v) = editor(80, 9, "", "absolute");
    assert_eq!(
        ed.row_label(v, 0, 0),
        lab(1, true),
        "the cursor is on line 0"
    );
    assert_eq!(ed.row_label(v, 4, 0), lab(5, false));
    assert_eq!(ed.row_label(v, 4, 1), None, "a continuation row");
    assert_eq!(ed.row_label(v, 9, 0), None, "the synthetic last row");
    ed.command_line("set line-numbers relative");
    let line5 = ed.document(doc).unwrap().text().line_start(5).unwrap();
    ed.set_selection(v, Selection::single(Range::new(line5, line5 + 1)))
        .unwrap();
    assert_eq!(ed.row_label(v, 3, 0), lab(2, false));
    assert_eq!(ed.row_label(v, 5, 0), lab(6, true), "its own number");
    assert_eq!(ed.row_label(v, 8, 0), lab(3, false));
    // The cursor on the synthetic row of "a\nb\n": it stays blank, the
    // last real line shows 1.
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("a\nb\n"), None);
    let v = ed.open_view(doc).unwrap();
    ed.command_line("set line-numbers relative");
    ed.set_mode(v, ModeId::INSERT);
    ed.set_selection(v, Selection::point(4)).unwrap();
    assert_eq!(ed.row_label(v, 1, 0), lab(1, false));
    assert_eq!(ed.row_label(v, 0, 0), lab(2, false));
    assert_eq!(ed.row_label(v, 2, 0), None);
    // Off, or hidden: no labels.
    ed.command_line("set line-numbers off");
    assert_eq!(ed.row_label(v, 0, 0), None);
}

/// A review on `stage-11b` (P3): a double-width grapheme at the last text
/// column is cut by the right edge, and a cut grapheme is drawn as blanks.
/// Scrolling fits the cursor grapheme's whole width, not just where it
/// starts: in a 10-column pane (gutter 2, text 8), `7l` on `1234567日`
/// shows all of `日`.
#[test]
fn a_wide_cursor_grapheme_at_the_right_edge_is_scrolled_into_view() {
    for numbers in ["off", "absolute"] {
        let (mut ed, _, v) = editor(10, 0, "1234567日", numbers);
        let width = usize::from(geo(&ed, v).1);
        press(&mut ed, "7 l");
        let view = ed.view(v).unwrap();
        let column = view.cursor().unwrap().column;
        assert_eq!(column, 7, "{numbers}");
        assert!(
            view.left() <= column && column + 2 <= view.left() + width,
            "{numbers}: 日 at {column}..{} from {} in {width}",
            column + 2,
            view.left()
        );
    }
}
