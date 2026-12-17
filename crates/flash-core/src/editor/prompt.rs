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
    /// A shell command for `space x` or a selection filter.
    Shell(ShellAction),
    /// Yes/no: stop the running compile and run `command` in `dir` instead.
    StopRun { command: String, dir: PathBuf },
    /// A picker's query line: kept by the picker, never the editor's
    /// prompt.
    Picker,
    /// A line a plugin's task asked for: answered to `by`'s `ticket`.
    Plugin { by: Owner, ticket: u64 },
    /// Yes/no, a plugin's task asked.
    PluginConfirm { by: Owner, ticket: u64 },
    /// A line for the command `id`, as its argument, run as `by`
    /// ([`Editor::read_line`](super::Editor::read_line)).
    ForCommand { id: super::CommandId, by: Owner },
}

/// What a shell command typed in the prompt is for: the compile behind
/// `space x`, or one of Helix's selection filters.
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

/// One command-line suggestion: what Tab puts in the input, and what
/// the list shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSuggestion {
    /// The whole command line Tab puts in the input.
    pub insert: String,
    /// The name shown in the list.
    pub label: String,
    /// Its one-line description.
    pub doc: String,
    pub kind: SuggestionKind,
}

/// What a [`CommandSuggestion`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    /// A registered command.
    Command,
    /// A short name the command line itself knows (`w`, `q`, `set`, ...).
    Alias,
    /// An option, after `set`/`setlocal`.
    Option,
    /// A value of the option named after `set`/`setlocal`.
    Value,
    /// A directory, after `cd`.
    Directory,
}

/// An open prompt: a label, the input typed so far, and a cursor in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    kind: PromptKind,
    label: String,
    input: String,
    /// Byte offset in `input`, on a char boundary.
    cursor: usize,
    /// While Tab cycles through command-line suggestions: the text typed
    /// before the first Tab (the suggestions are still for it) and the
    /// suggestion now in the input. Any edit ends the cycle.
    completion: Option<(String, usize)>,
}

impl Prompt {
    pub(crate) fn new(kind: PromptKind, label: impl Into<String>, input: String) -> Prompt {
        let cursor = input.len();
        Prompt {
            kind,
            label: label.into(),
            input,
            cursor,
            completion: None,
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

    /// The suggestion Tab put in the input, while cycling.
    pub fn completion(&self) -> Option<usize> {
        self.completion.as_ref().map(|&(_, i)| i)
    }

    /// What the suggestions are for: the text typed before the first Tab
    /// while cycling, else the input.
    pub fn completion_query(&self) -> &str {
        self.completion.as_ref().map_or(&self.input, |(q, _)| q)
    }

    /// Keeps what Tab put in as if typed: the next suggestions are for
    /// it (a lone directory, to go on inside it).
    pub(crate) fn accept_completion(&mut self) {
        self.completion = None;
    }

    /// Puts suggestion `index` (`text`) in the input, with the cursor at
    /// its end; the suggestions stay those for `query`.
    pub(crate) fn complete_to(&mut self, query: String, index: usize, text: String) {
        self.cursor = text.len();
        self.input = text;
        self.completion = Some((query, index));
    }

    /// Inserts `s` at the cursor, dropping control characters (so a
    /// pasted newline cannot end up in a file name).
    pub(crate) fn insert(&mut self, s: &str) {
        for c in s.chars().filter(|c| !c.is_control()) {
            self.input.insert(self.cursor, c);
            self.cursor += c.len_utf8();
        }
        self.completion = None;
    }

    /// Deletes the char before the cursor.
    pub(crate) fn backspace(&mut self) {
        if let Some(c) = self.input[..self.cursor].chars().next_back() {
            self.cursor -= c.len_utf8();
            self.input.remove(self.cursor);
        }
        self.completion = None;
    }

    /// Deletes the char after the cursor.
    pub(crate) fn delete(&mut self) {
        if self.cursor < self.input.len() {
            self.input.remove(self.cursor);
        }
        self.completion = None;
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
