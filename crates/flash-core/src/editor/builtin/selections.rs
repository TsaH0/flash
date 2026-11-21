//! Stage 11b-1 T4: selection keys (`A-; A-: A-minus A-_ A-x A-, A-( A-)
//! C A-C * A-*`), as Helix 25.07.1 (`commands.rs.txt`
//! `flip_selections`, `ensure_selections_forward`, `merge_*`,
//! `shrink_to_line_bounds`, `remove_primary_selection`,
//! `reorder_selection_contents`, `copy_selection_on_line`,
//! `search_selection_impl`).

use super::super::mode;
use super::super::{Editor, Effects, ViewId};
use super::{Body, on_view};
use crate::changeset::ChangeSet;
use crate::search::{Matcher, escape};
use crate::selection::{Range, Selection};
use crate::text::{Direction, Text, TextError};
use crate::transaction::{Transaction, TransactionError};
use crate::width::{display_column, grapheme_width};

/// Helix's `char_is_word`.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn char_at(text: &Text, pos: usize) -> Option<char> {
    let (chunk, start) = text.chunk_containing(pos)?;
    chunk.get(pos - start..)?.chars().next()
}

fn char_before(text: &Text, pos: usize) -> Option<char> {
    (pos > 0)
        .then(|| char_at(text, text.floor_char_boundary(pos - 1)))
        .flatten()
}

/// The offset on `line` at display column `column`, or the line's end if
/// it is shorter (Helix's `pos_at_visual_coords`).
fn at_column(
    text: &Text,
    line: usize,
    column: usize,
    tab: std::num::NonZeroU8,
) -> Result<usize, TextError> {
    let range = text.line_range(line)?;
    let (mut col, mut pos) = (0, range.start);
    for g in text.graphemes(range.start, Direction::Forward)? {
        if pos >= range.end || col >= column {
            break;
        }
        col += grapheme_width(&g, col, tab);
        pos += g.len();
    }
    Ok(pos.min(range.end))
}

impl Editor {
    fn set_ranges(&mut self, view: ViewId, ranges: Vec<Range>, primary: usize) -> Effects {
        self.reselect(view, |_, _| {
            Selection::new(ranges, primary).map_err(|e| e.to_string())
        })
    }

    fn current(&self, view: ViewId) -> Option<(Selection, &Text)> {
        let (_, doc) = self.view_document(view)?;
        Some((doc.selection(view)?.clone(), doc.text()))
    }

    /// `A-minus`: one range from the first's start to the last's end.
    fn merge_selections(&mut self, view: ViewId) -> Effects {
        let Some((sel, _)) = self.current(view) else {
            return Effects::default();
        };
        let (first, last) = (
            sel.ranges()[0],
            *sel.ranges().last().unwrap_or(&sel.ranges()[0]),
        );
        let merged = if first.head() < first.anchor() {
            Range::new(last.end(), first.start())
        } else {
            Range::new(first.start(), last.end())
        };
        self.set_ranges(view, vec![merged], 0)
    }

    /// `A-_`: ranges that touch (one ends where the next starts) merged.
    fn merge_consecutive(&mut self, view: ViewId) -> Effects {
        let Some((sel, _)) = self.current(view) else {
            return Effects::default();
        };
        let mut out: Vec<Range> = Vec::new();
        let mut primary = 0;
        for (i, &r) in sel.ranges().iter().enumerate() {
            match out.last_mut() {
                Some(prev) if prev.end() == r.start() => {
                    *prev = if prev.head() < prev.anchor() {
                        Range::new(r.end(), prev.start())
                    } else {
                        Range::new(prev.start(), r.end())
                    };
                }
                _ => out.push(r),
            }
            if i == sel.primary_index() {
                primary = out.len() - 1;
            }
        }
        self.set_ranges(view, out, primary)
    }

    /// `A-,`: the primary range removed (refused for the last one).
    fn remove_primary(&mut self, view: ViewId) -> Effects {
        let Some((sel, _)) = self.current(view) else {
            return Effects::default();
        };
        if sel.ranges().len() == 1 {
            return self.notify("no selections remaining");
        }
        let index = sel.primary_index();
        let mut ranges = sel.ranges().to_vec();
        ranges.remove(index);
        // Helix's `Selection::remove`: the next range becomes primary, or
        // the one before if the last was removed.
        let primary = if index == ranges.len() {
            index - 1
        } else {
            index
        };
        self.set_ranges(view, ranges, primary)
    }

    /// `A-)`/`A-(`: the selections' texts rotated forward (backward), in
    /// groups of `count` (all of them without one).
    fn rotate_contents(&mut self, view: ViewId, forward: bool, count: Option<usize>) -> Effects {
        self.edit(view, false, |text, sel, _| {
            let mut pieces = sel
                .ranges()
                .iter()
                .map(|r| Ok(text.slice(r.start()..r.end())?.to_string()))
                .collect::<Result<Vec<String>, TextError>>()?;
            let group = count.unwrap_or(pieces.len()).clamp(1, pieces.len().max(1));
            for chunk in pieces.chunks_mut(group) {
                if forward {
                    chunk.rotate_right(1);
                } else {
                    chunk.rotate_left(1);
                }
            }
            let edits = sel
                .ranges()
                .iter()
                .zip(pieces)
                .map(|(r, p)| (r.start()..r.end(), p));
            let set =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(set, None))
        })
    }

    /// `C`/`A-C`: each range copied `count` times to the following
    /// (preceding) lines at the same columns, skipping lines too short.
    fn copy_selection_on_line(&mut self, view: ViewId, forward: bool, count: usize) -> Effects {
        let tab = self
            .views
            .get(view)
            .map_or(Editor::DEFAULT_TAB_WIDTH, |v| v.options.tab_width);
        let Some((sel, text)) = self.current(view) else {
            return Effects::default();
        };
        let lines = text.line_count();
        let mut ranges: Vec<Range> = sel.ranges().to_vec();
        let mut primary = sel.primary_index();
        let coords = |pos: usize| -> Result<(usize, usize), TextError> {
            Ok((text.line_of_offset(pos)?, display_column(text, pos, tab)?))
        };
        for (index, &r) in sel.ranges().iter().enumerate() {
            let is_primary = index == sel.primary_index();
            // Head exclusive: the range's last grapheme is its cursor. A
            // point is copied as a point (backlog B25).
            let point = r.is_empty();
            let (head, anchor) = if point {
                (r.head(), r.head())
            } else if r.anchor() < r.head() {
                (mode::prev(text, r.head()), r.anchor())
            } else {
                (r.head(), mode::prev(text, r.anchor()))
            };
            let (Ok(hp), Ok(ap)) = (coords(head), coords(anchor)) else {
                continue;
            };
            let height = hp.0.max(ap.0) - hp.0.min(ap.0) + 1;
            let (mut made, mut i) = (0, 0);
            while made < count.max(1) {
                let offset = (i + 1) * height;
                let row = |row: usize| {
                    if forward {
                        Some(row + offset)
                    } else {
                        row.checked_sub(offset)
                    }
                };
                let (Some(ar), Some(hr)) = (row(ap.0), row(hp.0)) else {
                    break;
                };
                if ar >= lines || hr >= lines {
                    break;
                }
                let (Ok(a), Ok(h)) = (
                    at_column(text, ar, ap.1, tab),
                    at_column(text, hr, hp.1, tab),
                ) else {
                    break;
                };
                let fits =
                    coords(a).is_ok_and(|c| c.1 == ap.1) && coords(h).is_ok_and(|c| c.1 == hp.1);
                if fits {
                    let copy = if point {
                        Ok(Range::point(a))
                    } else {
                        mode::put_cursor(text, Range::point(a), h)
                    };
                    if let Ok(copy) = copy {
                        if is_primary {
                            primary = ranges.len();
                        }
                        ranges.push(copy);
                        made += 1;
                    }
                }
                if ar == 0 && hr == 0 {
                    break;
                }
                i += 1;
            }
        }
        self.set_ranges(view, ranges, primary)
    }

    /// `*` (with `boundaries`) and `A-*`: the selections' texts, escaped
    /// and joined with `|` (each once, in order), become the search
    /// pattern; `*` adds `\b` where a selection starts or ends a word.
    pub(crate) fn search_selections(&mut self, view: ViewId, boundaries: bool) -> Effects {
        let register = self.command_register.take().unwrap_or('/');
        let Some((sel, text)) = self.current(view) else {
            return Effects::default();
        };
        let mut parts: Vec<String> = Vec::new();
        for r in sel.ranges() {
            let Ok(piece) = text.slice(r.start()..r.end()).map(|s| s.to_string()) else {
                continue;
            };
            let starts = boundaries
                && char_at(text, r.start()).is_some_and(is_word)
                && !char_before(text, r.start()).is_some_and(is_word);
            let ends = boundaries
                && r.end() > 0
                && r.end() < text.byte_len()
                && char_before(text, r.end()).is_some_and(is_word)
                && !char_at(text, r.end()).is_some_and(is_word);
            let part = format!(
                "{}{}{}",
                if starts { "\\b" } else { "" },
                escape(&piece),
                if ends { "\\b" } else { "" }
            );
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
        let pattern = parts.join("|");
        let matcher = match Matcher::new(&pattern) {
            Ok(m) => m,
            Err(e) => return self.notify(e),
        };
        // The register first: a refused write leaves the search as it was
        // (backlog B13).
        if register != '/' {
            if let Err(e) = self.write_register(register, vec![pattern.clone()]) {
                return self.notify(e);
            }
        }
        self.set_search(matcher);
        self.notify(format_args!("register '{register}' set to '{pattern}'"))
    }
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "flip-selections",
        "Swap each selection's anchor and head (A-;).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.map_ranges(v, |_, r| Ok(Range::new(r.head(), r.anchor())))
            })
        },
    ),
    (
        "ensure-selections-forward",
        "Point every selection forward (A-:).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.map_ranges(v, |_, r| Ok(Range::new(r.start(), r.end())))
            })
        },
    ),
    (
        "merge-selections",
        "Merge the selections into one (A-minus).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.merge_selections(v)),
    ),
    (
        "merge-consecutive-selections",
        "Merge selections that touch (A-_).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.merge_consecutive(v)),
    ),
    (
        "shrink-to-line-bounds",
        "Shrink each selection to the whole lines inside it (A-x).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.map_ranges(v, |text, r| {
                    let start_line = text.line_of_offset(r.start())?;
                    let end_line = if r.end() > r.start() {
                        text.line_of_offset(mode::prev(text, r.end()))?
                    } else {
                        start_line
                    };
                    if start_line == end_line {
                        return Ok(r);
                    }
                    let line_start = |l: usize| -> Result<usize, TextError> {
                        if l < text.line_count() {
                            text.line_start(l)
                        } else {
                            Ok(text.byte_len())
                        }
                    };
                    let mut start = line_start(start_line)?;
                    let mut end = line_start(end_line + 1)?;
                    if start != r.start() {
                        start = line_start(start_line + 1)?;
                    }
                    if end != r.end() {
                        end = line_start(end_line)?;
                    }
                    Ok(if r.head() < r.anchor() {
                        Range::new(end, start)
                    } else {
                        Range::new(start, end)
                    })
                })
            })
        },
    ),
    (
        "remove-primary-selection",
        "Remove the primary selection (A-,).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.remove_primary(v)),
    ),
    (
        "rotate-selection-contents-forward",
        "Rotate the selections' texts forward, in groups of count (A-)).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.rotate_contents(v, true, cx.count.map(|c| c.get()))
            })
        },
    ),
    (
        "rotate-selection-contents-backward",
        "Rotate the selections' texts backward, in groups of count (A-().",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.rotate_contents(v, false, cx.count.map(|c| c.get()))
            })
        },
    ),
    (
        "copy-selection-on-next-line",
        "Copy each selection to the next line, count times (C).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.copy_selection_on_line(v, true, cx.count())
            })
        },
    ),
    (
        "copy-selection-on-prev-line",
        "Copy each selection to the previous line, count times (A-C).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.copy_selection_on_line(v, false, cx.count())
            })
        },
    ),
    (
        "search-selection-detect-word-boundaries",
        "Search for the selections' texts, as whole words where they are (*).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.search_selections(v, true)),
    ),
];
