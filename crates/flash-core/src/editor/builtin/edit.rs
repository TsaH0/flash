//! Stage 11b-1 T4: edits (`~ ` A-` > < J A-J C-a C-x & _ [ space
//! ] space`), insert mode's deletes and checkpoint, history by time
//! (`A-u`/`A-U`), `I`, and the owner's `space v`, as Helix 25.07.1
//! (`commands.rs.txt`) unless a DECISIONS entry says otherwise.

use super::super::mode::{self, ModeId};
use super::super::prompt::PromptKind;
use super::super::{Editor, Effects, ViewId};
use super::{Body, on_view};
use crate::Movement;
use crate::changeset::ChangeSet;
use crate::motion::Motion;
use crate::selection::{Range, Selection};
use crate::text::{Direction, Text, TextError};
use crate::transaction::{Transaction, TransactionError};
use crate::width::grapheme_width;

/// The most passes `&` makes over one column while tabs move it.
const ALIGN_ROUNDS: usize = 64;

/// One row of `&`: its line's graphemes (offset, text) and the spaces
/// inserted so far (offset, count), in offset order.
struct AlignRow<'a> {
    graphemes: Vec<(usize, std::borrow::Cow<'a, str>)>,
    pads: Vec<(usize, usize)>,
}

impl<'a> AlignRow<'a> {
    fn new(text: &'a Text, line: usize, last_head: usize) -> Result<Self, TextError> {
        let range = text.line_range(line)?;
        let mut graphemes = Vec::new();
        let mut pos = range.start;
        let mut iter = text.graphemes(pos, Direction::Forward)?;
        while pos < last_head.min(range.end) {
            let Some(g) = iter.next() else { break };
            let len = g.len();
            graphemes.push((pos, g));
            pos += len;
        }
        Ok(AlignRow {
            graphemes,
            pads: Vec::new(),
        })
    }

    /// Adds `n` spaces at `at`.
    fn pad(&mut self, at: usize, n: usize) {
        match self.pads.binary_search_by_key(&at, |&(o, _)| o) {
            Ok(i) => self.pads[i].1 += n,
            Err(i) => self.pads.insert(i, (at, n)),
        }
    }

    /// The display column of `pos` with the spaces put in before it.
    fn column(&self, pos: usize, tab: std::num::NonZeroU8) -> usize {
        let mut col = 0;
        let mut pads = self.pads.iter().filter(|&&(at, _)| at <= pos).peekable();
        for (o, g) in &self.graphemes {
            while let Some(&(_, n)) = pads.next_if(|&&(at, _)| at <= *o) {
                col += n;
            }
            if o + g.len() > pos {
                return col;
            }
            col += grapheme_width(g, col, tab);
        }
        col + pads.map(|&(_, n)| n).sum::<usize>()
    }
}

/// How `~`, `` ` `` and ``A-` `` change each char.
#[derive(Debug, Clone, Copy)]
enum Case {
    Switch,
    Lower,
    Upper,
}

fn change_case(s: &str, case: Case) -> String {
    match case {
        Case::Lower => s.to_lowercase(),
        Case::Upper => s.to_uppercase(),
        Case::Switch => s
            .chars()
            .flat_map(|c| {
                let out: Vec<char> = if c.is_lowercase() {
                    c.to_uppercase().collect()
                } else if c.is_uppercase() {
                    c.to_lowercase().collect()
                } else {
                    vec![c]
                };
                out
            })
            .collect(),
    }
}

/// The lines a range covers (Helix's `Range::line_range`): from its
/// start's line to its last grapheme's.
fn line_range(text: &Text, r: Range) -> Result<(usize, usize), TextError> {
    let start = text.line_of_offset(r.start())?;
    let end = if r.end() > r.start() {
        text.line_of_offset(mode::prev(text, r.end()))?
    } else {
        start
    };
    Ok((start, end))
}

/// Helix's built-in comment tokens for Flash's bundled languages, longest
/// first, for `J` (a configured `comment-token` is tried after them).
fn comment_tokens(language: Option<&str>) -> &'static [&'static str] {
    match language {
        Some("rust") => &["///", "//!", "//"],
        Some("c" | "cpp") => &["//"],
        Some("python" | "toml") => &["#"],
        _ => &[],
    }
}

/// The text of `range` (valid offsets).
fn piece(text: &Text, range: std::ops::Range<usize>) -> Result<String, TextError> {
    Ok(text.slice(range)?.to_string())
}

/// The offset after spaces and tabs from `pos` on its line.
fn skip_blanks(text: &Text, mut pos: usize) -> Result<usize, TextError> {
    for g in text.graphemes(pos, Direction::Forward)? {
        if g != " " && g != "\t" {
            break;
        }
        pos += g.len();
    }
    Ok(pos)
}

/// The start of the line after `line`, or the text's end.
fn next_line_start(text: &Text, line: usize) -> Result<usize, TextError> {
    if line + 1 < text.line_count() {
        text.line_start(line + 1)
    } else {
        Ok(text.byte_len())
    }
}

impl Editor {
    /// `~`, `` ` ``, ``A-` ``: every selection's case changed; select mode
    /// ends.
    fn change_case(&mut self, view: ViewId, case: Case) -> Effects {
        let fx = self.edit(view, false, |text, sel, _| {
            let edits = sel
                .ranges()
                .iter()
                .map(|r| {
                    Ok((
                        r.start()..r.end(),
                        change_case(&piece(text, r.start()..r.end())?, case),
                    ))
                })
                .collect::<Result<Vec<_>, TextError>>()?;
            let changes =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(changes, None))
        });
        fx.or(self.exit_select(view))
    }

    /// The indent unit: a tab if any line starts with one, else
    /// `tab-width` spaces (Flash has no indent option; Helix detects the
    /// style from the text).
    fn indent_unit(&self, view: ViewId) -> String {
        let Some((v, doc)) = self.view_document(view) else {
            return "    ".to_owned();
        };
        let width = usize::from(v.options().tab_width.get());
        let text = doc.text();
        let mut start = 0;
        let tabbed = loop {
            let Some((chunk, base)) = text.chunk_containing(start) else {
                break false;
            };
            // Always enter at a line start. Check all later line starts
            // in this chunk without a rope descent per line.
            let tail = &chunk[start - base..];
            if tail.starts_with('\t') || tail.contains("\n\t") {
                break true;
            }
            let end = base + chunk.len();
            if tail.ends_with('\n') {
                start = end;
            } else if end == text.byte_len() {
                break false;
            } else {
                // The next chunk continues a line already checked. Skip
                // its remainder via the line index (it can be megabytes).
                let line = text.line_of_offset(end).expect("chunk boundary");
                let Ok(next) = text.line_start(line + 1) else {
                    break false;
                };
                start = next;
            }
        };
        if tabbed {
            "\t".to_owned()
        } else {
            " ".repeat(width)
        }
    }

    /// The lines of every selection, in order, each once.
    pub(crate) fn selected_lines(text: &Text, sel: &Selection) -> Result<Vec<usize>, TextError> {
        let mut lines = Vec::new();
        for &r in sel.ranges() {
            let (a, b) = line_range(text, r)?;
            lines.extend(a..=b);
        }
        lines.sort_unstable();
        lines.dedup();
        Ok(lines)
    }

    /// `>`: every non-blank selected line gets `count` indent units.
    fn indent(&mut self, view: ViewId, count: usize) -> Effects {
        let unit = self.indent_unit(view);
        let indent = unit.repeat(count.max(1));
        let fx = self.edit(view, false, |text, sel, _| {
            let mut edits = Vec::new();
            for line in Self::selected_lines(text, sel)? {
                let full = text.line_range_with_terminator(line)?;
                if piece(text, full.clone())?.trim().is_empty() {
                    continue;
                }
                edits.push((full.start..full.start, indent.clone()));
            }
            let changes =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(changes, None))
        });
        fx.or(self.exit_select(view))
    }

    /// `<`: up to `count` indent widths of leading spaces and tabs go.
    fn unindent(&mut self, view: ViewId, count: usize) -> Effects {
        let Some(v) = self.view(view) else {
            return Effects::default();
        };
        let tab = usize::from(v.options().tab_width.get());
        let limit = count.max(1).saturating_mul(tab);
        let fx = self.edit(view, false, |text, sel, _| {
            let mut edits = Vec::new();
            for line in Self::selected_lines(text, sel)? {
                let start = text.line_start(line)?;
                let (mut w, mut end) = (0, start);
                for g in text.graphemes(start, Direction::Forward)? {
                    match &*g {
                        " " => w += 1,
                        "\t" => w = (w / tab + 1) * tab,
                        _ => break,
                    }
                    end += g.len();
                    if w >= limit {
                        break;
                    }
                }
                if end > start {
                    edits.push((start..end, String::new()));
                }
            }
            let changes =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(changes, None))
        });
        fx.or(self.exit_select(view))
    }

    /// `J` (and `A-J` with `select_space`): each selection's lines joined,
    /// the following lines' leading blanks and repeated comment tokens
    /// replaced by one space (none for a line of blanks); `A-J` selects
    /// the spaces (Helix's `join_selections_impl`).
    fn join_lines(&mut self, view: ViewId, select_space: bool) -> Effects {
        let doc = self.views.get(view).map(|v| v.doc);
        let mut tokens: Vec<&str> = doc
            .and_then(|d| self.language_name(d))
            .map_or(&[][..], |name| comment_tokens(Some(name)))
            .to_vec();
        let configured = doc.and_then(|d| self.comment_token(d)).map(str::to_owned);
        if let Some(t) = configured.as_deref().filter(|t| !tokens.contains(t)) {
            tokens.push(t);
        }
        self.edit(view, false, |text, sel, _| {
            let last_line = text.line_count().saturating_sub(1);
            let mut changes: Vec<(usize, usize, Option<&str>)> = Vec::new();
            // Normalized selections are ordered and disjoint in bytes, but
            // several on the same line can request its newline. Group those
            // requests before inspecting comments or constructing edits.
            let mut joins: Vec<std::ops::Range<usize>> = Vec::new();
            for &r in sel.ranges() {
                let (start, mut end) = line_range(text, r)?;
                if start == end {
                    end = (end + 1).min(last_line);
                }
                if start < end {
                    if let Some(prev) = joins.last_mut().filter(|j| j.start == start) {
                        prev.end = prev.end.max(end);
                    } else {
                        joins.push(start..end);
                    }
                }
            }
            for join in joins {
                let start = join.start;
                let first = skip_blanks(text, text.line_start(start)?)?;
                let first_text = piece(text, first..text.line_range(start)?.end)?;
                let mut current = tokens.iter().find(|t| first_text.starts_with(**t));
                for line in join {
                    let from = text.line_range(line)?.end;
                    let mut to = skip_blanks(text, text.line_start(line + 1)?)?;
                    let rest = piece(text, to..text.line_range(line + 1)?.end)?;
                    if let Some(token) = tokens.iter().find(|t| rest.starts_with(**t)) {
                        if Some(token) == current {
                            to = skip_blanks(text, to + token.len())?;
                        } else {
                            current = Some(token);
                        }
                    }
                    let separator = (to != text.line_range(line + 1)?.end).then_some(" ");
                    changes.push((from, to, separator));
                }
            }
            let mut spaces = Vec::new();
            let mut offset = 0;
            for &(from, to, sep) in &changes {
                if sep.is_some() {
                    spaces.push(Range::point(from - offset));
                    offset += to - from - 1;
                } else {
                    offset += to - from;
                }
            }
            let edits = changes
                .iter()
                .map(|&(from, to, sep)| (from..to, sep.unwrap_or("")));
            let set =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            let selection = (select_space && !spaces.is_empty())
                .then(|| Selection::new(spaces, 0).ok())
                .flatten();
            Ok(Transaction::new(set, selection))
        })
    }

    /// `C-a`/`C-x`: each selection's text as an integer, plus `amount`
    /// (one more per selection with register `#`); select mode ends.
    /// Dates and times are not incremented (class P).
    fn increment(&mut self, view: ViewId, amount: i128) -> Effects {
        let step = if self.command_register.take() == Some('#') {
            amount.signum()
        } else {
            0
        };
        let mut changed = false;
        let fx = self.edit(view, false, |text, sel, _| {
            let mut amount = amount;
            let mut edits = Vec::new();
            let mut ranges = Vec::with_capacity(sel.ranges().len());
            let mut diff: isize = 0;
            for r in sel.ranges() {
                let old = piece(text, r.start()..r.end())?;
                let from = (r.start() as isize + diff) as usize;
                match crate::increment::increment(&old, amount) {
                    Some(new) => {
                        ranges.push(Range::new(from, from + new.len()));
                        diff += new.len() as isize - old.len() as isize;
                        edits.push((r.start()..r.end(), new));
                    }
                    None => ranges.push(Range::new(from, (r.end() as isize + diff) as usize)),
                }
                amount = amount.saturating_add(step);
            }
            changed = !edits.is_empty();
            let set =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            let selection = Selection::new(ranges, sel.primary_index()).ok();
            Ok(Transaction::new(set, selection))
        });
        if !changed {
            return fx
                .or(self.notify("no integer selected (dates and times are not incremented yet)"));
        }
        fx.or(self.exit_select(view))
    }

    /// `&`: selections on the same row form columns; spaces before each
    /// column's selections line their starts up (Helix's
    /// `align_selections`). A selection over several lines refuses.
    fn align(&mut self, view: ViewId) -> Effects {
        let tab = self
            .views
            .get(view)
            .map_or(crate::editor::Editor::DEFAULT_TAB_WIDTH, |v| {
                v.options.tab_width
            });
        let mut multi_line = false;
        let mut unsettled = false;
        let fx = self.edit(view, false, |text, sel, _| {
            // Ranges are sorted. With only one row there is nothing to align.
            let ranges = sel.ranges();
            if text.line_of_offset(ranges[0].start())?
                == text.line_of_offset(ranges[ranges.len() - 1].end())?
            {
                return Ok(Transaction::new(ChangeSet::identity(text.byte_len()), None));
            }
            // Each row's graphemes and the spaces put in so far; each
            // column's selections as (row, insert at, head).
            let mut row_limits = Vec::new();
            let mut columns: Vec<Vec<(usize, usize, usize)>> = Vec::new();
            let mut last_line = usize::MAX;
            let mut col = 0;
            for &r in sel.ranges() {
                let line = text.line_of_offset(r.head())?;
                if line != text.line_of_offset(r.anchor())? {
                    multi_line = true;
                    return Ok(Transaction::new(ChangeSet::identity(text.byte_len()), None));
                }
                if line == last_line {
                    col += 1;
                } else {
                    col = 0;
                    row_limits.push((line, r.head()));
                }
                if col >= columns.len() {
                    columns.push(Vec::new());
                }
                // The row's own index, so a row with fewer selections
                // does not shift later rows' padding (backlog B19).
                // Non-overlapping ranges are in document order, so this
                // head is the furthest one encountered on the row.
                let row = row_limits.len() - 1;
                row_limits[row].1 = r.head();
                columns[col].push((row, r.start(), r.head()));
                last_line = line;
            }
            let mut rows: Vec<_> = row_limits
                .into_iter()
                .map(|(line, head)| AlignRow::new(text, line, head))
                .collect::<Result<_, _>>()?;
            for column in columns {
                // Columns are measured on the padded rows, so a tab that
                // absorbs earlier padding is accounted for (backlog B18);
                // a tab that grows past the target raises it. Padding
                // before a tab moves the column from stop to stop, so
                // rows may never meet: then nothing is applied (owner
                // review 6: 128 spaces a line, still a column apart).
                let mut settled_once = false;
                for _ in 0..ALIGN_ROUNDS {
                    let max = column
                        .iter()
                        .map(|&(row, _, head)| rows[row].column(head, tab))
                        .max()
                        .unwrap_or(0);
                    let mut settled = true;
                    for &(row, at, head) in &column {
                        let row = &mut rows[row];
                        let mut c = row.column(head, tab);
                        if c < max {
                            row.pad(at, max - c);
                            c = row.column(head, tab);
                            while c < max {
                                row.pad(at, 1);
                                c = row.column(head, tab);
                            }
                        }
                        settled &= c == max;
                    }
                    if settled {
                        settled_once = true;
                        break;
                    }
                }
                if !settled_once {
                    unsettled = true;
                    return Ok(Transaction::new(ChangeSet::identity(text.byte_len()), None));
                }
            }
            let mut edits: Vec<(std::ops::Range<usize>, String)> = rows
                .into_iter()
                .flat_map(|row| row.pads)
                .map(|(at, n)| (at..at, " ".repeat(n)))
                .collect();
            edits.sort_unstable_by_key(|e| e.0.start);
            let set =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(set, None))
        });
        if multi_line {
            return self.notify("align cannot work with multi line selections");
        }
        if unsettled {
            return self.notify("cannot align: tabs before the selections keep them apart");
        }
        fx.or(self.exit_select(view))
    }

    /// `_`: each selection without its leading and trailing whitespace; an
    /// all-whitespace one goes. If none are left, the primary collapses.
    fn trim(&mut self, view: ViewId) -> Effects {
        let Some((_, doc)) = self.view_document(view) else {
            return Effects::default();
        };
        let text = doc.text();
        let Some(sel) = doc.selection(view).cloned() else {
            return Effects::default();
        };
        let primary = *sel.primary();
        let mut kept = Vec::new();
        for &r in sel.ranges() {
            let Ok(s) = piece(text, r.start()..r.end()) else {
                continue;
            };
            let core = s.trim();
            if r.is_empty() || core.is_empty() {
                continue;
            }
            let start = r.start() + (s.len() - s.trim_start().len());
            let end = start + core.len();
            kept.push(if r.head() < r.anchor() {
                Range::new(end, start)
            } else {
                Range::new(start, end)
            });
        }
        if kept.is_empty() {
            let point =
                Range::point(mode::cursor_grapheme(text, primary).unwrap_or(primary.head()));
            return self.reselect(view, |_, _| Ok::<_, String>(Selection::single(point)));
        }
        let index = kept
            .iter()
            .position(|k| k.start() < primary.end() && primary.start() < k.end())
            .unwrap_or(kept.len() - 1);
        self.reselect(view, |_, _| {
            Selection::new(kept, index).map_err(|e| e.to_string())
        })
    }

    /// `[ space`/`] space`: `count` empty lines above the first (below the
    /// last) line of each selection.
    fn add_newlines(&mut self, view: ViewId, below: bool, count: usize) -> Effects {
        self.edit(view, false, |text, sel, ending| {
            let mut edits = Vec::new();
            for &r in sel.ranges() {
                let (start, end) = line_range(text, r)?;
                let pos = if below {
                    next_line_start(text, end)?
                } else {
                    text.line_start(start)?
                };
                edits.push((pos..pos, ending.as_str().repeat(count.max(1))));
            }
            edits.sort_by_key(|e| e.0.start);
            let set =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(set, None))
        })
    }

    /// Insert mode: each cursor's `span(text, head)` deleted, grouped with
    /// the typing around it.
    fn delete_in_insert(
        &mut self,
        view: ViewId,
        mut span: impl FnMut(&Text, usize) -> Result<(usize, usize), TextError>,
    ) -> Effects {
        self.edit(view, true, |text, sel, _| {
            let mut spans = Vec::new();
            for r in sel.ranges() {
                let (a, b) = span(text, r.head())?;
                if a < b {
                    spans.push((a, b));
                }
            }
            // Cursors close together delete overlapping spans: merged,
            // they are one deletion (backlog B04).
            spans.sort_unstable();
            let mut edits: Vec<(std::ops::Range<usize>, &str)> = Vec::with_capacity(spans.len());
            for (a, b) in spans {
                match edits.last_mut() {
                    Some(last) if a <= last.0.end => last.0.end = last.0.end.max(b),
                    _ => edits.push((a..b, "")),
                }
            }
            let set =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(set, None))
        })
    }

    /// Insert `C-w`/`A-backspace` and `A-d`/`A-del`: to where insert
    /// `C-left`/`C-right` go (11a's insertion points), `count` words.
    fn delete_word(&mut self, view: ViewId, forward: bool, count: usize) -> Effects {
        let motion = Motion::Word {
            count: count.max(1),
            direction: if forward {
                Direction::Forward
            } else {
                Direction::Backward
            },
        };
        self.delete_in_insert(view, |text, head| {
            let to = motion
                .apply_range(text, Range::point(head), Movement::Move)?
                .head();
            Ok((head.min(to), head.max(to)))
        })
    }

    /// Insert `C-u`: to the line's first non-blank if the cursor is after
    /// it, else to the line's start; at the line's start, the line ending
    /// before it (Helix's `kill_to_line_start`).
    fn kill_to_line_start(&mut self, view: ViewId) -> Effects {
        self.delete_in_insert(view, |text, head| {
            let line = text.line_of_offset(head)?;
            let start = text.line_start(line)?;
            let from = if head == start && line > 0 {
                text.line_range(line - 1)?.end
            } else {
                let first = skip_blanks(text, start)?;
                let line_end = text.line_range(line)?.end;
                if first < line_end && first < head {
                    first
                } else {
                    start
                }
            };
            Ok((from, head))
        })
    }

    /// Insert `C-k`: to the line's end; at the end, its line ending.
    fn kill_to_line_end(&mut self, view: ViewId) -> Effects {
        self.delete_in_insert(view, |text, head| {
            let line = text.line_of_offset(head)?;
            let end = text.line_range(line)?.end;
            Ok(if head == end {
                (head, next_line_start(text, line)?)
            } else {
                (head, end)
            })
        })
    }

    /// `I`: insert mode at each cursor's line's first non-blank (its start
    /// if blank); select mode extends there (Helix's `insert_at_line_start`;
    /// no auto-indent on an empty line).
    fn insert_at_line_start(&mut self, view: ViewId) -> Effects {
        let extend = self
            .views
            .get(view)
            .is_some_and(|v| v.mode == ModeId::EXTEND);
        let fx = self.map_ranges(view, |text, r| {
            let line = text.line_of_offset(mode::cursor_grapheme(text, r)?)?;
            let start = text.line_start(line)?;
            let first = skip_blanks(text, start)?;
            let at = if first < text.line_range(line)?.end {
                first
            } else {
                start
            };
            if extend {
                mode::put_cursor(text, r, at)
            } else {
                Ok(Range::point(at))
            }
        });
        fx.or(self.set_mode(view, ModeId::INSERT))
    }

    /// `A-u`/`A-U`: `count` states back (forward) in creation order, one at
    /// a time, stopping with a message at the oldest (newest).
    fn history_by_time(&mut self, view: ViewId, later: bool, count: usize) -> Effects {
        let mut fx = Effects::default();
        for _ in 0..count.max(1) {
            let Some((_, doc)) = self.view_document(view) else {
                return fx;
            };
            let history = doc.history();
            let target = if later {
                history.later(1)
            } else {
                history.earlier(1)
            };
            if target == history.head() {
                let which = if later { "newest" } else { "oldest" };
                return fx.or(self.notify(format_args!("already at the {which} change")));
            }
            // `Editor::goto` reports the change itself (backlog B09).
            if let Err(e) = self.goto(view, target) {
                return fx.or(self.notify(e));
            }
            fx = fx.or(Effects {
                text: true,
                selection: true,
                ..Effects::default()
            });
        }
        fx
    }

    /// `space v`: the command line, opened with `s/` (the selections) or
    /// `%s/` (the whole text) by choice A.
    fn substitute(&mut self, view: ViewId) -> Effects {
        let Some((_, doc)) = self.view_document(view) else {
            return Effects::default();
        };
        let Some(sel) = doc.selection(view) else {
            return Effects::default();
        };
        let prefill = substitute_prefill(doc.text(), sel);
        self.open_prompt_with(PromptKind::Command, ":", prefill.to_owned())
    }
}

/// The prompt text `space v` opens with (owner, choice A of 2026-11-21):
/// `s/` if there is more than one range or any range is longer than one
/// grapheme, else `%s/`.
pub(crate) fn substitute_prefill(text: &Text, selection: &Selection) -> &'static str {
    let long = |r: &Range| mode::next(text, r.start()) < r.end();
    if selection.ranges().len() > 1 || selection.ranges().iter().any(long) {
        "s/"
    } else {
        "%s/"
    }
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "switch-case",
        "Switch the case of every selection (~).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.change_case(v, Case::Switch)),
    ),
    (
        "switch-to-lowercase",
        "Lowercase every selection (`).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.change_case(v, Case::Lower)),
    ),
    (
        "switch-to-uppercase",
        "Uppercase every selection (A-`).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.change_case(v, Case::Upper)),
    ),
    (
        "indent",
        "Indent the selected lines, count levels (>).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.indent(v, cx.count())),
    ),
    (
        "unindent",
        "Unindent the selected lines, count levels (<).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.unindent(v, cx.count())),
    ),
    (
        "join-selections",
        "Join each selection's lines (J).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.join_lines(v, false)),
    ),
    (
        "join-selections-space",
        "Join each selection's lines and select the spaces put in (A-J).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.join_lines(v, true)),
    ),
    (
        "increment",
        "Add count to each selection's integer (C-a; dates and times are not done).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.increment(v, cx.count() as i128)),
    ),
    (
        "decrement",
        "Subtract count from each selection's integer (C-x).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.increment(v, -(cx.count() as i128))),
    ),
    (
        "align-selections",
        "Line the selections' starts up in columns (&).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.align(v)),
    ),
    (
        "trim-selections",
        "Trim whitespace from each selection's ends (_).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.trim(v)),
    ),
    (
        "add-newline-above",
        "Add count empty lines above each selection ([ space).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.add_newlines(v, false, cx.count())),
    ),
    (
        "add-newline-below",
        "Add count empty lines below each selection (] space).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.add_newlines(v, true, cx.count())),
    ),
    (
        "delete-word-backward",
        "Insert mode: delete back to where C-left goes (C-w).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.delete_word(v, false, cx.count())),
    ),
    (
        "delete-word-forward",
        "Insert mode: delete on to where C-right goes (A-d).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.delete_word(v, true, cx.count())),
    ),
    (
        "kill-to-line-start",
        "Insert mode: delete to the line's first non-blank or start (C-u).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.kill_to_line_start(v)),
    ),
    (
        "kill-to-line-end",
        "Insert mode: delete to the line's end, or its line ending (C-k).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.kill_to_line_end(v)),
    ),
    (
        "commit-undo-checkpoint",
        "End the undo step here (insert C-s).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let _ = ed.checkpoint(v);
                Effects::default()
            })
        },
    ),
    (
        "insert-at-line-start",
        "Insert at each line's first non-blank (I).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.insert_at_line_start(v)),
    ),
    (
        "earlier",
        "Go count states back in time (A-u).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.history_by_time(v, false, cx.count())),
    ),
    (
        "later",
        "Go count states forward in time (A-U).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.history_by_time(v, true, cx.count())),
    ),
    (
        "substitute",
        "Open the command line with s/ (the selections) or %s/ (the whole text) (space v).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.substitute(v)),
    ),
];
