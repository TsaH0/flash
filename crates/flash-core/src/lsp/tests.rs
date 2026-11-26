//! Position conversion for one line (Stage 10.4).

use super::{CompletionItem, matching, offset_of_position};
use crate::Text;

/// [`offset_of_position`] of a text without a lone CR: both ways agree.
fn off(t: &Text, line: u32, character: u32, utf16: bool) -> usize {
    let fast = offset_of_position(t, line, character, utf16, false);
    assert_eq!(offset_of_position(t, line, character, utf16, true), fast);
    fast
}

#[test]
fn completion_prefix_spans_chunks_but_not_separators() {
    let source = format!("skip.{}\r\n!界_9", "é_a".repeat(3000));
    let t = Text::from(source.as_str());
    for at in [
        0,
        5,
        6,
        7,
        source.find('\r').unwrap(),
        source.len(),
        source.len() + 1,
    ] {
        let expected = source.get(..at).map_or(at, |s| {
            s.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_')
                .len()
        });
        assert_eq!(super::word_start(&t, at), expected, "offset {at}");
    }
}

#[test]
fn utf16_positions_count_astral_chars_as_two_units() {
    let t = Text::from("x\n😀ab\r\nz");
    // Line 1 starts at byte 2; 😀 is 4 bytes and 2 UTF-16 units.
    assert_eq!(off(&t, 1, 0, true), 2);
    assert_eq!(off(&t, 1, 2, true), 6);
    assert_eq!(off(&t, 1, 3, true), 7);
    // Inside the surrogate pair: the char's start.
    assert_eq!(off(&t, 1, 1, true), 2);
    // Past the content: before CRLF.
    assert_eq!(off(&t, 1, 99, true), 8);
    assert_eq!(off(&t, 2, 1, true), 11);
}

#[test]
fn utf8_positions_are_bytes_rounded_down_to_a_char() {
    let t = Text::from("é😀\n");
    assert_eq!(off(&t, 0, 2, false), 2);
    assert_eq!(off(&t, 0, 3, false), 2, "inside 😀");
    assert_eq!(off(&t, 0, 6, false), 6);
    assert_eq!(off(&t, 0, 7, false), 6, "line end");
}

#[test]
fn a_line_past_the_last_is_the_end_of_the_text() {
    let t = Text::from("ab\n");
    assert_eq!(off(&t, 1, 0, true), 3, "the empty last line");
    assert_eq!(off(&t, 5, 0, true), 3);
    assert_eq!(off(&Text::from(""), 0, 4, true), 0);
}

fn item(label: &str) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        filter: label.into(),
        insert: label.into(),
        replace: None,
        additional: vec![],
    }
}

/// Review follow-up (Stage 10): servers send every candidate in scope
/// (rust-analyzer does) and leave filtering to the client. The items kept
/// match the word before the cursor: exact-case prefix first, then any
/// case, then the word's letters in order, each group in the server's
/// order; the filter text is matched, not the label.
#[test]
fn matching_ranks_prefix_then_any_case_then_letters_in_order() {
    let mut filtered = item("FilteredAs");
    filtered.filter = "matchbox".into();
    let items = vec![
        item("self::"),
        item("my_attach"),
        item("MATCHES"),
        item("match"),
        item("x"),
        filtered,
        item("matches!"),
    ];
    let labels = |items: Vec<CompletionItem>| -> Vec<String> {
        items.into_iter().map(|i| i.label).collect()
    };
    assert_eq!(
        labels(matching(items.clone(), "matc")),
        ["match", "FilteredAs", "matches!", "MATCHES", "my_attach"]
    );
    assert_eq!(labels(matching(items.clone(), "")).len(), items.len());
    assert!(matching(items, "matcz").is_empty());
}
