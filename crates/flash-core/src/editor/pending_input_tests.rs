//! Stage 11b-1 T1: keys that read the next key (`f t F T r`), `A-.`,
//! and who owns a pending argument. Expected ranges follow Helix
//! 25.07.1's `find_char`, `find_char_line_ending` and `replace`
//! (`docs/reference/helix-25.07.1/commands.rs.txt:1482-1732`).

use super::test_keys::{covers, press};
use super::*;
use crate::{Range, Selection};

/// "one two, three\nfour": o0 n1 e2 _3 t4 w5 o6 ,7 _8 t9 h10 r11 e12 e13
/// \n14 f15 o16 u17 r18.
const TEXT: &str = "one two, three\nfour";

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn primary(ed: &Editor, v: ViewId) -> (usize, usize) {
    let r = *ed.selection(v).unwrap().primary();
    (r.start(), r.end())
}

fn head(ed: &Editor, v: ViewId) -> usize {
    ed.selection(v).unwrap().primary().head()
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn select(ed: &mut Editor, v: ViewId, anchor: usize, head: usize) {
    ed.set_selection(v, Selection::single(Range::new(anchor, head)))
        .unwrap();
}

#[test]
fn f_selects_through_the_char() {
    let (mut ed, v) = editor(TEXT);
    press(&mut ed, "f o");
    assert_eq!(primary(&ed, v), (0, 7));
    let (mut ed2, v2) = editor(TEXT);
    press(&mut ed2, "2 f o");
    assert_eq!(primary(&ed2, v2), (0, 17), "across the line end");
    // Backward from the `o` of `four`: to the `o` of `two`.
    select(&mut ed, v, 16, 17);
    press(&mut ed, "F o");
    assert_eq!(primary(&ed, v), (6, 17));
    assert_eq!(head(&ed, v), 6);
    covers(&ed, &["normal f", "normal F"]);
}

#[test]
fn t_stops_before_the_char() {
    let (mut ed, v) = editor(TEXT);
    press(&mut ed, "t ,");
    assert_eq!(primary(&ed, v), (0, 7));
    // Backward from the last `e` of `three` till the `w`: stops after it.
    select(&mut ed, v, 13, 14);
    press(&mut ed, "T w");
    assert_eq!(primary(&ed, v), (6, 14));
    assert_eq!(head(&ed, v), 6);
    covers(&ed, &["normal t", "normal T"]);
}

#[test]
fn extend_mode_keeps_the_anchor() {
    let (mut ed, v) = editor(TEXT);
    press(&mut ed, "v f t");
    assert_eq!(primary(&ed, v), (0, 5));
    press(&mut ed, "t e");
    assert_eq!(primary(&ed, v), (0, 12));
    press(&mut ed, "F o");
    assert_eq!(primary(&ed, v), (0, 7));
    // Till the `n` at 1 going back: the cursor lands on 2, kept whole.
    press(&mut ed, "T n");
    assert_eq!(primary(&ed, v), (0, 3));
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::EXTEND);
    covers(&ed, &["select f", "select t", "select F", "select T"]);
}

#[test]
fn ret_matches_a_line_ending() {
    let (mut ed, v) = editor(TEXT);
    press(&mut ed, "f ret");
    assert_eq!(primary(&ed, v), (0, 15), "through the newline");
    let (mut ed2, v2) = editor(TEXT);
    press(&mut ed2, "t ret");
    assert_eq!(
        primary(&ed2, v2),
        (0, 14),
        "till: the last char of the line"
    );
    let (mut ed3, v3) = editor("ab\r\ncd");
    press(&mut ed3, "f ret");
    assert_eq!(primary(&ed3, v3), (0, 4), "CRLF is one grapheme");
    covers(&ed, &["normal f"]);
    covers(&ed2, &["normal t"]);
}

#[test]
fn esc_cancels() {
    let (mut ed, v) = editor(TEXT);
    press(&mut ed, "f esc");
    assert!(!ed.awaiting_input());
    press(&mut ed, "l");
    assert_eq!(primary(&ed, v), (1, 2), "l moved: not taken as a find");
    // A character key is taken whatever its modifiers (Helix).
    press(&mut ed, "f C-o");
    assert_eq!(primary(&ed, v), (1, 7));
    covers(&ed, &["normal f", "normal l"]);
}

#[test]
fn f_i_searches_for_i() {
    let (mut ed, v) = editor("one bit");
    press(&mut ed, "f");
    assert!(ed.awaiting_input());
    press(&mut ed, "i");
    assert_eq!(primary(&ed, v), (0, 6));
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL, "i was the char");
    covers(&ed, &["normal f"]);
}

#[test]
fn no_match_keeps_the_selection() {
    let (mut ed, v) = editor(TEXT);
    press(&mut ed, "f z");
    assert_eq!(primary(&ed, v), (0, 1));
    assert!(!ed.awaiting_input());
    covers(&ed, &["normal f"]);
}

#[test]
fn alt_dot_repeats_the_last_find() {
    let (mut ed, v) = editor(TEXT);
    press(&mut ed, "f o");
    press(&mut ed, "A-.");
    assert_eq!(primary(&ed, v), (6, 17), "from the cursor on to the next o");
    // With a count, that many times.
    let (mut ed2, v2) = editor("a o o o o");
    press(&mut ed2, "f o");
    assert_eq!(primary(&ed2, v2), (0, 3));
    press(&mut ed2, "2 A-.");
    assert_eq!(primary(&ed2, v2), (4, 7));
    // Nothing found yet: nothing to repeat.
    let (mut ed3, v3) = editor(TEXT);
    press(&mut ed3, "A-.");
    assert_eq!(primary(&ed3, v3), (0, 1));
    covers(&ed, &["normal f", "normal A-."]);
    covers(&ed2, &["normal A-."]);
}

#[test]
fn alt_dot_in_select_mode_extends() {
    let (mut ed, v) = editor(TEXT);
    press(&mut ed, "v f o");
    press(&mut ed, "A-.");
    assert_eq!(primary(&ed, v), (0, 17));
    covers(&ed, &["select f", "select A-."]);
}

#[test]
fn r_replaces_every_grapheme() {
    // Every grapheme, the line ending too (Helix's `replace`).
    let (mut ed, v) = editor(TEXT);
    press(&mut ed, "x r -");
    assert_eq!(text(&ed, v), "---------------four");
    assert_eq!(primary(&ed, v), (0, 15));
    // `ret` gives the document's line ending per grapheme; one grapheme
    // of several chars (é as e + combining acute) is one replacement.
    let (mut ed2, v2) = editor("ae\u{301}\ncd");
    press(&mut ed2, "x r ret");
    assert_eq!(text(&ed2, v2), "\n\n\ncd");
    // In select mode, r replaces and leaves the mode.
    let (mut ed3, v3) = editor("abc");
    press(&mut ed3, "v l r z");
    assert_eq!(text(&ed3, v3), "zzc");
    assert_eq!(ed3.view(v3).unwrap().mode(), ModeId::NORMAL);
    // One undo step.
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), TEXT);
    covers(&ed, &["normal x", "normal r"]);
    covers(&ed3, &["select r"]);
}

/// Review Focus 1: a pending argument belongs to the pane, document and
/// mode it was asked for in (design §8).
#[test]
fn pending_input_is_owned() {
    // A focus change: `x` acts in the new pane as `x`.
    let (mut ed, v) = editor(TEXT);
    let doc = ed.view(v).unwrap().doc();
    let other = ed.open_view(doc).unwrap();
    ed.set_focus(v).unwrap();
    press(&mut ed, "f");
    ed.set_focus(other).unwrap();
    assert!(!ed.awaiting_input());
    press(&mut ed, "x");
    assert_eq!(primary(&ed, other), (0, 15), "x selected the line");
    assert_eq!(primary(&ed, v), (0, 1), "nothing found in the first pane");
    // A mode change through the API: `o` is typed, not found.
    let (mut ed2, v2) = editor(TEXT);
    press(&mut ed2, "f");
    ed2.set_mode(v2, ModeId::INSERT);
    press(&mut ed2, "o");
    assert!(text(&ed2, v2).starts_with("oone"), "{:?}", text(&ed2, v2));
    // The document closed: the key acts in the pane that takes focus.
    let (mut ed3, v3) = editor(TEXT);
    let other_doc = ed3.open(Text::from("zz\nyy"), None);
    let w = ed3.open_view(other_doc).unwrap();
    ed3.set_focus(v3).unwrap();
    press(&mut ed3, "f");
    let doc3 = ed3.view(v3).unwrap().doc();
    ed3.close_document(doc3).unwrap();
    assert_eq!(ed3.focus(), Some(w));
    press(&mut ed3, "x");
    assert_eq!(primary(&ed3, w), (0, 3));
    covers(&ed, &["normal x"]);
    covers(&ed3, &["normal x"]);
}

/// Review of `26d75ed` (the same class as a counted `m i p`): `A-.` ran
/// the find `count` times even after it stopped moving; a huge count
/// now ends when the selection does.
#[test]
fn review_a_huge_alt_dot_count_stops_when_nothing_moves() {
    let (mut ed, v) = editor("a o o o");
    press(&mut ed, "f o 9 9 9 9 9 9 9 9 A-.");
    let huge = primary(&ed, v);
    let (mut ed2, v2) = editor("a o o o");
    press(&mut ed2, "f o 9 A-.");
    assert_eq!(huge, primary(&ed2, v2));
}
