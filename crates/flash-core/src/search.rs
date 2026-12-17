//! Regular expressions over the rope, without copying it (`regex-cursor`).
//!
//! A [`Matcher`] runs over the chunks of a range of a [`Text`]; matches are
//! absolute byte ranges. Chunks never split a code point, so every regex
//! feature works (Unicode classes, word boundaries). Matching is linear in
//! the searched bytes (the `regex` engines' guarantee), whatever the
//! pattern.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use regex_cursor::engines::meta::Regex;
use regex_cursor::{Cursor, Input};

use crate::text::{Text, TextError};

/// A compiled pattern. Groups named `start` and `end` in it say where what
/// it finds starts and ends, when that is not the whole match.
#[derive(Debug, Clone)]
pub struct Matcher {
    regex: Regex,
    pattern: Arc<str>,
    /// The numbers of the groups `start` and `end`.
    start: Option<usize>,
    end: Option<usize>,
}

/// `pattern` made case-insensitive unless it holds an uppercase letter
/// of its own (Helix's `search.smart_case`, as grep's `case_smart`): the
/// letters of escapes (`\W`, `\p{Lu}`, `\x{41}`) do not count.
pub fn smart_case(pattern: &str) -> String {
    let mut chars = pattern.chars();
    let mut upper = false;
    while let Some(c) = chars.next() {
        if c == '\\' {
            // The escape's letter, and a braced argument after it.
            if let Some(e) = chars.next()
                && matches!(e, 'p' | 'P' | 'x' | 'u' | 'U')
                && chars.clone().next() == Some('{')
            {
                for c in chars.by_ref() {
                    if c == '}' {
                        break;
                    }
                }
            }
            continue;
        }
        upper |= c.is_uppercase();
    }
    if upper {
        pattern.to_owned()
    } else {
        format!("(?i){pattern}")
    }
}

/// A global search's pattern: [`smart_case`], with `^` and `$` at line
/// starts and ends (a line break being LF or CRLF), as Helix's grep sees
/// one line at a time. The buffer's own search (`/`) is unchanged.
pub fn line_pattern(query: &str) -> String {
    format!("(?mR){}", smart_case(query))
}

/// The pattern did not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternError(pub String);

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bad pattern: {}", self.0)
    }
}

impl std::error::Error for PatternError {}

impl Matcher {
    pub fn new(pattern: &str) -> Result<Matcher, PatternError> {
        Regex::new(pattern)
            .map(|regex| {
                let group = |name| {
                    regex
                        .group_info()
                        .to_index(regex_cursor::regex_automata::PatternID::ZERO, name)
                };
                let (start, end) = (group("start"), group("end"));
                Matcher {
                    regex,
                    pattern: pattern.into(),
                    start,
                    end,
                }
            })
            .map_err(|e| PatternError(e.to_string()))
    }

    /// The next match in `input`, and the part of it to show.
    fn next_match<C: Cursor>(&self, input: Input<C>) -> Option<(Range<usize>, Range<usize>)> {
        if self.start.is_none() && self.end.is_none() {
            return self.regex.find(input).map(|m| (m.range(), m.range()));
        }
        let mut caps = self.regex.create_captures();
        self.regex.search_captures(input, &mut caps);
        let whole = caps.get_match()?.range();
        let at = |group: Option<usize>| group.and_then(|g| caps.get_group(g)).map(|g| g.start);
        let start = at(self.start).unwrap_or(whole.start);
        let end = at(self.end).unwrap_or(whole.end).max(start);
        Some((whole, start..end))
    }

    /// A matcher for `regex`, standing for the pattern `typed` in another
    /// syntax: [`pattern`](Self::pattern) gives `typed` back.
    pub fn translated(typed: &str, regex: &str) -> Result<Matcher, PatternError> {
        Matcher::new(regex).map(|m| Matcher {
            pattern: typed.into(),
            ..m
        })
    }

    /// The matches starting in `range`, in order, at most `limit`, each
    /// with its groups (the first is the match; a group that took no part
    /// is `None`). The whole text is context for `^`, `$` and `\b`; a match
    /// ends by `range.end`. Empty matches count, once per position.
    pub fn captures_in(
        &self,
        text: &Text,
        range: Range<usize>,
        limit: usize,
    ) -> Result<Vec<Vec<Option<Range<usize>>>>, TextError> {
        text.check_range(&range)?;
        let mut found = Vec::new();
        let mut caps = self.regex.create_captures();
        let mut pos = range.start;
        while found.len() < limit && pos <= range.end {
            let Some(cursor) = TextCursor::at(text, pos) else {
                break;
            };
            let mut input = Input::new(cursor);
            input.set_range(pos..range.end);
            self.regex.search_captures(input, &mut caps);
            let Some(m) = caps.get_match() else {
                break;
            };
            let span = m.range();
            found.push(
                (0..caps.group_len())
                    .map(|i| caps.get_group(i).map(|g| g.start..g.end))
                    .collect(),
            );
            pos = if span.is_empty() {
                if span.end >= range.end {
                    break;
                }
                span.end + char_len(text, span.end)
            } else {
                span.end
            };
        }
        Ok(found)
    }

    /// The pattern it was compiled from.
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// The non-empty matches starting inside `window`, in order, as
    /// [`each_from`](Self::each_from) from `window.start` finds them: the
    /// regex sees the whole text as context (anchors and word boundaries
    /// at the window's edges are those of the text). It reads at most
    /// `overrun` bytes past the window, so a match running further is cut
    /// short there. O(window + overrun) bytes, whatever the text's length.
    /// An inverted or invalid window is an error.
    pub fn find_window(
        &self,
        text: &Text,
        window: Range<usize>,
        overrun: usize,
    ) -> Result<Vec<Range<usize>>, TextError> {
        text.check_range(&window)?;
        let total = text.byte_len();
        let end = text.floor_char_boundary(window.end.saturating_add(overrun).min(total));
        let mut found = Vec::new();
        let mut pos = window.start;
        while pos < window.end {
            let Some(cursor) = TextCursor::at(text, pos) else {
                break;
            };
            let mut input = Input::new(cursor);
            input.set_range(pos..end);
            let Some((m, shown)) = self.next_match(input) else {
                break;
            };
            if m.start >= window.end {
                break;
            }
            if m.start < m.end {
                found.push(shown);
                pos = m.end;
            } else if m.end < total {
                pos = m.end + char_len(text, m.end);
            } else {
                break;
            }
        }
        Ok(found)
    }

    /// Every non-overlapping match inside `range` of `text`, in order,
    /// leftmost-first. Empty matches are left out.
    pub fn find_in(
        &self,
        text: &Text,
        range: Range<usize>,
    ) -> Result<Vec<Range<usize>>, TextError> {
        let base = range.start;
        let slice = text.slice(range)?;
        let chunks: Vec<&str> = slice.chunks().collect();
        Ok(self.find_in_chunks(&chunks, base))
    }

    /// The matches in the concatenation of `chunks` (each non-empty,
    /// each whole code points), offset by `base`.
    ///
    /// Not `find_iter`: regex-cursor 0.1.5's literal strategy (a pattern
    /// that is an alternation of literals, such as `é|e\u{301}`) reads
    /// ahead into the next chunk to confirm a match and never moves the
    /// cursor back, so `find_iter`'s next search starts in that chunk and
    /// misses a match beginning before it. Each search here starts from a
    /// fresh cursor on the chunk holding its start (O(log chunks)).
    /// Iteration follows `find_iter`: after a non-empty match the next
    /// search starts at its end; after an empty one, at the next char.
    fn find_in_chunks(&self, chunks: &[&str], base: usize) -> Vec<Range<usize>> {
        let mut starts = Vec::with_capacity(chunks.len());
        let mut total = 0;
        for c in chunks {
            starts.push(total);
            total += c.len();
        }
        let mut found = Vec::new();
        let mut pos = 0;
        // No non-empty match can start at the end.
        while pos < total {
            let index = starts.partition_point(|&s| s <= pos) - 1;
            let cursor = Chunks {
                chunks,
                index,
                offset: starts[index],
                total,
            };
            let mut input = Input::new(cursor);
            input.set_start(pos);
            let Some((m, shown)) = self.next_match(input) else {
                break;
            };
            if m.start < m.end {
                found.push(base + shown.start..base + shown.end);
                pos = m.end;
            } else if m.end < total {
                pos = m.end + char_len_at(chunks, &starts, m.end);
            } else {
                break;
            }
        }
        found
    }

    /// Calls `f` with each non-empty match starting at or after `from`, in
    /// order, until it returns `false`. The regex sees the whole text
    /// (look-behind before `from` works). Iterates as
    /// [`find_in`](Self::find_in) does. O(bytes searched), no allocation
    /// beyond the regex's cache.
    pub fn each_from(
        &self,
        text: &Text,
        from: usize,
        mut f: impl FnMut(Range<usize>) -> bool,
    ) -> Result<(), TextError> {
        text.check_offset(from)?;
        let total = text.byte_len();
        let mut pos = from;
        while pos < total {
            let Some(cursor) = TextCursor::at(text, pos) else {
                break;
            };
            let mut input = Input::new(cursor);
            input.set_start(pos);
            let Some((m, shown)) = self.next_match(input) else {
                break;
            };
            if m.start < m.end {
                if !f(shown) {
                    break;
                }
                pos = m.end;
            } else if m.end < total {
                pos = m.end + char_len(text, m.end);
            } else {
                break;
            }
        }
        Ok(())
    }

    /// The lines of `text` holding a match (for global search), in order,
    /// each once: its number and its byte range without the terminator. At
    /// most `limit`. A match may be empty (`^$` finds a blank line), but
    /// the empty line after a final line break is not a line of the file; a
    /// match across a line break counts on the line it starts on. The text
    /// is searched in windows of at most 1,024 lines and 256 KiB (a long
    /// line is split), each read up to 4 KiB further so a match crossing
    /// into the next is found; `stop` is asked between windows, and once it
    /// says so the lines found so far are returned. After a line's first
    /// match the search goes on from the next line.
    pub fn matching_lines(
        &self,
        text: &Text,
        limit: usize,
        stop: &mut dyn FnMut() -> bool,
    ) -> Vec<(usize, Range<usize>)> {
        const WINDOW_LINES: usize = 1_024;
        const WINDOW_BYTES: usize = 256 << 10;
        const OVERRUN: usize = 4_096;
        let total = text.byte_len();
        let mut found = Vec::new();
        if total == 0 {
            return found;
        }
        let count = text.line_count();
        let last = match text.line_range(count - 1) {
            Ok(r) if r.is_empty() && count > 1 => count - 2,
            _ => count - 1,
        };
        let mut from = 0;
        let mut first = true;
        while from < total && found.len() < limit {
            if !first && stop() {
                break;
            }
            first = false;
            let Ok(line) = text.line_of_offset(from) else {
                break;
            };
            let line_cap = if line + WINDOW_LINES > last {
                total
            } else {
                match text.line_start(line + WINDOW_LINES) {
                    Ok(at) => at,
                    Err(_) => break,
                }
            };
            let byte_cap = text.floor_char_boundary(from.saturating_add(WINDOW_BYTES).min(total));
            // At least one char, so a window always moves on.
            let to = line_cap
                .min(byte_cap)
                .max(from + char_len(text, from))
                .min(total);
            let read_to = text.floor_char_boundary(to.saturating_add(OVERRUN).min(total));
            let mut pos = from;
            while found.len() < limit && pos < to {
                let Some(cursor) = TextCursor::at(text, pos) else {
                    break;
                };
                let mut input = Input::new(cursor);
                input.set_range(pos..read_to);
                let Some(m) = self.regex.find(input) else {
                    break;
                };
                // A match starting in the next window is that window's.
                if m.start() >= to && to < total {
                    break;
                }
                let Ok(line) = text.line_of_offset(m.start()) else {
                    break;
                };
                if line > last {
                    break;
                }
                let (Ok(content), Ok(whole)) =
                    (text.line_range(line), text.line_range_with_terminator(line))
                else {
                    break;
                };
                found.push((line, content));
                if whole.end <= pos {
                    break;
                }
                pos = whole.end;
            }
            from = to.max(pos);
        }
        found
    }

    /// Like [`Self::matching_lines`], but scans a contiguous UTF-8 byte slice
    /// directly without building a [`Text`] rope. Uses `memchr` SIMD newline
    /// scanning and `regex-cursor`'s slice input.
    pub fn matching_lines_bytes(
        &self,
        bytes: &[u8],
        limit: usize,
        stop: &mut dyn FnMut() -> bool,
    ) -> Vec<(usize, Range<usize>)> {
        let mut found = Vec::new();
        if bytes.is_empty() || limit == 0 {
            return found;
        }
        let mut pos = 0usize;
        let mut line_no = 0usize;
        let mut counted_to = 0usize;
        let mut first = true;
        while pos < bytes.len() && found.len() < limit {
            if !first && stop() {
                break;
            }
            first = false;
            let mut input = Input::new(bytes);
            input.set_range(pos..bytes.len());
            let Some(m) = self.regex.find(input) else {
                break;
            };
            let start = m.start();
            // Advance line counter from `counted_to` to `start` via SIMD memchr.
            line_no += memchr::memchr_iter(b'\n', &bytes[counted_to..start]).count();
            // Find the start of the matched line.
            let line_start = memchr::memrchr(b'\n', &bytes[..start]).map_or(0, |i| i + 1);
            // Find the end of the matched line.
            let (content_end, next_pos) = match memchr::memchr(b'\n', &bytes[start..]) {
                Some(rel) => {
                    let nl = start + rel;
                    let ce = if nl > line_start && bytes[nl - 1] == b'\r' {
                        nl - 1
                    } else {
                        nl
                    };
                    (ce, nl + 1)
                }
                None => (bytes.len(), bytes.len()),
            };
            found.push((line_no, line_start..content_end));
            counted_to = next_pos;
            if next_pos <= pos {
                break;
            }
            if next_pos <= bytes.len() && next_pos > line_start && bytes[next_pos - 1] == b'\n' {
                line_no += 1;
            }
            pos = next_pos;
        }
        found
    }

    /// The first match starting at or after `from`, else (wrapping) the
    /// first in the text. The flag says whether it wrapped.
    pub fn next_after(&self, text: &Text, from: usize) -> Option<(Range<usize>, bool)> {
        let mut found = None;
        self.each_from(text, from, |m| {
            found = Some(m);
            false
        })
        .ok()?;
        if let Some(m) = found {
            return Some((m, false));
        }
        self.each_from(text, 0, |m| {
            found = Some(m);
            false
        })
        .ok()?;
        found.filter(|m| m.start < from).map(|m| (m, true))
    }

    /// The last match starting before `before`, else (wrapping) the last
    /// in the text. Regexes search forward, so this reads from the start:
    /// up to the first match at or after `before` when one precedes it,
    /// the whole text only when it wraps.
    pub fn previous_before(&self, text: &Text, before: usize) -> Option<(Range<usize>, bool)> {
        let (mut last_before, mut after) = (None, None);
        self.each_from(text, 0, |m| {
            if m.start < before {
                last_before = Some(m);
                true
            } else {
                after = Some(m);
                false
            }
        })
        .ok()?;
        if let Some(m) = last_before {
            return Some((m, false));
        }
        // Wrap: the last match, iterating on from the first one after.
        let mut last = after?;
        let resume = last.end;
        self.each_from(text, resume, |m| {
            last = m;
            true
        })
        .ok()?;
        Some((last, true))
    }

    /// The edits replacing every non-empty match inside `range` (matches
    /// must lie within it; the regex sees the whole text) with
    /// `replacement`, where `$1`, `${name}`, and `$$` expand as in the
    /// `regex` crate. An inverted or invalid range is an error.
    pub fn replacements(
        &self,
        text: &Text,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<Vec<(Range<usize>, String)>, TextError> {
        text.check_range(&range)?;
        let mut edits = Vec::new();
        let mut caps = self.regex.create_captures();
        let info = self.regex.group_info().clone();
        let mut pos = range.start;
        while pos < range.end {
            let Some(cursor) = TextCursor::at(text, pos) else {
                break;
            };
            let mut input = Input::new(cursor);
            input.set_range(pos..range.end);
            self.regex.search_captures(input, &mut caps);
            let Some(m) = caps.get_match() else {
                break;
            };
            let span = m.range();
            if span.is_empty() {
                if span.end >= range.end {
                    break;
                }
                pos = span.end + char_len(text, span.end);
                continue;
            }
            let mut with = String::new();
            regex_cursor::regex_automata::util::interpolate::string(
                replacement,
                |i, dst| {
                    if let Some(g) = caps.get_group(i) {
                        dst.push_str(
                            &text
                                .slice(g.start..g.end)
                                .map(|s| s.to_string())
                                .unwrap_or_default(),
                        );
                    }
                },
                |name| info.to_index(regex_cursor::regex_automata::PatternID::ZERO, name),
                &mut with,
            );
            pos = span.end;
            edits.push((span, with));
        }
        Ok(edits)
    }

    /// Whether a search reaching `span.start` finds exactly `span`: the
    /// leftmost-first match anchored there, with the whole text as
    /// context, ends at `span.end`. O(bytes the regex reads from there).
    pub fn matches_at(&self, text: &Text, span: Range<usize>) -> bool {
        if span.is_empty()
            || text.check_offset(span.start).is_err()
            || text.check_offset(span.end).is_err()
        {
            return false;
        }
        let Some(cursor) = TextCursor::at(text, span.start) else {
            return false;
        };
        let mut input = Input::new(cursor);
        input.set_start(span.start);
        input.set_anchored(regex_cursor::regex_automata::Anchored::Yes);
        self.regex.find(input).is_some_and(|m| m.range() == span)
    }

    /// Whether `range` of `text` contains a match.
    pub fn is_match_in(&self, text: &Text, range: Range<usize>) -> Result<bool, TextError> {
        let slice = text.slice(range)?;
        let chunks: Vec<&str> = slice.chunks().collect();
        let cursor = Chunks {
            chunks: &chunks,
            index: 0,
            offset: 0,
            total: slice.len(),
        };
        Ok(self.regex.find(Input::new(cursor)).is_some())
    }
}

/// The length of the char starting at `pos` (< the total length), from its
/// leading byte.
fn char_len_at(chunks: &[&str], starts: &[usize], pos: usize) -> usize {
    let index = starts.partition_point(|&s| s <= pos) - 1;
    utf8_len(chunks[index].as_bytes()[pos - starts[index]])
}

/// The length of the char at `pos` (< the text's length).
fn char_len(text: &Text, pos: usize) -> usize {
    match text.chunk_containing(pos) {
        Some((chunk, start)) => utf8_len(chunk.as_bytes()[pos - start]),
        None => 1,
    }
}

/// The length of the UTF-8 sequence a leading byte starts.
fn utf8_len(lead: u8) -> usize {
    match lead {
        b if b < 0x80 => 1,
        b if b < 0xE0 => 2,
        b if b < 0xF0 => 3,
        _ => 4,
    }
}

/// A cursor over the whole text, one rope chunk at a time
/// ([`Text::chunk_containing`], O(log n) per step, no allocation).
struct TextCursor<'a> {
    text: &'a Text,
    chunk: &'a str,
    offset: usize,
    total: usize,
}

impl<'a> TextCursor<'a> {
    /// On the chunk containing `pos`; `None` for an empty text.
    fn at(text: &'a Text, pos: usize) -> Option<TextCursor<'a>> {
        let total = text.byte_len();
        let (chunk, offset) = text.chunk_containing(pos.min(total.checked_sub(1)?))?;
        Some(TextCursor {
            text,
            chunk,
            offset,
            total,
        })
    }
}

impl Cursor for TextCursor<'_> {
    fn chunk(&self) -> &[u8] {
        self.chunk.as_bytes()
    }

    fn advance(&mut self) -> bool {
        match self.text.chunk_containing(self.offset + self.chunk.len()) {
            Some((chunk, offset)) => {
                (self.chunk, self.offset) = (chunk, offset);
                true
            }
            None => false,
        }
    }

    fn backtrack(&mut self) -> bool {
        let Some(before) = self.offset.checked_sub(1) else {
            return false;
        };
        match self.text.chunk_containing(before) {
            Some((chunk, offset)) => {
                (self.chunk, self.offset) = (chunk, offset);
                true
            }
            None => false,
        }
    }

    fn total_bytes(&self) -> Option<usize> {
        Some(self.total)
    }

    fn offset(&self) -> usize {
        self.offset
    }
}

/// `s` with every regex meta character escaped: a pattern matching `s`
/// literally (for searching the selected text).
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '.'
                | '+'
                | '*'
                | '?'
                | '('
                | ')'
                | '|'
                | '['
                | ']'
                | '{'
                | '}'
                | '^'
                | '$'
                | '#'
                | '&'
                | '-'
                | '~'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A cursor over a list of non-empty chunks.
struct Chunks<'a> {
    chunks: &'a [&'a str],
    index: usize,
    /// Offset of `chunks[index]` from the start.
    offset: usize,
    total: usize,
}

impl Cursor for Chunks<'_> {
    fn chunk(&self) -> &[u8] {
        self.chunks.get(self.index).map_or(&[], |c| c.as_bytes())
    }

    fn advance(&mut self) -> bool {
        if self.index + 1 < self.chunks.len() {
            self.offset += self.chunks[self.index].len();
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn backtrack(&mut self) -> bool {
        if self.index > 0 {
            self.index -= 1;
            self.offset -= self.chunks[self.index].len();
            true
        } else {
            false
        }
    }

    fn total_bytes(&self) -> Option<usize> {
        Some(self.total)
    }

    fn offset(&self) -> usize {
        self.offset
    }
}

#[cfg(test)]
#[allow(
    clippy::single_range_in_vec_init,
    reason = "expected matches are lists of byte ranges"
)]
mod tests {
    use proptest::prelude::*;

    // ---- global search ----

    fn lines(pattern: &str, text: &str) -> Vec<(usize, String)> {
        let text = Text::from(text);
        let m = Matcher::new(&line_pattern(pattern)).unwrap();
        m.matching_lines(&text, 100, &mut || false)
            .into_iter()
            .map(|(n, r)| (n, text.slice(r).unwrap().to_string()))
            .collect()
    }

    #[test]
    fn matching_lines_finds_each_line_once() {
        assert_eq!(
            lines(
                "a",
                "a a
b
ca
d"
            ),
            [(0, "a a".to_owned()), (2, "ca".to_owned())],
            "two matches on a line give one row; a CRLF line has no CR"
        );
        assert!(
            lines(
                "z", "abc
"
            )
            .is_empty()
        );
        // A match at the very end, a last line with no terminator.
        assert_eq!(
            lines(
                "d$", "x
d"
            ),
            [(1, "d".to_owned())]
        );
        // The limit stops the search.
        let text = Text::from(
            "a
"
            .repeat(10)
            .as_str(),
        );
        let m = Matcher::new("a").unwrap();
        assert_eq!(m.matching_lines(&text, 3, &mut || false).len(), 3);
        // So does the stop flag, checked every 1,024 lines.
        let text = Text::from(
            "a
"
            .repeat(5_000)
            .as_str(),
        );
        let mut asked = 0;
        let found = m.matching_lines(&text, usize::MAX, &mut || {
            asked += 1;
            true
        });
        assert_eq!((found.len(), asked), (1_024, 1));
    }

    #[test]
    fn zero_width_matches_find_their_line() {
        assert_eq!(lines("^$", "alpha\n\nbeta\n"), [(1, String::new())]);
        // Every line, but not the empty one after the final break.
        assert_eq!(
            lines("^", "a\nb\n"),
            [(0, "a".to_owned()), (1, "b".to_owned())]
        );
        assert_eq!(lines("^", "a\nb").len(), 2);
        assert_eq!(lines("^$", ""), Vec::<(usize, String)>::new());
        assert_eq!(lines("x*", "ab\ncd\n").len(), 2);
        // An empty match at the very end of a last line with no
        // terminator: that line is listed once, not again at the end.
        assert_eq!(
            lines("$", "a\nb"),
            [(0, "a".to_owned()), (1, "b".to_owned())]
        );
        assert_eq!(lines("x*", "ab\ncd").len(), 2);
        // A match across a line break counts on the line it starts.
        assert_eq!(lines("a\nb", "xa\nb\n"), [(0, "xa".to_owned())]);
    }

    #[test]
    fn a_long_scan_without_matches_asks_to_stop() {
        let text = Text::from("n\n".repeat(250_000).as_str());
        let m = Matcher::new("zzz").unwrap();
        let mut asked = 0;
        let found = m.matching_lines(&text, usize::MAX, &mut || {
            asked += 1;
            true
        });
        assert!(found.is_empty());
        assert_eq!(asked, 1, "stopped after the first 1,024 lines");
        // A match crossing a window boundary is still found once.
        let mut s = "n\n".repeat(1_023);
        s.push_str("start\nend\n");
        let text = Text::from(s.as_str());
        let m = Matcher::new("start\nend").unwrap();
        assert_eq!(m.matching_lines(&text, usize::MAX, &mut || false).len(), 1);
    }

    #[test]
    fn a_long_line_is_searched_in_byte_windows() {
        // 16 MiB on one line, no match: the stop flag is asked.
        let text = Text::from("n".repeat(16 << 20).as_str());
        let m = Matcher::new("zzz").unwrap();
        let mut asked = 0;
        assert!(
            m.matching_lines(&text, usize::MAX, &mut || {
                asked += 1;
                true
            })
            .is_empty()
        );
        assert_eq!(asked, 1, "stopped after the first window");
        // Each on its own: the only match straddles the first window's
        // edge; the only match is far along the line; a line with matches
        // in two windows counts once.
        let m = Matcher::new("needle").unwrap();
        let lines_of = |s: &str| -> Vec<usize> {
            let text = Text::from(s);
            m.matching_lines(&text, usize::MAX, &mut || false)
                .into_iter()
                .map(|(l, _)| l)
                .collect()
        };
        let edge = format!("{}needle{}\n", "n".repeat((256 << 10) - 3), "n".repeat(10));
        assert_eq!(lines_of(&edge), [0], "across the edge");
        let far = format!("{}needle\n", "n".repeat(1 << 20));
        assert_eq!(lines_of(&far), [0], "far along");
        let twice = format!("needle{}needle\nnext needle\n", "n".repeat(1 << 20));
        assert_eq!(lines_of(&twice), [0, 1], "once per line");
    }

    #[test]
    fn smart_case_matches_any_case_without_uppercase() {
        assert_eq!(
            lines(
                "abc",
                "ABC
abc
aBc
"
            )
            .len(),
            3
        );
        assert_eq!(
            lines(
                "aBc",
                "ABC
abc
aBc
"
            ),
            [(2, "aBc".to_owned())]
        );
        // Escapes are not letters of the pattern: `\W` and `\p{Lu}` keep
        // it case-insensitive.
        assert_eq!(
            lines(
                r"a\Wb", "A-B
"
            )
            .len(),
            1
        );
        assert_eq!(
            lines(
                r"\p{Lu}x", "AX
"
            )
            .len(),
            1
        );
        assert_eq!(smart_case("Ab"), "Ab");
        assert_eq!(smart_case("ab"), "(?i)ab");
    }

    use super::*;
    use crate::strategies::text_strategy;

    #[test]
    fn finds_inside_a_range_across_chunks() {
        // Long enough to span several rope chunks.
        let s = format!("{}needle é needle{}", "x".repeat(5000), "y".repeat(5000));
        let t = Text::from(s.as_str());
        let m = Matcher::new("needle").unwrap();
        let found = m.find_in(&t, 0..t.byte_len()).unwrap();
        assert_eq!(found, [5000..5006, 5010..5016]);
        assert_eq!(
            m.find_in(&t, 5003..5013).unwrap(),
            Vec::<Range<usize>>::new()
        );
        assert_eq!(m.find_in(&t, 5000..5013).unwrap(), [5000..5006]);
        let word = Matcher::new(r"\bé\b").unwrap();
        assert_eq!(word.find_in(&t, 0..t.byte_len()).unwrap(), [5007..5009]);
        assert!(Matcher::new("(").is_err());
        assert!(m.find_in(&t, 0..t.byte_len() + 1).is_err());
        assert!(
            Matcher::new("a*")
                .unwrap()
                .find_in(&t, 0..5)
                .unwrap()
                .is_empty(),
            "no a: only empty matches"
        );
    }

    fn regex_matches(pat: &str, s: &str) -> Vec<Range<usize>> {
        regex_cursor::regex_automata::meta::Regex::new(pat)
            .unwrap()
            .find_iter(s.as_bytes())
            .filter(|m| m.start() < m.end())
            .map(|m| m.range())
            .collect()
    }

    /// Every way to cut `s` into non-empty chunks at char boundaries.
    fn every_split(s: &str) -> Vec<Vec<&str>> {
        let cuts: Vec<usize> = s.char_indices().map(|(i, _)| i).skip(1).collect();
        (0u32..1 << cuts.len())
            .map(|mask| {
                let mut chunks = Vec::new();
                let mut from = 0;
                for (bit, &at) in cuts.iter().enumerate() {
                    if mask & (1 << bit) != 0 {
                        chunks.push(&s[from..at]);
                        from = at;
                    }
                }
                chunks.push(&s[from..]);
                chunks
            })
            .collect()
    }

    /// A match that straddles a chunk boundary is found, whatever the
    /// pattern compiles to (literal alternations use a prefilter).
    #[test]
    fn matches_across_every_chunk_split() {
        let cases = [
            ("ée\u{301}", "é|e\u{301}"),
            ("xxneedlexxneedle", "needle"),
            ("abcab", "abc|cab|bca"),
            ("foo bar", "foo|bar|o b"),
            ("aé😀b", "é😀|😀b|a"),
            ("a\r\nb", "\r\n|b"),
        ];
        for (s, pat) in cases {
            let m = Matcher::new(pat).unwrap();
            let want = regex_matches(pat, s);
            for chunks in every_split(s) {
                assert_eq!(
                    m.find_in_chunks(&chunks, 0),
                    want,
                    "pattern {pat:?} over chunks {chunks:?}"
                );
            }
        }
    }

    /// The reference: regex-automata over the whole string, searching
    /// `from..`.
    fn reference_from(pat: &str, s: &str, from: usize) -> Vec<Range<usize>> {
        use regex_cursor::regex_automata::Input as RInput;
        regex_cursor::regex_automata::meta::Regex::new(pat)
            .unwrap()
            .find_iter(RInput::new(s.as_bytes()).range(from..))
            .filter(|m| m.start() < m.end())
            .map(|m| m.range())
            .collect()
    }

    #[test]
    fn next_and_previous_wrap_around() {
        let t = Text::from("ab foo cd foo ef");
        let m = Matcher::new("foo").unwrap();
        assert_eq!(m.next_after(&t, 0), Some((3..6, false)));
        assert_eq!(m.next_after(&t, 4), Some((10..13, false)));
        assert_eq!(m.next_after(&t, 11), Some((3..6, true)));
        assert_eq!(m.previous_before(&t, 10), Some((3..6, false)));
        assert_eq!(m.previous_before(&t, 3), Some((10..13, true)));
        assert_eq!(Matcher::new("zz").unwrap().next_after(&t, 0), None);
        assert_eq!(
            Matcher::new("x").unwrap().next_after(&Text::from(""), 0),
            None
        );
        // The regex sees the text before the start: no word boundary
        // inside "afoo".
        let t = Text::from("afoo foo");
        let b = Matcher::new(r"\bfoo").unwrap();
        assert_eq!(b.next_after(&t, 1), Some((5..8, false)));
    }

    #[test]
    fn replacements_expand_captures() {
        let t = Text::from("a=1, b=22; c=3");
        let m = Matcher::new(r"(?P<k>\w)=(\d+)").unwrap();
        let edits = m.replacements(&t, 0..t.byte_len(), "$2:${k}$$").unwrap();
        assert_eq!(
            edits,
            [
                (0..3, "1:a$".to_owned()),
                (5..9, "22:b$".to_owned()),
                (11..14, "3:c$".to_owned())
            ]
        );
        // Only matches inside the range.
        let inside = m.replacements(&t, 4..10, "x").unwrap();
        assert_eq!(inside, [(5..9, "x".to_owned())]);
        assert_eq!(escape("a.b*(c)"), r"a\.b\*\(c\)");
        let lit = Matcher::new(&escape("1+1=2?")).unwrap();
        assert_eq!(
            lit.next_after(&Text::from("x 1+1=2? y"), 0),
            Some((2..8, false))
        );
    }

    #[test]
    fn find_window_keeps_context_and_stops_at_the_window() {
        let t = Text::from("x\nfoo foo\nafoo foox");
        let m = |p: &str, w: Range<usize>| Matcher::new(p).unwrap().find_window(&t, w, 64).unwrap();
        assert_eq!(m("^foo", 2..9), Vec::<Range<usize>>::new());
        assert_eq!(m("(?m)^foo", 2..9), [2..5]);
        assert!(m(r"\bfoo\b", 11..19).is_empty());
        assert_eq!(m(r"\bfoo", 11..19), [15..18]);
        // A match starting in the window may end past it; one starting
        // after it is not reported.
        assert_eq!(m("foo foo", 2..4), [2..9]);
        assert!(m("foo", 3..6).is_empty());
        // The overrun cuts a long match.
        let long = Text::from("aaaaaaaaaa");
        let a = Matcher::new("a+").unwrap();
        assert_eq!(a.find_window(&long, 0..2, 3).unwrap(), [0..5]);
        assert!(a.find_window(&long, 0..11, 0).is_err());
    }

    /// Regression: an inverted window or range found nothing instead of
    /// saying the caller's range was wrong.
    #[test]
    fn named_groups_bound_what_is_found() {
        let text = Text::from("foobar xbar foobar\n");
        let m = Matcher::new("foo(?<start>)bar").unwrap();
        assert_eq!(
            m.find_window(&text, 0..text.byte_len(), 99).unwrap(),
            [3..6, 15..18]
        );
        let m = Matcher::new("foo(?<end>)bar").unwrap();
        assert_eq!(
            m.find_window(&text, 0..text.byte_len(), 99).unwrap(),
            [0..3, 12..15]
        );
    }

    #[test]
    fn captures_in_a_range_give_every_group() {
        let text = Text::from("a1 b a2\n");
        let m = Matcher::new("a(\\d)|(b)").unwrap();
        let all = m.captures_in(&text, 0..text.byte_len(), 9).unwrap();
        assert_eq!(
            all,
            [
                vec![Some(0..2), Some(1..2), None],
                vec![Some(3..4), None, Some(3..4)],
                vec![Some(5..7), Some(6..7), None],
            ]
        );
        assert_eq!(
            m.captures_in(&text, 1..text.byte_len(), 1).unwrap().len(),
            1
        );
        // Empty ones once a place, with the text around as context.
        let empty = Matcher::new("(?m)$").unwrap();
        let at: Vec<_> = empty
            .captures_in(&Text::from("ab\n\nc"), 0..5, 9)
            .unwrap()
            .into_iter()
            .map(|m| m[0].clone().unwrap().start)
            .collect();
        assert_eq!(at, [2, 3, 5]);
    }

    #[test]
    #[expect(
        clippy::reversed_empty_ranges,
        reason = "an inverted range is what is tested"
    )]
    fn an_inverted_range_is_an_error() {
        let t = Text::from("aaaa");
        let a = Matcher::new("a").unwrap();
        let inverted = TextError::InvertedRange { start: 3, end: 1 };
        assert_eq!(a.find_window(&t, 3..1, 8), Err(inverted));
        assert_eq!(a.replacements(&t, 3..1, "b"), Err(inverted));
    }

    #[test]
    fn matches_at_checks_the_exact_span_with_context() {
        let t = Text::from("afoo foo foobar");
        let m = Matcher::new(r"\bfoo\w*").unwrap();
        assert!(m.matches_at(&t, 5..8));
        assert!(m.matches_at(&t, 9..15));
        assert!(!m.matches_at(&t, 9..12), "the match is longer");
        assert!(!m.matches_at(&t, 1..4), "no word boundary before");
        assert!(!m.matches_at(&t, 4..7));
        assert!(!m.matches_at(&t, 5..99), "out of range");
    }

    /// Searching backward stops at the first match at or after `before`
    /// instead of scanning the rest of the text: the time does not grow
    /// with the text after it.
    #[test]
    fn previous_before_does_not_scan_the_suffix() {
        let t = Text::from("a ".repeat(1 << 20).as_str());
        let m = Matcher::new("a ").unwrap();
        let started = std::time::Instant::now();
        for _ in 0..10 {
            assert_eq!(m.previous_before(&t, 3), Some((2..4, false)));
        }
        let took = started.elapsed();
        // Scanning 2 MiB takes far longer than this even in release; the
        // bounded search takes microseconds even in debug.
        assert!(took.as_millis() < 50, "{took:?}");
        // Wrapping still finds the last match.
        assert_eq!(
            m.previous_before(&t, 0),
            Some(((2 << 20) - 2..2 << 20, true))
        );
    }

    proptest! {
        /// Backward search agrees with the last reference match before the
        /// offset, else the last overall.
        #[test]
        fn previous_before_matches_the_reference(
            s in text_strategy(20),
            at in any::<prop::sample::Index>(),
            pat in prop::sample::select(vec!["a", r"\s+", r"\w+", ".", r"\bxyz\b", "(?m)^a$"]),
        ) {
            let before = crate::strategies::floor_boundary(&s, at.index(s.len() + 1));
            let all = reference_from(pat, &s, 0);
            let want = match all.iter().rev().find(|m| m.start < before) {
                Some(m) => Some((m.clone(), false)),
                None => all.last().map(|m| (m.clone(), true)),
            };
            let t = Text::from(s.as_str());
            prop_assert_eq!(Matcher::new(pat).unwrap().previous_before(&t, before), want);
        }
    }

    proptest! {
        /// Matches from an offset, with the whole text as context, agree
        /// with regex-automata on the whole string.
        #[test]
        fn each_from_matches_the_reference(
            s in text_strategy(20),
            at in any::<prop::sample::Index>(),
            pat in prop::sample::select(vec![
                "a", r"\s+", r"\w+", "é|e\u{301}", r"\n", ".", r"\bxyz\b", "(?m)^a", "ab|ba|é",
            ]),
        ) {
            let from = crate::strategies::floor_boundary(&s, at.index(s.len() + 1));
            let t = Text::from(s.as_str());
            let m = Matcher::new(pat).unwrap();
            let mut got = Vec::new();
            m.each_from(&t, from, |r| {
                got.push(r);
                true
            })
            .unwrap();
            prop_assert_eq!(got, reference_from(pat, &s, from));
        }

        /// Same matches as the `regex` crate on the whole string.
        #[test]
        fn matches_regex_on_a_string(s in text_strategy(20), pat in prop::sample::select(vec![
            "a", "xyz", r"\s+", r"\w+", "é|e\u{301}", r"\n", ".", r"[^a]+", "(?m)^",
        ])) {
            let t = Text::from(s.as_str());
            let m = Matcher::new(pat).unwrap();
            let got = m.find_in(&t, 0..t.byte_len()).unwrap();
            let want: Vec<Range<usize>> = regex_cursor::regex_automata::meta::Regex::new(pat)
                .unwrap()
                .find_iter(s.as_bytes())
                .filter(|m| m.start() < m.end())
                .map(|m| m.range())
                .collect();
            prop_assert_eq!(got, want);
        }

        /// The same over chunks cut at random char boundaries, whatever
        /// the rope's leaf size.
        #[test]
        fn matches_regex_over_random_chunks(
            s in text_strategy(20),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..6),
            pat in prop::sample::select(vec![
                "a", "xyz", r"\s+", r"\w+", "é|e\u{301}", r"\n", ".", r"[^a]+", "(?m)^",
                "ab|ba|é", r"\r\n|\n",
            ]),
        ) {
            let bounds: Vec<usize> = s.char_indices().map(|(i, _)| i).skip(1).collect();
            let mut at: Vec<usize> = if bounds.is_empty() {
                Vec::new()
            } else {
                cuts.iter().map(|c| bounds[c.index(bounds.len())]).collect()
            };
            at.sort_unstable();
            at.dedup();
            let mut chunks = Vec::new();
            let mut from = 0;
            for cut in at {
                chunks.push(&s[from..cut]);
                from = cut;
            }
            if from < s.len() {
                chunks.push(&s[from..]);
            }
            let m = Matcher::new(pat).unwrap();
            prop_assert_eq!(m.find_in_chunks(&chunks, 7), regex_matches(pat, &s)
                .into_iter()
                .map(|r| r.start + 7..r.end + 7)
                .collect::<Vec<_>>());
        }
    }
}
