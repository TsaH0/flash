//! The jumplist (Stage 11b-1 T6), as Helix 25.07.1's `JumpList`
//! (`view.rs.txt:25-93`): one list per tile, kept on the view the tile
//! shows and moved with the tile when it shows another view.
//!
//! - A push drops the entries after the current one, skips a duplicate of
//!   the last entry, and drops the oldest past 30 entries.
//! - `C-o` at the list's end first pushes the current selection, and
//!   skips an entry equal to the current selection. `C-i` (and `tab`, which
//!   a terminal sends for it) goes forward.
//! - Pushes: `G` with a count, `g g`, `g e`, `C-s` and LSP jumps (`g d`).
//!   Searches do not push (Helix 25.07.1).
//!
//! Each entry keeps its ranges as markers in namespace `jumps`, which
//! collapse when their text is deleted, so an entry follows edits and
//! never points past the end. Dropping an entry removes its markers;
//! closing a document drops its entries.
//!
//! The tile also keeps the documents it showed before (Helix's
//! `View::docs_access_history`, for `g a`) and the last two it left after
//! editing them (`View::last_modified_docs`, for `g m`), recorded when it
//! moves to a view of another document.

use std::collections::VecDeque;

use smallvec::SmallVec;

use super::{DocumentId, Editor, Effects, Owner, ViewId};
use crate::marker::{MarkerId, MarkerSpec, OnDelete};
use crate::selection::{Range, Selection};

/// Helix's `JUMP_LIST_CAPACITY`.
pub(crate) const JUMP_CAPACITY: usize = 30;

/// The namespace of the jump entries' markers.
pub(crate) const JUMPS_NAMESPACE: &str = "jumps";

/// One entry: a document and a selection, as markers.
#[derive(Debug, Clone)]
pub(crate) struct Jump {
    doc: DocumentId,
    markers: SmallVec<[MarkerId; 1]>,
    backward: SmallVec<[bool; 1]>,
    primary: usize,
}

/// A tile's jumplist.
#[derive(Debug, Clone, Default)]
pub(crate) struct Jumps {
    list: VecDeque<Jump>,
    /// Where `C-o`/`C-i` move from; `list.len()` at the end.
    current: usize,
    /// The documents the tile showed before, the latest last.
    accessed: Vec<DocumentId>,
    /// The last two documents the tile left after they were edited, the
    /// latest first.
    modified: [Option<DocumentId>; 2],
}

impl Jumps {
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }
}

impl Editor {
    /// Saves `view`'s selection on its tile's jumplist (Helix's
    /// `push_jump`: the pending undo group is closed first).
    pub(crate) fn push_jump(&mut self, view: ViewId) {
        let Some((doc, selection)) = self.view_selection(view) else {
            return;
        };
        if let Some(d) = self.documents.get_mut(doc) {
            d.checkpoint();
        }
        let mut list = self.jumps.remove(view).unwrap_or_default();
        self.push_into(&mut list, doc, &selection);
        self.jumps.insert(view, list);
    }

    /// `C-o` (`forward: false`) or `C-i`: the entry `count` back or
    /// forward, shown in `view`'s tile with its selection.
    pub(crate) fn jump(&mut self, view: ViewId, forward: bool, count: usize) -> Effects {
        let Some((doc, selection)) = self.view_selection(view) else {
            return Effects::default();
        };
        let mut list = self.jumps.remove(view).unwrap_or_default();
        let target = if forward {
            match list.current.checked_add(count) {
                Some(next) if next < list.list.len() => {
                    list.current = next;
                    self.resolve(&list.list[next])
                }
                _ => None,
            }
        } else {
            self.back(&mut list, doc, &selection, count)
        };
        self.jumps.insert(view, list);
        match target {
            Some((doc, selection)) => self.go_to_jump(view, doc, selection),
            None => Effects::default(),
        }
    }

    /// Helix's `JumpList::backward`.
    fn back(
        &mut self,
        list: &mut Jumps,
        doc: DocumentId,
        selection: &Selection,
        count: usize,
    ) -> Option<(DocumentId, Selection)> {
        let mut current = list.current.checked_sub(count)?;
        if list.current == list.list.len() {
            let removed = self.push_into(list, doc, selection);
            current = current.saturating_sub(removed);
        }
        list.current = current;
        let jump = self.resolve(list.list.get(current)?)?;
        // Not to where the cursor already is.
        if jump.0 == doc && jump.1 == *selection {
            list.current = list.current.checked_sub(1)?;
            self.resolve(&list.list[list.current])
        } else {
            Some(jump)
        }
    }

    /// Helix's `push_impl`: returns how many entries left the front.
    fn push_into(&mut self, list: &mut Jumps, doc: DocumentId, selection: &Selection) -> usize {
        let after: Vec<Jump> = list
            .list
            .drain(list.current.min(list.list.len())..)
            .collect();
        for jump in after {
            self.drop_jump(jump);
        }
        let duplicate = list
            .list
            .back()
            .and_then(|last| self.resolve(last))
            .is_some_and(|(d, s)| d == doc && s == *selection);
        let mut removed = 0;
        if !duplicate {
            while list.list.len() >= JUMP_CAPACITY {
                if let Some(old) = list.list.pop_front() {
                    self.drop_jump(old);
                }
                removed += 1;
            }
            if let Some(jump) = self.new_jump(doc, selection) {
                list.list.push_back(jump);
            }
            list.current = list.list.len();
        }
        removed
    }

    /// An entry for `selection` in `doc`, as markers.
    fn new_jump(&mut self, doc: DocumentId, selection: &Selection) -> Option<Jump> {
        let ns = self.namespace(JUMPS_NAMESPACE)?;
        let specs = selection.ranges().iter().map(|r| MarkerSpec {
            on_delete: OnDelete::Collapse,
            ..MarkerSpec::new(r.start(), r.end(), ns, Owner::BUILTIN)
        });
        let markers = self.add_markers(doc, specs).ok()?;
        Some(Jump {
            doc,
            markers: markers.into_iter().collect(),
            backward: selection
                .ranges()
                .iter()
                .map(|r| r.head() < r.anchor())
                .collect(),
            primary: selection.primary_index(),
        })
    }

    /// The selection an entry stands for now (its markers as edited).
    fn resolve(&self, jump: &Jump) -> Option<(DocumentId, Selection)> {
        let d = self.documents.get(jump.doc)?;
        let mut ranges = Vec::with_capacity(jump.markers.len());
        for (&id, &backward) in jump.markers.iter().zip(&jump.backward) {
            let m = d.markers().get(id)?;
            ranges.push(if backward {
                Range::new(m.end, m.start)
            } else {
                Range::new(m.start, m.end)
            });
        }
        let selection = Selection::new(ranges, jump.primary).ok()?;
        Some((jump.doc, selection))
    }

    fn drop_jump(&mut self, jump: Jump) {
        if let Some(d) = self.documents.get_mut(jump.doc) {
            for id in jump.markers {
                d.remove_marker(id);
            }
        }
    }

    /// `view`'s tile's entries as they stand now, newest first (the jump
    /// picker, Stage 11c-2).
    pub(crate) fn jump_entries(&self, view: ViewId) -> Vec<(DocumentId, Selection, MarkerId)> {
        self.jumps
            .get(view)
            .map(|list| {
                list.list
                    .iter()
                    .rev()
                    .filter_map(|j| self.resolve(j).map(|(doc, sel)| (doc, sel, j.markers[0])))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Cursor byte for a jumplist preview, or None if the entry is gone.
    pub fn picker_jump_cursor(
        &self,
        view: ViewId,
        doc: DocumentId,
        marker: MarkerId,
    ) -> Option<usize> {
        let selection = self.resolve_picker_jump(view, doc, marker)?;
        self.range_cursor(view, self.document(doc)?.text(), *selection.primary())
    }

    pub(super) fn resolve_picker_jump(
        &self,
        view: ViewId,
        doc: DocumentId,
        marker: MarkerId,
    ) -> Option<Selection> {
        let jump = self
            .jumps
            .get(view)?
            .list
            .iter()
            .find(|j| j.doc == doc && j.markers.first() == Some(&marker))?;
        self.resolve(jump).map(|(_, selection)| selection)
    }

    /// Drops `view`'s list (the view closed).
    pub(crate) fn drop_jumps(&mut self, view: ViewId) {
        if let Some(list) = self.jumps.remove(view) {
            for jump in list.list {
                self.drop_jump(jump);
            }
        }
    }

    /// Drops every entry in `doc` (it closed; its markers went with it),
    /// keeping each list's place (Helix's `JumpList::remove`).
    pub(crate) fn forget_jumps_in(&mut self, doc: DocumentId) {
        self.modified_since_left.remove(doc);
        for (_, list) in self.jumps.iter_mut() {
            list.accessed.retain(|&d| d != doc);
            for m in &mut list.modified {
                if *m == Some(doc) {
                    *m = None;
                }
            }
            let before = list
                .list
                .iter()
                .take(list.current)
                .filter(|j| j.doc == doc)
                .count();
            list.list.retain(|j| j.doc != doc);
            list.current = (list.current - before).min(list.list.len());
        }
    }

    /// `g a`: takes the latest document `view`'s tile showed before, other
    /// than `view`'s own, that is still open and listed (Helix's
    /// `docs_access_history.pop()`); showing it records `view`'s.
    pub(crate) fn take_last_accessed(&mut self, view: ViewId) -> Option<DocumentId> {
        let current = self.views.get(view)?.doc;
        loop {
            let doc = self.jumps.get_mut(view)?.accessed.pop()?;
            if doc != current && self.documents.contains_key(doc) && !self.scratch_unlisted(doc)
            {
                return Some(doc);
            }
        }
    }

    /// `g m`: the latest document `view`'s tile left after editing it,
    /// other than `view`'s own (Helix's `last_modified_docs`).
    pub(crate) fn last_modified(&self, view: ViewId) -> Option<DocumentId> {
        let current = self.views.get(view)?.doc;
        self.jumps.get(view)?.modified.into_iter().flatten().find(|&d| {
            d != current && self.documents.contains_key(d) && !self.scratch_unlisted(d)
        })
    }

    /// The tile showing `from` now shows `to`: the list goes with it, and
    /// any list `to` had is dropped. Leaving `from`'s document for another
    /// records it as accessed, and as modified if it was edited since a
    /// tile last left it (Helix's `Editor::switch` with `Action::Replace`).
    pub(crate) fn move_jumps(&mut self, from: ViewId, to: ViewId) {
        let mut list = self.jumps.remove(from).unwrap_or_default();
        let left = self.views.get(from).map(|v| v.doc);
        let now = self.views.get(to).map(|v| v.doc);
        if let (Some(left), Some(now)) = (left, now)
            && left != now
        {
            list.accessed.retain(|&d| d != left);
            list.accessed.push(left);
            if self.modified_since_left.remove(left).is_some()
                && list.modified[0] != Some(left)
            {
                list.modified = [Some(left), list.modified[0]];
            }
        }
        if let Some(old) = self.jumps.insert(to, list) {
            for jump in old.list {
                self.drop_jump(jump);
            }
        }
    }

    /// Shows `doc` with `selection` in `view`'s tile: `view` itself if it
    /// shows `doc`, else a view of `doc` that is off screen, else a new
    /// one (the list moves to it).
    fn go_to_jump(&mut self, view: ViewId, doc: DocumentId, selection: Selection) -> Effects {
        let target = if self.views.get(view).is_some_and(|v| v.doc == doc) {
            Ok(view)
        } else {
            let on_screen: Vec<ViewId> = self.tiles.iter().map(|&(v, _)| v).collect();
            let reuse = self
                .views
                .iter()
                .find(|(id, v)| v.doc == doc && !on_screen.contains(id))
                .map(|(id, _)| id);
            match reuse {
                Some(v) => self.set_focus(v).map(|()| v),
                None => self.open_view(doc),
            }
        };
        let target = match target {
            Ok(v) => v,
            Err(e) => return self.notify(e),
        };
        match self.set_selection(target, selection) {
            Ok(()) => Effects {
                text: true,
                selection: true,
                scroll: true,
                ..Effects::default()
            },
            Err(e) => self.notify(e),
        }
    }

    /// `view`'s document and selection.
    fn view_selection(&self, view: ViewId) -> Option<(DocumentId, Selection)> {
        let doc = self.views.get(view)?.doc;
        let selection = self.documents.get(doc)?.selection(view)?.clone();
        Some((doc, selection))
    }

    #[cfg(test)]
    pub(crate) fn jump_count(&self, view: ViewId) -> usize {
        self.jumps.get(view).map_or(0, Jumps::len)
    }
}
