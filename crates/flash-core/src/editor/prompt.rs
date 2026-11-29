//! The one-line prompt: file names for open and save-as, shell commands,
//! and yes/no questions before overwriting a changed file, discarding
//! changes, or stopping a running command.
//!
//! The prompt is editor state, so traces record and replay it like any
//! other input. While it is open every key goes to it; nothing reaches a
//! document.

use std::path::PathBuf;

use super::{DocumentId, Owner, ViewId};

/// What the prompt is asking for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptKind {
    /// A path to open.
    Open,
    /// A command line: `name [argument]`.
    Command,
    /// A regex for a selection command.
    Regex(super::RegexAction),
    /// A search pattern, searched as it is typed.
    Search { backward: bool },
    /// A path to save this document to.
    SaveAs(DocumentId),
    /// Yes/no: overwrite `path`, which changed on disk, with this
    /// document. `path` is the destination of the save that conflicted
    /// (a save-as target, not necessarily the document's own path).
    Overwrite { doc: DocumentId, path: PathBuf },
    /// Yes/no: quit with unsaved changes.
    Quit,
    /// Yes/no: close this view, the last of a modified document.
    CloseView(ViewId),
    /// A shell command for `space x` or a selection filter (Stage 11c-1).
    Shell(ShellAction),
    /// Yes/no: stop the running compile and run `command` in `dir`
    /// instead (Stage 11c-1).
    StopRun { command: String, dir: PathBuf },
    /// A picker's query line (Stage 11c-2): kept by the picker, never the
    /// editor's prompt.
    Picker,
    /// A line a plugin's task asked for (Stage 13a-2): answered to `by`'s
    /// `ticket`.
    Plugin { by: Owner, ticket: u64 },
    /// Yes/no, a plugin's task asked.
    PluginConfirm { by: Owner, ticket: u64 },
}

/// What a shell command typed in the prompt is for (Stage 11c-1): the
/// compile behind `space x`, or one of Helix's selection filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellAction {
    /// `space x`: the output fills `*compilation*`.
    Compile,
    /// `|`: each selection replaced with the command's output for it.
    Pipe,
    /// `A-|`: each selection fed to the command; nothing changes.
    PipeTo,
    /// `!`: the output inserted before each selection.
    Insert,
    /// `A-!`: the output appended after each selection.
    Append,
    /// `$`: the selections whose command exits 0 are kept.
    Keep,
}

impl PromptKind {
    /// Whether the prompt takes `y` or `n` rather than a line of text.
    pub fn is_question(&self) -> bool {
        matches!(
            self,
            PromptKind::Overwrite { .. }
                | PromptKind::Quit
                | PromptKind::CloseView(_)
                | PromptKind::StopRun { .. }
                | PromptKind::PluginConfirm { .. }
        )
    }
}

/// An open prompt: a label, the input typed so far, and a cursor in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    kind: PromptKind,
    label: String,
    input: String,
    /// Byte offset in `input`, on a char boundary.
    cursor: usize,
}

impl Prompt {
    pub(crate) fn new(kind: PromptKind, label: impl Into<String>, input: String) -> Prompt {
        let cursor = input.len();
        Prompt {
            kind,
            label: label.into(),
            input,
            cursor,
        }
    }

    pub fn kind(&self) -> &PromptKind {
        &self.kind
    }

    pub(crate) fn into_kind(self) -> PromptKind {
        self.kind
    }

    /// The text before the input, e.g. `"open: "`.
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn input(&self) -> &str {
        &self.input
    }

    /// The cursor, a byte offset in [`input`](Self::input).
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Inserts `s` at the cursor, dropping control characters (so a
    /// pasted newline cannot end up in a file name).
    pub(crate) fn insert(&mut self, s: &str) {
        for c in s.chars().filter(|c| !c.is_control()) {
            self.input.insert(self.cursor, c);
            self.cursor += c.len_utf8();
        }
    }

    /// Deletes the char before the cursor.
    pub(crate) fn backspace(&mut self) {
        if let Some(c) = self.input[..self.cursor].chars().next_back() {
            self.cursor -= c.len_utf8();
            self.input.remove(self.cursor);
        }
    }

    /// Deletes the char after the cursor.
    pub(crate) fn delete(&mut self) {
        if self.cursor < self.input.len() {
            self.input.remove(self.cursor);
        }
    }

    pub(crate) fn left(&mut self) {
        if let Some(c) = self.input[..self.cursor].chars().next_back() {
            self.cursor -= c.len_utf8();
        }
    }

    pub(crate) fn right(&mut self) {
        if let Some(c) = self.input[self.cursor..].chars().next() {
            self.cursor += c.len_utf8();
        }
    }

    pub(crate) fn home(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn end(&mut self) {
        self.cursor = self.input.len();
    }
}
