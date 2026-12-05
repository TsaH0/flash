//! Stage 11b-1 T4: selection keys, as Helix 25.07.1 (`commands.rs.txt`
//! `flip_selections`, `merge_*`, `shrink_to_line_bounds`,
//! `remove_primary_selection`, `reorder_selection_contents`,
//! `ensure_selections_forward`, `copy_selection_on_line`,
//! `search_selection_impl`), and the other kept bindings.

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

fn ranges(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.start(), r.end()))
        .collect()
}

fn anchors_heads(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.anchor(), r.head()))
        .collect()
}

fn select(ed: &mut Editor, v: ViewId, spans: &[(usize, usize)], primary: usize) {
    let rs = spans.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(rs, primary).unwrap())
        .unwrap();
}

fn mode(ed: &Editor, v: ViewId) -> ModeId {
    ed.view(v).unwrap().mode()
}

#[test]
fn flip_merge_shrink_and_forward() {
    let (mut ed, v) = editor("ab\ncd\nef\n");
    select(&mut ed, v, &[(0, 2)], 0);
    press(&mut ed, "A-;");
    assert_eq!(anchors_heads(&ed, v), [(2, 0)]);
    press(&mut ed, "A-:");
    assert_eq!(anchors_heads(&ed, v), [(0, 2)], "forward again");
    select(&mut ed, v, &[(0, 1), (4, 5)], 0);
    press(&mut ed, "A-minus");
    assert_eq!(ranges(&ed, v), [(0, 5)]);
    select(&mut ed, v, &[(0, 2), (2, 4), (6, 7)], 0);
    press(&mut ed, "A-_");
    assert_eq!(ranges(&ed, v), [(0, 4), (6, 7)], "only touching ones merge");
    // A-x: whole lines only; inside one line it does nothing.
    select(&mut ed, v, &[(1, 9)], 0);
    press(&mut ed, "A-x");
    assert_eq!(ranges(&ed, v), [(3, 9)]);
    select(&mut ed, v, &[(0, 1)], 0);
    press(&mut ed, "A-x");
    assert_eq!(ranges(&ed, v), [(0, 1)]);
    press(&mut ed, "v A-; A-: A-minus A-_ A-x");
    assert_eq!(mode(&ed, v), ModeId::EXTEND);
    covers(
        &ed,
        &[
            "normal A-;",
            "normal A-:",
            "normal A-minus",
            "normal A-_",
            "normal A-x",
        ],
    );
    covers(
        &ed,
        &[
            "select A-;",
            "select A-:",
            "select A-minus",
            "select A-_",
            "select A-x",
        ],
    );
}

#[test]
fn remove_primary_and_rotate_contents() {
    let (mut ed, v) = editor("a b c");
    select(&mut ed, v, &[(0, 1), (2, 3), (4, 5)], 1);
    press(&mut ed, "A-,");
    assert_eq!(ranges(&ed, v), [(0, 1), (4, 5)]);
    press(&mut ed, "A-, A-,");
    assert_eq!(ranges(&ed, v).len(), 1);
    assert!(
        ed.message().contains("no selections remaining"),
        "{}",
        ed.message()
    );
    select(&mut ed, v, &[(0, 1), (2, 3), (4, 5)], 0);
    press(&mut ed, "A-)");
    assert_eq!(text(&ed, v), "c a b");
    press(&mut ed, "A-(");
    assert_eq!(text(&ed, v), "a b c");
    // A count rotates in groups of that size.
    let (mut ed2, v2) = editor("a b c d");
    select(&mut ed2, v2, &[(0, 1), (2, 3), (4, 5), (6, 7)], 0);
    press(&mut ed2, "2 A-)");
    assert_eq!(text(&ed2, v2), "b a d c");
    press(&mut ed2, "v A-) esc v A-( esc v A-,");
    covers(&ed, &["normal A-,", "normal A-)", "normal A-("]);
    covers(
        &ed2,
        &["normal A-)", "select A-)", "select A-(", "select A-,"],
    );
}

/// `C`/`A-C`: the selection copied to the next (previous) line at the
/// same columns, skipping lines too short.
#[test]
fn copy_selection_on_next_and_previous_line() {
    let (mut ed, v) = editor("abc\nabc\n\nabc");
    select(&mut ed, v, &[(1, 2)], 0);
    press(&mut ed, "C");
    assert_eq!(ranges(&ed, v), [(1, 2), (5, 6)]);
    press(&mut ed, "C");
    assert_eq!(
        ranges(&ed, v),
        [(1, 2), (5, 6), (10, 11)],
        "the empty line skipped"
    );
    select(&mut ed, v, &[(10, 11)], 0);
    press(&mut ed, "A-C");
    assert_eq!(ranges(&ed, v), [(5, 6), (10, 11)]);
    press(&mut ed, "2 A-C");
    assert_eq!(ranges(&ed, v), [(1, 2), (5, 6), (10, 11)]);
    press(&mut ed, "v C esc v A-C");
    covers(&ed, &["normal C", "normal A-C", "select C", "select A-C"]);
}

/// `*` adds word boundaries where the selection starts or ends a word;
/// `A-*` does not.
#[test]
fn star_searches_the_selection() {
    let (mut ed, v) = editor("foo foobar foo");
    select(&mut ed, v, &[(0, 3)], 0);
    press(&mut ed, "*");
    assert_eq!(ed.search_pattern(), r"\bfoo\b");
    press(&mut ed, "n");
    assert_eq!(ranges(&ed, v), [(11, 14)], "not inside foobar");
    select(&mut ed, v, &[(0, 3)], 0);
    press(&mut ed, "A-*");
    assert_eq!(ed.search_pattern(), "foo");
    press(&mut ed, "n");
    assert_eq!(ranges(&ed, v), [(4, 7)]);
    // Several selections: the patterns joined, each once.
    select(&mut ed, v, &[(0, 3), (11, 14), (4, 7)], 0);
    press(&mut ed, "A-*");
    assert_eq!(ed.search_pattern(), "foo");
    press(&mut ed, "v * esc v A-*");
    covers(
        &ed,
        &[
            "normal *",
            "normal A-*",
            "normal n",
            "select *",
            "select A-*",
        ],
    );
}

/// Other bindings kept from before 11b: modes, regex selections, cursor
/// rotation, counts, and insert mode's own keys.
#[test]
fn kept_mode_and_selection_keys() {
    let (mut ed, v) = editor("one two\nthree four");
    // S splits on a regex; K keeps, A-K removes the selections matching one.
    press(&mut ed, "% S space ret");
    assert_eq!(ranges(&ed, v), [(0, 3), (4, 13), (14, 18)]);
    press(&mut ed, "K e ret");
    assert_eq!(ranges(&ed, v), [(0, 3), (4, 13)]);
    press(&mut ed, "A-K w ret");
    assert_eq!(ranges(&ed, v), [(0, 3)]);
    // A-s splits on lines; ( and ) rotate the primary.
    press(&mut ed, "% A-s");
    assert_eq!(ranges(&ed, v).len(), 2);
    press(&mut ed, ") (");
    // esc leaves the selection as it is in normal mode (Helix).
    press(&mut ed, "esc");
    assert_eq!(ranges(&ed, v).len(), 2, "esc does not collapse");
    press(&mut ed, ",");
    // i a I A o O, and v to select mode and back.
    for (keys, mode_after) in [
        ("i", ModeId::INSERT),
        ("esc a", ModeId::INSERT),
        ("esc I", ModeId::INSERT),
        ("esc A", ModeId::INSERT),
        ("esc v", ModeId::EXTEND),
        ("v", ModeId::NORMAL),
        ("v esc", ModeId::NORMAL),
        ("v i", ModeId::INSERT),
        ("esc v a", ModeId::INSERT),
        ("esc v I", ModeId::INSERT),
        ("esc v A", ModeId::INSERT),
        ("esc v o", ModeId::INSERT),
        ("esc v O", ModeId::INSERT),
        ("esc o", ModeId::INSERT),
        ("esc O", ModeId::INSERT),
        ("esc", ModeId::NORMAL),
    ] {
        press(&mut ed, keys);
        assert_eq!(mode(&ed, v), mode_after, "{keys}");
    }
    // I goes to the first non-blank (Helix's insert_at_line_start).
    let (mut ed2, v2) = editor("  ab");
    press(&mut ed2, "l l l I");
    assert_eq!(ed2.selection(v2).unwrap().primary().head(), 2);
    // Word keys, counts, H, :, select-mode word keys and n N, u U.
    let (mut ed3, v3) = editor("ab cd ef gh\nij");
    press(&mut ed3, "w b e W B E H 2 w 1 0 l 3 4 5 6 7 8 9 0 esc");
    press(&mut ed3, "v w b e W B E 1 2 3 4 5 6 7 8 9 0 esc");
    press(&mut ed3, "/ c d ret v n N u U esc");
    press(
        &mut ed3,
        ": esc v : esc x % s c ret K c ret A-K z ret ( ) A-s S x ret , ; esc",
    );
    assert_eq!(mode(&ed3, v3), ModeId::NORMAL);
    covers(
        &ed,
        &[
            "normal %",
            "normal S",
            "normal K",
            "normal A-K",
            "normal A-s",
            "normal )",
            "normal (",
            "normal esc",
            "normal ,",
        ],
    );
    covers(
        &ed,
        &[
            "normal i",
            "normal a",
            "normal I",
            "normal A",
            "normal v",
            "normal o",
            "normal O",
            "select v",
            "select esc",
            "select i",
            "select a",
            "select I",
            "select A",
            "select o",
            "select O",
            "insert esc",
        ],
    );
    covers(&ed2, &["normal l", "normal I"]);
    covers(
        &ed3,
        &[
            "normal w", "normal b", "normal e", "normal W", "normal B", "normal E", "normal H",
            "normal 1", "normal 2", "normal 3", "normal 4", "normal 5", "normal 6", "normal 7",
            "normal 8", "normal 9", "normal 0", "normal :",
        ],
    );
    covers(
        &ed3,
        &[
            "select w",
            "select b",
            "select e",
            "select W",
            "select B",
            "select E",
            "select 1",
            "select 2",
            "select 3",
            "select 4",
            "select 5",
            "select 6",
            "select 7",
            "select 8",
            "select 9",
            "select 0",
            "select n",
            "select N",
            "select u",
            "select U",
            "select :",
            "select x",
            "select %",
            "select s",
            "select K",
            "select A-K",
            "select (",
            "select )",
            "select A-s",
            "select S",
            "select ,",
            "select ;",
        ],
    );
}

/// Insert mode's kept navigation and selection keys (owner's keep list),
/// and the editor-level keys bound before 11b.
#[test]
fn kept_insert_and_editor_keys() {
    let (mut ed, v) = editor("ab cd\nef");
    press(&mut ed, "i C-right");
    assert_eq!(ed.selection(v).unwrap().primary().head(), 3);
    press(&mut ed, "C-left");
    assert_eq!(ed.selection(v).unwrap().primary().head(), 0);
    press(&mut ed, "C-S-right");
    assert_eq!(anchors_heads(&ed, v), [(0, 3)]);
    press(
        &mut ed,
        "C-S-left S-down S-up C-end C-home C-S-end C-S-home S-end S-pagedown S-pageup",
    );
    press(&mut ed, "C-c");
    assert_eq!(
        mode(&ed, v),
        ModeId::NORMAL,
        "insert C-c leaves the mode (DECISIONS 060)"
    );
    // g d and space k ask the language server (none here: they say so).
    press(&mut ed, "g d");
    assert!(ed.message().contains("language server"), "{}", ed.message());
    press(&mut ed, "space k v g d esc v space k");
    covers(
        &ed,
        &[
            "insert C-right",
            "insert C-left",
            "insert C-S-right",
            "insert C-S-left",
            "insert S-down",
            "insert S-up",
            "insert C-end",
            "insert C-home",
            "insert C-S-end",
            "insert C-S-home",
            "insert S-end",
            "insert S-pagedown",
            "insert S-pageup",
            "insert C-c",
            "normal g d",
            "normal space k",
            "select g d",
            "select space k",
        ],
    );
}
