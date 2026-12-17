//! The pending-key state for plugins: what has been typed of an unfinished
//! key sequence and what may follow it, and the `pending` event that says
//! when to show it.
//!
//! A sequence pending for `which-key-ms` sends `Pending { active: true }`
//! once. While it is shown, each key that extends it sends another at
//! once (a menu that is up stays up), and the key that ends it sends
//! `Pending { active: false }`. Nothing is timed unless a hook wants the
//! kind.

use super::hooks::EditorEvent;
use super::{Editor, EventKinds, KeyEvent, KeySeq, OptionId, OptionValue, Timestamp};

/// One key that may follow the pending sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Continuation {
    pub key: KeyEvent,
    /// The command it runs, and its doc; `None` for a prefix only.
    pub command: Option<(String, String)>,
    /// What the command is given.
    pub arg: Option<String>,
    /// It is itself a prefix (more keys may follow it).
    pub prefix: bool,
}

/// The sequence typed so far and what may follow it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingKeys {
    pub keys: Vec<KeyEvent>,
    pub next: Vec<Continuation>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WhichKey {
    /// The sequence last sent as active.
    sent: Option<KeySeq>,
}

impl Editor {
    /// The pending key sequence and its continuations, if one is pending.
    pub fn pending_keys(&self) -> Option<PendingKeys> {
        let keys = self.keymap.pending();
        if keys.is_empty() {
            return None;
        }
        let next = self
            .keymap
            .continuations()
            .into_iter()
            .map(|(key, action, prefix)| Continuation {
                key,
                arg: action
                    .as_ref()
                    .and_then(|a| a.arg.as_deref().map(str::to_owned)),
                command: action.and_then(|a| {
                    let info = self.commands.info(a.command)?;
                    Some((info.name.to_owned(), info.doc.to_owned()))
                }),
                prefix,
            })
            .collect();
        Some(PendingKeys {
            keys: keys.to_vec(),
            next,
        })
    }

    fn which_key_ns(&self) -> u64 {
        match self.options.get(OptionId::WHICH_KEY_MS, None, None) {
            Some(OptionValue::Int(ms)) => u64::try_from(ms).unwrap_or(0) * 1_000_000,
            _ => 500_000_000,
        }
    }

    /// Whether plugins were told to show the pending sequence.
    pub(crate) fn pending_keys_shown(&self) -> bool {
        self.which_key.sent.is_some()
    }

    /// When the pending sequence is to be shown, if a hook wants it and it
    /// is not shown yet.
    pub(crate) fn pending_keys_deadline(&self) -> Option<Timestamp> {
        if !self.hooks_want(EventKinds::PENDING) || self.which_key.sent.is_some() {
            return None;
        }
        let since = self.keymap.pending_since()?;
        Some(Timestamp::from_nanos(
            since.as_nanos().saturating_add(self.which_key_ns()),
        ))
    }

    /// Sends the pending sequence as active if it has been pending long
    /// enough by `now`.
    pub(crate) fn fire_pending_keys(&mut self, now: Timestamp) {
        if self.pending_keys_deadline().is_some_and(|due| due <= now) {
            self.which_key.sent = Some(self.keymap.pending().iter().copied().collect());
            self.emit(EditorEvent::Pending { active: true });
        }
    }

    /// After an operation: a shown sequence that was extended is sent again,
    /// one that ended is sent as inactive.
    pub(crate) fn note_pending_keys(&mut self) {
        let Some(sent) = self.which_key.sent.as_ref() else {
            return;
        };
        let now = self.keymap.pending();
        if sent.as_slice() == now {
            return;
        }
        if now.is_empty() || !self.hooks_want(EventKinds::PENDING) {
            self.which_key.sent = None;
            self.emit(EditorEvent::Pending { active: false });
        } else {
            self.which_key.sent = Some(now.iter().copied().collect());
            self.emit(EditorEvent::Pending { active: true });
        }
    }
}
