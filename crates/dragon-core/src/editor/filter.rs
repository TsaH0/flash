//! The selection filters' editor side (Stage 11c-1; DECISIONS 092, 095):
//! Helix's `|`, `A-|`, `!`, `A-!` and `$`, and `esc` / `:filter-stop`.
//!
//! The core runs nothing. Enter in a filter's prompt captures the
//! document's revision and the view's selection in a [`FilterCapture`]
//! and queues [`Request::Filter`]; the runner sends the result back
//! through [`Editor::filter_done`]. A result applies only while its
//! capture exists and the document is still open at the captured
//! revision (the stale-edit rule): an edit made meanwhile is never mapped
//! or retargeted, so nothing applies. At most one filter runs per
//! document. A stop (`esc` in normal mode, `:filter-stop`, a second
//! filter on the document, or closing the document) drops the capture at
//! once, so a result the worker queued before the stop reached it is
//! discarded too. A failure says its own reason even if the document
//! changed meanwhile.

use std::path::{Path, PathBuf};

use super::builtin::{Body, on_view};
use super::compile::REFUSED_IN_MACRO;
use super::prompt::{PromptKind, ShellAction};
use super::{DocumentId, Editor, Effects, ModeId, Request, ViewId};
use crate::document::{CommitError, Revision};
use crate::run::{
    FILTER_OUTPUT_CAP, FilterDone, FilterError, FilterInput, FilterJob, FilterOutput, FilterUse,
    RunExit, RunId,
};
use crate::selection::{Range, Selection};
use crate::{ChangeSet, Text, Transaction, TransactionError};

/// A running filter: what its result applies to.
#[derive(Debug, Clone)]
pub(crate) struct FilterCapture {
    id: RunId,
    action: ShellAction,
    /// The command as typed (trimmed), for the status line.
    command: String,
    /// Where it runs, for the status line if it cannot start.
    dir: PathBuf,
    doc: DocumentId,
    view: ViewId,
    revision: Revision,
    ranges: Vec<Range>,
    primary: usize,
    /// For `!` and `A-!`, whose one run has no input: whether the first
    /// range's text ends in `\n` (Helix's trailing-newline rule).
    first_input_ends_in_newline: bool,
}

impl FilterCapture {
    /// The run to stop when the capture is dropped.
    pub(super) fn id(&self) -> RunId {
        self.id
    }
}

/// The prompt's label for `action` (Helix's, with Dragon's space).
fn label(action: ShellAction) -> &'static str {
    match action {
        ShellAction::Pipe => "pipe: ",
        ShellAction::PipeTo => "pipe-to: ",
        ShellAction::Insert => "insert-output: ",
        ShellAction::Append => "append-output: ",
        ShellAction::Keep => "keep-pipe: ",
        ShellAction::Compile => "compile: ",
    }
}

/// Whether `action` changes the document's text.
fn edits_text(action: ShellAction) -> bool {
    matches!(
        action,
        ShellAction::Pipe | ShellAction::Insert | ShellAction::Append
    )
}

/// Helix's trailing-newline rule: if the input did not end in `\n`, one
/// trailing `\n` (and a `\r` before it) is dropped from the output.
fn trimmed(mut output: String, input_ends_in_newline: bool) -> String {
    if !input_ends_in_newline && output.ends_with('\n') {
        output.pop();
        if output.ends_with('\r') {
            output.pop();
        }
    }
    output
}

/// Whether `range`'s text in `text` ends in `\n`.
fn ends_in_newline(text: &Text, range: &Range) -> bool {
    range.end() > range.start()
        && text
            .slice(range.end() - 1..range.end())
            .is_ok_and(|s| s == "\n")
}

/// What the status line says about a failed filter, run in `dir`.
fn failure_text(command: &str, dir: &Path, error: &FilterError) -> String {
    let dir = dir.display();
    match error {
        FilterError::Spawn(e) => format!("{command}: could not start sh in {dir}: {e}"),
        FilterError::Exit {
            exit, stderr_line, ..
        } => {
            let how = match exit {
                RunExit::Code(n) => format!("exited with status {n}"),
                RunExit::Signal(n) => format!("killed by signal {n}"),
                RunExit::Stopped => "stopped; nothing applied".to_owned(),
                RunExit::SpawnFailed(e) => format!("could not start sh in {dir}: {e}"),
            };
            if stderr_line.is_empty() {
                format!("{command}: {how}")
            } else {
                format!("{command}: {how}: {stderr_line}")
            }
        }
        FilterError::NotUtf8 { .. } => format!("{command}: output is not UTF-8"),
        FilterError::Truncated => format!(
            "{command}: output over {} MiB; nothing applied",
            FILTER_OUTPUT_CAP >> 20
        ),
        FilterError::Stopped => format!("{command}: stopped; nothing applied"),
    }
}

impl Editor {
    /// A selection filter's result ([`Request::Filter`]): applied if its
    /// filter was not stopped and its document is still open at the
    /// revision it started from; otherwise nothing changes.
    pub fn filter_done(&mut self, done: FilterDone) -> Effects {
        self.delivering(|ed| ed.apply_filter(done))
    }

    /// `|`, `A-|`, `!`, `A-!`, `$`: asks for the command. An edit of a
    /// read-only document is refused before asking.
    fn filter_prompt(&mut self, view: ViewId, action: ShellAction) -> Effects {
        if let Some(refused) = self.refuse_filter(view, action) {
            return refused;
        }
        self.open_prompt(PromptKind::Shell(action), label(action))
    }

    /// Why `action` cannot run on `view`'s document, said on the status
    /// line: it would edit a read-only document.
    fn refuse_filter(&mut self, view: ViewId, action: ShellAction) -> Option<Effects> {
        let read_only = self
            .view_document(view)
            .is_some_and(|(_, d)| d.is_read_only());
        (read_only && edits_text(action)).then(|| {
            let text = self.commit_error_text(view, &CommitError::ReadOnly);
            self.notify(text)
        })
    }

    /// Enter in a filter's prompt: runs `command` over the focused view's
    /// selection, stopping the document's running filter first.
    pub(crate) fn filter_command(&mut self, action: ShellAction, command: &str) -> Effects {
        if self.replaying() {
            return self.notify(REFUSED_IN_MACRO);
        }
        if let Some(refused) = self.refuse_to_plugin(super::Capability::Shell) {
            return refused;
        }
        let Some(view) = self.focus.filter(|&v| self.views.contains_key(v)) else {
            return Effects::default();
        };
        if let Some(refused) = self.refuse_filter(view, action) {
            return refused;
        }
        let Some((v, d)) = self.view_document(view) else {
            return Effects::default();
        };
        let (doc, revision) = (v.doc, d.revision());
        let Some(selection) = d.selection(view) else {
            return Effects::default();
        };
        let ranges = selection.ranges().to_vec();
        let primary = selection.primary_index();
        let first_input_ends_in_newline = ends_in_newline(d.text(), &ranges[0]);
        let input = match action {
            ShellAction::Insert | ShellAction::Append => FilterInput::Once,
            _ => FilterInput::Each(self.fragments(view, false).unwrap_or_default()),
        };
        if let Some(old) = self.take_filter(doc) {
            self.request(Request::StopRun(old.id));
        }
        let id = self.next_run_id();
        let dir = self.run_dir();
        self.filters.push(FilterCapture {
            id,
            action,
            command: command.to_owned(),
            dir: dir.clone(),
            doc,
            view,
            revision,
            ranges,
            primary,
            first_input_ends_in_newline,
        });
        self.request(Request::Filter(FilterJob {
            id,
            command: command.to_owned(),
            dir,
            input,
            output: match action {
                ShellAction::Keep => FilterUse::Status,
                ShellAction::PipeTo => FilterUse::Discard,
                _ => FilterUse::Text,
            },
        }));
        Effects {
            requests: true,
            ..self.notify(format_args!("{command}: running"))
        }
    }

    /// Removes and returns `doc`'s running filter.
    pub(super) fn take_filter(&mut self, doc: DocumentId) -> Option<FilterCapture> {
        let at = self.filters.iter().position(|c| c.doc == doc)?;
        Some(self.filters.swap_remove(at))
    }

    /// `esc` in normal mode, `:filter-stop`: stops the filter running on
    /// `view`'s document; with none (or during a macro replay, which
    /// starts none), `normal-mode`.
    fn filter_stop(&mut self, view: ViewId) -> Effects {
        let doc = self.views.get(view).map(|v| v.doc);
        match doc
            .filter(|_| !self.replaying())
            .and_then(|d| self.take_filter(d))
        {
            Some(c) => {
                self.request(Request::StopRun(c.id));
                Effects {
                    requests: true,
                    ..self.notify(format_args!("{}: stopped; nothing applied", c.command))
                }
            }
            None => self.set_mode(view, ModeId::NORMAL),
        }
    }

    fn apply_filter(&mut self, done: FilterDone) -> Effects {
        // A stopped filter's capture is gone: its result is discarded.
        let Some(at) = self.filters.iter().position(|c| c.id == done.id) else {
            return Effects::default();
        };
        let c = self.filters.swap_remove(at);
        // A failure applies nothing whatever the document did meanwhile,
        // so it says its own reason; the stale-edit rule is for results.
        let output = match done.result {
            Err(e) => return self.notify(failure_text(&c.command, &c.dir, &e)),
            Ok(output) => output,
        };
        let current = self.documents.get(c.doc).map(|d| d.revision());
        if current != Some(c.revision) {
            return self.notify(format_args!(
                "{}: the document changed; nothing applied",
                c.command
            ));
        }
        match (output, c.action) {
            (FilterOutput::Statuses(ok), ShellAction::Keep) => self.keep_ranges(&c, &ok),
            (FilterOutput::Discarded, ShellAction::PipeTo) => Effects {
                message: self.report(None::<String>),
                ..Effects::default()
            },
            (FilterOutput::Texts(outputs), action) if edits_text(action) => {
                self.apply_outputs(&c, outputs)
            }
            (output, action) => {
                debug_assert!(false, "{action:?} got {output:?}");
                Effects::default()
            }
        }
    }

    /// `$`: keeps the ranges whose run exited 0. The primary is the first
    /// kept range at or after the old primary, else the last kept.
    fn keep_ranges(&mut self, c: &FilterCapture, ok: &[bool]) -> Effects {
        if ok.len() != c.ranges.len() {
            debug_assert!(false, "{} statuses for {} ranges", ok.len(), c.ranges.len());
            return Effects::default();
        }
        let mut kept = Vec::new();
        let mut primary = None;
        for (i, (&r, &ok)) in c.ranges.iter().zip(ok).enumerate() {
            if ok {
                kept.push(r);
                if i >= c.primary && primary.is_none() {
                    primary = Some(kept.len() - 1);
                }
            }
        }
        if kept.is_empty() {
            return self.notify("no selections remaining");
        }
        let primary = primary.unwrap_or(kept.len() - 1);
        let shown = self.views.get(c.view).is_some_and(|v| v.doc == c.doc);
        let selected = shown
            && Selection::new(kept, primary)
                .ok()
                .is_some_and(|s| self.set_selection(c.view, s).is_ok());
        Effects {
            selection: selected,
            scroll: selected,
            message: self.report(None::<String>),
            ..Effects::default()
        }
    }

    /// `|`, `!`, `A-!`: one transaction over the captured ranges. Each
    /// range becomes its output, in its direction, the primary kept; if
    /// the view is gone, another view of the document commits it and no
    /// selection is set.
    fn apply_outputs(&mut self, c: &FilterCapture, mut outputs: Vec<String>) -> Effects {
        let want = match c.action {
            ShellAction::Pipe => c.ranges.len(),
            _ => 1,
        };
        if outputs.len() != want {
            debug_assert!(false, "{} outputs for {want}", outputs.len());
            return Effects::default();
        }
        let shown = self.views.get(c.view).is_some_and(|v| v.doc == c.doc);
        let Some(view) = shown
            .then_some(c.view)
            .or_else(|| self.documents.get(c.doc)?.views().next())
        else {
            return Effects::default();
        };
        // `!` and `A-!` insert one output at every range: the copies
        // together stay within the filter cap, or nothing is copied.
        let once = match c.action {
            ShellAction::Pipe => None,
            _ => {
                // One output (checked above).
                let out = trimmed(
                    outputs.pop().unwrap_or_default(),
                    c.first_input_ends_in_newline,
                );
                let n = c.ranges.len();
                if out.len().saturating_mul(n) > FILTER_OUTPUT_CAP {
                    return self.notify(format_args!(
                        "{}: {n} copies of the output are over {} MiB; nothing applied",
                        c.command,
                        FILTER_OUTPUT_CAP >> 20
                    ));
                }
                Some(out)
            }
        };
        let fx = self.edit(view, false, |text, _, _| {
            let pieces: Vec<String> = match once {
                None => c
                    .ranges
                    .iter()
                    .zip(outputs)
                    .map(|(r, out)| trimmed(out, ends_in_newline(text, r)))
                    .collect(),
                Some(out) => vec![out; c.ranges.len()],
            };
            let mut edits = Vec::with_capacity(c.ranges.len());
            let mut ranges = Vec::with_capacity(c.ranges.len());
            // Bytes inserted and deleted before the current range.
            let (mut inserted, mut deleted) = (0, 0);
            for (r, piece) in c.ranges.iter().zip(pieces) {
                let span = match c.action {
                    ShellAction::Pipe => r.span(),
                    ShellAction::Append => r.end()..r.end(),
                    _ => r.start()..r.start(),
                };
                let start = span.start + inserted - deleted;
                let end = start + piece.len();
                ranges.push(if r.head() < r.anchor() {
                    Range::new(end, start)
                } else {
                    Range::new(start, end)
                });
                inserted += piece.len();
                deleted += span.len();
                edits.push((span, piece));
            }
            let changes =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            let selection = shown
                .then(|| Selection::new(ranges, c.primary).ok())
                .flatten();
            Ok(Transaction::new(changes, selection))
        });
        if fx.text {
            self.scroll_focus();
        }
        Effects {
            scroll: fx.text,
            ..fx
        }
    }
}

/// The filter commands (Helix's names; DECISIONS 095).
pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "shell-pipe",
        "Replace each selection with a shell command's output for it (|).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.filter_prompt(v, ShellAction::Pipe)),
    ),
    (
        "shell-pipe-to",
        "Pipe each selection to a shell command; nothing changes (A-|).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.filter_prompt(v, ShellAction::PipeTo)),
    ),
    (
        "shell-insert-output",
        "Insert a shell command's output before each selection (!).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.filter_prompt(v, ShellAction::Insert)),
    ),
    (
        "shell-append-output",
        "Append a shell command's output after each selection (A-!).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.filter_prompt(v, ShellAction::Append)),
    ),
    (
        "shell-keep-pipe",
        "Keep the selections for which a shell command exits 0 ($).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.filter_prompt(v, ShellAction::Keep)),
    ),
    (
        "filter-stop",
        "Stop the focused document's running filter; with none, enter normal mode (esc).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.filter_stop(v)),
    ),
];
