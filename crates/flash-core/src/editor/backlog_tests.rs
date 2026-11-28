//! Regression tests for the Stage 11b-1 bug backlog
//! (`docs/reviews/stage-11b-1-bug-backlog.md`), one per entry, named by
//! its number. Each failed on `202cdac`.

use std::path::PathBuf;

use super::test_keys::press;
use super::*;
use crate::file::{DiskState, Loaded};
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

fn ranges(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.anchor(), r.head()))
        .collect()
}

fn spans(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.start(), r.end()))
        .collect()
}

fn select(ed: &mut Editor, v: ViewId, spans: &[(usize, usize)]) {
    let rs = spans.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(rs, 0).unwrap()).unwrap();
}

fn key(ed: &mut Editor, c: char) {
    ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Char(c))));
}

fn min_grapheme_off(ed: &mut Editor) {
    ed.set_option(
        Scope::Global,
        OptionId::NORMAL_MIN_GRAPHEME,
        OptionValue::Bool(false),
    )
    .unwrap();
}

fn loaded(s: &str) -> Loaded {
    Loaded {
        text: Text::from(s),
        bom: false,
        lone_crs: crate::lsp::lone_crs(&Text::from(s), 0..s.len()),
        crs: s.matches('\r').count(),
        line_ending: crate::document::LineEnding::Lf,
        disk: DiskState {
            size: s.len() as u64,
            modified: None,
            hash: 1,
        },
    }
}

fn opens(ed: &mut Editor) -> Vec<(PathBuf, OpenTarget)> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Open { path, target } => Some((path, target)),
            _ => None,
        })
        .collect()
}

/// B01: two loads of one path, both started before either finished,
/// show one document: the panes share text and history.
#[test]
fn b01_two_pending_split_opens_share_one_document() {
    let mut ed = Editor::new(160, 60);
    let doc = ed.open(Text::from("b.txt"), None);
    let a = ed.open_view(doc).unwrap();
    select(&mut ed, a, &[(0, 5)]);
    press(&mut ed, "C-w f");
    ed.set_focus(a).unwrap();
    select(&mut ed, a, &[(0, 5)]);
    press(&mut ed, "C-w f");
    let requests = opens(&mut ed);
    assert_eq!(requests.len(), 2, "{requests:?}");
    for (path, target) in requests {
        ed.opened_at(path, target, Ok(loaded("B\n")));
    }
    let docs: Vec<DocumentId> = ed
        .documents()
        .filter(|(_, d)| d.path() == Some(std::path::Path::new("b.txt")))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(docs.len(), 1, "one document for one path");
    let panes: Vec<ViewId> = ed
        .views()
        .filter(|(_, view)| view.doc() == docs[0])
        .map(|(id, _)| id)
        .collect();
    assert_eq!(panes.len(), 2, "two panes on it");
    assert_eq!(ed.tiles().len(), 3);
    // An edit in one pane, undone from the other.
    ed.set_focus(panes[0]).unwrap();
    press(&mut ed, "i X esc");
    assert_eq!(text(&ed, panes[1]), "XB\n");
    ed.set_focus(panes[1]).unwrap();
    press(&mut ed, "u");
    assert_eq!(text(&ed, panes[0]), "B\n");
}

/// B02: `c` on whole lines and what is typed after it undo as one step
/// (and redo as one); so does `c` on part of a line.
#[test]
fn b02_change_and_typing_are_one_undo_step() {
    let (mut ed, v) = editor("a\nb\nc\n");
    press(&mut ed, "x c X esc");
    assert_eq!(text(&ed, v), "X\nb\nc\n");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "a\nb\nc\n", "one undo restores the lines");
    press(&mut ed, "U");
    assert_eq!(text(&ed, v), "X\nb\nc\n", "one redo restores the change");
    // Two whole-line ranges: each becomes its own line.
    let (mut ed, v) = editor("a\nb\nc\n");
    select(&mut ed, v, &[(0, 2), (4, 6)]);
    press(&mut ed, "c Y esc");
    assert_eq!(text(&ed, v), "Y\nb\nY\n");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "a\nb\nc\n");
    // Inside a line.
    let (mut ed, v) = editor("abc");
    select(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "c X Y esc");
    assert_eq!(text(&ed, v), "aXYc");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "abc");
}

/// B03: `r` on a range that splits a grapheme replaces the whole
/// grapheme, forward and backward.
#[test]
fn b03_replace_never_splits_a_grapheme() {
    for (anchor, head) in [(0, 1), (1, 0)] {
        let (mut ed, v) = editor("a\u{301}b");
        select(&mut ed, v, &[(anchor, head)]);
        press(&mut ed, "r x");
        assert_eq!(text(&ed, v), "xb", "{anchor}..{head}");
        assert_eq!(spans(&ed, v), [(0, 1)], "the new grapheme is selected");
    }
    // As the backlog reproduced it: a search selects the base only.
    let (mut ed, v) = editor("a\u{301}b");
    press(&mut ed, "/ a ret");
    assert_eq!(spans(&ed, v), [(0, 1)]);
    press(&mut ed, "r x");
    assert_eq!(text(&ed, v), "xb");
}

/// Owner review 6: `a` and its combining accent selected apart (regex
/// `.`), then `r X`: both widen to the one grapheme, the edits overlapped
/// and `r` was refused. The grapheme is replaced once.
#[test]
fn review_replace_with_two_selections_in_one_grapheme() {
    let (mut ed, v) = editor("a\u{301}b");
    select(&mut ed, v, &[(0, 1), (1, 3)]);
    press(&mut ed, "r X");
    assert_eq!(text(&ed, v), "Xb");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "a\u{301}b");
}

/// B04: insert `C-u` with cursors whose deletions overlap deletes their
/// union.
#[test]
fn b04_overlapping_insert_deletions_merge() {
    let (mut ed, v) = editor("one two three");
    press(&mut ed, "i");
    ed.set_selection(
        v,
        Selection::new([Range::point(5), Range::point(6)], 0).unwrap(),
    )
    .unwrap();
    press(&mut ed, "C-u");
    assert_eq!(text(&ed, v), "o three");
    assert_eq!(ed.message(), "");
}

/// B05: `z k` keeps a cursor that is still visible on the bottom row
/// where it is.
#[test]
fn b05_scroll_up_keeps_a_visible_cursor_on_the_bottom_row() {
    let s: String = (0..20).map(|i| format!("line{i}\n")).collect();
    let start = |i: usize| -> usize { (0..i).map(|j| format!("line{j}\n").len()).sum() };
    let mut ed = Editor::new(80, 5);
    let doc = ed.open(Text::from(s.as_str()), None);
    let v = ed.open_view(doc).unwrap();
    select(&mut ed, v, &[(start(2), start(2) + 1)]);
    press(&mut ed, "z t");
    assert_eq!(ed.view(v).unwrap().top(), 2);
    let at = start(4) + 3;
    select(&mut ed, v, &[(at, at + 1)]);
    press(&mut ed, "z k");
    assert_eq!(ed.view(v).unwrap().top(), 1);
    assert_eq!(spans(&ed, v), [(at, at + 1)], "line 4 is the bottom row");
    // Off the bottom: the cursor moves to the bottom row's start.
    press(&mut ed, "z k");
    assert_eq!(spans(&ed, v), [(start(3), start(3) + 1)]);
}

/// B06: `g n`/`g p` follow opening order, also after a document's slot
/// is reused.
#[test]
fn b06_buffer_cycle_follows_opening_order() {
    let mut ed = Editor::new(80, 24);
    let a = ed.open(Text::from("A"), None);
    let b = ed.open(Text::from("B"), None);
    let c = ed.open(Text::from("C"), None);
    ed.close_document(b).unwrap();
    let d = ed.open(Text::from("D"), None);
    let va = ed.open_view(a).unwrap();
    let doc = |ed: &Editor| ed.view(ed.focus().unwrap()).unwrap().doc();
    press(&mut ed, "g n");
    assert_eq!(doc(&ed), c);
    press(&mut ed, "g n");
    assert_eq!(doc(&ed), d);
    press(&mut ed, "g n");
    assert_eq!(doc(&ed), a, "wraps");
    press(&mut ed, "g p");
    assert_eq!(doc(&ed), d, "wraps back");
    press(&mut ed, "g p");
    assert_eq!(doc(&ed), c);
    let _ = va;
}

/// B07: a line-wise paste after an unterminated last line starts its
/// own line, with LF and CRLF.
#[test]
fn b07_linewise_paste_after_an_unterminated_last_line() {
    let (mut ed, v) = editor("one\nlast");
    press(&mut ed, "x y g e p");
    assert_eq!(text(&ed, v), "one\nlast\none\n");
    assert_eq!(spans(&ed, v), [(9, 13)], "the pasted line is selected");
    let (mut ed, v) = editor("one\r\nlast");
    press(&mut ed, "x y g e p");
    assert_eq!(text(&ed, v), "one\r\nlast\r\none\r\n");
    // A terminated last line is unchanged.
    let (mut ed, v) = editor("one\nlast\n");
    press(&mut ed, "x y g e p");
    assert_eq!(text(&ed, v), "one\nlast\none\n");
}

/// B08: `R` skips empty ranges before taking the next piece.
#[test]
fn b08_replace_with_yanked_skips_empty_ranges() {
    let (mut ed, v) = editor("xc");
    min_grapheme_off(&mut ed);
    ed.write_register('"', vec!["a".into(), "b".into()])
        .unwrap();
    select(&mut ed, v, &[(0, 0), (1, 2)]);
    press(&mut ed, "R");
    assert_eq!(text(&ed, v), "xa");
}

/// B09: `A-u` and `A-U` report one document change per history move.
#[test]
fn b09_history_by_time_reports_each_move_once() {
    use std::cell::Cell;
    use std::rc::Rc;
    let (mut ed, _v) = editor("abc");
    press(&mut ed, "i X esc");
    let changes = Rc::new(Cell::new(0));
    let seen = changes.clone();
    ed.subscribe(EventKinds::DOCUMENT, Owner(9), move |_, events| {
        let n = events
            .iter()
            .filter(|e| matches!(e, EditorEvent::DocumentChanged { .. }))
            .count();
        seen.set(seen.get() + n);
        Effects::default()
    })
    .unwrap();
    press(&mut ed, "A-u");
    assert_eq!(changes.get(), 1, "A-u");
    press(&mut ed, "A-U");
    assert_eq!(changes.get(), 2, "A-U");
}

/// B10: a count and a named register both reach `p`, in either order.
#[test]
fn b10_count_and_register_are_both_prefixes() {
    for keys in ["\" a 2 p", "2 \" a p"] {
        let (mut ed, v) = editor("ab");
        ed.write_register('a', vec!["a".into()]).unwrap();
        ed.write_register('"', vec!["b".into()]).unwrap();
        select(&mut ed, v, &[(1, 2)]);
        press(&mut ed, keys);
        assert_eq!(text(&ed, v), "abaa", "{keys}");
    }
}

/// B11: a selected register does not carry into another pane, nor past
/// an unbound key.
#[test]
fn b11_a_selected_register_belongs_to_its_pane() {
    let mut ed = Editor::new(80, 24);
    ed.write_register('a', vec!["a".into()]).unwrap();
    ed.write_register('"', vec!["b".into()]).unwrap();
    let d1 = ed.open(Text::from("ab"), None);
    let d2 = ed.open(Text::from("XYZ"), None);
    let v1 = ed.open_view(d1).unwrap();
    let v2 = ed.open_view(d2).unwrap();
    ed.set_focus(v1).unwrap();
    press(&mut ed, "\" a");
    ed.set_focus(v2).unwrap();
    select(&mut ed, v2, &[(0, 1)]);
    press(&mut ed, "p");
    assert_eq!(text(&ed, v2), "XbYZ", "focus change");
    // An unbound key abandons it too.
    let (mut ed, v) = editor("XYZ");
    ed.write_register('a', vec!["a".into()]).unwrap();
    ed.write_register('"', vec!["b".into()]).unwrap();
    press(&mut ed, "\" a F12 p");
    assert_eq!(text(&ed, v), "XbYZ", "unbound key");
}

/// B12: a find that matches a combining mark lands on its whole
/// grapheme, backward, forward and in select mode.
#[test]
fn b12_find_lands_on_the_containing_grapheme() {
    // x a ◌́ b: the mark is bytes 2..4.
    let (mut ed, v) = editor("xa\u{301}b");
    select(&mut ed, v, &[(4, 5)]);
    key(&mut ed, 'F');
    key(&mut ed, '\u{301}');
    assert_eq!(spans(&ed, v), [(1, 5)]);
    press(&mut ed, "d");
    assert_eq!(text(&ed, v), "x");
    let (mut ed, v) = editor("xa\u{301}b");
    select(&mut ed, v, &[(0, 1)]);
    key(&mut ed, 'f');
    key(&mut ed, '\u{301}');
    assert_eq!(spans(&ed, v), [(0, 4)]);
    // `t` before the mark stops before its grapheme, on `x`.
    let (mut ed, v) = editor("xa\u{301}b");
    select(&mut ed, v, &[(0, 1)]);
    key(&mut ed, 't');
    key(&mut ed, 'b');
    assert_eq!(spans(&ed, v), [(0, 4)]);
    // Select mode keeps the anchor.
    let (mut ed, v) = editor("xa\u{301}b");
    select(&mut ed, v, &[(4, 5)]);
    press(&mut ed, "v");
    key(&mut ed, 'F');
    key(&mut ed, '\u{301}');
    assert_eq!(ranges(&ed, v), [(5, 1)]);
}

/// B13: a register write that is refused leaves the search as it was.
#[test]
fn b13_a_refused_search_register_write_keeps_the_search() {
    let (mut ed, v) = editor("first second");
    press(&mut ed, "/ f i r s t ret");
    assert_eq!(ed.search_pattern(), "first");
    select(&mut ed, v, &[(6, 12)]);
    press(&mut ed, "\" . *");
    assert!(ed.message().contains("read"), "{}", ed.message());
    assert_eq!(ed.search_pattern(), "first");
    assert_eq!(
        ed.search_highlight().map(|m| m.pattern().to_owned()),
        Some("first".to_owned())
    );
}

/// B15: an ambiguous `f` (beside a user's `f z` chord) still finds the
/// next key.
#[test]
fn b15_an_ambiguous_find_takes_the_next_key() {
    let mut ed = Editor::new(80, 24);
    ed.load_config("test", Some("[keys.normal]\n\"f z\" = \"collapse\"\n"));
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("one two"), None);
    let v = ed.open_view(doc).unwrap();
    select(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "f o");
    assert_eq!(text(&ed, v), "one two", "no newline was opened");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    assert_eq!(spans(&ed, v), [(0, 7)]);
    // The chord itself still works.
    press(&mut ed, "f z");
    assert_eq!(spans(&ed, v), [(6, 7)]);
}

/// Owner audit: an ambiguous `l` (beside a user's `l z` chord) never
/// moved without another key. Once the sequence timeout passes, the
/// editor's deadline fires it.
#[test]
fn review_an_ambiguous_prefix_fires_at_its_timeout() {
    let mut ed = Editor::new(80, 24);
    ed.load_config("test", Some("[keys.normal]\n\"l z\" = \"collapse\"\n"));
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("one two"), None);
    let v = ed.open_view(doc).unwrap();
    select(&mut ed, v, &[(0, 1)]);
    let t0 = crate::document::Timestamp::from_nanos(5_000_000_000);
    ed.handle_at(&Event::Key(KeyEvent::plain(KeyCode::Char('l'))), t0);
    assert_eq!(spans(&ed, v), [(0, 1)], "pending: nothing yet");
    let due = ed.deadline().expect("the prefix's timeout");
    assert!(due > t0);
    assert!(ed.tick_at(due).needs_redraw());
    assert_eq!(spans(&ed, v), [(1, 2)], "`l` ran");
    assert_eq!(ed.deadline(), None);
}

/// B16, B17, B21, B24: `C-a`/`C-x` on large, separated and padded
/// integers, and with a count wider than `i64`.
#[test]
fn b16_b17_b21_b24_integer_edge_cases() {
    let cases = [
        (
            "0xffffffffffffffffffffffffffffffff",
            "C-x",
            "0xfffffffffffffffffffffffffffffffe",
        ),
        ("1___2", "C-a", "1___3"),
        ("00_99", "C-a", "01_00"),
        (
            "7",
            "9 2 2 3 3 7 2 0 3 6 8 5 4 7 7 5 8 0 8 C-a",
            "9223372036854775815",
        ),
        (
            "7",
            "9 2 2 3 3 7 2 0 3 6 8 5 4 7 7 5 8 0 8 C-x",
            "-9223372036854775801",
        ),
    ];
    for (start, keys, want) in cases {
        let (mut ed, v) = editor(start);
        press(&mut ed, "%");
        press(&mut ed, keys);
        assert_eq!(text(&ed, v), want, "{start} {keys}");
    }
}

/// B18: `&` measures columns after earlier padding, where a tab may
/// absorb it.
#[test]
fn b18_align_measures_columns_after_padding() {
    let (mut ed, v) = editor("a\tX\n  b   Y");
    select(&mut ed, v, &[(0, 1), (2, 3), (6, 7), (10, 11)]);
    press(&mut ed, "&");
    assert_eq!(text(&ed, v), "  a\t  X\n  b   Y");
    let t = Text::from(text(&ed, v).as_str());
    let tab = Editor::DEFAULT_TAB_WIDTH;
    let x = text(&ed, v).find('X').unwrap();
    let y = text(&ed, v).find('Y').unwrap();
    assert_eq!(crate::width::display_column(&t, x, tab).unwrap(), 6);
    assert_eq!(crate::width::display_column(&t, y, tab).unwrap(), 6);
}

/// Owner review 6: `&` over `\ta` and `\tbb` (the selections start
/// before the tabs) added 128 spaces to each line and left the heads a
/// column apart, with no error: padding before a tab only moves it from
/// stop to stop, so one line's head can be at 4, 8, … and the other's at
/// 5, 9, …. Alignment that cannot settle changes nothing and says so.
#[test]
fn review_align_that_cannot_settle_changes_nothing() {
    let (mut ed, v) = editor("\ta\n\tbb\n");
    select(&mut ed, v, &[(0, 2), (3, 6)]);
    press(&mut ed, "&");
    assert_eq!(text(&ed, v), "\ta\n\tbb\n");
    assert!(ed.message().contains("cannot align"), "{}", ed.message());
}

/// B19: `&` pads each row by its own selections when a middle row has
/// fewer.
#[test]
fn b19_align_keeps_each_rows_own_padding() {
    let (mut ed, v) = editor("a     X\n b\nc   Y");
    select(&mut ed, v, &[(0, 1), (6, 7), (9, 10), (11, 12), (15, 16)]);
    press(&mut ed, "&");
    assert_eq!(text(&ed, v), " a     X\n b\n c     Y");
}

/// B20: yank and paste keep a lone carriage return.
#[test]
fn b20_paste_keeps_a_lone_carriage_return() {
    let (mut ed, v) = editor("a\rb\n");
    press(&mut ed, "x y");
    assert_eq!(ed.register(), ["a\rb\n"]);
    press(&mut ed, "p");
    assert_eq!(text(&ed, v), "a\rb\na\rb\n");
    // A piece ending in a lone CR is not line-wise.
    let (mut ed, v) = editor("xy");
    ed.write_register('"', vec!["q\r".into()]).unwrap();
    select(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "p");
    assert_eq!(text(&ed, v), "xq\ry");
    // CRLF still becomes the document's line ending.
    let (mut ed, v) = editor("x\n");
    ed.write_register('"', vec!["q\r\n".into()]).unwrap();
    press(&mut ed, "p");
    assert_eq!(text(&ed, v), "x\nq\n");
}

/// B22: a chord nested in sticky `Z` returns to the sticky layer.
#[test]
fn b22_a_nested_chord_returns_to_sticky_z() {
    let mut ed = Editor::new(80, 24);
    ed.load_config("test", Some("[keys.normal]\n\"Z x q\" = \"move-right\"\n"));
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("abcd"), None);
    let v = ed.open_view(doc).unwrap();
    select(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "Z x q");
    assert_eq!(spans(&ed, v), [(1, 2)], "q ran");
    press(&mut ed, "l");
    assert_eq!(spans(&ed, v), [(1, 2)], "l is swallowed in sticky Z");
    press(&mut ed, "x q");
    assert_eq!(spans(&ed, v), [(2, 3)], "the chord again");
    // `esc` in the chord drops the chord only; again leaves the layer.
    press(&mut ed, "x esc l");
    assert_eq!(spans(&ed, v), [(2, 3)], "still sticky");
    press(&mut ed, "esc l");
    assert_eq!(spans(&ed, v), [(3, 4)], "normal mode again");
}

/// B23: `g f` expands `~` to the home directory the frontend gave.
#[test]
fn b23_goto_file_expands_the_home_directory() {
    let (mut ed, v) = editor("~/notes.txt");
    ed.set_home_dir(Some(PathBuf::from("/home/u")));
    select(&mut ed, v, &[(3, 4)]);
    press(&mut ed, "g f");
    let paths: Vec<PathBuf> = opens(&mut ed).into_iter().map(|(p, _)| p).collect();
    assert_eq!(paths, [PathBuf::from("/home/u/notes.txt")]);
    // `~user` is not expanded, nor is anything without a home.
    let (mut ed, v) = editor("~bob/x");
    ed.set_home_dir(Some(PathBuf::from("/home/u")));
    select(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "g f");
    let paths: Vec<PathBuf> = opens(&mut ed).into_iter().map(|(p, _)| p).collect();
    assert_eq!(paths, [PathBuf::from("~bob/x")]);
    let (mut ed, v) = editor("~/notes.txt");
    select(&mut ed, v, &[(3, 4)]);
    press(&mut ed, "g f");
    let paths: Vec<PathBuf> = opens(&mut ed).into_iter().map(|(p, _)| p).collect();
    assert_eq!(paths, [PathBuf::from("~/notes.txt")]);
}

/// B25: `C` copies a point as a point at the same column.
#[test]
fn b25_copying_a_point_keeps_a_point() {
    let (mut ed, v) = editor("ab\ncd");
    min_grapheme_off(&mut ed);
    select(&mut ed, v, &[(1, 1)]);
    press(&mut ed, "C");
    assert_eq!(spans(&ed, v), [(1, 1), (4, 4)]);
    press(&mut ed, "d");
    assert_eq!(text(&ed, v), "ab\ncd", "deleting points deletes nothing");
}

/// B26: another pane's mode change keeps the focused pane's pending
/// find; the focused pane's own change still cancels it.
#[test]
fn b26_a_background_mode_change_keeps_a_pending_find() {
    let mut ed = Editor::new(80, 24);
    let d2 = ed.open(Text::from("other"), None);
    let b = ed.open_view(d2).unwrap();
    let d1 = ed.open(Text::from("one two"), None);
    let a = ed.open_view(d1).unwrap();
    ed.set_focus(a).unwrap();
    select(&mut ed, a, &[(0, 1)]);
    press(&mut ed, "f");
    ed.set_mode(b, ModeId::INSERT);
    press(&mut ed, "o");
    assert_eq!(text(&ed, a), "one two");
    assert_eq!(spans(&ed, a), [(0, 7)], "the find ran");
    // A's own mode change cancels.
    select(&mut ed, a, &[(0, 1)]);
    press(&mut ed, "f");
    ed.set_mode(a, ModeId::EXTEND);
    ed.set_mode(a, ModeId::NORMAL);
    press(&mut ed, "o");
    assert_eq!(
        ed.view(a).unwrap().mode(),
        ModeId::INSERT,
        "o opened a line"
    );
}

/// B27: `n`/`N` repeat the search `count` times, wrapping, adding in
/// select mode, and through background searches.
#[test]
fn b27_search_repeats_take_a_count() {
    let (mut ed, v) = editor("x x x x");
    press(&mut ed, "/ x ret");
    assert_eq!(spans(&ed, v), [(2, 3)]);
    press(&mut ed, "2 n");
    assert_eq!(spans(&ed, v), [(6, 7)]);
    press(&mut ed, "2 N");
    assert_eq!(spans(&ed, v), [(2, 3)]);
    press(&mut ed, "3 N");
    assert_eq!(spans(&ed, v), [(4, 5)], "wrapped backward");
    press(&mut ed, "2 n");
    assert_eq!(spans(&ed, v), [(0, 1)], "wrapped forward");
    press(&mut ed, "v 2 n");
    assert_eq!(spans(&ed, v), [(0, 1), (2, 3), (4, 5)], "select mode adds");
    // A single match: the count stops once nothing moves.
    let (mut ed, v) = editor("a x b");
    press(&mut ed, "/ x ret 9 9 9 9 n");
    assert_eq!(spans(&ed, v), [(2, 3)]);
}

#[test]
fn b27_counted_repeats_through_background_searches() {
    let n = find::INLINE_MAX / 2 + 8;
    let s = "x ".repeat(n);
    let (mut ed, v) = editor(&s);
    let run = |ed: &mut Editor| {
        let mut jobs = 0;
        loop {
            let pending: Vec<_> = ed
                .take_requests()
                .into_iter()
                .filter_map(|r| match r {
                    Request::Search(job) => Some(job),
                    _ => None,
                })
                .collect();
            if pending.is_empty() {
                return jobs;
            }
            for job in pending {
                jobs += 1;
                ed.search_done(job.run());
            }
        }
    };
    press(&mut ed, "/ x");
    run(&mut ed);
    press(&mut ed, "ret");
    assert_eq!(spans(&ed, v), [(2, 3)]);
    press(&mut ed, "3 n");
    assert_eq!(run(&mut ed), 3, "one background search per repeat");
    assert_eq!(spans(&ed, v), [(8, 9)]);
}

/// B28: `" x n` searches for register `x`'s pattern, without changing
/// the current search; a bad pattern does not jump.
#[test]
fn b28_repeat_search_uses_the_selected_register() {
    let (mut ed, v) = editor("p q p q");
    select(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "\" a y / q ret");
    assert_eq!(spans(&ed, v), [(2, 3)]);
    press(&mut ed, "\" a n");
    assert_eq!(spans(&ed, v), [(4, 5)], "the next p");
    assert_eq!(ed.search_pattern(), "q", "the search is unchanged");
    press(&mut ed, "n");
    assert_eq!(spans(&ed, v), [(6, 7)]);
    ed.write_register('b', vec!["(".into()]).unwrap();
    press(&mut ed, "\" b n");
    assert_eq!(spans(&ed, v), [(6, 7)], "no jump");
    assert!(ed.message().contains("invalid regex"), "{}", ed.message());
}

/// B29: a whole buffer cycle keeps the view and its cursor.
#[test]
fn b29_a_full_buffer_cycle_keeps_the_view() {
    let mut ed = Editor::new(80, 24);
    let a = ed.open(Text::from("hello"), None);
    let _b = ed.open(Text::from("world"), None);
    let va = ed.open_view(a).unwrap();
    select(&mut ed, va, &[(3, 4)]);
    press(&mut ed, "2 g n");
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(spans(&ed, va), [(3, 4)]);
    assert_eq!(ed.views().count(), 1, "no new view");
}
