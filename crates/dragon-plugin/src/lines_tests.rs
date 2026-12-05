//! The demonstration mode, written entirely as a plugin
//! (`plugins/lines.luau`; Stage 12c T6, DECISIONS 147).

use dragon_core::{Editor, Event, ModeId, Range, Selection, Text, ViewId, parse_sequence};

use super::*;

const LINES: &str = include_str!("../../../plugins/lines.luau");

fn editor(text: &str, at: usize) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::single(Range::new(at, at + 1)))
        .unwrap();
    (ed, view)
}

fn with_lines(text: &str, at: usize) -> (Editor, ViewId, Host) {
    let (mut ed, view) = editor(text, at);
    let mut host = Host::new(Limits::default()).unwrap();
    host.load(&mut ed, "lines", LINES).unwrap();
    (ed, view, host)
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn ranges(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.anchor(), r.head()))
        .collect()
}

fn mode(ed: &Editor, v: ViewId) -> String {
    let id = ed.view(v).unwrap().mode();
    ed.modes().info(id).unwrap().name.to_owned()
}

fn markers(ed: &Editor, v: ViewId) -> usize {
    ed.view_document(v).unwrap().1.markers().len()
}

const ABC: &str = "a\nbb\nccc\n";

#[test]
fn entering_selects_the_line() {
    let (mut ed, v, h) = with_lines(ABC, 3);
    press(&mut ed, "space l");
    assert_eq!(mode(&ed, v), "lines");
    assert_eq!(ranges(&ed, v), [(2, 5)]);
    assert_eq!(h.take_error(), None);
}

#[test]
fn j_and_k_move_by_lines_with_a_count() {
    let (mut ed, v, h) = with_lines(ABC, 3);
    press(&mut ed, "space l j");
    assert_eq!(ranges(&ed, v), [(5, 9)]);
    press(&mut ed, "j");
    assert_eq!(ranges(&ed, v), [(5, 9)], "j on the last line stays put");
    press(&mut ed, "k k");
    assert_eq!(ranges(&ed, v), [(0, 2)]);
    press(&mut ed, "2 j");
    assert_eq!(ranges(&ed, v), [(5, 9)]);
    assert_eq!(h.take_error(), None);
}

#[test]
fn x_extends_down() {
    let (mut ed, v, _h) = with_lines(ABC, 0);
    press(&mut ed, "space l x");
    assert_eq!(ranges(&ed, v), [(0, 5)]);
}

#[test]
fn k_moves_a_line_up_in_one_undo_step() {
    let (mut ed, v, h) = with_lines(ABC, 3);
    press(&mut ed, "space l K");
    assert_eq!(text(&ed, v), "bb\na\nccc\n");
    assert_eq!(ranges(&ed, v), [(0, 3)]);
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), ABC);
    assert_eq!(h.take_error(), None);
}

#[test]
fn j_moves_a_line_down() {
    let (mut ed, v, _h) = with_lines(ABC, 3);
    press(&mut ed, "space l J");
    assert_eq!(text(&ed, v), "a\nccc\nbb\n");
    assert_eq!(ranges(&ed, v), [(6, 9)]);
}

#[test]
fn moving_past_either_end_does_nothing() {
    let (mut ed, v, h) = with_lines(ABC, 0);
    let revision = ed.view_document(v).unwrap().1.revision();
    press(&mut ed, "space l K");
    press(&mut ed, "j j J");
    assert_eq!(text(&ed, v), ABC);
    assert_eq!(ed.view_document(v).unwrap().1.revision(), revision);
    assert_eq!(h.take_error(), None);
}

#[test]
fn the_last_line_without_a_newline() {
    let (mut ed, v, _h) = with_lines("a\nbb", 2);
    press(&mut ed, "space l K");
    assert_eq!(text(&ed, v), "bb\na");
    assert_eq!(ranges(&ed, v), [(0, 3)]);
    let (mut ed, v, _h) = with_lines("a\nbb", 0);
    press(&mut ed, "space l J");
    assert_eq!(text(&ed, v), "bb\na");
    assert_eq!(ranges(&ed, v), [(3, 4)]);
}

#[test]
fn crlf_lines_stay_crlf() {
    let (mut ed, v, _h) = with_lines("a\r\nbb\r\n", 3);
    press(&mut ed, "space l K");
    assert_eq!(text(&ed, v), "bb\r\na\r\n");
    let (mut ed, v, _h) = with_lines("a\r\nbb", 0);
    press(&mut ed, "space l J");
    assert_eq!(text(&ed, v), "bb\r\na");
}

#[test]
fn several_ranges_move_as_blocks() {
    let (mut ed, v, _h) = with_lines(ABC, 0);
    press(&mut ed, "space l");
    ed.set_selection(
        v,
        Selection::new([Range::new(0, 2), Range::new(2, 5)], 0).unwrap(),
    )
    .unwrap();
    press(&mut ed, "J");
    assert_eq!(text(&ed, v), "ccc\na\nbb\n");
    assert_eq!(ranges(&ed, v), [(4, 6), (6, 9)]);
}

#[test]
fn the_highlight_survives_its_move_and_goes_at_the_next() {
    let (mut ed, v, h) = with_lines(ABC, 3);
    press(&mut ed, "space l K");
    assert_eq!(markers(&ed, v), 1);
    press(&mut ed, "j");
    assert_eq!(markers(&ed, v), 0);
    ed.set_option_text(dragon_core::Scope::Global, "lines-highlight", "false")
        .unwrap();
    press(&mut ed, "K");
    assert_eq!(markers(&ed, v), 0);
    assert_eq!(h.take_error(), None);
}

#[test]
fn esc_leaves_and_d_deletes_lines() {
    let (mut ed, v, _h) = with_lines(ABC, 3);
    press(&mut ed, "space l d");
    assert_eq!(text(&ed, v), "a\nccc\n");
    press(&mut ed, "esc");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
}

#[test]
fn space_l_is_unbound_in_the_defaults() {
    let (ed, _) = editor(ABC, 3);
    let seq = parse_sequence("space l").unwrap();
    assert_eq!(ed.keymap().lookup(ModeId::NORMAL, &seq), None);
}

#[test]
fn unloading_lines_mid_use() {
    let (mut ed, v, mut h) = with_lines(ABC, 3);
    press(&mut ed, "space l K");
    assert_eq!(markers(&ed, v), 1);
    h.unload(&mut ed, "lines").unwrap();
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    assert_eq!(markers(&ed, v), 0);
    let seq = parse_sequence("space l").unwrap();
    assert_eq!(
        ed.keymap().lookup(ModeId::NORMAL, &seq),
        None,
        "its keys went"
    );
    assert_eq!(ed.commands().id("lines-enter"), None);
    assert_eq!(ed.modes().id("lines"), None);
}

/// Owner review of 12c (B6): entering and moving keep the primary
/// selection where it was.
#[test]
fn the_primary_selection_stays_primary() {
    let (mut ed, v, _h) = with_lines(ABC, 0);
    ed.set_selection(
        v,
        Selection::new([Range::new(0, 1), Range::new(5, 6)], 1).unwrap(),
    )
    .unwrap();
    press(&mut ed, "space l");
    assert_eq!(ed.selection(v).unwrap().primary_index(), 1);
    press(&mut ed, "k");
    assert_eq!(ed.selection(v).unwrap().primary_index(), 1);
    press(&mut ed, "K");
    assert_eq!(
        ed.selection(v).unwrap().primary_index(),
        1,
        "{:?}",
        ranges(&ed, v)
    );
}
