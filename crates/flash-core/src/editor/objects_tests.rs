//! Stage 11b-2: `m i`/`m a` (the owner's seek rule), `m m`, `[ p`/`] p`
//! through the keys, as Helix 25.07.1's `select_textobject`,
//! `match_brackets` and `goto_*_paragraph`.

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

fn selected(ed: &Editor, v: ViewId) -> Vec<String> {
    let t = text(ed, v);
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| t[r.start()..r.end()].to_owned())
        .collect()
}

fn at(ed: &mut Editor, v: ViewId, spans: &[(usize, usize)]) {
    let rs = spans.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(rs, 0).unwrap()).unwrap();
}

fn mode(ed: &Editor, v: ViewId) -> ModeId {
    ed.view(v).unwrap().mode()
}

#[test]
fn mi_and_ma_keys() {
    // (text, cursor, keys, selected, what `d` leaves)
    let cases = [
        ("foo bar baz", 5, "m i w", "bar", "foo  baz"),
        ("foo bar baz", 5, "m a w", "bar ", "foo baz"),
        ("a foo.bar b", 3, "m i W", "foo.bar", "a  b"),
        ("one\ntwo\n\nthree\n", 1, "m i p", "one\ntwo\n", "\nthree\n"),
        ("one\ntwo\n\nthree\n", 1, "m a p", "one\ntwo\n\n", "three\n"),
        ("f(a, b)", 3, "m i (", "a, b", "f()"),
        ("f(a, b)", 3, "m a )", "(a, b)", "f"),
        ("say \"hi\" ok", 6, "m a \"", "\"hi\"", "say  ok"),
        ("[x (y) z]", 4, "m i m", "y", "[x () z]"),
        ("[x (y) z]", 1, "m a m", "[x (y) z]", ""),
    ];
    for (s, cursor, keys, want, after) in cases {
        let (mut ed, v) = editor(s);
        at(&mut ed, v, &[(cursor, cursor + 1)]);
        press(&mut ed, keys);
        assert_eq!(selected(&ed, v), [want], "{s:?} {keys}");
        press(&mut ed, "d");
        assert_eq!(text(&ed, v), after, "{s:?} {keys} d");
    }
    // Select mode: the same objects, and it stays select mode (Helix's
    // `apply_motion`).
    let (mut ed, v) = editor("f(a, b)");
    at(&mut ed, v, &[(3, 4)]);
    press(&mut ed, "v m i (");
    assert_eq!(selected(&ed, v), ["a, b"]);
    assert_eq!(mode(&ed, v), ModeId::EXTEND);
    press(&mut ed, "m a (");
    assert_eq!(selected(&ed, v), ["(a, b)"]);
    covers(&ed, &["select m i", "select m a"]);
    let (mut ed, v) = editor("x y");
    press(&mut ed, "m i w m a w");
    let _ = v;
    covers(&ed, &["normal m i", "normal m a"]);
}

/// Review Focus 1: between two pairs, the next one, never the one behind.
#[test]
fn the_seek_never_looks_back() {
    let (mut ed, v) = editor("(a) x (b)");
    at(&mut ed, v, &[(4, 5)]);
    press(&mut ed, "m i (");
    assert_eq!(selected(&ed, v), ["b"]);
    let (mut ed, v) = editor("(a) x");
    at(&mut ed, v, &[(4, 5)]);
    press(&mut ed, "m i (");
    assert_eq!(selected(&ed, v), ["x"], "nothing changes");
    assert_eq!(ed.message(), "no \"(\" pair on the line");
    // Quotes: on either delimiter, that pair; else forward on the line.
    let (mut ed, v) = editor(r#"a "b" c "d""#);
    at(&mut ed, v, &[(4, 5)]);
    press(&mut ed, "m i \"");
    assert_eq!(selected(&ed, v), ["b"]);
    at(&mut ed, v, &[(6, 7)]);
    press(&mut ed, "m i \"");
    assert_eq!(selected(&ed, v), ["d"]);
}

#[test]
fn several_cursors_each_their_own_pair() {
    let (mut ed, v) = editor("(ab) [cd] (ef)");
    at(&mut ed, v, &[(1, 2), (6, 7), (11, 12)]);
    press(&mut ed, "m i m");
    assert_eq!(selected(&ed, v), ["ab", "cd", "ef"]);
    press(&mut ed, "m a m");
    assert_eq!(selected(&ed, v), ["(ab)", "[cd]", "(ef)"]);
}

#[test]
fn other_object_chars() {
    let (mut ed, v) = editor("abc def");
    at(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "m i z");
    assert_eq!(
        selected(&ed, v),
        ["b"],
        "an unknown letter leaves the selection"
    );
    press(&mut ed, "m i g");
    assert_eq!(selected(&ed, v), ["b"]);
    assert_eq!(
        ed.message(),
        "no diff for this document (no version control)"
    );
    // A key that is not a char cancels.
    press(&mut ed, "m i ret");
    assert_eq!(selected(&ed, v), ["b"]);
    assert!(!ed.awaiting_input());
}

#[test]
fn m_m_jumps_and_extends() {
    let (mut ed, v) = editor("a (b [c] d) e");
    at(&mut ed, v, &[(2, 3)]);
    press(&mut ed, "m m");
    assert_eq!(ed.selection(v).unwrap().primary().span(), 10..11);
    press(&mut ed, "m m");
    assert_eq!(ed.selection(v).unwrap().primary().span(), 2..3);
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "m m");
    assert_eq!(selected(&ed, v), ["a"], "not on a bracket: unchanged");
    // Select mode extends from the anchor.
    at(&mut ed, v, &[(5, 6)]);
    press(&mut ed, "v m m");
    assert_eq!(selected(&ed, v), ["[c]"]);
    covers(&ed, &["normal m m", "select m m"]);
}

#[test]
fn paragraph_jumps() {
    let s = "one\ntwo\n\nthree\nfour\n\nfive\n";
    let (mut ed, v) = editor(s);
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "] p");
    assert_eq!(selected(&ed, v), ["one\ntwo\n\n"]);
    press(&mut ed, "] p");
    assert_eq!(selected(&ed, v), ["three\nfour\n\n"]);
    press(&mut ed, "[ p");
    assert_eq!(
        selected(&ed, v),
        ["three\nfour\n\n"],
        "back to its start, facing back"
    );
    let r = *ed.selection(v).unwrap().primary();
    assert!(r.head() < r.anchor());
    let (mut ed, v) = editor(s);
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "2 ] p");
    assert_eq!(selected(&ed, v), ["one\ntwo\n\nthree\nfour\n\n"]);
    // Select mode keeps the anchor.
    let (mut ed, v) = editor(s);
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "v ] p ] p");
    assert_eq!(selected(&ed, v), ["one\ntwo\n\nthree\nfour\n\n"]);
    press(&mut ed, "[ p");
    assert_eq!(selected(&ed, v), ["one\ntwo\n\n"]);
    covers(&ed, &["select ] p", "select [ p"]);
    let (mut ed, v) = editor(s);
    at(&mut ed, v, &[(9, 10)]);
    press(&mut ed, "[ p ] p");
    let _ = v;
    covers(&ed, &["normal ] p", "normal [ p"]);
}
