//! Panels (Stage 13a-1, design §5): groups of panes a plugin shows, laid
//! out in Rust. A *float* is one rounded frame over the tiles, its panes
//! side by side between hairlines, its title and header in the top
//! border and its footer in the bottom one; under `collapse_below`
//! columns only its primary pane shows. A *dock* takes rows (a bottom
//! dock) or columns (a left or right one) from the tiles, a title row on
//! top and a border column facing the tiles (a side dock).
//!
//! The layout functions are pure: rectangles from an area and a spec, so
//! a resize is laid out with no Luau call, and every plugin's panels
//! share one engine (owner: "keep column ratios … parameterized").
//! Each pane is an ordinary view of a document; panel views are never in
//! the tile tree.

use super::owner::Owner;
use super::slots::SlotKey;
use super::tiles::Rect;
use super::{DocumentId, Editor, EditorError, EditorEvent, ViewId};
use crate::ui::{UiLayout, UiSurface};

/// Panes in one panel, at most: each needs a column and a hairline, and
/// a plugin's call is bounded (12c rule).
pub const MAX_PANES: usize = 16;

/// A width or height: cells, or a percentage of what there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Cells(u16),
    Percent(u8),
}

impl Size {
    fn of(self, total: u16) -> u16 {
        match self {
            Size::Cells(c) => c.min(total),
            Size::Percent(p) => (u32::from(total) * u32::from(p.min(100)) / 100) as u16,
        }
    }
}

/// Which edge a dock takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockSide {
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelKind {
    /// Over the tiles; only the primary pane shows when the text area is
    /// narrower than `collapse_below` columns.
    Float {
        collapse_below: u16,
    },
    Dock {
        side: DockSide,
        size: Size,
    },
}

/// One pane: a document, and its width (`None`: a share of the rest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneSpec {
    pub doc: DocumentId,
    pub width: Option<Size>,
    /// The pane that stays when a float collapses (else the first).
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelSpec {
    pub kind: PanelKind,
    pub title: String,
    /// After the title in the top border (a path, a counter).
    pub header: String,
    /// In a float's bottom border (key hints).
    pub footer: String,
    pub panes: Vec<PaneSpec>,
}

/// A float's frame, each pane's rectangle (`None`: collapsed), and the
/// hairlines' columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatLayout {
    pub frame: Rect,
    pub panes: Vec<Option<Rect>>,
    pub hairlines: Vec<u16>,
}

/// A dock's whole area (its title row and border included), its panes,
/// and the hairlines' columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockLayout {
    pub area: Rect,
    pub panes: Vec<Rect>,
    pub hairlines: Vec<u16>,
}

/// Each pane's `(x, width)`, and the hairlines' columns.
type Split = (Vec<(u16, u16)>, Vec<u16>);

/// Splits `width` columns starting at `x` among `widths`, with a hairline
/// column between neighbours: the sized ones first (in order, each at
/// least one column and leaving one per pane still to place), the rest
/// shared by the unsized ones, the remainder to the first of them (to
/// the last pane if all are sized). `None` if fewer columns than panes.
fn split(x: u16, width: u16, widths: &[Option<Size>]) -> Option<Split> {
    let n = widths.len() as u16;
    let avail = width.checked_sub(n.checked_sub(1)?)?;
    if avail < n {
        return None;
    }
    let mut sizes: Vec<u16> = vec![0; widths.len()];
    let mut left = avail;
    let mut to_place = n;
    for (i, w) in widths.iter().enumerate() {
        if let Some(w) = w {
            to_place -= 1;
            let s = w.of(avail).clamp(1, left - to_place);
            sizes[i] = s;
            left -= s;
        }
    }
    let shared: Vec<usize> = (0..widths.len()).filter(|&i| widths[i].is_none()).collect();
    if shared.is_empty() {
        *sizes.last_mut()? += left;
    } else {
        let share = left / shared.len() as u16;
        let extra = left % shared.len() as u16;
        for (k, &i) in shared.iter().enumerate() {
            sizes[i] = share + u16::from((k as u16) < extra);
        }
    }
    let mut spans = Vec::with_capacity(sizes.len());
    let mut hairlines = Vec::new();
    let mut at = x;
    for (i, &s) in sizes.iter().enumerate() {
        if i > 0 {
            hairlines.push(at);
            at += 1;
        }
        spans.push((at, s));
        at += s;
    }
    Some((spans, hairlines))
}

/// A float in `area` (the text area): the frame is the area less two
/// columns on each side and one row above and below, as the owner's
/// `explorer.lua`; `None` when that leaves less than 3×3, or a pane
/// cannot get a column.
pub fn layout_float(area: Rect, spec: &PanelSpec) -> Option<FloatLayout> {
    let PanelKind::Float { collapse_below } = spec.kind else {
        return None;
    };
    let frame = Rect {
        x: area.x + 2,
        y: area.y + 1,
        width: area.width.checked_sub(4)?,
        height: area.height.checked_sub(2)?,
    };
    if frame.width < 3 || frame.height < 3 || spec.panes.is_empty() {
        return None;
    }
    let (x, y, w, h) = (frame.x + 1, frame.y + 1, frame.width - 2, frame.height - 2);
    let primary = spec.panes.iter().position(|p| p.primary).unwrap_or(0);
    let collapsed = area.width < collapse_below || spec.panes.len() == 1;
    let split_up = (!collapsed)
        .then(|| {
            split(
                x,
                w,
                &spec.panes.iter().map(|p| p.width).collect::<Vec<_>>(),
            )
        })
        .flatten();
    let (panes, hairlines) = match split_up {
        Some((spans, hairlines)) => (
            spans
                .into_iter()
                .map(|(px, pw)| {
                    Some(Rect {
                        x: px,
                        y,
                        width: pw,
                        height: h,
                    })
                })
                .collect(),
            hairlines,
        ),
        None => (
            (0..spec.panes.len())
                .map(|i| {
                    (i == primary).then_some(Rect {
                        x,
                        y,
                        width: w,
                        height: h,
                    })
                })
                .collect(),
            Vec::new(),
        ),
    };
    Some(FloatLayout {
        frame,
        panes,
        hairlines,
    })
}

/// Docks carved from `area` in order (each from what the ones before
/// left), and what is left for the tiles. A dock that cannot fit (its
/// panes a column each, a row below its title, and a row and a column
/// left for the tiles) gets no area and no panes.
pub fn layout_docks(area: Rect, docks: &[&PanelSpec]) -> (Rect, Vec<DockLayout>) {
    let mut rest = area;
    let mut out = Vec::with_capacity(docks.len());
    for spec in docks {
        let PanelKind::Dock { side, size } = spec.kind else {
            out.push(DockLayout {
                area: Rect::default(),
                panes: Vec::new(),
                hairlines: Vec::new(),
            });
            continue;
        };
        let widths: Vec<Option<Size>> = spec.panes.iter().map(|p| p.width).collect();
        let placed = match side {
            DockSide::Bottom => {
                let rows = size.of(rest.height).min(rest.height.saturating_sub(1));
                (rows >= 2)
                    .then(|| {
                        let dock = Rect {
                            y: rest.y + rest.height - rows,
                            height: rows,
                            ..rest
                        };
                        split(dock.x, dock.width, &widths).map(|(spans, hairlines)| {
                            let tiles = Rect {
                                height: rest.height - rows,
                                ..rest
                            };
                            (dock, tiles, spans, hairlines, dock.y + 1, rows - 1)
                        })
                    })
                    .flatten()
            }
            DockSide::Left | DockSide::Right => {
                let cols = size.of(rest.width).min(rest.width.saturating_sub(2));
                (cols >= 1 && rest.height >= 2)
                    .then(|| {
                        let (dock, tiles, inner_x) = if side == DockSide::Left {
                            (
                                Rect {
                                    width: cols + 1,
                                    ..rest
                                },
                                Rect {
                                    x: rest.x + cols + 1,
                                    width: rest.width - cols - 1,
                                    ..rest
                                },
                                rest.x,
                            )
                        } else {
                            let x = rest.x + rest.width - cols - 1;
                            (
                                Rect {
                                    x,
                                    width: cols + 1,
                                    ..rest
                                },
                                Rect {
                                    width: rest.width - cols - 1,
                                    ..rest
                                },
                                x + 1,
                            )
                        };
                        split(inner_x, cols, &widths).map(|(spans, hairlines)| {
                            (dock, tiles, spans, hairlines, rest.y + 1, rest.height - 1)
                        })
                    })
                    .flatten()
            }
        };
        match placed {
            Some((dock, tiles, spans, hairlines, y, height)) => {
                rest = tiles;
                out.push(DockLayout {
                    area: dock,
                    panes: spans
                        .into_iter()
                        .map(|(x, width)| Rect {
                            x,
                            y,
                            width,
                            height,
                        })
                        .collect(),
                    hairlines,
                });
            }
            None => out.push(DockLayout {
                area: Rect::default(),
                panes: Vec::new(),
                hairlines: Vec::new(),
            }),
        }
    }
    (rest, out)
}

/// A panel's ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PanelId(pub(crate) SlotKey);

impl PanelId {
    /// A number naming the panel while it is open, for a frontend's
    /// own tables (a session's surfaces, ADR-022).
    pub fn to_u64(self) -> u64 {
        u64::from(self.0.generation) << 32 | u64::from(self.0.index)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PanelEntry {
    pub(crate) owner: Owner,
    pub(crate) spec: PanelSpec,
    /// One view per pane, in order.
    pub(crate) views: Vec<ViewId>,
    /// Focused before the panel took the focus.
    pub(crate) prev_focus: Option<ViewId>,
    /// From the last layout: the frame (a float's, or a dock's area),
    /// each pane's rectangle, the hairlines.
    pub(crate) frame: Option<Rect>,
    pub(crate) rects: Vec<Option<Rect>>,
    pub(crate) hairlines: Vec<u16>,
    /// A declarative surface's tree (ADR-020): then `views` is empty and
    /// the spec's one pane is the content's rectangle.
    pub(crate) surface: Option<Box<UiSurface>>,
    /// The session client a float belongs to (ADR-022): only it draws
    /// the float. `None`: every client's.
    pub(crate) client: Option<super::ClientId>,
}

/// What the renderer draws of a panel.
#[derive(Debug, Clone, Copy)]
pub struct PanelShown<'a> {
    pub id: PanelId,
    pub kind: PanelKind,
    /// `None`: nothing fits on this screen.
    pub frame: Option<Rect>,
    pub panes: &'a [(ViewId, Option<Rect>)],
    pub hairlines: &'a [u16],
    pub title: &'a str,
    pub header: &'a str,
    pub footer: &'a str,
    /// One of its panes has the focus (a surface: it takes the keys).
    pub focused: bool,
    /// A declarative surface's layout in its content rectangle (ADR-020),
    /// if it fits on this screen.
    pub surface: Option<&'a UiLayout>,
}

impl Editor {
    /// Shows `spec` for `owner`: a view per pane, laid out now and on
    /// every resize; focuses pane `focus` if given, remembering what had
    /// the focus.
    pub fn open_panel(
        &mut self,
        owner: Owner,
        spec: PanelSpec,
        focus: Option<usize>,
    ) -> Result<PanelId, EditorError> {
        self.owners
            .check(owner)
            .map_err(|_| EditorError::Panel("its owner was removed"))?;
        if spec.panes.is_empty() {
            return Err(EditorError::Panel("a panel needs a pane"));
        }
        if spec.panes.len() > MAX_PANES {
            return Err(EditorError::Panel("a panel has at most 16 panes"));
        }
        if focus.is_some_and(|i| i >= spec.panes.len()) {
            return Err(EditorError::Panel("no such pane to focus"));
        }
        let mut views = Vec::with_capacity(spec.panes.len());
        for pane in &spec.panes {
            match self.new_view(pane.doc) {
                Ok(v) => views.push(v),
                Err(e) => {
                    for v in views {
                        let _ = self.close_view(v);
                    }
                    return Err(e);
                }
            }
        }
        for &view in &views {
            self.emit(EditorEvent::ViewOpened { view });
        }
        let client = self.panel_client(spec.kind);
        let id = PanelId(
            self.panels
                .insert(PanelEntry {
                    owner,
                    spec,
                    views: views.clone(),
                    prev_focus: None,
                    frame: None,
                    rects: Vec::new(),
                    hairlines: Vec::new(),
                    surface: None,
                    client,
                })
                .ok_or(EditorError::Panel("too many panels"))?,
        );
        self.panel_order.push(id);
        self.relayout();
        if let Some(i) = focus {
            self.focus_panel(owner, id, i)?;
        }
        Ok(id)
    }

    /// Focuses pane `i` of `owner`'s panel `id`.
    pub fn focus_panel(&mut self, owner: Owner, id: PanelId, i: usize) -> Result<(), EditorError> {
        let focus = self.focus;
        let entry = self
            .panels
            .get(id.0)
            .filter(|e| e.owner == owner)
            .ok_or(EditorError::Panel("no such panel of this owner"))?;
        let view = *entry
            .views
            .get(i)
            .ok_or(EditorError::Panel("no such pane"))?;
        if focus != Some(view) {
            // `focus_to` records where the focus was.
            self.focus_to(Some(view));
        }
        Ok(())
    }

    /// The panel `view` is a pane of.
    fn panel_of(&self, view: ViewId) -> Option<&PanelEntry> {
        self.panels
            .iter()
            .map(|(_, e)| e)
            .find(|e| e.views.contains(&view))
    }

    /// The tile the focus belongs to: the focused view if it is a tile;
    /// if a panel's pane has it, the tile that panel took it from
    /// (through panels that took it from panels).
    pub(super) fn tile_focus(&self) -> Option<ViewId> {
        let mut at = self.focus?;
        for _ in 0..=self.panel_order.len() {
            if self.tiling.contains(at) {
                return Some(at);
            }
            at = self.panel_of(at)?.prev_focus?;
        }
        None
    }

    /// Part of `focus_to`: a panel that takes the focus from outside it
    /// remembers where it was.
    pub(super) fn note_panel_focus(&mut self, from: Option<ViewId>, to: Option<ViewId>) {
        let Some(to) = to else {
            return;
        };
        if let Some(e) = self.panels.values_mut().find(|e| e.views.contains(&to))
            && !from.is_some_and(|f| e.views.contains(&f))
        {
            e.prev_focus = from;
        }
    }

    /// Part of `refocus`: where the focus goes when `gone`, a pane, closed:
    /// where its panel took it from, if that view is still open.
    pub(super) fn focus_after_pane(&self, gone: ViewId) -> Option<ViewId> {
        self.panel_of(gone)?
            .prev_focus
            .filter(|&v| v != gone && self.views.contains_key(v))
    }

    /// Closes `owner`'s panel `id` and its panes' views; the focus goes
    /// back to what had it before the panel took it.
    pub fn close_panel(&mut self, owner: Owner, id: PanelId) -> Result<(), EditorError> {
        if self.panels.get(id.0).is_none_or(|e| e.owner != owner) {
            return Err(EditorError::Panel("no such panel of this owner"));
        }
        self.drop_panel(id);
        Ok(())
    }

    pub(super) fn drop_panel(&mut self, id: PanelId) {
        let Some(entry) = self.panels.remove(id.0) else {
            return;
        };
        self.panel_order.retain(|&p| p != id);
        self.forget_surface(id);
        if self.focus.is_some_and(|f| entry.views.contains(&f)) {
            // Another panel's pane, if that panel is still open.
            let back = entry
                .prev_focus
                .filter(|&v| self.views.contains_key(v) && !entry.views.contains(&v));
            match back {
                Some(v) => self.focus_to(Some(v)),
                None => self.focus_to(self.tiling.leaves().first().copied()),
            }
        }
        for view in entry.views {
            if self.views.contains_key(view) {
                let _ = self.close_view(view);
            }
        }
        self.relayout();
    }

    /// Sets the title, header or footer of `owner`'s panel `id` (each if
    /// given).
    pub fn set_panel_text(
        &mut self,
        owner: Owner,
        id: PanelId,
        title: Option<String>,
        header: Option<String>,
        footer: Option<String>,
    ) -> Result<(), EditorError> {
        let entry = self
            .panels
            .get_mut(id.0)
            .filter(|e| e.owner == owner)
            .ok_or(EditorError::Panel("no such panel of this owner"))?;
        if let Some(t) = title {
            entry.spec.title = t;
        }
        if let Some(h) = header {
            entry.spec.header = h;
        }
        if let Some(f) = footer {
            entry.spec.footer = f;
        }
        Ok(())
    }

    /// Resizes `owner`'s dock `id` to `size` and lays it out again (Stage
    /// 13c: which-key grows and shrinks without closing its pane, which
    /// would drop the key sequence it shows). A float has no size.
    pub fn set_panel_size(
        &mut self,
        owner: Owner,
        id: PanelId,
        size: super::Size,
    ) -> Result<(), EditorError> {
        let entry = self
            .panels
            .get_mut(id.0)
            .filter(|e| e.owner == owner)
            .ok_or(EditorError::Panel("no such panel of this owner"))?;
        match &mut entry.spec.kind {
            PanelKind::Dock { size: s, .. } => *s = size,
            PanelKind::Float { .. } => return Err(EditorError::Panel("a float has no size")),
        }
        self.relayout();
        Ok(())
    }

    /// The views of panel `id`'s panes, in order (empty if it is gone).
    pub fn panel_views(&self, id: PanelId) -> &[ViewId] {
        self.panels.get(id.0).map_or(&[], |e| &e.views)
    }

    /// Whether `view` is a pane of a panel.
    pub fn is_panel_view(&self, view: ViewId) -> bool {
        self.panels.iter().any(|(_, e)| e.views.contains(&view))
    }

    /// The panels, docks first then floats in the order they opened, for
    /// the renderer.
    pub fn panels(&self) -> impl Iterator<Item = PanelShown<'_>> {
        let docks = self.panel_order.iter().filter(|id| {
            self.panels
                .get(id.0)
                .is_some_and(|e| matches!(e.spec.kind, PanelKind::Dock { .. }))
        });
        let floats = self.panel_order.iter().filter(|id| {
            self.panels
                .get(id.0)
                .is_some_and(|e| matches!(e.spec.kind, PanelKind::Float { .. }))
        });
        docks.chain(floats).filter_map(|id| {
            let e = self.panels.get(id.0)?;
            let shown = self.panel_shown.get(id)?;
            let surface = match (&e.surface, e.rects.first()) {
                (Some(s), Some(Some(rect))) => s.cached(*rect),
                _ => None,
            };
            let focused = match surface {
                Some(_) => self.focused_surface == Some(*id),
                None => self.focus.is_some_and(|f| e.views.contains(&f)),
            };
            Some(PanelShown {
                id: *id,
                kind: e.spec.kind,
                frame: e.frame,
                panes: shown,
                hairlines: &e.hairlines,
                title: &e.spec.title,
                header: &e.spec.header,
                footer: &e.spec.footer,
                focused,
                surface,
            })
        })
    }

    /// Part of `remove_owner`: `owner`'s panels close.
    pub(super) fn close_panels_of(&mut self, owner: Owner) {
        let theirs: Vec<PanelId> = self
            .panel_order
            .iter()
            .copied()
            .filter(|id| self.panels.get(id.0).is_some_and(|e| e.owner == owner))
            .collect();
        for id in theirs {
            self.drop_panel(id);
        }
    }

    /// Part of `relayout`: drops closed panes (and panels with none
    /// left), carves the docks from `area`, lays out the floats over it,
    /// sizes the pane views, and returns the tiles' area.
    pub(super) fn layout_panels(&mut self, area: Rect) -> Rect {
        let views = &self.views;
        let mut empty = Vec::new();
        for (key, e) in self.panels.iter_mut_keys() {
            e.views.retain(|v| views.contains_key(*v));
            if e.surface.is_none() && e.views.len() != e.spec.panes.len() {
                // A pane's view closed: the panel goes (its other panes
                // with it).
                empty.push(PanelId(key));
            }
        }
        for id in empty {
            self.drop_panel(id);
        }
        let docks: Vec<PanelId> = self
            .panel_order
            .iter()
            .copied()
            .filter(|id| {
                self.panels
                    .get(id.0)
                    .is_some_and(|e| matches!(e.spec.kind, PanelKind::Dock { .. }))
            })
            .collect();
        let specs: Vec<&PanelSpec> = docks
            .iter()
            .filter_map(|id| self.panels.get(id.0).map(|e| &e.spec))
            .collect();
        let (tiles, laid) = layout_docks(area, &specs);
        let mut shown = rustc_hash::FxHashMap::default();
        for (id, l) in docks.iter().zip(laid) {
            if let Some(e) = self.panels.get_mut(id.0) {
                let fits = !l.panes.is_empty();
                e.frame = fits.then_some(l.area);
                e.rects = if fits {
                    l.panes.into_iter().map(Some).collect()
                } else {
                    vec![None; e.views.len()]
                };
                e.hairlines = l.hairlines;
            }
        }
        let floats: Vec<PanelId> = self
            .panel_order
            .iter()
            .copied()
            .filter(|id| {
                self.panels
                    .get(id.0)
                    .is_some_and(|e| matches!(e.spec.kind, PanelKind::Float { .. }))
            })
            .collect();
        for id in floats {
            let mine = self
                .panels
                .get(id.0)
                .is_some_and(|e| self.panel_is_shown_to_active(e.client));
            if let Some(e) = self.panels.get_mut(id.0) {
                match layout_float(area, &e.spec).filter(|_| mine) {
                    Some(l) => {
                        e.frame = Some(l.frame);
                        e.rects = l.panes;
                        e.hairlines = l.hairlines;
                    }
                    None => {
                        e.frame = None;
                        e.rects = vec![None; e.views.len()];
                        e.hairlines.clear();
                    }
                }
            }
        }
        self.panel_panes.clear();
        for &id in &self.panel_order {
            let Some(e) = self.panels.get(id.0) else {
                continue;
            };
            // Another client's float is not drawn here.
            if !self.panel_is_shown_to_active(e.client) {
                continue;
            }
            let list: Vec<(ViewId, Option<Rect>)> = e
                .views
                .iter()
                .copied()
                .zip(e.rects.iter().copied())
                .collect();
            for &(v, r) in &list {
                if let Some(r) = r {
                    self.panel_panes.push((v, r));
                }
            }
            shown.insert(id, list);
        }
        self.panel_shown = shown;
        for i in 0..self.panel_order.len() {
            self.lay_out_surface(self.panel_order[i]);
        }
        for i in 0..self.panel_panes.len() {
            let (view, rect) = self.panel_panes[i];
            if let Some(v) = self.views.get_mut(view) {
                (v.width, v.height) = (rect.width, rect.height);
            }
        }
        tiles
    }

    /// The panes on screen and their rectangles.
    pub fn panel_panes(&self) -> &[(ViewId, Rect)] {
        &self.panel_panes
    }
}
