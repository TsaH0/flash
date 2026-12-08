// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Ported from Helix (https://github.com/helix-editor/helix), tag 25.07.1,
// commit a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b: helix-term/src/
// commands.rs (`jump_to_word`, `jump_to_label`). Changed from Helix: byte
// offsets, graphemes for the word check, the labels kept in the core for
// the renderer to draw. The full licence is in LICENSES/MPL-2.0.txt.

//! Jump labels (Stage 11b-2): `g w` (and the owner's `ret`) labels the
//! visible words with two letters; typing them selects that word.
//! DECISIONS 082.
//!
//! Find labels (ADR-010): after a labeled find (`find-next-char-labeled`
//! and its kin, helix-mode's `f t F T`) jumps, the further matches of its
//! char on screen get one letter each, as flash.nvim's char mode. A letter
//! jumps there; any other key drops them and acts as usual.

use std::num::NonZeroU8;

use super::command::Context;
use super::mode;
use super::pending_input::{self as finds, InputKind, LastMotion};
use super::{DocumentId, Editor, Effects, KeyCode, KeyEvent, View, ViewId};
use crate::document::{Document, Revision};
use crate::layout::Layout;
use crate::motion::word::{Category, WordTarget, category, word_move};
use crate::text::Direction;
use crate::textobject::line_to_offset;
use crate::{Range, Selection, Text, TextError};

/// Helix's default `jump-label-alphabet`.
pub const JUMP_LABEL_ALPHABET: [char; 26] = [
    'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's',
    't', 'u', 'v', 'w', 'x', 'y', 'z',
];

const ALPHABET: usize = JUMP_LABEL_ALPHABET.len();

/// Find labels' letters: flash.nvim's label order without the keys a find
/// is most often followed by (moves `h j k l`, `i a` to insert, `r`, `d c y`
/// to edit, and `f t` to find again), so those act as usual.
pub const FIND_LABEL_ALPHABET: [char; 14] = [
    's', 'g', 'q', 'w', 'e', 'u', 'o', 'p', 'z', 'x', 'v', 'b', 'n', 'm',
];

/// The two letters of label `i`.
pub fn label_letters(i: usize) -> (char, char) {
    (
        JUMP_LABEL_ALPHABET[(i / ALPHABET) % ALPHABET],
        JUMP_LABEL_ALPHABET[i % ALPHABET],
    )
}

/// The labels shown in a view, waiting for their two letters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpLabels {
    pub view: ViewId,
    pub doc: DocumentId,
    pub revision: Revision,
    /// The candidates, label 0 first, as Helix's ranges (forward ones
    /// from the word's start, backward ones to it).
    pub targets: Vec<Range>,
    /// Select mode: extend from the primary selection.
    pub extend: bool,
    pub primary: Range,
    /// Find labels: the selection each target's letter makes (empty for
    /// word labels). Their targets are points on the matched chars.
    pub(crate) finds: Vec<Range>,
}

impl JumpLabels {
    /// The cells to draw, in offset order: each target's two letters over
    /// its first two graphemes.
    pub fn cells(&self, text: &Text) -> Vec<(usize, char)> {
        if !self.finds.is_empty() {
            // One letter each, over the match; found in scan order, so
            // sorted by offset when forward and reversed when backward.
            let mut out: Vec<_> = self
                .targets
                .iter()
                .zip(FIND_LABEL_ALPHABET)
                .map(|(r, c)| (r.start(), c))
                .collect();
            out.sort_unstable_by_key(|&(at, _)| at);
            return out;
        }
        let mut out = Vec::with_capacity(self.targets.len() * 2);
        for (i, r) in self.targets.iter().enumerate() {
            let (a, b) = label_letters(i);
            out.push((r.start(), a));
            out.push((mode::next(text, r.start()), b));
        }
        out.sort_unstable_by_key(|&(at, _)| at);
        out
    }
}

/// Whether the two graphemes from `pos` (`forward`) or before it are word
/// chars.
fn two_word_graphemes(text: &Text, pos: usize, forward: bool) -> bool {
    let direction = if forward {
        Direction::Forward
    } else {
        Direction::Backward
    };
    text.graphemes(pos, direction).is_ok_and(|g| {
        g.take(2)
            .take_while(|g| category(g) == Category::Word)
            .count()
            == 2
    })
}

/// The bytes of non-word chars after (`forward`) or before `pos`.
fn non_word_run(text: &Text, pos: usize, forward: bool) -> usize {
    let direction = if forward {
        Direction::Forward
    } else {
        Direction::Backward
    };
    text.graphemes(pos, direction).map_or(0, |g| {
        g.take_while(|g| category(g) != Category::Word)
            .map(|g| g.len())
            .sum()
    })
}

/// Whether a candidate starting at an offset is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Shown,
    /// Off screen sideways, on a visible line.
    Hidden,
    /// Hidden, and so is everything up to this offset in the scan's
    /// direction: the scan restarts there (a line start, or where one
    /// grapheme category gives way to another, so the words found from it
    /// are those the scan would have reached).
    Skip(usize),
    /// Past the screen in the scan's direction: nothing further is shown.
    Past,
}

/// What a view shows: its first and last (line, row), its first column,
/// its text width, and whether it wraps.
#[derive(Debug, Clone, Copy)]
struct Screen {
    first: (usize, usize),
    last: (usize, usize),
    left: usize,
    width: usize,
    wrap: bool,
}

impl Screen {
    fn of(v: &mut View, document: &Document) -> Screen {
        let text = document.text();
        let height = usize::from(v.height).max(1);
        let (left, width) = (v.left, usize::from(v.geometry(document).text_width));
        let first = (v.top, v.top_row);
        let mut last = first;
        if !v.layout.is_plain() {
            // Folds or blocks (ADR-015): positions are display rows.
            last = v.layout.step_display(text, first, height as isize - 1);
        } else {
            for _ in 1..height {
                let rows = v.layout.row_count(text, last.0).unwrap_or(1);
                if last.1 + 1 < rows {
                    last.1 += 1;
                } else if last.0 + 1 < text.line_count() {
                    last = (last.0 + 1, 0);
                } else {
                    break;
                }
            }
        }
        Screen {
            first,
            last,
            left,
            width,
            wrap: v.options.soft_wrap,
        }
    }

    /// Where `at` is drawn, for a scan going `forward` or back, and its
    /// line.
    fn place(
        &self,
        layout: &mut Layout,
        text: &Text,
        at: usize,
        forward: bool,
    ) -> Option<(Place, usize)> {
        let Screen {
            first,
            last,
            left,
            width,
            wrap,
        } = *self;
        let loc = layout.locate(text, at)?;
        let row = (loc.line, layout.display_row(loc.line, loc.row));
        if layout.display().is_hidden(loc.line) {
            return None;
        }
        let (before, after) = (loc.column < left, loc.column >= left + width);
        // Forward: below the last row, or right of the last line's
        // edge; backward: above the first, or left of its edge.
        let past = if forward {
            row > last || (row.0 == last.0 && !wrap && after)
        } else {
            row < first || (row.0 == first.0 && !wrap && before)
        };
        let place = if past {
            Place::Past
        } else if !wrap && before {
            Place::Left
        } else if !wrap && after {
            Place::Right
        } else {
            Place::Shown
        };
        Some((place, loc.line))
    }
}

/// Where a grapheme is drawn relative to the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Shown,
    /// Left of the left edge, or right of the right edge (no wrap).
    Left,
    Right,
    /// Past the screen in the scan's direction.
    Past,
}

/// The start of the run of graphemes of `pos`'s category that holds `pos`
/// (a word boundary at or before it).
fn run_start(text: &Text, pos: usize) -> usize {
    let Some(c) = text
        .graphemes(pos, Direction::Forward)
        .ok()
        .and_then(|mut g| g.next())
        .map(|g| category(&g))
    else {
        return pos;
    };
    let back: usize = text.graphemes(pos, Direction::Backward).map_or(0, |g| {
        g.take_while(|g| category(g) == c).map(|g| g.len()).sum()
    });
    pos - back
}

/// The end of the run of graphemes of `pos`'s category that starts at or
/// holds `pos` (a word boundary at or after it).
fn run_end(text: &Text, pos: usize) -> usize {
    let mut g = match text.graphemes(pos, Direction::Forward) {
        Ok(g) => g,
        Err(_) => return pos,
    };
    let Some(first) = g.next() else {
        return pos;
    };
    let c = category(&first);
    pos + first.len()
        + g.take_while(|g| category(g) == c)
            .map(|g| g.len())
            .sum::<usize>()
}

/// Helix's `jump_to_word` candidates between `start` and `end` around
/// `cursor`: one forward (by next word end) and one backward (by previous
/// word start) in turn, words of two word graphemes or more, at most
/// 26 × 26. Only words `seen` (given the word's start and whether the
/// scan goes forward) calls shown are kept (a Stage 11b-2 review: Helix
/// labels lines, so words scrolled away sideways or wrapped below the
/// screen took labels no one could see).
fn candidates(
    text: &Text,
    cursor: usize,
    start: usize,
    end: usize,
    seen: &mut dyn FnMut(usize, bool) -> Seen,
) -> Result<Vec<Range>, TextError> {
    let limit = ALPHABET * ALPHABET;
    let mut words = Vec::new();
    let mut fwd = Range::point(cursor);
    let mut rev = Range::point(cursor);
    let on_word = text
        .graphemes(cursor, Direction::Forward)?
        .next()
        .is_some_and(|g| !matches!(category(&g), Category::Whitespace | Category::Eol));
    if on_word {
        let word_end = word_move(text, fwd, WordTarget::NextWordEnd, 1)?;
        // Single-grapheme words need a special case (Helix).
        if word_end.anchor() == cursor {
            fwd = word_end;
        }
        let word_start = word_move(text, rev, WordTarget::PrevWordStart, 1)?;
        if word_start.anchor() == mode::next(text, cursor) {
            rev = word_start;
        }
    }
    let (mut fwd_done, mut rev_done) = (false, false);
    loop {
        let mut changed = false;
        while !fwd_done && fwd.head() < end {
            fwd = word_move(text, fwd, WordTarget::NextWordEnd, 1)?;
            if !two_word_graphemes(text, fwd.head(), false) {
                continue;
            }
            changed = true;
            fwd = Range::new(
                fwd.anchor() + non_word_run(text, fwd.anchor(), true),
                fwd.head(),
            );
            match seen(fwd.start(), true) {
                Seen::Shown => {}
                Seen::Hidden => continue,
                Seen::Skip(to) => {
                    if to > fwd.head() {
                        fwd = Range::point(to);
                    }
                    continue;
                }
                Seen::Past => {
                    fwd_done = true;
                    break;
                }
            }
            words.push(fwd);
            if words.len() == limit {
                return Ok(words);
            }
            break;
        }
        while !rev_done && rev.head() > start {
            rev = word_move(text, rev, WordTarget::PrevWordStart, 1)?;
            if !two_word_graphemes(text, rev.head(), true) {
                continue;
            }
            changed = true;
            rev = Range::new(
                rev.anchor() - non_word_run(text, rev.anchor(), false),
                rev.head(),
            );
            match seen(rev.start(), false) {
                Seen::Shown => {}
                Seen::Hidden => continue,
                Seen::Skip(to) => {
                    if to < rev.head() {
                        rev = Range::point(to);
                    }
                    continue;
                }
                Seen::Past => {
                    rev_done = true;
                    break;
                }
            }
            words.push(rev);
            if words.len() == limit {
                return Ok(words);
            }
            break;
        }
        if !changed {
            return Ok(words);
        }
    }
}

impl Editor {
    /// The labels on screen, if any are waiting (and still for the text
    /// they were made for).
    pub fn jump_labels(&self) -> Option<&JumpLabels> {
        // Not drawn under a prompt or question, which owns the keys
        // (review of `c084354`).
        (self.labels_current() && self.awaiting_input() && self.prompt.is_none())
            .then_some(self.labels.as_ref())
            .flatten()
    }

    /// Whether the labels are still for what is shown: their view focused,
    /// its document at their revision, and its primary selection the one
    /// they were laid out around (a paste, a click or a reply changes one).
    pub(crate) fn labels_current(&self) -> bool {
        let Some(l) = self.labels.as_ref() else {
            return false;
        };
        self.focus == Some(l.view)
            && self.documents.get(l.doc).is_some_and(|d| {
                d.revision() == l.revision
                    && d.selection(l.view)
                        .is_some_and(|s| *s.primary() == l.primary)
            })
    }

    /// Ends a label wait whose labels went stale; whether one did.
    pub(crate) fn drop_stale_labels(&mut self) -> bool {
        if self.labels.is_none() || self.labels_current() {
            return false;
        }
        self.cancel_input();
        true
    }

    /// `g w`: labels the words on `view`'s visible lines and waits for two
    /// letters (Helix's `jump_to_word`).
    pub(crate) fn start_jump_labels(&mut self, view: ViewId, extend: bool) -> Effects {
        self.start_jump_labels_with(view, extend, true)
    }

    /// [`start_jump_labels`](Self::start_jump_labels); `skips`: off, the
    /// scan walks hidden stretches word by word (the reference the skips
    /// are tested against).
    pub(crate) fn start_jump_labels_with(
        &mut self,
        view: ViewId,
        extend: bool,
        skips: bool,
    ) -> Effects {
        let skip = |s: Seen| if skips { s } else { Seen::Hidden };
        self.scroll(view);
        let Some(v) = self.views.get_mut(view) else {
            return Effects::default();
        };
        let doc = v.doc;
        let Some(document) = self.documents.get(doc) else {
            return Effects::default();
        };
        let Some(sel) = document.selection(view) else {
            return Effects::default();
        };
        let text = document.text();
        let primary = *sel.primary();
        // The rows on screen: the first (line, row), then the last.
        let screen = Screen::of(v, document);
        let Screen {
            first,
            last,
            left,
            width,
            ..
        } = screen;
        let layout = &mut v.layout;
        let place =
            |layout: &mut Layout, at: usize, forward: bool| screen.place(layout, text, at, forward);
        // A letter needs a cell: a zero-width grapheme (U+1160) gets none
        // drawn (review of `c084354`). Word graphemes are never tabs, so
        // the column does not matter.
        let has_cell = |at: usize| {
            text.graphemes(at, Direction::Forward)
                .ok()
                .and_then(|mut g| g.next())
                .is_some_and(|g| crate::width::grapheme_width(&g, 0, NonZeroU8::MIN) > 0)
        };
        // What follows a hidden word on its line, in the scan's direction,
        // is hidden too as far as the visible part: the scan skips there
        // instead of walking it (independent review of `879ec5b`: a 3 MB
        // line on screen made `g w` take a second).
        let next_line = |line: usize| line_to_offset(text, line + 1);
        let mut seen = |at: usize, forward: bool| {
            let Some((first_place, line)) = place(layout, at, forward) else {
                return Seen::Hidden;
            };
            match (first_place, forward) {
                (Place::Past, _) => Seen::Past,
                (Place::Right, true) => skip(Seen::Skip(next_line(line))),
                (Place::Left, true) => skip(
                    layout
                        .offset_at_column(text, line, left)
                        .map_or(Seen::Hidden, |o| Seen::Skip(run_start(text, o))),
                ),
                (Place::Left, false) => skip(Seen::Skip(line_to_offset(text, line))),
                (Place::Right, false) => skip(
                    layout
                        .offset_at_column(text, line, left + width)
                        .map_or(Seen::Hidden, |o| Seen::Skip(run_end(text, o))),
                ),
                (Place::Shown, _) => {
                    // Both letters must be drawn: the word's first grapheme
                    // and its second (a review of `8fb3eda`).
                    let second = mode::next(text, at);
                    match place(layout, second, forward).map(|p| p.0) {
                        Some(Place::Shown) if has_cell(at) && has_cell(second) => Seen::Shown,
                        Some(Place::Right) if forward => skip(Seen::Skip(next_line(line))),
                        _ => Seen::Hidden,
                    }
                }
            }
        };
        let start = line_to_offset(text, first.0);
        let end = line_to_offset(text, last.0 + 1);
        let targets = match mode::cursor_grapheme(text, primary)
            .and_then(|cursor| candidates(text, cursor, start, end, &mut seen))
        {
            Ok(t) => t,
            Err(e) => return self.notify(e),
        };
        if targets.is_empty() {
            return Effects::default();
        }
        let revision = document.revision();
        let fx = self.await_input(view, InputKind::JumpLabel { first: None }, None);
        self.labels = Some(JumpLabels {
            view,
            doc,
            revision,
            targets,
            extend,
            primary,
            finds: Vec::new(),
        });
        fx
    }

    /// After a labeled find moved the selection: labels the further
    /// matches of its char on screen in its direction, beyond the one the
    /// primary range (`origin` before the find) landed on, and waits for
    /// a letter. None on screen: no wait, the find stands alone.
    pub(crate) fn start_find_labels(
        &mut self,
        view: ViewId,
        motion: LastMotion,
        origin: Range,
    ) -> Effects {
        let LastMotion::FindChar {
            till,
            backward,
            extend,
            ch,
            count,
        } = motion;
        // The labels are for the screen the jump leaves.
        self.scroll(view);
        let Some(v) = self.views.get_mut(view) else {
            return Effects::default();
        };
        let doc = v.doc;
        let Some(document) = self.documents.get(doc) else {
            return Effects::default();
        };
        let Some(primary) = document.selection(view).map(|s| *s.primary()) else {
            return Effects::default();
        };
        let text = document.text();
        let len = ch.len_utf8();
        // The match the primary range's find landed on.
        let start = finds::search_start(text, origin);
        let landed = if backward {
            finds::find_prev(text, ch, start, count, !till)
        } else {
            finds::find_next(text, ch, start, count, !till)
        };
        let Some(landed) = landed else {
            return Effects::default();
        };
        let matched = match (backward, till) {
            (_, false) => landed,
            (false, true) => landed + finds::char_at(text, landed).map_or(0, char::len_utf8),
            (true, true) => landed.saturating_sub(len),
        };
        let screen = Screen::of(v, document);
        let layout = &mut v.layout;
        let line_start = |line: usize| line_to_offset(text, line);
        let mut found = Vec::new();
        if backward {
            let start = line_start(screen.first.0);
            let mut before = matched;
            while found.len() < FIND_LABEL_ALPHABET.len() {
                let Some(m) = finds::prev_after(text, ch, before, start) else {
                    break;
                };
                before = m;
                match screen.place(layout, text, m, false) {
                    Some((Place::Shown, _)) => found.push(m),
                    Some((Place::Past, _)) => break,
                    // The rest of the line before it is hidden too.
                    Some((Place::Left, line)) => before = line_start(line),
                    Some((Place::Right, line)) => {
                        let edge = layout.offset_at_column(text, line, screen.left + screen.width);
                        before = before.min(edge.unwrap_or(before));
                    }
                    None => {}
                }
            }
        } else {
            let end = line_start(screen.last.0 + 1);
            let mut from = matched + len;
            while found.len() < FIND_LABEL_ALPHABET.len() {
                let Some(m) = finds::next_before(text, ch, from, end) else {
                    break;
                };
                from = m + len;
                match screen.place(layout, text, m, true) {
                    Some((Place::Shown, _)) => found.push(m),
                    Some((Place::Past, _)) => break,
                    // The rest of the line after it is hidden too.
                    Some((Place::Right, line)) => from = line_start(line + 1),
                    Some((Place::Left, line)) => {
                        let edge = layout.offset_at_column(text, line, screen.left);
                        from = from.max(edge.unwrap_or(from));
                    }
                    None => {}
                }
            }
        }
        // Each letter selects as the find would have, from the cursor (or
        // the anchor, extending) before it.
        let mut targets = Vec::with_capacity(found.len());
        let mut jumps = Vec::with_capacity(found.len());
        for m in found {
            let at = match (backward, till) {
                (_, false) => m,
                (false, true) => finds::prev_char(text, m),
                (true, true) => m + len,
            };
            let Ok(jump) = finds::land(text, origin, at, extend) else {
                continue;
            };
            targets.push(Range::point(mode::floor_grapheme(text, m)));
            jumps.push(jump);
        }
        if targets.is_empty() {
            return Effects::default();
        }
        let revision = document.revision();
        let fx = self.await_input(view, InputKind::FindLabel, None);
        self.labels = Some(JumpLabels {
            view,
            doc,
            revision,
            targets,
            extend,
            primary,
            finds: jumps,
        });
        fx
    }

    /// A key while find labels wait: `Some` if it was a label's letter
    /// (the jump) or Esc (the labels dropped); `None` for any other key,
    /// which acts as usual once the labels are gone.
    pub(crate) fn find_label_key(&mut self, view: ViewId, key: KeyEvent) -> Option<Effects> {
        let labels = self.labels.take().filter(|l| l.view == view)?;
        if key == KeyEvent::plain(KeyCode::Esc) {
            return Some(Effects::default());
        }
        let KeyCode::Char(c) = key.code else {
            return None;
        };
        if key != KeyEvent::plain(KeyCode::Char(c)) {
            return None;
        }
        let i = FIND_LABEL_ALPHABET.iter().position(|&l| l == c)?;
        let &jump = labels.finds.get(i)?;
        Some(match self.set_selection(view, Selection::single(jump)) {
            Ok(()) => Effects {
                selection: true,
                ..Effects::default()
            },
            Err(e) => self.notify(e),
        })
    }

    /// The first or second label letter (`first`: the first letter's
    /// offset into the targets): the next wait, the jump, or the end.
    pub(crate) fn jump_label_key(
        &mut self,
        view: ViewId,
        first: Option<usize>,
        letter: Option<char>,
    ) -> Effects {
        let current = self.labels_current();
        let Some(labels) = self.labels.take().filter(|l| current && l.view == view) else {
            return Effects::default();
        };
        let Some(i) = letter.and_then(|c| JUMP_LABEL_ALPHABET.iter().position(|&a| a == c)) else {
            return Effects::default();
        };
        match first {
            None => {
                let outer = i * ALPHABET;
                // No label starts with this letter: the wait ends (Helix
                // waits for one more key when `outer` equals the count,
                // with nothing drawn; a Stage 11b-2 review).
                if outer >= labels.targets.len() {
                    return Effects::default();
                }
                let fx = self.await_input(view, InputKind::JumpLabel { first: Some(outer) }, None);
                self.labels = Some(labels);
                fx
            }
            Some(outer) => {
                let Some(&r) = labels.targets.get(outer + i) else {
                    return Effects::default();
                };
                let range = if labels.extend {
                    let anchor = if r.anchor() < r.head() {
                        r.anchor().min(labels.primary.start())
                    } else {
                        r.anchor().max(labels.primary.end())
                    };
                    Range::new(anchor, r.head())
                } else {
                    Range::new(r.start(), r.end())
                };
                match self.set_selection(view, Selection::single(range)) {
                    Ok(()) => Effects {
                        selection: true,
                        ..Effects::default()
                    },
                    Err(e) => self.notify(e),
                }
            }
        }
    }
}

pub(super) const COMMANDS: &[(&str, &str, super::builtin::Body)] = &[
    (
        "goto-word",
        "Label the visible words; two letters select one (g w, ret).",
        |ed, cx: &Context<'_>| {
            super::builtin::on_view(ed, cx, |ed, v| ed.start_jump_labels(v, false))
        },
    ),
    (
        "extend-to-word",
        "Label the visible words; two letters extend to one (select g w).",
        |ed, cx: &Context<'_>| {
            super::builtin::on_view(ed, cx, |ed, v| ed.start_jump_labels(v, true))
        },
    ),
];
