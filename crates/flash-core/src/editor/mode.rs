//! Modes (PLAN 2.5, Stage 7): data, registered through the same API
//! plugins will use, held per view.
//!
//! A mode's flags say how keys and selections behave in it:
//! `insert_unbound` (an unbound printable key is inserted), `min_grapheme`
//! (every range covers at least one grapheme, PLAN 2.5's normal mode), and
//! `extend` (motions extend instead of move). Keys come from the mode's
//! keymap layers; the cursor shape from the `cursor-shape-<mode>` option.
//!
//! # The block cursor
//!
//! In a `min_grapheme` mode the cursor is a grapheme, drawn as a block: the
//! last grapheme of a forward range, the first of a backward one, the one
//! at the head of an empty range (only at the end of the text). Motions
//! there run from the cursor grapheme's start; a move makes the range that
//! grapheme alone, an extend keeps the anchor grapheme and spans to the new
//! cursor grapheme (flipping direction when they cross).

use std::collections::HashMap;
use std::fmt;

#[cfg(test)]
mod tests;

use super::owner::Owner;
use super::slots::{SlotKey, Slots};
use super::{Editor, Effects, OptionId, OptionKind, OptionValue, ViewId};
use crate::motion::word::{WordTarget, align, word_move};
use crate::selection::{Range, Selection};
use crate::text::{Direction, Text, TextError};
use crate::{Motion, Movement};

/// A registered mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModeId(pub(crate) SlotKey);

impl ModeId {
    pub const NORMAL: ModeId = ModeId::at(0);
    pub const INSERT: ModeId = ModeId::at(1);
    pub const EXTEND: ModeId = ModeId::at(2);
    /// The one-line text prompt (file names, the command line).
    pub const PROMPT: ModeId = ModeId::at(3);
    /// A yes/no question in the prompt line.
    pub const QUESTION: ModeId = ModeId::at(4);
    /// The completion list (Stage 10): a key layer only, resolved before
    /// the view's mode while the list is open; no view is ever in it.
    pub const COMPLETION: ModeId = ModeId::at(5);
    /// The `*compilation*` output pane (Stage 11c-1): a key layer only,
    /// resolved before normal mode while the focused view shows the
    /// compilation's document; no view is ever in it.
    pub const COMPILATION: ModeId = ModeId::at(6);
    /// An open picker (Stage 11c-2): its layer takes every key while it is
    /// open; unbound printable keys are typed into its query.
    pub const PICKER: ModeId = ModeId::at(7);
    /// A terminal pane taking keys (Stage 13d-2 D7): an unbound key goes
    /// to the program as bytes.
    pub const TERMINAL: ModeId = ModeId::at(8);
    /// A declarative UI surface taking keys (ADR-020): an unbound
    /// printable key types into its focused input, any other goes to its
    /// owner.
    pub const SURFACE: ModeId = ModeId::at(9);

    /// The ID at `index`, generation 0 (built-ins; tests).
    pub(crate) const fn at(index: u32) -> ModeId {
        ModeId(SlotKey::builtin(index))
    }
}

/// How a mode treats keys and selections.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModeFlags {
    pub insert_unbound: bool,
    /// An unbound key goes to the focused terminal's program (Stage
    /// 13d-2; only the built-in `terminal` mode).
    pub terminal_unbound: bool,
    pub min_grapheme: bool,
    pub extend: bool,
}

/// How the terminal cursor is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

const SHAPES: &[&str] = &["block", "bar", "underline"];

/// Error from registering a mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModeError {
    Duplicate(String),
    BadName(String),
    /// The owner was removed (DECISIONS 122).
    Retired(Owner),
}

impl fmt::Display for ModeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModeError::Duplicate(n) => write!(f, "mode {n:?} already exists"),
            ModeError::BadName(n) => write!(f, "bad mode name {n:?}"),
            ModeError::Retired(o) => write!(f, "owner {} was removed", o.get()),
        }
    }
}

impl std::error::Error for ModeError {}

#[derive(Debug, Clone)]
struct ModeDef {
    name: String,
    owner: Owner,
    flags: ModeFlags,
    cursor_shape: OptionId,
}

/// One mode as listed by [`Modes::iter`].
#[derive(Debug, Clone, Copy)]
pub struct ModeInfo<'a> {
    pub id: ModeId,
    pub name: &'a str,
    pub owner: Owner,
    pub flags: ModeFlags,
}

/// The mode registry.
#[derive(Debug, Clone, Default)]
pub struct Modes {
    defs: Slots<ModeDef>,
    by_name: HashMap<String, ModeId>,
    /// Removed modes' names, so an event about one still names it (owner
    /// review of 12c). One per mode ever removed.
    removed: HashMap<ModeId, Box<str>>,
}

impl Modes {
    /// Mode `id`'s name, also after it was removed.
    pub fn name_of(&self, id: ModeId) -> Option<&str> {
        match self.defs.get(id.0) {
            Some(def) => Some(&def.name),
            None => self.removed.get(&id).map(|n| &**n),
        }
    }

    pub fn id(&self, name: &str) -> Option<ModeId> {
        self.by_name.get(name).copied()
    }

    pub fn info(&self, id: ModeId) -> Option<ModeInfo<'_>> {
        let d = self.defs.get(id.0)?;
        Some(ModeInfo {
            id,
            name: &d.name,
            owner: d.owner,
            flags: d.flags,
        })
    }

    /// Every live mode, by slot: the built-ins first.
    pub fn iter(&self) -> impl Iterator<Item = ModeInfo<'_>> {
        self.defs.iter().map(|(key, d)| ModeInfo {
            id: ModeId(key),
            name: &d.name,
            owner: d.owner,
            flags: d.flags,
        })
    }

    /// Slots in use or free (bounded by the most modes live at once).
    pub(crate) fn capacity(&self) -> usize {
        self.defs.capacity()
    }

    /// The flags of `id`; a removed mode behaves as normal mode.
    pub fn flags(&self, id: ModeId) -> ModeFlags {
        self.info(id)
            .or_else(|| self.info(ModeId::NORMAL))
            .map_or_else(ModeFlags::default, |i| i.flags)
    }

    fn cursor_option(&self, id: ModeId) -> Option<OptionId> {
        Some(self.defs.get(id.0)?.cursor_shape)
    }
}

impl Editor {
    /// The mode registry.
    pub fn modes(&self) -> &Modes {
        &self.modes
    }

    /// Registers a mode and its `cursor-shape-<name>` option. A removed
    /// owner registers nothing.
    pub fn register_mode(
        &mut self,
        name: &str,
        owner: Owner,
        flags: ModeFlags,
        cursor: CursorShape,
    ) -> Result<ModeId, ModeError> {
        self.owners
            .check(owner)
            .map_err(|_| ModeError::Retired(owner))?;
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(ModeError::BadName(name.to_owned()));
        }
        if self.modes.by_name.contains_key(name) {
            return Err(ModeError::Duplicate(name.to_owned()));
        }
        let option = self
            .options
            .register(
                &format!("cursor-shape-{name}"),
                owner,
                "Cursor shape in this mode: block, bar, or underline.",
                OptionKind::choice(SHAPES),
                OptionValue::Choice(cursor as u16),
            )
            .map_err(|_| ModeError::Duplicate(name.to_owned()))?;
        let Some(key) = self.modes.defs.insert(ModeDef {
            name: name.to_owned(),
            owner,
            flags,
            cursor_shape: option,
        }) else {
            let _ = self.options.remove(option);
            return Err(ModeError::BadName(name.to_owned()));
        };
        let id = ModeId(key);
        self.modes.by_name.insert(name.to_owned(), id);
        Ok(id)
    }

    /// Removes the modes of `owner`: their views return to normal mode and
    /// their key layers go.
    pub(crate) fn remove_modes_of(&mut self, owner: Owner) {
        let ids: Vec<ModeId> = self
            .modes
            .iter()
            .filter(|m| m.owner == owner && m.owner != Owner::BUILTIN)
            .map(|m| m.id)
            .collect();
        for id in ids {
            if let Some(def) = self.modes.defs.remove(id.0) {
                self.modes.by_name.remove(&def.name);
                self.modes.removed.insert(id, def.name.clone().into());
            }
            self.keymap.remove_mode(id);
            let views: Vec<ViewId> = self
                .views
                .iter()
                .filter(|(_, v)| v.mode == id)
                .map(|(k, _)| k)
                .collect();
            for v in views {
                self.set_mode(v, ModeId::NORMAL);
            }
        }
    }

    /// Registers the built-in modes at their `ModeId` constants.
    pub(crate) fn register_builtin_modes(&mut self) {
        let modes = [
            (
                "normal",
                ModeFlags {
                    min_grapheme: true,
                    ..ModeFlags::default()
                },
                CursorShape::Block,
            ),
            (
                "insert",
                ModeFlags {
                    insert_unbound: true,
                    ..ModeFlags::default()
                },
                CursorShape::Bar,
            ),
            (
                "extend",
                ModeFlags {
                    min_grapheme: true,
                    extend: true,
                    ..ModeFlags::default()
                },
                CursorShape::Block,
            ),
            (
                "prompt",
                ModeFlags {
                    insert_unbound: true,
                    ..ModeFlags::default()
                },
                CursorShape::Bar,
            ),
            ("question", ModeFlags::default(), CursorShape::Block),
            ("completion", ModeFlags::default(), CursorShape::Bar),
            ("compilation", ModeFlags::default(), CursorShape::Block),
            (
                "picker",
                ModeFlags {
                    insert_unbound: true,
                    ..ModeFlags::default()
                },
                CursorShape::Bar,
            ),
            (
                "terminal",
                ModeFlags {
                    terminal_unbound: true,
                    ..ModeFlags::default()
                },
                CursorShape::Block,
            ),
            ("surface", ModeFlags::default(), CursorShape::Bar),
        ];
        for (i, (name, flags, cursor)) in modes.into_iter().enumerate() {
            let id = self.register_mode(name, Owner::BUILTIN, flags, cursor);
            debug_assert_eq!(id, Ok(ModeId::at(i as u32)));
        }
    }

    /// The mode keys resolve in: the prompt's while one is open, the
    /// picker's, a focused surface's, else the focused view's.
    pub fn input_mode(&self) -> ModeId {
        match &self.prompt {
            Some(p) if p.kind().is_question() => ModeId::QUESTION,
            Some(_) => ModeId::PROMPT,
            None if self.picker.is_some() => ModeId::PICKER,
            None if self.focused_surface.is_some() => ModeId::SURFACE,
            None => self
                .focus
                .and_then(|v| self.views.get(v))
                .map_or(ModeId::NORMAL, |v| v.mode),
        }
    }

    /// The cursor shape for the input mode, as `view` resolves the mode's
    /// option.
    pub fn cursor_shape(&self, view: Option<ViewId>) -> CursorShape {
        let mode = if self.picker.is_none() && self.completion_open() {
            ModeId::COMPLETION
        } else {
            self.input_mode()
        };
        let shape = self
            .modes
            .cursor_option(mode)
            .and_then(|o| self.option(o, view));
        match shape {
            Some(OptionValue::Choice(1)) => CursorShape::Bar,
            Some(OptionValue::Choice(2)) => CursorShape::Underline,
            _ => CursorShape::Block,
        }
    }

    /// Puts `view` in `mode`: ends the undo group (through the built-in
    /// mode-change hook), drops a pending key sequence, and in a
    /// `min_grapheme` mode widens empty ranges.
    pub fn set_mode(&mut self, view: ViewId, mode: ModeId) -> Effects {
        let Some(v) = self.views.get_mut(view) else {
            return Effects::default();
        };
        if self.modes.info(mode).is_none() {
            return self.notify(format_args!("no mode #{}", mode.0.index));
        }
        // Only a terminal pane takes keys for its program (Stage 13d-2).
        if mode == ModeId::TERMINAL && !self.terminals.contains_key(v.doc) {
            return self.notify("not a terminal");
        }
        let from = v.mode;
        v.mode = mode;
        // Pending keys belong to the focused pane, a pending argument to
        // the pane that asked: another pane's mode change keeps them
        // (backlog B26).
        if self.focus == Some(view) {
            self.keymap.cancel();
        }
        if from != mode && self.pending_input_view() == Some(view) {
            // A pending argument was asked for in the old mode (11b-1).
            self.cancel_input();
        }
        let mut fx = Effects::default();
        if from != mode {
            fx.mode = true;
            // Hover and completion were asked for in the old mode: their
            // answers (and a pending automatic ask) are not for the new
            // one, even after a mode change and back (review of `411cae1`).
            self.end_mode_calls(view);
            // The hook checkpoints the undo group (PLAN Stage 5); the
            // checkpoint is also made here so it holds without hooks.
            if let Ok(doc) = self.document_of_mut(view) {
                doc.checkpoint();
            }
            self.emit(super::EditorEvent::ModeChanged {
                view,
                from,
                to: mode,
            });
            // Diagnostics held while the view was inserting are shown.
            if let Some(doc) = self.views.get(view).map(|v| v.doc) {
                fx = fx.or(self.release_held_diagnostics(doc));
            }
        }
        fx.or(self.enforce_min(view))
    }

    /// In a `min_grapheme` mode (and with the option on), widens every
    /// empty range to the grapheme after it (empty only at the end of the
    /// text). Allocates only when some range is empty.
    pub(crate) fn enforce_min(&mut self, view: ViewId) -> Effects {
        let Some(v) = self.views.get(view) else {
            return Effects::default();
        };
        if !self.modes.flags(v.mode).min_grapheme || !v.options.normal_min_grapheme {
            return Effects::default();
        }
        let Some(doc) = self.documents.get(v.doc) else {
            return Effects::default();
        };
        let Some(sel) = doc.selection(view) else {
            return Effects::default();
        };
        let text = doc.text();
        let len = text.byte_len();
        if !sel.ranges().iter().any(|r| r.is_empty() && r.head() < len) {
            return Effects::default();
        }
        let ranges = sel.ranges().iter().map(|&r| {
            if r.is_empty() && r.head() < len {
                block(text, r.head()).with_goal_column(r.goal_column())
            } else {
                r
            }
        });
        let primary = sel.primary_index();
        match Selection::new(ranges, primary) {
            Ok(next) => {
                if let Ok(doc) = self.document_of_mut(view)
                    && doc.set_selection(view, next).is_ok()
                {
                    self.emit(super::EditorEvent::SelectionChanged { view });
                    return Effects {
                        selection: true,
                        ..Effects::default()
                    };
                }
                Effects::default()
            }
            Err(_) => Effects::default(),
        }
    }

    /// Applies `motion` to `view` the way its mode does: block moves or
    /// extends in a `min_grapheme` mode, point moves elsewhere; `extend`
    /// (or an extending mode) extends.
    pub(crate) fn mode_motion(&mut self, view: ViewId, motion: Motion, extend: bool) -> Effects {
        let Some(v) = self.views.get(view) else {
            return Effects::default();
        };
        let extend = extend || self.modes.flags(v.mode).extend;
        if !self.block_cursor(view) {
            let movement = if extend {
                Movement::Extend
            } else {
                Movement::Move
            };
            return self.motion(view, motion, movement);
        }
        self.with_layout(view, |ed, layout| {
            ed.map_ranges(view, |text, r| {
                let (a, c) = (anchor_grapheme(text, r)?, cursor_grapheme(text, r)?);
                let from = Range::point(c).with_goal_column(r.goal_column());
                let moved = motion.apply_range_with(text, from, Movement::Move, layout)?;
                let h = moved.head();
                let next = if extend {
                    span(text, a, h)
                } else {
                    block(text, h)
                };
                Ok(next.with_goal_column(moved.goal_column()))
            })
        })
    }

    /// Whether `view`'s cursor is a grapheme (a `min_grapheme` mode with
    /// the option on).
    /// Whether `view` draws its cursors as a block over the cursor
    /// grapheme (normal mode's one-grapheme minimum), not at the head.
    pub fn block_cursor(&self, view: ViewId) -> bool {
        self.views
            .get(view)
            .is_some_and(|v| self.modes.flags(v.mode).min_grapheme && v.options.normal_min_grapheme)
    }

    /// Where `view`'s primary cursor is drawn: the start of the cursor
    /// grapheme with a block cursor, else the head. Scrolling keeps it
    /// visible and the view's [`cursor`](super::View::cursor) describes
    /// it.
    pub fn cursor_position(&self, view: ViewId) -> Option<usize> {
        let v = self.views.get(view)?;
        let doc = self.documents.get(v.doc)?;
        self.range_cursor(view, doc.text(), *doc.selection(view)?.primary())
    }

    pub(super) fn range_cursor(&self, view: ViewId, text: &Text, r: Range) -> Option<usize> {
        if self.block_cursor(view) {
            cursor_grapheme(text, r).ok()
        } else {
            Some(r.head())
        }
    }

    /// Replaces each range with a point at its cursor: the cursor
    /// grapheme's start with a block cursor, else the head.
    pub(crate) fn collapse_to_cursors(&mut self, view: ViewId) -> Effects {
        let block = self.block_cursor(view);
        self.map_ranges(view, move |text, r| {
            Ok(Range::point(if block {
                cursor_grapheme(text, r)?
            } else {
                r.head()
            }))
        })
    }

    /// A word key (Stage 11a): Helix's word motion from each range. In
    /// normal mode the selection becomes the motion's range; extending
    /// (`extend`) keeps the anchor and puts the cursor on the motion's
    /// cursor grapheme (Helix's `extend_word_impl`). `count` words.
    pub(crate) fn word_key(
        &mut self,
        view: ViewId,
        target: WordTarget,
        extend: bool,
        count: usize,
    ) -> Effects {
        self.map_ranges(view, |text, r| {
            // Whole clusters: a search can leave an end inside one.
            let r = align(text, r)?;
            let w = word_move(text, r, target, count)?;
            if extend {
                put_cursor(text, r, cursor_grapheme(text, w)?)
            } else {
                Ok(w)
            }
        })
    }

    /// Replaces every range of `view` with `f`'s result (validated and
    /// normalised); a motion boundary for undo grouping.
    pub(crate) fn map_ranges(
        &mut self,
        view: ViewId,
        mut f: impl FnMut(&Text, Range) -> Result<Range, TextError>,
    ) -> Effects {
        self.reselect(view, |text, sel| {
            // Inline for one range: a motion of one cursor allocates nothing.
            let ranges = sel
                .ranges()
                .iter()
                .map(|&r| f(text, r))
                .collect::<Result<smallvec::SmallVec<[Range; 1]>, TextError>>()
                .map_err(|e| e.to_string())?;
            Selection::new(ranges, sel.primary_index()).map_err(|e| e.to_string())
        })
    }
}

/// The start of the grapheme after `pos` (or `pos` at the end).
pub(crate) fn next(text: &Text, pos: usize) -> usize {
    text.move_graphemes(pos, 1, Direction::Forward)
        .unwrap_or(pos)
}

/// The start of the grapheme before `pos` (or `pos` at the start).
pub(crate) fn prev(text: &Text, pos: usize) -> usize {
    text.move_graphemes(pos, 1, Direction::Backward)
        .unwrap_or(pos)
}

/// The start of the grapheme containing `pos` (`pos` on a boundary).
pub(crate) fn floor_grapheme(text: &Text, pos: usize) -> usize {
    if text.is_grapheme_boundary(pos) {
        pos
    } else {
        prev(text, pos)
    }
}

/// The end of the grapheme containing `pos` (`pos` on a boundary).
pub(crate) fn ceil_grapheme(text: &Text, pos: usize) -> usize {
    if text.is_grapheme_boundary(pos) {
        pos
    } else {
        next(text, pos)
    }
}

/// The range covering the grapheme at `pos` (empty at the end).
pub(crate) fn block(text: &Text, pos: usize) -> Range {
    Range::new(pos, next(text, pos))
}

/// `r` with its cursor put on the grapheme at `at`, keeping the anchor
/// (Helix's `Range::put_cursor` with `extend`): both ends act as
/// one-grapheme blocks, so a cursor crossing the anchor keeps the anchor's
/// grapheme inside the selection.
pub(crate) fn put_cursor(text: &Text, r: Range, at: usize) -> Result<Range, TextError> {
    text.check_offset(at)?;
    let (anchor, head) = (r.anchor(), r.head());
    let anchor = if head >= anchor && at < anchor {
        next(text, anchor)
    } else if head < anchor && at >= anchor {
        prev(text, anchor)
    } else {
        anchor
    };
    Ok(if anchor <= at {
        Range::new(anchor, next(text, at))
    } else {
        Range::new(anchor, at)
    })
}

/// The start of `r`'s cursor grapheme.
pub(crate) fn cursor_grapheme(text: &Text, r: Range) -> Result<usize, TextError> {
    text.check_offset(r.head())?;
    Ok(if r.head() > r.anchor() {
        prev(text, r.head()).max(r.anchor())
    } else {
        r.head()
    })
}

/// The start of `r`'s anchor grapheme (the end it does not move).
fn anchor_grapheme(text: &Text, r: Range) -> Result<usize, TextError> {
    text.check_offset(r.anchor())?;
    Ok(if r.head() < r.anchor() {
        prev(text, r.anchor()).max(r.head())
    } else {
        r.anchor()
    })
}

/// The range from the grapheme at `a` to the grapheme at `c`, both
/// included, with its head on `c`'s side.
fn span(text: &Text, a: usize, c: usize) -> Range {
    if c >= a {
        Range::new(a, next(text, c))
    } else {
        Range::new(next(text, a), c)
    }
}
