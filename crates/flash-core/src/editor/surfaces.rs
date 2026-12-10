//! Declarative UI surfaces (ADR-020): a panel that shows a plugin's
//! [`UiNode`] tree instead of panes. The panel is laid out as panels are
//! (a float over the tiles, a dock carved from them), with one content
//! rectangle; the tree is laid out in it by [`crate::ui::layout`],
//! memoized on the rectangle and the surface's revision.
//!
//! A focused surface takes the keys: the `surface` mode's layer
//! (`[keys.surface]`) moves a list's or table's selection, activates it,
//! moves the focus between widgets and closes the surface; printable keys
//! it leaves unbound type into a focused input, and any other unbound key
//! goes to the owner as [`UiEvent::Key`]. Every change the core makes is
//! told to the owner as a plugin event named `core.ui`, scoped to that
//! owner (no other plugin sees it): `{panel, type, widget?, key?, index?,
//! value?, action?}`, `panel` the panel's number.

use compact_str::CompactString;

use super::builtin::Body;
use super::owner::Owner;
use super::panels::{PaneSpec, PanelEntry, PanelId, PanelKind, PanelSpec};
use super::{
    DockSide, DocumentId, Editor, EditorError, Effects, KeyCode, KeyEvent, Size, key_name,
};
use crate::ui::{UiEvent, UiNode, UiSurface};

/// The name of the plugin event a surface's owner gets.
pub const UI_EVENT: &str = "core.ui";

/// Where a surface shows, and the text in its border.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceSpec {
    pub kind: PanelKind,
    pub title: String,
    pub header: String,
    pub footer: String,
}

impl SurfaceSpec {
    /// A float titled `title`.
    pub fn float(title: &str) -> SurfaceSpec {
        SurfaceSpec {
            kind: PanelKind::Float { collapse_below: 0 },
            title: title.into(),
            header: String::new(),
            footer: String::new(),
        }
    }

    /// A dock on `side`, `size` deep, titled `title`.
    pub fn dock(side: DockSide, size: Size, title: &str) -> SurfaceSpec {
        SurfaceSpec {
            kind: PanelKind::Dock { side, size },
            ..SurfaceSpec::float(title)
        }
    }
}

impl PanelId {
    /// The panel's number, as plugins without handles see it.
    pub fn to_raw(self) -> u64 {
        (u64::from(self.0.generation) << 32) | u64::from(self.0.index)
    }

    /// The panel numbered `raw` (by [`to_raw`](Self::to_raw)).
    pub fn from_raw(raw: u64) -> PanelId {
        PanelId(super::slots::SlotKey {
            index: raw as u32,
            generation: (raw >> 32) as u32,
        })
    }
}

impl Editor {
    /// Shows `tree` for `owner` in a new panel (checked against the
    /// tree's bounds); takes the keys if `focus`.
    pub fn open_surface(
        &mut self,
        owner: Owner,
        spec: SurfaceSpec,
        tree: UiNode,
        focus: bool,
    ) -> Result<PanelId, EditorError> {
        self.owners
            .check(owner)
            .map_err(|_| EditorError::Panel("its owner was removed"))?;
        tree.validate()
            .map_err(|_| EditorError::Panel("the UI tree is out of bounds"))?;
        let entry = PanelEntry {
            owner,
            spec: PanelSpec {
                kind: spec.kind,
                title: spec.title,
                header: spec.header,
                footer: spec.footer,
                // One pane with no view: the content's rectangle.
                panes: vec![PaneSpec {
                    doc: DocumentId::default(),
                    width: None,
                    primary: true,
                }],
            },
            views: Vec::new(),
            prev_focus: None,
            frame: None,
            rects: Vec::new(),
            hairlines: Vec::new(),
            surface: Some(Box::new(UiSurface::new(owner, tree))),
            client: self.panel_client(spec.kind),
        };
        let id = PanelId(
            self.panels
                .insert(entry)
                .ok_or(EditorError::Panel("too many panels"))?,
        );
        self.panel_order.push(id);
        self.relayout();
        if focus {
            self.focus_surface(owner, id)?;
        }
        Ok(id)
    }

    /// Replaces the tree of `owner`'s surface `id`.
    pub fn update_surface(
        &mut self,
        owner: Owner,
        id: PanelId,
        tree: UiNode,
    ) -> Result<(), EditorError> {
        tree.validate()
            .map_err(|_| EditorError::Panel("the UI tree is out of bounds"))?;
        let s = self.owned_surface(owner, id)?;
        s.set_tree(tree);
        self.lay_out_surface(id);
        Ok(())
    }

    /// Closes `owner`'s surface `id` (its owner is not told).
    pub fn close_surface(&mut self, owner: Owner, id: PanelId) -> Result<(), EditorError> {
        self.owned_surface(owner, id)?;
        self.drop_panel(id);
        Ok(())
    }

    /// Gives `owner`'s surface `id` the keys.
    pub fn focus_surface(&mut self, owner: Owner, id: PanelId) -> Result<(), EditorError> {
        self.owned_surface(owner, id)?;
        if self.focused_surface != Some(id) {
            self.keymap.cancel();
            self.count = None;
            self.focused_surface = Some(id);
            if let Some(s) = self.surface_mut(id) {
                s.touch();
            }
            self.lay_out_surface(id);
        }
        Ok(())
    }

    /// The surface shown in panel `id`.
    pub fn surface(&self, id: PanelId) -> Option<&UiSurface> {
        self.panels.get(id.0)?.surface.as_deref()
    }

    /// Every surface, in the order they opened.
    pub fn surfaces(&self) -> impl Iterator<Item = (PanelId, &UiSurface)> {
        self.panel_order
            .iter()
            .filter_map(|&id| Some((id, self.surface(id)?)))
    }

    /// The surface that takes the keys.
    pub fn focused_surface(&self) -> Option<PanelId> {
        self.focused_surface
    }

    fn surface_mut(&mut self, id: PanelId) -> Option<&mut UiSurface> {
        self.panels.get_mut(id.0)?.surface.as_deref_mut()
    }

    fn owned_surface(&mut self, owner: Owner, id: PanelId) -> Result<&mut UiSurface, EditorError> {
        self.panels
            .get_mut(id.0)
            .filter(|e| e.owner == owner)
            .and_then(|e| e.surface.as_deref_mut())
            .ok_or(EditorError::Panel("no such surface of this owner"))
    }

    /// Lays surface `id`'s tree out in its rectangle, if it has one now
    /// (memoized: free when neither moved).
    pub(super) fn lay_out_surface(&mut self, id: PanelId) {
        let Some(e) = self.panels.get_mut(id.0) else {
            return;
        };
        if let (Some(s), Some(Some(rect))) = (e.surface.as_deref_mut(), e.rects.first()) {
            s.layout(*rect);
        }
    }

    /// Part of `drop_panel`: a closed surface no longer has the keys.
    pub(super) fn forget_surface(&mut self, id: PanelId) {
        if self.focused_surface == Some(id) {
            self.focused_surface = None;
            self.keymap.cancel();
        }
    }

    /// Tells the owner of surface `id` about `event` (with an activated
    /// item's action).
    fn emit_ui(&mut self, id: PanelId, event: &UiEvent, action: Option<CompactString>) {
        let Some(owner) = self.panels.get(id.0).map(|e| e.owner) else {
            return;
        };
        let mut data = event.to_json();
        if let serde_json::Value::Object(m) = &mut data {
            m.insert("panel".into(), id.to_raw().into());
            if let Some(a) = action {
                m.insert("action".into(), a.as_str().into());
            }
        }
        self.emit_plugin_event_to(owner, UI_EVENT, data);
    }

    /// The focused surface's focused widget, mutably, and the surface's
    /// panel.
    fn focused_widget(&mut self) -> Option<(PanelId, &mut UiNode)> {
        let id = self.focused_surface?;
        let s = self.panels.get_mut(id.0)?.surface.as_deref_mut()?;
        let w = s.focused_widget.clone()?;
        Some((id, s.tree.widget_mut(&w)?))
    }

    /// Moves the focused list's or table's selection with `to` (from the
    /// selection and the row count to the new selection).
    fn surface_select(&mut self, to: impl FnOnce(usize, usize) -> usize) -> Effects {
        let Some((id, w)) = self.focused_widget() else {
            return Effects::default();
        };
        let (widget, selected, len) = match w {
            UiNode::List {
                id,
                items,
                selected,
                ..
            } => (id.clone(), selected, items.len()),
            UiNode::Table {
                id, rows, selected, ..
            } => (id.clone(), selected, rows.len()),
            _ => return Effects::default(),
        };
        if len == 0 {
            return Effects::default();
        }
        let now = to((*selected).min(len - 1), len).min(len - 1);
        if now == *selected {
            return Effects::default();
        }
        *selected = now;
        let key = item_key(w, now).unwrap_or_default();
        self.changed_surface(id);
        self.emit_ui(
            id,
            &UiEvent::Select {
                widget_id: widget,
                key,
                index: now,
            },
            None,
        );
        surface_effects()
    }

    fn changed_surface(&mut self, id: PanelId) {
        if let Some(s) = self.surface_mut(id) {
            s.touch();
        }
        self.lay_out_surface(id);
    }

    /// `ret`: activates the focused list's or table's selection, or
    /// submits the focused input.
    fn surface_activate(&mut self) -> Effects {
        let Some((id, w)) = self.focused_widget() else {
            return Effects::default();
        };
        let (event, action) = match w {
            UiNode::List {
                id: widget,
                items,
                selected,
                ..
            } => match items.get(*selected) {
                Some(item) => (
                    UiEvent::Activate {
                        widget_id: widget.clone(),
                        key: item.key.clone(),
                        index: *selected,
                    },
                    item.action_id.clone(),
                ),
                None => return Effects::default(),
            },
            UiNode::Table {
                id: widget,
                rows,
                selected,
                ..
            } => match rows.get(*selected) {
                Some(row) => (
                    UiEvent::Activate {
                        widget_id: widget.clone(),
                        key: row.key.clone(),
                        index: *selected,
                    },
                    row.action_id.clone(),
                ),
                None => return Effects::default(),
            },
            UiNode::Input {
                id: widget, value, ..
            } => (
                UiEvent::InputSubmit {
                    widget_id: widget.clone(),
                    value: value.clone(),
                },
                None,
            ),
            _ => return Effects::default(),
        };
        self.emit_ui(id, &event, action);
        surface_effects()
    }

    /// Edits the focused input with `edit`; tells the owner if it changed.
    fn surface_input(&mut self, edit: impl FnOnce(&mut String)) -> Option<Effects> {
        let (id, w) = self.focused_widget()?;
        let UiNode::Input {
            id: widget, value, ..
        } = w
        else {
            return None;
        };
        let before = value.len();
        edit(value);
        if value.len() == before {
            return Some(Effects::default());
        }
        let event = UiEvent::InputChanged {
            widget_id: widget.clone(),
            value: value.clone(),
        };
        self.changed_surface(id);
        self.emit_ui(id, &event, None);
        Some(surface_effects())
    }

    /// Moves the focus to the surface's next (`forward`) or previous
    /// widget, round.
    fn surface_cycle(&mut self, forward: bool) -> Effects {
        let Some(id) = self.focused_surface else {
            return Effects::default();
        };
        let Some(s) = self.surface_mut(id) else {
            return Effects::default();
        };
        let ids: Vec<CompactString> = s
            .tree
            .widgets()
            .iter()
            .filter_map(|w| w.widget_id().map(CompactString::from))
            .collect();
        if ids.len() < 2 {
            return Effects::default();
        }
        let at = s
            .focused_widget
            .as_ref()
            .and_then(|f| ids.iter().position(|i| i == f))
            .unwrap_or(0);
        let next = if forward {
            (at + 1) % ids.len()
        } else {
            (at + ids.len() - 1) % ids.len()
        };
        s.focused_widget = Some(ids[next].clone());
        self.changed_surface(id);
        surface_effects()
    }

    /// `esc`: a float closes (its owner gets `closed`); a dock gives the
    /// keys back and stays.
    fn surface_escape(&mut self) -> Effects {
        let Some(id) = self.focused_surface else {
            return Effects::default();
        };
        let float = self
            .panels
            .get(id.0)
            .is_some_and(|e| matches!(e.spec.kind, PanelKind::Float { .. }));
        if float {
            self.emit_ui(id, &UiEvent::Closed, None);
            self.drop_panel(id);
        } else {
            self.forget_surface(id);
            self.changed_surface(id);
        }
        surface_effects()
    }

    /// A key the surface mode's layer left unbound: typed into a focused
    /// input if printable, else given to the owner.
    pub(super) fn surface_key(&mut self, key: KeyEvent) -> Effects {
        if let KeyCode::Char(c) = key.code
            && !key.modifiers.ctrl
            && !key.modifiers.alt
            && let Some(fx) = self.surface_input(|v| v.push(c))
        {
            return fx;
        }
        let Some(id) = self.focused_surface else {
            return Effects::default();
        };
        self.emit_ui(
            id,
            &UiEvent::Key {
                key: key_name(key).into(),
            },
            None,
        );
        Effects::default()
    }
}

/// The key of item `i` of a list or table.
fn item_key(w: &UiNode, i: usize) -> Option<CompactString> {
    match w {
        UiNode::List { items, .. } => items.get(i).map(|x| x.key.clone()),
        UiNode::Table { rows, .. } => rows.get(i).map(|x| x.key.clone()),
        _ => None,
    }
}

/// A surface changed on screen.
fn surface_effects() -> Effects {
    Effects {
        popup: true,
        ..Effects::default()
    }
}

/// A page of a list: the rows its rectangle shows, at least one.
fn page(ed: &Editor) -> usize {
    ed.focused_surface
        .and_then(|id| ed.panels.get(id.0))
        .and_then(|e| e.rects.first().copied().flatten())
        .map_or(1, |r| usize::from(r.height).max(2) - 1)
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "ui-select-next",
        "Surface: the focused list's next row.",
        |ed, _| ed.surface_select(|at, _| at + 1),
    ),
    (
        "ui-select-previous",
        "Surface: the focused list's previous row.",
        |ed, _| ed.surface_select(|at, _| at.saturating_sub(1)),
    ),
    (
        "ui-select-first",
        "Surface: the focused list's first row.",
        |ed, _| ed.surface_select(|_, _| 0),
    ),
    (
        "ui-select-last",
        "Surface: the focused list's last row.",
        |ed, _| ed.surface_select(|_, len| len - 1),
    ),
    (
        "ui-page-down",
        "Surface: the focused list a page down.",
        |ed, _| {
            let page = page(ed);
            ed.surface_select(|at, _| at + page)
        },
    ),
    (
        "ui-page-up",
        "Surface: the focused list a page up.",
        |ed, _| {
            let page = page(ed);
            ed.surface_select(|at, _| at.saturating_sub(page))
        },
    ),
    (
        "ui-activate",
        "Surface: activate the selected row, or submit the input.",
        |ed, _| ed.surface_activate(),
    ),
    (
        "ui-focus-next",
        "Surface: the next list, table or input takes the keys.",
        |ed, _| ed.surface_cycle(true),
    ),
    (
        "ui-focus-previous",
        "Surface: the previous list, table or input takes the keys.",
        |ed, _| ed.surface_cycle(false),
    ),
    (
        "ui-backspace",
        "Surface: delete the focused input's last character.",
        |ed, _| {
            ed.surface_input(|v| {
                v.pop();
            })
            .unwrap_or_default()
        },
    ),
    (
        "ui-escape",
        "Surface: close a float; a dock gives the keys back.",
        |ed, _| ed.surface_escape(),
    ),
];
