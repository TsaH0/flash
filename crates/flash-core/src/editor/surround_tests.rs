//! Stage 11b-2 T2: surround, as Helix 25.07.1's `surround_add`,
//! `surround_replace` and `surround_delete` (`commands.rs.txt:6011-6160`)
//! over `get_surround_pos` (plain text).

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

fn starts(ed: &Editor, v: ViewId) -> Vec<usize> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(Range::start)
        .collect()
}

fn at(ed: &mut Editor, v: ViewId, spans: &[(usize, usize)]) {
    let rs = spans.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(rs, 0).unwrap()).unwrap();
}

#[test]
fn add_around_each_range() {
    let (mut ed, v) = editor("a b");
    at(&mut ed, v, &[(0, 1), (2, 3)]);
    press(&mut ed, "m s (");
    assert_eq!(text(&ed, v), "(a) (b)");
    assert_eq!(
        selected(&ed, v),
        ["(a)", "(b)"],
        "the ranges grow over the pair"
    );
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "a b", "one undo step");
    // The close char names the pair too; `ret` is the line ending.
    let (mut ed, v) = editor("x\r\ny\r\n");
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "m s ]");
    assert_eq!(text(&ed, v), "[x]\r\ny\r\n");
    at(&mut ed, v, &[(5, 6)]);
    press(&mut ed, "m s ret");
    assert_eq!(text(&ed, v), "[x]\r\n\r\ny\r\n\r\n");
    assert_eq!(selected(&ed, v), ["\r\ny\r\n"]);
    // Select mode ends.
    let (mut ed, v) = editor("ab");
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "v l m s \"");
    assert_eq!(text(&ed, v), "\"ab\"");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    covers(&ed, &["select m s"]);
    let (mut ed, _) = editor("a");
    press(&mut ed, "m s (");
    covers(&ed, &["normal m s"]);
}

#[test]
fn replace() {
    let (mut ed, v) = editor("(a)");
    at(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "m r (");
    assert_eq!(starts(&ed, v), [0, 2], "the pair's positions while waiting");
    press(&mut ed, "[");
    assert_eq!(text(&ed, v), "[a]");
    assert_eq!(selected(&ed, v), ["a"], "the selection from before");
    press(&mut ed, "m r m {");
    assert_eq!(text(&ed, v), "{a}", "m: the closest pair");
    // A count: the outer pair.
    let (mut ed, v) = editor("((a))");
    at(&mut ed, v, &[(2, 3)]);
    press(&mut ed, "2 m r ( [");
    assert_eq!(text(&ed, v), "[(a)]");
    // A key that is not a char restores the selection; nothing changes.
    let (mut ed, v) = editor("(a)");
    at(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "m r ( esc");
    assert_eq!(text(&ed, v), "(a)");
    assert_eq!(selected(&ed, v), ["a"]);
    assert!(!ed.awaiting_input());
    covers(&ed, &["normal m r"]);
    let (mut ed, v) = editor("(a)");
    at(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "v m r ( [");
    assert_eq!(text(&ed, v), "[a]");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    covers(&ed, &["select m r"]);
}

#[test]
fn delete() {
    let (mut ed, v) = editor("(a)");
    at(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "m d (");
    assert_eq!(text(&ed, v), "a");
    let (mut ed, v) = editor("x [y] z");
    at(&mut ed, v, &[(3, 4)]);
    press(&mut ed, "m d m");
    assert_eq!(text(&ed, v), "x y z");
    let (mut ed, v) = editor("((a))");
    at(&mut ed, v, &[(2, 3)]);
    press(&mut ed, "2 m d (");
    assert_eq!(text(&ed, v), "(a)");
    covers(&ed, &["normal m d"]);
    let (mut ed, v) = editor("«a»");
    at(&mut ed, v, &[(2, 3)]);
    press(&mut ed, "v m d «");
    assert_eq!(text(&ed, v), "a", "a multi-byte pair");
    covers(&ed, &["select m d"]);
}

/// Review Focus 3: nested pairs from three cursors are each replaced
/// once, as one undo step; two cursors in one pair overlap.
#[test]
fn nested_pairs_and_overlap() {
    let (mut ed, v) = editor("((a) (b))");
    at(&mut ed, v, &[(2, 3), (4, 5), (6, 7)]);
    press(&mut ed, "m r ( [");
    assert_eq!(text(&ed, v), "[[a] [b]]");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "((a) (b))");
    let (mut ed, v) = editor("(ab)");
    at(&mut ed, v, &[(1, 2), (2, 3)]);
    press(&mut ed, "m d (");
    assert_eq!(
        ed.message(),
        "Cursors overlap for a single surround pair range"
    );
    assert_eq!(text(&ed, v), "(ab)");
}

#[test]
fn errors() {
    let (mut ed, v) = editor("abc");
    at(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "m d (");
    assert_eq!(ed.message(), "Surround pair not found around all cursors");
    // Surround keeps Helix's rule for a cursor on a quote.
    let (mut ed, v) = editor("x \"a\" y");
    at(&mut ed, v, &[(2, 3)]);
    press(&mut ed, "m d \"");
    assert_eq!(ed.message(), "Cursor on ambiguous surround pair");
    assert_eq!(text(&ed, v), "x \"a\" y");
}

/// Review of `9a8af5b` (High): a paste while `m r` waits for the new pair
/// moved the text, and the second key edited the pair's old offsets
/// (`(ABCx)ABC` became `[A]Cx)ABC`). An edit while a key is awaited
/// drops the wait; the next key acts as usual.
#[test]
fn review_a_paste_while_m_r_waits_drops_it() {
    let (mut ed, v) = editor("(x)\n");
    ed.set_selection(v, Selection::point(1)).unwrap();
    press(&mut ed, "m r (");
    assert!(ed.awaiting_input());
    ed.handle(&Event::Paste { text: "ABC".into() });
    assert!(!ed.awaiting_input(), "the wait is gone with the edit");
    let after_paste = text(&ed, v);
    press(&mut ed, "[");
    assert_eq!(text(&ed, v), after_paste, "no edit at stale offsets");
    // The same for a pending find (`f`): the key after the paste is a
    // key of its own, not the find's argument.
    let (mut ed, _) = editor("abc\n");
    press(&mut ed, "f");
    ed.handle(&Event::Paste { text: "Z".into() });
    assert!(!ed.awaiting_input());
}

/// Review of `b0e476b` (High): a selection changed while `m r` waited,
/// with no edit (a definition reply moving the cursor, a click), and the
/// second key still replaced the old pair. The wait belongs to the
/// selection it was asked with too.
#[test]
fn review_a_new_selection_while_m_r_waits_drops_it() {
    let (mut ed, v) = editor("(x)\nsecond\n");
    ed.set_selection(v, Selection::point(1)).unwrap();
    press(&mut ed, "m r (");
    assert!(ed.awaiting_input());
    ed.set_selection(v, Selection::point(4)).unwrap();
    press(&mut ed, "]");
    assert_eq!(text(&ed, v), "(x)\nsecond\n");
    // `m r` itself still works: the selection it shows while waiting is
    // its own.
    let (mut ed, v) = editor("(x)\n");
    ed.set_selection(v, Selection::point(1)).unwrap();
    press(&mut ed, "m r ( [");
    assert_eq!(text(&ed, v), "[x]\n");
}

/// Independent review of `c3843d6` (Low): an `m r` wait ended by a
/// question (the save conflict) or a mode change left the two brackets
/// selected, so a following `d` deleted them. A wait that ends with the
/// text and selection as it left them puts the selection back.
#[test]
fn review_an_interrupted_m_r_puts_the_selection_back() {
    let (mut ed, v) = editor("(abc) [x]\n");
    let doc = ed.view(v).unwrap().doc();
    ed.set_selection(v, Selection::single(Range::new(1, 4)))
        .unwrap();
    press(&mut ed, "m r (");
    assert_eq!(starts(&ed, v), [0, 4], "the pair shown while it waits");
    let node = ed.document(doc).unwrap().history().head();
    ed.saved_node(doc, "a".into(), node, Err(crate::file::SaveError::Conflict));
    press(&mut ed, "n");
    assert!(!ed.awaiting_input());
    assert_eq!(selected(&ed, v), ["abc"], "the selection before m r");
    press(&mut ed, "d");
    assert_eq!(text(&ed, v), "() [x]\n");
    // A mode change while it waits (a command run by name) does the same.
    let (mut ed, v) = editor("(abc)\n");
    ed.set_selection(v, Selection::single(Range::new(1, 4)))
        .unwrap();
    press(&mut ed, "m r (");
    ed.set_mode(v, ModeId::INSERT);
    assert!(!ed.awaiting_input());
    assert_eq!(selected(&ed, v), ["abc"]);
}
