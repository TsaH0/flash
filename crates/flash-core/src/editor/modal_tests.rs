//! The modal capabilities ([`super::modal`]): waiting for a key, edits as
//! one transaction, the `:` line handler, search syntax, and normal mode
//! with only a cursor.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::{Range, Selection, Text};

fn editor(text: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_focus(view).unwrap();
    (ed, view)
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

fn text(ed: &Editor, view: ViewId) -> String {
    ed.view_document(view).unwrap().1.text().to_string()
}

fn ranges(ed: &Editor, view: ViewId) -> Vec<(usize, usize)> {
    ed.selection(view)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.anchor(), r.head()))
        .collect()
}

/// A command `ask` that waits for a key and one `got` that keeps it.
fn key_reader(ed: &mut Editor, owner: Owner) -> Rc<RefCell<Vec<(String, Owner)>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let keep = Rc::clone(&seen);
    ed.register_command("got", owner, "", move |ed, cx| {
        keep.borrow_mut()
            .push((cx.arg.unwrap().to_owned(), ed.acting()));
        Effects::default()
    })
    .unwrap();
    ed.register_command("ask", owner, "", |ed, _| ed.read_key("got").unwrap())
        .unwrap();
    seen
}

#[test]
fn a_read_key_takes_any_key_before_the_keymap() {
    let (mut ed, view) = editor("abc\n");
    let o = ed.new_owner("p").unwrap();
    let seen = key_reader(&mut ed, o);
    ed.bind_keys(o, ModeId::NORMAL, &[("F5", "ask")]).unwrap();
    for key in ["d", "esc", "space", "C-a", "é"] {
        press(&mut ed, "F5");
        press(&mut ed, key);
    }
    let keys: Vec<_> = seen.borrow().iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(keys, ["d", "esc", "space", "C-a", "é"]);
    // It runs as the plugin whose key asked.
    assert!(seen.borrow().iter().all(|&(_, by)| by == o));
    assert_eq!(text(&ed, view), "abc\n", "no key reached the keymap");
}

#[test]
fn a_read_key_ends_when_the_mode_changes() {
    let (mut ed, view) = editor("abc\n");
    let o = ed.new_owner("p").unwrap();
    let seen = key_reader(&mut ed, o);
    ed.run_named("ask", &Context::default());
    ed.set_mode(view, ModeId::INSERT);
    press(&mut ed, "x");
    assert!(seen.borrow().is_empty());
    assert_eq!(text(&ed, view), "axbc\n");
    assert!(ed.read_key("no-such-command").is_err());
}

#[test]
fn edits_are_one_step_and_group_with_typing() {
    let (mut ed, view) = editor("one two\nthree\n");
    let sel = Selection::new([Range::point(1), Range::point(6)], 1).unwrap();
    ed.apply_edits(
        view,
        vec![(0..3, "A".into()), (8..13, "B".into())],
        Some(sel),
        false,
    )
    .unwrap();
    assert_eq!(text(&ed, view), "A two\nB\n");
    assert_eq!(ed.selection(view).unwrap().primary().head(), 6);
    ed.undo(view).unwrap();
    assert_eq!(text(&ed, view), "one two\nthree\n");

    // Grouped, with the mode set first: what is typed after joins it.
    ed.set_mode(view, ModeId::INSERT);
    ed.apply_edits(
        view,
        vec![(0..3, String::new())],
        Some(Selection::point(0)),
        true,
    )
    .unwrap();
    press(&mut ed, "x y");
    assert_eq!(text(&ed, view), "xy two\nthree\n");
    ed.undo(view).unwrap();
    assert_eq!(text(&ed, view), "one two\nthree\n");
}

#[test]
#[expect(
    clippy::reversed_empty_ranges,
    reason = "an inverted range is what is tested"
)]
fn bad_edits_change_nothing() {
    let (mut ed, view) = editor("héllo\n");
    for edits in [
        vec![(0..99, String::new())],
        vec![(3..1, String::new())],
        vec![(2..3, String::new())],
        vec![(3..4, String::new()), (0..1, String::new())],
    ] {
        assert!(ed.apply_edits(view, edits, None, false).is_err());
    }
    assert!(
        ed.apply_edits(view, vec![], Some(Selection::point(99)), false)
            .is_err()
    );
    assert_eq!(text(&ed, view), "héllo\n");
}

#[test]
fn a_line_handler_reads_lines_first_until_its_owner_goes() {
    let (mut ed, _) = editor("abc\n");
    let o = ed.new_owner("p").unwrap();
    ed.set_line_handler(o, |ed, line| (line == "hi").then(|| ed.notify("hello")))
        .unwrap();
    press(&mut ed, ": h i ret");
    assert_eq!(ed.message(), "hello");
    // Not its own: the editor's.
    press(&mut ed, ": p w d ret");
    assert!(!ed.message().contains("unknown"), "{}", ed.message());
    ed.remove_owner(o);
    press(&mut ed, ": h i ret");
    assert!(ed.message().contains("unknown command"), "{}", ed.message());
    assert!(ed.set_line_handler(o, |_, _| None).is_err());
}

#[test]
fn the_command_line_opens_with_its_argument() {
    let (mut ed, _) = editor("abc\n");
    ed.run_named(
        "command-line",
        &Context {
            arg: Some("%s/"),
            ..Context::default()
        },
    );
    assert_eq!(ed.prompt().unwrap().input(), "%s/");
}

#[test]
fn search_syntax_translates_what_is_typed() {
    let (mut ed, view) = editor("foo FOO food\n");
    let o = ed.new_owner("p").unwrap();
    ed.set_search_syntax(o, |typed| Some(format!("(?i){typed}")))
        .unwrap();
    press(&mut ed, "/ f o o ret");
    assert_eq!(ranges(&ed, view), [(4, 7)]);
    // The pattern reads back as typed, and repeats.
    assert_eq!(ed.search_pattern(), "foo");
    press(&mut ed, "n");
    assert_eq!(ranges(&ed, view), [(8, 11)]);
    ed.remove_owner(o);
    press(&mut ed, "g g / f o o ret");
    assert_eq!(ranges(&ed, view), [(8, 11)]);
}

#[test]
fn cursor_only_normal_mode_never_keeps_a_range() {
    let (mut ed, view) = editor("one two\n\nlast\n");
    let id = ed.options().id("normal-selection").unwrap();
    ed.set_option(Scope::Global, id, OptionValue::Choice(1))
        .unwrap();
    press(&mut ed, "w");
    assert_eq!(ranges(&ed, view), [(3, 4)]);
    // Never on a line break, except an empty line's.
    ed.set_selection(view, Selection::point(7)).unwrap();
    press(&mut ed, "h l");
    assert_eq!(ranges(&ed, view), [(6, 7)]);
    ed.set_selection(view, Selection::point(8)).unwrap();
    press(&mut ed, "g h");
    assert_eq!(ranges(&ed, view), [(8, 9)]);
    // Nor past the final line break.
    ed.set_selection(view, Selection::point(14)).unwrap();
    press(&mut ed, "g h");
    assert!(ranges(&ed, view)[0].0 < 14);
    // A search goes to the match's start; select mode keeps its range.
    press(&mut ed, "g g / t w o ret");
    assert_eq!(ranges(&ed, view), [(4, 5)]);
    press(&mut ed, "v l");
    assert_eq!(ranges(&ed, view), [(4, 6)]);
    press(&mut ed, "esc");
    assert_eq!(ranges(&ed, view), [(5, 6)]);
}

fn run(ed: &mut Editor, name: &str, arg: Option<&str>) {
    let cx = Context {
        arg,
        ..Context::default()
    };
    ed.run_named(name, &cx);
}

#[test]
fn a_read_line_answers_within_the_key_that_ends_it() {
    let (mut ed, _) = editor("abc\n");
    let o = ed.new_owner("p").unwrap();
    let seen = key_reader(&mut ed, o);
    ed.register_command("ask-line", o, "", |ed, _| {
        ed.read_line("where", "a", "got").unwrap()
    })
    .unwrap();
    ed.bind_keys(o, ModeId::NORMAL, &[("F5", "ask-line")])
        .unwrap();
    press(&mut ed, "F5 b c ret");
    assert_eq!(*seen.borrow(), [("abc".to_owned(), o)]);
    // Left, it answers nothing.
    press(&mut ed, "F5 x esc");
    assert_eq!(seen.borrow().len(), 1);
    assert!(ed.read_line("", "", "no-such-command").is_err());
}

#[test]
fn keys_fed_are_one_step_and_stop_when_a_command_says_so() {
    let (mut ed, view) = editor("\n");
    let o = ed.new_owner("p").unwrap();
    ed.register_command("give-up", o, "", |ed, _| {
        ed.stop_replay();
        Effects::default()
    })
    .unwrap();
    ed.bind_keys(o, ModeId::NORMAL, &[("F5", "give-up")])
        .unwrap();
    run(&mut ed, "feed-keys", Some("ia<esc>ib<esc>"));
    assert_eq!(text(&ed, view), "ab\n");
    ed.undo(view).unwrap();
    assert_eq!(text(&ed, view), "\n");
    run(&mut ed, "feed-keys", Some("ia<esc><F5>ib<esc>"));
    assert_eq!(text(&ed, view), "a\n");
    // Only those keys: the next are read.
    run(&mut ed, "feed-keys", Some("ic<esc>"));
    assert_eq!(text(&ed, view), "ac\n");
    // With none replaying it stops nothing.
    press(&mut ed, "F5");
    run(&mut ed, "feed-keys", Some("id<esc>"));
    assert_eq!(text(&ed, view), "acd\n");
}

#[test]
fn undo_goes_back_to_where_a_command_began() {
    let (mut ed, view) = editor("one two\n");
    let began = Selection::point(2);
    // As `A` does: the cursor to the line's end, then typing.
    ed.set_mode(view, ModeId::INSERT);
    ed.set_selection(view, Selection::point(7)).unwrap();
    ed.set_change_origin(view, began.clone()).unwrap();
    press(&mut ed, "x esc");
    assert_eq!(text(&ed, view), "one twox\n");
    ed.undo(view).unwrap();
    assert_eq!(*ed.selection(view).unwrap(), began);
    let (_, doc) = ed.view_document(view).unwrap();
    assert_eq!(doc.redo_origin(), Some(&began));
    // A selection change ends it, and it must be in the text.
    ed.set_change_origin(view, began).unwrap();
    ed.set_selection(view, Selection::point(5)).unwrap();
    ed.apply_edits(view, vec![(0..1, String::new())], None, false)
        .unwrap();
    ed.undo(view).unwrap();
    assert_eq!(ranges(&ed, view), [(5, 5)]);
    assert!(ed.set_change_origin(view, Selection::point(99)).is_err());
}

#[test]
fn text_objects_take_their_character_as_the_argument() {
    let (mut ed, view) = editor("call(one, two)\n");
    ed.set_selection(view, Selection::point(6)).unwrap();
    run(&mut ed, "select-textobject-inner", Some("("));
    assert_eq!(ranges(&ed, view), [(5, 13)]);
}

#[test]
fn closing_a_buffer_keeps_its_tile_and_unsaved_text() {
    let (mut ed, view) = editor("first\n");
    let first = ed.view(view).unwrap().doc();
    press(&mut ed, "i x esc");
    ed.open_document(Document::new(Text::from("second\n"), None));
    let second = ed.view(ed.focus().unwrap()).unwrap().doc();
    run(&mut ed, "close-buffer", None);
    assert!(ed.document(second).is_none());
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc(), first);
    // It has changes: only `force` closes it, and a tile shows something.
    run(&mut ed, "close-buffer", None);
    assert!(ed.document(first).is_some());
    assert!(ed.message().contains("unsaved"), "{}", ed.message());
    run(&mut ed, "close-buffer", Some("force"));
    assert!(ed.document(first).is_none());
    assert_eq!(text(&ed, ed.focus().unwrap()), "");
}

#[test]
fn save_all_saves_what_changed_and_has_a_path() {
    let (mut ed, _) = editor("no path\n");
    press(&mut ed, "i x esc");
    for name in ["changed.txt", "same.txt"] {
        ed.open_document(Document::new(Text::from("a\n"), Some(name.into())));
        if name == "changed.txt" {
            press(&mut ed, "i x esc");
        }
    }
    run(&mut ed, "save-all", None);
    let saved: Vec<PathBuf> = ed
        .take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Save { path, .. } => Some(path),
            _ => None,
        })
        .collect();
    assert_eq!(saved, [PathBuf::from("changed.txt")]);
    assert_eq!(ed.message(), "1 unsaved document has no path");
}

#[test]
fn compile_and_global_search_start_with_their_argument() {
    let (mut ed, _) = editor("abc\n");
    run(&mut ed, "compile", Some("make all"));
    assert!(ed.prompt().is_none(), "nothing left to ask");
    run(&mut ed, "picker-global-search", Some("needle"));
    assert_eq!(ed.picker().unwrap().query(), "needle");
}
