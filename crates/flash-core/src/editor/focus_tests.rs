//! Stage 11a T1: every focus change goes through one place, which clears
//! a pending key sequence and the count when the focus really changes.

use super::test_keys::press;
use super::*;

const TEXT: &str = "a\nb\nc\nd\ne\nf\n";

/// Two side-by-side panes on one document (with `config` as the user's
/// configuration), the second focused; returns it and the first.
fn two_panes(config: Option<&str>) -> (Editor, DocumentId, ViewId, ViewId) {
    let mut ed = Editor::new(80, 24);
    if let Some(config) = config {
        ed.load_config("test", Some(config));
        assert_eq!(ed.config_errors(), []);
    }
    let doc = ed.open(Text::from(TEXT), None);
    let first = ed.open_view(doc).unwrap();
    ed.command_line("vsplit");
    let second = ed.focus().unwrap();
    assert_ne!(first, second);
    (ed, doc, second, first)
}

fn line(ed: &Editor, view: ViewId) -> usize {
    let (_, doc) = ed.view_document(view).unwrap();
    let head = ed.cursor_position(view).unwrap();
    doc.text().line_of_offset(head).unwrap()
}

#[test]
fn a_pending_prefix_does_not_cross_panes() {
    let (mut ed, _, a, b) = two_panes(None);
    press(&mut ed, "g");
    ed.set_focus(b).unwrap();
    press(&mut ed, "e");
    assert_ne!(line(&ed, b), 6, "`g e` ran in the other pane");
    let _ = a;
}

#[test]
fn a_count_does_not_cross_panes() {
    let (mut ed, _, _, b) = two_panes(None);
    press(&mut ed, "3");
    ed.set_focus(b).unwrap();
    press(&mut ed, "j");
    assert_eq!(line(&ed, b), 1);
}

#[test]
fn split_open_view_and_refocus_clear_the_prefix() {
    // A split.
    let (mut ed, doc, _, _) = two_panes(None);
    press(&mut ed, "g");
    ed.command_line("vsplit");
    assert!(ed.keymap().pending().is_empty(), "split");
    // Opening a view.
    press(&mut ed, "g");
    ed.open_view(doc).unwrap();
    assert!(ed.keymap().pending().is_empty(), "open_view");
    // Closing the focused view (refocus).
    press(&mut ed, "3 g");
    let focused = ed.focus().unwrap();
    ed.close_view(focused).unwrap();
    assert!(ed.keymap().pending().is_empty(), "close_view");
    assert_eq!(ed.count(), None);
    let now = ed.focus().unwrap();
    press(&mut ed, "j");
    assert_eq!(line(&ed, now), 1, "j alone");
}

#[test]
fn closing_the_last_pane_clears_pending_input() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(TEXT), None);
    let only = ed.open_view(doc).unwrap();
    press(&mut ed, "3 g");
    ed.close_view(only).unwrap();
    assert_eq!(ed.focus(), None);
    assert!(ed.keymap().pending().is_empty());
    assert_eq!(ed.count(), None);
    let view = ed.open_view(doc).unwrap();
    press(&mut ed, "j");
    assert_eq!(line(&ed, view), 1);
}

#[test]
fn focusing_the_same_pane_keeps_prefix_and_count() {
    let (mut ed, _, a, _) = two_panes(Some("[keys.normal]\n\"z j\" = \"move-down\"\n"));
    press(&mut ed, "3 z");
    ed.set_focus(a).unwrap();
    press(&mut ed, "j");
    assert_eq!(line(&ed, a), 3, "z j with count 3");
}

const MOVING_PREFIX: &str = "[keys.normal]\nx = \"next-tile\"\n\"x y\" = \"collapse\"\n";

#[test]
fn a_prefix_that_moves_focus_resolves_the_key_in_the_new_pane() {
    let (mut ed, _, a, b) = two_panes(Some(MOVING_PREFIX));
    press(&mut ed, "x j");
    assert_eq!(ed.focus(), Some(b), "next-tile ran");
    assert_eq!(line(&ed, b), 1, "j moved the new pane");
    assert_eq!(line(&ed, a), 0, "not the old one");
}

#[test]
fn a_trailing_key_starts_a_sequence_in_the_new_pane() {
    let (mut ed, _, _, b) = two_panes(Some(MOVING_PREFIX));
    let fx = press(&mut ed, "x g");
    assert_eq!(ed.focus(), Some(b));
    assert!(fx.pending, "g waits for its second key in the new pane");
    press(&mut ed, "e");
    // Helix's `g e` (Stage 11b-1 T3): the last line, not the empty row
    // after a final newline.
    assert_eq!(line(&ed, b), 5, "g e ran in the new pane");
}
