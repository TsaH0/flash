//! The cursor word's other occurrences (`cursor-word`, owner request
//! 2026-11-29): once the primary cursor has rested on a word in normal
//! mode for [`DELAY`], the renderer underlays that word's other whole-word
//! matches in visible text with `ui.cursor-word`. They stay while the
//! cursor, the text and the mode stay; any change hides them at once and
//! starts the pause again.
//!
//! The key path only notes the time: the word is read and its pattern
//! compiled when the pause ends ([`Editor::tick_at`]), and the renderer
//! searches only the visible windows, as for search matches.

use std::time::Duration;

use super::{Editor, ModeId, OptionId, OptionValue, ViewId};
use crate::search::{Matcher, escape};
use crate::{Revision, Timestamp};

/// How long the cursor rests before the occurrences show.
pub(crate) const DELAY: Duration = Duration::from_millis(200);
/// Longer words are not looked for (bytes).
const MAX_WORD: usize = 128;

#[derive(Clone, Debug)]
pub(super) struct Occurrence {
    view: ViewId,
    revision: Revision,
    at: usize,
    due: Timestamp,
    /// Set once the pause has ended on a word.
    matcher: Option<Matcher>,
}

/// Helix's `char_is_word`, as `*` uses.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Editor {
    /// After an event that moved, edited, or changed mode: what showed is
    /// gone, and the pause starts again if the focused view is in normal
    /// mode with `cursor-word` on.
    pub(super) fn schedule_occurrences(&mut self) {
        self.occurrence = self.focus.and_then(|view| {
            let (v, doc) = self.view_document(view)?;
            let on = self
                .options
                .get(OptionId::CURSOR_WORD, Some(view), Some(v.doc()))
                != Some(OptionValue::Bool(false));
            (on && self.input_mode() == ModeId::NORMAL).then_some(())?;
            Some(Occurrence {
                view,
                revision: doc.revision(),
                at: self.cursor_position(view)?,
                due: self.now.saturating_add(DELAY),
                matcher: None,
            })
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

    /// The whole-word pattern of the word under the focused view's cursor,
    /// once the pause has ended and while it is current.
    pub fn cursor_occurrences(&self) -> Option<&Matcher> {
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
        let Some(word) = self.word_at(o.view, o.at) else {
            return false;
        };
        o.matcher = Matcher::new(&format!(r"\b{}\b", escape(&word))).ok();
        let shown = o.matcher.is_some();
        if shown {
            self.occurrence = Some(o);
        }
        shown
    }

    /// The word around byte `at` of `view`'s text, if `at` is on a word
    /// character and the word is at most [`MAX_WORD`] bytes.
    fn word_at(&self, view: ViewId, at: usize) -> Option<String> {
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
        (!cut && b - a <= MAX_WORD).then(|| s[a..b].to_owned())
    }
}
