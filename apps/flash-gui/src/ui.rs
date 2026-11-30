//! Premium GPU scene builder: converts Flash's `Grid`, Neovide-style smooth
//! cursor, configurable Command Line (`noice`, `flow`, `classic` with position,
//! border styles, and live typing suggestions), elevated Fuzzy Picker, and
//! floating Toasts into instanced GPU primitives.

use std::time::Instant;

use flash_core::picker::{PickTarget, Picker, Preview};
use flash_core::syntax::SyntaxSpan;
use flash_core::theme::{Attributes, Color, Style, UiStyles};
use flash_core::{
    CmdlineBorder, CmdlinePosition, CmdlineStyle, CommandSuggestion, Editor, Prompt, PromptKind,
    SuggestionKind, Text,
};

/// The most suggestion rows shown; the list scrolls to the selected one.
const SUGGESTION_ROWS: usize = 8;
use flash_term::emit::{CursorState, Shape};
use flash_term::grid::Grid;
use unicode_segmentation::UnicodeSegmentation;

use crate::atlas::GlyphAtlas;
use crate::color::{
    ACCENT_ALT_SRGB, ACCENT_CYAN_SRGB, ACCENT_GREEN_SRGB, ACCENT_RED_SRGB, ACCENT_SRGB,
    ACCENT_YELLOW_SRGB, DEFAULT_BG_SRGB, DEFAULT_FG_SRGB, MUTED_FG_SRGB, SPECULAR_HIGHLIGHT_SRGB,
    SURFACE_BG_SRGB, SURFACE_BORDER_SRGB, SURFACE_ELEVATED_SRGB, SURFACE_HOVER_SRGB, color_to_srgb,
    mix_rgba, resolve_style, rgba_from_srgb, with_alpha,
};
use crate::cursor::SmoothCursor;
use crate::gpu::{GlyphInstance, QuadInstance};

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
        for y in 0..rows {
            let row = grid.row(y);
            let py = y as f32 * ch;

            // Subtle elevated strip for the bottom statusline.
            if y == status_row {
                self.base_quads.push(QuadInstance::solid(
                    0.0,
                    py,
                    vw,
                    (vh - py).max(ch),
                    rgba_from_srgb(SURFACE_BG_SRGB, 1.0),
                ));
                self.base_quads.push(QuadInstance::solid(
                    0.0,
                    py,
                    vw,
                    1.0,
                    rgba_from_srgb(SURFACE_BORDER_SRGB, 0.7),
                ));
            }

            let mut run_start: Option<(u16, [f32; 4])> = None;
            for x in 0..cols {
                let cell = &row[usize::from(x)];
                let (_, bg) = resolve_style(cell.style, default_fg, default_bg);
                let is_default_bg = cell.style.bg == Color::Reset
                    && !cell.style.attributes.contains(Attributes::REVERSE);

                match run_start {
                    Some((_, sbg)) if !is_default_bg && sbg == bg => {}
                    Some((sx, sbg)) => {
                        self.base_quads.push(QuadInstance::solid(
                            sx as f32 * cw,
                            py,
                            f32::from(x - sx) * cw,
                            ch,
                            sbg,
                        ));
                        run_start = if is_default_bg { None } else { Some((x, bg)) };
                    }
                    None => {
                        if !is_default_bg {
                            run_start = Some((x, bg));
                        }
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
                let px = x as f32 * cw;
                let (fg, _) = resolve_style(cell.style, default_fg, default_bg);
                let attrs = cell.style.attributes;

                if attrs.contains(Attributes::UNDERLINE) {
                    let ul_y = (py + metrics.baseline + 2.0).min(py + ch - 1.5);
                    self.base_quads
                        .push(QuadInstance::solid(px, ul_y, cw, 1.5, fg));
                }
                if attrs.contains(Attributes::STRIKE) {
                    let st_y = py + ch * 0.5;
                    self.base_quads
                        .push(QuadInstance::solid(px, st_y, cw, 1.5, fg));
                }

                let sym = cell.symbol.as_str();
                if sym.is_empty() || sym == " " {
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
            let target = match c.shape {
                Shape::Block => [cx, cy, cw, ch],
                Shape::Bar => [cx, cy + 1.0, (cw * 0.22).max(2.0), ch - 2.0],
                Shape::Underline => [cx, cy + ch - 2.5, cw, 2.5],
            };
            self.cursor.set_target(target);
            animating = self.cursor.step(now);
            let rect = self.cursor.rect();
            let cursor_col = rgba_from_srgb(
                ACCENT_SRGB,
                match c.shape {
                    Shape::Block => 0.30,
                    Shape::Bar | Shape::Underline => 0.96,
                },
            );
            let cursor_border = rgba_from_srgb(ACCENT_SRGB, 0.94);
            self.base_quads.push(QuadInstance::panel(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                cursor_col,
                cursor_border,
                3.0,
                if c.shape == Shape::Block { 1.5 } else { 0.0 },
                if c.shape == Shape::Block { 8.0 } else { 5.0 },
                0.32,
            ));
        }

        // 3. Floating Toasts (bottom-right rounded notification cards).
        if !editor.toasts().is_empty() {
            self.draw_floating_toasts(editor, (vw, vh), default_fg, atlas, queue);
        }

        // 4. Configurable Command Line (`noice`, `flow`, or `classic`) with live suggestions.
        if let Some(prompt) = editor.prompt() {
            self.draw_cmdline(editor, prompt, (vw, vh), default_fg, atlas, queue);
        }

        // 5. Elevated Fuzzy Picker Modal.
        if let Some(picker) = editor.picker() {
            self.draw_floating_picker(
                editor,
                picker,
                (vw, vh),
                &ui,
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
            CmdlineBorder::Rounded => (12.0, 1.4, false),
            CmdlineBorder::Single => (3.0, 1.25, false),
            CmdlineBorder::Double => (8.0, 1.5, true),
            CmdlineBorder::Heavy => (6.0, 2.6, false),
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
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let style = match editor.cmdline_style() {
            CmdlineStyle::Auto | CmdlineStyle::Noice => CmdlineStyle::Noice,
            other => other,
        };
        let (all, selected) = editor.command_suggestions();
        // A window of the list that keeps the selected suggestion in view.
        let first = selected.map_or(0, |i| (i + 1).saturating_sub(SUGGESTION_ROWS));
        let suggestions = &all[first.min(all.len())..all.len().min(first + SUGGESTION_ROWS)];
        let selected = selected.map(|i| i - first);
        let border_kind = editor.cmdline_border();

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

                let bg = rgba_from_srgb(SURFACE_BG_SRGB, 1.0);
                let border_col = rgba_from_srgb(SURFACE_BORDER_SRGB, 0.95);
                let accent = rgba_from_srgb(badge_srgb, 1.0);

                self.draw_bordered_card(
                    bar_x, bar_y, bar_w, total_h, bg, border_col, accent, radius, border_w,
                    is_double, 26.0, 0.52,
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
                    suggestions.len(),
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
                        rgba_from_srgb(SURFACE_BORDER_SRGB, 0.8),
                    ));
                    self.draw_suggestions_list(
                        suggestions,
                        selected,
                        (bar_x + 8.0, bar_y + bar_h + 6.0, bar_w - 16.0, sug_row_h),
                        badge_srgb,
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
                    atlas,
                    queue,
                );
            }
            CmdlineStyle::Classic => {
                // Classic bottom-docked bar with rising suggestion popup above it.
                let bar_h = (ch * 1.55).round();
                let bar_y = vh - bar_h;
                let bg = rgba_from_srgb(SURFACE_ELEVATED_SRGB, 1.0);
                let accent = rgba_from_srgb(badge_srgb, 1.0);
                self.overlay_quads
                    .push(QuadInstance::solid(0.0, bar_y, vw, bar_h, bg));
                self.overlay_quads.push(QuadInstance::solid(
                    0.0,
                    bar_y,
                    vw,
                    1.5,
                    with_alpha(accent, 0.7),
                ));
                self.draw_cmdline_input_row(
                    prompt,
                    (0.0, bar_y, vw, bar_h, cw * 1.4),
                    (badge_icon, badge_text, badge_srgb),
                    suggestions.len(),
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
                        rgba_from_srgb(SURFACE_BG_SRGB, 1.0),
                        rgba_from_srgb(SURFACE_BORDER_SRGB, 0.95),
                        accent,
                        radius,
                        border_w,
                        is_double,
                        20.0,
                        0.45,
                    );
                    self.draw_suggestions_list(
                        suggestions,
                        selected,
                        (sug_x + 8.0, sug_y + 7.0, sug_w - 16.0, sug_row_h),
                        badge_srgb,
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

                let bg = rgba_from_srgb(SURFACE_BG_SRGB, 1.0);
                let border_col = rgba_from_srgb(badge_srgb, 0.62);
                let accent = rgba_from_srgb(badge_srgb, 1.0);

                self.draw_bordered_card(
                    card_x, card_y, card_w, card_h, bg, border_col, accent, radius, border_w,
                    is_double, 26.0, 0.54,
                );
                // Specular top sheen.
                self.overlay_quads.push(QuadInstance::rounded(
                    card_x + radius.max(6.0),
                    card_y + 1.0,
                    (card_w - radius.max(6.0) * 2.0).max(16.0),
                    1.0,
                    rgba_from_srgb(SPECULAR_HIGHLIGHT_SRGB, 0.25),
                    0.5,
                ));

                self.draw_cmdline_input_row(
                    prompt,
                    (card_x, card_y, card_w, card_h, pad_x),
                    (badge_icon, badge_text, badge_srgb),
                    suggestions.len(),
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
                            rgba_from_srgb(SURFACE_BG_SRGB, 1.0),
                            rgba_from_srgb(SURFACE_BORDER_SRGB, 0.9),
                            accent,
                            radius,
                            border_w.min(1.5),
                            false,
                            20.0,
                            0.44,
                        );
                        self.draw_suggestions_list(
                            suggestions,
                            selected,
                            (card_x + 8.0, sug_y + 7.0, card_w - 16.0, sug_row_h),
                            badge_srgb,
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
                    self.draw_cmdline_message(editor, card_x, msg_y, card_w, atlas, queue);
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
    fn draw_cmdline_input_row(
        &mut self,
        prompt: &Prompt,
        (x, y, w, h, pad_x): (f32, f32, f32, f32, f32),
        (badge_icon, badge_text, badge_srgb): (&str, &str, [u8; 3]),
        suggestion_count: usize,
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let cw = m.width;
        let ch = m.height;
        let text_y = y + (h - ch) * 0.5;
        let fg = rgba_from_srgb(default_fg, 1.0);
        let muted = rgba_from_srgb(MUTED_FG_SRGB, 1.0);

        // Mode badge pill.
        let badge_label = format!("{badge_icon} {badge_text}");
        let badge_pad = cw * 0.75;
        let badge_w = badge_label.chars().count() as f32 * cw + badge_pad * 2.0;
        let badge_h = (ch * 1.12).min(h - 8.0);
        let badge_x = x + pad_x * 0.7;
        let badge_y = y + (h - badge_h) * 0.5;
        self.overlay_quads.push(QuadInstance::panel(
            badge_x,
            badge_y,
            badge_w,
            badge_h,
            rgba_from_srgb(badge_srgb, 0.16),
            rgba_from_srgb(badge_srgb, 0.35),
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

        // Right-side Tab hint pill when live suggestions are available.
        let right_edge = if suggestion_count > 0 && w > 40.0 * cw {
            let hint = "Tab ↹";
            let hw = hint.chars().count() as f32 * cw + cw * 1.1;
            let hx = x + w - pad_x * 0.7 - hw;
            self.overlay_quads.push(QuadInstance::rounded(
                hx,
                badge_y,
                hw,
                badge_h,
                rgba_from_srgb(SURFACE_ELEVATED_SRGB, 1.0),
                5.0,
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
        let cursor_cols = input[..cursor_byte].graphemes(true).count();
        let max_cols = (avail / cw).floor().max(1.0) as usize;
        let skip_cols = cursor_cols.saturating_sub(max_cols.saturating_sub(1));

        if input.is_empty() && prompt.kind() == &PromptKind::Command {
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                label_end,
                text_y,
                avail,
                "Type a command or :set option…",
                with_alpha(muted, 0.58),
                false,
                true,
            );
        } else {
            let visible: String = input
                .graphemes(true)
                .skip(skip_cols)
                .take(max_cols)
                .collect();
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                label_end,
                text_y,
                avail,
                &visible,
                fg,
                false,
                false,
            );
        }

        let cur_x = label_end + (cursor_cols - skip_cols) as f32 * cw;
        self.overlay_quads.push(QuadInstance::panel(
            cur_x,
            text_y + 1.5,
            2.2,
            ch - 3.0,
            rgba_from_srgb(badge_srgb, 1.0),
            [0.0; 4],
            1.0,
            0.0,
            4.0,
            0.4,
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_suggestions_list(
        &mut self,
        suggestions: &[CommandSuggestion],
        selected: Option<usize>,
        (x, y, w, row_h): (f32, f32, f32, f32),
        accent_srgb: [u8; 3],
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let cw = m.width;
        let ch = m.height;
        let accent = rgba_from_srgb(accent_srgb, 1.0);
        let fg = rgba_from_srgb(default_fg, 1.0);
        let muted = rgba_from_srgb(MUTED_FG_SRGB, 1.0);

        // One name column for the rows shown: as wide as the longest name,
        // at most 45% of the row; descriptions take the rest.
        let longest = suggestions
            .iter()
            .map(|s| s.label.graphemes(true).count())
            .max()
            .unwrap_or(0);
        let name_w = ((longest as f32 + 1.0) * cw).min(w * 0.45).max(cw * 4.0);
        for (i, sug) in suggestions.iter().enumerate() {
            let ry = y + i as f32 * row_h;
            let ty = ry + (row_h - ch) * 0.5;
            let is_sel = selected == Some(i);
            if is_sel {
                self.overlay_quads.push(QuadInstance::panel(
                    x,
                    ry + 1.0,
                    w,
                    row_h - 2.0,
                    with_alpha(accent, 0.15),
                    with_alpha(accent, 0.38),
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
            };
            let tag_w = (tag.len() as f32 + 1.4) * cw;
            let tag_x = x + 10.0;
            self.overlay_quads.push(QuadInstance::rounded(
                tag_x,
                ry + (row_h - ch * 0.92) * 0.5,
                tag_w,
                ch * 0.92,
                rgba_from_srgb(tag_srgb, 0.14),
                4.0,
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
            let name_max = name_w;
            let name_end = draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                name_x,
                ty,
                name_max,
                &sug.label,
                if is_sel { fg } else { with_alpha(fg, 0.92) },
                is_sel,
                false,
            );

            // Description aligned neatly to the right of the name.
            let desc_x = (name_x + name_w + cw * 1.5).max(name_end + cw * 1.5);
            let desc_avail = (x + w - 10.0 - desc_x).max(0.0);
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
    }

    fn draw_cmdline_message(
        &mut self,
        editor: &Editor,
        x: f32,
        y: f32,
        w: f32,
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
            rgba_from_srgb(SURFACE_ELEVATED_SRGB, 1.0),
            rgba_from_srgb(SURFACE_BORDER_SRGB, 0.85),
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
    /// highlighted fuzzy matches, smooth selection pill, scrollbar, and split
    /// syntax-highlighted preview pane with file header.
    #[allow(clippy::too_many_arguments)]
    fn draw_floating_picker(
        &mut self,
        editor: &Editor,
        picker: &Picker,
        (vw, vh): (f32, f32),
        ui: &UiStyles,
        default_fg: [u8; 3],
        default_bg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let cw = m.width;
        let ch = m.height;

        // Subtle dark backdrop scrim.
        self.overlay_quads
            .push(QuadInstance::solid(0.0, 0.0, vw, vh, [0.0, 0.0, 0.0, 0.44]));

        let modal_w = (vw * 0.84)
            .clamp((60.0 * cw).min(vw - 24.0), (180.0 * cw).min(vw - 24.0))
            .round();
        let modal_h = (vh * 0.78)
            .clamp((14.0 * ch).min(vh - 32.0), (60.0 * ch).min(vh - 32.0))
            .round();
        let mx = ((vw - modal_w) * 0.5).round();
        let my = ((vh - modal_h) * 0.44).max(16.0).round();

        let surface = rgba_from_srgb(SURFACE_BG_SRGB, 1.0);
        let elevated = rgba_from_srgb(SURFACE_ELEVATED_SRGB, 1.0);
        let border = rgba_from_srgb(SURFACE_BORDER_SRGB, 0.95);
        let accent = rgba_from_srgb(ACCENT_SRGB, 1.0);
        let fg = rgba_from_srgb(default_fg, 1.0);
        let muted = rgba_from_srgb(MUTED_FG_SRGB, 1.0);
        let match_fg = rgba_from_srgb(color_to_srgb(ui.picker_match.fg, ACCENT_YELLOW_SRGB), 1.0);

        // Main modal container with rounded corners & deep soft shadow.
        self.overlay_quads.push(QuadInstance::panel(
            mx, my, modal_w, modal_h, surface, border, 14.0, 1.25, 32.0, 0.60,
        ));
        // Subtle specular top highlight.
        self.overlay_quads.push(QuadInstance::rounded(
            mx + 14.0,
            my + 1.0,
            modal_w - 28.0,
            1.0,
            rgba_from_srgb(SPECULAR_HIGHLIGHT_SRGB, 0.22),
            0.5,
        ));

        // Top search header bar.
        let header_h = (ch * 2.1).round();
        self.overlay_quads.push(QuadInstance::rounded(
            mx + 1.0,
            my + 1.0,
            modal_w - 2.0,
            header_h,
            elevated,
            13.0,
        ));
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
        let title_w = (title.chars().count() as f32 * cw + title_pad * 2.0).min(modal_w * 0.28);
        let title_x = mx + 14.0;
        self.overlay_quads.push(QuadInstance::panel(
            title_x,
            my + (header_h - ch * 1.15) * 0.5,
            title_w,
            ch * 1.15,
            with_alpha(accent, 0.16),
            with_alpha(accent, 0.34),
            7.0,
            1.0,
            0.0,
            0.0,
        ));
        draw_str_overlay(
            &mut self.overlay_glyphs,
            atlas,
            queue,
            title_x + title_pad,
            header_ty,
            title_w - title_pad,
            title,
            accent,
            true,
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
        let count_w = count_str.len() as f32 * cw + cw * 1.4;
        let count_x = mx + modal_w - count_w - 14.0;
        self.overlay_quads.push(QuadInstance::rounded(
            count_x,
            my + (header_h - ch * 1.1) * 0.5,
            count_w,
            ch * 1.1,
            rgba_from_srgb(DEFAULT_BG_SRGB, 0.85),
            6.0,
        ));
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
        let query = picker.query();
        let q_cur_byte = picker.query_cursor().min(query.len());
        let q_cur_cols = query[..q_cur_byte].graphemes(true).count();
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
                "Type to fuzzy-filter…",
                with_alpha(muted, 0.62),
                false,
                true,
            );
        } else {
            let vis: String = query
                .graphemes(true)
                .skip(q_skip)
                .take(q_max_cols)
                .collect();
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                q_x,
                header_ty,
                q_avail,
                &vis,
                fg,
                false,
                false,
            );
        }
        let q_cursor_x = q_x + (q_cur_cols - q_skip) as f32 * cw;
        self.overlay_quads.push(QuadInstance::panel(
            q_cursor_x,
            header_ty + 1.5,
            2.2,
            ch - 3.0,
            accent,
            [0.0; 4],
            1.0,
            0.0,
            4.0,
            0.35,
        ));

        // Body area: left results list + optional right preview pane.
        let body_y = my + header_h + 1.0;
        let body_h = (modal_h - header_h - 2.0).max(ch);
        let show_preview = picker.preview_shown() && modal_w >= 90.0 * cw;
        let list_w = if show_preview {
            (modal_w * 0.44).round()
        } else {
            modal_w
        };

        let row_h = (ch * 1.36).round();
        let list_pad = 10.0;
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
            let inner_list_w = list_w - 24.0;
            for (slot, row_idx) in (scroll..rows.len()).take(visible_rows).enumerate() {
                let ry = body_y + list_pad + slot as f32 * row_h;
                let ty = ry + (row_h - ch) * 0.5;
                let selected = row_idx == cur;
                if selected {
                    self.overlay_quads.push(QuadInstance::panel(
                        mx + 10.0,
                        ry + 1.0,
                        list_w - 22.0,
                        row_h - 2.0,
                        rgba_from_srgb(SURFACE_HOVER_SRGB, 0.92),
                        with_alpha(accent, 0.45),
                        7.0,
                        1.0,
                        0.0,
                        0.0,
                    ));
                    self.overlay_quads.push(QuadInstance::rounded(
                        mx + 10.0,
                        ry + 4.5,
                        3.0,
                        row_h - 9.0,
                        accent,
                        1.5,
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
                    if x + cw > right {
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
                    if let Some(entry) =
                        atlas.get_or_rasterize(queue, g, matched || selected, false)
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
                    x += cw;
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
                self.overlay_quads.push(QuadInstance::rounded(
                    mx + list_w - 7.5,
                    thumb_y,
                    4.0,
                    thumb_h,
                    with_alpha(accent, 0.5),
                    2.0,
                ));
            }
        }

        if show_preview {
            let px = mx + list_w;
            let pw = modal_w - list_w;
            self.overlay_quads
                .push(QuadInstance::solid(px, body_y, 1.0, body_h, border));

            if let Some(item) = picker.item(cur) {
                // Preview sub-header bar showing the previewed item name.
                let sub_h = (ch * 1.45).round();
                self.overlay_quads.push(QuadInstance::solid(
                    px + 1.0,
                    body_y,
                    pw - 2.0,
                    sub_h,
                    rgba_from_srgb(DEFAULT_BG_SRGB, 0.55),
                ));
                self.overlay_quads.push(QuadInstance::solid(
                    px + 1.0,
                    body_y + sub_h,
                    pw - 2.0,
                    1.0,
                    with_alpha(border, 0.7),
                ));
                draw_str_overlay(
                    &mut self.overlay_glyphs,
                    atlas,
                    queue,
                    px + 14.0,
                    body_y + (sub_h - ch) * 0.5,
                    pw - 28.0,
                    &item.label,
                    rgba_from_srgb(ACCENT_CYAN_SRGB, 0.9),
                    true,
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
                    default_fg,
                    default_bg,
                    atlas,
                    queue,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_picker_preview(
        &mut self,
        editor: &Editor,
        picker: &Picker,
        item: &flash_core::picker::PickerItem,
        (x, y, w, h): (f32, f32, f32, f32),
        default_fg: [u8; 3],
        default_bg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let cw = m.width;
        let ch = m.height;
        let muted = rgba_from_srgb(MUTED_FG_SRGB, 1.0);
        let accent = rgba_from_srgb(ACCENT_SRGB, 1.0);

        let (text_ref, spans, target_line, placeholder): (
            Option<&Text>,
            &[SyntaxSpan],
            Option<usize>,
            Option<&str>,
        ) = match &item.target {
            PickTarget::Path(path) => match picker.preview_of(path) {
                Some(Preview::Text(t)) => (Some(t), picker.preview_spans(path), None, None),
                Some(other) => (None, &[], None, other.placeholder()),
                None => (None, &[], None, Some("Loading preview…")),
            },
            PickTarget::Place { path, line_col, .. } => {
                // `LineCol` is 1-based; the preview counts from 0.
                let line = line_col.map(|lc| (lc.line as usize).saturating_sub(1));
                match picker.preview_of(path) {
                    Some(Preview::Text(t)) => (Some(t), picker.preview_spans(path), line, None),
                    Some(other) => (None, &[], line, other.placeholder()),
                    None => (None, &[], line, Some("Loading preview…")),
                }
            }
            PickTarget::Document(doc_id) => match editor.document(*doc_id) {
                Some(doc) => (
                    Some(doc.text()),
                    doc.syntax_spans(0..doc.text().byte_len()),
                    None,
                    None,
                ),
                None => (None, &[], None, Some("Document closed")),
            },
            PickTarget::Lsp(loc) => match picker.preview_of(&loc.path) {
                Some(Preview::Text(t)) => (
                    Some(t),
                    picker.preview_spans(&loc.path),
                    usize::try_from(loc.line).ok(),
                    None,
                ),
                Some(other) => (None, &[], None, other.placeholder()),
                None => (None, &[], None, Some("Loading preview…")),
            },
            PickTarget::Command(cmd) => (None, &[], None, Some(cmd.as_str())),
            _ => (None, &[], None, None),
        };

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
        let first_line = target_line
            .map(|l| l.saturating_sub(max_lines / 3))
            .unwrap_or(0)
            .min(total_lines.saturating_sub(1));

        let gutter_w = cw * 5.0;
        let code_x = x + gutter_w + cw * 0.8;
        let code_w = (w - gutter_w - cw).max(cw);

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
            let ln = format!("{:>4}", line_no + 1);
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
                    with_alpha(muted, 0.7)
                },
                is_target,
                false,
            );

            let Ok(range) = text.line_range(line_no) else {
                continue;
            };
            let Ok(slice) = text.slice(range.clone()) else {
                continue;
            };
            let line_str = slice.to_string();
            let mut next_span = spans.partition_point(|s| s.end <= range.start);
            let mut gx = code_x;
            let right = code_x + code_w;
            for (rel_byte, g) in line_str.grapheme_indices(true) {
                if gx + cw > right {
                    break;
                }
                if g == "\t" {
                    gx += cw * 4.0;
                    continue;
                }
                let abs_byte = range.start + rel_byte;
                while next_span < spans.len() && spans[next_span].end <= abs_byte {
                    next_span += 1;
                }
                let style = spans
                    .get(next_span)
                    .filter(|s| s.start <= abs_byte)
                    .map(|s| editor.scope_style(s.scope))
                    .unwrap_or(Style::default());
                let (fg, _) = resolve_style(style, default_fg, default_bg);
                let bold = style.attributes.contains(Attributes::BOLD);
                let italic = style.attributes.contains(Attributes::ITALIC);
                if let Some(entry) = atlas.get_or_rasterize(queue, g, bold, italic) {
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
                gx += cw;
            }
        }
    }

    /// Renders bottom-right floating notification toast pills.
    fn draw_floating_toasts(
        &mut self,
        editor: &Editor,
        (vw, vh): (f32, f32),
        default_fg: [u8; 3],
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
    ) {
        let m = atlas.metrics();
        let pad_x = 14.0;
        let pad_y = 8.0;
        let gap = 8.0;
        let mut bottom = vh - m.height - 16.0;
        for toast in editor.toasts().iter().rev() {
            let text_w = (toast.text.graphemes(true).count() as f32 * m.width).min(vw * 0.5);
            let card_w = text_w + pad_x * 2.0;
            let card_h = m.height + pad_y * 2.0;
            let y = bottom - card_h;
            if y < 12.0 {
                break;
            }
            let x = vw - card_w - 16.0;
            let style = editor.scope_style(toast.scope);
            let accent = rgba_from_srgb(color_to_srgb(style.fg, ACCENT_SRGB), 0.72);
            // Opaque: in linear light a few percent of bright text behind a dark
            // card shows plainly once encoded to sRGB.
            let bg = with_alpha(
                mix_rgba(rgba_from_srgb(SURFACE_ELEVATED_SRGB, 1.0), accent, 0.08),
                1.0,
            );
            self.overlay_quads.push(QuadInstance::panel(
                x, y, card_w, card_h, bg, accent, 9.0, 1.1, 16.0, 0.42,
            ));
            draw_str_overlay(
                &mut self.overlay_glyphs,
                atlas,
                queue,
                x + pad_x,
                y + pad_y,
                text_w,
                &toast.text,
                rgba_from_srgb(default_fg, 1.0),
                false,
                false,
            );
            bottom = y - gap;
        }
    }
}

/// Draws a single-line string into `glyphs`, returning the final `x` position.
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
    let mut x = x0;
    // Text that does not fit ends in `…` in its last cell.
    let cols = (max_w / cw).floor().max(0.0) as usize;
    let fits = text.graphemes(true).nth(cols).is_none();
    let shown = if fits { cols } else { cols.saturating_sub(1) };
    let ellipsis = (!fits && cols > 0).then_some("…");
    for g in text.graphemes(true).take(shown).chain(ellipsis) {
        if g != " "
            && let Some(entry) = atlas.get_or_rasterize(queue, g, bold, italic)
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
        x += cw;
    }
    x
}
