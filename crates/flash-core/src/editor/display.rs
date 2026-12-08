//! Inlays, folds and blocks through the editor (ADR-015): owner-checked
//! changes to a document's [`DisplayLayers`](crate::display::DisplayLayers),
//! the fold commands, and cleanup when an owner goes.

use std::ops::Range;

use super::builtin::{Body, on_view};
use super::owner::Owner;
use super::{DocumentId, Editor, Effects, ViewId};
use crate::display::{
    BlockId, BlockPlacement, DisplayError, DisplayKind, FoldId, InlayId, InlayKind, StyledLine,
    StyledText,
};
use crate::{Range as SelRange, Selection};

/// Why a display change was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayApiError {
    NoSuchDocument(DocumentId),
    /// The owner was removed.
    Retired(Owner),
    Display(DisplayError),
}

impl std::fmt::Display for DisplayApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DisplayApiError::NoSuchDocument(d) => write!(f, "no document {d:?}"),
            DisplayApiError::Retired(o) => write!(f, "owner {} was removed", o.get()),
            DisplayApiError::Display(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for DisplayApiError {}

/// What a display change asks the frontend to redraw.
fn redraw() -> Effects {
    Effects {
        markers: true,
        scroll: true,
        ..Effects::default()
    }
}

impl Editor {
    fn display_doc(
        &mut self,
        doc: DocumentId,
        owner: Owner,
    ) -> Result<&mut crate::Document, DisplayApiError> {
        self.owners
            .check(owner)
            .map_err(|_| DisplayApiError::Retired(owner))?;
        self.documents
            .get_mut(doc)
            .ok_or(DisplayApiError::NoSuchDocument(doc))
    }

    /// Replaces `owner`'s inlays in `doc` with `inlays` (`(offset, kind,
    /// text)`): all, or none if any offset is invalid.
    pub fn set_inlays(
        &mut self,
        doc: DocumentId,
        owner: Owner,
        inlays: Vec<(usize, InlayKind, StyledText)>,
    ) -> Result<Vec<InlayId>, DisplayApiError> {
        let d = self.display_doc(doc, owner)?;
        let (layers, text) = d.display_mut();
        layers
            .set_inlays(text, owner, inlays)
            .map_err(DisplayApiError::Display)
    }

    /// Adds a fold over `range` of `doc`.
    pub fn add_fold(
        &mut self,
        doc: DocumentId,
        owner: Owner,
        range: Range<usize>,
        placeholder: Option<StyledText>,
        collapsed: bool,
    ) -> Result<FoldId, DisplayApiError> {
        let d = self.display_doc(doc, owner)?;
        let (layers, text) = d.display_mut();
        let id = layers
            .add_fold(text, owner, range.clone(), placeholder, collapsed)
            .map_err(DisplayApiError::Display)?;
        if collapsed {
            self.cursors_out_of_folds(doc);
        }
        Ok(id)
    }

    pub fn remove_fold(&mut self, doc: DocumentId, id: FoldId) -> bool {
        self.documents.get_mut(doc).is_some_and(|d| {
            let (layers, text) = d.display_mut();
            layers.remove_fold(text, id)
        })
    }

    /// Collapses or opens fold `id`; whether it exists.
    pub fn set_fold_collapsed(&mut self, doc: DocumentId, id: FoldId, collapsed: bool) -> bool {
        let found = self.documents.get_mut(doc).is_some_and(|d| {
            let (layers, text) = d.display_mut();
            layers.set_collapsed(text, id, collapsed)
        });
        if found && collapsed {
            self.cursors_out_of_folds(doc);
        }
        found
    }

    /// Adds a block of `lines` above or below the line holding `offset`.
    pub fn add_block(
        &mut self,
        doc: DocumentId,
        owner: Owner,
        offset: usize,
        placement: BlockPlacement,
        lines: Vec<StyledLine>,
    ) -> Result<BlockId, DisplayApiError> {
        let d = self.display_doc(doc, owner)?;
        let (layers, text) = d.display_mut();
        layers
            .add_block(text, owner, offset, placement, lines)
            .map_err(DisplayApiError::Display)
    }

    pub fn remove_block(&mut self, doc: DocumentId, id: BlockId) -> bool {
        self.documents.get_mut(doc).is_some_and(|d| {
            let (layers, text) = d.display_mut();
            layers.remove_block(text, id)
        })
    }

    /// Removes `owner`'s inlays, folds or blocks from `doc` (every
    /// document if `None`). How many.
    pub fn clear_display(
        &mut self,
        doc: Option<DocumentId>,
        owner: Owner,
        what: DisplayKind,
    ) -> usize {
        let mut removed = 0;
        for (id, d) in self.documents.iter_mut() {
            if doc.is_some_and(|doc| doc != id) {
                continue;
            }
            let (layers, text) = d.display_mut();
            removed += layers.clear_owner(text, owner, what);
        }
        removed
    }

    /// Everything `owner` contributed to any document's display.
    pub(crate) fn remove_display_of(&mut self, owner: Owner) {
        for (_, d) in self.documents.iter_mut() {
            if !d.display().is_empty() {
                let (layers, text) = d.display_mut();
                layers.remove_owner(text, owner);
            }
        }
    }

    /// Virtual text from a plugin: `text` in scope `scope` (registered as
    /// the plugin's, as marker scopes are), else plain `ui.virtual-text`.
    pub fn plugin_styled(
        &mut self,
        text: &str,
        scope: Option<&str>,
    ) -> Result<StyledText, &'static str> {
        let scope = match scope {
            Some(name) => Some(self.plugin_scope(name)?),
            None => None,
        };
        Ok(StyledText::new(text, scope))
    }

    /// Collapses or opens the innermost fold over the line holding
    /// `offset` in `doc`: `Some(collapsed)` after, `None` if there is none.
    pub fn toggle_fold_at(&mut self, doc: DocumentId, offset: usize) -> Option<bool> {
        let d = self.documents.get(doc)?;
        let line = d.text().line_of_offset(offset).ok()?;
        let id = d.display().fold_at_line(d.text(), line)?;
        let to = !d.display().fold(id)?.collapsed;
        self.set_fold_collapsed(doc, id, to);
        Some(to)
    }

    /// Removes fold `id` from `doc` if `owner` added it.
    pub fn remove_fold_of(&mut self, doc: DocumentId, owner: Owner, id: FoldId) -> bool {
        let owns = self
            .documents
            .get(doc)
            .and_then(|d| d.display().fold(id))
            .is_some_and(|f| f.owner == owner);
        owns && self.remove_fold(doc, id)
    }

    /// Removes block `id` from `doc` if `owner` added it.
    pub fn remove_block_of(&mut self, doc: DocumentId, owner: Owner, id: BlockId) -> bool {
        let owns = self
            .documents
            .get(doc)
            .and_then(|d| d.display().block(id))
            .is_some_and(|b| b.owner == owner);
        owns && self.remove_block(doc, id)
    }

    /// Moves every view's cursors off lines a collapse hid: each range
    /// on a hidden line becomes a cursor at the start of the fold's first
    /// line (the shown line before the run).
    fn cursors_out_of_folds(&mut self, doc: DocumentId) {
        let Some(d) = self.documents.get(doc) else {
            return;
        };
        let lines = std::sync::Arc::clone(d.display().lines());
        if lines.hidden().is_empty() {
            return;
        }
        let text = d.text().clone();
        let views: Vec<ViewId> = d.views().collect();
        for view in views {
            let Some(sel) = self.selection(view).cloned() else {
                continue;
            };
            let mut moved = false;
            let ranges: Vec<SelRange> = sel
                .ranges()
                .iter()
                .map(|r| {
                    let line = text.line_of_offset(r.head()).unwrap_or(0);
                    if !lines.is_hidden(line) {
                        return *r;
                    }
                    moved = true;
                    let shown = lines.shown_at_or_before(line);
                    SelRange::point(text.line_start(shown).unwrap_or(0))
                })
                .collect();
            if moved && let Ok(next) = Selection::new(ranges, sel.primary_index()) {
                let _ = self.set_selection(view, next);
            }
        }
    }

    /// The innermost fold over the cursor line of `view`, if any.
    fn fold_at_cursor(&self, view: ViewId) -> Option<(DocumentId, FoldId)> {
        let (v, d) = self.view_document(view)?;
        let head = self.selection(view)?.primary().head();
        let line = d.text().line_of_offset(head).ok()?;
        let id = d.display().fold_at_line(d.text(), line)?;
        Some((v.doc(), id))
    }

    /// `fold-toggle`, `fold-close`, `fold-open` at the cursor.
    fn fold_command(&mut self, view: ViewId, collapse: Option<bool>) -> Effects {
        let Some((doc, id)) = self.fold_at_cursor(view) else {
            return self.notify("no fold here");
        };
        let collapsed = self
            .document(doc)
            .and_then(|d| d.display().fold(id))
            .is_some_and(|f| f.collapsed);
        let to = collapse.unwrap_or(!collapsed);
        self.set_fold_collapsed(doc, id, to);
        redraw()
    }

    /// `fold-close-all` / `fold-open-all` in `view`'s document.
    fn fold_all(&mut self, view: ViewId, collapsed: bool) -> Effects {
        let Some(doc) = self.view(view).map(|v| v.doc()) else {
            return Effects::default();
        };
        let ids: Vec<FoldId> = self
            .document(doc)
            .map(|d| d.display().folds().iter().map(|f| f.id).collect())
            .unwrap_or_default();
        for id in ids {
            self.set_fold_collapsed(doc, id, collapsed);
        }
        redraw()
    }

    /// `fold-selection`: a collapsed fold over the lines of each
    /// selection range spanning several lines (owned by the built-ins:
    /// `fold-remove` or `fold-clear` takes it away).
    fn fold_selection(&mut self, view: ViewId) -> Effects {
        let Some((v, d)) = self.view_document(view) else {
            return Effects::default();
        };
        let doc = v.doc();
        let text = d.text();
        let Some(sel) = self.selection(view) else {
            return Effects::default();
        };
        let ranges: Vec<Range<usize>> = sel
            .ranges()
            .iter()
            .filter_map(|r| {
                let a = text.line_of_offset(r.start()).ok()?;
                let b = text
                    .line_of_offset(r.end().saturating_sub(1).max(r.start()))
                    .ok()?;
                (a < b)
                    .then(|| text.line_start(a).ok().zip(text.line_range(b).ok()))?
                    .map(|(s, e)| s..e.end)
            })
            .collect();
        if ranges.is_empty() {
            return self.notify("select lines to fold");
        }
        for range in ranges {
            let _ = self.add_fold(doc, Owner::BUILTIN, range, None, true);
        }
        redraw()
    }

    /// `fold-remove`: removes the innermost fold at the cursor.
    fn fold_remove_at(&mut self, view: ViewId) -> Effects {
        match self.fold_at_cursor(view) {
            Some((doc, id)) => {
                self.remove_fold(doc, id);
                redraw()
            }
            None => self.notify("no fold here"),
        }
    }
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "fold-toggle",
        "Collapse or open the innermost fold over the cursor line.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.fold_command(v, None)),
    ),
    (
        "fold-close",
        "Collapse the innermost fold over the cursor line.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.fold_command(v, Some(true))),
    ),
    (
        "fold-open",
        "Open the innermost fold over the cursor line.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.fold_command(v, Some(false))),
    ),
    (
        "fold-close-all",
        "Collapse every fold of the buffer.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.fold_all(v, true)),
    ),
    (
        "fold-open-all",
        "Open every fold of the buffer.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.fold_all(v, false)),
    ),
    (
        "fold-selection",
        "Fold the lines of each multi-line selection.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.fold_selection(v)),
    ),
    (
        "fold-remove",
        "Remove the innermost fold over the cursor line.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.fold_remove_at(v)),
    ),
];
