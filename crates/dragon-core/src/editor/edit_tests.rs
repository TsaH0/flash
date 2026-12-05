//! Stage 11b-1 T4: edits and history, as Helix 25.07.1
//! (`commands.rs.txt` `switch_case*`, `indent`, `unindent`,
//! `join_selections_impl`, `increment_impl`, `align_selections`,
//! `trim_selections`, `add_newline_impl`, `kill_to_line_*`, `earlier`,
//! `later`, `commit_undo_checkpoint`), and the kept high-use bindings.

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

fn selected(ed: &Editor, v: ViewId) -> Vec<String> {
    let t = text(ed, v);
    ranges(ed, v)
        .into_iter()
        .map(|(a, b)| t[a..b].to_owned())
        .collect()
}

fn select(ed: &mut Editor, v: ViewId, spans: &[(usize, usize)]) {
    let rs = spans.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(rs, 0).unwrap()).unwrap();
}

fn mode(ed: &Editor, v: ViewId) -> ModeId {
    ed.view(v).unwrap().mode()
}

fn head(ed: &Editor, v: ViewId) -> usize {
    ed.selection(v).unwrap().primary().head()
}

#[test]
fn auto_pairs_insert_skip_and_erase() {
    let (mut ed, v) = editor("");
    ed.load_config("test", Some("[options]\nauto-pairs = true\n"));
    press(&mut ed, "i ( [");
    assert_eq!(text(&ed, v), "([])");
    assert_eq!(head(&ed, v), 2);
    press(&mut ed, "backspace");
    assert_eq!(text(&ed, v), "()");
    press(&mut ed, "x");
    assert!(press(&mut ed, ")").selection);
    assert_eq!(text(&ed, v), "(x)");
    assert_eq!(head(&ed, v), 3);
}

#[test]
fn auto_pairs_keep_selections_as_plain_typing_does() {
    for keys in ["w i ( f o o )", "w a ( f o o )", "i ( x )", "a [ ]"] {
        let typed = |pairs: bool| {
            let (mut ed, v) = editor("abc def");
            if pairs {
                ed.load_config("test", Some("[options]\nauto-pairs = true\n"));
            }
            press(&mut ed, keys);
            let insert = (text(&ed, v), *ed.selection(v).unwrap().primary());
            press(&mut ed, "esc");
            (insert, *ed.selection(v).unwrap().primary())
        };
        assert_eq!(typed(true), typed(false), "{keys}");
    }
}

#[test]
fn auto_pairs_erasing_a_pair_restores_the_selection() {
    for keys in ["i", "a", "w i", "w a"] {
        let (mut ed, v) = editor("abc def");
        ed.load_config("test", Some("[options]\nauto-pairs = true\n"));
        press(&mut ed, keys);
        let before = *ed.selection(v).unwrap().primary();
        press(&mut ed, "( backspace");
        assert_eq!(text(&ed, v), "abc def", "{keys}");
        assert_eq!(*ed.selection(v).unwrap().primary(), before, "{keys}");
    }
}

#[test]
fn insert_backspace_and_delete_act_at_the_head_not_on_the_selection() {
    let (mut ed, v) = editor("abc def");
    press(&mut ed, "i backspace");
    assert_eq!(text(&ed, v), "abc def", "nothing before the head");
    press(&mut ed, "x backspace");
    assert_eq!(text(&ed, v), "abc def");
    assert_eq!(selected(&ed, v), ["a"]);
    press(&mut ed, "del");
    assert_eq!(text(&ed, v), "bc def");
    assert_eq!(ranges(&ed, v), [(0, 0)]);

    let (mut ed, v) = editor("abc def");
    press(&mut ed, "w a x backspace");
    assert_eq!(text(&ed, v), "abc def");
    assert_eq!(selected(&ed, v), ["abc "]);
    press(&mut ed, "C-d");
    assert_eq!(text(&ed, v), "abc ef");
    assert_eq!(selected(&ed, v), ["abc "]);
}

#[test]
fn auto_pairs_leave_literal_input_alone() {
    let (mut ed, v) = editor("");
    press(&mut ed, "i (");
    assert_eq!(text(&ed, v), "(");
    ed.load_config("test", Some("[options]\nauto-pairs = true\n"));
    press(&mut ed, "d o n ' t");
    ed.handle(&Event::Paste { text: "{".into() });
    assert_eq!(text(&ed, v), "(don't{");
}

#[test]
fn auto_pairs_work_at_multiple_heads() {
    let (mut ed, v) = editor("a b");
    ed.load_config("test", Some("[options]\nauto-pairs = true\n"));
    press(&mut ed, "i");
    select(&mut ed, v, &[(0, 0), (2, 2)]);
    press(&mut ed, "{");
    assert_eq!(text(&ed, v), "{}a {}b");
    assert_eq!(ranges(&ed, v), [(1, 1), (5, 5)]);
    press(&mut ed, "backspace");
    assert_eq!(text(&ed, v), "a b");
}

#[test]
fn case_keys() {
    let (mut ed, v) = editor("aBc ß");
    press(&mut ed, "% ~");
    assert_eq!(
        text(&ed, v),
        "AbC SS",
        "ß uppercases to SS (char::to_uppercase)"
    );
    assert_eq!(selected(&ed, v), ["AbC SS"]);
    press(&mut ed, "`");
    assert_eq!(text(&ed, v), "abc ss");
    press(&mut ed, "A-`");
    assert_eq!(text(&ed, v), "ABC SS");
    // Select mode ends.
    press(&mut ed, "v ~");
    assert_eq!(mode(&ed, v), ModeId::NORMAL);
    press(&mut ed, "v ` v A-`");
    covers(
        &ed,
        &[
            "normal ~",
            "normal `",
            "normal A-`",
            "select ~",
            "select `",
            "select A-`",
        ],
    );
}

#[test]
fn indent_and_unindent() {
    let (mut ed, v) = editor("a\n\n  b\n");
    press(&mut ed, "% >");
    // The file indents by 2 (DECISIONS 165: the detected style).
    assert_eq!(text(&ed, v), "  a\n\n    b\n", "blank lines untouched");
    press(&mut ed, "<");
    assert_eq!(text(&ed, v), "a\n\n  b\n");
    press(&mut ed, "<");
    assert_eq!(text(&ed, v), "a\n\nb\n", "at most the leading whitespace");
    press(&mut ed, "2 >");
    assert_eq!(text(&ed, v), "        a\n\n        b\n", "a count: levels");
    // A tab-indented document indents with a tab.
    let (mut ed2, v2) = editor("\tx\ny");
    press(&mut ed2, "% >");
    assert_eq!(text(&ed2, v2), "\t\tx\n\ty");
    press(&mut ed2, "<");
    assert_eq!(text(&ed2, v2), "\tx\ny");
    press(&mut ed2, "v > v <");
    assert_eq!(mode(&ed2, v2), ModeId::NORMAL);
    covers(&ed, &["normal >", "normal <"]);
    covers(&ed2, &["select >", "select <"]);
}

#[test]
fn indent_detects_only_line_leading_tabs_across_chunks() {
    // Within the 1000 lines detection reads (DECISIONS 165).
    for (last, unit) in [("\t界", "\t"), ("界\t", "    ")] {
        let src = format!(
            "x\r\n{}\t\r\n{}{last}",
            "a".repeat(100_000),
            "z\r\n".repeat(300)
        );
        let (mut ed, v) = editor(&src);
        press(&mut ed, ">");
        assert_eq!(text(&ed, v), format!("{unit}{src}"));
    }
}

#[test]
fn unindent_with_a_huge_count_removes_all_leading_whitespace() {
    let (mut ed, v) = editor("    \tx");
    ed.run_named(
        "unindent",
        &Context {
            count: std::num::NonZeroUsize::new(usize::MAX / 2 + 1),
            ..Context::default()
        },
    );
    assert_eq!(text(&ed, v), "x");
}

#[test]
fn a_huge_repeat_count_is_refused_not_allocated() {
    // `>`, `] space` and paste repeat their text `count` times: a count
    // past the cap leaves the text alone instead of aborting on the
    // allocation.
    let huge = Context {
        count: std::num::NonZeroUsize::new(usize::MAX / 2 + 1),
        ..Context::default()
    };
    for command in ["indent", "add-newline-below", "paste-after"] {
        let (mut ed, v) = editor("x\n");
        press(&mut ed, "y");
        ed.run_named(command, &huge);
        assert_eq!(text(&ed, v), "x\n", "{command}");
    }
}

#[test]
fn join_lines() {
    let (mut ed, v) = editor("a\n  b\nc");
    press(&mut ed, "J");
    assert_eq!(text(&ed, v), "a b\nc");
    // A-J selects the inserted spaces.
    let (mut ed2, v2) = editor("a\n  b\nc");
    press(&mut ed2, "% A-J");
    assert_eq!(text(&ed2, v2), "a b c");
    assert_eq!(ranges(&ed2, v2), [(1, 2), (3, 4)]);
    // A line of spaces joins without a space.
    let (mut ed3, v3) = editor("a\n   \nb");
    press(&mut ed3, "J");
    assert_eq!(text(&ed3, v3), "a\nb");
    // Comment lines: the joined line's token goes (Helix's rule).
    let mut ed4 = Editor::new(80, 24);
    ed4.register_language(
        crate::syntax::LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    let doc = ed4.open(Text::from("// a\n// b\n"), None);
    ed4.set_language(doc, Some("rust")).unwrap();
    let v4 = ed4.open_view(doc).unwrap();
    press(&mut ed4, "J");
    assert_eq!(text(&ed4, v4), "// a b\n");
    press(&mut ed3, "v J esc v A-J");
    covers(&ed, &["normal J"]);
    covers(&ed2, &["normal A-J"]);
    covers(&ed3, &["select J", "select A-J"]);
}

#[test]
fn join_overlapping_line_requests_once_with_comment_context() {
    // Separate byte selections request the same first newline. The second
    // selection extends into a different comment style; the third starts there.
    let src = "// ab\r\n// cd\r\n/// ef\r\n/// gh";
    for key in ["J", "A-J"] {
        let (mut ed, v) = editor(src);
        ed.register_language(
            crate::syntax::LanguageInfo {
                name: "rust".into(),
                extensions: vec!["rs".into()],
                first_lines: vec![],
            },
            Owner::BUILTIN,
        )
        .unwrap();
        let doc = ed.view(v).unwrap().doc;
        ed.set_language(doc, Some("rust")).unwrap();
        select(&mut ed, v, &[(0, 1), (17, 3), (18, 19)]);
        assert_eq!(ranges(&ed, v).len(), 3);
        press(&mut ed, key);
        assert_eq!(text(&ed, v), "// ab cd /// ef gh");
        if key == "A-J" {
            assert_eq!(ranges(&ed, v), [(5, 6), (8, 9), (15, 16)]);
        }
        press(&mut ed, "u");
        assert_eq!(text(&ed, v), src);
    }
}

/// `C-a`/`C-x` (class P): the selection's whole text as an integer.
#[test]
fn increment_and_decrement() {
    let (mut ed, v) = editor("x 9 y");
    select(&mut ed, v, &[(2, 3)]);
    press(&mut ed, "C-a");
    assert_eq!(text(&ed, v), "x 10 y");
    assert_eq!(ranges(&ed, v), [(2, 4)]);
    press(&mut ed, "5 C-x");
    assert_eq!(text(&ed, v), "x 5 y");
    let (mut ed2, v2) = editor("0x0f 0b11");
    select(&mut ed2, v2, &[(0, 4), (5, 9)]);
    press(&mut ed2, "C-a");
    assert_eq!(text(&ed2, v2), "0x10 0b100");
    // A date is left as it is (Helix also does dates: the part not built).
    let (mut ed3, v3) = editor("2024-01-31");
    press(&mut ed3, "%");
    press(&mut ed3, "C-a");
    assert_eq!(text(&ed3, v3), "2024-01-31");
    assert!(ed3.message().contains("integer"), "{}", ed3.message());
    // `"#` adds one more per selection.
    let (mut ed4, v4) = editor("1 1 1");
    select(&mut ed4, v4, &[(0, 1), (2, 3), (4, 5)]);
    press(&mut ed4, "\" # C-a");
    assert_eq!(text(&ed4, v4), "2 3 4");
    press(&mut ed4, "v C-a");
    assert_eq!(mode(&ed4, v4), ModeId::NORMAL);
    press(&mut ed4, "v C-x");
    covers(&ed, &["normal C-a", "normal C-x"]);
    covers(&ed4, &["select C-a", "select C-x"]);
}

#[test]
fn align_uses_display_width_at_reversed_heads_before_long_suffixes() {
    let tail = "x".repeat(4096);
    let source = format!("界={tail}\r\ne\u{301}={tail}");
    let (mut ed, v) = editor(&source);
    let second = source.rfind('=').unwrap();
    select(&mut ed, v, &[(4, 3), (second + 1, second)]);
    press(&mut ed, "&");
    assert_eq!(text(&ed, v), format!("界={tail}\r\ne\u{301} ={tail}"));
}

#[test]
fn align_trim_and_blank_lines() {
    let (mut ed, v) = editor("a=1\nbb=2");
    select(&mut ed, v, &[(1, 2), (6, 7)]);
    press(&mut ed, "&");
    assert_eq!(text(&ed, v), "a =1\nbb=2");
    press(&mut ed, "v &");
    let (mut ed2, v2) = editor("  ab  ");
    press(&mut ed2, "% _");
    assert_eq!(ranges(&ed2, v2), [(2, 4)]);
    press(&mut ed2, "v _");
    let (mut ed3, v3) = editor("ab\ncd");
    press(&mut ed3, "] space");
    assert_eq!(text(&ed3, v3), "ab\n\ncd");
    press(&mut ed3, "2 [ space");
    assert_eq!(text(&ed3, v3), "\n\nab\n\ncd");
    press(&mut ed3, "v ] space esc v [ space");
    covers(&ed, &["normal &", "select &"]);
    covers(&ed2, &["normal _", "select _"]);
    covers(
        &ed3,
        &[
            "normal ] space",
            "normal [ space",
            "select ] space",
            "select [ space",
        ],
    );
}

#[test]
fn insert_mode_deletes() {
    // C-w and A-backspace: back to where C-left goes.
    let (mut ed, v) = editor("foo bar");
    press(&mut ed, "A C-w");
    assert_eq!(text(&ed, v), "foo ");
    press(&mut ed, "A-backspace");
    assert_eq!(text(&ed, v), "");
    // A-d and A-del: on to where C-right goes.
    let (mut ed2, v2) = editor("foo bar baz");
    let (mut probe, pv) = editor("foo bar baz");
    press(&mut probe, "i C-right");
    let to = head(&probe, pv);
    press(&mut ed2, "i A-d");
    assert_eq!(text(&ed2, v2), &"foo bar baz"[to..]);
    press(&mut ed2, "A-del");
    assert!(text(&ed2, v2).len() < "foo bar baz".len() - to);
    // C-u: to the first non-blank, then the line start, then the line
    // before; C-k: to the line end, or the line ending itself.
    let (mut ed3, v3) = editor("x\n  foo bar");
    press(&mut ed3, "j A C-u");
    assert_eq!(text(&ed3, v3), "x\n  ");
    press(&mut ed3, "C-u");
    assert_eq!(text(&ed3, v3), "x\n");
    press(&mut ed3, "C-u");
    assert_eq!(text(&ed3, v3), "x");
    let (mut ed4, v4) = editor("foo bar\nz");
    press(&mut ed4, "i right right right right C-k");
    assert_eq!(text(&ed4, v4), "foo \nz");
    press(&mut ed4, "C-k");
    assert_eq!(text(&ed4, v4), "foo z");
    covers(&ed, &["normal A", "insert C-w", "insert A-backspace"]);
    covers(&ed2, &["insert A-d", "insert A-del"]);
    covers(&ed3, &["insert C-u"]);
    covers(&ed4, &["insert C-k", "insert right"]);
}

#[test]
fn insert_mode_emacs_movement_stays_in_insert_and_moves_by_grapheme() {
    let (mut ed, v) = editor("  e\u{301}x\r\nnext");
    press(&mut ed, "i C-e");
    assert_eq!(head(&ed, v), 6, "before CRLF");
    press(&mut ed, "C-b C-b");
    assert_eq!(head(&ed, v), 2, "back over the combining grapheme");
    press(&mut ed, "C-f");
    assert_eq!(head(&ed, v), 5);
    press(&mut ed, "C-a !");
    assert_eq!(mode(&ed, v), ModeId::INSERT);
    assert_eq!(text(&ed, v), "!  e\u{301}x\r\nnext");
    covers(
        &ed,
        &["insert C-a", "insert C-b", "insert C-e", "insert C-f"],
    );
}

#[test]
fn insert_mode_keys() {
    let (mut ed, v) = editor("ab");
    press(&mut ed, "A C-h");
    assert_eq!(text(&ed, v), "a");
    press(&mut ed, "S-backspace backspace x y left C-d");
    assert_eq!(text(&ed, v), "x");
    press(&mut ed, "left del z C-j w ret q S-tab tab");
    // Tab goes to the next indent stop in spaces (DECISIONS 165).
    assert_eq!(text(&ed, v), "z\nw\nq       ");
    // C-s: an undo checkpoint inside one insert session.
    press(&mut ed, "esc i 1 C-s");
    let at_checkpoint = text(&ed, v);
    press(&mut ed, "2 esc u");
    assert_eq!(text(&ed, v), at_checkpoint, "u stops at the checkpoint");
    // C-x asks for completion (no language server here: it says so).
    press(&mut ed, "i C-x");
    assert!(ed.message().contains("language server"), "{}", ed.message());
    press(&mut ed, "C-space esc");
    covers(
        &ed,
        &[
            "insert C-h",
            "insert S-backspace",
            "insert backspace",
            "insert left",
            "insert C-d",
            "insert del",
            "insert C-j",
            "insert ret",
            "insert S-tab",
            "insert tab",
            "insert esc",
            "insert C-s",
            "insert C-x",
            "insert C-space",
        ],
    );
}

#[test]
fn earlier_and_later() {
    let (mut ed, v) = editor("");
    for c in ["a", "b", "c"] {
        ed.set_selection(v, Selection::point(0)).unwrap();
        press(&mut ed, &format!("i {c} esc"));
    }
    assert_eq!(text(&ed, v), "abc".chars().rev().collect::<String>());
    press(&mut ed, "A-u");
    assert_eq!(text(&ed, v), "ba");
    press(&mut ed, "2 A-u");
    assert_eq!(text(&ed, v), "");
    press(&mut ed, "A-u");
    assert!(ed.message().contains("oldest"), "{}", ed.message());
    press(&mut ed, "3 A-U");
    assert_eq!(text(&ed, v), "cba");
    press(&mut ed, "A-U");
    assert!(ed.message().contains("newest"), "{}", ed.message());
    press(&mut ed, "v A-u esc v A-U");
    covers(
        &ed,
        &["normal A-u", "normal A-U", "select A-u", "select A-U"],
    );
}

/// The high-use bindings kept from before 11b (design §5, PLAN 11b):
/// each checked as selections in text and what `d` deletes afterwards.
#[test]
fn kept_bindings() {
    // x selects the line, again the next; d deletes them.
    let (mut ed, v) = editor("one\ntwo\nthree");
    press(&mut ed, "x");
    assert_eq!(selected(&ed, v), ["one\n"]);
    press(&mut ed, "x d");
    assert_eq!(text(&ed, v), "three");
    // u undoes, U redoes.
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "one\ntwo\nthree");
    press(&mut ed, "U u");
    // / searches from the selection's end (0..8 after the undo), n and N
    // go on, wrapping.
    press(&mut ed, "/ t ret");
    assert_eq!(ranges(&ed, v), [(8, 9)]);
    assert_eq!(selected(&ed, v), ["t"]);
    press(&mut ed, "n");
    assert_eq!(ranges(&ed, v), [(4, 5)]);
    press(&mut ed, "N");
    assert_eq!(ranges(&ed, v), [(8, 9)]);
    // s selects the regex inside the selection; d deletes those matches.
    press(&mut ed, "% s o ret");
    assert_eq!(selected(&ed, v), ["o", "o"]);
    // , keeps the primary; ; collapses it to its cursor.
    press(&mut ed, ",");
    assert_eq!(ranges(&ed, v).len(), 1);
    press(&mut ed, "x ;");
    assert_eq!(ranges(&ed, v).len(), 1);
    assert_eq!(selected(&ed, v), ["\n"], "the cursor's grapheme");
    press(&mut ed, "d");
    // c changes; y and p yank and paste.
    let (mut ed2, v2) = editor("ab cd");
    select(&mut ed2, v2, &[(0, 2)]);
    press(&mut ed2, "c X esc");
    assert_eq!(text(&ed2, v2), "X cd");
    select(&mut ed2, v2, &[(0, 1)]);
    press(&mut ed2, "y p");
    assert_eq!(text(&ed2, v2), "XX cd");
    covers(
        &ed,
        &[
            "normal x", "normal d", "normal u", "normal U", "normal /", "normal n", "normal N",
            "normal %", "normal s", "normal ,", "normal ;",
        ],
    );
    covers(&ed2, &["normal c", "normal y", "normal p"]);
}

/// The last kept bindings without a test: h and the arrows, ? (a search
/// backward), C-z (suspend), and select mode's d, c, / and ?.
#[test]
fn kept_motion_search_and_suspend_keys() {
    let (mut ed, v) = editor("abc abc");
    press(&mut ed, "right right left h");
    assert_eq!(ranges(&ed, v), [(0, 1)]);
    press(&mut ed, "? c ret");
    assert_eq!(ranges(&ed, v), [(6, 7)], "backward from the start: wraps");
    ed.take_requests();
    press(&mut ed, "C-z");
    assert!(ed.take_requests().contains(&Request::Suspend));
    press(&mut ed, "v C-z");
    assert!(ed.take_requests().contains(&Request::Suspend));
    press(&mut ed, "esc g g v / b ret");
    assert_eq!(mode(&ed, v), ModeId::EXTEND);
    press(&mut ed, "? a ret d");
    assert_eq!(
        mode(&ed, v),
        ModeId::NORMAL,
        "select-mode d ends select mode"
    );
    let before = text(&ed, v);
    assert_ne!(before, "abc abc");
    press(&mut ed, "v l c");
    assert_eq!(mode(&ed, v), ModeId::INSERT);
    covers(
        &ed,
        &[
            "normal right",
            "normal left",
            "normal h",
            "normal ?",
            "normal C-z",
        ],
    );
    covers(
        &ed,
        &[
            "select C-z",
            "select /",
            "select ?",
            "select d",
            "select l",
            "select c",
        ],
    );
}
