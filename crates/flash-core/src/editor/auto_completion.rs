//! Automatic LSP completion (owner request, built with Stage 11b-2;
//! DECISIONS 085): with `auto-completion` on, typing in insert mode asks
//! the server after `auto-completion-delay-ms` without another key.
//!
//! The core has no clock: the pause is a deadline the frontend waits for
//! ([`Editor::deadline`]) and reports with [`Editor::tick_at`]; an event
//! arriving after it fires it first ([`Editor::handle_at`]), so a replay
//! makes the same requests at the same times. Replies go through the
//! usual stale rule (DECISIONS 062): session, focus and mode; a list that
//! arrives after more of the same word was typed is re-filtered to it.

use std::time::Duration;

use super::mode::ModeId;
use super::options::{OptionId, OptionValue};
use super::{DocumentId, Editor, Effects, Event, ViewId};
use crate::document::{Revision, Timestamp};
use crate::lsp::CallKind;
use crate::motion::word::{Category, category};
use crate::text::Direction;

/// Word graphemes before the cursor needed to ask (Helix's default
/// `completion-trigger-len`).
const TRIGGER_LEN: usize = 2;

/// A completion to ask for once typing pauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AutoCompletion {
    view: ViewId,
    doc: DocumentId,
    revision: Revision,
    /// The primary cursor after the last key.
    at: usize,
    due: Timestamp,
}

impl Editor {
    /// When the editor next needs [`tick_at`](Self::tick_at), for example
    /// to expire a key prefix or a yank flash.
    pub fn deadline(&self) -> Option<Timestamp> {
        let prefix = self.keymap.pending_deadline(self.sequence_timeout_ns());
        [
            self.auto_completion.map(|a| a.due),
            prefix,
            self.occurrence_deadline(),
            self.picker_requery.map(|(_, due)| due),
            self.yank_flash
                .as_ref()
                .map(|flash| flash.next_frame(self.now)),
            self.timer_deadline(),
            self.toast_deadline(),
            self.pending_keys_deadline(),
            self.language_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Tells the editor the time is `now` with no event: whatever is due
    /// happens (an automatic completion is asked for).
    pub fn tick_at(&mut self, now: Timestamp) -> Effects {
        self.now = self.now.max(now);
        let mut fx = self.delivering(|ed| ed.fire_due(now));
        fx.requests = !self.requests.is_empty();
        fx
    }

    /// Asks the completion due by `now`, if it is still for what is shown:
    /// its view focused in insert mode, its document at the same revision,
    /// one cursor where it was, and no call outstanding but a completion
    /// (which the new ask replaces: its answer would be stale anyway;
    /// review of `8fb3eda`).
    pub(crate) fn fire_due(&mut self, now: Timestamp) -> Effects {
        self.fire_timers(now);
        // Each frame of its fade is drawn; it ends at `due`.
        let yank_flash = self.yank_flash.take_if(|f| f.due <= now).is_some()
            || self.yank_flash.as_ref().is_some_and(|f| f.fading(now));
        let mut fx = self.fire_prefix(now).or(self.fire_picker_requery(now));
        fx.yank_flash |= yank_flash;
        fx.message |= self.fire_toasts(now);
        self.fire_pending_keys(now);
        self.fire_language(now);
        fx.cursor_word |= self.fire_occurrence(now);
        let Some(a) = self.auto_completion.take_if(|a| a.due <= now) else {
            return fx;
        };
        let current = self.prompt.is_none()
            && self.focus == Some(a.view)
            && self
                .lsp_call
                .as_ref()
                .is_none_or(|c| *c.kind() == CallKind::Completion)
            && self
                .views
                .get(a.view)
                .is_some_and(|v| v.doc == a.doc && v.mode == ModeId::INSERT)
            && self.documents.get(a.doc).is_some_and(|d| {
                d.revision() == a.revision
                    && d.selection(a.view).is_some_and(|s| s.ranges().len() == 1)
            })
            && self.cursor_position(a.view) == Some(a.at);
        if !current {
            return fx;
        }
        fx.or(self.lsp_request_as(a.view, CallKind::Completion, true))
    }

    /// An ambiguous key prefix whose sequence timeout has passed by `now`
    /// runs its own action, as the next key would have run it (owner
    /// audit: with no next key it never ran). Only in the mode it is
    /// pending in.
    fn fire_prefix(&mut self, now: Timestamp) -> Effects {
        let Some(mode) = self.keymap.pending_mode() else {
            return Effects::default();
        };
        let here =
            mode == self.input_mode() || (mode == ModeId::COMPLETION && self.completion_open());
        if !here {
            return Effects::default();
        }
        let timeout = self.sequence_timeout_ns();
        let expired = self.keymap.expire(mode, now, timeout);
        // A terminal pane's sequence that timed out unbound: its keys go
        // to the program (Stage 13d-2 D7: `esc` alone, after the pause).
        let dropped = self.keymap.take_dropped();
        if self.modes.flags(mode).terminal_unbound && !dropped.is_empty() {
            let mut fx = self.terminal_keys(&dropped);
            fx.pending = true;
            return fx;
        }
        let Some(action) = expired else {
            return Effects::default();
        };
        let mut fx = self.run_action(&action);
        fx.pending = true;
        fx
    }

    /// After `event`: a key that changed the text (`typed`) in insert
    /// mode, with the option on, a server session, one cursor and a word
    /// of [`TRIGGER_LEN`] graphemes before it, starts the pause again;
    /// any other key or a paste ends it. Resizes leave it.
    pub(crate) fn note_auto_completion(&mut self, event: &Event, typed: bool) {
        let accepted = std::mem::take(&mut self.completion_accepted);
        match event {
            Event::Resize { .. } | Event::Focus { .. } => return,
            Event::Key(_) | Event::Paste { .. } => self.auto_completion = None,
        }
        if !typed || accepted || !matches!(event, Event::Key(_)) {
            return;
        }
        self.auto_completion = self.auto_completion_after_typing();
        self.plugins.auto_completion = self.acting();
    }

    /// Forgets a pending automatic ask for `view` (it left insert mode).
    pub(crate) fn drop_auto_completion(&mut self, view: ViewId) {
        if self.auto_completion.is_some_and(|a| a.view == view) {
            self.auto_completion = None;
        }
    }

    fn auto_completion_after_typing(&self) -> Option<AutoCompletion> {
        let view = self.focus?;
        let v = self.views.get(view)?;
        if v.mode != ModeId::INSERT || self.prompt.is_some() {
            return None;
        }
        let doc = v.doc;
        let on = self
            .options
            .get(OptionId::AUTO_COMPLETION, Some(view), Some(doc));
        if on != Some(OptionValue::Bool(true)) {
            return None;
        }
        let document = self.documents.get(doc)?;
        let lsp = document.lsp_state()?;
        lsp.session?;
        if document.selection(view)?.ranges().len() != 1 {
            return None;
        }
        let at = self.cursor_position(view)?;
        let text = document.text();
        // Immediate 0ms trigger on server-advertised trigger characters
        // (or `.` / `:` when the server did not advertise any).
        let is_trigger = if !lsp.trigger_characters.is_empty() {
            lsp.trigger_characters.iter().any(|trig| {
                let len = trig.len();
                len > 0
                    && at >= len
                    && text.is_char_boundary(at - len)
                    && text.slice(at - len..at).is_ok_and(|s| s == trig.as_str())
            })
        } else {
            at >= 1
                && text.is_char_boundary(at - 1)
                && text.slice(at - 1..at).is_ok_and(|s| s == "." || s == ":")
        };
        if is_trigger {
            return Some(AutoCompletion {
                view,
                doc,
                revision: document.revision(),
                at,
                due: self.now,
            });
        }
        // If the completion popup is already open and live-filtering kept
        // matching items on screen, avoid redundant roundtrips.
        if self.completion_open() {
            return None;
        }
        let word = text
            .graphemes(at, Direction::Backward)
            .ok()?
            .take(TRIGGER_LEN)
            .take_while(|g| category(g) == Category::Word)
            .count();
        if word < TRIGGER_LEN {
            return None;
        }
        let delay =
            match self
                .options
                .get(OptionId::AUTO_COMPLETION_DELAY_MS, Some(view), Some(doc))
            {
                Some(OptionValue::Int(ms)) => u64::try_from(ms).unwrap_or(0),
                _ => 40,
            };
        Some(AutoCompletion {
            view,
            doc,
            revision: document.revision(),
            at,
            due: self.now.saturating_add(Duration::from_millis(delay)),
        })
    }
}
