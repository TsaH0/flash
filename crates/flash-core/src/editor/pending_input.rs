//! Keys that read the next key: `f t F T` find a char, `r` replaces with
//! one, and (later) `"` names a register and insert `C-r` pastes one. The
//! command records what it waits for; the next key goes to it before any
//! keymap lookup (`Editor::key`).
//!
//! **Ownership**: the argument belongs to the pane, document and mode it
//! was asked for in. A focus or mode change cancels it, and a key arriving
//! in another pane, document or mode, or with a prompt open, drops it and
//! acts as usual.
//!
//! **Keys** (Helix 25.07.1, `helix-term/src/commands.rs:1536-1732`): a
//! character key is taken whatever its modifiers; `ret` means a line ending
//! (for a find, the line's end, CRLF as one); `tab` is `\t`; any other key
//! cancels.
//!
//! The finds port Helix's `find_char_impl`, `find_next_char_impl`,
//! `find_prev_char_impl` and `find_char_line_ending`. They count chars
//! over the whole document, as Helix does, on byte offsets here.

use std::num::NonZeroUsize;

use super::mode::{self, ModeId};
use super::{DocumentId, Editor, Effects, KeyCode, KeyEvent, KeySeq, ViewId};
use crate::changeset::ChangeSet;
use crate::selection::Range;
use crate::text::{Text, TextError};
use crate::transaction::{Transaction, TransactionError};

/// What a pending argument is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InputKind {
    /// `f` (`till: false`) or `t`, forward or (`backward`) `F`/`T`; with
    /// `extend`, the selection keeps its anchor; `labeled`: the further
    /// matches on screen then get labels (as flash.nvim's char mode).
    FindChar {
        till: bool,
        backward: bool,
        extend: bool,
        labeled: bool,
    },
    /// `r`: every grapheme of every selection becomes the char.
    Replace,
    /// `"`: the char names the register for the next command.
    SelectRegister,
    /// Insert `C-r`: the char's register is pasted at each cursor.
    InsertRegister,
    /// `m i` / `m a` (`around`): the char names the text object.
    TextObject { around: bool },
    /// `m s`: the char's pair goes around each selection (`ret`: the line
    /// ending).
    SurroundAdd,
    /// `m r`, first key: the pair to replace (`m`: the closest).
    SurroundReplace,
    /// `m r`, second key: the new pair for `positions` (open and close per
    /// range); any other key puts `restore` back.
    SurroundReplaceTo {
        positions: Vec<usize>,
        restore: crate::Selection,
    },
    /// `m d`: the pair to delete (`m`: the closest).
    SurroundDelete,
    /// Jump labels: the first letter, then (`first`: its offset into the
    /// targets) the second.
    JumpLabel { first: Option<usize> },
    /// A command that asked for a key of its own (a plugin's, through
    /// [`Editor::read_key`](super::Editor::read_key)): given any key, by
    /// name, running as whoever asked.
    Command {
        id: super::command::CommandId,
        acting: super::Owner,
    },
    /// A labeled find's labels: one letter jumps to its match; any other
    /// key drops them and acts as usual (Esc only drops them).
    FindLabel,
}

/// A command waiting for the next key.
#[derive(Debug, Clone)]
pub(crate) struct PendingInput {
    kind: InputKind,
    view: ViewId,
    doc: DocumentId,
    mode: ModeId,
    /// The document's revision and the view's selection version once the
    /// event that asked for it settled: an edit (a paste) or a new
    /// selection (a definition reply, a click) while it waits makes what it
    /// holds stale, so it is dropped.
    revision: crate::document::Revision,
    selection: Option<u64>,
    /// Asked during the event being handled: stamped at its end, so the
    /// command's own selection change (`m r` shows the pair) is its own.
    fresh: bool,
    count: Option<NonZeroUsize>,
    /// The keys that asked for it, for the status line.
    keys: KeySeq,
}

/// The last repeatable motion, for `A-.` (Helix's `last_motion`: the
/// find with its own count and extend flag).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LastMotion {
    FindChar {
        till: bool,
        backward: bool,
        extend: bool,
        ch: char,
        count: usize,
    },
}

/// The argument a key gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arg {
    Char(char),
    LineEnding,
}

fn arg_of(key: KeyEvent) -> Option<Arg> {
    match key.code {
        KeyCode::Char(c) => Some(Arg::Char(c)),
        KeyCode::Enter => Some(Arg::LineEnding),
        KeyCode::Tab => Some(Arg::Char('\t')),
        _ => None,
    }
}

impl Editor {
    /// Waits for the next key on behalf of `view` (in its current mode).
    pub(crate) fn await_input(
        &mut self,
        view: ViewId,
        kind: InputKind,
        count: Option<NonZeroUsize>,
    ) -> Effects {
        let Some(v) = self.views.get(view) else {
            return Effects::default();
        };
        let Some(d) = self.documents.get(v.doc) else {
            return Effects::default();
        };
        let (revision, selection) = (d.revision(), d.selection_version(view));
        self.pending_input = Some(PendingInput {
            kind,
            view,
            doc: v.doc,
            mode: v.mode,
            revision,
            selection,
            fresh: true,
            count,
            keys: KeySeq::new(),
        });
        Effects {
            pending: true,
            ..Effects::default()
        }
    }

    /// Whether a command waits for the next key.
    pub fn awaiting_input(&self) -> bool {
        self.pending_input.is_some()
    }

    /// The keys of the command waiting for the next key (the status line
    /// shows them as pending), empty if none waits.
    pub fn awaiting_keys(&self) -> &[KeyEvent] {
        self.pending_input.as_ref().map_or(&[], |p| &p.keys)
    }

    /// Records the keys that started the argument just asked for.
    pub(crate) fn label_input(&mut self, keys: KeySeq) {
        if let Some(p) = self.pending_input.as_mut().filter(|p| p.keys.is_empty()) {
            p.keys = keys;
        }
    }

    /// The view a pending argument was asked for in, if any.
    pub(crate) fn pending_input_view(&self) -> Option<ViewId> {
        self.pending_input.as_ref().map(|p| p.view)
    }

    /// Whether the pending argument still belongs to what is shown: no
    /// prompt, its view focused in its mode on its document, and that
    /// document at its revision.
    fn input_owned(&self, p: &PendingInput) -> bool {
        self.prompt.is_none()
            && self.focus == Some(p.view)
            && self
                .views
                .get(p.view)
                .is_some_and(|v| v.doc == p.doc && v.mode == p.mode)
            && self.documents.get(p.doc).is_some_and(|d| {
                d.revision() == p.revision && d.selection_version(p.view) == p.selection
            })
    }

    /// At the end of an event: stamps a pending argument the event asked
    /// for with the state it settled in, or ends one the event made stale
    /// (an edit or a new selection while it waited); whether it ended one.
    pub(crate) fn settle_input(&mut self) -> bool {
        let stamp = self
            .pending_input
            .as_ref()
            .filter(|p| p.fresh)
            .and_then(|p| {
                let d = self.documents.get(p.doc)?;
                Some((d.revision(), d.selection_version(p.view)))
            });
        if let (Some(p), Some((revision, selection))) = (self.pending_input.as_mut(), stamp) {
            (p.revision, p.selection, p.fresh) = (revision, selection, false);
            return false;
        }
        match &self.pending_input {
            Some(p) if !self.input_owned(p) => {
                self.cancel_input();
                true
            }
            _ => false,
        }
    }

    /// Drops a pending argument (a focus or mode change), and any jump
    /// labels waiting with it.
    pub(crate) fn cancel_input(&mut self) {
        if let Some(p) = self.pending_input.take() {
            self.abandon(p);
        }
        self.labels = None;
    }

    /// Ends `p` without its key. An `m r` wait puts back the selection it
    /// replaced with the pair's positions, if the document and the view's
    /// selection are still as it left them (a question or a mode change
    /// ended it), so that a following `d` does not delete the brackets.
    /// After an edit or a new selection, nothing is put back over them.
    fn abandon(&mut self, p: PendingInput) {
        self.labels = None;
        let InputKind::SurroundReplaceTo { restore, .. } = p.kind else {
            return;
        };
        let untouched = self.views.get(p.view).is_some_and(|v| v.doc == p.doc)
            && self.documents.get(p.doc).is_some_and(|d| {
                d.revision() == p.revision && d.selection_version(p.view) == p.selection
            });
        if untouched {
            let _ = self.set_selection(p.view, restore);
        }
    }

    /// Gives `key` to a pending argument: `Some` if it took the key
    /// (resolved or cancelled), `None` if none waits or the argument is
    /// no longer owned (it is dropped and the key acts as usual).
    pub(crate) fn feed_input(&mut self, key: KeyEvent) -> Option<Effects> {
        let p = self.pending_input.take()?;
        let owned = self.input_owned(&p);
        // Jump labels made stale (an edit, a paste, a new selection) are
        // not on screen: their wait is gone and the key acts as usual.
        let stale = matches!(p.kind, InputKind::JumpLabel { .. } | InputKind::FindLabel)
            && !self.labels_current();
        if !owned || stale {
            self.abandon(p);
            return None;
        }
        let done = Effects {
            pending: true,
            ..Effects::default()
        };
        if p.kind == InputKind::FindLabel {
            return self.find_label_key(p.view, key).map(|fx| done.or(fx));
        }
        if let InputKind::Command { id, acting } = p.kind {
            let name = super::key_name(key);
            let cx = super::Context {
                arg: Some(&name),
                ..super::Context::default()
            };
            return Some(done.or(self.acting_as(acting, |ed| ed.run(id, &cx))));
        }
        let Some(arg) = arg_of(key) else {
            // `m r`'s second key: any other key puts the selection back
            // (Helix restores it on a non-char key).
            if let InputKind::SurroundReplaceTo { restore, .. } = p.kind {
                return Some(done.or(self.surround_replace_to(p.view, Vec::new(), restore, None)));
            }
            self.labels = None;
            return Some(done);
        };
        let count = p.count.map_or(1, NonZeroUsize::get);
        let fx = match (p.kind, arg) {
            (
                InputKind::FindChar {
                    till,
                    backward,
                    extend,
                    labeled,
                },
                Arg::Char(ch),
            ) => {
                let motion = LastMotion::FindChar {
                    till,
                    backward,
                    extend,
                    ch,
                    count,
                };
                self.last_motion = Some(motion);
                let origin = labeled
                    .then(|| self.selection(p.view).map(|s| *s.primary()))
                    .flatten();
                let fx = self.apply_motion(p.view, motion);
                match origin {
                    Some(origin) => fx.or(self.start_find_labels(p.view, motion, origin)),
                    None => fx,
                }
            }
            (
                InputKind::FindChar {
                    till,
                    backward,
                    extend,
                    ..
                },
                Arg::LineEnding,
            ) => self.find_line_ending(p.view, !till, backward, extend, count),
            // Taken above, before any key is read as an argument.
            (InputKind::FindLabel | InputKind::Command { .. }, _) => Effects::default(),
            (InputKind::Replace, arg) => self.replace_graphemes(p.view, arg),
            // Registers take a character key only (Helix's `event.char()`).
            // The count typed before `"` stays for the next command.
            (InputKind::SelectRegister, Arg::Char(c)) if key.code == KeyCode::Char(c) => {
                self.selected_register = Some(c);
                self.count = p.count;
                Effects::default()
            }
            (InputKind::InsertRegister, Arg::Char(c)) if key.code == KeyCode::Char(c) => {
                self.paste(p.view, c, super::commands::Paste::Cursor, count)
            }
            (InputKind::SelectRegister | InputKind::InsertRegister, _) => Effects::default(),
            // An object takes a character key only (Helix's `event.char()`).
            (InputKind::TextObject { around }, Arg::Char(c)) if key.code == KeyCode::Char(c) => {
                self.select_textobject(p.view, around, c, count)
            }
            (InputKind::TextObject { .. }, _) => Effects::default(),
            // Surround takes a character key (and `m s` the line ending).
            (InputKind::SurroundAdd, Arg::Char(c)) if key.code == KeyCode::Char(c) => {
                self.surround_add(p.view, Some(c))
            }
            (InputKind::SurroundAdd, Arg::LineEnding) => self.surround_add(p.view, None),
            (InputKind::SurroundReplace, Arg::Char(c)) if key.code == KeyCode::Char(c) => {
                self.surround_replace(p.view, c, count)
            }
            (InputKind::SurroundReplaceTo { positions, restore }, arg) => {
                let to = match arg {
                    Arg::Char(c) if key.code == KeyCode::Char(c) => Some(c),
                    _ => None,
                };
                self.surround_replace_to(p.view, positions, restore, to)
            }
            (InputKind::SurroundDelete, Arg::Char(c)) if key.code == KeyCode::Char(c) => {
                self.surround_delete(p.view, c, count)
            }
            (
                InputKind::SurroundAdd | InputKind::SurroundReplace | InputKind::SurroundDelete,
                _,
            ) => Effects::default(),
            // A label letter: a plain char key (Helix: no modifiers).
            (InputKind::JumpLabel { first }, arg) => {
                let letter = match arg {
                    Arg::Char(c) if key == KeyEvent::plain(KeyCode::Char(c)) => Some(c),
                    _ => None,
                };
                self.jump_label_key(p.view, first, letter)
            }
        };
        Some(done.or(fx))
    }

    /// The last find's character, whether it stopped before it, and whether
    /// it went backward: what `repeat-last-motion` repeats.
    pub fn last_find(&self) -> Option<(char, bool, bool)> {
        let LastMotion::FindChar {
            till, backward, ch, ..
        } = self.last_motion?;
        Some((ch, till, backward))
    }

    /// `A-.`: the last find again, `count` times.
    pub(crate) fn repeat_last_motion(&mut self, view: ViewId, count: usize) -> Effects {
        let Some(motion) = self.last_motion else {
            return Effects::default();
        };
        let mut fx = Effects::default();
        for _ in 0..count {
            let before = self.selection(view).cloned();
            fx = fx.or(self.apply_motion(view, motion));
            // Nothing moved: more of the same would not either (a huge
            // count).
            if self.selection(view) == before.as_ref() {
                break;
            }
        }
        fx
    }

    fn apply_motion(&mut self, view: ViewId, motion: LastMotion) -> Effects {
        let LastMotion::FindChar {
            till,
            backward,
            extend,
            ch,
            count,
        } = motion;
        self.map_ranges(view, |text, r| {
            let start = search_start(text, r);
            let found = if backward {
                find_prev(text, ch, start, count, !till)
            } else {
                find_next(text, ch, start, count, !till)
            };
            match found {
                Some(at) => land(text, r, at, extend),
                None => Ok(r),
            }
        })
    }

    /// `f ret`/`t ret` (and `F`/`T`): Helix's `find_char_line_ending`.
    fn find_line_ending(
        &mut self,
        view: ViewId,
        inclusive: bool,
        backward: bool,
        extend: bool,
        count: usize,
    ) -> Effects {
        self.map_ranges(view, |text, r| {
            let cursor = mode::cursor_grapheme(text, r)?;
            let line = text.line_of_offset(cursor)?;
            let end_of = |l: usize| text.line_range(l).map(|range| range.end);
            let lines = text.line_count();
            let target = if backward {
                let on_edge = text.line_start(line)? == cursor && !inclusive;
                let back = count - 1 + usize::from(on_edge);
                match line.checked_sub(back) {
                    Some(l) if l > 0 => l,
                    _ => return Ok(r),
                }
            } else {
                let on_edge = end_of(line)? == cursor;
                let l = line + count - 1 + usize::from(on_edge);
                if l + 1 >= lines {
                    return Ok(r);
                }
                l
            };
            let at = match (backward, inclusive) {
                (false, true) => end_of(target)?,
                (false, false) => prev_char(text, end_of(target)?),
                (true, true) => end_of(target - 1)?,
                (true, false) => text.line_start(target)?,
            };
            land(text, r, at, extend)
        })
    }

    /// `r`: each grapheme of each non-empty selection becomes `arg` (the
    /// document's line ending for `ret`), as one undo step; select mode
    /// ends (Helix's `replace`).
    fn replace_graphemes(&mut self, view: ViewId, arg: Arg) -> Effects {
        let mut buf = [0u8; 4];
        let fx = self.edit(view, false, |text, sel, ending| {
            let with = match arg {
                Arg::Char(c) => &*c.encode_utf8(&mut buf),
                Arg::LineEnding => ending.as_str(),
            };
            // A range inside a grapheme is widened to whole graphemes
            // first, so every grapheme it touches is replaced; ranges that
            // then overlap (two in one grapheme) are replaced once.
            let mut spans: Vec<(usize, usize)> = Vec::new();
            for r in sel.ranges().iter().filter(|r| !r.is_empty()) {
                text.check_offset(r.start())?;
                text.check_offset(r.end())?;
                let (start, end) = (
                    mode::floor_grapheme(text, r.start()),
                    mode::ceil_grapheme(text, r.end()),
                );
                match spans.last_mut() {
                    Some(last) if start < last.1 => last.1 = last.1.max(end),
                    _ => spans.push((start, end)),
                }
            }
            let mut edits = Vec::new();
            for (start, end) in spans {
                let n = text
                    .graphemes(start, crate::text::Direction::Forward)?
                    .scan(start, |pos, g| {
                        *pos += g.len();
                        Some(*pos)
                    })
                    .take_while(|&e| e <= end)
                    .count();
                edits.push((start..end, with.repeat(n)));
            }
            let changes =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            // The current selection mapped: each range covers its new text.
            Ok(Transaction::new(changes, None))
        });
        if self
            .views
            .get(view)
            .is_some_and(|v| v.mode == ModeId::EXTEND)
        {
            fx.or(self.set_mode(view, ModeId::NORMAL))
        } else {
            fx
        }
    }
}

/// Where a find starts: the range's last char if it points forward, else
/// its head (Helix's `search_start_pos`, by char).
pub(super) fn search_start(text: &Text, r: Range) -> usize {
    if r.anchor() < r.head() {
        prev_char(text, r.head())
    } else {
        r.head()
    }
}

/// The selection a find lands on: from the cursor to `at` in normal mode,
/// from the anchor with `extend` (Helix's `put_cursor`). A char found
/// inside a grapheme (a combining mark) lands on the whole grapheme, so no
/// later edit splits it.
pub(super) fn land(text: &Text, r: Range, at: usize, extend: bool) -> Result<Range, TextError> {
    text.check_offset(at)?;
    let at = mode::floor_grapheme(text, at);
    if extend {
        mode::put_cursor(text, r, at)
    } else {
        let cursor = mode::cursor_grapheme(text, r)?;
        mode::put_cursor(text, Range::point(cursor), at)
    }
}

/// The start of the char before `pos` (or 0).
pub(super) fn prev_char(text: &Text, pos: usize) -> usize {
    if pos == 0 {
        0
    } else {
        text.floor_char_boundary(pos - 1)
    }
}

/// The byte offset of the `n`th `ch` at or after `from`, scanning chars
/// forward without allocating (Helix's `find_nth_next`).
fn nth_next(text: &Text, ch: char, from: usize, n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    let mut left = n;
    let mut at = from;
    while let Some((chunk, start)) = text.chunk_containing(at) {
        for (i, c) in chunk.get(at - start..)?.char_indices() {
            if c == ch {
                left -= 1;
                if left == 0 {
                    return Some(at + i);
                }
            }
        }
        at = start + chunk.len();
    }
    None
}

/// The byte offset of the `n`th `ch` before `before`, scanning chars
/// backward without allocating (Helix's `find_nth_prev`).
fn nth_prev(text: &Text, ch: char, before: usize, n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    let mut left = n;
    let mut at = before;
    while at > 0 {
        let (chunk, start) = text.chunk_containing(at - 1)?;
        for (i, c) in chunk.get(..at - start)?.char_indices().rev() {
            if c == ch {
                left -= 1;
                if left == 0 {
                    return Some(start + i);
                }
            }
        }
        at = start;
    }
    None
}

/// The first `ch` at or after `from` and before `end` (a char boundary),
/// scanning no further: labels look only at what is on screen.
pub(super) fn next_before(text: &Text, ch: char, from: usize, end: usize) -> Option<usize> {
    let mut at = from;
    while at < end {
        let (chunk, start) = text.chunk_containing(at)?;
        let stop = (start + chunk.len()).min(end);
        for (i, c) in chunk.get(at - start..stop - start)?.char_indices() {
            if c == ch {
                return Some(at + i);
            }
        }
        at = start + chunk.len();
    }
    None
}

/// The last `ch` before `before` and at or after `start` (a char
/// boundary), scanning no further.
pub(super) fn prev_after(text: &Text, ch: char, before: usize, start: usize) -> Option<usize> {
    let mut at = before;
    while at > start {
        let (chunk, chunk_start) = text.chunk_containing(at - 1)?;
        let low = chunk_start.max(start);
        for (i, c) in chunk
            .get(low - chunk_start..at - chunk_start)?
            .char_indices()
            .rev()
        {
            if c == ch {
                return Some(low + i);
            }
        }
        at = chunk_start;
    }
    None
}

/// `f` (`inclusive`) or `t` forward from the char at `start`.
pub(super) fn find_next(
    text: &Text,
    ch: char,
    start: usize,
    n: usize,
    inclusive: bool,
) -> Option<usize> {
    let from = text
        .char_at(start)
        .map_or(text.byte_len(), |c| start + c.len_utf8());
    if inclusive {
        nth_next(text, ch, from, n)
    } else {
        let n = if text.char_at(from) == Some(ch) {
            n + 1
        } else {
            n
        };
        nth_next(text, ch, from, n).map(|at| prev_char(text, at))
    }
}

/// `F` (`inclusive`) or `T` backward from the char at `start`.
pub(super) fn find_prev(
    text: &Text,
    ch: char,
    start: usize,
    n: usize,
    inclusive: bool,
) -> Option<usize> {
    if inclusive {
        nth_prev(text, ch, start, n)
    } else {
        let n = if text.char_at(prev_char(text, start)) == Some(ch) {
            n + 1
        } else {
            n
        };
        nth_prev(text, ch, start, n).map(|at| {
            text.char_at(at)
                .map_or(at, |c| (at + c.len_utf8()).min(text.byte_len()))
        })
    }
}
