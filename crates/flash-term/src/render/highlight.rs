//! The search matches a frame underlines, searched only where text is
//! visible and kept from one frame to the next.
//!
//! Each drawn line (or run of wrapped rows) asks for the matches in its
//! visible window. A window is identified by its document, the document's
//! revision, and what decides its bytes: for a line without wrapping, the
//! byte the drawing starts at, the left column, the width and the tab
//! width; with wrapping, the rows' byte range. The matches of the windows a
//! frame used are kept for the next frame, and dropped when the pattern
//! changes, so an unchanged frame searches nothing.
//!
//! The regex sees the whole text ([`Matcher::find_window`]), so anchors
//! and word boundaries are those search navigation sees.

use std::collections::HashMap;
use std::num::NonZeroU8;
use std::ops::Range as Span;

use flash_core::search::Matcher;
use flash_core::width::grapheme_width;
use flash_core::{Direction, DocumentId, Revision, Text};

/// Bytes read past a window, so a match starting on screen and running
/// past its edge is underlined up to the edge (a longer one is cut); and
/// before it, so one starting before it is underlined where it shows.
pub(super) const OVERRUN: usize = 1024;

/// What identifies a window's bytes: see the module documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Window {
    /// A line drawn from byte `from` at logical column `column`, showing
    /// columns `left..left + width`, up to the line's end `end`.
    Line {
        from: usize,
        column: usize,
        end: usize,
        left: usize,
        width: usize,
        tab: NonZeroU8,
    },
    /// Wrapped rows covering `start..end`.
    Rows { start: usize, end: usize },
}

type Key = (DocumentId, Revision, Window);

#[derive(Debug, Default)]
pub(super) struct Highlights {
    /// The pattern the kept matches are for.
    pattern: Option<String>,
    /// The windows of the last frame, and those of this one.
    last: HashMap<Key, Vec<Span<usize>>>,
    this: HashMap<Key, Vec<Span<usize>>>,
    /// Bytes searched this frame.
    bytes: usize,
}

impl Highlights {
    /// Starts a frame highlighting `matcher`'s matches (or none).
    pub(super) fn begin(&mut self, matcher: Option<&Matcher>) {
        self.bytes = 0;
        let pattern = matcher.map(Matcher::pattern);
        if pattern != self.pattern.as_deref() {
            self.pattern = pattern.map(str::to_owned);
            self.last.clear();
        }
    }

    /// Ends the frame: what it used is kept for the next.
    pub(super) fn end(&mut self) {
        std::mem::swap(&mut self.last, &mut self.this);
        self.this.clear();
    }

    /// Bytes searched by the last frame.
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    /// The matches of `matcher` reaching into `window` of `text` (document
    /// `doc` at `revision`), in order. Searches only if the last frame
    /// did not use this window. O(visible bytes + [`OVERRUN`]) on a miss.
    pub(super) fn matches(
        &mut self,
        matcher: Option<&Matcher>,
        text: &Text,
        doc: DocumentId,
        revision: Revision,
        window: Window,
    ) -> &[Span<usize>] {
        let Some(matcher) = matcher else {
            return &[];
        };
        let key = (doc, revision, window);
        if !self.this.contains_key(&key) {
            let found = match self.last.remove(&key) {
                Some(found) => found,
                None => {
                    let span = bytes_of(text, window);
                    // From up to `OVERRUN` bytes before too, within the
                    // window's line, so a match that starts before the
                    // window (a layout mark or a scrolled-off row inside
                    // it) is underlined where it shows (Stage 10b). A
                    // window drawn from its line's start reads nothing
                    // more. Only matches reaching the window are kept.
                    let line_start = text
                        .line_of_offset(span.start)
                        .and_then(|l| text.line_start(l))
                        .unwrap_or(span.start);
                    let from = text
                        .floor_char_boundary(span.start.saturating_sub(OVERRUN).max(line_start));
                    let read = span.end.saturating_add(OVERRUN).min(text.byte_len());
                    self.bytes += read.saturating_sub(from);
                    let mut found = matcher
                        .find_window(text, from..span.end, OVERRUN)
                        .unwrap_or_default();
                    found.retain(|m| m.end > span.start);
                    found
                }
            };
            self.this.insert(key, found);
        }
        &self.this[&key]
    }
}

/// The bytes `window` covers: for a line, from its start byte to the end
/// of the last grapheme at least partly visible. O(columns from `from` to
/// the right edge).
pub(super) fn bytes_of(text: &Text, window: Window) -> Span<usize> {
    match window {
        Window::Rows { start, end } => start..end,
        Window::Line {
            from,
            column,
            end,
            left,
            width,
            tab,
        } => {
            let right = left.saturating_add(width);
            let (mut column, mut pos) = (column, from);
            if let Ok(graphemes) = text.graphemes(from, Direction::Forward) {
                for g in graphemes {
                    if pos >= end || column >= right {
                        break;
                    }
                    column += grapheme_width(&g, column, tab);
                    pos += g.len();
                }
            }
            from..pos.min(end)
        }
    }
}
