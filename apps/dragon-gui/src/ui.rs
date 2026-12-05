//! Premium GPU scene builder: converts Dragon's `Grid`, Neovide-style smooth
//! cursor, configurable Command Line (`noice`, `flow`, `classic` with position,
//! border styles, and live typing suggestions), elevated Fuzzy Picker, and
//! floating Toasts into instanced GPU primitives.

use std::num::NonZeroU8;
use std::time::Instant;

use dragon_core::picker::{
    PREVIEW_MIN_WIDTH, PickTarget, Picker, PickerFrame, PickerItem, PickerKind, PickerStyle,
    Preview,
};
use dragon_core::syntax::SyntaxSpan;
use dragon_core::theme::{Attributes, Color, UiStyles};
use dragon_core::width::grapheme_width;
use dragon_core::{
    CmdlineAppearance, CmdlineBorder, CmdlinePosition, CmdlineStyle, CommandSuggestion, Direction,
    Document, Editor, ModeId, OptionId, OptionValue, Prompt, PromptKind, SuggestionKind, Text,
    ToastBorder, ToastIcons, ToastLevel, ToastPosition,
};
use dragon_term::emit::{CursorState, Shape};
use dragon_term::grid::Grid;
use unicode_segmentation::UnicodeSegmentation;

use crate::atlas::GlyphAtlas;
use crate::color::{
    ACCENT_ALT_SRGB, ACCENT_CYAN_SRGB, ACCENT_GREEN_SRGB, ACCENT_RED_SRGB, ACCENT_SRGB,
    ACCENT_YELLOW_SRGB, DEFAULT_BG_SRGB, DEFAULT_FG_SRGB, GuiPalette, color_to_srgb, mix_rgba,
    resolve_bg, resolve_fg, rgba_from_srgb, with_alpha,
};
use crate::cursor::SmoothCursor;
use crate::gpu::{GlyphInstance, QuadInstance};

/// The most suggestion rows shown; the list scrolls to the selected one.
const SUGGESTION_ROWS: usize = 8;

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

/// A yes/no prompt's question without its trailing `(y/n)`: the GUI shows
/// the answer keys as pills instead.
fn question_text(label: &str) -> &str {
    let t = label.trim_end();
    t.strip_suffix("(y/n)").unwrap_or(t).trim()
}

/// Reusable per-frame instance buffers (base canvas + floating overlay layer).
pub struct SceneBuilder {
    pub base_quads: Vec<QuadInstance>,
    pub base_glyphs: Vec<GlyphInstance>,
    pub overlay_quads: Vec<QuadInstance>,
    pub overlay_glyphs: Vec<GlyphInstance>,
    pub cursor: SmoothCursor,
    pub clear_color: [f32; 4],
}

impl SceneBuilder {
    pub fn new(animate_cursor: bool) -> Self {
        Self {
            base_quads: Vec::with_capacity(4096),
            base_glyphs: Vec::with_capacity(8192),
            overlay_quads: Vec::with_capacity(512),
            overlay_glyphs: Vec::with_capacity(2048),
            cursor: SmoothCursor::new(animate_cursor),
            clear_color: rgba_from_srgb(DEFAULT_BG_SRGB, 1.0),
        }
    }

    /// Rebuilds the GPU scene for the current frame. Returns `true` if cursor
    /// spring animation is still active and needs another frame.
    #[allow(clippy::too_many_arguments)]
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

    #[allow(clippy::too_many_arguments)]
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

        // 1. Base editor grid with horizontal background-run coalescing.
        let cols = grid.width();
        let rows = grid.height();
        let status_row = rows.saturating_sub(1);
        let status_py = status_row as f32 * ch;
        for y in 0..rows {
            let row = grid.row(y);
            let py = y as f32 * ch;

            // Elevated surface strip under the bottom statusline.
            if y == status_row {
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
                let is_default_bg = cell.style.bg == Color::Reset
                    && !cell.style.attributes.contains(Attributes::REVERSE);

                if is_default_bg {
                    if let Some((sx, sbg)) = run_start.take() {
                        self.base_quads.push(QuadInstance::solid(
                            sx as f32 * cw,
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
                            sx as f32 * cw,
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
                    sx as f32 * cw,
                    py,
                    f32::from(cols - sx) * cw,
                    ch,
                    sbg,
                ));
            }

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

                let px = x as f32 * cw;
                let fg = resolve_fg(cell.style, default_fg, default_bg);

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
        if rows > 0 {
            self.base_quads.push(QuadInstance::solid(
                0.0,
                status_py,
                vw,
                1.0,
                rgba_from_srgb(palette.border, 0.78),
            ));
        }

        // 2. Neovide-style smooth animated cursor on the editor canvas.
        let picker_open = editor.picker().is_some();
        let prompt_open = editor.prompt().is_some();
        let mut animating = false;
        if !picker_open
            && !prompt_open
            && let Some(c) = grid_cursor
        {
            let cx = f32::from(c.x) * cw;
            let cy = f32::from(c.y) * ch;
            let (target, cursor_srgb, fill_alpha, border_w, glow_blur) = match c.shape {
                Shape::Block => ([cx, cy, cw, ch], ACCENT_SRGB, 0.28, 1.5, 9.0),
                Shape::Bar => (
                    [cx, cy + 1.0, (cw * 0.22).max(2.2), ch - 2.0],
                    ACCENT_CYAN_SRGB,
                    0.96,
                    0.0,
                    6.0,
                ),
                Shape::Underline => (
                    [cx, cy + ch - 2.5, cw, 2.5],
                    ACCENT_YELLOW_SRGB,
                    0.95,
                    0.0,
                    5.0,
                ),
            };
            self.cursor.set_enabled(editor.gui_cursor_animation());
            self.cursor.set_target(target, (cw, ch));
            animating = self.cursor.step(now);
            let rect = self.cursor.rect();
            let cursor_col = rgba_from_srgb(cursor_srgb, fill_alpha);
            let cursor_border = rgba_from_srgb(cursor_srgb, 0.94);
            self.base_quads.push(QuadInstance::panel(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                cursor_col,
                cursor_border,
                3.0,
                border_w,
                glow_blur,
                0.34,
            ));
        }

        // 3. Floating Toasts (bottom-right rounded notification cards).
        if !editor.toasts().is_empty() {
            self.draw_floating_toasts(editor, (vw, vh), &palette, default_fg, atlas, queue);
        }

        // 4. Configurable command line with live suggestions.
        if let Some(prompt) = editor.prompt() {
            self.draw_cmdline(editor, prompt, (vw, vh), &palette, default_fg, atlas, queue);
        }

        // 5. Elevated Fuzzy Picker Modal.
        if let Some(picker) = editor.picker() {
            self.draw_floating_picker(
                editor,
                picker,
                (vw, vh),
                &ui,
                &palette,
                default_fg,
                default_bg,
                atlas,
                queue,
            );
        }

        animating
    }

    /// Resolves `(radius, border_width, is_double)` from `CmdlineBorder`.
    fn border_metrics(border: CmdlineBorder) -> (f32, f32, bool) {
        match border {
            CmdlineBorder::Rounded => (12.0, 1.35, false),
            CmdlineBorder::Single => (3.0, 1.25, false),
            CmdlineBorder::Double => (8.0, 1.5, true),
            CmdlineBorder::Heavy => (6.0, 2.5, false),
            CmdlineBorder::None => (10.0, 0.0, false),
        }
    }

    /// Renders the configurable Command Line (`noice`, `flow`, or `classic`)
    /// with selectable position, border style, and live typing suggestions.
    #[allow(clippy::too_many_arguments)]
    fn draw_cmdline(
        &mut self,
        editor: &Editor,
        prompt: &Prompt,
        (vw, vh): (f32, f32),
        palette: &GuiPalette,
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let appearance = editor.cmdline_appearance(prompt);
        let style = match appearance
            .as_ref()
            .and_then(CmdlineAppearance::resolved_style)
            .unwrap_or_else(|| editor.prompt_style(prompt.kind()))
        {
            // Prompts the cmdline plugin leaves unstyled (file names,
            // plugin input, confirmations) keep the native overlay.
            CmdlineStyle::Auto | CmdlineStyle::Noice => CmdlineStyle::Noice,
            other => other,
        };
        let (all, selected_index) = editor.command_suggestions();
        let total_suggestions = all.len();
        let max_rows = appearance
            .as_ref()
            .and_then(|a| a.max_suggestions)
            .map(|n| n.clamp(1, SUGGESTION_ROWS))
            .unwrap_or(SUGGESTION_ROWS);
        // A window of the list that keeps the selected suggestion in view.
        let first = selected_index.map_or(0, |i| (i + 1).saturating_sub(max_rows));
        let suggestions = &all[first.min(all.len())..all.len().min(first + max_rows)];
        let selected = selected_index.map(|i| i.saturating_sub(first));
        let border_kind = appearance
            .as_ref()
            .and_then(CmdlineAppearance::resolved_border)
            .unwrap_or_else(|| editor.cmdline_border());

        let (badge_icon, badge_text, badge_srgb) = match prompt.kind() {
            PromptKind::Command => (":", "CMD", ACCENT_SRGB),
            PromptKind::Search { backward: false } => ("/", "FIND", ACCENT_GREEN_SRGB),
            PromptKind::Search { backward: true } => ("?", "RFIND", ACCENT_ALT_SRGB),
            PromptKind::Regex(_) => (".*", "REGEX", ACCENT_ALT_SRGB),
            PromptKind::Shell(_) => ("!", "SHELL", ACCENT_YELLOW_SRGB),
            PromptKind::Open => (">", "OPEN", ACCENT_CYAN_SRGB),
            PromptKind::SaveAs(_) => ("+", "SAVE", ACCENT_GREEN_SRGB),
            k if k.is_question() => ("?", "CONFIRM", ACCENT_RED_SRGB),
            _ => (">", "INPUT", ACCENT_SRGB),
        };

        let m = atlas.metrics();
        let cw = m.width;
        let ch = m.height;
        let (radius, border_w, is_double) = Self::border_metrics(border_kind);

        match style {
            CmdlineStyle::Zed | CmdlineStyle::Minimal => {
                self.draw_minimal_cmdline(
                    prompt,
                    appearance.as_ref(),
                    (vw, vh),
                    style,
                    border_kind,
                    (&all, selected_index),
                    palette,
                    default_fg,
                    atlas,
                    queue,
                );
            }
            CmdlineStyle::Flow => {
                // Flow Control style: sleek wide top-anchored command palette + live drawer.
                let pad_x = (cw * 1.8).round();
                let bar_w = (vw * 0.76)
                    .clamp((60.0 * cw).min(vw - 24.0), (140.0 * cw).min(vw - 24.0))
                    .round();
                let bar_h = (ch * 2.15).round();
                let bar_x = ((vw - bar_w) * 0.5).round();
                let bar_y = 10.0;

                let sug_row_h = (ch * 1.45).round();
                let sug_h = if suggestions.is_empty() {
                    0.0
                } else {
                    suggestions.len() as f32 * sug_row_h + 14.0
                };
                let total_h = bar_h + sug_h;

                let bg = rgba_from_srgb(palette.surface, 1.0);
                let border_col = rgba_from_srgb(palette.border, 0.95);
                let accent = rgba_from_srgb(badge_srgb, 1.0);

                self.draw_bordered_card(
                    bar_x, bar_y, bar_w, total_h, bg, border_col, accent, radius, border_w,
                    is_double, 28.0, 0.54,
                );
                // Top subtle specular accent hairline.
                self.overlay_quads.push(QuadInstance::rounded(
                    bar_x + radius.max(4.0),
                    bar_y + 1.0,
                    (bar_w - radius.max(4.0) * 2.0).max(12.0),
                    1.5,
                    with_alpha(accent, 0.65),
                    1.0,
                ));

                self.draw_cmdline_input_row(
                    prompt,
                    (bar_x, bar_y, bar_w, bar_h, pad_x),
                    (badge_icon, badge_text, badge_srgb),
                    total_suggestions,
                    palette,
                    default_fg,
                    atlas,
                    queue,
                );

                if !suggestions.is_empty() {
                    // Divider under input bar.
                    self.overlay_quads.push(QuadInstance::solid(
                        bar_x + 2.0,
                        bar_y + bar_h,
                        bar_w - 4.0,
                        1.0,
                        rgba_from_srgb(palette.border, 0.8),
                    ));
                    self.draw_suggestions_list(
                        suggestions,
                        selected,
                        first,
                        total_suggestions,
                        (bar_x + 8.0, bar_y + bar_h + 6.0, bar_w - 16.0, sug_row_h),
                        badge_srgb,
                        palette,
                        default_fg,
                        atlas,
                        queue,
                    );
                }

                self.draw_cmdline_message(
                    editor,
                    bar_x,
                    bar_y + total_h + 8.0,
                    bar_w,
                    palette,
                    atlas,
                    queue,
                );
            }
            CmdlineStyle::Classic => {
                // Classic bottom-docked bar with rising suggestion popup above it.
                let bar_h = (ch * 1.55).round();
                let bar_y = vh - bar_h;
                let bg = rgba_from_srgb(palette.elevated, 1.0);
                let accent = rgba_from_srgb(badge_srgb, 1.0);
                self.overlay_quads
                    .push(QuadInstance::solid(0.0, bar_y, vw, bar_h, bg));
                self.overlay_quads.push(QuadInstance::solid(
                    0.0,
                    bar_y,
                    vw,
                    1.5,
                    with_alpha(accent, 0.72),
                ));
                self.draw_cmdline_input_row(
                    prompt,
                    (0.0, bar_y, vw, bar_h, cw * 1.4),
                    (badge_icon, badge_text, badge_srgb),
                    total_suggestions,
                    palette,
                    default_fg,
                    atlas,
                    queue,
                );
                if !suggestions.is_empty() {
                    let sug_w =
                        (vw * 0.55).clamp((44.0 * cw).min(vw - 24.0), (100.0 * cw).min(vw - 24.0));
                    let sug_row_h = (ch * 1.4).round();
                    let sug_h = suggestions.len() as f32 * sug_row_h + 14.0;
                    let sug_x = 12.0;
                    let sug_y = (bar_y - sug_h - 8.0).max(12.0);
                    self.draw_bordered_card(
                        sug_x,
                        sug_y,
                        sug_w,
                        sug_h,
                        rgba_from_srgb(palette.surface, 1.0),
                        rgba_from_srgb(palette.border, 0.95),
                        accent,
                        radius,
                        border_w,
                        is_double,
                        22.0,
                        0.46,
                    );
                    self.draw_suggestions_list(
                        suggestions,
                        selected,
                        first,
                        total_suggestions,
                        (sug_x + 8.0, sug_y + 7.0, sug_w - 16.0, sug_row_h),
                        badge_srgb,
                        palette,
                        default_fg,
                        atlas,
                        queue,
                    );
                }
            }
            CmdlineStyle::Noice | CmdlineStyle::Auto => {
                // Noice.nvim style: elevated floating card at configurable position + attached dropdown.
                let pos = editor.cmdline_position();
                let pad_x = (cw * 1.5).round();
                let card_w = match pos {
                    CmdlinePosition::TopRight => {
                        (vw * 0.42).clamp((44.0 * cw).min(vw - 24.0), (80.0 * cw).min(vw - 24.0))
                    }
                    _ => (vw * 0.58).clamp((56.0 * cw).min(vw - 24.0), (110.0 * cw).min(vw - 24.0)),
                }
                .round();
                let card_h = (ch * 2.05).round();
                let card_x = match pos {
                    CmdlinePosition::TopRight => (vw - card_w - 20.0).max(12.0),
                    _ => (vw - card_w) * 0.5,
                }
                .round();
                let card_y = match pos {
                    CmdlinePosition::Center => (vh * 0.17).max(24.0).min(vh - card_h - 32.0),
                    CmdlinePosition::TopRight | CmdlinePosition::Top => 18.0,
                    CmdlinePosition::Bottom => (vh - card_h - ch - 20.0).max(18.0),
                }
                .round();

                let bg = rgba_from_srgb(palette.surface, 1.0);
                let border_col = rgba_from_srgb(badge_srgb, 0.62);
                let accent = rgba_from_srgb(badge_srgb, 1.0);

                self.draw_bordered_card(
                    card_x, card_y, card_w, card_h, bg, border_col, accent, radius, border_w,
                    is_double, 28.0, 0.55,
                );
                // Specular top sheen.
                self.overlay_quads.push(QuadInstance::rounded(
                    card_x + radius.max(6.0),
                    card_y + 1.0,
                    (card_w - radius.max(6.0) * 2.0).max(16.0),
                    1.0,
                    rgba_from_srgb(palette.specular, 0.25),
                    0.5,
                ));

                self.draw_cmdline_input_row(
                    prompt,
                    (card_x, card_y, card_w, card_h, pad_x),
                    (badge_icon, badge_text, badge_srgb),
                    total_suggestions,
                    palette,
                    default_fg,
                    atlas,
                    queue,
                );

                // Attached floating suggestions card (below, or above when docked at bottom).
                if !suggestions.is_empty() {
                    let sug_row_h = (ch * 1.42).round();
                    let sug_h = suggestions.len() as f32 * sug_row_h + 14.0;
                    let sug_y = if pos == CmdlinePosition::Bottom {
                        (card_y - sug_h - 8.0).max(12.0)
                    } else {
                        card_y + card_h + 8.0
                    };
                    if sug_y + sug_h < vh - 8.0 || pos == CmdlinePosition::Bottom {
                        self.draw_bordered_card(
                            card_x,
                            sug_y,
                            card_w,
                            sug_h,
                            rgba_from_srgb(palette.surface, 1.0),
                            rgba_from_srgb(palette.border, 0.9),
                            accent,
                            radius,
                            border_w.min(1.5),
                            false,
                            22.0,
                            0.46,
                        );
                        self.draw_suggestions_list(
                            suggestions,
                            selected,
                            first,
                            total_suggestions,
                            (card_x + 8.0, sug_y + 7.0, card_w - 16.0, sug_row_h),
                            badge_srgb,
                            palette,
                            default_fg,
                            atlas,
                            queue,
                        );
                    }
                } else {
                    let msg_y = if pos == CmdlinePosition::Bottom {
                        (card_y - ch - 18.0).max(12.0)
                    } else {
                        card_y + card_h + 8.0
                    };
                    self.draw_cmdline_message(editor, card_x, msg_y, card_w, palette, atlas, queue);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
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

    #[allow(clippy::too_many_arguments)]
    /// Draws a GPUI-component style `Kbd` keycap pill (`key`) followed by an optional
    /// muted action label, returning the x coordinate after the pill group.
    #[allow(clippy::too_many_arguments)]
    fn draw_kbd_hint(
        &mut self,
        x: f32,
        y: f32,
        max_x: f32,
        key: &str,
        label: &str,
        palette: &GuiPalette,
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) -> f32 {
        let m = atlas.metrics();
        let (cw, ch) = (m.width, m.height);
        let key_w = (overlay_width(key) as f32 * cw + cw * 1.0).max(cw * 2.0);
        let label_w = if label.is_empty() {
            0.0
        } else {
            (overlay_width(label) as f32 + 0.5) * cw
        };
        if x + key_w + label_w > max_x {
            return max_x;
        }
        let pill_h = (ch * 1.06).round();
        let pill_y = y + (ch - pill_h) * 0.5;
        self.overlay_quads.push(QuadInstance::panel(
            x,
            pill_y,
            key_w,
            pill_h,
            rgba_from_srgb(palette.surface, 1.0),
            rgba_from_srgb(palette.border, 0.9),
            4.0,
            1.0,
            0.0,
            0.0,
        ));
        draw_str_overlay(
            &mut self.overlay_glyphs,
            atlas,
            queue,
            x + cw * 0.5,
            y,
            key_w - cw * 0.5,
            key,
            rgba_from_srgb(default_fg, 0.88),
            false,
            false,
        );
        let mut cursor_x = x + key_w + cw * 0.5;
        if !label.is_empty() {
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                cursor_x,
                y,
                max_x - cursor_x,
                label,
                rgba_from_srgb(palette.muted, 0.92),
                false,
                false,
            );
            cursor_x += label_w + cw * 0.9;
        }
        cursor_x
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_minimal_cmdline(
        &mut self,
        prompt: &Prompt,
        appearance: Option<&CmdlineAppearance>,
        (vw, vh): (f32, f32),
        style: CmdlineStyle,
        border_kind: CmdlineBorder,
        (suggestions, selected): (&[CommandSuggestion], Option<usize>),
        palette: &GuiPalette,
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let (cw, ch) = (m.width, m.height);
        let docked = style == CmdlineStyle::Minimal;
        let w = ((if docked { 72.0 } else { 68.0 }) * cw)
            .min(vw - 20.0)
            .round();
        let input_h = (ch * 1.95).round();
        let row_h = (ch * 1.42).round();
        let pad_y = if docked { 4.0 } else { 6.0 };
        let bottom = vh - ch;
        if w < 4.0 * cw || bottom < input_h + 2.0 * pad_y {
            return;
        }
        let show_footer = !docked && w >= 34.0 * cw && bottom >= input_h + 3.0 * row_h;
        let footer_h = if show_footer {
            (ch * 1.48).round()
        } else {
            0.0
        };
        let max_rows = appearance
            .and_then(|a| a.max_suggestions)
            .map(|n| n.clamp(1, SUGGESTION_ROWS))
            .unwrap_or(SUGGESTION_ROWS);
        let rows = (((bottom - input_h - footer_h - 2.0 * pad_y) / row_h).floor() as usize)
            .min(max_rows)
            .min(suggestions.len());
        let list_h = if rows > 0 {
            rows as f32 * row_h + 8.0
        } else {
            0.0
        };
        let h = input_h + list_h + footer_h + if docked { 2.0 * pad_y } else { 2.0 };
        let x = if docked {
            0.0
        } else {
            ((vw - w) * 0.5).round()
        };
        let y = if docked {
            bottom - h
        } else {
            (vh * 0.11).min(bottom - h).max(12.0).round()
        };

        let surface = rgba_from_srgb(palette.surface, 1.0);
        let elevated = rgba_from_srgb(palette.elevated, 1.0);
        let border = rgba_from_srgb(palette.border, 0.96);
        let fg = rgba_from_srgb(default_fg, 1.0);
        let muted = rgba_from_srgb(palette.muted, 1.0);
        let accent_srgb = appearance
            .and_then(|a| a.accent)
            .map(|c| match c {
                dragon_core::ColorSpec::Rgb { r, g, b } => [r, g, b],
                _ => ACCENT_SRGB,
            })
            .unwrap_or(ACCENT_SRGB);
        let accent = rgba_from_srgb(accent_srgb, 1.0);

        if docked {
            self.overlay_quads
                .push(QuadInstance::solid(x, y, w, h, surface));
        } else {
            // GPUI-component floating card: crisp 8px corners, 1px hairline border, soft layered shadow.
            let (radius, stroke, double) = Self::border_metrics(border_kind);
            self.draw_bordered_card(
                x,
                y,
                w,
                h,
                surface,
                border,
                border,
                radius.min(8.0),
                stroke.min(1.0),
                double,
                20.0,
                0.34,
            );
        }

        let input_y = if docked { y + pad_y + list_h } else { y + 1.0 };
        let list_y = if docked {
            y + pad_y
        } else {
            input_y + input_h + 4.0
        };

        // GPUI inset input well with subtle hairline border
        if !docked {
            self.overlay_quads.push(QuadInstance::panel(
                x + 8.0,
                input_y + 6.0,
                w - 16.0,
                input_h - 12.0,
                elevated,
                with_alpha(border, 0.78),
                6.0,
                1.0,
                0.0,
                0.0,
            ));
        }
        if rows > 0 {
            self.overlay_quads.push(QuadInstance::solid(
                x + 1.0,
                if docked { input_y } else { input_y + input_h },
                w - 2.0,
                1.0,
                with_alpha(border, 0.75),
            ));
        }

        // Right-aligned compact match count badge inside the input well
        let mut right_reserve = cw * 2.0;
        if !docked && !suggestions.is_empty() {
            let badge = format!("{}", suggestions.len());
            let bw = (overlay_width(&badge) as f32 + 1.2) * cw;
            let bx = x + w - 14.0 - bw;
            let by = input_y + (input_h - ch * 1.05) * 0.5;
            if bx > x + 16.0 * cw {
                self.overlay_quads.push(QuadInstance::panel(
                    bx,
                    by,
                    bw,
                    ch * 1.05,
                    surface,
                    with_alpha(border, 0.7),
                    5.0,
                    1.0,
                    0.0,
                    0.0,
                ));
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    bx + 0.6 * cw,
                    input_y + (input_h - ch) * 0.5,
                    bw,
                    &badge,
                    muted,
                    false,
                    false,
                );
                right_reserve = bw + 20.0;
            }
        }

        let text_y = input_y + (input_h - ch) * 0.5;
        let prefix = appearance
            .and_then(|a| a.prefix.as_deref())
            .unwrap_or(prompt.label());
        let line = format!("{prefix}{}", prompt.input());
        let cursor_byte = prefix.len() + prompt.cursor();
        let cursor_col = overlay_width(&line[..cursor_byte]);
        let start_x = x + if docked { cw } else { 16.0 };
        let avail_w = (w - (start_x - x) - right_reserve).max(4.0 * cw);
        let cols = (avail_w / cw).floor().max(1.0) as usize;
        let skip = cursor_col.saturating_sub(cols - 1);
        draw_str_overlay_skipped(
            &mut self.overlay_glyphs,
            atlas,
            queue,
            start_x,
            text_y,
            cols,
            skip,
            &line,
            fg,
            false,
            false,
        );
        // Clean 2px GPUI caret (no neon blur)
        self.overlay_quads.push(QuadInstance::rounded(
            start_x + cw * (cursor_col - skip) as f32,
            text_y + 1.5,
            2.0,
            ch - 3.0,
            accent,
            1.0,
        ));

        if matches!(prompt.kind(), PromptKind::Command) && prompt.input().is_empty() {
            let hint = appearance
                .and_then(|a| a.placeholder.as_deref())
                .unwrap_or("Execute a command…");
            let start = cursor_col + 1;
            if start + overlay_width(hint) <= cols {
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    start_x + cw * start as f32,
                    text_y,
                    cw * (cols - start) as f32,
                    hint,
                    muted,
                    false,
                    false,
                );
            }
        }

        let first = selected.map_or(0, |i| (i + 1).saturating_sub(rows));
        let available = w - 28.0;
        let name_cols = suggestions
            .iter()
            .skip(first)
            .take(rows)
            .map(|s| overlay_width(&s.label))
            .max()
            .unwrap_or(0)
            .min(cols / 2);
        for (slot, suggestion) in suggestions.iter().skip(first).take(rows).enumerate() {
            let ry = list_y + slot as f32 * row_h;
            let ty = ry + (row_h - ch) * 0.5;
            let is_sel = selected == Some(first + slot);
            if is_sel {
                // GPUI ListItem selected row: inset 6px rounded pill + subtle accent hairline
                self.overlay_quads.push(QuadInstance::panel(
                    x + 6.0,
                    ry + 1.0,
                    w - 12.0,
                    row_h - 2.0,
                    rgba_from_srgb(palette.hover, 0.96),
                    with_alpha(accent, 0.34),
                    6.0,
                    1.0,
                    0.0,
                    0.0,
                ));
            }
            let show_doc = available >= 28.0 * cw && !suggestion.doc.is_empty();
            let name_w = if show_doc {
                name_cols as f32 * cw
            } else {
                available
            };
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                x + 14.0,
                ty,
                name_w,
                &suggestion.label,
                fg,
                is_sel,
                false,
            );
            if show_doc {
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    x + 14.0 + name_w + cw * 1.5,
                    ty,
                    (available - name_w - cw * 1.5).max(0.0),
                    &suggestion.doc,
                    muted,
                    false,
                    false,
                );
            }
        }

        // GPUI compact footer bar with Kbd keycap pills
        if show_footer {
            let fy = y + h - footer_h;
            self.overlay_quads.push(QuadInstance::solid(
                x + 1.0,
                fy,
                w - 2.0,
                1.0,
                with_alpha(border, 0.72),
            ));
            self.overlay_quads.push(QuadInstance::rounded(
                x + 1.0,
                fy + 1.0,
                w - 2.0,
                footer_h - 2.0,
                with_alpha(elevated, 0.65),
                7.0,
            ));
            let ty = fy + (footer_h - ch) * 0.5;
            let max_x = x + w - 12.0;
            let mut hx = x + 12.0;
            hx = self.draw_kbd_hint(
                hx, ty, max_x, "Tab", "complete", palette, default_fg, atlas, queue,
            );
            hx = self.draw_kbd_hint(hx, ty, max_x, "↵", "run", palette, default_fg, atlas, queue);
            let _ = self.draw_kbd_hint(
                hx, ty, max_x, "Esc", "close", palette, default_fg, atlas, queue,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cmdline_input_row(
        &mut self,
        prompt: &Prompt,
        (x, y, w, h, pad_x): (f32, f32, f32, f32, f32),
        (badge_icon, badge_text, badge_srgb): (&str, &str, [u8; 3]),
        suggestion_count: usize,
        palette: &GuiPalette,
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let cw = m.width;
        let ch = m.height;
        let text_y = y + (h - ch) * 0.5;
        let fg = rgba_from_srgb(default_fg, 1.0);
        let muted = rgba_from_srgb(palette.muted, 1.0);

        // Mode badge pill.
        let badge_label = format!("{badge_icon} {badge_text}");
        let badge_pad = cw * 0.75;
        let badge_w = overlay_width(&badge_label) as f32 * cw + badge_pad * 2.0;
        let badge_h = (ch * 1.12).min(h - 8.0);
        let badge_x = x + pad_x * 0.7;
        let badge_y = y + (h - badge_h) * 0.5;
        self.overlay_quads.push(QuadInstance::panel(
            badge_x,
            badge_y,
            badge_w,
            badge_h,
            rgba_from_srgb(badge_srgb, 0.16),
            rgba_from_srgb(badge_srgb, 0.38),
            6.0,
            1.0,
            0.0,
            0.0,
        ));
        draw_str_overlay(
            &mut self.overlay_glyphs,
            atlas,
            queue,
            badge_x + badge_pad,
            text_y,
            badge_w,
            &badge_label,
            rgba_from_srgb(badge_srgb, 1.0),
            true,
            false,
        );

        // A yes/no question takes no typing: the whole question, in the
        // text colour, with its answer keys as pills on the right and no
        // input cursor.
        if prompt.kind().is_question() {
            let mut right = x + w - pad_x * 0.7;
            for (key, word, color) in [
                ("n", "no", muted),
                ("y", "yes", rgba_from_srgb(badge_srgb, 1.0)),
            ] {
                let pw = (overlay_width(key) + 1 + overlay_width(word)) as f32 * cw + cw * 1.1;
                let px = right - pw;
                self.overlay_quads.push(QuadInstance::panel(
                    px,
                    badge_y,
                    pw,
                    badge_h,
                    rgba_from_srgb(palette.elevated, 1.0),
                    rgba_from_srgb(palette.border, 0.65),
                    5.0,
                    1.0,
                    0.0,
                    0.0,
                ));
                let kx = draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    px + cw * 0.55,
                    text_y,
                    pw,
                    key,
                    color,
                    true,
                    false,
                );
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    kx + cw,
                    text_y,
                    pw,
                    word,
                    muted,
                    false,
                    false,
                );
                right = px - cw * 0.6;
            }
            let qx = badge_x + badge_w + cw * 1.1;
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                qx,
                text_y,
                (right - cw * 0.5 - qx).max(cw),
                question_text(prompt.label()),
                fg,
                false,
                false,
            );
            return;
        }

        // Right-side Tab hint pill when live suggestions are available.
        let right_edge = if suggestion_count > 0 && w > 40.0 * cw {
            let hint = "Tab ↹";
            let hw = overlay_width(hint) as f32 * cw + cw * 1.1;
            let hx = x + w - pad_x * 0.7 - hw;
            self.overlay_quads.push(QuadInstance::panel(
                hx,
                badge_y,
                hw,
                badge_h,
                rgba_from_srgb(palette.elevated, 1.0),
                rgba_from_srgb(palette.border, 0.65),
                5.0,
                1.0,
                0.0,
                0.0,
            ));
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                hx + cw * 0.55,
                text_y,
                hw,
                hint,
                muted,
                false,
                false,
            );
            hx - cw
        } else {
            x + w - pad_x
        };

        // Prompt label + editable input.
        let input_x = badge_x + badge_w + cw * 1.1;
        let max_w = (right_edge - input_x).max(cw * 4.0);
        let label = prompt.label();
        let label_end = if label == ":" || label == "/" || label == "?" {
            input_x
        } else {
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                input_x,
                text_y,
                max_w * 0.42,
                label,
                muted,
                false,
                false,
            ) + cw * 0.25
        };

        let avail = (right_edge - label_end).max(cw);
        let input = prompt.input();
        let cursor_byte = prompt.cursor().min(input.len());
        let cursor_cols = overlay_width(&input[..cursor_byte]);
        let max_cols = (avail / cw).floor().max(1.0) as usize;
        let skip_cols = cursor_cols.saturating_sub(max_cols.saturating_sub(1));

        if input.is_empty() {
            let placeholder = match prompt.kind() {
                PromptKind::Command => Some("Type a command or :set option…"),
                PromptKind::Search { backward: false } => Some("Search forward…"),
                PromptKind::Search { backward: true } => Some("Search backward…"),
                PromptKind::Regex(_) => Some("Enter regular expression…"),
                PromptKind::Shell(_) => Some("Run shell command…"),
                PromptKind::Open => Some("File path to open…"),
                PromptKind::SaveAs(_) => Some("Save file as…"),
                _ => None,
            };
            if let Some(hint) = placeholder {
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    label_end,
                    text_y,
                    avail,
                    hint,
                    with_alpha(muted, 0.58),
                    false,
                    true,
                );
            }
        } else {
            draw_str_overlay_skipped(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                label_end,
                text_y,
                max_cols,
                skip_cols,
                input,
                fg,
                false,
                false,
            );
        }

        let cur_x = label_end + cursor_cols.saturating_sub(skip_cols) as f32 * cw;
        self.overlay_quads.push(QuadInstance::panel(
            cur_x,
            text_y + 1.5,
            2.2,
            ch - 3.0,
            rgba_from_srgb(badge_srgb, 1.0),
            [0.0; 4],
            1.0,
            0.0,
            4.5,
            0.42,
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_suggestions_list(
        &mut self,
        suggestions: &[CommandSuggestion],
        selected: Option<usize>,
        first: usize,
        total: usize,
        (x, y, w, row_h): (f32, f32, f32, f32),
        accent_srgb: [u8; 3],
        palette: &GuiPalette,
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let cw = m.width;
        let ch = m.height;
        let accent = rgba_from_srgb(accent_srgb, 1.0);
        let fg = rgba_from_srgb(default_fg, 1.0);
        let muted = rgba_from_srgb(palette.muted, 1.0);

        let has_scroll = total > suggestions.len() && !suggestions.is_empty();
        let content_w = if has_scroll {
            (w - 8.0).max(cw * 8.0)
        } else {
            w
        };

        // One name column for the rows shown: as wide as the longest name,
        // at most 45% of the row; descriptions take the rest.
        let longest = suggestions
            .iter()
            .map(|s| overlay_width(&s.label))
            .max()
            .unwrap_or(0);
        let name_w = ((longest as f32 + 1.0) * cw)
            .min(content_w * 0.45)
            .max(cw * 4.0);
        for (i, sug) in suggestions.iter().enumerate() {
            let ry = y + i as f32 * row_h;
            let ty = ry + (row_h - ch) * 0.5;
            let is_sel = selected == Some(i);
            if is_sel {
                self.overlay_quads.push(QuadInstance::panel(
                    x,
                    ry + 1.0,
                    content_w,
                    row_h - 2.0,
                    with_alpha(accent, 0.15),
                    with_alpha(accent, 0.40),
                    7.0,
                    1.0,
                    0.0,
                    0.0,
                ));
                self.overlay_quads.push(QuadInstance::rounded(
                    x,
                    ry + 4.0,
                    3.0,
                    row_h - 8.0,
                    accent,
                    1.5,
                ));
            }

            // Kind tag pill (`cmd`, `opt`, `val`, `alias`).
            let (tag, tag_srgb) = match sug.kind {
                SuggestionKind::Option => ("opt", ACCENT_CYAN_SRGB),
                SuggestionKind::Value => ("val", ACCENT_GREEN_SRGB),
                SuggestionKind::Alias => ("alias", ACCENT_ALT_SRGB),
                SuggestionKind::Command => ("cmd", ACCENT_SRGB),
                SuggestionKind::Directory => ("dir", ACCENT_GREEN_SRGB),
            };
            let tag_w = (tag.len() as f32 + 1.4) * cw;
            let tag_x = x + 10.0;
            self.overlay_quads.push(QuadInstance::panel(
                tag_x,
                ry + (row_h - ch * 0.92) * 0.5,
                tag_w,
                ch * 0.92,
                rgba_from_srgb(tag_srgb, 0.14),
                rgba_from_srgb(tag_srgb, 0.28),
                4.0,
                0.8,
                0.0,
                0.0,
            ));
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                tag_x + cw * 0.7,
                ty,
                tag_w,
                tag,
                rgba_from_srgb(tag_srgb, 0.95),
                true,
                false,
            );

            // Suggestion name.
            let name_x = tag_x + tag_w + cw * 1.1;
            let name_end = draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                name_x,
                ty,
                name_w,
                &sug.label,
                if is_sel { fg } else { with_alpha(fg, 0.92) },
                is_sel,
                false,
            );

            // Description aligned neatly to the right of the name.
            let desc_x = (name_x + name_w + cw * 1.5).max(name_end + cw * 1.5);
            let desc_avail = (x + content_w - 10.0 - desc_x).max(0.0);
            if desc_avail > cw * 4.0 && !sug.doc.is_empty() {
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    desc_x,
                    ty,
                    desc_avail,
                    &sug.doc,
                    muted,
                    false,
                    false,
                );
            }
        }

        if has_scroll {
            let track_h = suggestions.len() as f32 * row_h;
            let thumb_h = (track_h * (suggestions.len() as f32 / total as f32)).max(18.0);
            let max_first = total.saturating_sub(suggestions.len()).max(1);
            let frac = (first as f32 / max_first as f32).clamp(0.0, 1.0);
            let thumb_y = y + frac * (track_h - thumb_h);
            let track_x = x + w - 4.0;
            self.overlay_quads.push(QuadInstance::rounded(
                track_x,
                y,
                3.0,
                track_h,
                rgba_from_srgb(palette.border, 0.35),
                1.5,
            ));
            self.overlay_quads.push(QuadInstance::rounded(
                track_x,
                thumb_y,
                3.0,
                thumb_h,
                with_alpha(accent, 0.6),
                1.5,
            ));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cmdline_message(
        &mut self,
        editor: &Editor,
        x: f32,
        y: f32,
        w: f32,
        palette: &GuiPalette,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let msg = editor.message().lines().next().unwrap_or("");
        if msg.is_empty() {
            return;
        }
        let m = atlas.metrics();
        let msg_h = m.height + 10.0;
        self.overlay_quads.push(QuadInstance::panel(
            x + 10.0,
            y,
            w - 20.0,
            msg_h,
            rgba_from_srgb(palette.elevated, 1.0),
            rgba_from_srgb(palette.border, 0.85),
            8.0,
            1.0,
            12.0,
            0.30,
        ));
        draw_str_overlay(
            &mut self.overlay_glyphs,
            atlas,
            queue,
            x + 22.0,
            y + 5.0,
            w - 44.0,
            msg,
            rgba_from_srgb(ACCENT_YELLOW_SRGB, 1.0),
            false,
            false,
        );
    }

    /// Renders a premium elevated Fuzzy Picker modal with search bar,
    /// highlighted fuzzy matches, smooth selection pill, scrollbar track + thumb,
    /// split syntax-highlighted preview pane with file header, and keybind footer.
    #[allow(clippy::too_many_arguments)]
    fn draw_floating_picker(
        &mut self,
        editor: &Editor,
        picker: &Picker,
        (vw, vh): (f32, f32),
        ui: &UiStyles,
        palette: &GuiPalette,
        default_fg: [u8; 3],
        default_bg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let cw = m.width;
        let ch = m.height;

        let minimalist = editor.picker_style() == PickerStyle::Zed;
        let commands = picker.kind() == PickerKind::Commands;
        let (modal_w, modal_h, my) = if minimalist {
            let (max_cols, max_rows) = PickerFrame::zed_max_size(commands);
            let w = (f32::from(max_cols) * cw).min(vw - 16.0).round();
            let h = (f32::from(max_rows) * ch).min(vh - 16.0).round();
            (w, h, (vh * 0.12).min((vh - h) * 0.5).round())
        } else {
            let w = (vw * 0.84)
                .clamp((60.0 * cw).min(vw - 24.0), (180.0 * cw).min(vw - 24.0))
                .round();
            let h = (vh * 0.78)
                .clamp((14.0 * ch).min(vh - 32.0), (60.0 * ch).min(vh - 32.0))
                .round();
            (w, h, ((vh - h) * 0.44).max(16.0).round())
        };
        let mx = ((vw - modal_w) * 0.5).round();

        // Keep the editor visible around the compact picker.
        let scrim = if minimalist {
            0.0
        } else {
            palette.scrim_alpha.min(0.18)
        };
        if scrim > 0.0 {
            self.overlay_quads.push(QuadInstance::solid(
                0.0,
                0.0,
                vw,
                vh,
                [0.0, 0.0, 0.0, scrim],
            ));
        }

        let surface = rgba_from_srgb(palette.surface, 1.0);
        let elevated = rgba_from_srgb(palette.elevated, 1.0);
        let border = rgba_from_srgb(palette.border, 0.95);
        let accent = rgba_from_srgb(ACCENT_SRGB, 1.0);
        let fg = rgba_from_srgb(default_fg, 1.0);
        let muted = rgba_from_srgb(palette.muted, 1.0);
        let match_fg = rgba_from_srgb(color_to_srgb(ui.picker_match.fg, ACCENT_YELLOW_SRGB), 1.0);

        let (radius, stroke, shadow, opacity) = if minimalist {
            (8.0, 1.0, 14.0, 0.28)
        } else {
            (8.0, 1.0, 22.0, 0.38)
        };
        self.overlay_quads.push(QuadInstance::panel(
            mx, my, modal_w, modal_h, surface, border, radius, stroke, shadow, opacity,
        ));

        let header_h = (ch * if minimalist { 1.8 } else { 2.05 }).round();
        if !minimalist {
            self.overlay_quads.push(QuadInstance::rounded(
                mx + 1.0,
                my + 1.0,
                modal_w - 2.0,
                header_h,
                with_alpha(elevated, 0.72),
                7.0,
            ));
        }
        self.overlay_quads.push(QuadInstance::solid(
            mx + 1.0,
            my + header_h,
            modal_w - 2.0,
            1.0,
            border,
        ));

        let header_ty = my + (header_h - ch) * 0.5;
        let title = editor.picker_title();
        let title_pad = cw * 0.8;
        let title_w = (overlay_width(title) as f32 * cw + title_pad * 2.0).min(modal_w * 0.28);
        let title_x = mx + 14.0;
        if !minimalist {
            self.overlay_quads.push(QuadInstance::panel(
                title_x,
                my + (header_h - ch * 1.12) * 0.5,
                title_w,
                ch * 1.12,
                surface,
                with_alpha(border, 0.8),
                5.0,
                1.0,
                0.0,
                0.0,
            ));
        }
        draw_str_overlay(
            &mut self.overlay_glyphs,
            atlas,
            queue,
            title_x + title_pad,
            header_ty,
            title_w - title_pad,
            title,
            if minimalist { muted } else { accent },
            !minimalist,
            false,
        );

        // Matched / total counter pill.
        let count_str = if picker.listing() {
            format!("{} / {} …", picker.matched(), picker.total())
        } else if picker.cut() {
            format!("{} / {}+", picker.matched(), picker.total())
        } else {
            format!("{} / {}", picker.matched(), picker.total())
        };
        let count_w = overlay_width(&count_str) as f32 * cw + cw * 1.4;
        let count_x = mx + modal_w - count_w - 14.0;
        if !minimalist {
            self.overlay_quads.push(QuadInstance::panel(
                count_x,
                my + (header_h - ch * 1.1) * 0.5,
                count_w,
                ch * 1.1,
                rgba_from_srgb(default_bg, 0.85),
                with_alpha(border, 0.65),
                6.0,
                1.0,
                0.0,
                0.0,
            ));
        }
        draw_str_overlay(
            &mut self.overlay_glyphs,
            atlas,
            queue,
            count_x + cw * 0.7,
            header_ty,
            count_w,
            &count_str,
            muted,
            false,
            false,
        );

        // Query input + cursor.
        let q_x = title_x + title_w + cw * 1.3;
        let q_avail = (count_x - q_x - cw).max(cw * 4.0);
        // An inset search well makes the editable region distinct from its title and count.
        if count_x - q_x >= cw * 5.0 {
            self.overlay_quads.push(QuadInstance::panel(
                q_x - cw * 0.5,
                header_ty - ch * 0.18,
                count_x - q_x,
                ch * 1.36,
                rgba_from_srgb(default_bg, 0.85),
                border,
                6.0,
                1.0,
                0.0,
                0.0,
            ));
        }
        let query = picker.query();
        let q_cur_byte = picker.query_cursor().min(query.len());
        let q_cur_cols = overlay_width(&query[..q_cur_byte]);
        let q_max_cols = (q_avail / cw).floor().max(1.0) as usize;
        let q_skip = q_cur_cols.saturating_sub(q_max_cols.saturating_sub(1));
        if query.is_empty() {
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                q_x,
                header_ty,
                q_avail,
                if minimalist {
                    "Search…"
                } else {
                    "Type to fuzzy-filter…"
                },
                muted,
                false,
                true,
            );
        } else {
            draw_str_overlay_skipped(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                q_x,
                header_ty,
                q_max_cols,
                q_skip,
                query,
                fg,
                false,
                false,
            );
        }
        let q_cursor_x = q_x + q_cur_cols.saturating_sub(q_skip) as f32 * cw;
        self.overlay_quads.push(QuadInstance::panel(
            q_cursor_x,
            header_ty + 1.5,
            2.2,
            ch - 3.0,
            accent,
            [0.0; 4],
            1.0,
            0.0,
            0.0,
            0.0,
        ));

        // Optional compact footer hint bar when the modal is tall enough.
        let show_footer = !minimalist && modal_h >= ch * 16.0;
        let footer_h = if show_footer {
            (ch * 1.45).round()
        } else {
            0.0
        };

        // Body area: left results list + optional right preview pane.
        let body_y = my + header_h + 1.0;
        let body_h = (modal_h - header_h - footer_h - 2.0).max(ch);
        let preview_cols = if minimalist {
            f32::from(PREVIEW_MIN_WIDTH)
        } else {
            90.0
        };
        let show_preview = picker.preview_shown() && modal_w >= preview_cols * cw;
        let list_w = if show_preview {
            (modal_w * 0.44).round()
        } else {
            modal_w
        };

        let row_h = (ch * if minimalist { 1.2 } else { 1.36 }).round();
        let list_pad = if minimalist { 6.0 } else { 10.0 };
        let visible_rows = ((body_h - list_pad * 2.0) / row_h).floor().max(1.0) as usize;
        let rows = picker.rows();
        let cur = picker.cursor();
        let scroll = if cur >= visible_rows {
            cur + 1 - visible_rows
        } else {
            0
        };

        if rows.is_empty() {
            if let Some(note) = picker.empty_note() {
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    mx + 20.0,
                    body_y + list_pad + 4.0,
                    list_w - 36.0,
                    note,
                    muted,
                    false,
                    true,
                );
            }
        } else {
            let inner_list_w = list_w - 28.0;
            for (slot, row_idx) in (scroll..rows.len()).take(visible_rows).enumerate() {
                let ry = body_y + list_pad + slot as f32 * row_h;
                let ty = ry + (row_h - ch) * 0.5;
                let selected = row_idx == cur;
                if selected && minimalist {
                    self.overlay_quads.push(QuadInstance::rounded(
                        mx + 10.0,
                        ry + 1.0,
                        list_w - 24.0,
                        row_h - 2.0,
                        rgba_from_srgb(palette.hover, 0.94),
                        4.0,
                    ));
                } else if selected {
                    self.overlay_quads.push(QuadInstance::panel(
                        mx + 8.0,
                        ry + 1.0,
                        list_w - 16.0,
                        row_h - 2.0,
                        rgba_from_srgb(palette.hover, 0.96),
                        with_alpha(accent, 0.32),
                        6.0,
                        1.0,
                        0.0,
                        0.0,
                    ));
                    self.overlay_quads.push(QuadInstance::rounded(
                        mx + 8.0,
                        ry + 4.5,
                        2.5,
                        row_h - 9.0,
                        accent,
                        1.25,
                    ));
                }

                let row = &rows[row_idx];
                let Some(item) = picker.item(row_idx) else {
                    continue;
                };
                let mut x = mx + 20.0;
                let right = mx + 14.0 + inner_list_w;
                let mut hi = 0usize;
                for (byte_idx, g) in item.label.grapheme_indices(true) {
                    let cells = overlay_cells(g);
                    let gw = cw * cells as f32;
                    if x + gw > right {
                        break;
                    }
                    let end_byte = byte_idx + g.len();
                    while hi < row.highlights.len() && (row.highlights[hi] as usize) < byte_idx {
                        hi += 1;
                    }
                    let matched = row
                        .highlights
                        .get(hi)
                        .is_some_and(|&b| (b as usize) < end_byte);
                    let color = if matched { match_fg } else { fg };
                    if let Some(sym) = overlay_symbol(g)
                        && let Some(entry) = atlas.get_or_rasterize(
                            queue,
                            sym,
                            matched || (selected && !minimalist),
                            false,
                        )
                    {
                        self.overlay_glyphs.push(GlyphInstance::new(
                            [
                                x + entry.offset_x,
                                ty + entry.offset_y,
                                entry.width,
                                entry.height,
                            ],
                            entry.uv,
                            color,
                            entry.is_color,
                        ));
                    }
                    x += gw;
                }
                if !item.detail.is_empty() && x + cw * 2.0 < right {
                    let detail = item.detail.lines().next().unwrap_or("");
                    draw_str_overlay(
                        &mut self.overlay_glyphs,
                        atlas,
                        queue,
                        x + cw * 1.5,
                        ty,
                        right - (x + cw * 1.5),
                        detail,
                        muted,
                        false,
                        false,
                    );
                }
            }

            if rows.len() > visible_rows {
                let track_h = body_h - list_pad * 2.0;
                let thumb_h = (track_h * (visible_rows as f32 / rows.len() as f32)).max(28.0);
                let frac = scroll as f32 / (rows.len() - visible_rows).max(1) as f32;
                let thumb_y = body_y + list_pad + frac * (track_h - thumb_h);
                let track_x = mx + list_w - 8.0;
                self.overlay_quads.push(QuadInstance::rounded(
                    track_x,
                    body_y + list_pad,
                    4.0,
                    track_h,
                    with_alpha(border, 0.32),
                    2.0,
                ));
                self.overlay_quads.push(QuadInstance::rounded(
                    track_x,
                    thumb_y,
                    4.0,
                    thumb_h,
                    with_alpha(accent, 0.56),
                    2.0,
                ));
            }
        }

        if show_preview {
            let px = mx + list_w;
            let pw = modal_w - list_w;
            self.overlay_quads.push(QuadInstance::solid(
                px + 1.0,
                body_y,
                pw - 2.0,
                body_h,
                rgba_from_srgb(default_bg, 0.70),
            ));
            self.overlay_quads
                .push(QuadInstance::solid(px, body_y, 1.0, body_h, border));

            if let Some(item) = picker.item(cur) {
                // Preview sub-header bar showing the relative path / preview title.
                let sub_h = (ch * 1.48).round();
                self.overlay_quads.push(QuadInstance::solid(
                    px + 1.0,
                    body_y,
                    pw - 2.0,
                    sub_h,
                    rgba_from_srgb(default_bg, 0.55),
                ));
                self.overlay_quads.push(QuadInstance::solid(
                    px + 1.0,
                    body_y + sub_h,
                    pw - 2.0,
                    1.0,
                    with_alpha(border, 0.72),
                ));
                let preview_name = dragon_term::render::preview_title(editor, item);
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    px + 14.0,
                    body_y + (sub_h - ch) * 0.5,
                    pw - 28.0,
                    &preview_name,
                    if minimalist {
                        muted
                    } else {
                        rgba_from_srgb(default_fg, 0.86)
                    },
                    false,
                    false,
                );
                self.draw_picker_preview(
                    editor,
                    picker,
                    item,
                    (
                        px + 14.0,
                        body_y + sub_h + 8.0,
                        pw - 26.0,
                        body_h - sub_h - 16.0,
                    ),
                    palette,
                    default_fg,
                    default_bg,
                    atlas,
                    queue,
                );
            }
        }

        if show_footer {
            let fy = my + modal_h - footer_h;
            self.overlay_quads.push(QuadInstance::solid(
                mx + 1.0,
                fy,
                modal_w - 2.0,
                1.0,
                with_alpha(border, 0.72),
            ));
            self.overlay_quads.push(QuadInstance::rounded(
                mx + 1.0,
                fy + 1.0,
                modal_w - 2.0,
                footer_h - 2.0,
                with_alpha(elevated, 0.65),
                7.0,
            ));
            let ty = fy + (footer_h - ch) * 0.5;
            let max_x = mx + modal_w - 14.0;
            let mut hx = mx + 14.0;
            // Read from the keymap so the pills follow the user's bindings.
            for (key, what) in picker_hint_keys(editor) {
                hx = self
                    .draw_kbd_hint(hx, ty, max_x, &key, what, palette, default_fg, atlas, queue);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_picker_preview(
        &mut self,
        editor: &Editor,
        picker: &Picker,
        item: &PickerItem,
        (x, y, w, h): (f32, f32, f32, f32),
        palette: &GuiPalette,
        default_fg: [u8; 3],
        default_bg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let cw = m.width;
        let ch = m.height;
        let muted = rgba_from_srgb(palette.muted, 1.0);
        let accent = rgba_from_srgb(ACCENT_SRGB, 1.0);
        let border = rgba_from_srgb(palette.border, 0.45);

        let PreviewSource {
            text: text_ref,
            doc: doc_ref,
            spans: own_spans,
            center,
            marked: target_line,
            tab: tab_width,
            placeholder,
        } = preview_source(editor, picker, item);

        let Some(text) = text_ref else {
            if let Some(note) = placeholder {
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    x,
                    y + 4.0,
                    w,
                    note,
                    muted,
                    false,
                    true,
                );
            }
            return;
        };

        let max_lines = (h / ch).floor().max(1.0) as usize;
        let total_lines = text.line_count();
        let first_line = center
            .map(|l| l.saturating_sub(max_lines / 3))
            .unwrap_or(0)
            .min(total_lines.saturating_sub(1));

        let digits = gutter_digits((first_line + max_lines).min(total_lines));
        let gutter_w = cw * (digits as f32 + 0.5);
        let divider_x = x + gutter_w + cw * 0.4;
        let code_x = divider_x + cw * 0.8;
        let code_w = (x + w - code_x).max(cw);
        let max_code_cols = (code_w / cw).floor().max(1.0) as usize;

        // Subtle vertical hairline separating preview line numbers from code.
        self.overlay_quads
            .push(QuadInstance::solid(divider_x, y, 1.0, h, border));

        for (row_i, line_no) in (first_line..total_lines).take(max_lines).enumerate() {
            let ly = y + row_i as f32 * ch;
            let is_target = target_line == Some(line_no);
            if is_target {
                self.overlay_quads.push(QuadInstance::rounded(
                    x - 4.0,
                    ly,
                    w + 8.0,
                    ch,
                    with_alpha(accent, 0.14),
                    4.0,
                ));
            }
            let ln = format!("{:>digits$}", line_no + 1);
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                x,
                ly,
                gutter_w,
                &ln,
                if is_target {
                    accent
                } else {
                    with_alpha(muted, 0.68)
                },
                is_target,
                false,
            );

            let Ok(range) = text.line_range(line_no) else {
                continue;
            };
            let spans: &[SyntaxSpan] = match doc_ref {
                Some(doc) => doc.syntax_spans(range.clone()),
                None => {
                    let lo = own_spans.partition_point(|s| s.end <= range.start);
                    let hi = lo + own_spans[lo..].partition_point(|s| s.start < range.end);
                    &own_spans[lo..hi]
                }
            };
            let Ok(graphemes) = text.graphemes(range.start, Direction::Forward) else {
                continue;
            };
            let mut next_span = 0usize;
            let mut abs_byte = range.start;
            let mut col = 0usize;
            for g in graphemes {
                if abs_byte >= range.end || col >= max_code_cols {
                    break;
                }
                let g_len = g.len();
                let cells = if g == "\t" {
                    grapheme_width("\t", col, tab_width)
                } else {
                    overlay_cells(&g)
                };
                if col + cells > max_code_cols {
                    break;
                }
                if g != "\t" && cells > 0 {
                    while next_span < spans.len() && spans[next_span].end <= abs_byte {
                        next_span += 1;
                    }
                    let style = spans
                        .get(next_span)
                        .filter(|s| s.start <= abs_byte)
                        .map(|s| editor.scope_style(s.scope))
                        .unwrap_or_default();
                    let fg = resolve_fg(style, default_fg, default_bg);
                    let bold = style.attributes.contains(Attributes::BOLD);
                    let italic = style.attributes.contains(Attributes::ITALIC);
                    if let Some(sym) = overlay_symbol(&g)
                        && let Some(entry) = atlas.get_or_rasterize(queue, sym, bold, italic)
                    {
                        let gx = code_x + col as f32 * cw;
                        self.overlay_glyphs.push(GlyphInstance::new(
                            [
                                gx + entry.offset_x,
                                ly + entry.offset_y,
                                entry.width,
                                entry.height,
                            ],
                            entry.uv,
                            fg,
                            entry.is_color,
                        ));
                    }
                }
                col += cells;
                abs_byte += g_len;
            }
        }
    }

    /// Renders floating notification toast cards at the configured `toast-position`,
    /// with severity icon badges, optional titles, and configurable borders.
    fn draw_floating_toasts(
        &mut self,
        editor: &Editor,
        (vw, vh): (f32, f32),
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
        let mut cursor_y = match pos {
            ToastPosition::BottomRight | ToastPosition::BottomLeft => vh - m.height - 16.0,
            ToastPosition::TopRight | ToastPosition::TopLeft | ToastPosition::TopCenter => 14.0,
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
                    if top < 12.0 {
                        break;
                    }
                    cursor_y = top - gap;
                    top
                }
                ToastPosition::TopRight | ToastPosition::TopLeft | ToastPosition::TopCenter => {
                    if cursor_y + card_h > vh - m.height - 12.0 {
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

/// What the picker preview shows, chosen as the TUI picker chooses it: an
/// open document at its place, a plugin item's own text, else the read
/// file (at its line for a place or a language server location).
struct PreviewSource<'a> {
    text: Option<&'a Text>,
    /// The open document: its own highlights are used.
    doc: Option<&'a Document>,
    /// Highlights of `text` when it is not an open document.
    spans: &'a [SyntaxSpan],
    /// The line the preview scrolls to (a third of the way down).
    center: Option<usize>,
    /// The line marked as the target (a place, not a buffer's cursor).
    marked: Option<usize>,
    tab: NonZeroU8,
    /// Shown when there is no text.
    placeholder: Option<&'a str>,
}

impl<'a> PreviewSource<'a> {
    /// `line` is scrolled to and marked.
    fn text(text: &'a Text, spans: &'a [SyntaxSpan], line: Option<usize>, tab: NonZeroU8) -> Self {
        Self {
            text: Some(text),
            doc: None,
            spans,
            center: line,
            marked: line,
            tab,
            placeholder: None,
        }
    }

    fn placeholder(placeholder: Option<&'a str>, tab: NonZeroU8) -> Self {
        Self {
            text: None,
            doc: None,
            spans: &[],
            center: None,
            marked: None,
            tab,
            placeholder,
        }
    }
}

fn preview_source<'a>(
    editor: &'a Editor,
    picker: &'a Picker,
    item: &'a PickerItem,
) -> PreviewSource<'a> {
    let tab = editor.tab_width();
    if let Some((doc_id, at, view)) = editor.picker_preview_place() {
        let Some(doc) = editor.document(doc_id) else {
            return PreviewSource::placeholder(Some("Document closed"), tab);
        };
        let text = doc.text();
        let tab = match editor
            .options()
            .get(OptionId::TAB_WIDTH, view, Some(doc_id))
        {
            Some(OptionValue::Int(n)) => u8::try_from(n).ok().and_then(NonZeroU8::new),
            _ => None,
        }
        .unwrap_or(tab);
        // A buffer row previews its document where its cursor is, but
        // only a place (a jump, a match, a location) marks its line.
        let marks_line = matches!(
            item.target,
            PickTarget::Jump { .. } | PickTarget::Place { .. } | PickTarget::Lsp(_)
        );
        let line = text.line_of_offset(at).ok();
        return PreviewSource {
            doc: Some(doc),
            marked: line.filter(|_| marks_line),
            ..PreviewSource::text(text, &[], line, tab)
        };
    }
    // A plugin's item: its own text.
    if let Some(text) = editor.picker_preview_text() {
        return PreviewSource::text(text, editor.picker_preview_text_spans(), None, tab);
    }
    let in_file = |path: &'a std::path::Path, line: Option<usize>| match picker.preview_of(path) {
        Some(Preview::Text(t)) => PreviewSource::text(t, picker.preview_spans(path), line, tab),
        Some(other) => PreviewSource::placeholder(other.placeholder(), tab),
        None => PreviewSource::placeholder(Some("Loading preview…"), tab),
    };
    match &item.target {
        PickTarget::Path(path) => in_file(path, None),
        // `LineCol` is 1-based; the preview counts from 0.
        PickTarget::Place { path, line_col, .. } => in_file(
            path,
            line_col.map(|lc| (lc.line as usize).saturating_sub(1)),
        ),
        PickTarget::Lsp(loc) => in_file(&loc.path, usize::try_from(loc.line).ok()),
        PickTarget::Document(id) => match editor.document(*id) {
            Some(doc) => PreviewSource {
                doc: Some(doc),
                ..PreviewSource::text(doc.text(), &[], None, tab)
            },
            None => PreviewSource::placeholder(Some("Document closed"), tab),
        },
        PickTarget::Command(cmd) => PreviewSource::placeholder(Some(cmd.as_str()), tab),
        _ => PreviewSource::placeholder(None, tab),
    }
}

/// The picker footer's hints as `(key, action)` pairs, read from the
/// keymap so they follow the user's bindings; a command bound to no key is
/// left out.
fn picker_hint_keys(editor: &Editor) -> Vec<(String, &'static str)> {
    [
        ("picker-next", "next"),
        ("picker-previous", "previous"),
        ("picker-accept", "open"),
        ("picker-toggle-preview", "preview"),
        ("picker-close", "close"),
    ]
    .into_iter()
    .filter_map(|(command, what)| Some((editor.key_for(ModeId::PICKER, command)?, what)))
    .collect()
}

/// The picker footer's hints as one line (`key action · key action`).
#[cfg(test)]
fn picker_hints(editor: &Editor) -> String {
    picker_hint_keys(editor)
        .into_iter()
        .map(|(key, what)| format!("{key} {what}"))
        .collect::<Vec<_>>()
        .join("   ·   ")
}

/// The preview gutter's width in digits: as many as line `last` (1-based)
/// needs, at least 4.
fn gutter_digits(last: usize) -> usize {
    (last.max(1).ilog10() as usize + 1).max(4)
}

/// Draws a single-line string into `glyphs` using display column widths,
/// sanitizing control chars and returning the final `x` position.
#[allow(clippy::too_many_arguments)]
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

/// Draws a horizontally scrolled single-line input string, skipping the first
/// `skip_cols` display columns and drawing up to `max_cols` display columns.
#[allow(clippy::too_many_arguments)]
fn draw_str_overlay_skipped(
    glyphs: &mut Vec<GlyphInstance>,
    atlas: &mut GlyphAtlas,
    queue: &wgpu::Queue,
    x0: f32,
    y: f32,
    max_cols: usize,
    skip_cols: usize,
    text: &str,
    color: [f32; 4],
    bold: bool,
    italic: bool,
) {
    let cw = atlas.metrics().width;
    let mut col = 0usize;
    let end_col = skip_cols.saturating_add(max_cols);
    for g in text.graphemes(true) {
        let cells = overlay_cells(g);
        let next_col = col + cells;
        if next_col > end_col {
            break;
        }
        if col >= skip_cols
            && let Some(sym) = overlay_symbol(g)
            && let Some(entry) = atlas.get_or_rasterize(queue, sym, bold, italic)
        {
            let x = x0 + (col - skip_cols) as f32 * cw;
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
        col = next_col;
    }
}

#[cfg(test)]
mod tests {
    use dragon_core::picker::{MatchDone, PickTarget, PickerRow};
    use dragon_core::{Editor, Event, Selection, Text, parse_sequence};

    use super::{
        gutter_digits, overlay_cells, overlay_fits, overlay_symbol, overlay_width, picker_hints,
        preview_source, question_text,
    };

    fn press(ed: &mut Editor, keys: &str) {
        for k in parse_sequence(keys).unwrap() {
            ed.handle(&Event::Key(k));
        }
        // Play the picker's worker: rank every match it asks for.
        for _ in 0..8 {
            let jobs: Vec<_> = ed
                .take_requests()
                .into_iter()
                .filter_map(|r| match r {
                    dragon_core::Request::PickerMatch(job) => Some(job),
                    _ => None,
                })
                .collect();
            if jobs.is_empty() {
                break;
            }
            for job in jobs {
                let chunks: Vec<&[_]> = job.items.iter().map(|c| &c[..]).collect();
                let Some(ranked) = dragon_pick::rank(&job.query, &chunks, job.limit, &job.cancel)
                else {
                    continue;
                };
                ed.picker_matched(MatchDone {
                    picker: job.picker,
                    query_generation: job.query_generation,
                    items_generation: job.items_generation,
                    covered: job.items.iter().map(|c| c.len()).sum(),
                    rows: ranked
                        .rows
                        .into_iter()
                        .map(|r| PickerRow {
                            item: r.item,
                            highlights: r.highlights,
                        })
                        .collect(),
                    matched: ranked.matched,
                });
            }
        }
    }

    /// A buffer row's preview scrolls to the buffer's cursor (as the TUI's
    /// does) but does not mark that line: only a place marks its line.
    #[test]
    fn a_buffer_preview_centers_on_the_cursor_unmarked() {
        let mut ed = Editor::new(100, 30);
        let body: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let doc = ed.open(Text::from(body.as_str()), None);
        let view = ed.open_view(doc).unwrap();
        let at = ed
            .document(doc)
            .unwrap()
            .text()
            .line_range(80)
            .unwrap()
            .start;
        ed.set_selection(view, Selection::point(at)).unwrap();
        press(&mut ed, "space b");
        let picker = ed.picker().expect("the buffer picker");
        let item = picker.item(picker.cursor()).unwrap();
        assert!(matches!(item.target, PickTarget::Document(_)));
        let source = preview_source(&ed, picker, item);
        assert_eq!(source.center, Some(80));
        assert_eq!(source.marked, None);
    }

    #[test]
    fn the_gutter_fits_the_last_line_number() {
        assert_eq!(gutter_digits(0), 4);
        assert_eq!(gutter_digits(9999), 4);
        assert_eq!(gutter_digits(10000), 5);
        assert_eq!(gutter_digits(123_456), 6);
    }

    #[test]
    fn picker_hints_follow_the_keymap() {
        let mut ed = Editor::new(80, 24);
        assert!(
            picker_hints(&ed).contains("C-t preview"),
            "{}",
            picker_hints(&ed)
        );
        ed.load_config("test", Some("[keys.picker]\n\"C-t\" = \"picker-close\"\n"));
        assert!(
            !picker_hints(&ed).contains("preview"),
            "{}",
            picker_hints(&ed)
        );
        assert!(picker_hints(&ed).contains("close"), "{}", picker_hints(&ed));
    }

    #[test]
    fn a_question_drops_its_y_n_suffix_for_the_key_pills() {
        assert_eq!(
            question_text("1 document with unsaved changes; quit anyway? (y/n) "),
            "1 document with unsaved changes; quit anyway?"
        );
        assert_eq!(question_text("Trash a?"), "Trash a?", "plugin questions");
        assert_eq!(question_text("  (y/n) "), "");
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
