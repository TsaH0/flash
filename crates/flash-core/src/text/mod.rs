//! Document text storage: a validating wrapper around [`crop::Rope`].
//!
//! # Coordinates
//!
//! Every position is a UTF-8 **byte offset** in `0..=byte_len()`. An offset
//! names a position *between* bytes, like a cursor, not a byte: `"hi"` has
//! positions 0 (before `h`), 1, and 2 (end of text), so `byte_len()` itself is
//! a valid offset.
//!
//! An offset is *valid* when it is in bounds and lies on a `char` boundary.
//! Every method that takes an offset or a range validates it and returns
//! [`TextError`] instead of panicking; crop itself panics on bad offsets, so
//! no crop call in this module is reachable with an unvalidated offset.
//!
//! # Line model
//!
//! Lines are *cursor rows*, which differs from crop's `line_len()`:
//!
//! | text      | `line_count()` | rows                         |
//! |-----------|----------------|------------------------------|
//! | `""`      | 1              | `""`                         |
//! | `"a"`     | 1              | `"a"`                        |
//! | `"a\n"`   | 2              | `"a"`, `""`                  |
//! | `"a\r\nb"`| 2              | `"a"`, `"b"`                 |
//! | `"a\rb"`  | 1              | `"a\rb"` (lone CR is content) |
//!
//! * `line_count() == number of '\n' bytes + 1`, so it is never zero.
//! * Line `i` starts immediately after the `i`-th `'\n'` (line 0 at offset 0).
//! * A line's terminator is `"\r\n"` or `"\n"`. A lone `'\r'` is content.
//! * The last line never has a terminator.
//! * Text is stored byte-for-byte as given; line endings are never normalised.
//!
//! # Mutation
//!
//! [`Text::insert`], [`Text::delete`], and [`Text::replace`] are
//! `pub(crate)`: outside this crate, text changes only through the document's
//! transaction mechanism.

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use crop::{Rope, RopeBuilder, RopeSlice};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

#[cfg(test)]
mod proptests;
#[cfg(test)]
pub(crate) mod reference;
#[cfg(test)]
mod tests;

/// Error returned when an offset, range, or line index is not valid for a
/// [`Text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextError {
    /// The offset is greater than the text's byte length.
    OffsetOutOfBounds { offset: usize, len: usize },
    /// The offset is in bounds but falls inside a multi-byte character.
    NotCharBoundary { offset: usize },
    /// The range's start is greater than its end.
    InvertedRange { start: usize, end: usize },
    /// The line index is not less than [`Text::line_count`].
    LineOutOfBounds { line: usize, line_count: usize },
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::OffsetOutOfBounds { offset, len } => {
                write!(
                    f,
                    "byte offset {offset} is out of bounds (text length {len})"
                )
            }
            Self::NotCharBoundary { offset } => {
                write!(
                    f,
                    "byte offset {offset} is not on a UTF-8 character boundary"
                )
            }
            Self::InvertedRange { start, end } => {
                write!(f, "range start {start} is greater than range end {end}")
            }
            Self::LineOutOfBounds { line, line_count } => {
                write!(f, "line {line} is out of bounds (line count {line_count})")
            }
        }
    }
}

impl std::error::Error for TextError {}

/// Direction of a motion through a [`Text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Towards the end of the text (increasing offsets).
    Forward,
    /// Towards the start of the text (decreasing offsets).
    Backward,
}

/// A contiguous, non-empty piece of the rope and the offset where it starts.
/// Chunks tile the text: the one containing byte `b` ends where the one
/// containing the next byte begins.
#[derive(Clone, Copy)]
struct Chunk<'a> {
    text: &'a str,
    start: usize,
}

impl Chunk<'_> {
    fn end(&self) -> usize {
        self.start + self.text.len()
    }
}

/// Iterator over grapheme clusters from a position; see [`Text::graphemes`].
pub struct Graphemes<'a> {
    text: &'a Text,
    position: usize,
    direction: Direction,
    /// Cursor and chunk reused by consecutive steps that stay inside the
    /// chunk. `None` means the next step starts fresh at `position`.
    reuse: Option<(GraphemeCursor, Chunk<'a>)>,
}

impl Graphemes<'_> {
    /// The boundary the walk has reached.
    pub fn position(&self) -> usize {
        self.position
    }

    /// Moves one cluster and returns the new position, or `None` at the
    /// edge of the text.
    fn step(&mut self) -> Option<usize> {
        let text = self.text;
        let len = text.byte_len();
        let direction = self.direction;
        let position = self.position;
        let at_edge = match direction {
            Direction::Forward => position == len,
            Direction::Backward => position == 0,
        };
        if at_edge {
            return None;
        }
        let fast = match &mut self.reuse {
            Some(state) => Some(state),
            None => text.step_chunk(position, direction).map(|chunk| {
                self.reuse
                    .insert((GraphemeCursor::new(position, len, true), chunk))
            }),
        };
        let step = fast.map(|(cursor, chunk)| match direction {
            Direction::Forward => cursor.next_boundary(chunk.text, chunk.start),
            Direction::Backward => cursor.prev_boundary(chunk.text, chunk.start),
        });
        let next = match step {
            Some(Ok(next)) => next,
            // The step needs bytes outside the current chunk. Redo it from
            // `position` with a cursor that fetches what it asks for.
            // Partial cursor state is not carried across chunks.
            Some(Err(_)) | None => {
                self.reuse = None;
                text.grapheme_step(position, direction)
            }
        };
        let Some(next) = next else {
            debug_assert!(false, "grapheme step from {position} found no boundary");
            return None;
        };
        self.position = next;
        // At a chunk edge, the next step starts with the adjacent chunk.
        if let Some((_, chunk)) = &self.reuse
            && (next == chunk.start || next == chunk.end())
        {
            self.reuse = None;
        }
        Some(next)
    }
}

impl<'a> Iterator for Graphemes<'a> {
    type Item = Cow<'a, str>;

    fn next(&mut self) -> Option<Cow<'a, str>> {
        let chunk = self.reuse.as_ref().map(|(_, c)| *c);
        let from = self.position;
        let to = self.step()?;
        Some(self.text.piece(from.min(to)..from.max(to), chunk))
    }
}

/// Document text.
///
/// Cloning is O(1): the clone shares the rope's tree, and later edits to
/// either copy only the path they touch. Use [`Text::snapshot`] to make that
/// intent explicit when handing text to another thread.
#[derive(Clone, Default)]
pub struct Text {
    rope: Rope,
}

impl Text {
    /// Creates an empty text.
    pub fn new() -> Self {
        Self { rope: Rope::new() }
    }

    /// Byte length. O(1).
    pub fn byte_len(&self) -> usize {
        self.rope.byte_len()
    }

    /// Whether the text is empty. O(1).
    pub fn is_empty(&self) -> bool {
        self.rope.is_empty()
    }

    /// An immutable, independent copy of the current text. O(1).
    pub fn snapshot(&self) -> Text {
        self.clone()
    }

    // ----------------------------------------------------------------------
    // Validation
    // ----------------------------------------------------------------------

    /// Whether `offset` is a valid position: in bounds and on a `char`
    /// boundary. Never panics. O(log n).
    pub fn is_char_boundary(&self, offset: usize) -> bool {
        offset <= self.byte_len() && self.rope.is_char_boundary(offset)
    }

    /// The largest valid position at or before `offset` (clamped to the
    /// length): `offset` itself on a char boundary, else the start of the
    /// character it falls inside. Never panics. O(log n); at most three
    /// steps back, since a UTF-8 character is at most four bytes.
    pub fn floor_char_boundary(&self, offset: usize) -> usize {
        let mut at = offset.min(self.byte_len());
        while !self.rope.is_char_boundary(at) {
            at -= 1;
        }
        at
    }

    /// Returns `Ok(())` if `offset` is a valid position. O(log n).
    pub fn check_offset(&self, offset: usize) -> Result<(), TextError> {
        let len = self.byte_len();
        if offset > len {
            return Err(TextError::OffsetOutOfBounds { offset, len });
        }
        if !self.rope.is_char_boundary(offset) {
            return Err(TextError::NotCharBoundary { offset });
        }
        Ok(())
    }

    /// Returns `Ok(())` if both ends of `range` are valid positions and
    /// `start <= end`. O(log n).
    pub fn check_range(&self, range: &Range<usize>) -> Result<(), TextError> {
        if range.start > range.end {
            return Err(TextError::InvertedRange {
                start: range.start,
                end: range.end,
            });
        }
        // Check the end first so an out-of-bounds range reports the end.
        self.check_offset(range.end)?;
        self.check_offset(range.start)
    }

    /// Whether `offset` lies on an extended grapheme cluster boundary.
    /// Returns `false` for invalid offsets. Never panics. Never allocates.
    ///
    /// Cost is O(log n) plus the grapheme context needed, which is a few
    /// bytes except in pathological runs (e.g. thousands of consecutive
    /// regional-indicator symbols).
    ///
    /// This deliberately does not call crop's `Rope::is_grapheme_boundary`:
    /// in crop 0.4.3 that walks chunks backwards from the end of the rope to
    /// the offset, which is O(document length).
    pub fn is_grapheme_boundary(&self, offset: usize) -> bool {
        if !self.is_char_boundary(offset) {
            return false;
        }
        let len = self.byte_len();
        if offset == 0 || offset == len {
            return true;
        }

        let mut cursor = GraphemeCursor::new(offset, len, true);
        let Some(mut chunk) = self.chunk_at(offset) else {
            debug_assert!(false, "grapheme query left the text");
            return true;
        };
        // At a chunk start, unicode-segmentation 1.13.3 asks for the chunk
        // before as context and then applies GB9b (a Prepend joins what
        // follows) before GB5 (a break before CR, LF or a control). So the
        // query is put to a window holding the char before and the char at
        // `offset` instead (contiguous text, `offset` inside it); any
        // further context comes from the rope as usual (`'a\u{600}\r\n` at
        // 4).
        if chunk.start == offset {
            if let Some(found) = self.boundary_in_window(&mut cursor, offset) {
                return found;
            }
            cursor = GraphemeCursor::new(offset, len, true);
        }
        let found = self.run_grapheme_query(&mut cursor, &mut chunk, GraphemeCursor::is_boundary);
        debug_assert!(found.is_some(), "grapheme query left the text");
        found.unwrap_or(true)
    }

    /// `cursor` (at `offset`, a char boundary strictly inside the text)
    /// asked over the window of the char before `offset` and the char at
    /// it, copied into a stack buffer; context before the window from the
    /// rope. `None` if the query wants anything else (the caller asks the
    /// rope's chunks instead). No allocation.
    fn boundary_in_window(&self, cursor: &mut GraphemeCursor, offset: usize) -> Option<bool> {
        let before = self.chunk_at(offset - 1)?;
        let prev = before.text[..offset - before.start].chars().next_back()?;
        let at = self.chunk_at(offset)?;
        let next = at.text[offset - at.start..].chars().next()?;
        let mut buf = [0u8; 8];
        let n = prev.encode_utf8(&mut buf).len();
        let m = next.encode_utf8(&mut buf[n..]).len();
        let window = std::str::from_utf8(&buf[..n + m]).ok()?;
        let start = offset - n;
        loop {
            match cursor.is_boundary(window, start) {
                Ok(found) => return Some(found),
                Err(GraphemeIncomplete::PreContext(end)) => {
                    let context = self.chunk_at(end.checked_sub(1)?)?;
                    cursor.provide_context(&context.text[..end - context.start], context.start);
                }
                Err(_) => return None,
            }
        }
    }

    /// Moves `count` extended grapheme clusters from `offset` in
    /// `direction` and returns the new offset, stopping early at the start
    /// or end of the text. `count == 0` returns `offset` unchanged.
    ///
    /// `offset` must be a valid position (see [`Text::check_offset`]). It
    /// need not be a grapheme boundary: the first step then lands on the
    /// nearest boundary in `direction`. Every returned offset is a grapheme
    /// boundary. Never panics. Never allocates.
    ///
    /// Cost is O(log n) to start, plus O(1) per step within a rope chunk and
    /// O(log n) per chunk crossed: the grapheme cursor and its chunk are
    /// reused between steps, so a counted motion is cheaper than `count`
    /// separate one-step calls.
    pub fn move_graphemes(
        &self,
        offset: usize,
        count: usize,
        direction: Direction,
    ) -> Result<usize, TextError> {
        let mut steps = self.graphemes(offset, direction)?;
        for _ in 0..count {
            if steps.step().is_none() {
                break;
            }
        }
        Ok(steps.position)
    }

    /// Iterates extended grapheme clusters from `offset` in `direction`, to
    /// the end (or start) of the text. Going backward, clusters come last
    /// first.
    ///
    /// `offset` must be a valid position. Clusters are those of the whole
    /// text: if `offset` is inside one, the first item is the part of it
    /// between `offset` and the nearest boundary in `direction`.
    ///
    /// Starting costs O(log n); each item is O(1) within a rope chunk and
    /// O(log n) across one, like [`Text::move_graphemes`]. An item is
    /// borrowed unless it spans two chunks. Never panics.
    ///
    /// crop's own `RopeSlice::graphemes` is not used: in crop 0.4.3 it
    /// mis-tracks chunk offsets going backward and splits regional-indicator
    /// pairs that cross a chunk boundary.
    pub fn graphemes(
        &self,
        offset: usize,
        direction: Direction,
    ) -> Result<Graphemes<'_>, TextError> {
        self.check_offset(offset)?;
        Ok(Graphemes {
            text: self,
            position: offset,
            direction,
            reuse: None,
        })
    }

    /// The text of `range` (non-empty, valid): borrowed from `chunk` or the
    /// chunk containing its start if one holds all of it, else owned.
    fn piece<'a>(&'a self, range: Range<usize>, chunk: Option<Chunk<'a>>) -> Cow<'a, str> {
        let holds = |c: &Chunk<'a>| c.start <= range.start && range.end <= c.end();
        match chunk
            .filter(holds)
            .or_else(|| self.chunk_at(range.start).filter(holds))
        {
            Some(c) => Cow::Borrowed(&c.text[range.start - c.start..range.end - c.start]),
            None => match self.slice(range) {
                Ok(slice) => Cow::Owned(slice.to_string()),
                Err(e) => {
                    debug_assert!(false, "grapheme piece outside the text: {e}");
                    Cow::Borrowed("")
                }
            },
        }
    }

    /// The chunk containing byte `byte` and its start offset, or `None` if
    /// `byte >= byte_len()`. O(log n), no allocation.
    pub fn chunk_containing(&self, byte: usize) -> Option<(&str, usize)> {
        self.rope.chunk_at_byte(byte)
    }

    /// The char starting at byte `pos`: `None` at the end and inside a char.
    pub(crate) fn char_at(&self, pos: usize) -> Option<char> {
        let (chunk, start) = self.chunk_containing(pos)?;
        chunk.get(pos - start..)?.chars().next()
    }

    /// The bytes of `range` (clamped to the text), chunk by chunk, with no
    /// need for the range's ends to be char boundaries (a tree-sitter
    /// node's need not be). A short range is one O(log n) lookup per chunk
    /// and no allocation; past the first chunk, more than 4 KiB walks a
    /// single slice iterator over its char-aligned middle (one descent and
    /// one traversal allocation) rather than descending from the root for
    /// every chunk, and looks up a tail that ends inside a char once more.
    pub fn byte_chunks(&self, range: std::ops::Range<usize>) -> ByteChunks<'_> {
        ByteChunks {
            text: self,
            at: range.start,
            end: range.end.min(self.byte_len()),
            middle: None,
        }
    }

    /// The chunk containing byte `byte`, or `None` if `byte >= byte_len()`.
    /// O(log n), no allocation.
    fn chunk_at(&self, byte: usize) -> Option<Chunk<'_>> {
        self.chunk_containing(byte)
            .map(|(text, start)| Chunk { text, start })
    }

    /// The chunk a grapheme step from `position` reads first: the one after
    /// it going forward, the one before it going backward.
    fn step_chunk(&self, position: usize, direction: Direction) -> Option<Chunk<'_>> {
        match direction {
            Direction::Forward => self.chunk_at(position),
            Direction::Backward => self.chunk_at(position.checked_sub(1)?),
        }
    }

    /// One grapheme step from `position`, which must not be at the edge of
    /// the text in `direction`, with a fresh cursor. `None` only if the
    /// grapheme cursor misbehaves.
    fn grapheme_step(&self, position: usize, direction: Direction) -> Option<usize> {
        let len = self.byte_len();
        let mut at = self.grapheme_step_once(position, direction)?;
        // unicode-segmentation 1.13.3's chunked `next_boundary` can stop at
        // a chunk start that is not a boundary (a Prepend before regional
        // indicators: `\u{600}🇺|🇸`), though its `is_boundary` there is
        // right; such a stop is confirmed and stepped past. Only a step
        // crossing chunks lands on a chunk start, so a step within a chunk
        // pays nothing.
        while at > 0
            && at < len
            && self.chunk_at(at).is_some_and(|c| c.start == at)
            && !self.is_grapheme_boundary(at)
        {
            at = self.grapheme_step_once(at, direction)?;
        }
        Some(at)
    }

    fn grapheme_step_once(&self, position: usize, direction: Direction) -> Option<usize> {
        let mut cursor = GraphemeCursor::new(position, self.byte_len(), true);
        let mut chunk = self.step_chunk(position, direction)?;
        let found = match direction {
            Direction::Forward => {
                self.run_grapheme_query(&mut cursor, &mut chunk, GraphemeCursor::next_boundary)
            }
            Direction::Backward => {
                self.run_grapheme_query(&mut cursor, &mut chunk, GraphemeCursor::prev_boundary)
            }
        };
        found.unwrap_or(None)
    }

    /// Runs one `GraphemeCursor` query to completion, fetching the chunks and
    /// preceding context the cursor asks for. `chunk` must hold the bytes
    /// the cursor reads first; afterwards it is the chunk the query ended in.
    ///
    /// Returns `None` only if the cursor asks for bytes outside the text,
    /// which its contract rules out: it requests the next chunk only below
    /// `byte_len()`, and earlier bytes only above 0.
    fn run_grapheme_query<'a, T>(
        &'a self,
        cursor: &mut GraphemeCursor,
        chunk: &mut Chunk<'a>,
        mut query: impl FnMut(&mut GraphemeCursor, &str, usize) -> Result<T, GraphemeIncomplete>,
    ) -> Option<T> {
        loop {
            match query(cursor, chunk.text, chunk.start) {
                Ok(found) => return Some(found),
                Err(GraphemeIncomplete::NextChunk) => *chunk = self.chunk_at(chunk.end())?,
                Err(GraphemeIncomplete::PrevChunk) => {
                    *chunk = self.chunk_at(chunk.start.checked_sub(1)?)?;
                }
                Err(GraphemeIncomplete::PreContext(end)) => {
                    let context = self.chunk_at(end.checked_sub(1)?)?;
                    cursor.provide_context(&context.text[..end - context.start], context.start);
                }
                Err(GraphemeIncomplete::InvalidOffset) => return None,
            }
        }
    }

    // ----------------------------------------------------------------------
    // Lines
    // ----------------------------------------------------------------------

    /// Number of cursor rows: `'\n'` count + 1. Never zero. O(1).
    pub fn line_count(&self) -> usize {
        self.rope.line_breaks() + 1
    }

    /// The line containing `offset`: the number of `'\n'` bytes before it.
    /// An offset between `'\r'` and `'\n'` belongs to the line the pair
    /// terminates. O(log n).
    pub fn line_of_offset(&self, offset: usize) -> Result<usize, TextError> {
        self.check_offset(offset)?;
        Ok(self.rope.line_of_byte(offset))
    }

    /// Byte offset where `line` starts. O(log n).
    pub fn line_start(&self, line: usize) -> Result<usize, TextError> {
        self.check_line(line)?;
        // Invariant: line <= newline_count <= crop's line_len, so crop's
        // byte_of_line cannot panic, and for line <= newline_count it returns
        // the offset just after the line-th '\n'.
        Ok(self.rope.byte_of_line(line))
    }

    /// Byte range of `line`'s content, excluding its terminator. O(log n).
    pub fn line_range(&self, line: usize) -> Result<Range<usize>, TextError> {
        let full = self.line_range_with_terminator(line)?;
        let end = full.end - self.terminator_len_at(full.clone());
        Ok(full.start..end)
    }

    /// [`Text::line_range`] of each of `lines` (ascending), or `None` for a
    /// line past the last, found in one forward pass from the first line's
    /// start: O(log n + bytes up to the last line's end). For runs of
    /// nearby lines, such as output just appended.
    pub(crate) fn line_ranges(&self, lines: &[usize]) -> Vec<Option<Range<usize>>> {
        debug_assert!(lines.is_sorted(), "lines in ascending order");
        let mut out = Vec::with_capacity(lines.len());
        let mut want = lines.iter().copied().peekable();
        let first = want.peek().copied();
        if let Some((first, Ok(mut start))) = first.map(|f| (f, self.line_start(f))) {
            let (mut line, mut at, mut cr) = (first, start, false);
            'scan: for chunk in self.byte_chunks(start..self.byte_len()) {
                for &b in chunk {
                    if b == b'\n' {
                        // A '\r' just before the '\n', inside the line,
                        // is part of its terminator.
                        let end = if cr && at > start { at - 1 } else { at };
                        while want.next_if_eq(&line).is_some() {
                            out.push(Some(start..end));
                        }
                        if want.peek().is_none() {
                            break 'scan;
                        }
                        (line, start) = (line + 1, at + 1);
                    }
                    cr = b == b'\r';
                    at += 1;
                }
            }
            // The last line, without a terminator.
            while want.next_if_eq(&line).is_some() {
                out.push(Some(start..at));
            }
        }
        out.resize(lines.len(), None);
        out
    }

    /// Byte range of `line` including its terminator, if any. The ranges of
    /// all lines tile `0..byte_len()` without gaps. O(log n).
    pub fn line_range_with_terminator(&self, line: usize) -> Result<Range<usize>, TextError> {
        let start = self.line_start(line)?;
        let end = if line + 1 < self.line_count() {
            self.rope.byte_of_line(line + 1)
        } else {
            self.byte_len()
        };
        Ok(start..end)
    }

    /// `line`'s content, excluding its terminator.
    pub fn line(&self, line: usize) -> Result<TextSlice<'_>, TextError> {
        let range = self.line_range(line)?;
        Ok(TextSlice {
            slice: self.rope.byte_slice(range),
        })
    }

    /// `line` including its terminator, if any.
    pub fn line_with_terminator(&self, line: usize) -> Result<TextSlice<'_>, TextError> {
        let range = self.line_range_with_terminator(line)?;
        Ok(TextSlice {
            slice: self.rope.byte_slice(range),
        })
    }

    fn check_line(&self, line: usize) -> Result<(), TextError> {
        let line_count = self.line_count();
        if line >= line_count {
            return Err(TextError::LineOutOfBounds { line, line_count });
        }
        Ok(())
    }

    /// Length of the terminator ending `full` (0, 1, or 2). `full` must be a
    /// line range with terminator produced by this text.
    fn terminator_len_at(&self, full: Range<usize>) -> usize {
        if full.is_empty() || self.rope.byte(full.end - 1) != b'\n' {
            return 0;
        }
        if full.end - full.start >= 2 && self.rope.byte(full.end - 2) == b'\r' {
            2
        } else {
            1
        }
    }

    // ----------------------------------------------------------------------
    // Content access
    // ----------------------------------------------------------------------

    /// A borrowed view of `range`. O(log n).
    pub fn slice(&self, range: Range<usize>) -> Result<TextSlice<'_>, TextError> {
        self.check_range(&range)?;
        Ok(TextSlice {
            slice: self.rope.byte_slice(range),
        })
    }

    /// The whole text as a slice.
    pub fn as_slice(&self) -> TextSlice<'_> {
        TextSlice {
            slice: self.rope.byte_slice(..),
        }
    }

    /// Iterates the text's chunks in order. Never yields an empty string.
    pub fn chunks(&self) -> Chunks<'_> {
        Chunks {
            inner: self.rope.chunks(),
        }
    }

    // ----------------------------------------------------------------------
    // Mutation (crate-private)
    // ----------------------------------------------------------------------

    /// Inserts `s` at `offset`. O(log n + |s|). On error the text is unchanged.
    pub(crate) fn insert(&mut self, offset: usize, s: &str) -> Result<(), TextError> {
        self.check_offset(offset)?;
        if !s.is_empty() {
            self.rope.insert(offset, s);
        }
        Ok(())
    }

    /// Deletes `range`. O(log n). On error the text is unchanged.
    pub(crate) fn delete(&mut self, range: Range<usize>) -> Result<(), TextError> {
        self.check_range(&range)?;
        if !range.is_empty() {
            self.rope.delete(range);
        }
        Ok(())
    }

    /// Replaces `range` with `s`. O(log n + |s|). On error the text is
    /// unchanged.
    pub(crate) fn replace(&mut self, range: Range<usize>, s: &str) -> Result<(), TextError> {
        self.check_range(&range)?;
        if !range.is_empty() || !s.is_empty() {
            self.rope.replace(range, s);
        }
        Ok(())
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Self {
        Self {
            rope: Rope::from(s),
        }
    }
}

impl From<String> for Text {
    fn from(s: String) -> Self {
        Self {
            rope: Rope::from(s),
        }
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.rope, f)
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.rope, f)
    }
}

/// Content equality. O(n).
impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.rope == other.rope
    }
}

impl Eq for Text {}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.rope == *other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.rope == **other
    }
}

/// Builds a [`Text`] by appending pieces, e.g. while streaming a file.
#[derive(Default)]
pub struct TextBuilder {
    builder: RopeBuilder,
}

impl TextBuilder {
    pub fn new() -> Self {
        Self {
            builder: RopeBuilder::new(),
        }
    }

    pub fn append(&mut self, s: &str) -> &mut Self {
        self.builder.append(s);
        self
    }

    pub fn build(self) -> Text {
        Text {
            rope: self.builder.build(),
        }
    }
}

/// A borrowed range of a [`Text`].
#[derive(Clone, Copy)]
pub struct TextSlice<'a> {
    slice: RopeSlice<'a>,
}

impl<'a> TextSlice<'a> {
    pub fn len(&self) -> usize {
        self.slice.byte_len()
    }

    pub fn is_empty(&self) -> bool {
        self.slice.is_empty()
    }

    /// Iterates the slice's chunks in order. Never yields an empty string.
    pub fn chunks(&self) -> Chunks<'a> {
        Chunks {
            inner: self.slice.chunks(),
        }
    }
}

/// The rest of a [`ByteChunks`] range past which its chunks come from one
/// slice iterator, not a lookup each: two of crop's 2 KiB leaves.
const MIDDLE_MIN: usize = 4096;

/// [`Text::byte_chunks`]: the bytes of a range, chunk by chunk.
#[derive(Clone)]
pub struct ByteChunks<'a> {
    text: &'a Text,
    /// The next byte to yield.
    at: usize,
    end: usize,
    /// Once the first chunk is out and the range goes on: the chunks from
    /// `at` (a chunk boundary, so a char boundary) to the last char
    /// boundary at or before `end`.
    /// Boxed: most ranges (a tree-sitter node's) never need it, and a
    /// small iterator is cheaper to make.
    middle: Option<Box<crop::iter::Chunks<'a>>>,
}

impl fmt::Debug for ByteChunks<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByteChunks")
            .field("at", &self.at)
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

impl<'a> Iterator for ByteChunks<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        while self.at < self.end {
            if let Some(middle) = &mut self.middle {
                match middle.next() {
                    Some(chunk) if !chunk.is_empty() => {
                        self.at += chunk.len();
                        return Some(chunk.as_bytes());
                    }
                    Some(_) => continue,
                    // The middle is out; a tail inside a char is left.
                    None => self.middle = None,
                }
            }
            let (chunk, start) = self.text.chunk_containing(self.at)?;
            let bytes = chunk.as_bytes();
            let slice = &bytes[self.at - start..bytes.len().min(self.end - start)];
            self.at += slice.len();
            // Worth a slice iterator (its descent and allocation are a
            // few lookups' cost) only for more than a few chunks.
            if self.end - self.at > MIDDLE_MIN && self.at == start + bytes.len() {
                let aligned = self.text.floor_char_boundary(self.end);
                let chunks = self.text.rope.byte_slice(self.at..aligned).chunks();
                self.middle = Some(Box::new(chunks));
            }
            return Some(slice);
        }
        None
    }
}

impl fmt::Display for TextSlice<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.slice, f)
    }
}

impl fmt::Debug for TextSlice<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.slice, f)
    }
}

impl PartialEq<str> for TextSlice<'_> {
    fn eq(&self, other: &str) -> bool {
        self.slice == *other
    }
}

impl PartialEq<&str> for TextSlice<'_> {
    fn eq(&self, other: &&str) -> bool {
        self.slice == **other
    }
}

/// Iterator over a text's chunks. Double-ended; never yields `""`.
#[derive(Clone)]
pub struct Chunks<'a> {
    inner: crop::iter::Chunks<'a>,
}

impl<'a> Iterator for Chunks<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.find(|c| !c.is_empty())
    }
}

impl DoubleEndedIterator for Chunks<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner.by_ref().rev().find(|c| !c.is_empty())
    }
}
