//! Frames as semantic surface diffs (ADR-022).
//!
//! A client's screen is a set of *surfaces*, each a rectangle of cells
//! with a role: an editor pane, the status line or the command line, a
//! dock, a float (a panel, the picker, the popup, the command-line menu,
//! the toasts), a declarative UI surface, a terminal pane, and the
//! chrome between them (separators, gaps). A [`SurfaceDiff`] carries, per
//! frame, only the rows of each surface that changed since the client's
//! last frame, the surfaces that went away, the drawing order and the
//! cursor; the theme's UI styles only on attach and when they change.
//!
//! Every surface's rows hold the frame's final cells over its rectangle
//! (a pane's row under a float holds the float's cells there), and the
//! chrome holds every cell no other surface covers. Painting the
//! surfaces in [`SurfaceFrame::z_order`] therefore rebuilds the server's
//! frame exactly, whatever the overlaps: [`SurfaceFrame::apply`] after
//! [`SurfaceFrame::compose_into`] is the frame the server composed, with
//! no drift however many diffs were applied.
//!
//! On the wire a diff is a compact binary record ([`encode`], [`decode`]):
//! LEB128 integers, a row as runs of cells in one style, a run of ASCII
//! cells as its bytes.

use std::collections::BTreeMap;

use compact_str::CompactString;
use flash_core::editor::{DockSide, Editor, PanelKind, Rect};
use flash_core::theme::{Attributes, Color, Style};
use flash_term::emit::{CursorState, Shape};
use flash_term::grid::{Cell, Grid};
use flash_term::{Overlay, OverlayKind};
use rustc_hash::FxHashMap;
use slotmap::Key as _;

/// A surface's id, stable while the surface exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SurfaceId(pub u64);

/// A float's place as fractions of the screen, with the cell sizes it
/// was laid out at (`min_*`, what its content needs) and may grow to
/// (`max_*`, the screen): a frontend with its own geometry (the GUI)
/// places it proportionally.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProportionalRect {
    pub x_ratio: f32,
    pub y_ratio: f32,
    pub w_ratio: f32,
    pub h_ratio: f32,
    pub min_cols: u16,
    pub min_rows: u16,
    pub max_cols: u16,
    pub max_rows: u16,
}

impl ProportionalRect {
    /// `rect` on a `cols` × `rows` screen.
    pub fn of(rect: Rect, (cols, rows): (u16, u16)) -> ProportionalRect {
        let ratio = |n: u16, of: u16| {
            if of == 0 {
                0.0
            } else {
                f32::from(n) / f32::from(of)
            }
        };
        ProportionalRect {
            x_ratio: ratio(rect.x, cols),
            y_ratio: ratio(rect.y, rows),
            w_ratio: ratio(rect.width, cols),
            h_ratio: ratio(rect.height, rows),
            min_cols: rect.width,
            min_rows: rect.height,
            max_cols: cols,
            max_rows: rows,
        }
    }
}

/// Which side a dock is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Bottom,
    Left,
    Right,
}

/// Reserved float ids: the overlays that are not panels.
pub const FLOAT_POPUP: u64 = u64::MAX;
pub const FLOAT_TOASTS: u64 = u64::MAX - 1;
pub const FLOAT_PICKER: u64 = u64::MAX - 2;
pub const FLOAT_MENU: u64 = u64::MAX - 3;

/// What a surface is.
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceRole {
    /// A tile showing a view.
    EditorPane {
        view_id: u64,
        focused: bool,
    },
    /// The bottom row, while no prompt is open.
    Statusline,
    /// The bottom row, while a prompt is open.
    Cmdline,
    Dock {
        panel_id: u64,
        side: Side,
    },
    /// A float panel, or an overlay ([`FLOAT_POPUP`], [`FLOAT_TOASTS`],
    /// [`FLOAT_PICKER`], [`FLOAT_MENU`]).
    Float {
        float_id: u64,
        title: String,
        rect: ProportionalRect,
    },
    /// A panel drawn from a declarative UI tree (ADR-020).
    UiSurface {
        panel_id: u64,
    },
    /// A tile showing a terminal buffer.
    TerminalPane {
        term_id: u64,
    },
    /// Every cell no other surface covers: separators, gaps.
    Chrome,
}

/// The theme's UI styles, by scope name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ThemeTable {
    pub name: String,
    pub styles: Vec<(String, Style)>,
}

impl ThemeTable {
    /// `editor`'s theme.
    pub fn of(editor: &Editor) -> ThemeTable {
        let theme = editor.theme();
        let ui = theme.ui();
        let styles = [
            ("ui.text", ui.text),
            ("ui.selection", ui.selection),
            ("ui.selection.primary", ui.primary_selection),
            ("ui.cursor", ui.cursor),
            ("ui.statusline", ui.statusline),
            ("ui.prompt", ui.prompt),
            ("ui.separator", ui.separator),
            ("ui.popup", ui.popup),
            ("ui.popup.selected", ui.popup_selected),
            ("ui.popup.border", ui.popup_border),
            ("ui.linenr", ui.linenr),
            ("ui.linenr.selected", ui.linenr_selected),
            ("ui.panel.border", ui.panel_border),
            ("ui.panel.title", ui.panel_title),
            ("ui.panel.footer", ui.panel_footer),
            ("ui.cursorline", ui.cursor_line),
            ("ui.toast", ui.toast),
        ];
        ThemeTable {
            name: theme.preset_name().to_owned(),
            styles: styles.into_iter().map(|(n, s)| (n.to_owned(), s)).collect(),
        }
    }

    /// The style of `scope`, if the table has it.
    pub fn get(&self, scope: &str) -> Option<Style> {
        self.styles
            .iter()
            .find(|(n, _)| n == scope)
            .map(|&(_, s)| s)
    }
}

/// A surface's change in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfacePatch {
    pub id: SurfaceId,
    /// Its role, when it is new or its role changed.
    pub role: Option<SurfaceRole>,
    /// Its rectangle, when it is new, moved or resized: then every row
    /// follows.
    pub rect: Option<Rect>,
    /// The rows that changed, by row within the surface, each the
    /// surface's width of cells.
    pub rows: Vec<(u16, Vec<Cell>)>,
}

/// One frame for one client.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceDiff {
    /// One more than the client's last frame's.
    pub frame_seq: u64,
    pub theme_revision: u64,
    /// On the first frame and when the theme changed.
    pub theme_patch: Option<ThemeTable>,
    /// The client's screen, `(cols, rows)`.
    pub screen: (u16, u16),
    pub updated_surfaces: Vec<SurfacePatch>,
    pub removed_surfaces: Vec<SurfaceId>,
    /// Every surface, bottom first.
    pub z_order: Vec<SurfaceId>,
    pub cursor: Option<CursorState>,
}

/// A surface as a client holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    pub role: SurfaceRole,
    pub rect: Rect,
    pub rows: Vec<Vec<Cell>>,
}

/// A client's copy of its screen, kept by applying diffs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SurfaceFrame {
    pub frame_seq: u64,
    pub theme_revision: u64,
    pub theme: Option<ThemeTable>,
    pub screen: (u16, u16),
    pub surfaces: BTreeMap<SurfaceId, Surface>,
    pub z_order: Vec<SurfaceId>,
    pub cursor: Option<CursorState>,
}

/// Why a diff could not be applied or decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// A frame was skipped or repeated: the client must reattach.
    Sequence { expected: u64, got: u64 },
    /// A patch names a surface the client does not have, without its
    /// rectangle.
    UnknownSurface(SurfaceId),
    /// A row outside its surface, or not its width.
    BadRow(SurfaceId, u16),
    /// The z-order names a surface the client does not have.
    UnknownInOrder(SurfaceId),
    /// The bytes are not a diff.
    Malformed(&'static str),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Sequence { expected, got } => {
                write!(f, "frame {got} where {expected} was expected")
            }
            FrameError::UnknownSurface(id) => write!(f, "patch of unknown surface {}", id.0),
            FrameError::BadRow(id, y) => write!(f, "bad row {y} of surface {}", id.0),
            FrameError::UnknownInOrder(id) => write!(f, "z-order names unknown surface {}", id.0),
            FrameError::Malformed(what) => write!(f, "malformed frame: {what}"),
        }
    }
}

impl std::error::Error for FrameError {}

fn blank_row(width: u16) -> Vec<Cell> {
    vec![Cell::blank(Style::default()); usize::from(width)]
}

impl SurfaceFrame {
    /// Applies `diff`. On an error the frame is left as it was.
    pub fn apply(&mut self, diff: &SurfaceDiff) -> Result<(), FrameError> {
        let expected = self.frame_seq + 1;
        if diff.frame_seq != expected {
            return Err(FrameError::Sequence {
                expected,
                got: diff.frame_seq,
            });
        }
        // Checked first, so a bad diff changes nothing.
        for patch in &diff.updated_surfaces {
            let (role_known, height, width) = match (patch.rect, self.surfaces.get(&patch.id)) {
                (Some(r), _) => (true, r.height, r.width),
                (None, Some(s)) => (true, s.rect.height, s.rect.width),
                (None, None) => (false, 0, 0),
            };
            let is_new = !self.surfaces.contains_key(&patch.id);
            if !role_known || (is_new && patch.role.is_none()) {
                return Err(FrameError::UnknownSurface(patch.id));
            }
            if let Some(&(y, _)) = patch
                .rows
                .iter()
                .find(|(y, cells)| *y >= height || cells.len() != usize::from(width))
            {
                return Err(FrameError::BadRow(patch.id, y));
            }
        }
        for id in &diff.z_order {
            let present = (self.surfaces.contains_key(id) && !diff.removed_surfaces.contains(id))
                || diff.updated_surfaces.iter().any(|p| p.id == *id);
            if !present {
                return Err(FrameError::UnknownInOrder(*id));
            }
        }
        for id in &diff.removed_surfaces {
            self.surfaces.remove(id);
        }
        for patch in &diff.updated_surfaces {
            let surface = self.surfaces.entry(patch.id).or_insert_with(|| Surface {
                role: SurfaceRole::Chrome,
                rect: Rect::default(),
                rows: Vec::new(),
            });
            if let Some(role) = &patch.role {
                surface.role = role.clone();
            }
            if let Some(rect) = patch.rect {
                surface.rect = rect;
                surface.rows = vec![blank_row(rect.width); usize::from(rect.height)];
            }
            for (y, cells) in &patch.rows {
                surface.rows[usize::from(*y)].clone_from(cells);
            }
        }
        if let Some(theme) = &diff.theme_patch {
            self.theme = Some(theme.clone());
        }
        self.frame_seq = diff.frame_seq;
        self.theme_revision = diff.theme_revision;
        self.screen = diff.screen;
        self.z_order.clone_from(&diff.z_order);
        self.cursor = diff.cursor;
        Ok(())
    }

    /// The whole screen: the surfaces painted bottom first.
    pub fn compose_into(&self, grid: &mut Grid) {
        let (cols, rows) = self.screen;
        grid.reset(cols, rows, Style::default());
        for id in &self.z_order {
            let Some(s) = self.surfaces.get(id) else {
                continue;
            };
            let Rect { x, y, width, .. } = s.rect;
            if x >= cols {
                continue;
            }
            let w = usize::from(width.min(cols - x));
            for (dy, row) in s.rows.iter().enumerate() {
                let Some(gy) = u16::try_from(dy).ok().and_then(|d| y.checked_add(d)) else {
                    break;
                };
                if gy >= rows {
                    break;
                }
                let dst = &mut grid.row_mut(gy)[usize::from(x)..usize::from(x) + w];
                dst.clone_from_slice(&row[..w]);
            }
        }
    }
}

/// What a surface is and where, as the server lays out a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    /// What names it across frames.
    pub key: (u8, u64),
    pub role: SurfaceRole,
    pub rect: Rect,
}

/// The surfaces of `editor`'s frame on a `cols` × `rows` grid, bottom
/// first: the chrome, the panes, the docks and float panels, the bottom
/// row, then the overlays the renderer drew.
pub fn place(editor: &Editor, (cols, rows): (u16, u16), overlays: &[Overlay]) -> Vec<Placed> {
    let clip = |r: Rect| -> Option<Rect> {
        if r.x >= cols || r.y >= rows {
            return None;
        }
        let rect = Rect {
            x: r.x,
            y: r.y,
            width: r.width.min(cols - r.x),
            height: r.height.min(rows - r.y),
        };
        (rect.width > 0 && rect.height > 0).then_some(rect)
    };
    let mut out = Vec::with_capacity(8);
    out.push(Placed {
        key: (0, 0),
        role: SurfaceRole::Chrome,
        rect: Rect {
            x: 0,
            y: 0,
            width: cols,
            height: rows,
        },
    });
    let focus = editor.focus();
    for &(view, rect) in editor.tiles() {
        let Some(rect) = clip(rect) else {
            continue;
        };
        let id = view.data().as_ffi();
        let terminal = editor
            .view(view)
            .is_some_and(|v| editor.is_terminal(v.doc()));
        let (key, role) = if terminal {
            ((7, id), SurfaceRole::TerminalPane { term_id: id })
        } else {
            (
                (1, id),
                SurfaceRole::EditorPane {
                    view_id: id,
                    focused: focus == Some(view),
                },
            )
        };
        out.push(Placed { key, role, rect });
    }
    for panel in editor.panels() {
        let Some(rect) = panel.frame.and_then(clip) else {
            continue;
        };
        let id = panel.id.to_u64();
        let (key, role) = match (panel.surface.is_some(), panel.kind) {
            (true, _) => ((6, id), SurfaceRole::UiSurface { panel_id: id }),
            (false, PanelKind::Dock { side, .. }) => (
                (4, id),
                SurfaceRole::Dock {
                    panel_id: id,
                    side: match side {
                        DockSide::Bottom => Side::Bottom,
                        DockSide::Left => Side::Left,
                        DockSide::Right => Side::Right,
                    },
                },
            ),
            (false, PanelKind::Float { .. }) => (
                (5, id),
                SurfaceRole::Float {
                    float_id: id,
                    title: panel.title.to_owned(),
                    rect: ProportionalRect::of(rect, (cols, rows)),
                },
            ),
        };
        out.push(Placed { key, role, rect });
    }
    if let Some(rect) = clip(Rect {
        x: 0,
        y: rows.saturating_sub(1),
        width: cols,
        height: 1,
    }) {
        let (key, role) = if editor.prompt().is_some() {
            ((3, 0), SurfaceRole::Cmdline)
        } else {
            ((2, 0), SurfaceRole::Statusline)
        };
        out.push(Placed { key, role, rect });
    }
    for o in overlays {
        let Some(rect) = clip(o.rect) else {
            continue;
        };
        let (float_id, title) = match o.kind {
            OverlayKind::Popup => (FLOAT_POPUP, "popup"),
            OverlayKind::Toasts => (FLOAT_TOASTS, "toasts"),
            OverlayKind::Picker => (FLOAT_PICKER, "picker"),
            OverlayKind::Menu => (FLOAT_MENU, "menu"),
        };
        out.push(Placed {
            key: (8, float_id),
            role: SurfaceRole::Float {
                float_id,
                title: title.to_owned(),
                rect: ProportionalRect::of(rect, (cols, rows)),
            },
            rect,
        });
    }
    out
}

/// A client's frames as the server makes them: what it last sent.
#[derive(Debug, Default)]
pub struct FrameBuilder {
    ids: FxHashMap<(u8, u64), SurfaceId>,
    next_id: u64,
    frame_seq: u64,
    theme_revision: u64,
    theme: Option<ThemeTable>,
    /// The last frame sent: its grid, its surfaces, its cursor.
    last: Grid,
    last_placed: Vec<(SurfaceId, SurfaceRole, Rect)>,
    last_chrome: Vec<Vec<Cell>>,
    last_cursor: Option<CursorState>,
    /// Which cells a surface other than the chrome covers, row-major.
    covered: Vec<bool>,
    last_covered: Vec<bool>,
    sent: bool,
}

impl FrameBuilder {
    pub fn new() -> FrameBuilder {
        FrameBuilder::default()
    }

    /// The diff from the last frame sent to `grid` laid out as `placed`
    /// ([`place`]), with `theme` and `cursor`; `None` when nothing
    /// changed.
    pub fn diff(
        &mut self,
        grid: &Grid,
        placed: &[Placed],
        theme: &ThemeTable,
        cursor: Option<CursorState>,
    ) -> Option<SurfaceDiff> {
        let screen = (grid.width(), grid.height());
        let resized = !self.sent || (self.last.width(), self.last.height()) != screen;
        let (cols, rows) = (usize::from(screen.0), usize::from(screen.1));
        // Coverage of the surfaces above the chrome.
        std::mem::swap(&mut self.covered, &mut self.last_covered);
        self.covered.clear();
        self.covered.resize(cols * rows, false);
        for p in placed.iter().filter(|p| p.role != SurfaceRole::Chrome) {
            for y in p.rect.y..p.rect.y + p.rect.height {
                let start = usize::from(y) * cols + usize::from(p.rect.x);
                self.covered[start..start + usize::from(p.rect.width)].fill(true);
            }
        }
        // Rows equal to the last frame's.
        let same: Vec<bool> = (0..screen.1)
            .map(|y| !resized && grid.row(y) == self.last.row(y))
            .collect();
        let mut updated = Vec::new();
        let mut order = Vec::with_capacity(placed.len());
        let mut placed_now = Vec::with_capacity(placed.len());
        for p in placed {
            let id = match self.ids.get(&p.key) {
                Some(&id) => id,
                None => {
                    self.next_id += 1;
                    let id = SurfaceId(self.next_id);
                    self.ids.insert(p.key, id);
                    id
                }
            };
            order.push(id);
            placed_now.push((id, p.role.clone(), p.rect));
            let before = self.last_placed.iter().find(|(i, _, _)| *i == id);
            let fresh = resized || before.is_none_or(|(_, _, r)| *r != p.rect);
            let role = match before {
                Some((_, role, _)) if !fresh && *role == p.role => None,
                _ => Some(p.role.clone()),
            };
            let rect = fresh.then_some(p.rect);
            let rows = if p.role == SurfaceRole::Chrome {
                self.chrome_rows(grid, &same, fresh)
            } else {
                surface_rows(grid, &self.last, &same, p.rect, fresh)
            };
            if role.is_some() || rect.is_some() || !rows.is_empty() {
                updated.push(SurfacePatch {
                    id,
                    role,
                    rect,
                    rows,
                });
            }
        }
        let removed: Vec<SurfaceId> = self
            .last_placed
            .iter()
            .map(|(id, _, _)| *id)
            .filter(|id| !order.contains(id))
            .collect();
        for gone in &removed {
            self.ids.retain(|_, id| id != gone);
        }
        let theme_patch = (self.theme.as_ref() != Some(theme)).then(|| theme.clone());
        let order_moved = self.last_placed.len() != order.len()
            || self
                .last_placed
                .iter()
                .zip(&order)
                .any(|((a, _, _), b)| a != b);
        let unchanged = self.sent
            && updated.is_empty()
            && removed.is_empty()
            && theme_patch.is_none()
            && !order_moved
            && cursor == self.last_cursor;
        self.last.clone_from(grid);
        self.last_placed = placed_now;
        self.last_cursor = cursor;
        self.sent = true;
        if unchanged {
            return None;
        }
        if let Some(t) = &theme_patch {
            self.theme = Some(t.clone());
            self.theme_revision += 1;
        }
        self.frame_seq += 1;
        Some(SurfaceDiff {
            frame_seq: self.frame_seq,
            theme_revision: self.theme_revision,
            theme_patch,
            screen,
            updated_surfaces: updated,
            removed_surfaces: removed,
            z_order: order,
            cursor,
        })
    }

    /// The chrome's changed rows: the frame's cells that no other
    /// surface covers, blanks elsewhere.
    fn chrome_rows(&mut self, grid: &Grid, same: &[bool], all: bool) -> Vec<(u16, Vec<Cell>)> {
        let cols = usize::from(grid.width());
        let rows = usize::from(grid.height());
        if all || self.last_chrome.len() != rows {
            self.last_chrome = vec![Vec::new(); rows];
        }
        let mut out = Vec::new();
        for y in 0..grid.height() {
            let yi = usize::from(y);
            let covered = &self.covered[yi * cols..(yi + 1) * cols];
            // A row whose cells and coverage are as before is as before.
            let kept = !self.last_chrome[yi].is_empty()
                && same[yi]
                && self.last_covered.get(yi * cols..(yi + 1) * cols) == Some(covered);
            if kept {
                continue;
            }
            let row: Vec<Cell> = grid
                .row(y)
                .iter()
                .zip(covered)
                .map(|(c, &hidden)| {
                    if hidden {
                        Cell::blank(Style::default())
                    } else {
                        c.clone()
                    }
                })
                .collect();
            if self.last_chrome[yi] != row {
                out.push((y, row.clone()));
                self.last_chrome[yi] = row;
            }
        }
        out
    }
}

/// The rows of the surface at `rect` that differ from the last frame's
/// (all of them if `all`).
fn surface_rows(
    grid: &Grid,
    last: &Grid,
    same: &[bool],
    rect: Rect,
    all: bool,
) -> Vec<(u16, Vec<Cell>)> {
    let span = usize::from(rect.x)..usize::from(rect.x + rect.width);
    let mut out = Vec::new();
    for dy in 0..rect.height {
        let y = rect.y + dy;
        if !all && (same[usize::from(y)] || grid.row(y)[span.clone()] == last.row(y)[span.clone()])
        {
            continue;
        }
        out.push((dy, grid.row(y)[span.clone()].to_vec()));
    }
    out
}

// The wire format.

/// `diff` as bytes.
pub fn encode(diff: &SurfaceDiff) -> Vec<u8> {
    let mut w = Vec::with_capacity(64);
    uint(&mut w, diff.frame_seq);
    uint(&mut w, diff.theme_revision);
    match &diff.theme_patch {
        None => w.push(0),
        Some(t) => {
            w.push(1);
            string(&mut w, &t.name);
            uint(&mut w, t.styles.len() as u64);
            for (name, style) in &t.styles {
                string(&mut w, name);
                put_style(&mut w, *style);
            }
        }
    }
    uint(&mut w, u64::from(diff.screen.0));
    uint(&mut w, u64::from(diff.screen.1));
    uint(&mut w, diff.updated_surfaces.len() as u64);
    for p in &diff.updated_surfaces {
        uint(&mut w, p.id.0);
        w.push(u8::from(p.role.is_some()) | u8::from(p.rect.is_some()) << 1);
        if let Some(role) = &p.role {
            put_role(&mut w, role);
        }
        if let Some(r) = p.rect {
            for n in [r.x, r.y, r.width, r.height] {
                uint(&mut w, u64::from(n));
            }
        }
        uint(&mut w, p.rows.len() as u64);
        for (y, cells) in &p.rows {
            uint(&mut w, u64::from(*y));
            put_row(&mut w, cells);
        }
    }
    uint(&mut w, diff.removed_surfaces.len() as u64);
    for id in &diff.removed_surfaces {
        uint(&mut w, id.0);
    }
    uint(&mut w, diff.z_order.len() as u64);
    for id in &diff.z_order {
        uint(&mut w, id.0);
    }
    match diff.cursor {
        None => w.push(0),
        Some(c) => {
            w.push(match c.shape {
                Shape::Block => 1,
                Shape::Bar => 2,
                Shape::Underline => 3,
            });
            uint(&mut w, u64::from(c.x));
            uint(&mut w, u64::from(c.y));
        }
    }
    w
}

fn uint(w: &mut Vec<u8>, mut n: u64) {
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            w.push(byte);
            return;
        }
        w.push(byte | 0x80);
    }
}

fn string(w: &mut Vec<u8>, s: &str) {
    uint(w, s.len() as u64);
    w.extend_from_slice(s.as_bytes());
}

fn put_color(w: &mut Vec<u8>, c: Color) {
    match c {
        Color::Reset => w.push(0),
        Color::Ansi(n) => w.extend_from_slice(&[1, n]),
        Color::Indexed(n) => w.extend_from_slice(&[2, n]),
        Color::Rgb(r, g, b) => w.extend_from_slice(&[3, r, g, b]),
    }
}

const ATTRIBUTES: [Attributes; 6] = [
    Attributes::BOLD,
    Attributes::DIM,
    Attributes::ITALIC,
    Attributes::UNDERLINE,
    Attributes::REVERSE,
    Attributes::STRIKE,
];

fn put_style(w: &mut Vec<u8>, s: Style) {
    put_color(w, s.fg);
    put_color(w, s.bg);
    let bits = ATTRIBUTES
        .iter()
        .enumerate()
        .filter(|(_, a)| s.attributes.contains(**a))
        .fold(0u8, |acc, (i, _)| acc | 1 << i);
    w.push(bits);
}

fn put_role(w: &mut Vec<u8>, role: &SurfaceRole) {
    match role {
        SurfaceRole::EditorPane { view_id, focused } => {
            w.push(1);
            uint(w, *view_id);
            w.push(u8::from(*focused));
        }
        SurfaceRole::Statusline => w.push(2),
        SurfaceRole::Cmdline => w.push(3),
        SurfaceRole::Dock { panel_id, side } => {
            w.push(4);
            uint(w, *panel_id);
            w.push(match side {
                Side::Bottom => 0,
                Side::Left => 1,
                Side::Right => 2,
            });
        }
        SurfaceRole::Float {
            float_id,
            title,
            rect,
        } => {
            w.push(5);
            uint(w, *float_id);
            string(w, title);
            for f in [rect.x_ratio, rect.y_ratio, rect.w_ratio, rect.h_ratio] {
                w.extend_from_slice(&f.to_bits().to_le_bytes());
            }
            for n in [rect.min_cols, rect.min_rows, rect.max_cols, rect.max_rows] {
                uint(w, u64::from(n));
            }
        }
        SurfaceRole::UiSurface { panel_id } => {
            w.push(6);
            uint(w, *panel_id);
        }
        SurfaceRole::TerminalPane { term_id } => {
            w.push(7);
            uint(w, *term_id);
        }
        SurfaceRole::Chrome => w.push(8),
    }
}

/// One cell a run of ASCII can carry: one byte, no width dispute.
fn is_plain(c: &Cell) -> bool {
    c.symbol.len() == 1 && c.symbol.as_bytes()[0].is_ascii() && !c.resync && c.spill == 0
}

/// A row as runs of cells of one style. A run's header is its cell
/// count shifted left by two, bit 0 set for ASCII (then its bytes
/// follow), bit 1 for cells with width disputes (then each cell's
/// `resync` and `spill` follow its symbol).
fn put_row(w: &mut Vec<u8>, cells: &[Cell]) {
    let mut runs = Vec::new();
    let mut start = 0;
    for i in 1..=cells.len() {
        if i == cells.len() || cells[i].style != cells[start].style {
            runs.push(start..i);
            start = i;
        }
    }
    uint(w, runs.len() as u64);
    for run in runs {
        let cells = &cells[run];
        put_style(w, cells[0].style);
        let plain = cells.iter().all(is_plain);
        let disputed = cells.iter().any(|c| c.resync || c.spill != 0);
        let flags = u64::from(plain) | u64::from(disputed) << 1;
        uint(w, (cells.len() as u64) << 2 | flags);
        for c in cells {
            if plain {
                w.push(c.symbol.as_bytes()[0]);
                continue;
            }
            string(w, &c.symbol);
            if disputed {
                w.extend_from_slice(&[u8::from(c.resync), c.spill]);
            }
        }
    }
}

/// Reads a diff from `bytes`.
pub fn decode(bytes: &[u8]) -> Result<SurfaceDiff, FrameError> {
    let mut r = Reader { bytes, at: 0 };
    let frame_seq = r.uint()?;
    let theme_revision = r.uint()?;
    let theme_patch = match r.byte()? {
        0 => None,
        1 => {
            let name = r.string()?.to_owned();
            let n = r.count()?;
            let mut styles = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                let scope = r.string()?.to_owned();
                styles.push((scope, r.style()?));
            }
            Some(ThemeTable { name, styles })
        }
        _ => return Err(FrameError::Malformed("theme flag")),
    };
    let screen = (r.u16()?, r.u16()?);
    let n = r.count()?;
    let mut updated_surfaces = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        let id = SurfaceId(r.uint()?);
        let flags = r.byte()?;
        let role = if flags & 1 != 0 {
            Some(r.role()?)
        } else {
            None
        };
        let rect = if flags & 2 != 0 {
            Some(Rect {
                x: r.u16()?,
                y: r.u16()?,
                width: r.u16()?,
                height: r.u16()?,
            })
        } else {
            None
        };
        let rows_n = r.count()?;
        let mut rows = Vec::with_capacity(rows_n.min(1024));
        for _ in 0..rows_n {
            let y = r.u16()?;
            rows.push((y, r.row()?));
        }
        updated_surfaces.push(SurfacePatch {
            id,
            role,
            rect,
            rows,
        });
    }
    let n = r.count()?;
    let mut removed_surfaces = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        removed_surfaces.push(SurfaceId(r.uint()?));
    }
    let n = r.count()?;
    let mut z_order = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        z_order.push(SurfaceId(r.uint()?));
    }
    let shape = match r.byte()? {
        0 => None,
        1 => Some(Shape::Block),
        2 => Some(Shape::Bar),
        3 => Some(Shape::Underline),
        _ => return Err(FrameError::Malformed("cursor shape")),
    };
    let cursor = match shape {
        None => None,
        Some(shape) => Some(CursorState {
            x: r.u16()?,
            y: r.u16()?,
            shape,
        }),
    };
    if r.at != bytes.len() {
        return Err(FrameError::Malformed("trailing bytes"));
    }
    Ok(SurfaceDiff {
        frame_seq,
        theme_revision,
        theme_patch,
        screen,
        updated_surfaces,
        removed_surfaces,
        z_order,
        cursor,
    })
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Result<u8, FrameError> {
        let b = *self
            .bytes
            .get(self.at)
            .ok_or(FrameError::Malformed("cut short"))?;
        self.at += 1;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], FrameError> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&e| e <= self.bytes.len())
            .ok_or(FrameError::Malformed("cut short"))?;
        let s = &self.bytes[self.at..end];
        self.at = end;
        Ok(s)
    }

    fn uint(&mut self) -> Result<u64, FrameError> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            n |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(n);
            }
        }
        Err(FrameError::Malformed("integer too long"))
    }

    fn u16(&mut self) -> Result<u16, FrameError> {
        u16::try_from(self.uint()?).map_err(|_| FrameError::Malformed("integer out of range"))
    }

    /// A count of items still to come: at most one per byte left.
    fn count(&mut self) -> Result<usize, FrameError> {
        let n = usize::try_from(self.uint()?).map_err(|_| FrameError::Malformed("count"))?;
        if n > self.bytes.len() - self.at {
            return Err(FrameError::Malformed("count past the end"));
        }
        Ok(n)
    }

    fn string(&mut self) -> Result<&'a str, FrameError> {
        let n = self.count()?;
        std::str::from_utf8(self.take(n)?).map_err(|_| FrameError::Malformed("utf-8"))
    }

    fn color(&mut self) -> Result<Color, FrameError> {
        Ok(match self.byte()? {
            0 => Color::Reset,
            1 => Color::Ansi(self.byte()?),
            2 => Color::Indexed(self.byte()?),
            3 => Color::Rgb(self.byte()?, self.byte()?, self.byte()?),
            _ => return Err(FrameError::Malformed("color")),
        })
    }

    fn style(&mut self) -> Result<Style, FrameError> {
        let fg = self.color()?;
        let bg = self.color()?;
        let bits = self.byte()?;
        let attributes = ATTRIBUTES
            .iter()
            .enumerate()
            .filter(|(i, _)| bits & 1 << i != 0)
            .fold(Attributes::NONE, |acc, (_, a)| acc | *a);
        Ok(Style { fg, bg, attributes })
    }

    fn role(&mut self) -> Result<SurfaceRole, FrameError> {
        Ok(match self.byte()? {
            1 => SurfaceRole::EditorPane {
                view_id: self.uint()?,
                focused: self.byte()? != 0,
            },
            2 => SurfaceRole::Statusline,
            3 => SurfaceRole::Cmdline,
            4 => SurfaceRole::Dock {
                panel_id: self.uint()?,
                side: match self.byte()? {
                    0 => Side::Bottom,
                    1 => Side::Left,
                    2 => Side::Right,
                    _ => return Err(FrameError::Malformed("dock side")),
                },
            },
            5 => {
                let float_id = self.uint()?;
                let title = self.string()?.to_owned();
                let mut f = [0f32; 4];
                for x in &mut f {
                    let b = self.take(4)?;
                    *x = f32::from_bits(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                }
                SurfaceRole::Float {
                    float_id,
                    title,
                    rect: ProportionalRect {
                        x_ratio: f[0],
                        y_ratio: f[1],
                        w_ratio: f[2],
                        h_ratio: f[3],
                        min_cols: self.u16()?,
                        min_rows: self.u16()?,
                        max_cols: self.u16()?,
                        max_rows: self.u16()?,
                    },
                }
            }
            6 => SurfaceRole::UiSurface {
                panel_id: self.uint()?,
            },
            7 => SurfaceRole::TerminalPane {
                term_id: self.uint()?,
            },
            8 => SurfaceRole::Chrome,
            _ => return Err(FrameError::Malformed("surface role")),
        })
    }

    fn row(&mut self) -> Result<Vec<Cell>, FrameError> {
        let runs = self.count()?;
        let mut cells = Vec::new();
        for _ in 0..runs {
            let style = self.style()?;
            let head = self.uint()?;
            let n = usize::try_from(head >> 2).map_err(|_| FrameError::Malformed("run"))?;
            if n == 0 || n > self.bytes.len() - self.at {
                return Err(FrameError::Malformed("run length"));
            }
            let (plain, disputed) = (head & 1 != 0, head & 2 != 0);
            cells.reserve(n);
            if plain {
                for &b in self.take(n)? {
                    if !b.is_ascii() {
                        return Err(FrameError::Malformed("ascii run"));
                    }
                    let mut buf = [0; 4];
                    cells.push(Cell {
                        symbol: CompactString::new(char::from(b).encode_utf8(&mut buf)),
                        style,
                        resync: false,
                        spill: 0,
                    });
                }
                continue;
            }
            for _ in 0..n {
                let symbol = CompactString::new(self.string()?);
                let (resync, spill) = if disputed {
                    (self.byte()? != 0, self.byte()?)
                } else {
                    (false, 0)
                };
                cells.push(Cell {
                    symbol,
                    style,
                    resync,
                    spill,
                });
            }
        }
        Ok(cells)
    }
}
