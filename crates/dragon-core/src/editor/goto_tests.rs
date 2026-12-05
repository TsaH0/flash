//! Stage 11b-1 T3: goto, visual-row motions, paging and view mode `z`,
//! as Helix 25.07.1 (`commands.rs.txt` `goto_*`, `scroll`, `page_*`;
//! `view-lib.rs.txt` `align_view`), with `scrolloff` 0: Dragon has no
//! scrolloff option.

use super::test_keys::{covers, press};
use super::*;
use crate::{Range, Selection};

/// `n` lines `line0\n` … (line `i` starts at `start(i)`).
fn lines(n: usize) -> String {
    (0..n).map(|i| format!("line{i}\n")).collect()
}

fn start(i: usize) -> usize {
    (0..i).map(|j| format!("line{j}\n").len()).sum()
}

/// An editor `w` × `h` (the view is `h - 1` rows: the status line).
fn editor(s: &str, w: u16, h: u16) -> (Editor, ViewId) {
    let mut ed = Editor::new(w, h);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn primary(ed: &Editor, v: ViewId) -> (usize, usize) {
    let r = *ed.selection(v).unwrap().primary();
    (r.start(), r.end())
}

fn anchor_head(ed: &Editor, v: ViewId) -> (usize, usize) {
    let r = *ed.selection(v).unwrap().primary();
    (r.anchor(), r.head())
}

fn top(ed: &Editor, v: ViewId) -> usize {
    ed.view(v).unwrap().top()
}

fn mode(ed: &Editor, v: ViewId) -> ModeId {
    ed.view(v).unwrap().mode()
}

fn at(ed: &mut Editor, v: ViewId, pos: usize) {
    ed.set_selection(v, Selection::single(Range::new(pos, pos + 1)))
        .unwrap();
}

#[test]
fn big_g_goes_to_a_line_only_with_a_count() {
    let (mut ed, v) = editor(&lines(30), 80, 10);
    press(&mut ed, "G");
    assert_eq!(primary(&ed, v), (0, 1), "no count: nothing");
    press(&mut ed, "5 G");
    assert_eq!(primary(&ed, v).0, start(4));
    // Past the end: the last line, never the empty row after a final
    // newline.
    press(&mut ed, "9 9 G");
    assert_eq!(primary(&ed, v).0, start(29));
    // Select mode: Helix's `goto_line` moves (it does not extend).
    press(&mut ed, "v 3 G");
    assert_eq!(primary(&ed, v), (start(2), start(2) + 1));
    assert_eq!(mode(&ed, v), ModeId::EXTEND);
    covers(&ed, &["normal G", "select G"]);
}

#[test]
fn g_g_goes_to_the_start_or_a_counted_line() {
    let (mut ed, v) = editor(&lines(30), 80, 10);
    at(&mut ed, v, start(7));
    press(&mut ed, "g g");
    assert_eq!(primary(&ed, v), (0, 1));
    press(&mut ed, "5 g g");
    assert_eq!(primary(&ed, v).0, start(4));
    // Select mode extends from the anchor.
    at(&mut ed, v, start(3));
    press(&mut ed, "v g g");
    assert_eq!(anchor_head(&ed, v), (start(3) + 1, 0));
    covers(&ed, &["normal g g", "select g g"]);
}

#[test]
fn g_e_goes_to_the_last_line_not_the_synthetic_row() {
    for text in ["a\nb\nc\n", "a\nb\nc"] {
        let (mut ed, v) = editor(text, 80, 10);
        press(&mut ed, "g e");
        assert_eq!(primary(&ed, v), (4, 5), "{text:?}");
        press(&mut ed, "g g v g e");
        assert_eq!(anchor_head(&ed, v), (0, 5), "{text:?}: extended");
        covers(&ed, &["normal g e", "select g e"]);
    }
}

#[test]
fn g_bar_goes_to_a_column() {
    let (mut ed, v) = editor("abcdef\nxy", 80, 10);
    press(&mut ed, "4 g |");
    assert_eq!(primary(&ed, v), (3, 4));
    press(&mut ed, "9 g |");
    assert_eq!(primary(&ed, v), (6, 7), "at most the line's end");
    press(&mut ed, "g |");
    assert_eq!(primary(&ed, v), (0, 1));
    press(&mut ed, "v 3 g |");
    assert_eq!(anchor_head(&ed, v), (0, 3));
    covers(&ed, &["normal g |", "select g |"]);
}

#[test]
fn g_s_goes_to_the_first_non_whitespace() {
    let (mut ed, v) = editor("   ab\n\t \nx", 80, 10);
    at(&mut ed, v, 4);
    press(&mut ed, "g s");
    assert_eq!(primary(&ed, v), (3, 4));
    // A blank line: unchanged.
    at(&mut ed, v, 6);
    press(&mut ed, "g s");
    assert_eq!(primary(&ed, v), (6, 7));
    at(&mut ed, v, 4);
    press(&mut ed, "v l g s");
    assert_eq!(anchor_head(&ed, v), (5, 3), "extended back");
    covers(&ed, &["normal g s", "select g s"]);
}

#[test]
fn g_t_c_b_go_to_the_window_rows() {
    let (mut ed, v) = editor(&lines(30), 80, 10);
    press(&mut ed, "g b");
    assert_eq!(primary(&ed, v).0, start(8), "the last of 9 rows");
    press(&mut ed, "g t");
    assert_eq!(primary(&ed, v).0, start(0));
    press(&mut ed, "g c");
    assert_eq!(primary(&ed, v).0, start(4));
    press(&mut ed, "3 g t");
    assert_eq!(primary(&ed, v).0, start(2));
    press(&mut ed, "2 g b");
    assert_eq!(primary(&ed, v).0, start(7));
    // Scrolled: rows of the view, not of the text.
    press(&mut ed, "2 0 G");
    assert_eq!(top(&ed, v), 11);
    press(&mut ed, "g t");
    assert_eq!(primary(&ed, v).0, start(11));
    // A short text: the last row is the text's.
    let (mut ed2, v2) = editor("a\nb\nc", 80, 10);
    press(&mut ed2, "g b");
    assert_eq!(primary(&ed2, v2), (4, 5));
    press(&mut ed2, "v g t");
    assert_eq!(anchor_head(&ed2, v2), (5, 0), "select mode extends");
    covers(&ed, &["normal g t", "normal g c", "normal g b"]);
    covers(&ed2, &["normal g b", "select g t"]);
}

#[test]
fn g_dot_goes_to_the_last_modification() {
    let (mut ed, v) = editor("abc\ndef", 80, 10);
    press(&mut ed, "g .");
    assert_eq!(primary(&ed, v), (0, 1), "no edit yet: nothing");
    press(&mut ed, "j l i X esc g g");
    assert_eq!(
        ed.view_document(v).unwrap().1.text().to_string(),
        "abc\ndXef"
    );
    press(&mut ed, "g .");
    assert_eq!(primary(&ed, v), (6, 7), "after the inserted X");
    press(&mut ed, "g g v g .");
    assert_eq!(anchor_head(&ed, v), (0, 7));
    covers(&ed, &["normal g .", "select g ."]);
}

#[test]
fn g_n_and_g_p_switch_the_tile_between_documents() {
    let mut ed = Editor::new(80, 10);
    let a = ed.open(Text::from("A"), None);
    let va = ed.open_view(a).unwrap();
    let b = ed.open(Text::from("B"), None);
    let doc_of = |ed: &Editor| ed.view(ed.focus().unwrap()).unwrap().doc();
    press(&mut ed, "g n");
    assert_eq!(doc_of(&ed), b);
    assert_eq!(ed.tiles().len(), 1, "the same tile");
    press(&mut ed, "g p");
    assert_eq!(doc_of(&ed), a);
    assert_eq!(ed.focus(), Some(va), "the view of A off screen is reused");
    // Past the last: it wraps.
    press(&mut ed, "g p");
    assert_eq!(doc_of(&ed), b);
    // One document: nothing happens.
    let (mut ed2, v2) = editor("x", 80, 10);
    press(&mut ed2, "g n");
    assert_eq!(ed2.focus(), Some(v2));
    covers(&ed, &["normal g n", "normal g p"]);
    covers(&ed2, &["normal g n"]);
}

/// `j`/`k` move by visual rows (Helix); `g j`/`g k` by file lines. With
/// wrap off the two agree.
#[test]
fn j_k_move_by_visual_rows_and_g_j_g_k_by_lines() {
    let text = format!("{}\nb\n", "a".repeat(15));
    let (mut ed, v) = editor(&text, 10, 10);
    ed.command_line("set soft-wrap true");
    press(&mut ed, "j");
    assert_eq!(primary(&ed, v), (10, 11), "the wrapped row of line 0");
    press(&mut ed, "j");
    assert_eq!(primary(&ed, v), (16, 17), "line 1");
    press(&mut ed, "k");
    assert_eq!(primary(&ed, v), (10, 11));
    press(&mut ed, "g g g j");
    assert_eq!(primary(&ed, v), (16, 17), "a file line at once");
    press(&mut ed, "g k");
    assert_eq!(primary(&ed, v), (0, 1));
    press(&mut ed, "down up");
    assert_eq!(primary(&ed, v), (0, 1));
    press(&mut ed, "v j");
    assert_eq!(anchor_head(&ed, v), (0, 11), "select mode extends by rows");
    press(&mut ed, "k g j");
    assert_eq!(anchor_head(&ed, v), (0, 17));
    press(&mut ed, "g k");
    assert_eq!(anchor_head(&ed, v), (0, 1));
    press(&mut ed, "down up");
    // Wrap off: j is a file line.
    let (mut ed2, v2) = editor(&text, 10, 10);
    press(&mut ed2, "j");
    assert_eq!(primary(&ed2, v2), (16, 17));
    covers(
        &ed,
        &[
            "normal j",
            "normal k",
            "normal g j",
            "normal g k",
            "normal down",
            "normal up",
        ],
    );
    covers(
        &ed,
        &[
            "select j",
            "select k",
            "select g j",
            "select g k",
            "select down",
            "select up",
        ],
    );
}

/// `C-f`/`C-b` scroll a page and keep the cursor unless it would leave
/// the view; `C-d`/`C-u` move the view and the cursor half a page.
#[test]
fn paging() {
    let (mut ed, v) = editor(&lines(30), 80, 10);
    press(&mut ed, "C-f");
    assert_eq!(top(&ed, v), 9);
    assert_eq!(primary(&ed, v).0, start(9), "the cursor came along");
    press(&mut ed, "C-b");
    assert_eq!(top(&ed, v), 0);
    assert_eq!(primary(&ed, v).0, start(8), "to the last visible row");
    press(&mut ed, "g g C-d");
    assert_eq!((top(&ed, v), primary(&ed, v).0), (4, start(4)));
    press(&mut ed, "C-u");
    assert_eq!((top(&ed, v), primary(&ed, v).0), (0, start(0)));
    press(&mut ed, "pagedown");
    assert_eq!(top(&ed, v), 9);
    press(&mut ed, "pageup");
    assert_eq!(top(&ed, v), 0);
    // Select mode keeps the anchor (Helix's `scroll`).
    press(&mut ed, "g g v C-f");
    assert_eq!(anchor_head(&ed, v).0, 0);
    assert_eq!(mode(&ed, v), ModeId::EXTEND);
    press(&mut ed, "C-b C-d C-u pagedown pageup");
    covers(
        &ed,
        &["normal C-f", "normal C-b", "normal C-d", "normal C-u"],
    );
    covers(&ed, &["normal pagedown", "normal pageup"]);
    covers(
        &ed,
        &[
            "select C-f",
            "select C-b",
            "select C-d",
            "select C-u",
            "select pagedown",
            "select pageup",
        ],
    );
}

#[test]
fn view_mode_aligns_and_scrolls() {
    let (mut ed, v) = editor(&lines(30), 80, 10);
    press(&mut ed, "1 6 G");
    assert_eq!(top(&ed, v), 7);
    press(&mut ed, "z z");
    assert_eq!(top(&ed, v), 11, "centred: 4 rows above");
    press(&mut ed, "z t");
    assert_eq!(top(&ed, v), 15);
    press(&mut ed, "z b");
    assert_eq!(top(&ed, v), 7);
    press(&mut ed, "z c");
    assert_eq!(top(&ed, v), 11);
    press(&mut ed, "z j");
    assert_eq!(top(&ed, v), 12);
    press(&mut ed, "3 z k");
    assert_eq!(top(&ed, v), 9);
    assert_eq!(primary(&ed, v).0, start(15), "still visible: unchanged");
    // Scrolled past the cursor: it moves to the first visible row.
    press(&mut ed, "8 z j");
    assert_eq!(top(&ed, v), 17);
    assert_eq!(primary(&ed, v).0, start(17));
    press(&mut ed, "z down z up");
    assert_eq!(top(&ed, v), 17);
    // Paging and search inside view mode.
    press(
        &mut ed,
        "z C-b z C-f z C-u z C-d z backspace z space z pageup z pagedown",
    );
    press(&mut ed, "z / l i n e 3 ret");
    press(&mut ed, "z n z N z ? 2 ret");
    covers(
        &ed,
        &[
            "normal z z",
            "normal z t",
            "normal z b",
            "normal z c",
            "normal z j",
            "normal z k",
            "normal z down",
            "normal z up",
            "normal z C-b",
            "normal z C-f",
            "normal z C-u",
            "normal z C-d",
            "normal z backspace",
            "normal z space",
            "normal z pageup",
            "normal z pagedown",
            "normal z /",
            "normal z n",
            "normal z N",
            "normal z ?",
        ],
    );
}

/// `z m` centres the cursor's column (wrap off only).
#[test]
fn z_m_centres_the_column() {
    let text = format!("{}\n", "x".repeat(200));
    let (mut ed, v) = editor(&text, 80, 10);
    at(&mut ed, v, 120);
    press(&mut ed, "z m");
    assert_eq!(ed.view(v).unwrap().left(), 80, "120 - 80/2");
    // Select mode too.
    press(&mut ed, "v z m z z");
    covers(&ed, &["normal z m", "select z m", "select z z"]);
}

#[test]
fn select_mode_view_keys() {
    let (mut ed, v) = editor(&lines(30), 80, 10);
    press(&mut ed, "1 6 G v");
    for keys in [
        "z c",
        "z t",
        "z b",
        "z j",
        "z k",
        "z down",
        "z up",
        "z C-b",
        "z C-f",
        "z C-u",
        "z C-d",
        "z backspace",
        "z space",
        "z pageup",
        "z pagedown",
        "z n",
        "z N",
    ] {
        press(&mut ed, keys);
        assert_eq!(mode(&ed, v), ModeId::EXTEND, "{keys}");
    }
    press(&mut ed, "z / l i n e ret z ? l i n e ret");
    covers(
        &ed,
        &[
            "select z c",
            "select z t",
            "select z b",
            "select z j",
            "select z k",
            "select z down",
            "select z up",
            "select z C-b",
            "select z C-f",
            "select z C-u",
            "select z C-d",
            "select z backspace",
            "select z space",
            "select z pageup",
            "select z pagedown",
            "select z n",
            "select z N",
            "select z /",
            "select z ?",
        ],
    );
}

#[test]
fn select_mode_goto_rest() {
    let mut ed = Editor::new(80, 10);
    let a = ed.open(Text::from("a  b\nc"), None);
    let v = ed.open_view(a).unwrap();
    ed.open(Text::from("B"), None);
    // Helix's `extend_to_line_start`: put_cursor keeps the anchor's
    // grapheme, so from 0..2 it gives 0..1.
    press(&mut ed, "v l home");
    assert_eq!(
        anchor_head(&ed, v),
        (0, 1),
        "home extends to the line start"
    );
    press(&mut ed, "end");
    assert_eq!(anchor_head(&ed, v), (0, 4), "to the last char, kept whole");
    press(&mut ed, "g c g b");
    assert_eq!(mode(&ed, v), ModeId::EXTEND);
    press(&mut ed, "g n");
    covers(
        &ed,
        &[
            "select home",
            "select end",
            "select g c",
            "select g b",
            "select g n",
        ],
    );
    press(&mut ed, "v g p");
    covers(&ed, &["select g p"]);
}

#[test]
fn insert_mode_keys() {
    let (mut ed, v) = editor(&lines(30), 80, 10);
    press(&mut ed, "i end");
    assert_eq!(
        ed.selection(v).unwrap().primary().head(),
        5,
        "after the last char"
    );
    press(&mut ed, "down");
    assert_eq!(ed.selection(v).unwrap().primary().head(), start(1) + 5);
    press(&mut ed, "up pagedown");
    assert_eq!(top(&ed, v), 9);
    press(&mut ed, "pageup");
    assert_eq!(top(&ed, v), 0);
    assert_eq!(mode(&ed, v), ModeId::INSERT);
    covers(
        &ed,
        &[
            "insert end",
            "insert down",
            "insert up",
            "insert pagedown",
            "insert pageup",
        ],
    );
}

/// `end` and `g l` put the cursor on the line's last char (Helix's
/// `goto_line_end`), not after it; on an empty line, on the line start.
#[test]
fn end_and_g_l_go_to_the_last_char() {
    let (mut ed, v) = editor(
        "a  b

c", 80, 10,
    );
    press(&mut ed, "end");
    assert_eq!(primary(&ed, v), (3, 4));
    press(&mut ed, "g h g l");
    assert_eq!(primary(&ed, v), (3, 4));
    press(&mut ed, "j end");
    assert_eq!(primary(&ed, v), (5, 6), "an empty line: its start");
    press(&mut ed, "g g v g l");
    assert_eq!(anchor_head(&ed, v), (0, 4), "select mode extends");
    press(&mut ed, "g h end");
    assert_eq!(anchor_head(&ed, v), (0, 4));
    covers(
        &ed,
        &[
            "normal end",
            "normal g h",
            "normal g l",
            "select g l",
            "select g h",
            "select end",
        ],
    );
}

/// Keys bound before 11b, now checked against Helix: select mode's `h l`
/// (`move_horizontally` with `put_cursor`), `home`, `L`, and the insert
/// keys kept by the owner.
#[test]
fn char_and_line_keys_kept() {
    let (mut ed, v) = editor("abcdef\nxy", 80, 10);
    at(&mut ed, v, 2);
    press(&mut ed, "v h");
    assert_eq!(anchor_head(&ed, v), (3, 1), "h keeps the anchor's grapheme");
    press(&mut ed, "esc");
    at(&mut ed, v, 2);
    press(&mut ed, "v l");
    assert_eq!(anchor_head(&ed, v), (2, 4));
    press(&mut ed, "left right right");
    assert_eq!(anchor_head(&ed, v), (2, 5));
    press(&mut ed, "esc home");
    assert_eq!(primary(&ed, v), (0, 1));
    press(&mut ed, "L");
    assert_eq!(primary(&ed, v), (5, 6), "L: the last char");
    // Insert mode: home, and the Shift keys extend from the cursor.
    press(&mut ed, "a home");
    assert_eq!(ed.selection(v).unwrap().primary().head(), 0);
    press(&mut ed, "S-right S-right");
    assert_eq!(anchor_head(&ed, v), (0, 2));
    press(&mut ed, "S-left");
    assert_eq!(anchor_head(&ed, v), (0, 1));
    press(&mut ed, "end S-home");
    assert_eq!(anchor_head(&ed, v), (6, 0));
    covers(
        &ed,
        &[
            "select h",
            "select l",
            "select left",
            "select right",
            "normal home",
            "normal L",
        ],
    );
    covers(
        &ed,
        &[
            "insert home",
            "insert S-right",
            "insert S-left",
            "insert S-home",
            "insert end",
        ],
    );
}
