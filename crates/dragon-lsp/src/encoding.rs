//! LSP positions: a line and a character offset in the negotiated
//! encoding (UTF-8 bytes or UTF-16 code units), against Dragon's byte
//! offsets. Lines end as the protocol says (`\n`, `\r\n`, a lone `\r`).
//! Dragon's own lines end at `\n` only (DECISIONS 003), so a text that may
//! have a lone CR (`lone_cr`, [`dragon_core::lsp::has_lone_cr`]) has its
//! lines counted from the start; any other is converted per line, on the
//! LSP threads (the rope's UTF-16 metric stays off: DECISIONS 007).

use dragon_core::Text;

/// The position encoding a server chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
}

impl Encoding {
    /// The server's `positionEncoding` (absent: UTF-16, the protocol's
    /// default; unknown names too).
    pub fn from_name(name: Option<&str>) -> Encoding {
        match name {
            Some("utf-8") => Encoding::Utf8,
            _ => Encoding::Utf16,
        }
    }
}

/// Whether `at` falls between a CR and the LF after it in `text`: no LSP
/// position names it (a spec-following server ends the line before the
/// CR and clamps a character past it there).
pub(crate) fn inside_crlf(text: &Text, at: usize) -> bool {
    at > 0
        && at < text.byte_len()
        && text
            .byte_chunks(at - 1..at + 1)
            .flatten()
            .copied()
            .eq(*b"\r\n")
}

/// The position of byte `offset` (clamped to the text, moved back to a
/// char boundary). O(log n + the line's prefix) for UTF-16; O(offset)
/// with `lone_cr`.
pub fn to_position(text: &Text, offset: usize, enc: Encoding, lone_cr: bool) -> (u32, u32) {
    let mut offset = offset.min(text.byte_len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    if inside_crlf(text, offset) {
        offset -= 1;
    }
    let (line, start) = if lone_cr {
        dragon_core::lsp::lsp_line_start(text, offset)
    } else {
        let line = text.line_of_offset(offset).unwrap_or(0);
        (line, text.line_start(line).unwrap_or(0))
    };
    let character = match enc {
        Encoding::Utf8 => offset - start,
        Encoding::Utf16 => utf16_len(text, start..offset),
    };
    (sat(line), sat(character))
}

/// The byte offset of position (`line`, `character`). Past the last line:
/// the text's end; past the line's content: its end (before the
/// terminator); inside a character (a UTF-16 surrogate pair, a UTF-8
/// sequence): the start of that character. O(log n + the line); O(the
/// position's offset) with `lone_cr`.
pub fn from_position(
    text: &Text,
    line: u32,
    character: u32,
    enc: Encoding,
    lone_cr: bool,
) -> usize {
    // The one rule, shared with the editor's (definitions in files the
    // server did not have open).
    dragon_core::lsp::offset_of_position(text, line, character, enc == Encoding::Utf16, lone_cr)
}

fn str_utf16_len(s: &str) -> usize {
    if s.is_ascii() {
        return s.len();
    }
    let mut units = 0usize;
    for &b in s.as_bytes() {
        // Every non-continuation UTF-8 byte contributes 1 UTF-16 code unit;
        // 4-byte lead bytes (>= 0xF0) add a second surrogate unit.
        units += usize::from((b & 0xC0) != 0x80) + usize::from(b >= 0xF0);
    }
    units
}

fn utf16_len(text: &Text, range: std::ops::Range<usize>) -> usize {
    text.slice(range)
        .map(|s| s.chunks().map(str_utf16_len).sum())
        .unwrap_or(0)
}

fn sat(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`to_position`] of a text without a lone CR: both paths agree.
    fn to_pos(t: &Text, offset: usize, enc: Encoding) -> (u32, u32) {
        let fast = to_position(t, offset, enc, false);
        assert_eq!(to_position(t, offset, enc, true), fast, "{offset}");
        fast
    }

    fn from_pos(t: &Text, line: u32, character: u32, enc: Encoding) -> usize {
        let fast = from_position(t, line, character, enc, false);
        assert_eq!(from_position(t, line, character, enc, true), fast);
        fast
    }

    #[test]
    fn a_lone_cr_ends_a_line() {
        // Owner review 5: `foo\rbar`.
        let t = Text::from("foo\rbar\r\nz\r");
        assert!(dragon_core::lsp::has_lone_cr(&t));
        assert!(!dragon_core::lsp::has_lone_cr(&Text::from("a\r\nb\n")));
        for enc in [Encoding::Utf8, Encoding::Utf16] {
            assert_eq!(to_position(&t, 3, enc, true), (0, 3), "before the CR");
            assert_eq!(to_position(&t, 4, enc, true), (1, 0), "after it");
            // f0 o1 o2 CR3 b4 a5 r6 CR7 LF8 z9 CR10, 11 bytes.
            assert_eq!(to_position(&t, 7, enc, true), (1, 3), "before CRLF");
            assert_eq!(to_position(&t, 9, enc, true), (2, 0));
            assert_eq!(to_position(&t, 11, enc, true), (3, 0), "after a last CR");
            assert_eq!(from_position(&t, 1, 0, enc, true), 4);
            assert_eq!(from_position(&t, 0, 99, enc, true), 3, "the CR ends it");
            assert_eq!(from_position(&t, 1, 99, enc, true), 7);
            assert_eq!(from_position(&t, 3, 0, enc, true), 11);
            assert_eq!(from_position(&t, 4, 0, enc, true), 11, "past the end");
            for offset in [0, 3, 4, 7, 9, 10, 11] {
                let (l, c) = to_position(&t, offset, enc, true);
                assert_eq!(from_position(&t, l, c, enc, true), offset, "{offset}");
            }
        }
    }

    #[test]
    fn utf8_and_utf16_columns() {
        // "a😀b" : 😀 is 4 bytes, 2 UTF-16 units.
        let t = Text::from("x\na😀b\r\nend");
        assert_eq!(to_pos(&t, 0, Encoding::Utf16), (0, 0));
        assert_eq!(to_pos(&t, 2, Encoding::Utf16), (1, 0));
        assert_eq!(to_pos(&t, 7, Encoding::Utf16), (1, 3), "after the emoji");
        assert_eq!(to_pos(&t, 7, Encoding::Utf8), (1, 5));
        assert_eq!(
            to_pos(&t, 8, Encoding::Utf16),
            (1, 4),
            "line end before CRLF"
        );
        assert_eq!(to_pos(&t, 9, Encoding::Utf16), (1, 4), "between CR and LF");
        assert_eq!(to_pos(&t, 9, Encoding::Utf8), (1, 6), "between CR and LF");
        assert_eq!(to_pos(&t, 10, Encoding::Utf16), (2, 0));
        assert_eq!(to_pos(&t, 999, Encoding::Utf8), (2, 3), "clamped");
        assert_eq!(
            to_pos(&t, 4, Encoding::Utf8),
            (1, 1),
            "inside a char: its start"
        );
    }

    #[test]
    fn positions_back_to_bytes() {
        let t = Text::from("x\na😀b\r\nend");
        assert_eq!(from_pos(&t, 1, 3, Encoding::Utf16), 7);
        assert_eq!(from_pos(&t, 1, 5, Encoding::Utf8), 7);
        assert_eq!(from_pos(&t, 1, 2, Encoding::Utf16), 3, "inside the pair");
        assert_eq!(from_pos(&t, 1, 99, Encoding::Utf16), 8, "past the content");
        assert_eq!(
            from_pos(&t, 9, 0, Encoding::Utf16),
            t.byte_len(),
            "past the end"
        );
        for enc in [Encoding::Utf8, Encoding::Utf16] {
            for offset in [0, 1, 2, 3, 7, 8, 10, 13] {
                let (l, c) = to_pos(&t, offset, enc);
                assert_eq!(from_pos(&t, l, c, enc), offset, "{enc:?} {offset}");
            }
        }
    }

    #[test]
    fn encoding_names() {
        assert_eq!(Encoding::from_name(Some("utf-8")), Encoding::Utf8);
        assert_eq!(Encoding::from_name(Some("utf-16")), Encoding::Utf16);
        assert_eq!(Encoding::from_name(None), Encoding::Utf16);
        assert_eq!(Encoding::from_name(Some("utf-32")), Encoding::Utf16);
    }
}
