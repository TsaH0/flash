//! Inlays, folds and blocks through the editor (ADR-015): owner-checked
//! changes to a document's [`DisplayLayers`](crate::display::DisplayLayers),
//! the fold commands, and cleanup when an owner goes.

use std::ops::Range;

use super::builtin::{Body, on_view};
use super::owner::Owner;
use super::{DocumentId, Editor, Effects, ViewId};
use crate::display::{
    BlockId, BlockPlacement, DisplayError, DisplayKind, FoldId, InlayId, InlayKind, StyledLine,
    StyledText, fold_lines,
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

/// What a fold command acts on.
#[derive(Debug, Clone)]
enum FoldTarget {
    Fold {
        id: FoldId,
        collapsed: bool,
        owner: Owner,
    },
    /// A folding range no fold covers yet, with its collapsed text.
    Range(Range<usize>, Option<compact_str::CompactString>),
}

/// The placeholder for a folding range's collapsed `text`.
fn placeholder(text: Option<&str>) -> Option<StyledText> {
    text.map(|t| StyledText::new(&format!(" {t} "), None))
}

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

    /// `fold-toggle`, `fold-close`, `fold-open` at the cursor (ADR-021):
    /// over the cursor line, the innermost of the document's folds and of
    /// its folding ranges (a server's or a plugin's) that no fold covers
    /// line for line yet. Closing prefers one still open, so closing on a
    /// closed fold's line closes the fold around it; opening takes a
    /// closed fold. A folding range closed becomes a fold showing its
    /// collapsed text; opened again, that fold goes.
    fn fold_command(&mut self, view: ViewId, collapse: Option<bool>) -> Effects {
        let Some((v, d)) = self.view_document(view) else {
            return Effects::default();
        };
        let doc = v.doc();
        let Some(head) = self.selection(view).map(|s| s.primary().head()) else {
            return Effects::default();
        };
        let text = d.text();
        let Ok(line) = text.line_of_offset(head) else {
            return Effects::default();
        };
        let over = |range: &Range<usize>| {
            let (a, b) = fold_lines(text, range);
            (a <= line && line <= b && a < b).then_some((a, b))
        };
        // (lines, bytes, what): the folds over the line, then the ranges.
        let mut candidates: Vec<((usize, usize), usize, FoldTarget)> = Vec::new();
        let mut taken: Vec<(usize, usize)> = d
            .display()
            .folds()
            .iter()
            .map(|f| fold_lines(text, &f.range))
            .collect();
        for f in d.display().folds() {
            if let Some(lines) = over(&f.range) {
                let target = FoldTarget::Fold {
                    id: f.id,
                    collapsed: f.collapsed,
                    owner: f.owner,
                };
                candidates.push((lines, f.range.len(), target));
            }
        }
        for (_, r) in d.fold_ranges().iter() {
            let range = r.start..r.end;
            if let Some(lines) = over(&range)
                && !taken.contains(&lines)
            {
                taken.push(lines);
                let len = range.len();
                candidates.push((lines, len, FoldTarget::Range(range, r.text.clone())));
            }
        }
        let wanted = |t: &FoldTarget| match (collapse, t) {
            (Some(true), FoldTarget::Fold { collapsed, .. }) => !collapsed,
            (Some(false), FoldTarget::Fold { collapsed, .. }) => *collapsed,
            (Some(false), FoldTarget::Range(..)) => false,
            _ => true,
        };
        let innermost = |c: &&((usize, usize), usize, FoldTarget)| (c.0.1 - c.0.0, c.1);
        let target = candidates
            .iter()
            .filter(|c| wanted(&c.2))
            .min_by_key(innermost)
            .or_else(|| {
                // Nothing to change: the innermost fold, as it is.
                candidates
                    .iter()
                    .filter(|c| matches!(c.2, FoldTarget::Fold { .. }))
                    .min_by_key(innermost)
            })
            .map(|c| c.2.clone());
        match target {
            None => self.notify("no fold here"),
            Some(FoldTarget::Fold {
                id,
                collapsed,
                owner,
            }) => {
                let to = collapse.unwrap_or(!collapsed);
                if !to && Some(owner) == self.fold_ranges_owner {
                    self.remove_fold(doc, id);
                } else {
                    self.set_fold_collapsed(doc, id, to);
                }
                redraw()
            }
            Some(FoldTarget::Range(range, text)) => {
                let owner = self.fold_ranges_owner();
                let _ = self.add_fold(doc, owner, range, placeholder(text.as_deref()), true);
                redraw()
            }
        }
    }

    /// `fold-close-all` / `fold-open-all` in `view`'s document: every
    /// fold, and closing, every folding range no fold covers yet; opening
    /// removes the folds made from folding ranges.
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
        let ranges_owner = self.fold_ranges_owner;
        if !collapsed {
            if let Some(owner) = ranges_owner {
                self.clear_display(Some(doc), owner, DisplayKind::Folds);
            }
            return redraw();
        }
        let Some(d) = self.document(doc) else {
            return redraw();
        };
        let text = d.text();
        let mut taken: Vec<(usize, usize)> = d
            .display()
            .folds()
            .iter()
            .map(|f| fold_lines(text, &f.range))
            .collect();
        let mut new: Vec<(Range<usize>, Option<StyledText>, bool)> = Vec::new();
        for (_, r) in d.fold_ranges().iter() {
            let lines = fold_lines(text, &(r.start..r.end));
            if lines.0 < lines.1 && !taken.contains(&lines) {
                taken.push(lines);
                new.push((r.start..r.end, placeholder(r.text.as_deref()), true));
            }
        }
        if !new.is_empty() {
            let owner = self.fold_ranges_owner();
            if let Some(d) = self.documents.get_mut(doc) {
                let (layers, text) = d.display_mut();
                let _ = layers.add_folds(text, owner, new);
            }
            self.cursors_out_of_folds(doc);
        }
        redraw()
    }

    /// `fold-toggle-all`: opens every fold if one is collapsed, else
    /// collapses them all (with the buffer's folding ranges).
    fn fold_toggle_all(&mut self, view: ViewId) -> Effects {
        let any = self
            .view(view)
            .and_then(|v| self.document(v.doc()))
            .is_some_and(|d| d.display().folds().iter().any(|f| f.collapsed));
        self.fold_all(view, !any)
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
        "fold-toggle-all",
        "Open every fold if one is collapsed, else collapse them all.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.fold_toggle_all(v)),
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
