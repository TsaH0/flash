//! Insert mode's indentation through the keys (owner request 2026-11-30,
//! DECISIONS 165): Enter, `o`/`O`, `x c`, Tab, Backspace, typed closers,
//! `>`/`<` with the detected style, and `auto-indent = false`.

use super::test_keys::press;
use super::*;
use crate::syntax::LanguageInfo;

fn editor(s: &str, path: Option<&str>) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    for (name, ext) in [("rust", "rs"), ("cpp", "cpp"), ("python", "py")] {
        ed.register_language(
            LanguageInfo {
                name: name.into(),
                extensions: vec![ext.into()],
                first_lines: vec![],
            },
            Owner::BUILTIN,
        )
        .unwrap();
    }
    let doc = ed.open(Text::from(s), path.map(Into::into));
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

/// The text with `|` at the primary head.
fn shown(ed: &Editor, v: ViewId) -> String {
    let mut t = ed.view_document(v).unwrap().1.text().to_string();
    t.insert(ed.selection(v).unwrap().primary().head(), '|');
    t
}

/// `s` (with `|` as a cursor), then `keys`: the text with `|` as the head.
fn typed(s: &str, path: Option<&str>, config: &str, keys: &str) -> String {
    let head = s.find('|').unwrap();
    let (mut ed, v) = editor(&s.replace('|', ""), path);
    if !config.is_empty() {
        ed.load_config("test", Some(config));
    }
    ed.set_selection(v, Selection::point(head)).unwrap();
    press(&mut ed, keys);
    shown(&ed, v)
}

const PAIRS: &str = "[options]\nauto-pairs = true\n";

#[test]
fn enter_keeps_the_indent_and_opens_a_block() {
    let s = "fn f() {|\n}\n";
    assert_eq!(
        typed(s, Some("a.rs"), "", "i ret x ret"),
        "fn f() {\n    x\n    |\n}\n"
    );
    // The file's own two-space indent wins over tab-width 4.
    let s = "int main() {\n  int a;\n  if (a) {|\n  }\n}\n";
    assert_eq!(
        typed(s, Some("a.cpp"), "", "i ret"),
        "int main() {\n  int a;\n  if (a) {\n    |\n  }\n}\n"
    );
}

#[test]
fn enter_between_paired_braces_and_a_typed_closer() {
    // Auto-pairs: `{` `}` then Enter puts `}` on its own line (the one
    // indented line says the file indents by 2).
    assert_eq!(
        typed("  if (x) |", Some("a.cpp"), PAIRS, "i { ret"),
        "  if (x) {\n    |\n  }"
    );
    // Typing the closer on a blank line takes its opener's indent.
    assert_eq!(
        typed("  if (x) {|", Some("a.cpp"), "", "i ret y ; ret }"),
        "  if (x) {\n    y;\n  }|"
    );
    // With pairs, a closer before the same closer moves over it.
    assert_eq!(typed("(|)", None, PAIRS, "i )"), "()|");
}

#[test]
fn python_opens_a_block_after_a_colon() {
    assert_eq!(
        typed("def f():|", Some("a.py"), "", "i ret"),
        "def f():\n    |"
    );
    assert_eq!(typed("a = {1:|", Some("a.rs"), "", "i ret"), "a = {1:\n|");
}

#[test]
fn open_below_and_above_are_indented() {
    let s = "fn f() {\n    a|;\n}\n";
    assert_eq!(typed(s, None, "", "o"), "fn f() {\n    a;\n    |\n}\n");
    assert_eq!(typed(s, None, "", "O"), "fn f() {\n    |\n    a;\n}\n");
    // `o` after an opener, `O` on a closer: one level in.
    let s = "fn f() {|\n}\n";
    assert_eq!(typed(s, None, "", "o"), "fn f() {\n    |\n}\n");
    let s = "fn f() {\n}|\n";
    assert_eq!(typed(s, None, "", "O"), "fn f() {\n    |\n}\n");
}

#[test]
fn changing_whole_lines_keeps_the_first_lines_indent() {
    let s = "fn f() {\n    let |a = 1;\n}\n";
    assert_eq!(typed(s, None, "", "x c"), "fn f() {\n    |\n}\n");
    assert_eq!(typed(s, None, "", "x c b ;"), "fn f() {\n    b;|\n}\n");
    // Two lines at once: the first one's indent.
    let s = "{\n\t|a\n\t\tb\n}\n";
    assert_eq!(typed(s, None, "", "x x c"), "{\n\t|\n}\n");
    // One undo step undoes the change.
    let (mut ed, v) = editor("  a\n", None);
    press(&mut ed, "x c b esc u");
    assert_eq!(ed.view_document(v).unwrap().1.text().to_string(), "  a\n");
}

#[test]
fn tab_and_backspace_go_by_indent_stops() {
    assert_eq!(typed("|", None, "", "i tab"), "    |");
    assert_eq!(typed("ab|", None, "", "i tab"), "ab  |");
    assert_eq!(typed("      |", None, "", "i backspace"), "    |");
    assert_eq!(typed("    |", None, "", "i backspace"), "|");
    // Not in an indent: one char.
    assert_eq!(typed("  x  |", None, "", "i backspace"), "  x |");
    // A tab-indented file gets tabs.
    assert_eq!(typed("a {\n\tb\n|", None, "", "i tab"), "a {\n\tb\n\t|");
    // A file indented by 2: Tab is two spaces.
    let s = "a {\n  b\n  c {\n    d\n  }\n}\n|";
    assert!(typed(s, None, "", "i tab").ends_with("\n  |"));
}

#[test]
fn shift_keys_use_the_detected_style() {
    let s = "a {\n  b\n  c {\n    d\n  }\n}\n|e\n";
    assert!(
        typed(s, None, "", ">").ends_with("}\n  e|\n"),
        "{}",
        typed(s, None, "", ">")
    );
    let s = "a {\n  b\n  c {\n    d\n  }\n}\n    |e\n";
    assert!(
        typed(s, None, "", "<").ends_with("}\n  e|\n"),
        "{}",
        typed(s, None, "", "<")
    );
}

#[test]
fn with_auto_indent_off_the_keys_are_plain() {
    let off = "[options]\nauto-indent = false\n";
    assert_eq!(typed("    a {|", None, off, "i ret"), "    a {\n|");
    assert_eq!(typed("|", None, off, "i tab"), "\t|");
    assert_eq!(typed("    |", None, off, "i backspace"), "   |");
    assert_eq!(typed("    |", None, off, "i }"), "    }|");
    assert_eq!(typed("    a|\n", None, off, "o"), "    a\n|\n");
    assert_eq!(typed("    a|\n", None, off, "x c"), "|\n");
}

#[test]
fn every_cursor_is_indented() {
    let (mut ed, v) = editor("    a {\n    b {\n", None);
    let sel = Selection::new([Range::point(7), Range::point(15)], 0).unwrap();
    ed.set_selection(v, sel).unwrap();
    press(&mut ed, "i ret");
    assert_eq!(
        ed.view_document(v).unwrap().1.text().to_string(),
        "    a {\n        \n    b {\n        \n"
    );
}

#[test]
fn indent_style_follows_the_text_and_tab_width() {
    let (mut ed, v) = editor("x\n", None);
    assert_eq!(
        ed.indent_style(v),
        Some(crate::indent::IndentStyle::Spaces(4))
    );
    ed.set_tab_width(std::num::NonZeroU8::new(2).unwrap());
    assert_eq!(
        ed.indent_style(v),
        Some(crate::indent::IndentStyle::Spaces(2))
    );
    let (ed, v) = editor("a\n\tb\n", None);
    assert_eq!(ed.indent_style(v), Some(crate::indent::IndentStyle::Tabs));
}
