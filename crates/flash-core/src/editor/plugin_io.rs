//! What the editor answers for plugins itself, and plugin timers (Stage
//! 13a-2 T5, design §9 and §12).
//!
//! - **Input and confirm:** a plugin's task asks; the editor opens a
//!   prompt (a line, or a yes/no question) tagged with the asking owner
//!   and the host's ticket. Enter answers the line, Esc nothing; `y`/Enter
//!   yes, `n`/Esc no. A prompt that opens over it answers it as cancelled,
//!   and with a prompt already open the ask is answered at once
//!   (cancelled): the user's prompt is never taken from them. The host
//!   takes the answers ([`Editor::take_plugin_answers`]) and resumes the
//!   task.
//! - **Timers:** `(owner, id, due, period)`, on the editor's clock, so
//!   [`Editor::deadline`] wakes the frontend and a replay at the same
//!   times fires them the same. A timer far behind fires once and is then
//!   due a period from now. The host takes the fired ones
//!   ([`Editor::take_fired_timers`]) and runs their functions.
//! - Removing an owner closes its prompt and drops its answers, timers and
//!   fired timers.

use std::time::Duration;

use super::prompt::PromptKind;
use super::{Editor, EditorError, Effects, Owner};
use crate::document::Timestamp;

/// Timers one owner may have at once.
pub const MAX_PLUGIN_TIMERS: usize = 256;

/// The answer to a plugin's ask: the editor's (input, confirm) or the
/// frontend's (files, opens).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IoAnswer {
    /// The line typed, or `None` if it was cancelled.
    Input(Option<String>),
    Confirm(bool),
    Fs(crate::fsjob::FsResult),
    Open(Result<(), String>),
    Run(crate::procjob::RunResult),
    /// A plugin picker's chosen item, or `None` if it closed without one.
    Pick(Option<usize>),
    /// The named syntax nodes around an offset, innermost first, or
    /// `None` without a tree (Stage 13c).
    Node(Option<Vec<crate::syntax::SyntaxNode>>),
    /// A plugin's language-server call: its answer, or why there is none
    /// (Stage 13c).
    Lsp(Result<super::plugin_data::PluginLsp, String>),
    /// A secret's value, or why there is none (Stage 13d D1).
    Secret(Result<SecretValue, String>),
    /// An HTTP response, or why there is none (Stage 13d D2).
    Http(Result<crate::netjob::HttpResponse, String>),
}

/// A secret's value: its `Debug` never shows it (Stage 13d D1), so no
/// log or assertion message that prints an answer leaks one.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(pub String);

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretValue(<{} bytes>)", self.0.len())
    }
}

#[derive(Debug, Clone)]
struct Timer {
    owner: Owner,
    id: u64,
    due: Timestamp,
    every: Option<Duration>,
}

/// The editor's plugin answers and timers.
#[derive(Debug, Clone, Default)]
pub(crate) struct PluginIo {
    answers: Vec<(Owner, u64, IoAnswer)>,
    timers: Vec<Timer>,
    fired: Vec<(Owner, u64)>,
    next_timer: u64,
}

impl Editor {
    /// Asks for a line for `owner`'s `ticket`, `prompt` as the label and
    /// `default` typed (see the module docs).
    pub fn ask_plugin_input(
        &mut self,
        owner: Owner,
        ticket: u64,
        prompt: &str,
        default: &str,
    ) -> Effects {
        if self.prompt.is_some() || self.owners.check(owner).is_err() {
            self.plugin_io
                .answers
                .push((owner, ticket, IoAnswer::Input(None)));
            return Effects::default();
        }
        self.open_prompt_with(
            PromptKind::Plugin { by: owner, ticket },
            prompt,
            default.to_owned(),
        )
    }

    /// Asks `text` as a yes/no question for `owner`'s `ticket`.
    pub fn ask_plugin_confirm(&mut self, owner: Owner, ticket: u64, text: &str) -> Effects {
        if self.prompt.is_some() || self.owners.check(owner).is_err() {
            self.plugin_io
                .answers
                .push((owner, ticket, IoAnswer::Confirm(false)));
            return Effects::default();
        }
        self.open_prompt(
            PromptKind::PluginConfirm { by: owner, ticket },
            format!("{text} (y/n) "),
        )
    }

    /// Queues `answer` for `owner`'s `ticket`.
    pub(crate) fn plugin_io_answer(&mut self, owner: Owner, ticket: u64, answer: IoAnswer) {
        self.plugin_io.answers.push((owner, ticket, answer));
    }

    /// Queues a frontend-completed [`IoAnswer`] for `owner`'s `ticket`
    /// (used by frontends to deliver async I/O results to WASM plugins).
    pub fn deliver_plugin_io(&mut self, owner: Owner, ticket: u64, answer: IoAnswer) {
        self.plugin_io_answer(owner, ticket, answer);
    }

    /// A plugin prompt closed: its answer, for the host.
    pub(crate) fn plugin_prompt_answered(&mut self, kind: &PromptKind, yes: bool, input: &str) {
        let answer = match *kind {
            PromptKind::Plugin { by, ticket } => {
                (by, ticket, IoAnswer::Input(yes.then(|| input.to_owned())))
            }
            PromptKind::PluginConfirm { by, ticket } => (by, ticket, IoAnswer::Confirm(yes)),
            _ => return,
        };
        self.plugin_io.answers.push(answer);
    }

    /// Asks the frontend for `op` for `owner`'s `ticket` (its grants are
    /// checked there, where the I/O is done).
    pub fn ask_plugin_io(&mut self, owner: Owner, ticket: u64, op: super::PluginIoOp) -> Effects {
        self.requests.push(super::Request::PluginIo {
            by: owner,
            ticket,
            op,
        });
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// Opens `path` at `place` (the frontend, after a plugin's `open:`
    /// grant was checked): as the open prompt does.
    pub fn open_file(&mut self, path: std::path::PathBuf, place: super::Place) -> Effects {
        self.requests.push(super::Request::Open {
            path,
            target: super::OpenTarget {
                place,
                ..super::OpenTarget::default()
            },
        });
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// The answers given since the last call, oldest first.
    pub fn take_plugin_answers(&mut self) -> Vec<(Owner, u64, IoAnswer)> {
        std::mem::take(&mut self.plugin_io.answers)
    }

    /// Takes answers whose owner matches `pred`, leaving other owners'
    /// answers queued in order (so WASM and Luau hosts never steal each
    /// other's answers).
    pub fn take_plugin_answers_where(
        &mut self,
        mut pred: impl FnMut(Owner) -> bool,
    ) -> Vec<(Owner, u64, IoAnswer)> {
        let mut taken = Vec::new();
        let mut kept = Vec::new();
        for item in std::mem::take(&mut self.plugin_io.answers) {
            if pred(item.0) {
                taken.push(item);
            } else {
                kept.push(item);
            }
        }
        self.plugin_io.answers = kept;
        taken
    }

    /// A timer for `owner`, due `after` from now and then (with `every`)
    /// each `after` again; its ID. At most [`MAX_PLUGIN_TIMERS`] per
    /// owner; a period is at least a millisecond.
    pub fn add_plugin_timer(
        &mut self,
        owner: Owner,
        after: Duration,
        every: bool,
    ) -> Result<u64, EditorError> {
        self.owners
            .check(owner)
            .map_err(|_| EditorError::Plugin("its owner was removed"))?;
        if self
            .plugin_io
            .timers
            .iter()
            .filter(|t| t.owner == owner)
            .count()
            >= MAX_PLUGIN_TIMERS
        {
            return Err(EditorError::Plugin("at most 256 timers per plugin"));
        }
        let after = if every {
            after.max(Duration::from_millis(1))
        } else {
            after
        };
        self.plugin_io.next_timer += 1;
        let id = self.plugin_io.next_timer;
        self.plugin_io.timers.push(Timer {
            owner,
            id,
            due: self.now.saturating_add(after),
            every: every.then_some(after),
        });
        Ok(id)
    }

    /// Cancels `owner`'s timer `id`; whether it was there.
    pub fn cancel_plugin_timer(&mut self, owner: Owner, id: u64) -> bool {
        let before = self.plugin_io.timers.len();
        self.plugin_io
            .timers
            .retain(|t| !(t.owner == owner && t.id == id));
        self.plugin_io
            .fired
            .retain(|&(o, i)| !(o == owner && i == id));
        self.plugin_io.timers.len() != before
    }

    /// The timers fired since the last call, in order.
    pub fn take_fired_timers(&mut self) -> Vec<(Owner, u64)> {
        std::mem::take(&mut self.plugin_io.fired)
    }

    /// Takes fired timers whose owner matches `pred`, leaving other owners'
    /// fired timers queued in order.
    pub fn take_fired_timers_where(
        &mut self,
        mut pred: impl FnMut(Owner) -> bool,
    ) -> Vec<(Owner, u64)> {
        let mut taken = Vec::new();
        let mut kept = Vec::new();
        for item in std::mem::take(&mut self.plugin_io.fired) {
            if pred(item.0) {
                taken.push(item);
            } else {
                kept.push(item);
            }
        }
        self.plugin_io.fired = kept;
        taken
    }

    /// Whether answers or fired timers wait for the host.
    pub fn has_plugin_work(&self) -> bool {
        !self.plugin_io.answers.is_empty() || !self.plugin_io.fired.is_empty()
    }

    /// The next timer's time.
    pub(super) fn timer_deadline(&self) -> Option<Timestamp> {
        self.plugin_io.timers.iter().map(|t| t.due).min()
    }

    /// Part of `fire_due`: the timers due by `now` fire; a repeating one
    /// is due a period later (from now, if that is past too).
    pub(super) fn fire_timers(&mut self, now: Timestamp) {
        if self.timer_deadline().is_none_or(|due| due > now) {
            return;
        }
        let io = &mut self.plugin_io;
        let mut kept = Vec::with_capacity(io.timers.len());
        for mut t in std::mem::take(&mut io.timers) {
            if t.due > now {
                kept.push(t);
                continue;
            }
            io.fired.push((t.owner, t.id));
            if let Some(every) = t.every {
                t.due = t.due.saturating_add(every);
                if t.due <= now {
                    t.due = now.saturating_add(every);
                }
                kept.push(t);
            }
        }
        io.timers = kept;
    }

    /// Part of `remove_owner`: `owner`'s prompt closes (unanswered), its
    /// answers, timers and fired timers go.
    pub(super) fn remove_plugin_io(&mut self, owner: Owner) {
        let theirs = self.prompt.as_ref().is_some_and(|p| {
            matches!(*p.kind(), PromptKind::Plugin { by, .. } | PromptKind::PluginConfirm { by, .. } if by == owner)
        });
        if theirs {
            self.prompt = None;
        }
        let io = &mut self.plugin_io;
        io.answers.retain(|&(o, _, _)| o != owner);
        io.timers.retain(|t| t.owner != owner);
        io.fired.retain(|&(o, _)| o != owner);
    }
}
