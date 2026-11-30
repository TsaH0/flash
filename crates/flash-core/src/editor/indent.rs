//! Insert mode's indentation (owner request 2026-11-30, DECISIONS 165):
//! Enter, `o`/`O`, `c` on whole lines, Tab, Backspace and typed closing
//! brackets, by the rules of [`crate::indent`]. With `auto-indent` off
//! these keys do what they did before.

use crate::indent::{self, HeadEdit, IndentStyle};
use crate::text::Text;
use crate::transaction::Transaction;

use super::{Editor, Effects, OptionId, OptionValue, ViewId};

/// A head edit that inserts `s` at the head, the head after it.
fn insert_at(head: usize, s: String) -> HeadEdit {
    HeadEdit {
        from: head,
        to: head,
        head_at: s.len(),
        insert: s,
    }
}

impl Editor {
    /// The indent style of `view`'s document: detected from its text, else
    /// `tab-width` spaces. What the editor indents with and what the
    /// formatter is told (`ed:indent`).
    pub fn indent_style(&self, view: ViewId) -> Option<IndentStyle> {
        let (v, doc) = self.view_document(view)?;
        let tab = v.options().tab_width;
        Some(indent::detect(doc.text()).unwrap_or(IndentStyle::fallback(tab)))
    }

    pub(crate) fn auto_indent(&self, view: ViewId) -> bool {
        self.option(OptionId::AUTO_INDENT, Some(view)) == Some(OptionValue::Bool(true))
    }

    /// `view`'s indent unit, when `auto-indent` is on.
    fn auto_unit(&self, view: ViewId) -> Option<(IndentStyle, String)> {
        // The option first: detecting reads up to 1000 lines (review of 13e).
        if !self.auto_indent(view) {
            return None;
        }
        let style = self.indent_style(view)?;
        Some((style, style.unit()))
    }

    /// Enter (`trim`) and `o`: a line break at every head, the new line
    /// indented ([`indent::newline`]).
    pub(crate) fn insert_newline(&mut self, view: ViewId, trim: bool) -> Effects {
        let Some((_, unit)) = self.auto_unit(view) else {
            return self.edit(view, true, |t, sel, ending| {
                Transaction::insert(t, sel, ending.as_str())
            });
        };
        let colon = self.views.get(view).and_then(|v| self.language_name(v.doc)) == Some("python");
        self.edit(view, true, |t, sel, ending| {
            Transaction::at_heads(t, sel, |r| {
                let point = r.anchor() == r.head();
                Ok(indent::newline(
                    t,
                    r.head(),
                    ending.as_str(),
                    &unit,
                    colon,
                    trim && point,
                )?)
            })
        })
    }

    /// `O` after the heads went to their line starts: a line above each,
    /// indented as [`indent::above`] says, the head at its end.
    pub(crate) fn open_line_above(&mut self, view: ViewId) -> Effects {
        let unit = self.auto_unit(view).map(|(_, u)| u);
        self.edit(view, true, |t, sel, ending| {
            Transaction::at_heads(t, sel, |r| {
                let h = r.head();
                let indent = match &unit {
                    Some(u) => indent::above(t, h, u),
                    None => String::new(),
                };
                Ok(HeadEdit {
                    from: h,
                    to: h,
                    head_at: indent.len(),
                    insert: format!("{indent}{}", ending.as_str()),
                })
            })
        })
    }

    /// The text a whole-lines range starting at `start` becomes with `c`:
    /// the first line's indent (with `auto-indent`), then a line ending.
    pub(crate) fn changed_line_indent(&self, view: ViewId, text: &Text, start: usize) -> String {
        if self.auto_indent(view) {
            indent::leading_of(text, start)
        } else {
            String::new()
        }
    }

    /// Insert mode's Tab: a tab, or spaces to the next indent stop.
    pub(crate) fn insert_tab(&mut self, view: ViewId) -> Effects {
        let Some((style, _)) = self.auto_unit(view) else {
            return self.edit(view, true, |t, sel, _| Transaction::insert(t, sel, "\t"));
        };
        let Some(tab) = self.view(view).map(|v| v.options().tab_width) else {
            return Effects::default();
        };
        self.edit(view, true, |t, sel, _| {
            Transaction::at_heads(t, sel, |r| {
                Ok(insert_at(r.head(), indent::tab(t, r.head(), style, tab)?))
            })
        })
    }

    /// Insert mode's Backspace in an indent of spaces: back to the
    /// previous stop. `None` unless every range is a cursor in such an
    /// indent (then Backspace is the ordinary one).
    pub(crate) fn indent_backspace(&mut self, view: ViewId) -> Option<Effects> {
        let (style, _) = self.auto_unit(view)?;
        let (_, doc) = self.view_document(view)?;
        let sel = doc.selection(view)?;
        let text = doc.text();
        let ok = sel
            .ranges()
            .iter()
            .all(|r| r.anchor() == r.head() && indent::backspace(text, r.head(), style).is_some());
        if !ok {
            return None;
        }
        Some(self.edit(view, true, |t, sel, _| {
            Transaction::at_heads(t, sel, |r| {
                let h = r.head();
                let n = indent::backspace(t, h, style).unwrap_or(0);
                Ok(HeadEdit {
                    from: h - n,
                    to: h,
                    insert: String::new(),
                    head_at: 0,
                })
            })
        }))
    }

    /// A typed `)`, `]` or `}`: on a line with only blanks before a
    /// cursor, the line takes the opener's indent ([`indent::closer`]).
    /// With `pairs`, a cursor before the same closer moves over it.
    /// `None` unless `auto-indent` is on and every range is a cursor.
    pub(crate) fn type_closer(&mut self, view: ViewId, c: char, pairs: bool) -> Option<Effects> {
        let (_, unit) = self.auto_unit(view)?;
        let (_, doc) = self.view_document(view)?;
        if !doc
            .selection(view)?
            .ranges()
            .iter()
            .all(|r| r.anchor() == r.head())
        {
            return None;
        }
        Some(self.edit(view, true, |t, sel, _| {
            Transaction::at_heads(t, sel, |r| {
                let h = r.head();
                let next = crate::textobject::pairs::char_at(t, h);
                if pairs && next == Some(c) && t.is_grapheme_boundary(h + 1) {
                    return Ok(HeadEdit {
                        from: h,
                        to: h,
                        insert: String::new(),
                        head_at: 1,
                    });
                }
                Ok(match indent::closer(t, h, c, &unit)? {
                    Some(e) => e,
                    None => insert_at(h, c.to_string()),
                })
            })
        }))
    }
}
