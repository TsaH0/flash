//! The cursor word's other occurrences (`cursor-word`, owner request
//! 2026-11-29): once the primary cursor has rested on a word in normal
//! mode for [`DELAY`], the renderer underlays that word's other whole-word
//! matches in visible text with `ui.cursor-word`. They stay while the
//! cursor remains on the same word instance and the text and mode stay;
//! moving off the word, editing, or leaving normal mode hides them at once
//! and starts the pause again.
//!
//! The key path only notes the time (or keeps the active word without
//! flicker when moving within the same word span): when the pause ends
//! ([`Editor::tick_at`]), the word is captured into a [`WordOccurrence`]
//! that searches only the visible window with SIMD substring scanning
//! (`memchr::memmem`) instead of compiling a regex.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use super::{Editor, ModeId, OptionId, OptionValue, ViewId};
use crate::search::escape;
use crate::{Revision, Text, Timestamp};

/// How long the cursor rests before the occurrences show (one 60 Hz frame).
pub(crate) const DELAY: Duration = Duration::from_millis(16);
/// Longer words are not looked for (bytes).
const MAX_WORD: usize = 128;

/// A whole-word matcher for the cursor word's occurrences.
///
/// Uses SIMD substring search (`memchr::memmem`) with whole-word boundary
/// checks directly on the visible text span, avoiding regex compilation
/// and large look-around overruns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WordOccurrence {
    word: Arc<str>,
    pattern: Arc<str>,
}

impl WordOccurrence {
    fn new(word: String) -> Self {
        let pattern: Arc<str> = format!(r"\b{}\b", escape(&word)).into();
        Self {
            word: word.into(),
            pattern,
        }
    }

    /// The exact word being matched.
    pub fn word(&self) -> &str {
        &self.word
    }

    /// The equivalent whole-word regex pattern (`\b<escaped>\b`).
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// Whole-word matches of `self.word()` intersecting `span` in `text`,
    /// in ascending byte order. O(span bytes + word length).
    pub fn find_in_span(&self, text: &Text, span: Range<usize>) -> Vec<Range<usize>> {
        let word_len = self.word.len();
        if word_len == 0 || span.is_empty() || span.start >= text.byte_len() {
            return Vec::new();
        }
        let span_end = span.end.min(text.byte_len());
        let margin = word_len + 4;
        let read_start = text.floor_char_boundary(span.start.saturating_sub(margin));
        let read_end = text.floor_char_boundary(span_end.saturating_add(margin).min(text.byte_len()));
        if read_start >= read_end {
            return Vec::new();
        }
        // Fast path: when the whole read window lies in a single rope chunk,
        // scan the borrowed chunk slice directly with zero allocation.
        if let Some((chunk, chunk_start)) = text.chunk_containing(read_start) {
            let chunk_end = chunk_start + chunk.len();
            if chunk_start <= read_start && chunk_end >= read_end {
                let haystack = &chunk[read_start - chunk_start..read_end - chunk_start];
                return self.scan_haystack(haystack, read_start, span.start..span_end);
            }
        }
        let Ok(slice) = text.slice(read_start..read_end) else {
            return Vec::new();
        };
        let owned = slice.to_string();
        self.scan_haystack(&owned, read_start, span.start..span_end)
    }

    fn scan_haystack(
        &self,
        haystack: &str,
        base: usize,
        span: Range<usize>,
    ) -> Vec<Range<usize>> {
        let word_bytes = self.word.as_bytes();
        let word_len = word_bytes.len();
        let finder = memchr::memmem::Finder::new(word_bytes);
        let bytes = haystack.as_bytes();
        let mut out = Vec::new();
        let mut pos = 0;
        while let Some(rel) = finder.find(&bytes[pos..]) {
            let m_start = pos + rel;
            let abs_start = base + m_start;
            if abs_start >= span.end {
                break;
            }
            let m_end = m_start + word_len;
            let abs_end = base + m_end;
            if abs_end > span.start
                && haystack.is_char_boundary(m_start)
                && haystack.is_char_boundary(m_end)
            {
                let before_ok = !haystack[..m_start]
                    .chars()
                    .next_back()
                    .is_some_and(is_word);
                let after_ok = !haystack[m_end..].chars().next().is_some_and(is_word);
                if before_ok && after_ok {
                    out.push(abs_start..abs_end);
                    pos = m_end;
                    continue;
                }
            }
            pos = m_start + 1;
        }
        out
    }
}

#[derive(Clone, Debug)]
pub(super) struct Occurrence {
    view: ViewId,
    revision: Revision,
    at: usize,
    due: Timestamp,
    /// Byte span of the word instance at `at`, once resolved.
    word_range: Option<Range<usize>>,
    /// Set once the pause has ended on a word.
    matcher: Option<WordOccurrence>,
}

/// Helix's `char_is_word`, as `*` uses.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Editor {
    /// After an event that moved, edited, or changed mode: if the cursor
    /// stayed inside the same already-highlighted word instance in normal
    /// mode without editing, keep it active with zero flicker; otherwise
    /// hide what showed and start the pause again.
    pub(super) fn schedule_occurrences(&mut self) {
        let Some(view) = self.focus else {
            self.occurrence = None;
            return;
        };
        let Some((v, doc)) = self.view_document(view) else {
            self.occurrence = None;
            return;
        };
        let on = self
            .options
            .get(OptionId::CURSOR_WORD, Some(view), Some(v.doc()))
            != Some(OptionValue::Bool(false));
        if !on || self.input_mode() != ModeId::NORMAL {
            self.occurrence = None;
            return;
        }
        let revision = doc.revision();
        let Some(at) = self.cursor_position(view) else {
            self.occurrence = None;
            return;
        };
        // Zero-flicker persistence when moving within the same word instance.
        if let Some(prev) = self.occurrence.as_mut()
            && prev.view == view
            && prev.revision == revision
            && prev.matcher.is_some()
            && prev
                .word_range
                .as_ref()
                .is_some_and(|r| r.contains(&at))
        {
            prev.at = at;
            return;
        }
        self.occurrence = Some(Occurrence {
            view,
            revision,
            at,
            due: self.now.saturating_add(DELAY),
            word_range: None,
            matcher: None,
        });
    }

    /// When the pause ends, if one is under way.
    pub(super) fn occurrence_deadline(&self) -> Option<Timestamp> {
        self.occurrence
            .as_ref()
            .filter(|o| o.matcher.is_none())
            .map(|o| o.due)
    }

    /// Whether what `o` was made for is still what is shown.
    fn occurrence_current(&self, o: &Occurrence) -> bool {
        self.focus == Some(o.view)
            && self.input_mode() == ModeId::NORMAL
            && self.cursor_position(o.view) == Some(o.at)
            && self
                .view_document(o.view)
                .is_some_and(|(_, d)| d.revision() == o.revision)
    }

    /// The whole-word matcher of the word under the focused view's cursor,
    /// once the pause has ended and while it is current.
    pub fn cursor_occurrences(&self) -> Option<&WordOccurrence> {
        let o = self.occurrence.as_ref()?;
        let m = o.matcher.as_ref()?;
        self.occurrence_current(o).then_some(m)
    }

    /// Ends the pause due by `now`: reads the word under the cursor.
    /// Whether occurrences now show.
    pub(super) fn fire_occurrence(&mut self, now: Timestamp) -> bool {
        let Some(mut o) = self
            .occurrence
            .take_if(|o| o.matcher.is_none() && o.due <= now)
        else {
            return false;
        };
        if !self.occurrence_current(&o) {
            return false;
        }
        let Some((word, range)) = self.word_at(o.view, o.at) else {
            return false;
        };
        o.word_range = Some(range);
        o.matcher = Some(WordOccurrence::new(word));
        self.occurrence = Some(o);
        true
    }

    /// The word around byte `at` of `view`'s text and its byte range, if
    /// `at` is on a word character and the word is at most [`MAX_WORD`] bytes.
    fn word_at(&self, view: ViewId, at: usize) -> Option<(String, Range<usize>)> {
        let text = self.view_document(view)?.1.text();
        let start = text.floor_char_boundary(at.saturating_sub(MAX_WORD));
        let end = text.floor_char_boundary(at.saturating_add(MAX_WORD + 4).min(text.byte_len()));
        let s = text.slice(start..end).ok()?.to_string();
        let i = at.checked_sub(start)?;
        if !s.get(i..)?.chars().next().is_some_and(is_word) {
            return None;
        }
        let a = s[..i].trim_end_matches(is_word).len();
        let b = s.len() - s[i..].trim_start_matches(is_word).len();
        // A word running past what was read is too long.
        let cut = (a == 0 && start > 0) || (b == s.len() && end < text.byte_len());
        (!cut && b - a <= MAX_WORD).then(|| (s[a..b].to_owned(), (start + a)..(start + b)))
    }
}
