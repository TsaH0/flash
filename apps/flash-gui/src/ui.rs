//! GPU scene builder: Flash's `Grid` (the editor, its picker and its
//! command line, one look with the terminal's) inside the window's chrome,
//! the smooth cursor, and floating toasts, as instanced GPU primitives.

use std::num::NonZeroU8;
use std::time::Instant;

use flash_core::theme::{Attributes, Color, Style};
use flash_core::width::grapheme_width;
use flash_core::{Editor, ToastBorder, ToastIcons, ToastLevel, ToastPosition};
use flash_term::emit::{CursorState, Shape};
use flash_term::grid::{Block, Grid};
use unicode_segmentation::UnicodeSegmentation;

use crate::atlas::{CellMetrics, GlyphAtlas};
use crate::color::{
    ACCENT_GREEN_SRGB, ACCENT_RED_SRGB, ACCENT_SRGB, ACCENT_YELLOW_SRGB, DEFAULT_BG_SRGB,
    DEFAULT_FG_SRGB, GuiPalette, color_to_srgb, mix_rgba, resolve_bg, resolve_fg, rgba_from_srgb,
    with_alpha,
};
use crate::cursor::SmoothCursor;
use crate::gpu::{GlyphInstance, QuadInstance};

/// The cursor's colors: its fill, and the text in a block cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CursorColors {
    fill: [u8; 3],
    text: [u8; 3],
}

/// The theme's `ui.cursor`; what it leaves out is the page's colors
/// swapped, as a terminal's cursor.
fn cursor_colors(style: Style, default_fg: [u8; 3], default_bg: [u8; 3]) -> CursorColors {
    let (fill, text) = if style.attributes.contains(Attributes::REVERSE) {
        (style.fg, style.bg)
    } else {
        (style.bg, style.fg)
    };
    CursorColors {
        fill: color_to_srgb(fill, default_fg),
        text: color_to_srgb(text, default_bg),
    }
}

/// Cells the cursor covers: a block or an underline is as wide as the
/// character it is on.
fn cursor_cells(grid: &Grid, c: CursorState) -> u16 {
    if c.y >= grid.height() || c.x >= grid.width() {
        return 1;
    }
    let after = &grid.row(c.y)[usize::from(c.x) + 1..];
    1 + after.iter().take_while(|c| c.is_continuation()).count() as u16
}

/// The cursor's rectangle in `cell`; `cw` is one cell's width. Whole pixels
/// for the thin shapes, so that their edges are sharp.
fn cursor_rect(shape: Shape, [x, y, w, h]: [f32; 4], cw: f32) -> [f32; 4] {
    match shape {
        Shape::Block => [x, y, w, h],
        Shape::Bar => [x.round(), y, (cw * 0.15).round().max(2.0), h],
        Shape::Underline => {
            let t = (h * 0.08).round().max(2.0);
            [x, (y + h).round() - t, w, t]
        }
    }
}

/// Display cells of one grapheme in UI overlays (control chars take 1 cell).
#[inline]
fn overlay_cells(g: &str) -> usize {
    if g.len() == 1 {
        let b = g.as_bytes()[0];
        if (0x20..=0x7E).contains(&b) {
            return 1;
        }
    }
    if g.chars().any(char::is_control) {
        1
    } else {
        grapheme_width(g, 0, NonZeroU8::MIN)
    }
}

/// The glyph drawn for one grapheme in UI overlays: `None` for a blank
/// (space, tab) or a zero-width cluster, U+FFFD for a control character.
#[inline]
fn overlay_symbol(g: &str) -> Option<&str> {
    if g == " " || g == "\t" || overlay_cells(g) == 0 {
        None
    } else if g.chars().any(char::is_control) {
        Some("\u{fffd}")
    } else {
        Some(g)
    }
}

/// Whether `s` takes at most `max_cols` overlay cells: reads only as far
/// as the columns go, so a megabyte line costs what is shown.
fn overlay_fits(s: &str, max_cols: usize) -> bool {
    let mut cols = 0usize;
    for g in s.graphemes(true) {
        cols += overlay_cells(g);
        if cols > max_cols {
            return false;
        }
    }
    true
}

/// Total display column width of `s` for UI overlays.
fn overlay_width(s: &str) -> usize {
    s.graphemes(true).map(overlay_cells).sum()
}

/// The GUI's window chrome around the editor grid: a cell of padding
/// above it and at each side, so the text does not touch the window's
/// edges (the document's name is in the OS window title, not drawn).
/// Both grid sizing and drawing use it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chrome {
    /// Padding left (and right) of the grid, in physical pixels.
    pub left: f32,
    /// Padding above the grid, in physical pixels: the same as `left`.
    pub top: f32,
}

impl Chrome {
    pub fn for_metrics(m: CellMetrics) -> Self {
        Self {
            left: m.width.round(),
            top: m.width.round(),
        }
    }
}

/// Relative luminance of an sRGB color, for contrast choices.
fn luminance(c: [u8; 3]) -> f32 {
    use crate::color::srgb_to_linear;
    0.2126 * srgb_to_linear(c[0]) + 0.7152 * srgb_to_linear(c[1]) + 0.0722 * srgb_to_linear(c[2])
}

/// WCAG contrast ratio of two sRGB colors.
fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The text color of a status-line cell drawn flat on `bar` (the GUI draws
/// no badge backgrounds there): the cell's foreground, or its background
/// when that reads better on the bar. A badge's dark text on its bright
/// fill (`NORMAL` on pink) becomes pink text, so the plugin's colors stay.
fn flat_status_fg(fg: [u8; 3], bg: Option<[u8; 3]>, bar: [u8; 3]) -> [u8; 3] {
    match bg {
        Some(bg) if contrast(bg, bar) > contrast(fg, bar) => bg,
        _ => fg,
    }
}

/// The row the GUI draws as a flat bar (no badge fills, the window's
/// width, a hairline above), when the classic look's status line is the
/// last of `rows`. `None` in the Flash 2.0 look: with the echo area, or a
/// minibuffer (picker or command line) at the bottom, the mode-line and
/// the rows under it are drawn from their cells' own colors, as in the
/// terminal.
fn flat_status_row(editor: &flash_core::Editor, rows: u16) -> Option<u16> {
    if rows == 0 || editor.echo_area() {
        return None;
    }
    let minibuffer_picker =
        editor.picker().is_some() && editor.picker_appearance().is_some_and(|a| a.minibuffer());
    let minibuffer_prompt = editor
        .prompt()
        .and_then(|p| editor.cmdline_appearance(p))
        .is_some_and(|a| a.minibuffer());
    (!minibuffer_picker && !minibuffer_prompt).then(|| rows - 1)
}

/// A cell's effective foreground and its background if it has one of its
/// own (`REVERSE` swaps them, as when drawn).
fn status_cell_colors(
    style: flash_core::theme::Style,
    default_fg: [u8; 3],
    default_bg: [u8; 3],
) -> ([u8; 3], Option<[u8; 3]>) {
    let fg = color_to_srgb(style.fg, default_fg);
    if style.attributes.contains(Attributes::REVERSE) {
        (color_to_srgb(style.bg, default_bg), Some(fg))
    } else if style.bg == Color::Reset {
        (fg, None)
    } else {
        (fg, Some(color_to_srgb(style.bg, default_bg)))
    }
}

/// The focused view's rectangle on the grid (a tile or a panel's pane).
fn focused_rect(editor: &Editor) -> Option<flash_core::Rect> {
    let focus = editor.focus()?;
    editor
        .tiles()
        .iter()
        .chain(editor.panel_panes())
        .find(|(v, _)| *v == focus)
        .map(|&(_, r)| r)
}

const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const UP: u8 = 4;
const DOWN: u8 = 8;

/// A box-drawing character's arms (which cell edges its lines reach) and
/// whether it is heavy (double lines are drawn heavy); `None` for any
/// other symbol. Rounded corners are drawn square.
fn box_arms(sym: &str) -> Option<(u8, bool)> {
    let mut chars = sym.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(match c {
        '─' => (LEFT | RIGHT, false),
        '━' | '═' => (LEFT | RIGHT, true),
        '│' => (UP | DOWN, false),
        '┃' | '║' => (UP | DOWN, true),
        '┌' | '╭' => (RIGHT | DOWN, false),
        '┏' | '╔' => (RIGHT | DOWN, true),
        '┐' | '╮' => (LEFT | DOWN, false),
        '┓' | '╗' => (LEFT | DOWN, true),
        '└' | '╰' => (RIGHT | UP, false),
        '┗' | '╚' => (RIGHT | UP, true),
        '┘' | '╯' => (LEFT | UP, false),
        '┛' | '╝' => (LEFT | UP, true),
        '├' => (UP | DOWN | RIGHT, false),
        '┣' | '╠' => (UP | DOWN | RIGHT, true),
        '┤' => (UP | DOWN | LEFT, false),
        '┫' | '╣' => (UP | DOWN | LEFT, true),
        '┬' => (LEFT | RIGHT | DOWN, false),
        '┳' | '╦' => (LEFT | RIGHT | DOWN, true),
        '┴' => (LEFT | RIGHT | UP, false),
        '┻' | '╩' => (LEFT | RIGHT | UP, true),
        '┼' => (LEFT | RIGHT | UP | DOWN, false),
        '╋' | '╬' => (LEFT | RIGHT | UP | DOWN, true),
        _ => return None,
    })
}

/// Reusable per-frame instance buffers (base canvas + floating overlay layer).
pub struct SceneBuilder {
    pub base_quads: Vec<QuadInstance>,
    pub base_glyphs: Vec<GlyphInstance>,
    pub overlay_quads: Vec<QuadInstance>,
    pub overlay_glyphs: Vec<GlyphInstance>,
    pub cursor: SmoothCursor,
    pub clear_color: [f32; 4],
    allow_animate: bool,
}

/// How far a block's frame reaches into the lines above and below it, in
/// cell heights.
const BLOCK_PADDING: f32 = 0.18;

/// The corner radius of a block's frame, in pixels.
const BLOCK_RADIUS: f32 = 8.0;

impl SceneBuilder {
    pub fn new(animate_cursor: bool) -> Self {
        Self {
            base_quads: Vec::with_capacity(4096),
            base_glyphs: Vec::with_capacity(8192),
            overlay_quads: Vec::with_capacity(512),
            overlay_glyphs: Vec::with_capacity(2048),
            cursor: SmoothCursor::new(animate_cursor),
            clear_color: rgba_from_srgb(DEFAULT_BG_SRGB, 1.0),
            allow_animate: animate_cursor,
        }
    }

    /// Rebuilds the GPU scene for the current frame. Returns `true` if cursor
    /// spring animation is still active and needs another frame.
    #[expect(
        clippy::too_many_arguments,
        reason = "drawing needs the geometry, the style and the atlas"
    )]
    pub fn build(
        &mut self,
        editor: &Editor,
        grid: &Grid,
        grid_cursor: Option<CursorState>,
        viewport: (u32, u32),
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        now: Instant,
    ) -> bool {
        let generation = atlas.generation();
        let animating = self.build_once(editor, grid, grid_cursor, viewport, atlas, queue, now);
        if atlas.generation() == generation {
            return animating;
        }
        // The atlas filled up and was cleared mid-frame: glyphs placed
        // before that point at erased texels. Built again, the frame's
        // glyphs fit (a cleared atlas holds far more than one screen).
        self.build_once(editor, grid, grid_cursor, viewport, atlas, queue, now)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "drawing needs the geometry, the style and the atlas"
    )]
    fn build_once(
        &mut self,
        editor: &Editor,
        grid: &Grid,
        grid_cursor: Option<CursorState>,
        viewport: (u32, u32),
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        now: Instant,
    ) -> bool {
        self.base_quads.clear();
        self.base_glyphs.clear();
        self.overlay_quads.clear();
        self.overlay_glyphs.clear();

        let ui = *editor.theme().ui();
        let default_fg = color_to_srgb(ui.text.fg, DEFAULT_FG_SRGB);
        let default_bg = color_to_srgb(ui.text.bg, DEFAULT_BG_SRGB);
        let palette = GuiPalette::from_theme(default_bg, default_fg);
        self.clear_color = rgba_from_srgb(default_bg, 1.0);

        let metrics = atlas.metrics();
        let cw = metrics.width;
        let ch = metrics.height;
        let vw = viewport.0 as f32;
        let vh = viewport.1 as f32;

        // 0. Window chrome: the grid is inset by a cell of padding above
        // and at each side. Every grid position below is offset by it.
        let chrome = Chrome::for_metrics(metrics);
        let (ox, oy) = (chrome.left, chrome.top);

        // 1. Base editor grid with horizontal background-run coalescing.
        let cols = grid.width();
        let rows = grid.height();
        // The rows under the views start here (the status line's); the
        // classic look's status line is drawn as a flat bar.
        let status_row = rows.saturating_sub(editor.bottom_rows());
        let flat_row = flat_status_row(editor, rows);
        let picker_open = editor.picker().is_some();
        let prompt_open = editor.prompt().is_some();

        // A soft highlight under the cursor's row, across its pane (the
        // grid has one already where the `cursor-line` option is on).
        if !picker_open
            && !prompt_open
            && let Some(c) = grid_cursor
            && let Some(rect) = focused_rect(editor)
            && (rect.y..rect.y.saturating_add(rect.height)).contains(&c.y)
            && c.y < status_row
            && !editor
                .focus()
                .and_then(|v| editor.view(v))
                .is_some_and(|v| v.options().cursor_line)
        {
            self.base_quads.push(QuadInstance::solid(
                ox + f32::from(rect.x) * cw,
                oy + f32::from(c.y) * ch,
                f32::from(rect.width) * cw,
                ch,
                rgba_from_srgb(palette.surface, 1.0),
            ));
        }

        for y in 0..rows {
            let row = grid.row(y);
            let py = oy + y as f32 * ch;
            let is_status = flat_row == Some(y);

            // A flat bar under the bottom status line, the window's width.
            if is_status {
                self.base_quads.push(QuadInstance::solid(
                    0.0,
                    py,
                    vw,
                    (vh - py).max(ch),
                    rgba_from_srgb(palette.surface, 1.0),
                ));
            }

            let mut run_start: Option<(u16, [f32; 4])> = None;
            for x in 0..cols {
                let cell = &row[usize::from(x)];
                // The status bar is flat: its badges' fills become their
                // text's color (`flat_status_fg`), not boxes.
                let is_default_bg = is_status
                    || (cell.style.bg == Color::Reset
                        && !cell.style.attributes.contains(Attributes::REVERSE));

                if is_default_bg {
                    if let Some((sx, sbg)) = run_start.take() {
                        self.base_quads.push(QuadInstance::solid(
                            ox + sx as f32 * cw,
                            py,
                            f32::from(x - sx) * cw,
                            ch,
                            sbg,
                        ));
                    }
                    continue;
                }

                let bg = resolve_bg(cell.style, default_fg, default_bg);
                match run_start {
                    Some((_, sbg)) if sbg == bg => {}
                    Some((sx, sbg)) => {
                        self.base_quads.push(QuadInstance::solid(
                            ox + sx as f32 * cw,
                            py,
                            f32::from(x - sx) * cw,
                            ch,
                            sbg,
                        ));
                        run_start = Some((x, bg));
                    }
                    None => {
                        run_start = Some((x, bg));
                    }
                }
            }
            if let Some((sx, sbg)) = run_start {
                self.base_quads.push(QuadInstance::solid(
                    ox + sx as f32 * cw,
                    py,
                    f32::from(cols - sx) * cw,
                    ch,
                    sbg,
                ));
            }
        }

        // The framed blocks of lines: over the cells' backgrounds, under the
        // text and the cursor.
        for block in &grid.blocks {
            self.draw_block(block, cols, (ox, oy), (cw, ch), &palette, default_bg);
        }

        // 2. The cursor: over the cells' backgrounds, under the text. The
        // picker's query and the prompt have it too: they are in the grid.
        let cursor_cell = cursor_colors(ui.cursor, default_fg, default_bg);
        let mut animating = false;
        if let Some(c) = grid_cursor {
            let cells = cursor_cells(grid, c);
            let [x, y, w, h] = cursor_rect(
                c.shape,
                [
                    ox + f32::from(c.x) * cw,
                    oy + f32::from(c.y) * ch,
                    cw * f32::from(cells),
                    ch,
                ],
                cw,
            );
            let color = rgba_from_srgb(cursor_cell.fill, 1.0);
            self.cursor
                .set_enabled(self.allow_animate && editor.gui_cursor_animation());
            self.cursor.set_target_at([x, y, w, h], (cw, ch), now);
            animating = self.cursor.step(now);
            if let Some(corners) = self.cursor.trail() {
                self.base_quads.push(QuadInstance::polygon(corners, color));
            }
            self.base_quads.push(QuadInstance::solid(x, y, w, h, color));
        } else {
            self.cursor.reset();
        }
        let block_cursor = grid_cursor.filter(|c| c.shape == Shape::Block);

        for y in 0..rows {
            let row = grid.row(y);
            let py = oy + y as f32 * ch;
            let is_status = flat_row == Some(y);
            for x in 0..cols {
                let cell = &row[usize::from(x)];
                if cell.is_continuation() {
                    continue;
                }
                let attrs = cell.style.attributes;
                let has_ul = attrs.contains(Attributes::UNDERLINE);
                let has_st = attrs.contains(Attributes::STRIKE);
                let sym = cell.symbol.as_str();
                let has_glyph = !sym.is_empty() && sym != " ";
                if !has_ul && !has_st && !has_glyph {
                    continue;
                }

                let px = ox + x as f32 * cw;
                let fg = if block_cursor.is_some_and(|c| (c.x, c.y) == (x, y)) {
                    rgba_from_srgb(cursor_cell.text, 1.0)
                } else if is_status {
                    let (fg, bg) = status_cell_colors(cell.style, default_fg, default_bg);
                    rgba_from_srgb(flat_status_fg(fg, bg, palette.surface), 1.0)
                } else {
                    resolve_fg(cell.style, default_fg, default_bg)
                };

                if has_ul || has_st {
                    // Span continuation cells so wide characters (CJK/emoji) get full-width lines.
                    let span_cells = 1 + row[usize::from(x) + 1..]
                        .iter()
                        .take_while(|c| c.is_continuation())
                        .count();
                    let line_w = cw * span_cells as f32;
                    if has_ul {
                        let ul_y = (py + metrics.baseline + 2.0).min(py + ch - 1.5);
                        self.base_quads
                            .push(QuadInstance::solid(px, ul_y, line_w, 1.5, fg));
                    }
                    if has_st {
                        let st_y = py + ch * 0.5;
                        self.base_quads
                            .push(QuadInstance::solid(px, st_y, line_w, 1.5, fg));
                    }
                }

                if !has_glyph {
                    continue;
                }
                // Box drawing as solid lines across the whole cell: glyphs
                // leave gaps between the GUI's taller rows.
                if let Some((arms, heavy)) = box_arms(sym) {
                    self.push_box(arms, heavy, [px, py, cw, ch], fg);
                    continue;
                }
                let bold = attrs.contains(Attributes::BOLD);
                let italic = attrs.contains(Attributes::ITALIC);
                if let Some(entry) = atlas.get_or_rasterize(queue, sym, bold, italic) {
                    self.base_glyphs.push(GlyphInstance::new(
                        [
                            px + entry.offset_x,
                            py + entry.offset_y,
                            entry.width,
                            entry.height,
                        ],
                        entry.uv,
                        fg,
                        entry.is_color,
                    ));
                }
            }
        }

        // Crisp 1px top hairline over the statusline (drawn after cell backgrounds so it stays visible).
        if let Some(row) = flat_row {
            self.base_quads.push(QuadInstance::solid(
                0.0,
                oy + row as f32 * ch,
                vw,
                1.0,
                rgba_from_srgb(palette.border, 0.78),
            ));
        }

        // 3. Floating Toasts (rounded notification cards, below the top padding).
        if !editor.toasts().is_empty() {
            self.draw_floating_toasts(
                editor,
                (vw, vh),
                chrome.top,
                &palette,
                default_fg,
                atlas,
                queue,
            );
        }

        // The picker and the command line are in the grid (drawn above),
        // one look with the terminal's; plugins customize the command line.

        animating
    }

    /// A block of lines as a card: a frame with rounded corners round them,
    /// and its header as a bar. Where the block goes on past the view, the
    /// frame is open.
    fn draw_block(
        &mut self,
        block: &Block,
        cols: u16,
        (ox, oy): (f32, f32),
        (cw, ch): (f32, f32),
        palette: &GuiPalette,
        default_bg: [u8; 3],
    ) {
        // Into the blank lines above and below, and the window's padding.
        let pad = (ch * BLOCK_PADDING).round();
        let starts = block.header > 0;
        let (x, right) = (block.x, block.x + block.width);
        let left = ox + f32::from(x) * cw - if x == 0 { cw * 0.4 } else { 0.0 };
        let right = ox + f32::from(right) * cw + if right >= cols { cw * 0.4 } else { 0.0 };
        let over = if starts && block.above { pad } else { 0.0 };
        let under = if block.ends && block.below { pad } else { 0.0 };
        let top = oy + f32::from(block.y) * ch - over;
        let bottom = oy + f32::from(block.y + block.height) * ch + under;
        let (left, right) = (left.round(), right.round());
        let (top, bottom) = (top.round(), bottom.round());
        let (w, h) = (right - left, bottom - top);
        let border = rgba_from_srgb(palette.border, 1.0);
        if starts {
            let bar = rgba_from_srgb(color_to_srgb(block.style.bg, palette.elevated), 1.0);
            let bar_h = (f32::from(block.header) * ch + over).min(h);
            // Rounded at the top only: its bottom corners are filled in.
            self.base_quads.push(QuadInstance::rounded(
                left,
                top,
                w,
                bar_h,
                bar,
                BLOCK_RADIUS,
            ));
            if bar_h < h {
                let r = BLOCK_RADIUS.min(bar_h);
                self.base_quads
                    .push(QuadInstance::solid(left, top + bar_h - r, w, r, bar));
                self.base_quads
                    .push(QuadInstance::solid(left, top + bar_h - 1.0, w, 1.0, border));
            }
        }
        if starts && block.ends {
            self.base_quads.push(QuadInstance::panel(
                left,
                top,
                w,
                h,
                rgba_from_srgb(default_bg, 0.0),
                border,
                BLOCK_RADIUS,
                1.0,
                0.0,
                0.0,
            ));
            return;
        }
        let mut line = |x, y, w, h| {
            self.base_quads
                .push(QuadInstance::solid(x, y, w, h, border));
        };
        // Open above or below: below a header its corners are the bar's.
        let from = if starts { top + BLOCK_RADIUS } else { top };
        let to = if block.ends { bottom - 1.0 } else { bottom };
        line(left, from, 1.0, to - from);
        line(right - 1.0, from, 1.0, to - from);
        if block.ends {
            line(left, bottom - 1.0, w, 1.0);
        }
    }

    /// A box-drawing cell's lines: from the cell's center to each edge in
    /// `arms` ([`LEFT`] … [`DOWN`]), pixel-snapped, thicker when `heavy`.
    fn push_box(&mut self, arms: u8, heavy: bool, [x, y, w, h]: [f32; 4], color: [f32; 4]) {
        let t = (w * 0.09).round().max(1.0) * if heavy { 2.0 } else { 1.0 };
        let cx = (x + (w - t) * 0.5).round();
        let cy = (y + (h - t) * 0.5).round();
        let (right, bottom) = (x + w, y + h);
        if arms & LEFT != 0 {
            self.base_quads
                .push(QuadInstance::solid(x, cy, cx + t - x, t, color));
        }
        if arms & RIGHT != 0 {
            self.base_quads
                .push(QuadInstance::solid(cx, cy, right - cx, t, color));
        }
        if arms & UP != 0 {
            self.base_quads
                .push(QuadInstance::solid(cx, y, t, cy + t - y, color));
        }
        if arms & DOWN != 0 {
            self.base_quads
                .push(QuadInstance::solid(cx, cy, t, bottom - cy, color));
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "drawing needs the geometry, the style and the atlas"
    )]
    fn draw_bordered_card(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        bg: [f32; 4],
        border_col: [f32; 4],
        accent: [f32; 4],
        radius: f32,
        border_w: f32,
        is_double: bool,
        shadow_blur: f32,
        shadow_alpha: f32,
    ) {
        self.overlay_quads.push(QuadInstance::panel(
            x,
            y,
            w,
            h,
            bg,
            border_col,
            radius,
            border_w,
            shadow_blur,
            shadow_alpha,
        ));
        if is_double && w > 12.0 && h > 12.0 {
            self.overlay_quads.push(QuadInstance::panel(
                x + 3.5,
                y + 3.5,
                w - 7.0,
                h - 7.0,
                [0.0, 0.0, 0.0, 0.0],
                with_alpha(accent, 0.42),
                (radius - 3.0).max(2.0),
                1.0,
                0.0,
                0.0,
            ));
        }
    }

    /// Renders floating notification toast cards at the configured `toast-position`,
    /// with severity icon badges, optional titles, and configurable borders.
    #[expect(
        clippy::too_many_arguments,
        reason = "drawing needs the geometry, the style and the atlas"
    )]
    fn draw_floating_toasts(
        &mut self,
        editor: &Editor,
        (vw, vh): (f32, f32),
        top_inset: f32,
        palette: &GuiPalette,
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let pad_x = 14.0;
        let pad_y = 8.0;
        let gap = 8.0;
        let stripe_w = 3.0;
        let pos = editor.toast_position();
        let icons_mode = editor.toast_icons();
        let (radius, border_w, is_double) = match editor.toast_border() {
            ToastBorder::Auto | ToastBorder::Rounded => (10.0, 1.15, false),
            ToastBorder::Single => (3.0, 1.1, false),
            ToastBorder::Double => (8.0, 1.35, true),
            ToastBorder::Heavy => (6.0, 2.2, false),
            ToastBorder::None => (10.0, 0.0, false),
        };
        let top_floor = top_inset + 10.0;
        // Above the rows under the views (the status line, and the echo
        // area under it while `echo-area` is on).
        let under = m.height * f32::from(editor.bottom_rows());
        let mut cursor_y = match pos {
            ToastPosition::BottomRight | ToastPosition::BottomLeft => vh - under - 16.0,
            ToastPosition::TopRight | ToastPosition::TopLeft | ToastPosition::TopCenter => {
                top_floor
            }
        };

        for toast in editor.toasts().iter().rev() {
            let level = toast.level.unwrap_or(ToastLevel::Info);
            let show_icon = match icons_mode {
                ToastIcons::On | ToastIcons::Auto => true,
                ToastIcons::Off => false,
            };
            let title_text = toast.title.as_deref().unwrap_or("");
            let has_title = !title_text.is_empty();
            let icon_w = if show_icon { m.width * 2.2 } else { 0.0 };
            let title_w = if has_title {
                (overlay_width(title_text) as f32 + 1.5) * m.width
            } else {
                0.0
            };
            let max_body_w = (vw * 0.48).max(m.width * 16.0);
            let text_w = (overlay_width(&toast.text) as f32 * m.width).min(max_body_w);
            let card_w = (icon_w + title_w + text_w + pad_x * 2.0 + stripe_w + 6.0).min(vw - 24.0);
            let card_h = m.height + pad_y * 2.0;

            let y = match pos {
                ToastPosition::BottomRight | ToastPosition::BottomLeft => {
                    let top = cursor_y - card_h;
                    if top < top_floor {
                        break;
                    }
                    cursor_y = top - gap;
                    top
                }
                ToastPosition::TopRight | ToastPosition::TopLeft | ToastPosition::TopCenter => {
                    if cursor_y + card_h > vh - under - 12.0 {
                        break;
                    }
                    let top = cursor_y;
                    cursor_y = top + card_h + gap;
                    top
                }
            };
            let x = match pos {
                ToastPosition::BottomRight | ToastPosition::TopRight => {
                    (vw - card_w - 16.0).max(12.0)
                }
                ToastPosition::BottomLeft | ToastPosition::TopLeft => 16.0,
                ToastPosition::TopCenter => ((vw - card_w) * 0.5).max(12.0),
            };

            let style = editor.scope_style(toast.scope);
            let fallback_accent = match level {
                ToastLevel::Success => ACCENT_GREEN_SRGB,
                ToastLevel::Warning => ACCENT_YELLOW_SRGB,
                ToastLevel::Error => ACCENT_RED_SRGB,
                ToastLevel::Info | ToastLevel::Progress => ACCENT_SRGB,
            };
            let accent_srgb = color_to_srgb(style.fg, fallback_accent);
            let accent = rgba_from_srgb(accent_srgb, 0.80);
            // Opaque: in linear light a few percent of bright text behind a dark
            // card shows plainly once encoded to sRGB.
            let bg = with_alpha(
                mix_rgba(rgba_from_srgb(palette.elevated, 1.0), accent, 0.08),
                1.0,
            );
            self.draw_bordered_card(
                x,
                y,
                card_w,
                card_h,
                bg,
                with_alpha(accent, 0.55),
                accent,
                radius,
                border_w,
                is_double,
                18.0,
                0.44,
            );
            // Crisp left accent stripe inside the toast card.
            self.overlay_quads.push(QuadInstance::rounded(
                x + 4.0,
                y + 5.0,
                stripe_w,
                card_h - 10.0,
                rgba_from_srgb(accent_srgb, 0.96),
                1.5,
            ));

            let mut tx = x + pad_x + stripe_w + 2.0;
            let ty = y + pad_y;
            if show_icon {
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    tx,
                    ty,
                    icon_w,
                    level.icon(),
                    rgba_from_srgb(accent_srgb, 1.0),
                    true,
                    false,
                );
                tx += icon_w;
            }
            if has_title {
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    tx,
                    ty,
                    title_w,
                    title_text,
                    rgba_from_srgb(accent_srgb, 1.0),
                    true,
                    false,
                );
                tx += title_w;
            }
            let body_avail = (x + card_w - pad_x - tx).max(m.width * 4.0);
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                tx,
                ty,
                body_avail,
                &toast.text,
                rgba_from_srgb(default_fg, 1.0),
                false,
                false,
            );
        }
    }
}

/// Draws a single-line string into `glyphs` using display column widths,
/// sanitizing control chars and returning the final `x` position.
#[expect(
    clippy::too_many_arguments,
    reason = "drawing needs the geometry, the style and the atlas"
)]
fn draw_str_overlay(
    glyphs: &mut Vec<GlyphInstance>,
    atlas: &mut GlyphAtlas,
    queue: &wgpu::Queue,
    x0: f32,
    y: f32,
    max_w: f32,
    text: &str,
    color: [f32; 4],
    bold: bool,
    italic: bool,
) -> f32 {
    let cw = atlas.metrics().width;
    let max_cols = (max_w / cw).floor().max(0.0) as usize;
    if max_cols == 0 {
        return x0;
    }
    let fits = overlay_fits(text, max_cols);
    let limit = if fits {
        max_cols
    } else {
        max_cols.saturating_sub(1)
    };
    let mut x = x0;
    let mut col = 0usize;
    for g in text.graphemes(true) {
        let cells = overlay_cells(g);
        if col + cells > limit {
            break;
        }
        if let Some(sym) = overlay_symbol(g)
            && let Some(entry) = atlas.get_or_rasterize(queue, sym, bold, italic)
        {
            glyphs.push(GlyphInstance::new(
                [
                    x + entry.offset_x,
                    y + entry.offset_y,
                    entry.width,
                    entry.height,
                ],
                entry.uv,
                color,
                entry.is_color,
            ));
        }
        x += cw * cells as f32;
        col += cells;
    }
    if !fits && let Some(entry) = atlas.get_or_rasterize(queue, "…", bold, italic) {
        glyphs.push(GlyphInstance::new(
            [
                x + entry.offset_x,
                y + entry.offset_y,
                entry.width,
                entry.height,
            ],
            entry.uv,
            color,
            entry.is_color,
        ));
        x += cw;
    }
    x
}

#[cfg(test)]
mod tests {
    use flash_core::theme::{Attributes, Color, Style};
    use flash_term::emit::Shape;

    use super::{
        Block, CursorColors, GuiPalette, SceneBuilder, cursor_colors, cursor_rect, overlay_cells,
        overlay_fits, overlay_symbol, overlay_width,
    };

    #[test]
    fn the_cursor_takes_the_themes_colors() {
        let (fg, bg) = ([200; 3], [10; 3]);
        let themed = Style {
            fg: Color::Rgb(1, 2, 3),
            bg: Color::Rgb(4, 5, 6),
            ..Style::default()
        };
        let want = CursorColors {
            fill: [4, 5, 6],
            text: [1, 2, 3],
        };
        assert_eq!(cursor_colors(themed, fg, bg), want);
        // Without colors, and as plain reverse video: the page's, swapped.
        let swapped = CursorColors { fill: fg, text: bg };
        assert_eq!(cursor_colors(Style::default(), fg, bg), swapped);
        let reverse = Style {
            attributes: Attributes::REVERSE,
            ..Style::default()
        };
        assert_eq!(cursor_colors(reverse, fg, bg), swapped);
    }

    /// A card reaches into the rows beside it only where its view has them,
    /// and is framed whole only when all of it shows.
    #[test]
    fn a_block_is_framed_within_its_view() {
        let whole = Block {
            x: 0,
            y: 2,
            width: 20,
            height: 4,
            header: 1,
            ends: true,
            above: true,
            below: true,
            style: Style::default(),
        };
        let quads = |block: &Block| {
            let mut scene = SceneBuilder::new(false);
            let palette = GuiPalette::from_theme([0; 3], [255; 3]);
            scene.draw_block(block, 40, (8.0, 8.0), (10.0, 20.0), &palette, [0; 3]);
            scene.base_quads
        };
        // The top and bottom of all that is drawn.
        let extent = |block: &Block| {
            quads(block).iter().fold((f32::MAX, 0.0_f32), |(a, b), q| {
                (a.min(q.rect[1]), b.max(q.rect[1] + q.rect[3]))
            })
        };
        let framed = |block: &Block| quads(block).iter().any(|q| q.params[1] > 0.0);
        assert_eq!(extent(&whole), (44.0, 132.0));
        assert!(framed(&whole));
        let tight = Block {
            above: false,
            below: false,
            ..whole
        };
        assert_eq!(extent(&tight), (48.0, 128.0));
        let middle = Block {
            header: 0,
            ends: false,
            ..whole
        };
        assert_eq!(extent(&middle), (48.0, 128.0));
        assert!(!framed(&middle));
    }

    #[test]
    fn a_block_cursor_fills_its_cell() {
        let cell = [30.5, 40.0, 10.0, 24.0];
        assert_eq!(cursor_rect(Shape::Block, cell, 10.0), cell);
        assert_eq!(cursor_rect(Shape::Bar, cell, 10.0), [31.0, 40.0, 2.0, 24.0]);
        assert_eq!(
            cursor_rect(Shape::Underline, cell, 10.0),
            [30.5, 62.0, 10.0, 2.0]
        );
    }

    #[test]
    fn overlay_widths_are_display_cells() {
        assert_eq!(overlay_width("abc"), 3);
        assert_eq!(overlay_width("日本"), 4, "wide characters take two cells");
        assert_eq!(overlay_width("e\u{301}"), 1, "a cluster is one cell");
        // Control characters are drawn as one replacement cell.
        assert_eq!(overlay_cells("\t"), 1);
        assert_eq!(overlay_cells("\u{1b}"), 1);
        assert_eq!(overlay_width("Tab ↹"), 5);
    }

    #[test]
    fn overlay_symbols_blank_tabs_and_replace_controls() {
        assert_eq!(overlay_symbol("a"), Some("a"));
        assert_eq!(overlay_symbol(" "), None);
        assert_eq!(overlay_symbol("\t"), None, "a tab is blank, not U+FFFD");
        assert_eq!(overlay_symbol("\u{1b}"), Some("\u{fffd}"));
        assert_eq!(overlay_symbol("\u{200b}"), None, "zero width");
    }

    #[test]
    fn overlay_fits_stops_at_the_columns() {
        assert!(overlay_fits("abcd", 4));
        assert!(!overlay_fits("abcde", 4));
        assert!(!overlay_fits("日本日", 5));
        assert!(overlay_fits("", 0));
    }
}

#[cfg(test)]
mod chrome_tests {
    use super::{Chrome, DOWN, LEFT, RIGHT, UP, box_arms, flat_status_fg, flat_status_row};

    /// The classic look's status line is a flat bar on the last row; the
    /// Flash 2.0 look's mode-line, echo area and minibuffer are not.
    #[test]
    fn only_the_classic_status_line_is_drawn_as_a_flat_bar() {
        let mut ed = flash_core::Editor::new(80, 24);
        assert_eq!(flat_status_row(&ed, 24), Some(23));
        ed.set_option_text(flash_core::Scope::Global, "echo-area", "true")
            .unwrap();
        assert_eq!(flat_status_row(&ed, 24), None, "the echo area");
        ed.set_option_text(flash_core::Scope::Global, "echo-area", "false")
            .unwrap();
        let owner = ed.new_owner("look").unwrap();
        ed.set_picker_appearance(
            owner,
            Some(flash_core::PickerAppearance {
                layout: Some("minibuffer".into()),
                ..Default::default()
            }),
        )
        .unwrap();
        assert_eq!(flat_status_row(&ed, 24), Some(23), "no picker open");
        assert_eq!(flat_status_row(&ed, 0), None);
    }

    #[test]
    fn box_drawing_is_lines_to_the_cell_edges() {
        assert_eq!(box_arms("│"), Some((UP | DOWN, false)));
        assert_eq!(box_arms("╭"), Some((RIGHT | DOWN, false)));
        assert_eq!(box_arms("┤"), Some((UP | DOWN | LEFT, false)));
        assert_eq!(box_arms("═"), Some((LEFT | RIGHT, true)));
        assert_eq!(box_arms("a"), None);
        assert_eq!(box_arms("│x"), None, "one character only");
    }
    use crate::atlas::CellMetrics;

    #[test]
    fn the_chrome_is_a_cell_of_padding_with_no_title_bar() {
        let m = CellMetrics {
            width: 9.6,
            height: 24.0,
            baseline: 17.0,
            font_size: 15.0,
        };
        assert_eq!(
            Chrome::for_metrics(m),
            Chrome {
                left: 10.0,
                top: 10.0
            }
        );
    }

    #[test]
    fn a_flat_badge_keeps_the_color_that_reads_on_the_bar() {
        let bar = [0x16, 0x19, 0x25];
        // Dark text on a pink badge (the mode): pink text.
        let pink = [235, 111, 146];
        assert_eq!(flat_status_fg([20, 24, 32], Some(pink), bar), pink);
        // Light text on a dark chip (the file name): the light text.
        let light = [230, 234, 242];
        assert_eq!(flat_status_fg(light, Some([42, 46, 58]), bar), light);
        // No fill: the text's own color.
        assert_eq!(flat_status_fg(light, None, bar), light);
    }
}
