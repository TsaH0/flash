//! Stage 11a T3: the word keys in normal, extend and insert mode, by keys,
//! checked by the selection and by what `d` deletes (design §4.2 tables).

use super::test_keys::press;
use super::*;
use crate::Range;

/// A fresh editor on `text` with the primary selection `start`.
fn at(text: &str, start: (usize, usize)) -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::single(Range::new(start.0, start.1)))
        .unwrap();
    (ed, doc, view)
}

fn sel(ed: &Editor, view: ViewId) -> (usize, usize) {
    let r = ed.selection(view).unwrap().primary();
    (r.anchor(), r.head())
}

fn text(ed: &Editor, doc: DocumentId) -> String {
    ed.document(doc).unwrap().text().to_string()
}

/// From `start`, each key gives the next selection; `d` then leaves
/// `after`. `mode` is pressed first (`""`, or `"v"` for extend mode).
fn keys(
    text_: &str,
    start: (usize, usize),
    mode: &str,
    steps: &[(&str, (usize, usize))],
    after: &str,
) {
    let (mut ed, doc, view) = at(text_, start);
    if !mode.is_empty() {
        press(&mut ed, mode);
    }
    for &(k, want) in steps {
        press(&mut ed, k);
        assert_eq!(sel(&ed, view), want, "{text_:?} from {start:?}: {k}");
    }
    press(&mut ed, "d");
    assert_eq!(text(&ed, doc), after, "{text_:?} from {start:?}: d");
}

#[test]
fn normal_keys_match_the_table() {
    keys("a b", (0, 1), "", &[("w", (0, 2))], "b");
    keys("a b", (0, 1), "", &[("w", (0, 2)), ("w", (2, 3))], "a ");
    keys("a+b", (0, 1), "", &[("w", (1, 2))], "ab");
    keys("ab cd", (1, 2), "", &[("w", (1, 3))], "acd");
    keys("foo.bar baz", (0, 1), "", &[("w", (0, 3))], ".bar baz");
    keys(
        "foo.bar baz",
        (0, 1),
        "",
        &[("w", (0, 3)), ("w", (3, 4)), ("w", (4, 8))],
        "foo.baz",
    );
    keys(
        "ab\ncd",
        (0, 1),
        "",
        &[("w", (0, 2)), ("w", (3, 5))],
        "ab\n",
    );
    keys("a\n\nb", (0, 1), "", &[("w", (3, 4))], "a\n\n");
    keys("ab", (0, 1), "", &[("w", (0, 2)), ("w", (0, 2))], "");
    keys("ab ", (0, 1), "", &[("w", (0, 3))], "");
    keys("ab cd", (0, 1), "", &[("e", (0, 2))], " cd");
    keys("ab cd", (0, 1), "", &[("e", (0, 2)), ("e", (2, 5))], "ab");
    keys("a b", (0, 1), "", &[("e", (1, 3))], "a");
    keys(
        "ab\n\ncd",
        (0, 1),
        "",
        &[("e", (0, 2)), ("e", (4, 6))],
        "ab\n\n",
    );
    keys("ab cd", (4, 5), "", &[("b", (5, 3))], "ab ");
    keys("ab cd", (4, 5), "", &[("b", (5, 3)), ("b", (3, 0))], "cd");
    keys("a b", (2, 3), "", &[("b", (2, 0))], "b");
    keys("x\n    foo", (6, 7), "", &[("b", (6, 2))], "x\nfoo");
    keys(
        "x\n    foo",
        (6, 7),
        "",
        &[("b", (6, 2)), ("b", (1, 0))],
        "\n    foo",
    );
    keys("x\n\n\nfoo", (4, 5), "", &[("b", (1, 0))], "\n\n\nfoo");
    keys("x\n  \nfoo", (5, 6), "", &[("b", (4, 2))], "x\n\nfoo");
    keys("foo.bar baz", (0, 1), "", &[("W", (0, 8))], "baz");
    keys("foo.bar baz", (0, 1), "", &[("E", (0, 7))], " baz");
    keys("a+b c", (4, 5), "", &[("B", (4, 0))], "c");
    keys("é b", (0, 2), "", &[("w", (0, 3))], "b");
    keys("日本 語", (0, 3), "", &[("w", (0, 7))], "語");
    keys("日本 語", (7, 10), "", &[("b", (7, 0))], "語");
    keys("e\u{301} b", (0, 3), "", &[("w", (0, 4))], "b");
    keys(
        "ab\r\ncd",
        (0, 1),
        "",
        &[("w", (0, 2)), ("w", (4, 6))],
        "ab\r\n",
    );
}

#[test]
fn extend_keys_match_the_extend_table() {
    keys("a b", (0, 1), "v", &[("w", (0, 2))], "b");
    keys("a+b", (0, 1), "v", &[("w", (0, 2))], "b");
    keys(
        "ab cd ef",
        (0, 1),
        "v",
        &[("w", (0, 3)), ("w", (0, 6))],
        "ef",
    );
    keys("ab cd ef", (0, 3), "v", &[("w", (0, 6))], "ef");
    keys("ab cd", (0, 2), "v", &[("e", (0, 5))], "");
    keys("ab cd", (1, 2), "v", &[("b", (2, 0))], " cd");
    keys(
        "ab cd ef",
        (3, 4),
        "v",
        &[("b", (4, 0)), ("b", (4, 0))],
        "d ef",
    );
}

/// Insertion points after each key, in insert mode from point `from`.
fn insert_points(text_: &str, from: usize, k: &str, n: usize) -> Vec<usize> {
    let (mut ed, _, view) = at(text_, (0, 1));
    press(&mut ed, "i");
    ed.set_selection(view, Selection::point(from)).unwrap();
    (0..n)
        .map(|_| {
            press(&mut ed, k);
            ed.selection(view).unwrap().primary().head()
        })
        .collect()
}

#[test]
fn insert_ctrl_arrows_stop_at_insertion_boundaries() {
    assert_eq!(insert_points("a b", 0, "C-right", 2), [2, 3]);
    assert_eq!(insert_points("a b", 3, "C-left", 2), [2, 0]);
    assert_eq!(insert_points("foo.bar baz", 0, "C-right", 4), [3, 4, 8, 11]);
    assert_eq!(insert_points("foo.bar baz", 11, "C-left", 4), [8, 4, 3, 0]);
    assert_eq!(insert_points("ab\ncd", 0, "C-right", 3), [2, 3, 5]);
    assert_eq!(insert_points("ab\ncd", 5, "C-left", 3), [3, 2, 0]);
    assert_eq!(insert_points("x\n  \nfoo", 0, "C-right", 3), [1, 4, 5]);
    assert_eq!(insert_points("a  b", 0, "C-right", 2), [3, 4]);
}

/// Review Focus 2: word motions that meet merge, and the primary survives.
#[test]
fn merging_cursors_keep_the_primary() {
    let (mut ed, _, view) = at("abc def", (0, 1));
    ed.set_selection(
        view,
        Selection::new([Range::new(0, 1), Range::new(1, 2)], 1).unwrap(),
    )
    .unwrap();
    press(&mut ed, "w");
    let s = ed.selection(view).unwrap();
    assert_eq!(s.ranges().len(), 1);
    assert_eq!((s.primary().anchor(), s.primary().head()), (0, 4));
}

fn bound(ed: &Editor, mode: ModeId, keys: &str) -> Option<String> {
    let seq = parse_sequence(keys).unwrap();
    ed.keymap()
        .bindings(mode)
        .into_iter()
        .find(|(k, _)| *k == seq)
        .and_then(|(_, a)| ed.commands().info(a.command).map(|i| i.name.to_owned()))
}

#[test]
fn keymap_binds_the_helix_word_keys() {
    let ed = Editor::new(10, 10);
    for (k, name) in [
        ("w", "next-word-start"),
        ("b", "prev-word-start"),
        ("e", "next-word-end"),
        ("W", "next-long-word-start"),
        ("B", "prev-long-word-start"),
        ("E", "next-long-word-end"),
    ] {
        assert_eq!(
            bound(&ed, ModeId::NORMAL, k),
            Some(format!("move-{name}")),
            "{k}"
        );
        assert_eq!(
            bound(&ed, ModeId::EXTEND, k),
            Some(format!("extend-{name}")),
            "{k}"
        );
    }
}

/// Owner (2026-11-21): the old command names still load, as the new ones.
#[test]
fn the_old_command_names_still_load() {
    let mut ed = Editor::new(80, 24);
    ed.load_config(
        "test",
        Some("[keys.normal]\nw = \"select-next-word\"\nb = \"select-previous-word\"\n"),
    );
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("a b"), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::single(Range::new(0, 1)))
        .unwrap();
    press(&mut ed, "w");
    assert_eq!(sel(&ed, view), (0, 2));
    ed.set_selection(view, Selection::single(Range::new(2, 3)))
        .unwrap();
    press(&mut ed, "b");
    assert_eq!(sel(&ed, view), (2, 0));
}

/// Owner's review of 11a (P2): a search can leave a selection whose end is
/// inside a grapheme (`a` of a decomposed `á`). The word keys align the
/// selection to graphemes before they scan, so `w` then `d` never splits
/// a cluster: the whole `á` and the space go (Helix's `w` on `a b`), and
/// no lone combining mark is left.
#[test]
fn a_search_inside_a_cluster_then_w_and_d_keeps_clusters_whole() {
    let (mut ed, doc, view) = at("a\u{301} b", (0, 1));
    press(&mut ed, "/ a ret");
    assert_eq!(sel(&ed, view), (0, 1), "the match ends inside the cluster");
    press(&mut ed, "w");
    assert_eq!(sel(&ed, view), (0, 4));
    press(&mut ed, "d");
    assert_eq!(text(&ed, doc), "b");
}

#[test]
fn extend_w_from_inside_a_cluster_keeps_clusters_whole() {
    let (mut ed, doc, view) = at("a\u{301} b", (0, 1));
    press(&mut ed, "/ a ret");
    press(&mut ed, "v w");
    assert_eq!(sel(&ed, view), (0, 4));
    press(&mut ed, "d");
    assert_eq!(text(&ed, doc), "b");
}

/// An endpoint between a CRLF's CR and LF: the CRLF is one grapheme.
#[test]
fn w_from_an_endpoint_inside_a_crlf_keeps_it_whole() {
    let (mut ed, doc, view) = at("ab\r\ncd", (1, 3));
    press(&mut ed, "w");
    assert_eq!(sel(&ed, view), (4, 6));
    press(&mut ed, "d");
    assert_eq!(text(&ed, doc), "ab\r\n");
    // Extend mode, the same start.
    let (mut ed, doc, view) = at("ab\r\ncd", (1, 3));
    press(&mut ed, "v w");
    assert_eq!(sel(&ed, view), (1, 6));
    press(&mut ed, "d");
    assert_eq!(text(&ed, doc), "a");
}
