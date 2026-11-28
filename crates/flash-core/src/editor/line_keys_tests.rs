//! Stage 11b-2 T6: the owner's `X` (lines upward, `x` mirrored: Helix
//! 25.07.1's `extend_line_above`) and `V` (lines by the word rule).

use super::test_keys::{covers, press};
use super::*;
use crate::{Range, Selection};

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn at(ed: &mut Editor, v: ViewId, pos: usize) {
    ed.set_selection(v, Selection::single(Range::new(pos, pos + 1)))
        .unwrap();
}

fn sel(ed: &Editor, v: ViewId) -> (usize, usize) {
    let r = ed.selection(v).unwrap().primary();
    (r.anchor(), r.head())
}

// "aa\nbb\ncc\n": lines at 0, 3, 6; the text ends at 9.
const ABC: &str = "aa\nbb\ncc\n";

#[test]
fn x_upward_takes_whole_lines_then_grows() {
    let (mut ed, v) = editor(ABC);
    at(&mut ed, v, 4);
    press(&mut ed, "X");
    assert_eq!(sel(&ed, v), (6, 3), "its line, facing backward");
    press(&mut ed, "X");
    assert_eq!(sel(&ed, v), (6, 0), "one more line up");
    press(&mut ed, "X");
    assert_eq!(sel(&ed, v), (6, 0), "at the first line: unchanged");
    // A count: count - 1 more lines when not yet whole lines.
    at(&mut ed, v, 7);
    press(&mut ed, "3 X");
    assert_eq!(sel(&ed, v), (9, 0));
    // From x's whole line: count lines up.
    at(&mut ed, v, 7);
    press(&mut ed, "x 2 X");
    assert_eq!(sel(&ed, v), (9, 0));
    // CRLF: the line break is two bytes.
    let (mut ed, v) = editor("aa\r\nbb\r\n");
    at(&mut ed, v, 5);
    press(&mut ed, "X");
    assert_eq!(sel(&ed, v), (8, 4));
    covers(&ed, &["normal X"]);
}

#[test]
fn x_upward_in_select_mode_keeps_the_anchor() {
    let (mut ed, v) = editor(ABC);
    at(&mut ed, v, 4);
    press(&mut ed, "v X");
    assert_eq!(sel(&ed, v), (5, 3), "the anchor's grapheme stays selected");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::EXTEND);
    press(&mut ed, "X");
    assert_eq!(sel(&ed, v), (5, 0), "the head grows a line up");
    press(&mut ed, "X");
    assert_eq!(sel(&ed, v), (5, 0));
    covers(&ed, &["select X"]);
}

// "aa bb\ncc\n\ndd": lines at 0, 6, 9 (empty), 10 (unterminated).
const W: &str = "aa bb\ncc\n\ndd";

#[test]
fn v_selects_to_the_line_end_then_moves_by_lines() {
    let (mut ed, v) = editor(W);
    at(&mut ed, v, 3);
    press(&mut ed, "V");
    assert_eq!(sel(&ed, v), (3, 6), "the cursor through the line break");
    press(&mut ed, "V");
    assert_eq!(
        sel(&ed, v),
        (6, 9),
        "the next whole line: moves, not extends"
    );
    press(&mut ed, "V");
    assert_eq!(sel(&ed, v), (9, 10), "an empty line");
    press(&mut ed, "V");
    assert_eq!(
        sel(&ed, v),
        (10, 12),
        "an unterminated last line, to the end"
    );
    press(&mut ed, "V");
    assert_eq!(sel(&ed, v), (10, 12), "the last line: unchanged");
    // From the middle of the unterminated last line.
    at(&mut ed, v, 11);
    press(&mut ed, "V V");
    assert_eq!(sel(&ed, v), (11, 12));
    // A count repeats.
    at(&mut ed, v, 3);
    press(&mut ed, "2 V");
    assert_eq!(sel(&ed, v), (6, 9));
    // After x's whole line: the next whole line.
    at(&mut ed, v, 1);
    press(&mut ed, "x V");
    assert_eq!(sel(&ed, v), (6, 9));
    // A last line with a line break: no line after it.
    let (mut ed, v) = editor("aa\nbb\n");
    at(&mut ed, v, 4);
    press(&mut ed, "V V");
    assert_eq!(sel(&ed, v), (4, 6));
    // A cursor on an empty line already covers that whole line (the
    // same range): V takes the next one, as from a selected empty line.
    let (mut ed, v) = editor("a\n\nb");
    at(&mut ed, v, 2);
    press(&mut ed, "V");
    assert_eq!(sel(&ed, v), (3, 4));
    // From the line above, the empty line is a step of its own.
    at(&mut ed, v, 0);
    press(&mut ed, "V V");
    assert_eq!(sel(&ed, v), (2, 3));
    covers(&ed, &["normal V"]);
}

#[test]
fn v_in_select_mode_keeps_the_anchor() {
    let (mut ed, v) = editor(W);
    at(&mut ed, v, 3);
    press(&mut ed, "v V");
    assert_eq!(sel(&ed, v), (3, 6));
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::EXTEND);
    press(&mut ed, "V");
    assert_eq!(sel(&ed, v), (3, 9), "the head to the next line's end");
    covers(&ed, &["select V"]);
}

/// Review of `c084354` (Medium): select-mode `X` on a forward selection
/// went to the start of the anchor's line, not the head's: the head (its
/// cursor on line three) goes to its own line's start.
#[test]
fn review_select_x_moves_the_head_on_its_own_line() {
    let (mut ed, v) = editor("aa\nbb\ncc\ndd\n");
    ed.set_selection(v, Selection::single(Range::new(3, 8)))
        .unwrap();
    assert_eq!(ed.cursor_position(v), Some(7));
    press(&mut ed, "v X");
    assert_eq!(ed.cursor_position(v), Some(6), "line three's start");
    assert_eq!(sel(&ed, v).0, 3, "the anchor stays");
    // Then up a line.
    press(&mut ed, "X");
    assert_eq!(ed.cursor_position(v), Some(3));
}
