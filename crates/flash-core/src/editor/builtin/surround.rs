//! Stage 11b-2 T2: surround (`m s`, `m r`, `m d`), as Helix 25.07.1's
//! `surround_add`, `surround_replace` and `surround_delete`
//! (`commands.rs.txt:6011-6160`; DECISIONS 080). Pairs are found by plain
//! text ([`crate::textobject::pairs`]).

use super::super::pending_input::InputKind;
use super::super::{Editor, Effects, ViewId};
use super::{Body, on_view};
use crate::changeset::ChangeSet;
use crate::textobject::pairs::{self, char_at, get_pair, surround_positions};
use crate::transaction::{Transaction, TransactionError};
use crate::{Range, Selection};

impl Editor {
    /// `m s`: the next key's pair (`None`: the line ending) around every
    /// range; each range grows over its pair; select mode ends.
    pub(crate) fn surround_add(&mut self, view: ViewId, with: Option<char>) -> Effects {
        let fx = self.edit(view, false, |text, sel, ending| {
            let (open, close) = match with {
                Some(c) => {
                    let (o, c) = get_pair(c);
                    (o.to_string(), c.to_string())
                }
                None => (ending.as_str().to_owned(), ending.as_str().to_owned()),
            };
            let len = open.len() + close.len();
            let mut inserts: Vec<(usize, String)> = Vec::with_capacity(sel.ranges().len() * 2);
            let mut ranges = Vec::with_capacity(sel.ranges().len());
            let mut offset = 0;
            for r in sel.ranges() {
                for (at, s) in [(r.start(), &open), (r.end(), &close)] {
                    match inserts.last_mut() {
                        Some((last, text)) if *last == at => text.push_str(s),
                        _ => inserts.push((at, s.clone())),
                    }
                }
                let (start, end) = (offset + r.start(), offset + r.end() + len);
                ranges.push(if r.head() < r.anchor() {
                    Range::new(end, start)
                } else {
                    Range::new(start, end)
                });
                offset += len;
            }
            let edits = inserts.into_iter().map(|(at, s)| (at..at, s));
            let changes =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            let selection = Selection::new(ranges, sel.primary_index()).ok();
            Ok(Transaction::new(changes, selection))
        });
        fx.or(self.exit_select(view))
    }

    /// The pair `m r`/`m d` act on (`m`: the closest), or the error said.
    fn surround_pair(
        &mut self,
        view: ViewId,
        ch: char,
        count: usize,
    ) -> Result<Vec<usize>, Effects> {
        let target = (ch != 'm').then_some(ch);
        let Some((_, doc)) = self.view_document(view) else {
            return Err(Effects::default());
        };
        let Some(sel) = doc.selection(view) else {
            return Err(Effects::default());
        };
        surround_positions(doc.text(), sel, target, count).map_err(|e| self.notify(e))
    }

    /// `m r`, first key: the pair; its positions become the selection
    /// while the second key (the new pair) is awaited.
    pub(crate) fn surround_replace(&mut self, view: ViewId, ch: char, count: usize) -> Effects {
        let positions = match self.surround_pair(view, ch, count) {
            Ok(p) => p,
            Err(fx) => return fx,
        };
        let Some(restore) = self.selection(view).cloned() else {
            return Effects::default();
        };
        let points = positions.iter().map(|&p| Range::point(p));
        let mut fx = Effects::default();
        if let Ok(show) = Selection::new(points, restore.primary_index() * 2) {
            if self.set_selection(view, show).is_ok() {
                fx.selection = true;
            }
        }
        fx.or(self.await_input(
            view,
            InputKind::SurroundReplaceTo { positions, restore },
            None,
        ))
    }

    /// `m r`, second key: each pair becomes `to`'s (`None`: a key that is
    /// not a char, which restores the selection and changes nothing).
    pub(crate) fn surround_replace_to(
        &mut self,
        view: ViewId,
        positions: Vec<usize>,
        restore: Selection,
        to: Option<char>,
    ) -> Effects {
        let mut fx = match self.set_selection(view, restore) {
            Ok(()) => Effects {
                selection: true,
                ..Effects::default()
            },
            Err(e) => return self.notify(e),
        };
        let Some(to) = to else {
            return fx;
        };
        let (open, close) = get_pair(to);
        fx = fx.or(self.edit(view, false, |text, _, _| {
            let mut edits: Vec<(std::ops::Range<usize>, String)> = positions
                .chunks(2)
                .flat_map(|p| [(p[0], open), (p[1], close)])
                .filter_map(|(at, c)| {
                    let old = char_at(text, at)?;
                    Some((at..at + old.len_utf8(), c.to_string()))
                })
                .collect();
            edits.sort_unstable_by_key(|e| e.0.start);
            let changes =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(changes, None))
        }));
        fx.or(self.exit_select(view))
    }

    /// `m d`: the pair (`m`: the closest) deleted; select mode ends.
    pub(crate) fn surround_delete(&mut self, view: ViewId, ch: char, count: usize) -> Effects {
        let mut positions = match self.surround_pair(view, ch, count) {
            Ok(p) => p,
            Err(fx) => return fx,
        };
        positions.sort_unstable();
        let fx = self.edit(view, false, |text, _, _| {
            let edits = positions.iter().filter_map(|&at| {
                let c = pairs::char_at(text, at)?;
                Some((at..at + c.len_utf8(), ""))
            });
            let changes =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(changes, None))
        });
        fx.or(self.exit_select(view))
    }
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "surround-add",
        "Surround each selection with the next key's pair (m s; ret: the line ending).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, InputKind::SurroundAdd, cx.count)
            })
        },
    ),
    (
        "surround-replace",
        "Replace the pair the next key names (m: the closest) with the following key's pair (m r).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, InputKind::SurroundReplace, cx.count)
            })
        },
    ),
    (
        "surround-delete",
        "Delete the pair the next key names (m: the closest), count levels out (m d).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, InputKind::SurroundDelete, cx.count)
            })
        },
    ),
];
