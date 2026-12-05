//! Stage 11b-2 T5: comment toggles (`C-c`, `space c`, `space A-c`), as
//! Helix 25.07.1's `toggle_line_comments` (`core-comment.rs.txt:40-120`).

use super::test_keys::{covers, press};
use super::*;
use crate::syntax::LanguageInfo;
use crate::{Range, Selection};

/// An editor with Dragon's bundled languages registered (as the app does).
fn editor(s: &str, path: Option<&str>) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    for (name, ext) in [
        ("rust", "rs"),
        ("c", "c"),
        ("python", "py"),
        ("toml", "toml"),
        ("json", "json"),
    ] {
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

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

/// `keys` over the whole of `s` (a Rust document).
fn toggled(s: &str, keys: &str) -> String {
    let (mut ed, v) = editor(s, Some("a.rs"));
    press(&mut ed, &format!("% {keys}"));
    text(&ed, v)
}

#[test]
fn comments_go_at_the_smallest_indent_and_blank_lines_stay() {
    let s = "  a\n    b\n\n  c\n";
    assert_eq!(toggled(s, "C-c"), "  // a\n  //   b\n\n  // c\n");
    // Toggled back.
    assert_eq!(toggled("  // a\n  //   b\n\n  // c\n", "C-c"), s);
    // One line not commented: every line gets the token.
    assert_eq!(toggled("// a\nb\n", "C-c"), "// // a\n// b\n");
    // Whitespace-only lines are blank.
    assert_eq!(toggled("a\n   \nb", "C-c"), "// a\n   \n// b");
}

#[test]
fn uncommenting_removes_each_lines_own_token() {
    // Helix removes at the smallest indent, cutting the deeper line's
    // indent; Dragon removes each line's token where it is (DECISIONS 083).
    assert_eq!(toggled("  // a\n    // b\n", "C-c"), "  a\n    b\n");
}

#[test]
fn the_margin_is_kept_only_if_every_line_has_it() {
    assert_eq!(toggled("//a\n// b\n", "C-c"), "a\n b\n");
    assert_eq!(toggled("// a\n// b\n", "C-c"), "a\nb\n");
}

#[test]
fn ranges_on_one_line_count_once_and_crlf_is_kept() {
    let (mut ed, v) = editor("aa bb\ncc\n", Some("a.rs"));
    let sel = Selection::new(vec![Range::new(0, 1), Range::new(3, 4)], 0).unwrap();
    ed.set_selection(v, sel).unwrap();
    press(&mut ed, "C-c");
    assert_eq!(text(&ed, v), "// aa bb\ncc\n");
    assert_eq!(
        toggled("a\r\n\r\nb\r\n", "C-c"),
        "// a\r\n\r\n// b\r\n",
        "CRLF lines"
    );
    assert_eq!(toggled("// a\r\n// b\r\n", "C-c"), "a\r\nb\r\n");
}

#[test]
fn each_language_has_its_token_and_config_overrides_it() {
    let (mut ed, v) = editor("a\n", Some("a.py"));
    press(&mut ed, "C-c");
    assert_eq!(text(&ed, v), "# a\n");
    let (mut ed, v) = editor("a = 1\n", Some("a.toml"));
    press(&mut ed, "space m");
    assert_eq!(text(&ed, v), "# a = 1\n");
    let (mut ed, v) = editor("a\n", Some("a.c"));
    press(&mut ed, "space A-c");
    assert_eq!(text(&ed, v), "// a\n");
    // A user token; the default language servers stay.
    let (mut ed, v) = editor("a\n", Some("a.rs"));
    ed.load_config("test", Some("[languages.rust]\ncomment-token = \"--\"\n"));
    assert!(ed.config_errors().is_empty(), "{:?}", ed.config_errors());
    let doc = ed.view(v).unwrap().doc();
    assert_eq!(ed.comment_token(doc), Some("--"));
    let servers: Vec<String> = ed
        .lsp_servers_for("rust")
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(servers, ["rust-analyzer"]);
    press(&mut ed, "C-c");
    assert_eq!(text(&ed, v), "-- a\n");
    // Not a string: an error naming the entry.
    ed.load_config("test", Some("[languages.rust]\ncomment-token = 3\n"));
    let errors: Vec<String> = ed.config_errors().iter().map(|e| e.to_string()).collect();
    assert!(
        errors.iter().any(|e| e.contains("languages.rust")),
        "{errors:?}"
    );
}

#[test]
fn no_token_says_so_and_changes_nothing() {
    let (mut ed, v) = editor("{}\n", Some("a.json"));
    press(&mut ed, "C-c");
    assert_eq!(text(&ed, v), "{}\n");
    assert_eq!(ed.message(), "no comment token for json");
    let (mut ed, v) = editor("a\n", None);
    press(&mut ed, "C-c");
    assert_eq!(text(&ed, v), "a\n");
    assert_eq!(ed.message(), "no comment token for this document");
}

#[test]
fn select_mode_ends_and_one_undo_restores() {
    let (mut ed, v) = editor("a\nb\n", Some("a.rs"));
    press(&mut ed, "v j C-c");
    assert_eq!(text(&ed, v), "// a\n// b\n");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "a\nb\n");
    press(&mut ed, "v space m");
    press(&mut ed, "v space A-c");
    assert_eq!(text(&ed, v), "a\nb\n", "toggled on, then off");
    press(&mut ed, "C-c space m space A-c");
    assert_eq!(
        text(&ed, v),
        "// a\n// b\n",
        "three toggles; the selection still spans both lines"
    );
    covers(
        &ed,
        &[
            "normal C-c",
            "normal space m",
            "normal space A-c",
            "select C-c",
            "select space m",
            "select space A-c",
        ],
    );
}

/// `J` drops a repeated configured token too, beside the built-in ones.
#[test]
fn join_uses_a_configured_token() {
    let (mut ed, v) = editor("-- a\n-- b\n", Some("a.toml"));
    press(&mut ed, "% J");
    assert_eq!(text(&ed, v), "-- a -- b\n", "-- is not a TOML token");
    let (mut ed, v) = editor("-- a\n-- b\n", Some("a.toml"));
    ed.load_config("test", Some("[languages.toml]\ncomment-token = \"--\"\n"));
    press(&mut ed, "% J");
    assert_eq!(text(&ed, v), "-- a b\n");
}

/// Implementer review: a line starting with a multi-byte char shorter
/// than the token's bytes from a boundary (`日` is 3 bytes, `//` is 2)
/// sliced inside the char and panicked.
#[test]
fn review_a_line_of_wide_chars_is_commented_without_a_panic() {
    assert_eq!(toggled("日本\n", "C-c"), "// 日本\n");
    assert_eq!(toggled("// 日本\n", "C-c"), "日本\n");
    assert_eq!(toggled("  é\n", "C-c"), "  // é\n");
}

/// Review of `8fb3eda` (Low): `comment-token = ' //'` was accepted, but a
/// token is matched at the first non-blank, so `C-c C-c` added it twice.
/// A token with blanks at either end is a config error; the toggle round
/// trips with every token the config accepts.
#[test]
fn review_a_token_with_edge_blanks_is_refused() {
    for token in [" //", "// ", "\t#"] {
        let (mut ed, _) = editor("x\n", Some("a.rs"));
        ed.load_config(
            "test",
            Some(&format!("[languages.rust]\ncomment-token = {token:?}\n")),
        );
        let errors: Vec<String> = ed.config_errors().iter().map(|e| e.to_string()).collect();
        assert!(
            errors
                .iter()
                .any(|e| e.contains("languages.rust.comment-token")),
            "{token:?}: {errors:?}"
        );
        let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
        assert_eq!(ed.comment_token(doc), Some("//"), "the default stays");
    }
    for token in ["--", "REM", "/ /", "%"] {
        let (mut ed, v) = editor("x\n", Some("a.rs"));
        ed.load_config(
            "test",
            Some(&format!("[languages.rust]\ncomment-token = {token:?}\n")),
        );
        assert!(ed.config_errors().is_empty(), "{token:?}");
        press(&mut ed, "C-c C-c");
        assert_eq!(text(&ed, v), "x\n", "{token:?} round trips");
    }
}

/// Review of `411cae1` (Low): `comment-token = "//\n//"` was accepted; a
/// line token cannot hold a line break (toggling twice added lines). No
/// control characters at all.
#[test]
fn review_a_token_with_a_line_break_is_refused() {
    for token in ["//\n//", "a\rb", "#\tx"] {
        let (mut ed, _) = editor("x\n", Some("a.rs"));
        ed.load_config(
            "test",
            Some(&format!("[languages.rust]\ncomment-token = {token:?}\n")),
        );
        assert!(
            ed.config_errors()
                .iter()
                .any(|e| e.entry == "languages.rust.comment-token"),
            "{token:?}"
        );
    }
}
