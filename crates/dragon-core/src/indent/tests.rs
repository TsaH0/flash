use super::*;

fn t(s: &str) -> Text {
    Text::from(s)
}

const TAB4: NonZeroU8 = NonZeroU8::new(4).unwrap();

#[test]
fn detects_spaces_tabs_and_nothing() {
    assert_eq!(
        detect(&t("fn a() {\n  x;\n  if y {\n    z;\n  }\n}\n")),
        Some(IndentStyle::Spaces(2))
    );
    assert_eq!(
        detect(&t("fn a() {\n    x;\n    if y {\n        z;\n    }\n}\n")),
        Some(IndentStyle::Spaces(4))
    );
    assert_eq!(
        detect(&t("func a() {\n\tx\n\tif y {\n\t\tz\n\t}\n}\n")),
        Some(IndentStyle::Tabs)
    );
    // Nothing indented, or nothing at all.
    assert_eq!(detect(&t("a\nb\nc\n")), None);
    assert_eq!(detect(&t("")), None);
    // As often 2 as 4: not confident.
    assert_eq!(detect(&t("a\n  b\nc\n    d\n")), None);
}

#[test]
fn detection_skips_blank_lines_and_reads_crlf() {
    let s = "a {\r\n\r\n   \r\n  b {\r\n    c\r\n  }\r\n}\r\n";
    assert_eq!(detect(&t(s)), Some(IndentStyle::Spaces(2)));
}

#[test]
fn detection_reads_lines_split_across_chunks() {
    // Long lines put line starts in later chunks.
    let long = "x".repeat(5000);
    let mut s = String::new();
    for _ in 0..20 {
        s.push_str(&format!("{long} {{\n   {long}\n}}\n"));
    }
    let text = t(&s);
    assert!(text.chunks().count() > 1);
    assert_eq!(detect(&text), Some(IndentStyle::Spaces(3)));
}

#[test]
fn detection_reads_only_the_first_thousand_lines() {
    let mut s = "a\n".repeat(1000);
    s.push_str("b {\n  c\n}\n");
    assert_eq!(detect(&t(&s)), None);
}

fn apply(s: &str, e: &HeadEdit) -> (String, usize) {
    let mut out = s[..e.from].to_owned();
    out.push_str(&e.insert);
    let head = out.len() - e.insert.len() + e.head_at;
    out.push_str(&s[e.to..]);
    (out, head)
}

/// `s` with `|` as the head, Enter pressed: the text and the head as `|`.
fn enter(s: &str, colon: bool, trim: bool) -> String {
    let head = s.find('|').unwrap();
    let plain = s.replace('|', "");
    let e = newline(&t(&plain), head, "\n", "    ", colon, trim).unwrap();
    let (mut out, head) = apply(&plain, &e);
    out.insert(head, '|');
    out
}

#[test]
fn enter_keeps_the_indent() {
    assert_eq!(enter("    a|\n", false, true), "    a\n    |\n");
    assert_eq!(enter("    a| b\n", false, true), "    a\n    |b\n");
    assert_eq!(enter("a|\n", false, true), "a\n|\n");
    assert_eq!(enter("\tx|", false, true), "\tx\n\t|");
}

#[test]
fn enter_after_an_opener_adds_a_level() {
    assert_eq!(enter("  if x {|\n", false, true), "  if x {\n      |\n");
    assert_eq!(enter("f(|\n", false, true), "f(\n    |\n");
    assert_eq!(enter("v = [ |\n", false, true), "v = [ \n    |\n");
    // `:` only where it opens a block (Python).
    assert_eq!(enter("if x:|\n", true, true), "if x:\n    |\n");
    assert_eq!(enter("a: b|\n", true, true), "a: b\n|\n");
    assert_eq!(enter("x = {a:|\n", false, true), "x = {a:\n|\n");
}

#[test]
fn enter_between_brackets_puts_the_closer_on_its_own_line() {
    assert_eq!(enter("  f() {|}\n", false, true), "  f() {\n      |\n  }\n");
    assert_eq!(enter("g(| )", false, true), "g(\n    |\n)");
    // A closer that is not the match stays after the head.
    assert_eq!(enter("g(|]", false, true), "g(\n    |]");
}

#[test]
fn enter_on_blanks_moves_them_down() {
    assert_eq!(enter("    |\n", false, true), "\n    |\n");
    assert_eq!(enter("  |  x\n", false, true), "\n  |  x\n");
    // Without trim (`o`), the line keeps its blanks.
    assert_eq!(enter("    |\n", false, false), "    \n    |\n");
}

#[test]
fn enter_keeps_blanks_after_text() {
    // So Enter then Backspace gives the line back.
    assert_eq!(enter("  a {   |\n", false, true), "  a {   \n      |\n");
    assert_eq!(enter("a |b\n", false, true), "a \n|b\n");
}

#[test]
fn open_above_follows_a_closer() {
    assert_eq!(above(&t("    x\n"), 0, "  "), "    ");
    assert_eq!(above(&t("a\n  }\n"), 2, "  "), "    ");
    assert_eq!(above(&t("\t)\n"), 0, "\t"), "\t\t");
}

fn close(s: &str, c: char) -> Option<String> {
    let head = s.find('|').unwrap();
    let plain = s.replace('|', "");
    let e = closer(&t(&plain), head, c, "    ").unwrap()?;
    let (mut out, head) = apply(&plain, &e);
    out.insert(head, '|');
    Some(out)
}

#[test]
fn a_typed_closer_takes_its_openers_indent() {
    assert_eq!(
        close("  if x {\n      y;\n      |\n", '}').unwrap(),
        "  if x {\n      y;\n  }|\n"
    );
    // Nested pairs between are skipped.
    assert_eq!(
        close("f(\n  g(a),\n      |", ')').unwrap(),
        "f(\n  g(a),\n)|"
    );
    // No opener: one level less, or none left.
    assert_eq!(close("        |", ']').unwrap(), "    ]|");
    assert_eq!(close("  |", ']').unwrap(), "]|");
    // Text before the head: no change.
    assert_eq!(close("  x|", '}'), None);
    assert_eq!(close("  |", 'x'), None);
}

#[test]
fn tab_goes_to_the_next_stop() {
    let s = IndentStyle::Spaces(4);
    assert_eq!(tab(&t(""), 0, s, TAB4).unwrap(), "    ");
    assert_eq!(tab(&t("ab"), 2, s, TAB4).unwrap(), "  ");
    assert_eq!(tab(&t("abcd"), 4, s, TAB4).unwrap(), "    ");
    assert_eq!(tab(&t("a"), 1, IndentStyle::Spaces(2), TAB4).unwrap(), " ");
    assert_eq!(tab(&t("ab"), 2, IndentStyle::Tabs, TAB4).unwrap(), "\t");
}

#[test]
fn backspace_in_spaces_goes_to_the_previous_stop() {
    let s = IndentStyle::Spaces(4);
    assert_eq!(backspace(&t("        "), 8, s), Some(4));
    assert_eq!(backspace(&t("      "), 6, s), Some(2));
    assert_eq!(backspace(&t("a\n  "), 4, s), Some(2));
    assert_eq!(backspace(&t("  x"), 3, s), None);
    assert_eq!(backspace(&t("x  "), 3, s), None);
    assert_eq!(backspace(&t("a\n"), 2, s), None);
    assert_eq!(backspace(&t("    "), 4, IndentStyle::Tabs), None);
}

#[test]
fn units_and_widths() {
    assert_eq!(IndentStyle::Spaces(2).unit(), "  ");
    assert_eq!(IndentStyle::Tabs.unit(), "\t");
    assert_eq!(IndentStyle::Tabs.width(TAB4), 4);
    assert_eq!(IndentStyle::fallback(TAB4), IndentStyle::Spaces(4));
}
