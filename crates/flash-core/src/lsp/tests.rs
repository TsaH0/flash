//! Position conversion for one line (Stage 10.4).

use super::offset_of_position;
use crate::Text;

#[test]
fn utf16_positions_count_astral_chars_as_two_units() {
    let t = Text::from("x\n😀ab\r\nz");
    // Line 1 starts at byte 2; 😀 is 4 bytes and 2 UTF-16 units.
    assert_eq!(offset_of_position(&t, 1, 0, true), 2);
    assert_eq!(offset_of_position(&t, 1, 2, true), 6);
    assert_eq!(offset_of_position(&t, 1, 3, true), 7);
    // Inside the surrogate pair: the char's start.
    assert_eq!(offset_of_position(&t, 1, 1, true), 2);
    // Past the content: before CRLF.
    assert_eq!(offset_of_position(&t, 1, 99, true), 8);
    assert_eq!(offset_of_position(&t, 2, 1, true), 11);
}

#[test]
fn utf8_positions_are_bytes_rounded_down_to_a_char() {
    let t = Text::from("é😀\n");
    assert_eq!(offset_of_position(&t, 0, 2, false), 2);
    assert_eq!(offset_of_position(&t, 0, 3, false), 2, "inside 😀");
    assert_eq!(offset_of_position(&t, 0, 6, false), 6);
    assert_eq!(offset_of_position(&t, 0, 7, false), 6, "line end");
}

#[test]
fn a_line_past_the_last_is_the_end_of_the_text() {
    let t = Text::from("ab\n");
    assert_eq!(offset_of_position(&t, 1, 0, true), 3, "the empty last line");
    assert_eq!(offset_of_position(&t, 5, 0, true), 3);
    assert_eq!(offset_of_position(&Text::from(""), 0, 4, true), 0);
}
