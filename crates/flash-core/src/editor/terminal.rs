//! Terminal buffers (Stage 13d-2 D6, D7): a plugin-owned, read-only,
//! pathless buffer with a [`TermScreen`] the frontend's emulator keeps
//! current. Its panes draw the screen; in the `terminal` mode an unbound
//! key, a paste, or the keys of an abandoned sequence go to the program
//! as [`Request::TerminalInput`]. Closing the buffer (its owner unloading
//! included) asks the frontend to end the program
//! ([`Request::TerminalClose`]).

use super::mode::ModeId;
use super::scratch::ScratchSpec;
use super::{DocumentId, Editor, EditorError, Effects, KeyEvent, Owner, Request, ViewId};
use crate::term::{TermScreen, encode_key, encode_paste};
use crate::text::Text;

/// Terminals open at once, in all, and per plugin.
pub const MAX_TERMINALS: usize = 32;
pub const MAX_TERMINALS_PER_OWNER: usize = 8;

impl Editor {
    /// A new terminal buffer for `owner`, named `title`, with a blank
    /// `cols × rows` screen until its program draws.
    pub fn open_terminal(
        &mut self,
        owner: Owner,
        title: &str,
        (cols, rows): (u16, u16),
    ) -> Result<DocumentId, EditorError> {
        if self.terminals.len() >= MAX_TERMINALS {
            return Err(EditorError::Plugin("at most 32 terminals"));
        }
        let theirs = self
            .terminals
            .keys()
            .filter(|&d| self.scratch_owner(d) == Some(owner))
            .count();
        if theirs >= MAX_TERMINALS_PER_OWNER {
            return Err(EditorError::Plugin("at most 8 terminals per plugin"));
        }
        let doc = self.open_scratch(
            owner,
            ScratchSpec {
                name: title.to_owned(),
                text: Text::from(""),
                language: None,
                read_only: true,
                listed: false,
            },
        )?;
        self.terminals
            .insert(doc, TermScreen::blank(cols.max(1), rows.max(1)));
        Ok(doc)
    }

    /// Whether `doc` is a terminal.
    pub fn is_terminal(&self, doc: DocumentId) -> bool {
        self.terminals.contains_key(doc)
    }

    /// Terminal `doc`'s screen.
    pub fn terminal_screen(&self, doc: DocumentId) -> Option<&TermScreen> {
        self.terminals.get(doc)
    }

    /// Replaces terminal `doc`'s screen (the frontend's emulator drew).
    pub fn set_terminal_screen(&mut self, doc: DocumentId, screen: TermScreen) -> Effects {
        match self.terminals.get_mut(doc) {
            Some(s) => {
                *s = screen;
                Effects {
                    markers: true,
                    ..Effects::default()
                }
            }
            None => Effects::default(),
        }
    }

    /// Every terminal and the size of the first pane showing it (tiles
    /// first, then panels), for the frontend to size its program to.
    pub fn terminal_sizes(&self) -> Vec<(DocumentId, u16, u16)> {
        let mut out: Vec<(DocumentId, u16, u16)> = Vec::new();
        for &(view, rect) in self.tiles.iter().chain(self.panel_panes.iter()) {
            let Some(v) = self.views.get(view) else {
                continue;
            };
            if self.terminals.contains_key(v.doc) && !out.iter().any(|(d, _, _)| *d == v.doc) {
                out.push((v.doc, rect.width.max(1), rect.height.max(1)));
            }
        }
        out
    }

    /// Sends `bytes` to terminal `doc`'s program.
    pub fn terminal_send(&mut self, doc: DocumentId, bytes: Vec<u8>) -> Effects {
        if !self.terminals.contains_key(doc) || bytes.is_empty() {
            return Effects::default();
        }
        // Consecutive input for one terminal goes as one write.
        if let Some(Request::TerminalInput { doc: d, bytes: b }) = self.requests.last_mut()
            && *d == doc
        {
            b.extend_from_slice(&bytes);
        } else {
            self.requests.push(Request::TerminalInput { doc, bytes });
        }
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// Ends terminal `doc`'s program; its buffer stays, showing the last
    /// screen (`ed:terminal_kill`).
    pub fn terminal_kill(&mut self, doc: DocumentId) -> Effects {
        if !self.terminals.contains_key(doc) {
            return Effects::default();
        }
        self.requests.push(Request::TerminalClose { doc });
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// Focuses `view`, a terminal pane, taking keys for its program.
    pub fn terminal_enter(&mut self, view: ViewId) -> Effects {
        let Some(v) = self.views.get(view) else {
            return Effects::default();
        };
        if !self.terminals.contains_key(v.doc) {
            return self.notify("not a terminal");
        }
        if self.set_focus(view).is_err() {
            return Effects::default();
        }
        let fx = self.set_mode(view, ModeId::TERMINAL);
        Effects {
            selection: true,
            ..fx
        }
    }

    /// The focused terminal, if the focused pane shows one.
    fn focused_terminal(&self) -> Option<DocumentId> {
        let v = self.views.get(self.focus?)?;
        self.terminals.contains_key(v.doc).then_some(v.doc)
    }

    /// `keys` sent to the focused terminal, encoded (a key with no
    /// encoding is skipped).
    pub(crate) fn terminal_keys(&mut self, keys: &[KeyEvent]) -> Effects {
        let Some(doc) = self.focused_terminal() else {
            return Effects::default();
        };
        let app_cursor = self.terminals.get(doc).is_some_and(|s| s.app_cursor);
        let mut bytes = Vec::new();
        for &k in keys {
            if let Some(b) = encode_key(k, app_cursor) {
                bytes.extend_from_slice(&b);
            }
        }
        self.terminal_send(doc, bytes)
    }

    /// A paste into the focused terminal, if it takes keys.
    pub(crate) fn terminal_paste(&mut self, text: &str) -> Option<Effects> {
        let view = self.focus?;
        if self.views.get(view)?.mode != ModeId::TERMINAL {
            return None;
        }
        let doc = self.focused_terminal()?;
        let bracketed = self.terminals.get(doc).is_some_and(|s| s.bracketed_paste);
        Some(self.terminal_send(doc, encode_paste(text, bracketed)))
    }

    /// Part of closing a document: a terminal's program goes.
    pub(crate) fn forget_terminal(&mut self, doc: DocumentId) {
        if self.terminals.remove(doc).is_some() {
            self.requests.push(Request::TerminalClose { doc });
        }
    }
}

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;
