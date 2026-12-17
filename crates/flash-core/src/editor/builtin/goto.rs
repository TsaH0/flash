//! Goto (`G`, `g g e | s t c b. n p`), paging (`C-b C-f C-u C-d`), and view
//! mode `z` (align and scroll), as Helix 25.07.1
//! (`helix-term/src/commands.rs` `goto_*`, `scroll`, `page_*`,
//! `scroll_up/down`; `helix-view/src/lib.rs` `align_view`). Flash has no
//! `scrolloff` option, so these behave as Helix with `scrolloff = 0`.

use std::num::NonZeroUsize;

use super::super::mode::{self, ModeId};
use super::super::{Editor, Effects, ViewId};
use super::{Body, on_view};
use crate::changeset::{Assoc, Op};
use crate::document::Document;
use crate::layout::Layout;
use crate::text::{Direction, Text, TextError};
use crate::{Range, Selection};

/// Where a window goto or an alignment puts its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Align {
    Top,
    Center,
    Bottom,
}

/// `at` (line, row) moved by `delta` visual rows, inside the text.
fn step(layout: &mut Layout, text: &Text, mut at: (usize, usize), delta: isize) -> (usize, usize) {
    let lines = text.line_count();
    for _ in 0..delta.unsigned_abs() {
        if delta > 0 {
            let rows = layout.row_count(text, at.0).unwrap_or(1);
            if at.1 + 1 < rows {
                at.1 += 1;
            } else if at.0 + 1 < lines {
                at = (at.0 + 1, 0);
            } else {
                break;
            }
        } else if at.1 > 0 {
            at.1 -= 1;
        } else if at.0 > 0 {
            at.0 -= 1;
            at.1 = layout.row_count(text, at.0).unwrap_or(1).saturating_sub(1);
        } else {
            break;
        }
    }
    at
}

/// The offset where row `at` starts.
fn row_start(layout: &Layout, doc: &Document, at: (usize, usize)) -> usize {
    layout
        .rows(doc, at.0, at.1)
        .next()
        .map_or_else(|| doc.text().line_start(at.0).unwrap_or(0), |r| r.start)
}

/// The last line Helix's goto commands go to: the last, unless it is the
/// empty row after a final line ending.
fn last_line(text: &Text) -> usize {
    let last = text.line_count().saturating_sub(1);
    match text.line_range(last) {
        Ok(r) if r.is_empty() && last > 0 => last - 1,
        _ => last,
    }
}

/// `r` with its cursor put at `at`: from the anchor with `extend`, else
/// a cursor there (Helix's `put_cursor`).
fn put(text: &Text, r: Range, at: usize, extend: bool) -> Result<Range, TextError> {
    if extend {
        mode::put_cursor(text, r, at)
    } else {
        Ok(Range::point(at))
    }
}

impl Editor {
    pub(super) fn in_select(&self, view: ViewId) -> bool {
        self.views
            .get(view)
            .is_some_and(|v| v.mode == ModeId::EXTEND)
    }

    /// Every range's cursor put at `pos_of`'s offset (unchanged on `None`).
    fn put_each(
        &mut self,
        view: ViewId,
        extend: bool,
        mut pos_of: impl FnMut(&Text, Range) -> Result<Option<usize>, TextError>,
    ) -> Effects {
        self.map_ranges(view, |text, r| match pos_of(text, r)? {
            Some(at) => put(text, r, at, extend),
            None => Ok(r),
        })
    }

    /// `G` (and `g g` with a count): line `count` (1-based, at most the
    /// last line). Nothing without a count.
    pub(crate) fn goto_line(
        &mut self,
        view: ViewId,
        count: Option<NonZeroUsize>,
        extend: bool,
    ) -> Effects {
        let Some(count) = count else {
            return Effects::default();
        };
        self.push_jump(view);
        self.put_each(view, extend, |text, _| {
            let line = (count.get() - 1).min(last_line(text));
            text.line_start(line).map(Some)
        })
    }

    /// `g g`: the text's start, or line `count`.
    pub(crate) fn goto_file_start(
        &mut self,
        view: ViewId,
        count: Option<NonZeroUsize>,
        extend: bool,
    ) -> Effects {
        if count.is_some() {
            return self.goto_line(view, count, extend);
        }
        self.push_jump(view);
        self.put_each(view, extend, |_, _| Ok(Some(0)))
    }

    /// `g e`: the last line's start.
    pub(crate) fn goto_last_line(&mut self, view: ViewId, extend: bool) -> Effects {
        self.push_jump(view);
        self.put_each(view, extend, |text, _| {
            text.line_start(last_line(text)).map(Some)
        })
    }

    /// `g |`: grapheme column `count` (1-based) of each cursor's line, at
    /// most its end.
    pub(crate) fn goto_column(&mut self, view: ViewId, count: usize, extend: bool) -> Effects {
        self.put_each(view, extend, |text, r| {
            let line = text.line_of_offset(mode::cursor_grapheme(text, r)?)?;
            let range = text.line_range(line)?;
            let at = text
                .move_graphemes(range.start, count.saturating_sub(1), Direction::Forward)
                .unwrap_or(range.end);
            Ok(Some(at.min(range.end)))
        })
    }

    /// `g s`: the first non-whitespace char of each cursor's line (none:
    /// unchanged).
    pub(crate) fn goto_first_nonwhitespace(&mut self, view: ViewId) -> Effects {
        let extend = self.in_select(view);
        self.put_each(view, extend, |text, r| {
            let line = text.line_of_offset(mode::cursor_grapheme(text, r)?)?;
            let range = text.line_range(line)?;
            let mut pos = range.start;
            for g in text.graphemes(range.start, Direction::Forward)? {
                if pos >= range.end {
                    break;
                }
                if g.chars().next().is_some_and(|c| !c.is_whitespace()) {
                    return Ok(Some(pos));
                }
                pos += g.len();
            }
            Ok(None)
        })
    }

    /// `g .`: where the last edit ended (Helix's `last_edit_pos`: the head
    /// node's change at the primary selection from before it, else its
    /// first change, mapped forward). Nothing before any edit.
    pub(crate) fn goto_last_modification(&mut self, view: ViewId) -> Effects {
        let extend = self.in_select(view);
        let Some((_, doc)) = self.view_document(view) else {
            return Effects::default();
        };
        let history = doc.history();
        let Some(node) = history
            .node(history.head())
            .filter(|n| n.parent().is_some())
        else {
            return Effects::default();
        };
        let before = *node.before().primary();
        let changes = node.forward();
        let mut found = None;
        let mut first = None;
        let mut pos = 0;
        let mut ops = changes.ops().iter().peekable();
        while let Some(op) = ops.next() {
            let (from, to) = match op {
                Op::Retain(n) => {
                    pos += n;
                    continue;
                }
                Op::Delete(n) => {
                    if matches!(ops.peek(), Some(Op::Insert(_))) {
                        ops.next();
                    }
                    (pos, pos + n)
                }
                Op::Insert(_) => (pos, pos),
            };
            pos = to;
            first.get_or_insert(to);
            let overlaps = from == before.start() || (to > before.start() && before.end() > from);
            if overlaps {
                found = Some(to);
                break;
            }
        }
        let Some(to) = found.or(first) else {
            return Effects::default();
        };
        let Ok(at) = changes.map_pos(to, Assoc::After) else {
            return Effects::default();
        };
        self.put_each(view, extend, |_, _| Ok(Some(at)))
    }

    /// Insert `end`: after the last char of each cursor's line.
    pub(crate) fn goto_line_end_newline(&mut self, view: ViewId) -> Effects {
        let extend = self.in_select(view);
        self.put_each(view, extend, |text, r| {
            let line = text.line_of_offset(mode::cursor_grapheme(text, r)?)?;
            Ok(Some(text.line_range(line)?.end))
        })
    }

    /// `g n`/`g p`: the next (previous) document, in open order, `count`
    /// times, shown in the focused tile. A view of it that is not on
    /// screen is reused, else one is opened (Flash binds a view to one
    /// document, so switching documents switches the tile's view).
    pub(crate) fn goto_buffer(&mut self, view: ViewId, forward: bool, count: usize) -> Effects {
        let Some(current) = self.views.get(view).map(|v| v.doc) else {
            return Effects::default();
        };
        // Opening order, not slot order. A plugin's unlisted buffers (a
        // panel's, the terminal dock's) are not the tile's to show, as the
        // buffer picker leaves them out.
        let mut docs = self.documents_in_open_order();
        docs.retain(|&d| d == current || !self.scratch_unlisted(d));
        let Some(i) = docs.iter().position(|&d| d == current) else {
            return Effects::default();
        };
        let n = docs.len();
        if n < 2 {
            return Effects::default();
        }
        let steps = count % n;
        let j = if forward {
            (i + steps) % n
        } else {
            (i + n - steps) % n
        };
        let target = docs[j];
        // A whole cycle comes back here: the tile keeps its view and
        // cursor.
        if target == current {
            return Effects::default();
        }
        let on_screen: Vec<ViewId> = self.tiles.iter().map(|&(v, _)| v).collect();
        let reuse = self
            .views
            .iter()
            .find(|(id, v)| v.doc == target && !on_screen.contains(id))
            .map(|(id, _)| id);
        let shown = match reuse {
            Some(v) => self.set_focus(v).map(|()| v),
            None => self.open_view(target),
        };
        match shown {
            Ok(_) => Effects {
                text: true,
                selection: true,
                scroll: true,
                ..Effects::default()
            },
            Err(e) => self.notify(e),
        }
    }

    /// Closes `view`'s document in every tile; each shows the document
    /// opened before it, or a new empty one, so the layout stays. Unsaved
    /// changes are kept unless `force`.
    pub(crate) fn close_buffer(&mut self, view: ViewId, force: bool) -> Effects {
        let Some(doc) = self.views.get(view).map(|v| v.doc) else {
            return Effects::default();
        };
        let document = &self.documents[doc];
        if !force && !document.is_read_only() && document.is_modified() {
            return self.notify("unsaved changes: save first, or `close-buffer force` drops them");
        }
        let tiles: Vec<ViewId> = self.tiles.iter().map(|&(v, _)| v).collect();
        for tile in tiles {
            if self.views.get(tile).map(|v| v.doc) != Some(doc) || self.set_focus(tile).is_err() {
                continue;
            }
            self.goto_buffer(tile, false, 1);
            if self.focus().and_then(|v| self.views.get(v)).map(|v| v.doc) == Some(doc) {
                self.open_document(Document::new(Text::default(), None));
            }
        }
        // The view asked about may itself have gone off screen.
        let fx = Effects {
            text: true,
            selection: true,
            scroll: true,
            ..Effects::default()
        };
        // A compile's output goes on, hidden.
        if self.is_compilation(doc) {
            return fx;
        }
        match self.close_document(doc) {
            Ok(()) => fx,
            Err(e) => fx.or(self.notify(e)),
        }
    }

    /// `g t`/`g c`/`g b`: the window's top row (`count` rows down),
    /// middle row, or bottom row (`count` rows up), at its start.
    pub(crate) fn goto_window(&mut self, view: ViewId, align: Align, count: usize) -> Effects {
        let extend = self.in_select(view);
        self.scroll(view);
        let Some(v) = self.views.get_mut(view) else {
            return Effects::default();
        };
        let Some(doc) = self.documents.get(v.doc) else {
            return Effects::default();
        };
        let text = doc.text();
        let top = (v.top, v.top_row);
        let height = usize::from(v.height).max(1);
        // The last visible row, at most the text's last.
        let mut last = 0;
        let mut at = top;
        while last + 1 < height {
            let next = step(&mut v.layout, text, at, 1);
            if next == at {
                break;
            }
            (at, last) = (next, last + 1);
        }
        let index = match align {
            Align::Top => count.saturating_sub(1),
            Align::Center => last / 2,
            Align::Bottom => last.saturating_sub(count.saturating_sub(1)),
        }
        .min(last);
        let row = step(&mut v.layout, text, top, index as isize);
        let pos = row_start(&v.layout, doc, row);
        self.put_each(view, extend, |_, _| Ok(Some(pos)))
    }

    /// Scrolls `view` by `rows` visual rows (up if negative). With
    /// `move_cursors` every range moves the same rows (`C-d`/`C-u`);
    /// otherwise the primary moves only if it would leave the view, to
    /// its first or last row (Helix's `scroll`).
    pub(crate) fn scroll_view_by(
        &mut self,
        view: ViewId,
        rows: isize,
        move_cursors: bool,
    ) -> Effects {
        let extend = self.in_select(view);
        self.scroll(view);
        let Some(cursor) = self.cursor_position(view) else {
            return Effects::default();
        };
        let Some(v) = self.views.get_mut(view) else {
            return Effects::default();
        };
        let Some(doc) = self.documents.get(v.doc) else {
            return Effects::default();
        };
        let text = doc.text();
        let top = step(&mut v.layout, text, (v.top, v.top_row), rows);
        (v.top, v.top_row) = top;
        let height = usize::from(v.height).max(1);
        let tab_width = v.options.tab_width;
        let mut fx = Effects {
            scroll: true,
            ..Effects::default()
        };
        if move_cursors {
            let motion = crate::Motion::Row {
                count: rows.unsigned_abs(),
                direction: if rows < 0 {
                    Direction::Backward
                } else {
                    Direction::Forward
                },
                tab_width,
            };
            return fx.or(self.mode_motion(view, motion, extend));
        }
        let head = if rows >= 0 {
            let first = row_start(&v.layout, doc, top);
            if first <= cursor {
                return fx;
            }
            first
        } else {
            let bottom = step(&mut v.layout, text, top, height as isize - 1);
            // Rows, not offsets: a cursor inside the bottom row is still
            // visible.
            let at = v.layout.locate(text, cursor).map(|l| (l.line, l.row));
            if at.is_some_and(|at| at <= bottom) {
                return fx;
            }
            row_start(&v.layout, doc, bottom)
        };
        let Some(selection) = self.selection(view).cloned() else {
            return fx;
        };
        let i = selection.primary_index();
        let primary = selection.primary();
        let anchor = if extend { primary.anchor() } else { head };
        let mut ranges: Vec<Range> = selection.ranges().to_vec();
        ranges[i] = Range::new(anchor, head);
        if let Ok(next) = Selection::new(ranges, i) {
            fx.selection |= self.set_selection(view, next).is_ok();
        }
        fx
    }

    /// `z z`/`z t`/`z b`: scroll so the cursor's row is the view's middle,
    /// top or bottom row (Helix's `align_view`).
    pub(crate) fn align_view(&mut self, view: ViewId, align: Align) -> Effects {
        self.scroll(view);
        let Some(cursor) = self.cursor_position(view) else {
            return Effects::default();
        };
        let Some(v) = self.views.get_mut(view) else {
            return Effects::default();
        };
        let Some(doc) = self.documents.get(v.doc) else {
            return Effects::default();
        };
        let text = doc.text();
        let Some(loc) = v.layout.locate(text, cursor) else {
            return Effects::default();
        };
        let last = usize::from(v.height).saturating_sub(1);
        let relative = match align {
            Align::Center => last / 2,
            Align::Top => 0,
            Align::Bottom => last,
        };
        (v.top, v.top_row) = step(
            &mut v.layout,
            text,
            (loc.line, loc.row),
            -(relative as isize),
        );
        Effects {
            scroll: true,
            ..Effects::default()
        }
    }

    /// `z m`: scroll horizontally so the cursor's column is in the middle
    /// (wrap off only, as Helix).
    pub(crate) fn align_view_middle(&mut self, view: ViewId) -> Effects {
        self.scroll(view);
        let Some(v) = self.views.get(view) else {
            return Effects::default();
        };
        if v.options.soft_wrap {
            return Effects::default();
        }
        let (Some(loc), Some(doc)) = (v.cursor, self.documents.get(v.doc)) else {
            return Effects::default();
        };
        let width = usize::from(v.geometry(doc).text_width);
        let Some(v) = self.views.get_mut(view) else {
            return Effects::default();
        };
        v.left = loc.column.saturating_sub(width / 2);
        Effects {
            scroll: true,
            ..Effects::default()
        }
    }

    fn page_rows(&self, view: ViewId) -> isize {
        self.views
            .get(view)
            .map_or(1, |v| isize::try_from(v.height.max(1)).unwrap_or(1))
    }
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "goto-line",
        "Go to line count (G); nothing without a count.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_line(v, cx.count, false)),
    ),
    (
        "goto-file-start",
        "Go to the text's start, or line count (g g).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_file_start(v, cx.count, false)),
    ),
    (
        "extend-to-file-start",
        "Extend to the text's start, or line count.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_file_start(v, cx.count, true)),
    ),
    ("goto-last-line", "Go to the last line (g e).", |ed, cx| {
        on_view(ed, cx, |ed, v| ed.goto_last_line(v, false))
    }),
    (
        "extend-to-last-line",
        "Extend to the last line.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_last_line(v, true)),
    ),
    (
        "goto-column",
        "Go to column count of the line (g |).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_column(v, cx.count(), false)),
    ),
    (
        "extend-to-column",
        "Extend to column count of the line.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_column(v, cx.count(), true)),
    ),
    (
        "goto-first-nonwhitespace",
        "Go to the line's first non-whitespace char (g s).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_first_nonwhitespace(v)),
    ),
    (
        "goto-window-top",
        "Go to the view's top row, or count rows below it (g t).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_window(v, Align::Top, cx.count())),
    ),
    (
        "goto-window-center",
        "Go to the view's middle row (g c).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_window(v, Align::Center, cx.count())),
    ),
    (
        "goto-window-bottom",
        "Go to the view's bottom row, or count rows above it (g b).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_window(v, Align::Bottom, cx.count())),
    ),
    (
        "goto-next-buffer",
        "Show the next document in this tile (g n).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_buffer(v, true, cx.count())),
    ),
    (
        "goto-previous-buffer",
        "Show the previous document in this tile (g p).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_buffer(v, false, cx.count())),
    ),
    (
        "close-buffer",
        "Close the document, keeping its tile (the argument force drops unsaved changes).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.close_buffer(v, cx.arg == Some("force"))),
    ),
    (
        "goto-last-modification",
        "Go to where the last edit ended (g .).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_last_modification(v)),
    ),
    (
        "goto-line-end-newline",
        "Go after the line's last char (insert end).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_line_end_newline(v)),
    ),
    (
        "page-up",
        "Scroll up a page; the cursor moves only to stay in view (C-b).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let rows = ed.page_rows(v);
                ed.scroll_view_by(v, -rows, false)
            })
        },
    ),
    (
        "page-down",
        "Scroll down a page; the cursor moves only to stay in view (C-f).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let rows = ed.page_rows(v);
                ed.scroll_view_by(v, rows, false)
            })
        },
    ),
    (
        "page-cursor-half-up",
        "Scroll up half a page and move the cursors with it (C-u).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let rows = ed.page_rows(v) / 2;
                ed.scroll_view_by(v, -rows, true)
            })
        },
    ),
    (
        "page-cursor-half-down",
        "Scroll down half a page and move the cursors with it (C-d).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let rows = ed.page_rows(v) / 2;
                ed.scroll_view_by(v, rows, true)
            })
        },
    ),
    ("scroll-up", "Scroll up count rows (z k).", |ed, cx| {
        on_view(ed, cx, |ed, v| {
            let rows = isize::try_from(cx.count()).unwrap_or(isize::MAX);
            ed.scroll_view_by(v, -rows, false)
        })
    }),
    ("scroll-down", "Scroll down count rows (z j).", |ed, cx| {
        on_view(ed, cx, |ed, v| {
            let rows = isize::try_from(cx.count()).unwrap_or(isize::MAX);
            ed.scroll_view_by(v, rows, false)
        })
    }),
    (
        "align-view-center",
        "Scroll so the cursor's row is in the middle (z z).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.align_view(v, Align::Center)),
    ),
    (
        "align-view-top",
        "Scroll so the cursor's row is at the top (z t).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.align_view(v, Align::Top)),
    ),
    (
        "align-view-bottom",
        "Scroll so the cursor's row is at the bottom (z b).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.align_view(v, Align::Bottom)),
    ),
    (
        "align-view-middle",
        "Scroll so the cursor's column is in the middle (z m; wrap off).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.align_view_middle(v)),
    ),
];
