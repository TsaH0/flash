//! Find-char highlights (after flash.nvim's char mode, selection first):
//! after `f t F T` find a char, its other occurrences on screen are drawn
//! in `ui.find-char`, and the key that found it goes on finding it. The
//! lower-case key (`f`, `t`) moves to the next occurrence, the upper-case
//! one (`F`, `T`) to the one before; each selects as the find did (from
//! where the cursor was, or extending in select mode). Any other key, an
//! edit, a new selection or a focus change ends it, and that key acts as
//! usual (so `;` still collapses the selection after a find).
//!
//! The occurrences are markers in the built-in [`FIND_CHAR_NAMESPACE`],
//! remade when the lines on screen change: every frontend draws them as
//! it draws any decoration.

use super::mode::ModeId;
use super::pending_input::LastMotion;
use super::{DocumentId, Editor, Effects, KeyCode, KeyEvent, KeySeq, Modifiers, ViewId};
use crate::document::Revision;
use crate::marker::{MarkerSpec, Namespace};

/// The markers' namespace, the built-ins' from the start.
pub const FIND_CHAR_NAMESPACE: &str = "find-char";

/// A find whose key goes on finding.
#[derive(Debug, Clone)]
pub(crate) struct CharFlash {
    view: ViewId,
    doc: DocumentId,
    mode: ModeId,
    /// The document's revision and the view's selection version after the
    /// last jump: any other change ends it.
    revision: Revision,
    selection: Option<u64>,
    /// The find, without its direction and count.
    ch: char,
    till: bool,
    extend: bool,
    /// The keys that find again: forward and backward.
    forward: KeyEvent,
    backward: KeyEvent,
    /// Started or moved during the event being handled.
    fresh: bool,
    /// The lines marked (first, last), once marked.
    marked: Option<(usize, usize)>,
}

/// The keys that go on finding after the find asked for by `keys`: the
/// last key's letter, lower case forward and upper case backward. A find
/// bound to anything else (`A-f`, a sequence ending in a symbol) has none.
fn repeat_keys(keys: &KeySeq) -> Option<(KeyEvent, KeyEvent)> {
    let last = super::keymap::normalize(*keys.last()?);
    let KeyCode::Char(c) = last.code else {
        return None;
    };
    if last.modifiers != Modifiers::NONE {
        return None;
    }
    if !c.is_alphabetic() || c.to_lowercase().eq(c.to_uppercase()) {
        return None;
    }
    let lower = c.to_lowercase().next()?;
    let upper = c.to_uppercase().next()?;
    let plain = |c| KeyEvent::plain(KeyCode::Char(c));
    // Compared with keys normalized as the keymap does, so `S-f` and `F`
    // are both the backward key.
    Some((plain(lower), plain(upper)))
}

impl Editor {
    fn find_char_namespace(&self) -> Option<Namespace> {
        self.namespace(FIND_CHAR_NAMESPACE)
    }

    /// After a find of `ch` asked for by `keys`: highlights its other
    /// occurrences, and its key goes on finding.
    pub(crate) fn start_char_flash(
        &mut self,
        view: ViewId,
        keys: &KeySeq,
        ch: char,
        till: bool,
        extend: bool,
    ) {
        self.end_char_flash();
        let Some((forward, backward)) = repeat_keys(keys) else {
            return;
        };
        let Some(v) = self.views.get(view) else {
            return;
        };
        let Some(d) = self.documents.get(v.doc) else {
            return;
        };
        self.char_flash = Some(CharFlash {
            view,
            doc: v.doc,
            mode: v.mode,
            revision: d.revision(),
            selection: d.selection_version(view),
            ch,
            till,
            extend,
            forward,
            backward,
            fresh: true,
            marked: None,
        });
    }

    /// Whether the find still belongs to what is shown (as a pending
    /// argument does, `pending_input::input_owned`).
    fn char_flash_owned(&self, f: &CharFlash) -> bool {
        self.prompt.is_none()
            && self.focus == Some(f.view)
            && self
                .views
                .get(f.view)
                .is_some_and(|v| v.doc == f.doc && v.mode == f.mode)
            && self.documents.get(f.doc).is_some_and(|d| {
                d.revision() == f.revision && d.selection_version(f.view) == f.selection
            })
    }

    /// `key`, if it goes on finding: the next (or previous) occurrence,
    /// selected as the find selected. `None`: the key acts as usual.
    pub(crate) fn char_flash_key(&mut self, key: KeyEvent) -> Option<Effects> {
        let f = self.char_flash.as_ref()?;
        if !self.keymap.pending().is_empty() || !self.char_flash_owned(f) {
            return None;
        }
        let key = super::keymap::normalize(key);
        let backward = if key == f.backward {
            true
        } else if key == f.forward {
            false
        } else {
            return None;
        };
        let (view, ch, till, extend) = (f.view, f.ch, f.till, f.extend);
        let motion = LastMotion::FindChar {
            till,
            backward,
            extend,
            ch,
            count: 1,
        };
        // `A-.` repeats this one.
        self.last_motion = Some(motion);
        let fx = self.apply_motion(view, motion);
        if let Some(f) = self.char_flash.as_mut() {
            f.fresh = true;
        }
        Some(fx)
    }

    /// At the end of an event (after the view scrolled): a find the event
    /// started or moved is stamped and its occurrences on screen marked;
    /// any other ends it. Whether its markers changed.
    pub(crate) fn settle_char_flash(&mut self) -> bool {
        let Some(f) = self.char_flash.as_ref() else {
            return false;
        };
        if !f.fresh {
            return self.end_char_flash();
        }
        let (view, doc) = (f.view, f.doc);
        let (Some(v), Some(d)) = (self.views.get(view), self.documents.get(doc)) else {
            return self.end_char_flash();
        };
        if v.doc != doc {
            return self.end_char_flash();
        }
        let lines = d.text().line_count();
        let first = v.top().min(lines.saturating_sub(1));
        let last = (v.top() + usize::from(v.size().1).max(1))
            .min(lines)
            .saturating_sub(1)
            .max(first);
        let (revision, selection) = (d.revision(), d.selection_version(view));
        let f = self.char_flash.as_mut().expect("checked above");
        (f.revision, f.selection, f.fresh) = (revision, selection, false);
        if f.marked == Some((first, last)) {
            return false;
        }
        f.marked = Some((first, last));
        let ch = f.ch;
        self.mark_char_occurrences(doc, ch, first, last);
        true
    }

    /// Marks every `ch` on lines `first..=last` of `doc`, replacing the
    /// marks there were.
    fn mark_char_occurrences(&mut self, doc: DocumentId, ch: char, first: usize, last: usize) {
        let Some(ns) = self.find_char_namespace() else {
            return;
        };
        self.clear_namespace_in(doc, ns);
        let Some(d) = self.documents.get(doc) else {
            return;
        };
        let text = d.text();
        let (Ok(from), Ok(to)) = (
            text.line_start(first),
            text.line_range_with_terminator(last).map(|r| r.end),
        ) else {
            return;
        };
        let Ok(slice) = text.slice(from..to) else {
            return;
        };
        let mut specs = Vec::new();
        let mut at = from;
        let width = ch.len_utf8();
        for chunk in slice.chunks() {
            for (i, c) in chunk.char_indices() {
                if c == ch {
                    specs.push(at + i);
                }
            }
            at += chunk.len();
        }
        let scope = self.scope("ui.find-char");
        let specs = specs.into_iter().map(|start| MarkerSpec {
            decoration: Some(scope),
            ..MarkerSpec::new(start, start + width, ns, crate::Owner::BUILTIN)
        });
        let _ = self.add_markers(doc, specs);
    }

    /// Ends the find's highlights. Whether there were any.
    pub(crate) fn end_char_flash(&mut self) -> bool {
        let Some(f) = self.char_flash.take() else {
            return false;
        };
        if f.marked.is_none() {
            return false;
        }
        if let Some(ns) = self.find_char_namespace() {
            self.clear_namespace_in(f.doc, ns);
        }
        true
    }

    /// The occurrences a find highlights now, in `doc` (tests and
    /// frontends that draw them apart).
    pub fn find_char_highlights(&self, doc: DocumentId) -> Vec<std::ops::Range<usize>> {
        let (Some(ns), Some(d)) = (self.find_char_namespace(), self.documents.get(doc)) else {
            return Vec::new();
        };
        let mut out: Vec<_> = d
            .markers()
            .iter()
            .filter(|m| m.namespace == ns)
            .map(|m| m.start..m.end)
            .collect();
        out.sort_by_key(|r| r.start);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::keymap::parse_sequence;

    fn keys(s: &str) -> Option<(KeyEvent, KeyEvent)> {
        repeat_keys(&parse_sequence(s).unwrap())
    }

    #[test]
    fn a_letter_goes_on_finding_a_modified_one_does_not() {
        let pair = Some((
            KeyEvent::plain(KeyCode::Char('f')),
            KeyEvent::plain(KeyCode::Char('F')),
        ));
        assert_eq!(keys("f"), pair);
        assert_eq!(keys("F"), pair);
        let shifted = KeyEvent {
            code: KeyCode::Char('f'),
            modifiers: Modifiers::SHIFT,
        };
        assert_eq!(repeat_keys(&[shifted].into_iter().collect()), pair);
        assert_eq!(keys("g f"), pair, "the sequence's last key");
        assert_eq!(keys("A-f"), None);
        assert_eq!(keys("C-t"), None);
        assert_eq!(keys("]"), None);
        assert_eq!(keys("1"), None);
    }
}
