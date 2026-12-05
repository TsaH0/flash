//! Stage 11b-1 T4: `space v`, the owner's substitute (PLAN Stage 11,
//! choice A of 2026-11-21): the command line opens as `s/` on the
//! selections when anything is selected, else as `%s/` on the whole text;
//! the prompt's text at Enter decides; a leading `\v` is dropped.

use super::test_keys::{covers, press};
use super::*;
use crate::{Range, Selection};

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn select(ed: &mut Editor, v: ViewId, spans: &[(usize, usize)]) {
    let rs = spans.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(rs, 0).unwrap()).unwrap();
}

fn prompt(ed: &Editor) -> (String, String) {
    let p = ed.prompt().expect("a prompt");
    (p.label().to_owned(), p.input().to_owned())
}

#[test]
fn prefill_by_choice_a() {
    // One cursor: the whole file.
    let (mut ed, _) = editor("ab cd\n\nef");
    press(&mut ed, "space v");
    assert_eq!(prompt(&ed), (":".to_owned(), "%s/".to_owned()));
    press(&mut ed, "esc");
    // One range of two graphemes: the selections.
    let (mut ed2, v2) = editor("ab cd\n\nef");
    select(&mut ed2, v2, &[(0, 2)]);
    press(&mut ed2, "space v");
    assert_eq!(prompt(&ed2).1, "s/");
    // Two one-grapheme cursors: the selections.
    let (mut ed3, v3) = editor("ab cd\n\nef");
    select(&mut ed3, v3, &[(0, 1), (3, 4)]);
    press(&mut ed3, "space v");
    assert_eq!(prompt(&ed3).1, "s/");
    // `x` on a final blank line selects one grapheme (its newline; there
    // is no next line to extend to): `%s/` (the case the choice records).
    // On a blank line with a line after it, `x` takes that line too, as in
    // Helix, so it is `s/`.
    let (mut ed4, v4) = editor("ab cd\n\n");
    ed4.set_selection(v4, Selection::single(Range::new(6, 7)))
        .unwrap();
    press(&mut ed4, "x");
    assert_eq!(ed4.selection(v4).unwrap().primary().span(), 6..7);
    press(&mut ed4, "space v");
    assert_eq!(prompt(&ed4).1, "%s/");
    // Select mode after `v l`: the selections.
    let (mut ed5, _) = editor("ab cd\n\nef");
    press(&mut ed5, "v l space v");
    assert_eq!(prompt(&ed5).1, "s/");
    covers(&ed, &["normal space v"]);
    covers(&ed4, &["normal x", "normal space v"]);
    covers(&ed5, &["select space v"]);
}

#[test]
fn the_prompt_text_decides_the_scope() {
    let (mut ed, v) = editor("a a\na a");
    select(&mut ed, v, &[(0, 3)]);
    press(&mut ed, "space v a / b / ret");
    assert_eq!(
        text(&ed, v),
        "b b\na a",
        "s/ replaced in the selection only"
    );
    let (mut ed2, v2) = editor("a a\na a");
    select(&mut ed2, v2, &[(0, 3)]);
    press(&mut ed2, "space v home % end a / b / ret");
    assert_eq!(text(&ed2, v2), "b b\nb b", "edited to %s/: the whole text");
    covers(&ed, &["normal space v"]);
}

#[test]
fn a_leading_very_magic_is_dropped() {
    let (mut ed, v) = editor("foo fo f");
    press(&mut ed, "space v \\ v f o + / x / ret");
    assert_eq!(text(&ed, v), "x x f");
    // \v elsewhere keeps its regex meaning: a vertical tab.
    let (mut ed2, v2) = editor("a\u{b}b ab");
    press(&mut ed2, "space v a \\ v b / X / ret");
    assert_eq!(text(&ed2, v2), "X ab");
    covers(&ed, &["normal space v"]);
}

#[test]
fn one_undo_step_and_no_split() {
    let (mut ed, v) = editor("a a a");
    let tiles = ed.tiles().len();
    press(&mut ed, "space v");
    assert_eq!(ed.tiles().len(), tiles, "space v no longer splits");
    press(&mut ed, "a / b / ret");
    assert_eq!(text(&ed, v), "b b b");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "a a a");
    covers(&ed, &["normal space v", "normal u"]);
}
