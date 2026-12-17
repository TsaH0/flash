//! Macros, as Helix 25.07.1's `record_macro` and `replay_macro`
//! (`helix-term/src/commands.rs:6555-6629`), except that a replay is one
//! undo step per document.
//!
//! - `Q` starts recording into the selected register (`@` by default).
//!   Every key the user presses is recorded before it is handled; `Q`
//!   again stops, drops its own key, and writes the keys in Helix's
//!   notation: a one-character key as itself, any other as `<name>`.
//!   Pastes are not recorded (Helix records keys only).
//! - A `Q` in a replayed register does nothing (it says so): a replay
//!   never starts or stops a recording.
//! - `q` replays the selected register (`@`) `count` times through the
//!   ordinary key handling. A register already replaying is refused; an
//!   empty register or a bad notation runs nothing. A command's error
//!   does not stop the replay, unless the command says so
//!   ([`Editor::stop_replay`]).
//! - While the outermost replay runs, every document merges its commits
//!   into one history node (see `Document::begin_replay`); searches run
//!   inline whatever the document's size.

use super::{DocumentId, Editor, Effects, Event, KeyCode, KeyError, KeyEvent, key_name, parse_key};
use crate::document::ReplayId;

/// The register `Q` and `q` use unless one is selected.
pub(crate) const MACRO_REGISTER: char = '@';

/// What `feed-keys` replays as: no register's name.
const FED: char = '\0';

/// How deep replays nest.
const MAX_NESTED: usize = 16;

/// A recording in progress.
#[derive(Debug, Clone)]
pub(crate) struct Recording {
    register: char,
    keys: Vec<KeyEvent>,
    /// Whether the status line already said pastes are not recorded.
    paste_noted: bool,
}

/// The macro state of the editor.
#[derive(Debug, Clone, Default)]
pub(crate) struct Macros {
    recording: Option<Recording>,
    /// The registers replaying, outermost first.
    replaying: Vec<char>,
    /// The outermost replay's merge, and the next replay's number.
    replay: Option<ReplayId>,
    next_replay: u64,
    /// The keys left of the replays running are dropped.
    stopped: bool,
    /// Last nonempty status produced during the replay, including nested calls.
    pub(super) last_message: Option<String>,
}

impl Editor {
    /// The register being recorded into, if a recording runs (the status
    /// line shows it).
    pub fn recording(&self) -> Option<char> {
        self.macros.recording.as_ref().map(|r| r.register)
    }

    /// Whether a macro is replaying.
    pub(crate) fn replaying(&self) -> bool {
        !self.macros.replaying.is_empty()
    }

    /// Records `event` if a recording runs and the user (not a replay)
    /// sent it. Called before the event is handled; returns what to say
    /// once it has been (the first paste of a recording is not recorded).
    pub(crate) fn record_event(&mut self, event: &Event) -> Option<&'static str> {
        if self.replaying() {
            return None;
        }
        let recording = self.macros.recording.as_mut()?;
        match event {
            Event::Key(key) => {
                recording.keys.push(*key);
                None
            }
            Event::Paste { .. } if !recording.paste_noted => {
                recording.paste_noted = true;
                Some("a paste is not recorded in the macro (keys only)")
            }
            _ => None,
        }
    }

    /// `Q`: starts recording into the running command's register (`@`),
    /// or stops the recording and writes its keys, without the key that
    /// stopped it.
    pub(crate) fn record_macro(&mut self) -> Effects {
        let selected = self.command_register.take();
        // A replay never starts or stops a recording: a `Q` in a replayed
        // register stopped the user's recording and dropped the real replay
        // key.
        if self.replaying() {
            return self.notify("a replayed macro cannot start or stop recording");
        }
        match self.macros.recording.take() {
            Some(mut recording) => {
                recording.keys.pop();
                let notation = macro_notation(&recording.keys);
                let register = recording.register;
                let message = match self.write_register(register, vec![notation]) {
                    Ok(()) => format!("recorded to register [{register}]"),
                    Err(e) => e.to_string(),
                };
                Effects {
                    mode: true,
                    ..self.notify(message)
                }
            }
            None => {
                let register = selected.unwrap_or(MACRO_REGISTER);
                self.macros.recording = Some(Recording {
                    register,
                    keys: Vec::new(),
                    paste_noted: false,
                });
                Effects {
                    mode: true,
                    ..self.notify(format_args!("recording to register [{register}]"))
                }
            }
        }
    }

    /// `q`: replays the running command's register (`@`) `count` times.
    pub(crate) fn replay_macro(&mut self, count: usize) -> Effects {
        let register = self.command_register.take().unwrap_or(MACRO_REGISTER);
        if self.macros.replaying.contains(&register) {
            return self.notify(format_args!(
                "cannot replay [{register}]: already replaying it"
            ));
        }
        let Some(view) = self.focus else {
            return Effects::default();
        };
        let text = match self.read_register(register, view) {
            Ok(mut values) if values.len() == 1 => values.pop().unwrap(),
            Ok(values) if !values.is_empty() => {
                return self.notify(format_args!("register [{register}] must contain one macro"));
            }
            Ok(_) => String::new(),
            Err(e) => return self.notify(e),
        };
        if text.is_empty() {
            return self.notify(format_args!("register [{register}] is empty"));
        }
        let keys = match parse_macro(&text) {
            Ok(keys) if !keys.is_empty() => keys,
            Ok(_) => return self.notify(format_args!("register [{register}] is empty")),
            Err(e) => return self.notify(format_args!("invalid macro: {e}")),
        };
        self.replay_keys(register, &keys, count)
    }

    /// Acts on `notation`'s keys (a macro's) as if typed, as one undo step
    /// per document.
    pub(crate) fn feed_keys(&mut self, notation: &str, count: usize) -> Effects {
        // Keys that feed keys end somewhere; a register cannot replay
        // itself, but these have no name.
        if self.macros.replaying.len() >= MAX_NESTED {
            return self.notify("feed-keys: nested too deep");
        }
        match parse_macro(notation) {
            Ok(keys) => self.replay_keys(FED, &keys, count),
            Err(e) => self.notify(format_args!("feed-keys: {e}")),
        }
    }

    /// Drops the keys left of the macro replaying, its repeats and the
    /// macros that ran it: for a command that could not do its part, as a
    /// motion with nowhere to go. Nothing if none is.
    pub fn stop_replay(&mut self) {
        self.macros.stopped = self.replaying();
    }

    fn replay_keys(&mut self, register: char, keys: &[KeyEvent], count: usize) -> Effects {
        let outermost = self.macros.replay.is_none();
        if outermost {
            self.begin_replay();
        }
        self.macros.replaying.push(register);
        let mut fx = Effects::default();
        'replay: for _ in 0..count.max(1) {
            for &key in keys {
                fx = fx.or(self.handle_inner(&Event::Key(key)));
                if self.macros.stopped {
                    break 'replay;
                }
            }
        }
        self.macros.replaying.pop();
        // Keys fed end by themselves; a macro ends the one that ran it.
        if outermost || register == FED {
            self.macros.stopped = false;
        }
        if outermost {
            self.end_replay();
            if let Some(message) = self.macros.last_message.take() {
                fx = fx.or(self.notify(message));
            }
        }
        fx
    }

    /// Opens the replay's merge in every document (and, through
    /// [`insert_document`](Self::insert_document), in documents opened
    /// during it).
    fn begin_replay(&mut self) {
        let id = ReplayId(self.macros.next_replay);
        self.macros.next_replay += 1;
        self.macros.replay = Some(id);
        for doc in self.documents.values_mut() {
            doc.begin_replay(id);
        }
    }

    fn end_replay(&mut self) {
        if let Some(id) = self.macros.replay.take() {
            for doc in self.documents.values_mut() {
                doc.end_replay(id);
            }
        }
    }

    /// A document just inserted joins a replay that is running.
    pub(crate) fn join_replay(&mut self, doc: DocumentId) {
        if let (Some(id), Some(d)) = (self.macros.replay, self.documents.get_mut(doc)) {
            d.begin_replay(id);
        }
    }
}

/// `keys` in Helix's macro notation: a one-character key as itself,
/// another as `<name>` (`ab<C-x><ret>`); `<` and `>` are `<lt>` and
/// `<gt>`, so the notation reads back.
pub(crate) fn macro_notation(keys: &[KeyEvent]) -> String {
    let mut out = String::new();
    for &key in keys {
        let name = key_name(key);
        let name = match name.as_str() {
            "<" => "lt".to_owned(),
            ">" => "gt".to_owned(),
            _ => name,
        };
        if name.chars().count() == 1 {
            out.push_str(&name);
        } else {
            let name = match name.strip_suffix('<').or_else(|| name.strip_suffix('>')) {
                Some(mods) if mods.ends_with('-') => {
                    format!("{mods}{}", if name.ends_with('<') { "lt" } else { "gt" })
                }
                _ => name,
            };
            out.push('<');
            out.push_str(&name);
            out.push('>');
        }
    }
    out
}

/// Reads [`macro_notation`] (Helix's `parse_macro`): `<name>` is one key
/// in the keymap notation (`lt` and `gt` for the brackets), any other
/// char is that key; `-` is `minus`.
pub(crate) fn parse_macro(text: &str) -> Result<Vec<KeyEvent>, KeyError> {
    let mut keys = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        match c {
            '<' => {
                let end = rest
                    .find('>')
                    .ok_or_else(|| KeyError(format!("'>' expected in {text:?}")))?;
                keys.push(bracket_key(&rest[1..end])?);
                rest = &rest[end + 1..];
            }
            '>' => return Err(KeyError(format!("unmatched '>' in {text:?}"))),
            c => {
                keys.push(KeyEvent::plain(KeyCode::Char(c)));
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    Ok(keys)
}

/// One `<name>` of the macro notation.
fn bracket_key(name: &str) -> Result<KeyEvent, KeyError> {
    let (mods, last) = match name.rfind('-') {
        Some(i) if i + 1 < name.len() => name.split_at(i + 1),
        _ => ("", name),
    };
    match last {
        "lt" => parse_key(&format!("{mods}<")),
        "gt" => parse_key(&format!("{mods}>")),
        _ => parse_key(name),
    }
}
