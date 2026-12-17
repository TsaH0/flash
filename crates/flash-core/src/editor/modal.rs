//! What a modal keymap plugin needs from the kernel beyond commands and
//! key layers, each a general capability (ADR-015): waiting for one key,
//! several edits as one transaction, a say in how a `:` line and a search
//! pattern are read, and normal-mode selections that are only a cursor.

use std::fmt;
use std::ops::Range as Span;
use std::sync::Arc;

use super::command::CommandError;
use super::mode::{self, ModeId};
use super::owner::{Owner, OwnerError};
use super::pending_input::InputKind;
use super::{Editor, EditorError, Effects, OptionId, OptionValue, PromptKind, ViewId};
use crate::changeset::ChangeSet;
use crate::document::{CommitError, Record};
use crate::search::{Matcher, PatternError};
use crate::selection::{Range, Selection};
use crate::text::{Text, TextError};
use crate::transaction::{Transaction, TransactionError};

/// A plugin's reading of a `:` line: `None` leaves the line to the editor.
pub type LineHandlerFn = dyn Fn(&mut Editor, &str) -> Option<Effects>;

/// A plugin's reading of a typed search pattern, as the regular expression
/// to search for; `None` takes it as typed.
pub type SearchSyntaxFn = dyn Fn(&str) -> Option<String>;

/// The registered handlers, one of each: the latest plugin's.
#[derive(Clone, Default)]
pub(crate) struct ModalHooks {
    line: Option<(Owner, Arc<LineHandlerFn>)>,
    search: Option<(Owner, Arc<SearchSyntaxFn>)>,
}

impl fmt::Debug for ModalHooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModalHooks")
            .field("line", &self.line.as_ref().map(|(o, _)| o))
            .field("search", &self.search.as_ref().map(|(o, _)| o))
            .finish()
    }
}

impl Editor {
    /// Gives the next key to the command named `command`, its argument the
    /// key in config notation (`x`, `space`, `C-a`, `esc`), before any
    /// keymap sees it. Every key is given, `esc` too. It runs as whoever
    /// asked. As for the editor's own such commands (`f`, `r`), a change
    /// of focus, mode, text or selection meanwhile ends the wait, and the
    /// key then acts as usual.
    pub fn read_key(&mut self, command: &str) -> Result<Effects, CommandError> {
        let id = self
            .commands()
            .base(command)
            .ok_or_else(|| CommandError::BadName(command.to_owned()))?;
        let acting = self.acting();
        let Some(view) = self.focus() else {
            return Ok(Effects::default());
        };
        Ok(self.await_input(view, InputKind::Command { id, acting }, None))
    }

    /// Asks for a line, `label` before it and `initial` typed, and runs
    /// the command named `command` with it as whoever asked, within the
    /// key that ends the line (so a macro can hold both). Nothing runs if
    /// the prompt is left.
    pub fn read_line(
        &mut self,
        label: &str,
        initial: &str,
        command: &str,
    ) -> Result<Effects, CommandError> {
        let id = self
            .commands()
            .base(command)
            .ok_or_else(|| CommandError::BadName(command.to_owned()))?;
        let by = self.acting();
        let kind = PromptKind::ForCommand { id, by };
        Ok(self.open_prompt_with(kind, label, initial.to_owned()))
    }

    /// Applies `edits` (byte ranges of the current text, sorted, not
    /// overlapping) to `view`'s document as one transaction, then selects
    /// `selection`, given in the new text. One undo step; with `group`,
    /// part of the open one, as typing is (a change and what is then typed
    /// in its place undo together).
    pub fn apply_edits(
        &mut self,
        view: ViewId,
        edits: Vec<(Span<usize>, String)>,
        selection: Option<Selection>,
        group: bool,
    ) -> Result<Effects, EditorError> {
        let record = Record {
            time: self.now(),
            group,
        };
        let doc = self.document_of_mut(view)?;
        let before = doc.revision();
        let after = ChangeSet::from_edits(doc.text().byte_len(), edits)
            .map_err(|e| CommitError::from(TransactionError::from(e)))
            .and_then(|changes| doc.commit_with(view, Transaction::new(changes, selection), record))
            .map_err(EditorError::Commit)?;
        self.emit_document(view, before, true);
        Ok(Effects {
            text: after != before,
            selection: true,
            scroll: self.scroll(view),
            ..Effects::default()
        })
    }

    /// Undoing the next change of `view`'s document selects `selection`
    /// (see [`Document::set_change_origin`](crate::document::Document::set_change_origin)).
    pub fn set_change_origin(
        &mut self,
        view: ViewId,
        selection: Selection,
    ) -> Result<(), EditorError> {
        self.document_of_mut(view)?
            .set_change_origin(view, selection)
            .map_err(EditorError::Commit)
    }

    /// [`run_named`](Self::run_named) using `register`, as if `"x` had
    /// selected it.
    pub fn run_named_with(
        &mut self,
        name: &str,
        cx: &super::Context<'_>,
        register: Option<char>,
    ) -> Effects {
        let outer = std::mem::replace(&mut self.command_register, register);
        let fx = self.run_named(name, cx);
        self.command_register = outer;
        fx
    }

    /// The register `"x` selected for the running command, if one was.
    pub fn command_register(&self) -> Option<char> {
        self.command_register
    }

    /// Reads every `:` line with `run` first, until `owner` is removed (or
    /// another plugin registers its own): a keymap can bring its own
    /// command language. `run` answers `None` for a line that is not its
    /// own, which the editor then runs as usual.
    pub fn set_line_handler(
        &mut self,
        owner: Owner,
        run: impl Fn(&mut Editor, &str) -> Option<Effects> + 'static,
    ) -> Result<(), OwnerError> {
        self.owners.check(owner)?;
        self.modal.line = Some((owner, Arc::new(run)));
        Ok(())
    }

    /// Reads search patterns typed by the user (`/`, the `/` register)
    /// with `run`, until `owner` is removed.
    pub fn set_search_syntax(
        &mut self,
        owner: Owner,
        run: impl Fn(&str) -> Option<String> + 'static,
    ) -> Result<(), OwnerError> {
        self.owners.check(owner)?;
        self.modal.search = Some((owner, Arc::new(run)));
        Ok(())
    }

    pub(crate) fn remove_modal_hooks(&mut self, owner: Owner) {
        self.modal.line.take_if(|(o, _)| *o == owner);
        self.modal.search.take_if(|(o, _)| *o == owner);
    }

    /// What the line handler did with `line`, if one took it.
    pub(crate) fn handle_line(&mut self, line: &str) -> Option<Effects> {
        let run = Arc::clone(&self.modal.line.as_ref()?.1);
        run(self, line)
    }

    /// Makes `regex` the search pattern, shown and read back as `typed`.
    pub fn set_search_pattern(
        &mut self,
        typed: &str,
        regex: &str,
    ) -> Result<Effects, PatternError> {
        let matcher = Matcher::translated(typed, regex)?;
        self.set_search(matcher);
        Ok(Effects {
            selection: true,
            ..Effects::default()
        })
    }

    /// The matcher for a pattern the user typed, its pattern as typed.
    pub(crate) fn search_matcher(&self, typed: &str) -> Result<Matcher, PatternError> {
        match self.modal.search.as_ref().and_then(|(_, run)| run(typed)) {
            Some(regex) => Matcher::translated(typed, &regex),
            None => Matcher::new(typed),
        }
    }

    /// Whether `view` is in normal mode with `normal-selection = "cursor"`.
    pub(crate) fn cursor_only(&self, view: ViewId) -> bool {
        self.view(view).is_some_and(|v| v.mode() == ModeId::NORMAL)
            && self.option(OptionId::NORMAL_SELECTION, Some(view)) == Some(OptionValue::Choice(1))
    }

    /// With `normal-selection = "cursor"`, makes every normal-mode range
    /// the block at its cursor, moved off a line break onto the line's
    /// last character. Goal columns stay.
    pub(crate) fn enforce_cursor_only(&mut self, view: ViewId) -> Effects {
        if !self.cursor_only(view) {
            return Effects::default();
        }
        let Some((_, doc)) = self.view_document(view) else {
            return Effects::default();
        };
        let (text, Some(sel)) = (doc.text(), doc.selection(view)) else {
            return Effects::default();
        };
        let next: Result<smallvec::SmallVec<[Range; 1]>, TextError> = sel
            .ranges()
            .iter()
            .map(|&r| {
                let at = on_line(text, mode::cursor_grapheme(text, r)?)?;
                Ok(mode::block(text, at).with_goal_column(r.goal_column()))
            })
            .collect();
        let Some(next) = next
            .ok()
            .and_then(|ranges| Selection::new(ranges, sel.primary_index()).ok())
            .filter(|next| next != sel)
        else {
            return Effects::default();
        };
        Effects {
            selection: self.set_selection(view, next).is_ok(),
            ..Effects::default()
        }
    }
}

/// `at`, moved off its line's break onto the character before it, and off
/// the empty line after a final line break onto the line it ends.
fn on_line(text: &Text, at: usize) -> Result<usize, TextError> {
    let mut line = text.line_of_offset(at)?;
    let mut range = text.line_range(line)?;
    if line > 0 && range.is_empty() && range.start == text.byte_len() {
        line -= 1;
        range = text.line_range(line)?;
    }
    Ok(if at < range.end {
        at
    } else if range.is_empty() {
        range.start
    } else {
        mode::prev(text, range.end).max(range.start)
    })
}
