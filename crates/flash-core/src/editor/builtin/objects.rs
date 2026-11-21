//! Stage 11b-2: `m i`/`m a` (text objects, the owner's seek rule), `m m`
//! and `[ p`/`] p`, as Helix 25.07.1's `select_textobject`,
//! `match_brackets` and `goto_*_paragraph` (DECISIONS 079). The objects
//! themselves are [`crate::textobject`].

use super::super::mode;
use super::super::pending_input::InputKind;
use super::super::{Editor, Effects, ViewId};
use super::{Body, on_view};
use crate::Range;
use crate::textobject::{self, Object, pairs, paragraph};

impl Editor {
    /// `m i` / `m a`: the next key names the object.
    fn await_textobject(
        &mut self,
        view: ViewId,
        around: bool,
        count: Option<std::num::NonZeroUsize>,
    ) -> Effects {
        self.await_input(view, InputKind::TextObject { around }, count)
    }

    /// The object `ch` for every range (Helix's object chars; a char that
    /// is not alphanumeric is a pair, with the seek rule).
    pub(crate) fn select_textobject(
        &mut self,
        view: ViewId,
        around: bool,
        ch: char,
        count: usize,
    ) -> Effects {
        let object = if around {
            Object::Around
        } else {
            Object::Inside
        };
        match ch {
            'w' | 'W' => {
                self.map_ranges(view, |text, r| textobject::word(text, r, object, ch == 'W'))
            }
            'p' => self.map_ranges(view, |text, r| {
                textobject::paragraph(text, r, object, count)
            }),
            'm' => self.map_ranges(view, |text, r| {
                Ok(textobject::closest_pair(text, r, object, count)?.unwrap_or(r))
            }),
            'g' => self.notify("no diff for this document (no version control)"),
            't' | 'f' | 'a' | 'c' | 'T' | 'e' => {
                self.notify("tree-sitter objects come with 11b-2 Task 3")
            }
            ch if !ch.is_ascii_alphanumeric() => {
                let mut found = false;
                let fx = self.map_ranges(view, |text, r| {
                    Ok(match textobject::pair_seek(text, r, object, ch, count)? {
                        Some(next) => {
                            found = true;
                            next
                        }
                        None => r,
                    })
                });
                if found {
                    fx
                } else {
                    fx.or(self.notify(format_args!("no \"{ch}\" pair on the line")))
                }
            }
            _ => Effects::default(),
        }
    }

    /// `m m`: from a bracket to its match (plain text); select mode
    /// extends.
    fn match_brackets(&mut self, view: ViewId) -> Effects {
        let extend = self.in_select(view);
        self.map_ranges(view, |text, r| {
            let pos = mode::cursor_grapheme(text, r)?;
            Ok(match pairs::matching_bracket(text, pos) {
                Some(at) if extend => mode::put_cursor(text, r, at)?,
                Some(at) => Range::new(at, mode::next(text, at)),
                None => r,
            })
        })
    }

    /// `] p` / `[ p`, `count` paragraphs; select mode extends.
    fn goto_paragraph(&mut self, view: ViewId, forward: bool, count: usize) -> Effects {
        let extend = self.in_select(view);
        self.map_ranges(view, |text, r| {
            if forward {
                paragraph::next_paragraph(text, r, count, extend)
            } else {
                paragraph::prev_paragraph(text, r, count, extend)
            }
        })
    }
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "select-textobject-inner",
        "Select inside the object the next key names (m i; pairs seek forward on the line).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.await_textobject(v, false, cx.count)),
    ),
    (
        "select-textobject-around",
        "Select around the object the next key names (m a; pairs seek forward on the line).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.await_textobject(v, true, cx.count)),
    ),
    (
        "match-brackets",
        "Go to the bracket matching the one under the cursor (m m; plain text).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.match_brackets(v)),
    ),
    (
        "goto-next-paragraph",
        "Go to the next paragraph, count times (] p).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_paragraph(v, true, cx.count())),
    ),
    (
        "goto-prev-paragraph",
        "Go to the previous paragraph, count times ([ p).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_paragraph(v, false, cx.count())),
    ),
];
