//! Find-char highlights: `f t F T` go on finding, selection first.

use super::test_keys::press;
use super::*;
use crate::{Range, Selection};

fn editor(s: &str) -> (Editor, ViewId, DocumentId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view, doc)
}

fn spans(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.start(), r.end()))
        .collect()
}

fn select(ed: &mut Editor, v: ViewId, at: (usize, usize)) {
    let r = Range::new(at.0, at.1);
    ed.set_selection(v, Selection::new([r], 0).unwrap())
        .unwrap();
}

fn lit(ed: &Editor, d: DocumentId) -> Vec<usize> {
    ed.find_char_highlights(d).iter().map(|r| r.start).collect()
}

const TEXT: &str = "a.b.c.d\nx.y";

#[test]
fn a_find_highlights_its_char_on_screen() {
    let (mut ed, v, d) = editor(TEXT);
    select(&mut ed, v, (0, 1));
    press(&mut ed, "f .");
    assert_eq!(spans(&ed, v), [(0, 2)]);
    assert_eq!(lit(&ed, d), [1, 3, 5, 9]);
}

#[test]
fn f_finds_on_and_shift_f_back_selecting_each_hop() {
    let (mut ed, v, d) = editor(TEXT);
    select(&mut ed, v, (0, 1));
    press(&mut ed, "f .");
    press(&mut ed, "f");
    assert_eq!(
        spans(&ed, v),
        [(1, 4)],
        "the next dot, selected from the last"
    );
    press(&mut ed, "f");
    assert_eq!(spans(&ed, v), [(3, 6)]);
    assert_eq!(lit(&ed, d), [1, 3, 5, 9], "still lit");
    press(&mut ed, "F");
    let head = ed.selection(v).unwrap().ranges()[0].head();
    assert_eq!(head, 3, "back to the dot before");
    assert_eq!(lit(&ed, d), [1, 3, 5, 9]);
}

#[test]
fn a_backward_find_goes_on_with_its_own_letter_pair() {
    let (mut ed, v, _) = editor(TEXT);
    select(&mut ed, v, (6, 7));
    press(&mut ed, "F .");
    assert_eq!(spans(&ed, v)[0].0, 5);
    press(&mut ed, "F");
    assert_eq!(spans(&ed, v)[0].0, 3, "F goes on backward");
    press(&mut ed, "f");
    assert_eq!(spans(&ed, v)[0].1, 6, "f turns forward");
}

#[test]
fn t_goes_on_till_the_next_occurrence() {
    let (mut ed, v, d) = editor(TEXT);
    select(&mut ed, v, (0, 1));
    press(&mut ed, "t .");
    assert_eq!(spans(&ed, v), [(0, 3)], "up to the dot after the next");
    press(&mut ed, "t");
    assert_eq!(spans(&ed, v), [(2, 5)], "on, not stuck against it");
    press(&mut ed, "T");
    let r = ed.selection(v).unwrap().ranges()[0];
    assert_eq!((r.anchor(), r.head()), (5, 2), "T: back, just after a dot");
    assert_eq!(lit(&ed, d), [1, 3, 5, 9]);
}

#[test]
fn in_select_mode_each_hop_extends() {
    let (mut ed, v, _) = editor(TEXT);
    select(&mut ed, v, (0, 1));
    press(&mut ed, "v f .");
    press(&mut ed, "f f");
    assert_eq!(spans(&ed, v), [(0, 6)], "from the start to the third dot");
}

#[test]
fn any_other_key_ends_it_and_acts_as_usual() {
    let (mut ed, v, d) = editor(TEXT);
    select(&mut ed, v, (0, 1));
    press(&mut ed, "f .");
    press(&mut ed, ";");
    assert_eq!(spans(&ed, v), [(1, 2)], "; collapsed");
    assert!(lit(&ed, d).is_empty(), "the highlights went");
    press(&mut ed, "f");
    assert_eq!(spans(&ed, v), [(1, 2)], "f asks for a char again");
    press(&mut ed, "y");
    assert_eq!(spans(&ed, v), [(1, 11)]);
}

#[test]
fn an_edit_or_new_selection_ends_it() {
    let (mut ed, v, d) = editor(TEXT);
    select(&mut ed, v, (0, 1));
    press(&mut ed, "f .");
    select(&mut ed, v, (0, 1));
    ed.handle(&Event::Focus { gained: true });
    assert!(lit(&ed, d).is_empty());
    press(&mut ed, "f c");
    assert_eq!(spans(&ed, v), [(0, 5)], "f took its char");
}

#[test]
fn alt_dot_repeats_the_last_hop() {
    let (mut ed, v, _) = editor(TEXT);
    select(&mut ed, v, (6, 7));
    press(&mut ed, "f . F");
    let after = spans(&ed, v)[0];
    press(&mut ed, "A-.");
    assert!(spans(&ed, v)[0].0 < after.0, "A-. went backward again");
}
