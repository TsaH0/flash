//! Stage 11b-1 T6: the jumplist, as Helix 25.07.1's `JumpList`
//! (`view.rs.txt:25-93`) and the commands that push to it.

use super::lsp_tests::attached_editor;
use super::test_keys::{covers, press};
use super::*;
use crate::lsp::{Call, Location, Reply, ReplyBody};
use crate::{Range, Selection};

/// `n` lines `line0\n` … (line `i` starts at `start(i)`).
fn lines(n: usize) -> String {
    (0..n).map(|i| format!("line{i}\n")).collect()
}

fn start(i: usize) -> usize {
    (0..i).map(|j| format!("line{j}\n").len()).sum()
}

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn spans(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.start(), r.end()))
        .collect()
}

fn at(ed: &mut Editor, v: ViewId, pos: usize) {
    ed.set_selection(v, Selection::single(Range::new(pos, pos + 1)))
        .unwrap();
}

fn line(i: usize) -> Vec<(usize, usize)> {
    vec![(start(i), start(i) + 1)]
}

#[test]
fn goto_pushes_and_ctrl_o_returns() {
    let (mut ed, v) = editor(&lines(30));
    press(&mut ed, "5 G");
    assert_eq!(spans(&ed, v), line(4));
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), line(0));
    press(&mut ed, "C-i");
    assert_eq!(spans(&ed, v), line(4));
    press(&mut ed, "C-o tab");
    assert_eq!(spans(&ed, v), line(4), "tab is C-i in a terminal");
    // At either end, nothing moves.
    press(&mut ed, "C-i");
    assert_eq!(spans(&ed, v), line(4));
    // `g g` and `g e` push too.
    press(&mut ed, "g e");
    assert_eq!(spans(&ed, v), line(29));
    press(&mut ed, "g g C-o");
    assert_eq!(spans(&ed, v), line(29));
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), line(4));
    covers(
        &ed,
        &[
            "normal C-o",
            "normal C-i",
            "normal tab",
            "normal g e",
            "normal g g",
        ],
    );
    // `G` without a count neither moves nor pushes.
    let (mut ed, v) = editor(&lines(30));
    press(&mut ed, "G");
    assert_eq!(ed.jump_count(v), 0);
}

#[test]
fn select_mode_jumps() {
    let (mut ed, v) = editor(&lines(30));
    press(&mut ed, "v C-s 3 G");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::EXTEND);
    assert_eq!(spans(&ed, v), line(2));
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), line(0));
    press(&mut ed, "C-i");
    assert_eq!(spans(&ed, v), line(2), "each entry's own selection");
    press(&mut ed, "C-o tab");
    assert_eq!(spans(&ed, v), line(2));
    assert_eq!(
        ed.view(v).unwrap().mode(),
        ModeId::EXTEND,
        "still selecting"
    );
    covers(
        &ed,
        &["select C-s", "select C-o", "select C-i", "select tab"],
    );
}

#[test]
fn ctrl_s_saves() {
    let (mut ed, v) = editor(&lines(10));
    at(&mut ed, v, start(3));
    press(&mut ed, "C-s");
    assert!(ed.message().contains("jumplist"), "{}", ed.message());
    press(&mut ed, "j j");
    assert_eq!(spans(&ed, v), line(5));
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), line(3));
    covers(&ed, &["normal C-s"]);
}

#[test]
fn push_truncates_forward() {
    let (mut ed, v) = editor(&lines(30));
    press(&mut ed, "3 G 5 G 7 G C-o C-o");
    assert_eq!(spans(&ed, v), line(2));
    press(&mut ed, "9 G");
    assert_eq!(ed.jump_count(v), 2, "line 0 and line 2; 4 and 6 dropped");
    press(&mut ed, "C-i");
    assert_eq!(spans(&ed, v), line(8), "nothing ahead");
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), line(2));
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), line(0));
}

#[test]
fn duplicate_not_pushed() {
    let (mut ed, v) = editor(&lines(10));
    press(&mut ed, "C-s C-s C-s");
    assert_eq!(ed.jump_count(v), 1);
    // C-o at the end skips an entry equal to where the cursor is.
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), line(0));
    assert_eq!(ed.jump_count(v), 1);
}

#[test]
fn capacity_is_30() {
    let (mut ed, v) = editor(&lines(40));
    for i in 0..=30 {
        at(&mut ed, v, start(i));
        press(&mut ed, "C-s");
    }
    assert_eq!(ed.jump_count(v), jumps::JUMP_CAPACITY);
    // As far back as it goes: line 1, as line 0 was dropped.
    press(&mut ed, "3 0 C-o");
    assert_eq!(spans(&ed, v), line(1));
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), line(1), "nothing older");
}

#[test]
fn entries_follow_edits() {
    let (mut ed, v) = editor("0123456789abcdef");
    at(&mut ed, v, 10);
    press(&mut ed, "C-s");
    at(&mut ed, v, 0);
    press(&mut ed, "i X Y esc");
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), [(12, 13)], "shifted by the insertion");
}

/// Review Focus 3: the entry's text was deleted: `C-o` lands where it
/// collapsed, never past the end.
#[test]
fn deleted_text_collapses() {
    let (mut ed, v) = editor("0123456789abcdef");
    ed.set_selection(v, Selection::single(Range::new(10, 12)))
        .unwrap();
    press(&mut ed, "C-s");
    ed.set_selection(v, Selection::single(Range::new(8, 16)))
        .unwrap();
    press(&mut ed, "d");
    assert_eq!(
        ed.view_document(v).unwrap().1.text().to_string(),
        "01234567"
    );
    press(&mut ed, "C-o");
    // The marker collapsed to the deletion's start, which is the text's
    // end: an empty range there (there is no grapheme to widen over).
    assert_eq!(spans(&ed, v), [(8, 8)]);
}

/// The answer to `call` from session 7 (the session `attached_editor`
/// opens on).
fn reply(call: &Call, body: ReplyBody) -> Reply {
    Reply {
        id: call.id,
        session: 7,
        doc: call.doc,
        revision: call.revision,
        body,
    }
}

#[test]
fn cross_document_jump() {
    let (mut ed, _doc, a) = attached_editor("use b::f;\n");
    let b = ed.open(Text::from("fn f() {}\n"), Some("b.rs".into()));
    at(&mut ed, a, 4);
    press(&mut ed, "g d");
    let call = ed
        .take_requests()
        .into_iter()
        .find_map(|r| match r {
            Request::LspCall(c) => Some(c),
            _ => None,
        })
        .unwrap();
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "b.rs".into(),
            open: None,
            line: 0,
            character: 3,
            utf16: true,
            end: None,
        })),
    ));
    let shown = ed.focus().unwrap();
    assert_eq!(ed.view(shown).unwrap().doc(), b);
    assert_eq!(ed.tiles().len(), 1, "in the same tile");
    assert_eq!(ed.jump_count(shown), 1, "the list moved with the tile");
    press(&mut ed, "C-o");
    assert_eq!(ed.focus(), Some(a), "the tile shows the original again");
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.tiles()[0].0, a);
    assert_eq!(spans(&ed, a), [(4, 5)]);
    assert_eq!(ed.jump_count(a), 2, "and the list moved back");
    assert_eq!(ed.jump_count(shown), 0);
    press(&mut ed, "C-i");
    assert_eq!(ed.focus(), Some(shown));
    assert_eq!(ed.cursor_position(shown), Some(3));
}

#[test]
fn closing_a_document_drops_its_entries() {
    let mut ed = Editor::new(80, 24);
    let d1 = ed.open(Text::from(lines(5).as_str()), None);
    let d2 = ed.open(Text::from(lines(5).as_str()), None);
    let v1 = ed.open_view(d1).unwrap();
    at(&mut ed, v1, start(2));
    press(&mut ed, "C-s g n");
    let v2 = ed.focus().unwrap();
    assert_eq!(ed.view(v2).unwrap().doc(), d2);
    at(&mut ed, v2, start(3));
    press(&mut ed, "C-s");
    assert_eq!(ed.jump_count(v2), 2);
    ed.close_document(d1).unwrap();
    assert_eq!(ed.jump_count(v2), 1, "d1's entry is gone");
    press(&mut ed, "j C-o");
    assert_eq!(spans(&ed, v2), line(3));
}

#[test]
fn search_does_not_push() {
    let (mut ed, v) = editor("a x b x");
    press(&mut ed, "/ x ret");
    assert_eq!(spans(&ed, v), [(2, 3)]);
    assert_eq!(ed.jump_count(v), 0);
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), [(2, 3)]);
}

/// ADR-017: a split starts with a copy of its tile's jumplist, and the
/// two lists go their own ways after.
#[test]
fn a_split_copies_the_jumplist_then_diverges() {
    let (mut ed, v) = editor(&lines(30));
    press(&mut ed, "5 G");
    press(&mut ed, "1 0 G");
    let before = ed.jump_count(v);
    ed.split(false);
    let w = ed.focus().unwrap();
    assert_ne!(w, v);
    assert_eq!(ed.jump_count(w), before);
    press(&mut ed, "C-o");
    assert_eq!(
        spans(&ed, w),
        line(4),
        "the copy goes back like the original"
    );
    press(&mut ed, "2 0 G");
    assert_eq!(ed.jump_count(v), before, "the original is its own");
    ed.set_focus(v).unwrap();
    press(&mut ed, "C-o");
    assert_eq!(spans(&ed, v), line(4));
}

/// ADR-017: `g a` shows the buffer the tile showed before, per tile.
#[test]
fn goto_last_accessed_toggles_per_tile() {
    let mut ed = Editor::new(80, 24);
    let a = ed.open(Text::from("a\n"), None);
    let b = ed.open(Text::from("b\n"), None);
    let c = ed.open(Text::from("c\n"), None);
    let va = ed.open_view(a).unwrap();
    let doc_of = |ed: &Editor| ed.view(ed.focus().unwrap()).unwrap().doc();
    press(&mut ed, "g a");
    assert!(ed.message().contains("no other buffer"), "{}", ed.message());
    ed.open_view(b).unwrap();
    assert_eq!(doc_of(&ed), b);
    press(&mut ed, "g a");
    assert_eq!(doc_of(&ed), a);
    press(&mut ed, "g a");
    assert_eq!(doc_of(&ed), b);
    // Select mode too.
    press(&mut ed, "v g a");
    assert_eq!(doc_of(&ed), a);
    press(&mut ed, "esc g a");
    assert_eq!(doc_of(&ed), b);
    covers(&ed, &["normal g a", "select g a"]);
    // A split remembers the same; then its own history diverges.
    ed.split(true);
    ed.open_view(c).unwrap();
    press(&mut ed, "g a");
    assert_eq!(doc_of(&ed), b);
    let left = ed.tiles()[0].0;
    ed.set_focus(left).unwrap();
    assert_eq!(doc_of(&ed), b);
    press(&mut ed, "g a");
    assert_eq!(doc_of(&ed), a, "this tile never showed c");
    // A closed buffer is forgotten.
    let _ = va;
    ed.close_document(b).unwrap();
    press(&mut ed, "g a");
    assert_ne!(doc_of(&ed), b);
}

/// ADR-017: a plugin's bindings for the picker and the prompt go through
/// the one keymap, and go with the plugin.
#[test]
fn a_plugins_picker_and_prompt_keys_go_with_it() {
    let mut ed = Editor::new(80, 24);
    let bound = |ed: &Editor, mode: ModeId| {
        ed.keymap
            .bindings(mode)
            .iter()
            .any(|(seq, _)| seq.iter().map(|&k| key_name(k)).collect::<Vec<_>>() == ["C-j"])
    };
    let owner = ed.new_owner("keys").unwrap();
    ed.bind_keys(owner, ModeId::PICKER, &[("C-j", "picker-next")])
        .unwrap();
    ed.bind_keys(owner, ModeId::PROMPT, &[("C-j", "prompt-accept")])
        .unwrap();
    assert!(bound(&ed, ModeId::PICKER) && bound(&ed, ModeId::PROMPT));
    ed.remove_owner(owner);
    assert!(!bound(&ed, ModeId::PICKER) && !bound(&ed, ModeId::PROMPT));
}
