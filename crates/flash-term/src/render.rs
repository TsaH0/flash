//! Frames: the views on screen with their selections, the separators
//! between split views, the status line or prompt, and the cursor.
//!
//! Each frame is composed into a [`Grid`] of cells and compared with the
//! grid the terminal shows; only what changed is written
//! ([`crate::emit`], DECISIONS 044). Styles come from the theme
//! ([`flash_core::theme`]).
//!
//! Columns: graphemes are measured with `unicode-width` per cluster
//! (`flash_core::width`), tabs expand to the view's tab width, and a
//! view's `left` column scrolls horizontally (soft wrap draws rows
//! instead). A wide grapheme cut by an edge is drawn as blanks. Terminals
//! disagree on the width of some emoji sequences; where one draws a
//! cluster wider or narrower than `unicode-width` says, the cluster itself
//! looks wrong (a known limitation), but the cursor is placed explicitly
//! after any cluster whose per-character width differs from its cluster
//! width, so the rest of the line stays in the right columns.

use std::io::{self, Write};
use std::num::NonZeroU8;
use std::ops::Range as Span;

use flash_core::display::{BlockPlacement, DisplayLayers, DisplayLines, Inlay, StyledText};
use flash_core::lsp::{
    CompletionItem, Severity, completion_kind_name, completion_kind_scope,
};
use flash_core::semantic::SemanticSpan;
use flash_core::syntax::SyntaxSpan;
use flash_core::theme::{Attributes, Color, Style, UiStyles};
use flash_core::width::grapheme_width;
use flash_core::{
    CmdlineBorder, CursorShape, Direction, Document, Editor, InlineDiagnosticsMode,
    InlineDiagnosticsPrefix, Label, Layout, LineDiagnostic, OptionId, OptionValue, Prompt, Rect,
    RenderWhitespace, Row, Selection, Text, ToastBorder, ToastIcons, ToastPosition, ViewId,
    key_name,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::emit::{CursorState, Emitter, Shape, Stats, Strategy};
use crate::grid::Grid;
use highlight::{Highlights, Window, WordHighlights};

mod cmdline;
mod highlight;
mod picker;

pub use picker::preview_title;

/// The most cells a frame composes. A hostile trace can resize to
/// 65535×65535; beyond this, rows past it are not drawn.
const MAX_CELLS: usize = 1 << 20;

/// Builds frames: composes a grid and writes what changed since the last
/// frame into a buffer it keeps.
#[derive(Debug)]
pub struct Renderer {
    buf: Vec<u8>,
    /// Use the views' [`flash_core::Layout`] caches (tests turn it off to
    /// check it changes nothing: every line is then laid out from its
    /// start).
    use_layout: bool,
    strategy: Strategy,
    /// The frame being composed, and the one the terminal shows (if
    /// known).
    next: Grid,
    shown: Grid,
    shown_valid: bool,
    emitter: Emitter,
    stats: Stats,
    /// Buffers composing reuses, and search matches kept between frames.
    scratch: Scratch,
}

/// What composing a frame reuses from the last one.
#[derive(Debug, Default)]
struct Scratch {
    /// Rows of the line being drawn.
    rows: Vec<Row>,
    /// Search matches, kept between frames.
    highlights: Highlights,
    occurrences: WordHighlights,
    /// Decorated marker ranges of the span being drawn.
    decorations: Vec<Decoration>,
    /// Decorations collected this frame, over all spans.
    decorated: usize,
    /// Where this frame drew its overlays.
    overlays: Vec<Overlay>,
}

/// What an [`Overlay`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverlayKind {
    /// Hover text or completion, near the cursor.
    Popup,
    /// The toasts above the status line.
    Toasts,
    Picker,
    /// The command line's suggestion menu.
    Menu,
}

/// Where a frame drew something over the views (ADR-022: a session
/// sends it as a surface of its own).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overlay {
    pub kind: OverlayKind,
    /// The bounds of the cells it wrote.
    pub rect: Rect,
}

/// A decorated byte range and the style it is drawn in (Stage 8).
type Decoration = (Span<usize>, Style);

impl Default for Renderer {
    fn default() -> Self {
        Renderer::new()
    }
}

impl Renderer {
    pub fn new() -> Renderer {
        Renderer {
            buf: Vec::with_capacity(64 << 10),
            use_layout: true,
            strategy: Strategy::default(),
            next: Grid::default(),
            shown: Grid::default(),
            shown_valid: false,
            emitter: Emitter::default(),
            stats: Stats::default(),
            scratch: Scratch::default(),
        }
    }

    /// How frames are written (default [`Strategy::Cells`]).
    pub fn set_strategy(&mut self, strategy: Strategy) {
        self.strategy = strategy;
    }

    /// Forgets what the terminal shows: the next frame clears the screen
    /// and writes everything (after a suspend, or anything else that may
    /// have drawn on the terminal).
    pub fn invalidate(&mut self) {
        self.shown_valid = false;
        self.emitter.reset();
    }

    /// Bytes the last frame searched for matches to underline (0 when
    /// nothing changed where they show).
    pub fn highlight_bytes(&self) -> usize {
        self.scratch.highlights.bytes()
    }

    /// Decorations the last frame collected over all the spans it drew
    /// (markers touching what is visible).
    pub fn decorations(&self) -> usize {
        self.scratch.decorated
    }

    /// What the last frame wrote.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// The grid [`compose_grid`](Self::compose_grid) composed last.
    pub fn composed(&self) -> &Grid {
        &self.next
    }

    /// Where the last composed frame drew its popup, toasts, picker and
    /// command-line menu, in drawing order.
    pub fn overlays(&self) -> &[Overlay] {
        &self.scratch.overlays
    }

    /// The bytes that bring the terminal from the last frame to `grid`,
    /// with the cursor at `cursor`: for a frontend that is sent its grid
    /// rather than an editor (a session client, ADR-022).
    pub fn frame_grid(&mut self, grid: &Grid, cursor: Option<CursorState>) -> &[u8] {
        self.buf.clear();
        if grid.width() == 0 || grid.height() == 0 {
            self.shown_valid = false;
            self.stats = Stats::default();
            return &self.buf;
        }
        self.next.clone_from(grid);
        let prev = self.shown_valid.then_some(&self.shown);
        self.stats = self
            .emitter
            .frame(&mut self.buf, prev, &self.next, cursor, self.strategy);
        std::mem::swap(&mut self.next, &mut self.shown);
        self.shown_valid = true;
        &self.buf
    }

    /// The bytes that bring the terminal from the last frame to `editor`'s
    /// state, with `latency_ns` on the status line if the `status-latency`
    /// option is on. Empty for a zero-sized screen. O(visible cells + the
    /// layout walks of the views' cursor lines).
    pub fn frame(&mut self, editor: &Editor, latency_ns: u64) -> &[u8] {
        self.buf.clear();
        let (width, height) = editor.screen();
        if width == 0 || height == 0 {
            self.shown_valid = false;
            self.stats = Stats::default();
            return &self.buf;
        }
        let cursor = self.compose_next(editor, (width, height), latency_ns, false);
        let prev = self.shown_valid.then_some(&self.shown);
        self.stats = self
            .emitter
            .frame(&mut self.buf, prev, &self.next, cursor, self.strategy);
        std::mem::swap(&mut self.next, &mut self.shown);
        self.shown_valid = true;
        &self.buf
    }

    /// Composes `editor`'s frame into a [`Grid`] and emits nothing, for a
    /// frontend that draws cells itself (the GUI). With `skip_toasts`,
    /// toasts are left out: the frontend draws its own. The picker and
    /// the command line are in the grid, one look for every frontend.
    /// `None` for an empty screen.
    pub fn compose_grid(
        &mut self,
        editor: &Editor,
        latency_ns: u64,
        skip_toasts: bool,
    ) -> Option<(&Grid, Option<CursorState>)> {
        let (width, height) = editor.screen();
        if width == 0 || height == 0 {
            return None;
        }
        let cursor = self.compose_next(editor, (width, height), latency_ns, skip_toasts);
        Some((&self.next, cursor))
    }

    /// `editor`'s frame into `self.next` (at most [`MAX_CELLS`] cells);
    /// the cursor's place. `width` and `height` are not 0.
    fn compose_next(
        &mut self,
        editor: &Editor,
        (width, height): (u16, u16),
        latency_ns: u64,
        skip_toasts: bool,
    ) -> Option<CursorState> {
        let rows = (MAX_CELLS / usize::from(width)).clamp(1, usize::from(u16::MAX));
        let height = height.min(rows as u16);
        self.scratch.highlights.begin(editor.search_highlight());
        self.scratch.occurrences.begin(editor.cursor_occurrences());
        self.scratch.decorated = 0;
        let cursor = compose(
            &mut self.next,
            &mut self.scratch,
            editor,
            (width, height),
            latency_ns,
            self.use_layout,
            skip_toasts,
        );
        self.scratch.highlights.end();
        self.scratch.occurrences.end();
        cursor
    }

    /// Writes the frame for `editor` to `out` (the caller flushes).
    pub fn render(
        &mut self,
        editor: &Editor,
        latency_ns: u64,
        out: &mut impl Write,
    ) -> io::Result<()> {
        out.write_all(self.frame(editor, latency_ns))
    }
}

fn shape(s: CursorShape) -> Shape {
    match s {
        CursorShape::Block => Shape::Block,
        CursorShape::Bar => Shape::Bar,
        CursorShape::Underline => Shape::Underline,
    }
}

/// Composes `editor`'s screen into `grid`; returns where the cursor goes.
fn compose(
    grid: &mut Grid,
    scratch: &mut Scratch,
    editor: &Editor,
    (width, height): (u16, u16),
    latency_ns: u64,
    use_layout: bool,
    skip_toasts: bool,
) -> Option<CursorState> {
    let ui = *editor.theme().ui();
    grid.reset(width, height, ui.text);
    let focus = editor.focus();
    let mut cursor = None;
    for &(id, rect) in editor.tiles() {
        // Clipped to the grid (a capped huge screen).
        let rect = Rect {
            height: rect.height.min(height.saturating_sub(rect.y)),
            ..rect
        };
        let at = draw_pane(grid, scratch, editor, id, rect, use_layout, &ui);
        if focus == Some(id) {
            cursor = at;
        }
    }
    for sep in editor.separators() {
        let r = sep.rect;
        if r.y >= height {
            continue;
        }
        if sep.vertical {
            for y in r.y..(r.y + r.height).min(height) {
                grid.put(r.x, y, r.x + 1, "│", 1, ui.separator, false);
            }
        } else {
            let name = editor
                .view_document(sep.view)
                .map(|(_, d)| document_name(editor, d))
                .unwrap_or_default();
            // A rule naming the pane above: bold in the text's colors
            // while that pane has focus.
            let right = r.x + r.width;
            for x in r.x..right {
                grid.put(x, r.y, right, "─", 1, ui.separator, false);
            }
            let style = if focus == Some(sep.view) {
                ui.text.patch(BOLD)
            } else {
                ui.separator
            };
            let cells = text_width(&name).min(usize::from(r.width.saturating_sub(3)));
            if cells > 0 {
                put_text(grid, r.x + 1, r.y, 1, " ", 0, ui.separator);
                put_text(grid, r.x + 2, r.y, cells as u16, &name, 0, style);
                let after = r.x + 2 + cells as u16;
                put_text(grid, after, r.y, 1, " ", 0, ui.separator);
            }
        }
    }
    // Docks beside the tiles, then floats over them (Stage 13a-1).
    if let Some(at) = draw_panels(grid, scratch, editor, use_layout, &ui, height) {
        cursor = Some(at);
    }
    scratch.overlays.clear();
    // The popup over the text, near the focused view's cursor (Stage 10).
    if let Some(at) = cursor {
        grid.begin_region();
        draw_popup(grid, editor, at, (width, height.saturating_sub(1)), &ui);
        note_overlay(grid, scratch, OverlayKind::Popup);
    }
    let text_rows = height.saturating_sub(1);
    if !skip_toasts {
        // Toasts above the status line, newest lowest (Stage 13c D3).
        grid.begin_region();
        draw_toasts(grid, editor, (width, text_rows), &ui);
        note_overlay(grid, scratch, OverlayKind::Toasts);
    }
    // The picker over the views (Stage 11c-2); the cursor on its query.
    grid.begin_region();
    let picked = picker::draw_picker(grid, editor, (width, text_rows), &ui);
    note_overlay(grid, scratch, OverlayKind::Picker);
    if let Some((x, y)) = picked {
        draw_bottom(
            grid,
            editor,
            cursor,
            (width, height),
            latency_ns,
            use_layout,
            &ui,
            None,
        );
        return Some(CursorState {
            x,
            y,
            shape: shape(editor.cursor_shape(focus)),
        });
    }
    // The command line: its suggestion menu over the views, the prompt
    // on the bottom row. The plugin's appearance is asked once a frame.
    let appearance = editor.prompt().and_then(|p| editor.cmdline_appearance(p));
    if editor.prompt().is_some() {
        grid.begin_region();
        cmdline::draw_menu(grid, editor, appearance.as_ref(), (width, text_rows), &ui);
        note_overlay(grid, scratch, OverlayKind::Menu);
    }
    draw_bottom(
        grid,
        editor,
        cursor,
        (width, height),
        latency_ns,
        use_layout,
        &ui,
        appearance.as_ref(),
    )
}

/// Ends the region an overlay of `kind` was drawn in, keeping it if it
/// drew anything.
fn note_overlay(grid: &mut Grid, scratch: &mut Scratch, kind: OverlayKind) {
    if let Some(rect) = grid.end_region() {
        scratch.overlays.push(Overlay { kind, rect });
    }
}

/// The last row: the prompt, or the focused view's status line; where
/// the cursor goes (the prompt's, else the focused view's).
#[allow(clippy::too_many_arguments)]
fn draw_bottom(
    grid: &mut Grid,
    editor: &Editor,
    cursor: Option<(u16, u16)>,
    (width, height): (u16, u16),
    latency_ns: u64,
    use_layout: bool,
    ui: &UiStyles,
    appearance: Option<&flash_core::CmdlineAppearance>,
) -> Option<CursorState> {
    let focus = editor.focus();
    let bottom = height - 1;
    if let Some(prompt) = editor.prompt() {
        let (line, at) = cmdline::prompt_text(prompt, appearance);
        let cols = usize::from(width);
        let skip = if at >= cols { at + 1 - cols } else { 0 };
        grid.fill(0, bottom, width, ui.prompt);
        put_text(grid, 0, bottom, width, &line, skip, ui.prompt);
        // A plugin's placeholder after the cursor of an empty command.
        if prompt.input().is_empty()
            && matches!(prompt.kind(), flash_core::PromptKind::Command)
            && let Some(hint) = appearance.and_then(|a| a.placeholder.as_deref())
        {
            let x = (at - skip + 1).min(cols);
            let room = (cols - x).min(text_width(hint));
            let dim = Style {
                attributes: flash_core::theme::Attributes::DIM,
                ..Style::default()
            };
            put_text(grid, x as u16, bottom, room as u16, hint, 0, ui.prompt.patch(dim));
        }
        // What the editor says while the prompt is open (a pattern that
        // does not compile, a lost origin), right-aligned after the
        // input, which keeps its cells and the cursor (backlog B30).
        let message = first_line(editor.message());
        let used = text_width(&line).saturating_sub(skip).min(cols);
        let room = cols.saturating_sub(used + PROMPT_GAP);
        if !message.is_empty() && room > 0 {
            let cells = text_width(message).min(room);
            let x = (cols - cells) as u16;
            put_text(grid, x, bottom, cells as u16, message, 0, ui.prompt);
        }
        return Some(CursorState {
            x: (at - skip).min(cols - 1) as u16,
            y: bottom,
            shape: shape(editor.cursor_shape(focus)),
        });
    }
    let focus = focus?;
    let (view, doc) = editor.view_document(focus)?;
    let selection = doc.selection(focus)?;
    let head = editor.cursor_position(focus);
    let (line, column) = view
        .cursor()
        .filter(|_| use_layout && view.layout().revision() == doc.revision())
        .filter(|c| Some(c.offset) == head)
        .copied()
        .or_else(|| Layout::locate_from_start(view.layout().config(), doc.text(), head?))
        .map_or((0, 0), |c| (c.line, c.column));
    let show_latency =
        editor.option(OptionId::STATUS_LATENCY, None) == Some(OptionValue::Bool(true));
    if editor.has_statusline_provider() {
        let ctx = build_statusline_context(
            editor,
            focus,
            doc,
            selection,
            (line, column),
            show_latency.then_some(latency_ns),
            usize::from(width),
        );
        if let Some(layout) = editor.render_statusline_layout(&ctx) {
            draw_plugin_statusline(grid, bottom, width, &layout, ui.statusline);
        } else {
            let status = status_line(
                editor,
                focus,
                doc,
                selection,
                (line, column),
                show_latency.then_some(latency_ns),
                usize::from(width),
            );
            grid.fill(0, bottom, width, ui.statusline);
            put_text(grid, 0, bottom, width, &status, 0, ui.statusline);
        }
    } else {
        let status = status_line(
            editor,
            focus,
            doc,
            selection,
            (line, column),
            show_latency.then_some(latency_ns),
            usize::from(width),
        );
        grid.fill(0, bottom, width, ui.statusline);
        put_text(grid, 0, bottom, width, &status, 0, ui.statusline);
    }
    cursor.map(|(x, y)| CursorState {
        x,
        y,
        shape: shape(editor.cursor_shape(Some(focus))),
    })
}

/// Paints one row's line-number cell at `(x, y)`, `gutter` columns wide:
/// the number right-aligned and a space after it, or blank (Stage 11a).
/// What the decorations of one line draw (Stage 13c): its sign, its
/// background, its end-of-line text.
#[derive(Default)]
struct LineDecor {
    sign: Option<(char, Style)>,
    background: Option<Style>,
    text: Option<(String, Style)>,
}

/// The decorated lines among `lines` of `doc`, by line: only markers with
/// a decoration, found through the byte range of those lines. Empty
/// (no allocation) when the document has none.
fn line_decor(
    editor: &Editor,
    doc: &Document,
    lines: std::ops::Range<usize>,
) -> std::collections::BTreeMap<usize, LineDecor> {
    let mut out = std::collections::BTreeMap::new();
    let markers = doc.markers();
    if !markers.has_decor() || lines.is_empty() {
        return out;
    }
    let text = doc.text();
    let last = lines.end.min(text.line_count()).saturating_sub(1);
    let (Ok(a), Ok(b)) = (text.line_range(lines.start), text.line_range(last)) else {
        return out;
    };
    markers.for_each_in(a.start..=b.end, |m| {
        let Some(d) = markers.decor(m.id) else {
            return;
        };
        let Ok(line) = text.line_of_offset(m.start) else {
            return;
        };
        let entry: &mut LineDecor = out.entry(line).or_default();
        if let Some(s) = d.sign {
            entry.sign = Some((s.ch, editor.scope_style(s.scope)));
        }
        if let Some(scope) = d.line_scope {
            entry.background = Some(editor.scope_style(scope));
        }
        if let Some((t, scope)) = &d.text {
            entry.text = Some((t.to_string(), editor.scope_style(*scope)));
        }
    });
    out
}

/// The sign column's cells of row `y`: blank in the gutter's style, the
/// sign if any.
fn draw_sign(
    grid: &mut Grid,
    x: u16,
    y: u16,
    width: u16,
    sign: Option<(char, Style)>,
    ui: &UiStyles,
) {
    if width == 0 {
        return;
    }
    grid.fill(x, y, x + width, ui.linenr);
    if let Some((ch, style)) = sign {
        let mut buf = [0u8; 4];
        put_text(
            grid,
            x,
            y,
            1,
            ch.encode_utf8(&mut buf),
            0,
            ui.linenr.patch(style),
        );
    }
}

/// End-of-line virtual text: one cell after the line's end (at visual
/// column `end` of the row drawn at `x0`), clipped at `right`.
fn draw_eol_text(
    grid: &mut Grid,
    x0: u16,
    y: u16,
    end: usize,
    right: u16,
    text: &str,
    style: Style,
) {
    let x = usize::from(x0) + end + 1;
    if x >= usize::from(right) {
        return;
    }
    let x = x as u16;
    let room = usize::from(right - x);
    let cells = text_width(text).min(room);
    if cells > 0 {
        put_text(grid, x, y, cells as u16, text, 0, style);
    }
}

fn diag_rank(s: Severity) -> u8 {
    match s {
        Severity::Error => 3,
        Severity::Warning => 2,
        Severity::Info => 1,
        Severity::Hint => 0,
    }
}

/// Truncates `text` to at most `max_cols` display columns, adding `…` if cut.
fn clip_display(text: &str, max_cols: usize) -> String {
    if text_width(text) <= max_cols {
        return text.to_owned();
    }
    let limit = max_cols.saturating_sub(1);
    let mut out = String::new();
    let mut cols = 0usize;
    for g in text.graphemes(true) {
        let w = text_cells(g);
        if cols + w > limit {
            break;
        }
        out.push_str(g);
        cols += w;
    }
    out.push('…');
    out
}

/// Helix-style inline diagnostic message and style for `line`, respecting
/// `inline-diagnostics`, cursor-line vs other-lines severity filters, prefix
/// style, and max width.
fn inline_diag_for_line(
    editor: &Editor,
    diags: &std::collections::BTreeMap<usize, LineDiagnostic>,
    line: usize,
    cursor_line: Option<usize>,
    mode: InlineDiagnosticsMode,
    ui: &UiStyles,
) -> Option<(String, Style)> {
    if mode == InlineDiagnosticsMode::Off {
        return None;
    }
    let diag = diags.get(&line)?;
    if diag.message.is_empty() {
        return None;
    }
    let on_cursor = cursor_line == Some(line);
    let min_sev = match mode {
        InlineDiagnosticsMode::Off => return None,
        InlineDiagnosticsMode::CursorLine => {
            if !on_cursor {
                return None;
            }
            editor.inline_diagnostics_severity()
        }
        InlineDiagnosticsMode::All => {
            if on_cursor {
                editor.inline_diagnostics_severity()
            } else {
                editor.inline_diagnostics_other_lines()?
            }
        }
    };
    if diag_rank(diag.severity) < diag_rank(min_sev) {
        return None;
    }
    let prefix = match (editor.inline_diagnostics_prefix(), diag.severity) {
        (InlineDiagnosticsPrefix::Helix, Severity::Error) => "■ ",
        (InlineDiagnosticsPrefix::Helix, Severity::Warning) => "▲ ",
        (InlineDiagnosticsPrefix::Helix, Severity::Info) => "● ",
        (InlineDiagnosticsPrefix::Helix, Severity::Hint) => "◆ ",
        (InlineDiagnosticsPrefix::Icons, Severity::Error) => "✖ ",
        (InlineDiagnosticsPrefix::Icons, Severity::Warning) => "▲ ",
        (InlineDiagnosticsPrefix::Icons, Severity::Info) => "ℹ ",
        (InlineDiagnosticsPrefix::Icons, Severity::Hint) => "✦ ",
        (InlineDiagnosticsPrefix::Minimal, _) => "│ ",
        (InlineDiagnosticsPrefix::Ascii, Severity::Error) => "E: ",
        (InlineDiagnosticsPrefix::Ascii, Severity::Warning) => "W: ",
        (InlineDiagnosticsPrefix::Ascii, Severity::Info) => "I: ",
        (InlineDiagnosticsPrefix::Ascii, Severity::Hint) => "H: ",
    };
    let style = match diag.severity {
        Severity::Error => ui.diag_error,
        Severity::Warning => ui.diag_warning,
        Severity::Info => ui.diag_info,
        Severity::Hint => ui.diag_hint,
    };
    let suffix = if diag.count > 1 {
        format!(" (+{})", diag.count - 1)
    } else {
        String::new()
    };
    let max_len = editor.inline_diagnostics_max_len();
    let msg_budget = max_len
        .saturating_sub(text_width(prefix) + text_width(&suffix) + 1)
        .max(8);
    let body = clip_display(&diag.message, msg_budget);
    Some((format!(" {prefix}{body}{suffix} "), style))
}

/// Gutter sign for a line's LSP diagnostic when `diagnostic-signs` is on.
fn diag_sign_for_line(
    diags: &std::collections::BTreeMap<usize, LineDiagnostic>,
    line: usize,
    enabled: bool,
    ui: &UiStyles,
) -> Option<(char, Style)> {
    if !enabled {
        return None;
    }
    let diag = diags.get(&line)?;
    Some(match diag.severity {
        Severity::Error => ('●', ui.diag_error),
        Severity::Warning => ('▲', ui.diag_warning),
        Severity::Info => ('ℹ', ui.diag_info),
        Severity::Hint => ('◆', ui.diag_hint),
    })
}

fn draw_label(grid: &mut Grid, x: u16, y: u16, gutter: u16, label: Option<Label>, ui: &UiStyles) {
    let style = match label {
        Some(l) if l.current => ui.linenr_selected,
        _ => ui.linenr,
    };
    grid.fill(x, y, x + gutter, style);
    if let Some(l) = label {
        let width = gutter.saturating_sub(1);
        let digits = usize::from(width);
        let mut buf = [b' '; 32];
        let mut n = l.number;
        let mut pos = buf.len();
        loop {
            pos -= 1;
            buf[pos] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        let num_len = buf.len() - pos;
        if digits <= buf.len() {
            let start = buf.len() - digits.max(num_len);
            if let Ok(text) = std::str::from_utf8(&buf[start..]) {
                put_text(grid, x, y, width, text, 0, style);
            }
        } else {
            let text = format!("{:>digits$}", l.number);
            put_text(grid, x, y, width, &text, 0, style);
        }
    }
}

/// [`draw_view`], then the cursor's row in `ui.cursor-line` where the
/// view's `cursor-line` is on.
fn draw_pane(
    grid: &mut Grid,
    scratch: &mut Scratch,
    editor: &Editor,
    id: ViewId,
    rect: Rect,
    use_layout: bool,
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    // A terminal pane draws its program's screen (Stage 13d-2 D6).
    if let Some(screen) = editor
        .view(id)
        .and_then(|v| editor.terminal_screen(v.doc()))
    {
        return draw_terminal(grid, screen, rect, ui);
    }
    let at = draw_view(grid, scratch, editor, id, rect, use_layout, ui);
    if let Some((_, y)) = at
        && editor.view(id).is_some_and(|v| v.options().cursor_line)
    {
        grid.patch(rect.x, y, rect.x + rect.width, ui.cursor_line);
    }
    at
}

/// A terminal's screen in `rect`: top-left aligned, clipped, the rest
/// blank, each cell's colors over `ui.text` (its default colors are the
/// text's). Returns where its cursor is, if shown and inside `rect`.
fn draw_terminal(
    grid: &mut Grid,
    screen: &flash_core::term::TermScreen,
    rect: Rect,
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let right = rect.x + rect.width;
    for y in 0..rect.height {
        let row = rect.y + y;
        grid.fill(rect.x, row, right, ui.text);
        if y >= screen.rows {
            continue;
        }
        let mut x = 0;
        while x < screen.cols.min(rect.width) {
            let Some(cell) = screen.cell(x, y) else {
                break;
            };
            let cells = if cell.wide { 2 } else { 1 };
            let style = ui.text.patch(cell.style);
            if cell.symbol.is_empty() || cell.symbol == " " {
                grid.fill(rect.x + x, row, (rect.x + x + cells).min(right), style);
            } else if x + cells <= rect.width {
                put_grapheme(
                    grid,
                    rect.x + x,
                    row,
                    right,
                    &cell.symbol,
                    usize::from(cells),
                    style,
                );
            } else {
                // A wide cell cut by the pane's edge.
                grid.fill(rect.x + x, row, right, style);
            }
            x += cells;
        }
    }
    let (cx, cy) = screen.cursor?;
    (cx < rect.width && cy < rect.height).then_some((rect.x + cx, rect.y + cy))
}

/// The panels: each dock's title row, border and hairlines around its
/// panes; each float's frame (cleared to `ui.popup`), title and header
/// in its top border, footer in its bottom one, hairlines with their
/// junctions, then its panes. Returns where the focused pane's cursor is,
/// if a pane has the focus.
fn draw_panels(
    grid: &mut Grid,
    scratch: &mut Scratch,
    editor: &Editor,
    use_layout: bool,
    ui: &UiStyles,
    height: u16,
) -> Option<(u16, u16)> {
    let focus = editor.focus();
    let mut cursor = None;
    let rows = height.saturating_sub(1);
    for panel in editor.panels() {
        let Some(frame) = panel.frame else {
            continue;
        };
        if frame.y >= rows {
            continue;
        }
        let border = ui.panel_border;
        let right = frame.x + frame.width;
        let bottom = (frame.y + frame.height).min(rows);
        match panel.kind {
            flash_core::PanelKind::Dock { side, .. } => {
                // The title row across the dock; a side dock's border
                // column faces the tiles.
                for x in frame.x..right {
                    grid.put(x, frame.y, right, "─", 1, border, false);
                }
                rail(grid, frame.x, frame.y, right, panel.title, panel.header, ui);
                let column = match side {
                    flash_core::DockSide::Left => Some(right - 1),
                    flash_core::DockSide::Right => Some(frame.x),
                    flash_core::DockSide::Bottom => None,
                };
                if let Some(cx) = column {
                    for y in frame.y + 1..bottom {
                        grid.put(cx, y, cx + 1, "│", 1, border, false);
                    }
                }
                for &hx in panel.hairlines {
                    for y in frame.y + 1..bottom {
                        grid.put(hx, y, hx + 1, "│", 1, border, false);
                    }
                }
            }
            flash_core::PanelKind::Float { .. } => {
                for y in frame.y..bottom {
                    grid.fill(frame.x, y, right, ui.popup);
                }
                let last = frame.y + frame.height - 1;
                for x in frame.x + 1..right - 1 {
                    grid.put(x, frame.y, right, "─", 1, border, false);
                    if last < rows {
                        grid.put(x, last, right, "─", 1, border, false);
                    }
                }
                grid.put(frame.x, frame.y, right, "╭", 1, border, false);
                grid.put(right - 1, frame.y, right, "╮", 1, border, false);
                for y in frame.y + 1..last.min(rows) {
                    grid.put(frame.x, y, right, "│", 1, border, false);
                    grid.put(right - 1, y, right, "│", 1, border, false);
                }
                if last < rows {
                    grid.put(frame.x, last, right, "╰", 1, border, false);
                    grid.put(right - 1, last, right, "╯", 1, border, false);
                }
                for &hx in panel.hairlines {
                    grid.put(hx, frame.y, hx + 1, "┬", 1, border, false);
                    for y in frame.y + 1..last.min(rows) {
                        grid.put(hx, y, hx + 1, "│", 1, border, false);
                    }
                    if last < rows {
                        grid.put(hx, last, hx + 1, "┴", 1, border, false);
                    }
                }
                rail(
                    grid,
                    frame.x + 1,
                    frame.y,
                    right - 1,
                    panel.title,
                    panel.header,
                    ui,
                );
                if last < rows && !panel.footer.is_empty() {
                    let cells =
                        text_width(panel.footer).min(usize::from(frame.width.saturating_sub(6)));
                    if cells > 0 {
                        put_text(grid, frame.x + 2, last, 1, " ", 0, border);
                        put_text(
                            grid,
                            frame.x + 3,
                            last,
                            cells as u16,
                            panel.footer,
                            0,
                            ui.panel_footer,
                        );
                        put_text(grid, frame.x + 3 + cells as u16, last, 1, " ", 0, border);
                    }
                }
            }
        }
        // A declarative surface's widgets (ADR-020).
        if let Some(layout) = panel.surface {
            let base = match panel.kind {
                flash_core::PanelKind::Float { .. } => ui.popup,
                flash_core::PanelKind::Dock { .. } => ui.text,
            };
            draw_surface(grid, editor, layout, base, ui, rows);
            if panel.focused && layout.cursor.is_some_and(|(_, y)| y < rows) {
                cursor = layout.cursor;
            }
        }
        for &(id, rect) in panel.panes {
            let Some(rect) = rect else {
                continue;
            };
            let rect = Rect {
                height: rect.height.min(rows.saturating_sub(rect.y)),
                ..rect
            };
            let at = draw_pane(grid, scratch, editor, id, rect, use_layout, ui);
            if focus == Some(id) {
                cursor = at;
            }
        }
    }
    cursor
}

/// A surface's laid-out widgets (ADR-020) over `base`, clipped above row
/// `rows`: each role in the theme's style for it (a badge in its own
/// scope's, reversed if that sets no background), each span's colors
/// and attributes over it.
fn draw_surface(
    grid: &mut Grid,
    editor: &Editor,
    layout: &flash_core::ui::UiLayout,
    base: Style,
    ui: &UiStyles,
    rows: u16,
) {
    use flash_core::ui::{DrawOp, Role};
    let theme = editor.theme();
    let style_of = |role: &Role| match role {
        Role::Text => base,
        Role::Muted => base.patch(ui.panel_footer),
        Role::Selected => base.patch(ui.popup_selected),
        Role::Accent => base.patch(ui.panel_title),
        Role::Border => base.patch(ui.panel_border),
        Role::Input => base.patch(theme.get("ui.input").unwrap_or(ui.cursor_line)),
        Role::Bar => base.patch(theme.get("ui.progress").unwrap_or(ui.panel_title)),
        Role::Badge(scope) => {
            let s = theme.get(scope).unwrap_or(ui.panel_title);
            if s.bg == Color::Reset {
                base.patch(s).patch(Style {
                    attributes: Attributes::REVERSE,
                    ..Style::default()
                })
            } else {
                base.patch(s)
            }
        }
    };
    let r = layout.rect;
    for y in r.y..(r.y + r.height).min(rows) {
        grid.fill(r.x, y, r.x + r.width, base);
    }
    let mut glyph = [0u8; 4];
    for op in &layout.ops {
        match op {
            DrawOp::Fill { rect, role } => {
                let style = style_of(role);
                for y in rect.y..(rect.y + rect.height).min(rows) {
                    grid.fill(rect.x, y, rect.x + rect.width, style);
                }
            }
            DrawOp::Text {
                x,
                y,
                width,
                text,
                role,
                span,
            } if *y < rows => {
                let style = style_of(role);
                let style = span.map_or(style, |s| s.to_style(style));
                put_text(grid, *x, *y, *width, text, 0, style);
            }
            DrawOp::Repeat {
                x,
                y,
                width,
                glyph: g,
                role,
            } if *y < rows => {
                let style = style_of(role);
                let g: &str = g.encode_utf8(&mut glyph);
                let right = x + width;
                for cx in *x..right {
                    grid.put(cx, *y, right, g, 1, style, false);
                }
            }
            _ => {}
        }
    }
}

/// `─ title ─ header ` from `x` in row `y`, clipped before `right`: the
/// title in `ui.panel.title`, the header in the border's style.
fn rail(grid: &mut Grid, x: u16, y: u16, right: u16, title: &str, header: &str, ui: &UiStyles) {
    let room = usize::from(right.saturating_sub(x));
    let mut at = x;
    let mut put = |grid: &mut Grid, s: &str, style| {
        let left = usize::from(right.saturating_sub(at)).min(room);
        let cells = text_width(s).min(left);
        if cells > 0 {
            put_text(grid, at, y, cells as u16, s, 0, style);
            at += cells as u16;
        }
    };
    if !title.is_empty() {
        put(grid, "─ ", ui.panel_border);
        put(grid, title, ui.panel_title);
        put(grid, " ", ui.panel_border);
    }
    if !header.is_empty() {
        put(grid, "─ ", ui.panel_border);
        put(grid, header, ui.panel_border);
        put(grid, " ", ui.panel_border);
    }
}

/// Draws view `id` into `rect` (its gutter, then its text to the right);
/// returns its primary cursor's cell if it is inside the rectangle.
fn draw_view(
    grid: &mut Grid,
    scratch: &mut Scratch,
    editor: &Editor,
    id: ViewId,
    rect: Rect,
    use_layout: bool,
    ui: &UiStyles,
) -> Option<(u16, u16)> {
    let Scratch {
        rows,
        highlights,
        occurrences,
        decorations,
        decorated: collected,
        ..
    } = scratch;
    let (view, doc) = editor.view_document(id)?;
    // Jump labels shown in this view (Stage 11b-2); none: no allocation.
    let label_cells: Vec<(usize, char)> = editor
        .jump_labels()
        .filter(|l| l.view == id)
        .map(|l| l.cells(doc.text()))
        .unwrap_or_default();
    // The gutter's columns, then the text's: every width below is the text
    // width the core lays out and scrolls with (Stage 11a). Resolved once
    // for the frame; rows are labelled from it.
    let labels = editor.gutter(id)?;
    let geometry = labels.geometry;
    // The sign column first (Stage 13c), then the line numbers.
    let sign_x = rect.x;
    let signs = labels.signs;
    let gutter_x = rect.x + signs;
    let gutter = geometry.gutter - signs;
    let rect = Rect {
        x: rect.x + geometry.gutter,
        width: geometry.text_width,
        ..rect
    };
    for y in 0..rect.height {
        draw_sign(grid, sign_x, rect.y + y, signs, None, ui);
        if gutter > 0 {
            draw_label(grid, gutter_x, rect.y + y, gutter, None, ui);
        }
    }
    let selection = doc.selection(id)?;
    let yanked = editor.yank_highlight(id);
    let yank_strength = editor.yank_strength(id);
    let text = doc.text();
    let tab = view.options().tab_width;
    let cols = usize::from(rect.width);
    let height = usize::from(rect.height);
    // The primary cursor: the block's grapheme in normal mode.
    let head = editor
        .cursor_position(id)
        .unwrap_or_else(|| selection.primary().head());
    // Without the cache (tests), a fresh layout lays every line out from
    // its start: its marks are never current.
    let fresh = Layout::new(view.layout().config());
    let layout = if use_layout { view.layout() } else { &fresh };
    let current = use_layout && layout.revision() == doc.revision();
    let cursor_at = match view.cursor().filter(|c| current && c.offset == head) {
        Some(c) => Some(*c),
        // O(length of the head's line).
        None => Layout::locate_from_start(layout.config(), text, head),
    };
    let highlight = editor.search_highlight();
    let occurrence = (editor.focus() == Some(id))
        .then(|| editor.cursor_occurrences())
        .flatten();
    let block = editor.block_cursor(id);
    // Don't paint a solid selection cell beneath the focused terminal
    // beam or underline, regardless of which mode requested it.
    let thin_caret = (editor.focus() == Some(id)
        && editor.cursor_shape(Some(id)) != CursorShape::Block
        && editor.prompt().is_none()
        && editor.picker().is_none())
    .then_some(head);
    let span = |content, eol, row: usize, left, from| Span_ {
        content,
        eol,
        at: (rect.x, rect.y + row as u16),
        left,
        width: cols,
        tab,
        from,
    };
    // Folds hide lines and blocks add rows (ADR-015); inlays sit in rows.
    let layers = doc.display();
    let display: &DisplayLines = layers.lines();
    let plain = display.is_plain();
    let inlays = layers.inlays();
    let line_count = text.line_count();
    // Past the last line on screen: each shown line takes at least a row.
    let shown_end = if plain {
        view.top() + height
    } else {
        let (mut l, mut n) = (view.top(), 0);
        while n < height {
            match display.shown_at_or_after(l, line_count) {
                Some(s) => (l, n) = (s + 1, n + 1),
                None => break,
            }
        }
        l
    };
    // Decorated lines on screen (Stage 13c).
    let decor = line_decor(editor, doc, view.top()..shown_end);
    // Helix-style inline diagnostics and gutter signs for visible lines.
    let line_diags = editor.line_diagnostics(view.doc(), view.top()..shown_end);
    let cursor_line = cursor_at.map(|c| c.line);
    let view_opts = *view.options();
    let mut cell = None;
    if view.options().soft_wrap {
        let mut y = 0;
        let mut line = view.top();
        let mut first = view.top_row();
        while y < height && line < line_count {
            // Display rows (ADR-015): a hidden line has none; a shown
            // one its block rows above, its text rows, its rows below.
            if !plain {
                match display.shown_at_or_after(line, line_count) {
                    Some(l) if l != line => (line, first) = (l, 0),
                    Some(_) => {}
                    None => break,
                }
            }
            let (above, below) = display.block_rows(line);
            let at = BlockAt {
                layers,
                lines: display,
                line,
                rect,
                left: 0,
                ui,
            };
            if first < above {
                at.draw(grid, BlockPlacement::Above, first, &mut y, height);
                first = above;
            }
            let text_first = first - above;
            rows.clear();
            rows.extend(layout.rows(doc, line, text_first).take(height - y));
            let window = match (rows.first(), rows.last()) {
                (Some(a), Some(b)) => Window::Rows {
                    start: a.start,
                    end: b.end,
                },
                _ => Window::Rows { start: 0, end: 0 },
            };
            let matches = highlights.matches(highlight, text, view.doc(), doc.revision(), window);
            let occ = occurrences.matches(occurrence, text, view.doc(), doc.revision(), window);
            if let (Some(a), Some(b)) = (rows.first(), rows.last()) {
                decorated(editor, doc, a.start..b.end, decorations);
                *collected += decorations.len();
            }
            let (syntax, semantic) = match (rows.first(), rows.last()) {
                (Some(a), Some(b)) => (
                    doc.syntax_spans(a.start..b.end),
                    doc.semantic_spans(a.start..b.end),
                ),
                _ => (&[][..], Vec::new()),
            };
            for r in rows.iter() {
                if let Some(c) = cursor_at.filter(|c| c.line == line && c.row == r.index) {
                    let x = c.visual_column();
                    if x < cols {
                        cell = Some((rect.x + x as u16, rect.y + y as u16));
                    }
                }
                let d = decor.get(&line);
                let sign = d
                    .and_then(|d| d.sign)
                    .or_else(|| {
                        diag_sign_for_line(&line_diags, line, view_opts.diagnostic_signs, ui)
                    })
                    .filter(|_| r.index == 0);
                draw_sign(grid, sign_x, rect.y + y as u16, signs, sign, ui);
                if gutter > 0 {
                    let label = labels.label(line, r.index);
                    draw_label(grid, gutter_x, rect.y + y as u16, gutter, label, ui);
                }
                let s = span(r.start..r.end, r.last, y, r.column, (r.start, r.column));
                let paint = Paint {
                    matches,
                    occurrences: occ,
                    decorations,
                    syntax,
                    semantic: &semantic,
                    editor,
                    block,
                    thin_caret,
                    yanked,
                    yank_strength,
                    labels: &label_cells,
                    indent_guides: view_opts.indent_guides && r.index == 0,
                    render_whitespace: view_opts.render_whitespace,
                };
                let mut eol_col = draw_row(grid, text, selection, &paint, &s, inlays, ui);
                if r.last {
                    eol_col = draw_placeholder(grid, display, line, &s, eol_col, editor, ui);
                }
                let row_y = rect.y + y as u16;
                if let Some(bg) = d.and_then(|d| d.background) {
                    grid.underlay(rect.x, row_y, rect.x + rect.width, bg.bg);
                }
                if view_opts.color_column > 0 {
                    let target_col = usize::from(view_opts.color_column).saturating_sub(1);
                    if let Some(rx) = target_col.checked_sub(r.column)
                        && rx < cols
                    {
                        let gx = rect.x + rx as u16;
                        grid.underlay(gx, row_y, gx + 1, ui.ruler.bg);
                    }
                }
                if r.last {
                    let eol_diag = if d.and_then(|d| d.text.as_ref()).is_none() {
                        inline_diag_for_line(
                            editor,
                            &line_diags,
                            line,
                            cursor_line,
                            view_opts.inline_diagnostics,
                            ui,
                        )
                    } else {
                        None
                    };
                    let eol_text: Option<(&str, Style)> = d
                        .and_then(|d| d.text.as_ref().map(|(t, st)| (t.as_str(), *st)))
                        .or_else(|| eol_diag.as_ref().map(|(t, st)| (t.as_str(), *st)));
                    if let (Some((t, style)), Some(end)) = (eol_text, eol_col) {
                        draw_eol_text(grid, rect.x, row_y, end, rect.x + rect.width, t, style);
                    }
                }
                y += 1;
            }
            if below > 0 && y < height {
                // Past every text row: the rows below, from where the
                // view starts in them.
                let skip = if rows.is_empty() {
                    text_first.saturating_sub(layout.rows(doc, line, 0).count())
                } else {
                    0
                };
                at.draw(grid, BlockPlacement::Below, skip, &mut y, height);
            }
            line += 1;
            first = 0;
        }
    } else {
        let mut y = 0;
        let mut line = view.top();
        // Where the view starts in its top line's display rows.
        let mut first = if plain { 0 } else { view.top_row() };
        while y < height {
            if !plain {
                match display.shown_at_or_after(line, line_count) {
                    Some(l) if l != line => (line, first) = (l, 0),
                    Some(_) => {}
                    None => break,
                }
            }
            let Ok(content) = text.line_range(line) else {
                break;
            };
            let (above, below) = display.block_rows(line);
            let at = BlockAt {
                layers,
                lines: display,
                line,
                rect,
                left: view.left(),
                ui,
            };
            if first < above {
                at.draw(grid, BlockPlacement::Above, first, &mut y, height);
                first = above;
            }
            if y >= height {
                break;
            }
            if first > above {
                // The view starts in the rows below.
                at.draw(
                    grid,
                    BlockPlacement::Below,
                    first - above - 1,
                    &mut y,
                    height,
                );
                (line, first) = (line + 1, 0);
                continue;
            }
            let row = y;
            let d = decor.get(&line);
            let sign = d
                .and_then(|d| d.sign)
                .or_else(|| diag_sign_for_line(&line_diags, line, view_opts.diagnostic_signs, ui));
            draw_sign(grid, sign_x, rect.y + row as u16, signs, sign, ui);
            if gutter > 0 {
                let label = labels.label(line, 0);
                draw_label(grid, gutter_x, rect.y + row as u16, gutter, label, ui);
            }
            // Long lines start drawing at the layout's last mark before
            // the left column.
            let from = layout.start_before(doc, line, view.left());
            let window = Window::Line {
                from: from.0,
                column: from.1,
                end: content.end,
                left: view.left(),
                width: cols,
                tab,
            };
            let matches = highlights.matches(highlight, text, view.doc(), doc.revision(), window);
            // Only the markers touching the visible bytes: a long line's
            // rest is not drawn (O(visible columns) to find its end).
            let visible = if doc.markers().is_empty() {
                from.0..from.0
            } else {
                highlight::bytes_of(text, window)
            };
            decorated(editor, doc, visible, decorations);
            *collected += decorations.len();
            let syntax = doc.syntax_spans(from.0..content.end);
            let semantic = doc.semantic_spans(from.0..content.end);
            let s = span(content, true, row, view.left(), from);
            let paint = Paint {
                matches,
                occurrences: occurrences.matches(
                    occurrence,
                    text,
                    view.doc(),
                    doc.revision(),
                    window,
                ),
                decorations,
                syntax,
                semantic: &semantic,
                editor,
                block,
                thin_caret,
                yanked,
                yank_strength,
                labels: &label_cells,
                indent_guides: view_opts.indent_guides,
                render_whitespace: view_opts.render_whitespace,
            };
            let eol_col = draw_row(grid, text, selection, &paint, &s, inlays, ui);
            let eol_col = draw_placeholder(grid, display, line, &s, eol_col, editor, ui);
            if let Some(c) = cursor_at.filter(|c| c.line == line)
                && let Some(x) = c.column.checked_sub(view.left()).filter(|&x| x < cols)
            {
                cell = Some((rect.x + x as u16, rect.y + row as u16));
            }
            let row_y = rect.y + row as u16;
            if let Some(bg) = d.and_then(|d| d.background) {
                grid.underlay(rect.x, row_y, rect.x + rect.width, bg.bg);
            }
            if view_opts.color_column > 0 {
                let target_col = usize::from(view_opts.color_column).saturating_sub(1);
                if let Some(rx) = target_col.checked_sub(view.left())
                    && rx < cols
                {
                    let gx = rect.x + rx as u16;
                    grid.underlay(gx, row_y, gx + 1, ui.ruler.bg);
                }
            }
            let eol_diag = if d.and_then(|d| d.text.as_ref()).is_none() {
                inline_diag_for_line(
                    editor,
                    &line_diags,
                    line,
                    cursor_line,
                    view_opts.inline_diagnostics,
                    ui,
                )
            } else {
                None
            };
            let eol_text: Option<(&str, Style)> = d
                .and_then(|d| d.text.as_ref().map(|(t, st)| (t.as_str(), *st)))
                .or_else(|| eol_diag.as_ref().map(|(t, st)| (t.as_str(), *st)));
            // Reuses the visual end column measured by `draw_span` (O(1) extra work).
            if let (Some((t, style)), Some(x)) = (eol_text, eol_col) {
                draw_eol_text(grid, rect.x, row_y, x, rect.x + rect.width, t, style);
            }
            y += 1;
            if below > 0 {
                at.draw(grid, BlockPlacement::Below, 0, &mut y, height);
            }
            (line, first) = (line + 1, 0);
        }
    }
    cell
}

/// Where a line's block rows are drawn (ADR-015).
struct BlockAt<'a> {
    layers: &'a DisplayLayers,
    lines: &'a DisplayLines,
    line: usize,
    rect: Rect,
    /// The first column shown (horizontal scroll).
    left: usize,
    ui: &'a UiStyles,
}

impl BlockAt<'_> {
    /// Draws the line's block rows placed `placement`, from the `skip`th,
    /// at row `*y` on, while `*y < height`.
    fn draw(
        &self,
        grid: &mut Grid,
        placement: BlockPlacement,
        mut skip: usize,
        y: &mut usize,
        height: usize,
    ) {
        let cols = usize::from(self.rect.width);
        for (p, id) in self.lines.blocks_of(self.line) {
            let Some(block) = self.layers.block(id).filter(|_| p == placement) else {
                continue;
            };
            for row in block.lines.iter() {
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                if *y >= height {
                    return;
                }
                let at_y = self.rect.y + *y as u16;
                let mut col = 0;
                for piece in row {
                    let start = col;
                    col += flash_core::display::text_width(&piece.text);
                    if col <= self.left {
                        continue;
                    }
                    let x = start.saturating_sub(self.left);
                    if x >= cols {
                        break;
                    }
                    let skip_cells = self.left.saturating_sub(start);
                    let style = virtual_style(piece, None, self.ui);
                    let x = self.rect.x + x as u16;
                    put_text(
                        grid,
                        x,
                        at_y,
                        (cols - (x - self.rect.x) as usize) as u16,
                        &piece.text,
                        skip_cells,
                        style,
                    );
                }
                *y += 1;
            }
        }
    }
}

/// The style of virtual text: `ui.virtual-text` under its scope's.
fn virtual_style(t: &StyledText, editor: Option<&Editor>, ui: &UiStyles) -> Style {
    let base = ui.text.patch(ui.virtual_text);
    match (t.scope, editor) {
        (Some(scope), Some(editor)) => base.patch(editor.scope_style(scope)),
        _ => base,
    }
}

/// The placeholder of a collapsed fold starting on `line`, after its text
/// (at `eol`, the column after the row's text); the column after it.
fn draw_placeholder(
    grid: &mut Grid,
    lines: &DisplayLines,
    line: usize,
    s: &Span_,
    eol: Option<usize>,
    editor: &Editor,
    ui: &UiStyles,
) -> Option<usize> {
    let (Some((_, text)), Some(x)) = (lines.fold_head(line), eol) else {
        return eol;
    };
    if x < s.width {
        let style = virtual_style(text, Some(editor), ui);
        put_text(
            grid,
            s.at.0 + x as u16,
            s.at.1,
            (s.width - x) as u16,
            &text.text,
            0,
            style,
        );
    }
    Some(x + flash_core::display::text_width(&text.text))
}

/// Draws `s` with the document's inlays in it (ADR-015): the text
/// between them through [`draw_span`], each inlay's text in the cells it
/// takes before the grapheme at its offset. On a wrapped row, the inlays
/// at its start are its own; at its end, the next row's (the line end's
/// are the last row's). The column after the row, as `draw_span`'s.
fn draw_row(
    grid: &mut Grid,
    text: &Text,
    selection: &Selection,
    paint: &Paint<'_>,
    s: &Span_,
    inlays: &[Inlay],
    ui: &UiStyles,
) -> Option<usize> {
    let content = s.content.clone();
    let a = inlays.partition_point(|i| i.offset < s.from.0.max(content.start));
    let mine = &inlays[a..];
    let n = mine
        .iter()
        .take_while(|i| i.offset < content.end || (s.eol && i.offset == content.end))
        .count();
    if n == 0 {
        return draw_span(grid, text, selection, paint, s, ui);
    }
    let (mut seg, mut col) = s.from;
    let right = s.left + s.width;
    let part = |content: Span<usize>, eol: bool, from: (usize, usize)| Span_ {
        content,
        eol,
        at: s.at,
        left: s.left,
        width: s.width,
        tab: s.tab,
        from,
    };
    for inlay in &mine[..n] {
        if inlay.offset > seg {
            let p = Paint {
                indent_guides: paint.indent_guides && seg == content.start,
                render_whitespace: match paint.render_whitespace {
                    // Not the row's end: no trailing whitespace here.
                    RenderWhitespace::Trailing => RenderWhitespace::None,
                    w => w,
                },
                ..*paint
            };
            draw_span(
                grid,
                text,
                selection,
                &p,
                &part(seg..inlay.offset, false, (seg, col)),
                ui,
            );
            col = advance(text, seg, inlay.offset, col, s.tab);
            seg = inlay.offset;
        }
        if col < right && col + inlay.width > s.left {
            let x = col.max(s.left) - s.left;
            let style = virtual_style(&inlay.text, Some(paint.editor), ui);
            let skip = s.left.saturating_sub(col);
            put_text(
                grid,
                s.at.0 + x as u16,
                s.at.1,
                (s.width - x) as u16,
                &inlay.text.text,
                skip,
                style,
            );
        }
        col += inlay.width;
    }
    let p = Paint {
        indent_guides: paint.indent_guides && seg == content.start,
        ..*paint
    };
    draw_span(
        grid,
        text,
        selection,
        &p,
        &part(seg..content.end, s.eol, (seg, col)),
        ui,
    )
}

/// The column after `from..to` (graphemes of one line) starting at `col`.
fn advance(text: &Text, from: usize, to: usize, mut col: usize, tab: NonZeroU8) -> usize {
    let Ok(graphemes) = text.graphemes(from, Direction::Forward) else {
        return col;
    };
    let mut pos = from;
    for g in graphemes {
        if pos >= to {
            break;
        }
        col += grapheme_width(&g, col, tab);
        pos += g.len();
    }
    col
}

/// One span to draw: a line's content or one wrapped row.
struct Span_ {
    content: Span<usize>,
    /// The span ends the line: a secondary cursor at its end is drawn
    /// after it.
    eol: bool,
    /// The screen cell of the span's left edge (column `left`).
    at: (u16, u16),
    left: usize,
    width: usize,
    tab: NonZeroU8,
    /// A grapheme boundary in the span (or its start) at or before
    /// `left`, and its logical column: where walking starts.
    from: (usize, usize),
}

/// What a position is drawn as besides its text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    Selection { primary: bool },
    Cursor,
}

/// The decorated markers of `doc` touching `range`, with their scopes'
/// styles, sorted by start, into `out`. An empty one (a point
/// diagnostic) is drawn over the grapheme at its position, or at a line
/// end over the one before it, and on an empty line not at all (owner
/// audit: it was drawn nowhere). O(log markers + hits).
fn decorated(editor: &Editor, doc: &Document, range: Span<usize>, out: &mut Vec<Decoration>) {
    out.clear();
    if doc.markers().is_empty() {
        return;
    }
    let text = doc.text();
    doc.markers().for_each_in(range.start..=range.end, |m| {
        let Some(scope) = m.decoration else {
            return;
        };
        let span = if m.start < m.end {
            m.start..m.end
        } else if byte_at(text, m.start).is_some_and(|b| !is_line_break(b)) {
            // One byte: the grapheme containing it is drawn.
            m.start..m.start + 1
        } else if m.start > 0 && byte_at(text, m.start - 1).is_some_and(|b| !is_line_break(b)) {
            // Still sorted: markers come in order of start, then end, so
            // every one before this empty one starts before `m.start`.
            m.start - 1..m.start
        } else {
            return;
        };
        out.push((span, editor.scope_style(scope)));
    });
}

/// The byte at `offset`, if it is inside the text. O(log n).
fn byte_at(text: &Text, offset: usize) -> Option<u8> {
    let (chunk, start) = text.chunk_containing(offset)?;
    chunk.as_bytes().get(offset - start).copied()
}

fn is_line_break(b: u8) -> bool {
    b == b'\n' || b == b'\r'
}

/// What a span is styled with besides the text and selection: search
/// matches, decorations, and syntax highlights (Stage 9), all sorted.
struct Paint<'a> {
    matches: &'a [Span<usize>],
    occurrences: &'a [Span<usize>],
    decorations: &'a [Decoration],
    syntax: &'a [SyntaxSpan],
    /// Semantic highlights (ADR-021), drawn over `syntax`.
    semantic: &'a [SemanticSpan],
    /// For the highlights' scope styles (a table read each).
    editor: &'a Editor,
    /// Whether cursors are blocks over their cursor grapheme (normal
    /// mode), else at the head.
    block: bool,
    thin_caret: Option<usize>,
    /// Ranges briefly highlighted after a yank in this view.
    yanked: &'a [flash_core::Range],
    /// How strongly they show (1 to 0 as the flash fades).
    yank_strength: f32,
    /// Jump-label letters by offset, sorted (Stage 11b-2): drawn over the
    /// grapheme starting there.
    labels: &'a [(usize, char)],
    /// Draw vertical indent guides (`│`) in leading whitespace.
    indent_guides: bool,
    /// Visible whitespace mode (`none`, `trailing`, `all`).
    render_whitespace: RenderWhitespace,
}

/// Draws `s`: the cells from logical column `s.left`, `s.width` wide.
/// O(log n + log k + columns from `s.from` to `left + width`, times the
/// decorations on the span, plus the highlights before the left edge).
fn draw_span(
    grid: &mut Grid,
    text: &Text,
    selection: &Selection,
    paint: &Paint<'_>,
    s: &Span_,
    ui: &UiStyles,
) -> Option<usize> {
    let (matches, decorations) = (paint.matches, paint.decorations);
    let (x0, y) = s.at;
    let content = s.content.clone();
    let (from, from_column) = if content.contains(&s.from.0) || s.from.0 == content.end {
        s.from
    } else {
        (content.start, 0)
    };
    let Ok(graphemes) = text.graphemes(from, Direction::Forward) else {
        return None;
    };
    let ranges = selection.ranges();
    let primary = selection.primary_index();
    // First range that can touch this span.
    let mut next = ranges.partition_point(|r| r.end() < content.start);
    // Where a secondary range's cursor is drawn, as the primary's is
    // (`Editor::cursor_position`): with a block, the cursor grapheme (a
    // forward range's last grapheme), else the head (Stage 10b #11). One
    // slot per range `mark` looks at, so each is found once: O(log n).
    let block = paint.block;
    let mut cursors = [(usize::MAX, 0usize); 2];
    let mut cursor_of = |i: usize, r: flash_core::Range| -> usize {
        let slot = i % 2;
        if cursors[slot].0 != i {
            let at = if block && r.head() > r.anchor() {
                text.move_graphemes(r.head(), 1, Direction::Backward)
                    .map_or(r.head(), |p| p.max(r.anchor()))
            } else {
                r.head()
            };
            cursors[slot] = (i, at);
        }
        cursors[slot].1
    };
    let mut mark = |pos: usize| {
        while next < ranges.len() && ranges[next].end() < pos {
            next += 1;
        }
        // At most two ranges involve `pos`: one ending there, one starting
        // there. A secondary cursor is drawn over its own selection.
        for (i, &r) in ranges.iter().enumerate().skip(next).take(2) {
            if i != primary && cursor_of(i, r) == pos {
                return Mark::Cursor;
            }
            if i == primary && paint.thin_caret == Some(pos) {
                continue;
            }
            if !r.is_empty() && r.start() <= pos && pos < r.end() {
                return Mark::Selection {
                    primary: i == primary,
                };
            }
        }
        Mark::None
    };
    let mut next_match = 0;
    let mut in_match = |pos: usize| {
        while next_match < matches.len() && matches[next_match].end <= pos {
            next_match += 1;
        }
        matches
            .get(next_match)
            .is_some_and(|m| m.start <= pos && pos < m.end)
    };
    // The highlight containing a position, walking forward (positions
    // only grow).
    let mut next_syntax = 0;
    let syntax = paint.syntax;
    let mut next_semantic = 0;
    let semantic = paint.semantic;
    let mut syntax_at = |pos: usize| {
        while next_syntax < syntax.len() && syntax[next_syntax].end <= pos {
            next_syntax += 1;
        }
        let style = syntax
            .get(next_syntax)
            .filter(|h| h.start <= pos)
            .map(|h| paint.editor.scope_style(h.scope));
        // A semantic highlight patches the syntax one: what its scope's
        // style leaves unset keeps the Tree-sitter style.
        if semantic.is_empty() {
            return style;
        }
        while next_semantic < semantic.len() && semantic[next_semantic].end <= pos {
            next_semantic += 1;
        }
        match semantic.get(next_semantic).filter(|h| h.start <= pos) {
            Some(h) => {
                let base = style
                    .unwrap_or_default()
                    .patch(paint.editor.scope_style(h.scope));
                Some(match h.modifier {
                    Some(m) => base.patch(paint.editor.scope_style(m)),
                    None => base,
                })
            }
            None => style,
        }
    };
    let mut next_yank = paint.yanked.partition_point(|r| r.end() <= from);
    let mut in_yank = |pos: usize| {
        while next_yank < paint.yanked.len() && paint.yanked[next_yank].end() <= pos {
            next_yank += 1;
        }
        paint
            .yanked
            .get(next_yank)
            .is_some_and(|r| r.start() <= pos)
    };
    let mut next_occ = if paint.occurrences.is_empty() {
        0
    } else {
        paint.occurrences.partition_point(|r| r.end <= from)
    };
    let mut in_occ = |pos: usize| {
        while next_occ < paint.occurrences.len() && paint.occurrences[next_occ].end <= pos {
            next_occ += 1;
        }
        paint
            .occurrences
            .get(next_occ)
            .is_some_and(|r| r.contains(&pos))
    };
    // Syntax, decorations, search, selection/cursor, then the yank flash.
    // A decoration styles a grapheme if it covers any of its `len` bytes
    // (one that starts inside a cluster, on a combining mark, is drawn:
    // Stage 8 review F5).
    let mut first_decor = 0;
    let mut style_at = |m: Mark,
                        matched: bool,
                        occ: bool,
                        pos: usize,
                        len: usize,
                        highlight: Option<Style>,
                        yanked: bool| {
        let mut base = ui.text;
        if let Some(h) = highlight {
            base = base.patch(h);
        }
        while first_decor < decorations.len() && decorations[first_decor].0.end <= pos {
            first_decor += 1;
        }
        let end = pos + len.max(1);
        for (r, style) in decorations[first_decor..]
            .iter()
            .take_while(|(r, _)| r.start < end)
        {
            if pos < r.end {
                base = base.patch(*style);
            }
        }
        // The cursor word and all its occurrences on screen.
        if occ {
            base = base.patch(ui.cursor_word);
        }
        if matched {
            base = base.patch(ui.search);
        }
        let selected = match m {
            Mark::None => base,
            Mark::Selection { primary: true } => base.patch(ui.primary_selection),
            Mark::Selection { primary: false } => base.patch(ui.selection),
            Mark::Cursor => base.patch(ui.cursor),
        };
        if yanked {
            ui.yank.faded_over(selected, paint.yank_strength)
        } else {
            selected
        }
    };
    let (left, tab) = (s.left, s.tab);
    let right = left.saturating_add(s.width);
    let x_right = x0 + s.width as u16;
    let (mut column, mut pos) = (from_column, from);
    let labels = paint.labels;
    let mut next_label = 0;
    let tab_cols = usize::from(tab.get());
    let mut in_leading_ws = paint.indent_guides && from == content.start;
    let trailing_ws_start = if paint.render_whitespace == RenderWhitespace::Trailing {
        // Scan backward from `content.end`: O(trailing whitespace) instead of O(line).
        let mut start = content.end;
        if let Ok(mut back) = text.graphemes(content.end, Direction::Backward) {
            while start > content.start {
                let Some(g) = back.next() else {
                    break;
                };
                if g == " " || g == "\t" {
                    start = back.position().max(content.start);
                } else {
                    break;
                }
            }
        }
        start
    } else {
        content.end
    };
    for g in graphemes {
        if pos >= content.end || column >= right {
            break;
        }
        let cells = grapheme_width(&g, column, tab);
        let end = column + cells;
        if (end <= left && cells > 0) || (column < left && cells == 0) {
            column = end;
            pos += g.len();
            continue;
        }
        let style = style_at(
            mark(pos),
            in_match(pos),
            in_occ(pos),
            pos,
            g.len(),
            syntax_at(pos),
            in_yank(pos),
        );
        let x = x0 + (column.max(left) - left) as u16;
        let visible = end.min(right) - column.max(left);
        while next_label < labels.len() && labels[next_label].0 < pos {
            next_label += 1;
        }
        let label = labels.get(next_label).filter(|&&(at, _)| at == pos);
        if let Some(&(_, letter)) = label.filter(|_| cells > 0) {
            // A label letter in the grapheme's first visible cell, blanks
            // in the rest.
            let style = ui.text.patch(ui.jump_label);
            let mut buf = [0u8; 4];
            grid.put(x, y, x_right, letter.encode_utf8(&mut buf), 1, style, false);
            grid.fill(x + 1, y, x + visible as u16, style);
        } else if g == "\t" || column < left || end > right {
            // A tab, or a grapheme cut by an edge: its visible cells as
            // blanks (or indent guide / visible tab arrow when enabled).
            grid.fill(x, y, x + visible as u16, style);
            if g == "\t" && column >= left && visible > 0 {
                let show_ws = paint.render_whitespace == RenderWhitespace::All
                    || (paint.render_whitespace == RenderWhitespace::Trailing
                        && pos >= trailing_ws_start);
                if show_ws {
                    grid.put(x, y, x_right, "→", 1, style.patch(ui.whitespace), false);
                } else if in_leading_ws && column > 0 && column % tab_cols == 0 {
                    grid.put(x, y, x_right, "│", 1, style.patch(ui.indent_guide), false);
                }
            }
        } else if cells > 0 {
            if g == " " {
                let show_ws = paint.render_whitespace == RenderWhitespace::All
                    || (paint.render_whitespace == RenderWhitespace::Trailing
                        && pos >= trailing_ws_start);
                if show_ws {
                    grid.put(x, y, x_right, "·", 1, style.patch(ui.whitespace), false);
                } else if in_leading_ws && column > 0 && column % tab_cols == 0 {
                    grid.put(x, y, x_right, "│", 1, style.patch(ui.indent_guide), false);
                } else {
                    put_grapheme(grid, x, y, x_right, &g, cells, style);
                }
            } else {
                in_leading_ws = false;
                put_grapheme(grid, x, y, x_right, &g, cells, style);
            }
        }
        column = end;
        pos += g.len();
    }
    // A secondary cursor (or a selection) at the end of the line.
    if s.eol && pos == content.end && (left..right).contains(&column) {
        let m = mark(content.end);
        let yanked = in_yank(content.end);
        if m != Mark::None || yanked {
            let x = x0 + (column - left) as u16;
            grid.put(
                x,
                y,
                x_right,
                " ",
                1,
                style_at(m, false, in_occ(content.end), content.end, 1, None, yanked),
                false,
            );
        }
    }
    if pos == content.end {
        column.checked_sub(left)
    } else {
        None
    }
}

/// Characters that reorder text on screen (bidirectional embeddings,
/// overrides, isolates, marks). Zero-width, so dropping them keeps columns.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Puts one grapheme of `cells` cells (never raw control characters).
fn put_grapheme(grid: &mut Grid, x: u16, y: u16, right: u16, g: &str, cells: usize, style: Style) {
    if g.len() == 1 && (0x20..=0x7E).contains(&g.as_bytes()[0]) {
        grid.put(x, y, right, g, cells, style, false);
        return;
    }
    if g.chars().any(char::is_control) {
        // Every control grapheme other than tab (handled by the caller) is
        // one cell wide for unicode-width: draw it as one U+FFFD.
        grid.put(x, y, right, "\u{fffd}", 1, style, false);
        grid.fill(
            x.saturating_add(1),
            y,
            x.saturating_add(cells as u16).min(right),
            style,
        );
        return;
    }
    let stripped: String;
    let sym = if g.chars().any(is_bidi_control) {
        stripped = g.chars().filter(|&c| !is_bidi_control(c)).collect();
        if stripped.is_empty() {
            grid.fill(x, y, x.saturating_add(cells as u16).min(right), style);
            return;
        }
        stripped.as_str()
    } else {
        g
    };
    // Terminals may disagree on this cluster's width: the cursor is
    // placed explicitly after it, and the cells a per-char terminal
    // draws past it are repainted.
    if let Some(spill) = disputed_spill(sym, cells) {
        grid.put_disputed(x, y, right, sym, cells, style, spill);
    } else {
        grid.put(x, y, right, sym, cells, style, false);
    }
}

/// If terminals may draw cluster `g` other than `cells` wide, returns the
/// extra cells a per-char terminal may spill past `cells`: a terminal that
/// does not join clusters draws the sum of its chars' widths; one that sizes
/// a cluster by its first char draws that char's width (a regional-indicator
/// flag: 1, where `unicode-width` says 2).
fn disputed_spill(g: &str, cells: usize) -> Option<usize> {
    let mut chars = g.chars();
    let first = chars.next()?;
    chars.next()?;
    let mut buf = [0; 4];
    let first_w = grapheme_width(first.encode_utf8(&mut buf), 0, NonZeroU8::MIN);
    let per_char = per_char_width(g);
    if per_char != cells || first_w != cells {
        Some(per_char.saturating_sub(cells))
    } else {
        None
    }
}

/// The width of `g` summed per char: what a terminal that does not join
/// clusters (ZWJ sequences, some emoji) draws.
fn per_char_width(g: &str) -> usize {
    let mut buf = [0; 4];
    g.chars()
        .map(|c| grapheme_width(c.encode_utf8(&mut buf), 0, NonZeroU8::MIN))
        .sum()
}

/// A document's name for the status and separator lines.
fn document_name(editor: &Editor, doc: &Document) -> String {
    let modified = if doc.is_modified() { " [+]" } else { "" };
    format!("{}{modified}", display_name(editor, doc))
}

/// A document's name as the status line shows it: its path (relative to
/// Flash's working directory when under it, as Helix shows it), else its
/// own name (`*compilation*`), else scratch. Shared with the GUI.
pub fn display_name(editor: &Editor, doc: &Document) -> String {
    doc.path()
        .map(|p| display_path(editor, p).display().to_string())
        .or_else(|| doc.name().map(str::to_owned))
        .unwrap_or_else(|| "[scratch]".to_owned())
}

/// `path` relative to Flash's working directory when under it (and not
/// the directory itself), else `path`.
pub fn display_path<'a>(editor: &Editor, path: &'a std::path::Path) -> &'a std::path::Path {
    editor
        .working_dir()
        .and_then(|dir| path.strip_prefix(dir).ok())
        .filter(|rel| !rel.as_os_str().is_empty())
        .unwrap_or(path)
}

/// Builds the snapshot passed to a plugin-owned statusline provider.
fn build_statusline_context(
    editor: &Editor,
    view: ViewId,
    doc: &Document,
    selection: &Selection,
    (line, column): (usize, usize),
    latency_ns: Option<u64>,
    width: usize,
) -> flash_core::StatuslineContext {
    let mode = editor
        .modes()
        .info(editor.input_mode())
        .map_or_else(String::new, |m| m.name.to_owned());
    let mut pending = String::new();
    for &key in editor
        .keymap()
        .pending()
        .iter()
        .chain(editor.awaiting_keys())
    {
        if !pending.is_empty() {
            pending.push(' ');
        }
        pending.push_str(&key_name(key));
    }
    let (errors, warnings) = editor
        .view(view)
        .map(|v| editor.diagnostic_counts(v.doc()))
        .unwrap_or((0, 0));
    let message = match editor.message() {
        "" => editor
            .diagnostic_at(view)
            .map_or_else(String::new, |(severity, message)| {
                format!("{}: {}", severity.name(), first_line(message))
            }),
        message => message.to_owned(),
    };
    let language = editor.language_name(editor.view(view).map(|v| v.doc()).unwrap_or_default()).map(str::to_owned);
    flash_core::StatuslineContext {
        mode,
        pending,
        recording: editor.recording().map(|r| r.to_string()),
        count: editor.count().map(std::num::NonZeroUsize::get),
        document: display_name(editor, doc),
        modified: doc.is_modified(),
        line: line + 1,
        column: column + 1,
        cursors: selection.ranges().len(),
        latency_us: latency_ns.map(|ns| ns / 1_000),
        errors,
        warnings,
        message,
        language,
        segments: editor.segment_texts().map(str::to_owned).collect(),
        width,
        vars: editor
            .global_vars()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    }
}

/// Renders a three-zone styled statusline layout produced by a WASM/Luau plugin.
fn draw_plugin_statusline(
    grid: &mut Grid,
    row: u16,
    width: u16,
    layout: &flash_core::StatuslineLayout,
    base: Style,
) {
    let bar_style = base.patch(Style {
        fg: layout.bar_fg.map_or(flash_core::theme::Color::Reset, flash_core::ColorSpec::to_color),
        bg: layout.bar_bg.map_or(flash_core::theme::Color::Reset, flash_core::ColorSpec::to_color),
        attributes: flash_core::theme::Attributes::default(),
    });
    grid.fill(0, row, width, bar_style);

    let total_w = usize::from(width);
    let first_left_w = layout.left.first().map_or(0, |s| text_width(&s.text)).min(total_w);
    let right_w: usize = layout.right.iter().map(|s| text_width(&s.text)).sum();
    let rx_start = total_w.saturating_sub(right_w).max(first_left_w);
    // Reserve room for the center before drawing the remainder of the
    // left zone. A long document path must not hide the notification.
    let center_w: usize = layout.center.iter().map(|s| text_width(&s.text)).sum();
    let gap = if center_w == 0 { 0 } else { 2 };
    let left_end = rx_start.saturating_sub(center_w + gap).max(first_left_w);

    let mut lx = 0;
    for span in &layout.left {
        if lx >= left_end {
            break;
        }
        let remaining = left_end - lx;
        let st = span.to_style(bar_style);
        let w = text_width(&span.text);
        if w > remaining {
            let clipped = clip_display(&span.text, remaining);
            put_text(grid, lx as u16, row, remaining as u16, &clipped, 0, st);
            lx = left_end;
            break;
        }
        put_text(grid, lx as u16, row, w as u16, &span.text, 0, st);
        lx += w;
    }

    // Keep the end of the right zone visible (typically the position).
    let mut rx = total_w;
    for span in layout.right.iter().rev() {
        if rx == rx_start {
            break;
        }
        let full = text_width(&span.text);
        let w = full.min(rx - rx_start);
        rx -= w;
        let st = span.to_style(bar_style);
        put_text(grid, rx as u16, row, w as u16, &span.text, full - w, st);
    }

    let start = (lx + gap).min(rx_start);
    let mut cx = start + (rx_start - start).saturating_sub(center_w) / 2;
    for span in &layout.center {
        let remaining = rx_start - cx;
        if remaining == 0 {
            break;
        }
        let text = first_line(&span.text);
        let w = text_width(text);
        let st = span.to_style(bar_style);
        if w > remaining {
            let clipped = clip_display(text, remaining);
            put_text(grid, cx as u16, row, remaining as u16, &clipped, 0, st);
            break;
        }
        put_text(grid, cx as u16, row, w as u16, text, 0, st);
        cx += w;
    }
}

fn status_line(
    editor: &Editor,
    view: ViewId,
    doc: &Document,
    selection: &Selection,
    (line, column): (usize, usize),
    latency_ns: Option<u64>,
    width: usize,
) -> String {
    let n = selection.ranges().len();
    let cursors = if n == 1 {
        String::new()
    } else {
        format!("  {n} cursors")
    };
    // The input mode, and keys or a count typed so far.
    let mode = editor
        .modes()
        .info(editor.input_mode())
        .map_or_else(String::new, |m| m.name.to_uppercase());
    let mut pending = String::new();
    // A macro being recorded (Stage 11b-1 T6), as Helix's `[@]`.
    if let Some(register) = editor.recording() {
        pending.push_str(&format!(" [{register}]"));
    }
    if let Some(count) = editor.count() {
        pending.push_str(&format!(" {count}"));
    }
    // A key sequence, or the keys of a command waiting for its argument
    // (`f`, `r`: Stage 11b-1).
    for &key in editor
        .keymap()
        .pending()
        .iter()
        .chain(editor.awaiting_keys())
    {
        pending.push(' ');
        pending.push_str(&key_name(key));
    }
    let latency = latency_ns.map_or_else(String::new, |ns| format!("  {} µs", ns / 1_000));
    // With no other message, the diagnostic under the cursor (Stage 10).
    let message = match editor.message() {
        "" => editor
            .diagnostic_at(view)
            .map_or_else(String::new, |(severity, message)| {
                format!("{}: {}", severity.name(), first_line(message))
            }),
        message => message.to_owned(),
    };
    let sep = editor.statusline_separator().as_str();
    let sep_w = text_width(sep);
    let diag_badge = if editor.statusline_diagnostics() {
        let (errs, warns) = editor
            .view(view)
            .map(|v| editor.diagnostic_counts(v.doc()))
            .unwrap_or((0, 0));
        match (errs, warns) {
            (0, 0) => String::new(),
            (e, 0) => format!("{sep}✖ {e}"),
            (0, w) => format!("{sep}▲ {w}"),
            (e, w) => format!("{sep}✖ {e} ▲ {w}"),
        }
    } else {
        String::new()
    };
    let mut status = format!(
        "{mode}{pending}{sep}{}{cursors}{sep}{}:{}{latency}{diag_badge}",
        document_name(editor, doc),
        line + 1,
        column + 1,
    );
    // Plugins' segments (Stage 13c D4), in order while they fit beside
    // the message, which keeps its room: the rest are dropped.
    let reserved = if message.is_empty() {
        0
    } else {
        sep_w + text_width(&message)
    };
    let mut used = text_width(&status);
    for segment in editor.segment_texts() {
        let w = sep_w + text_width(segment);
        if used + w + reserved > width {
            break;
        }
        status.push_str(sep);
        status.push_str(segment);
        used += w;
    }
    status.push_str(sep);
    status.push_str(&message);
    status
}

#[derive(Clone, Copy)]
struct BorderGlyphs {
    tl: &'static str,
    tr: &'static str,
    bl: &'static str,
    br: &'static str,
    h: &'static str,
    v: &'static str,
}

fn border_chars(border: CmdlineBorder) -> Option<BorderGlyphs> {
    match border {
        CmdlineBorder::Rounded => Some(BorderGlyphs {
            tl: "╭",
            tr: "╮",
            bl: "╰",
            br: "╯",
            h: "─",
            v: "│",
        }),
        CmdlineBorder::Single => Some(BorderGlyphs {
            tl: "┌",
            tr: "┐",
            bl: "└",
            br: "┘",
            h: "─",
            v: "│",
        }),
        CmdlineBorder::Double => Some(BorderGlyphs {
            tl: "╔",
            tr: "╗",
            bl: "╚",
            br: "╝",
            h: "═",
            v: "║",
        }),
        CmdlineBorder::Heavy => Some(BorderGlyphs {
            tl: "┏",
            tr: "┓",
            bl: "┗",
            br: "┛",
            h: "━",
            v: "┃",
        }),
        CmdlineBorder::None => None,
    }
}

/// Draws [`Editor::toasts`] at the configured `toast-position`, honoring
/// `toast-icons` and `toast-border`. With default `toast-border = "auto"` and
/// plain legacy toasts (`level == None`), draws single-row pills bottom-right.
fn draw_toasts(grid: &mut Grid, editor: &Editor, (width, rows): (u16, u16), ui: &UiStyles) {
    if width == 0 || rows == 0 {
        return;
    }
    let pos = editor.toast_position();
    let icons = editor.toast_icons();
    let box_chars = match editor.toast_border() {
        ToastBorder::Auto | ToastBorder::None => None,
        ToastBorder::Rounded => border_chars(CmdlineBorder::Rounded),
        ToastBorder::Single => border_chars(CmdlineBorder::Single),
        ToastBorder::Double => border_chars(CmdlineBorder::Double),
        ToastBorder::Heavy => border_chars(CmdlineBorder::Heavy),
    };
    let card_h: u16 = if box_chars.is_some() && rows >= 3 && width >= 6 {
        3
    } else {
        1
    };
    let mut cursor_y: u16 = match pos {
        ToastPosition::BottomRight | ToastPosition::BottomLeft => rows,
        ToastPosition::TopRight | ToastPosition::TopLeft | ToastPosition::TopCenter => 0,
    };

    for t in editor.toasts().iter().rev() {
        let y_top = match pos {
            ToastPosition::BottomRight | ToastPosition::BottomLeft => {
                let Some(next) = cursor_y.checked_sub(card_h) else {
                    break;
                };
                cursor_y = next;
                next
            }
            ToastPosition::TopRight | ToastPosition::TopLeft | ToastPosition::TopCenter => {
                if cursor_y.saturating_add(card_h) > rows {
                    break;
                }
                let y = cursor_y;
                cursor_y = cursor_y.saturating_add(card_h);
                y
            }
        };
        let show_icon = match icons {
            ToastIcons::On => true,
            ToastIcons::Off => false,
            ToastIcons::Auto => t.level.is_some() || t.title.is_some(),
        };
        let icon_prefix = if show_icon {
            let lvl = t.level.unwrap_or(flash_core::ToastLevel::Info);
            format!("{} ", lvl.icon())
        } else {
            String::new()
        };
        let title_prefix = match &t.title {
            Some(title) if !title.is_empty() => format!("{title}: "),
            _ => String::new(),
        };
        let body = format!(" {icon_prefix}{title_prefix}{} ", t.text);
        let style = editor.scope_style(t.scope);

        if card_h == 3
            && let Some(BorderGlyphs {
                tl,
                tr,
                bl,
                br,
                h: hz,
                v: vt,
            }) = box_chars
        {
            let inner = text_width(&body).min(usize::from(width.saturating_sub(2))) as u16;
            if inner == 0 {
                continue;
            }
            let total_w = inner + 2;
            let x = match pos {
                ToastPosition::BottomRight | ToastPosition::TopRight => width - total_w,
                ToastPosition::BottomLeft | ToastPosition::TopLeft => 0,
                ToastPosition::TopCenter => (width - total_w) / 2,
            };
            let right = x + total_w;
            let bstyle = ui.toast_border.patch(Style {
                fg: style.fg,
                bg: style.bg,
                attributes: flash_core::theme::Attributes::NONE,
            });
            grid.put(x, y_top, right, tl, 1, bstyle, false);
            for bx in x + 1..right - 1 {
                grid.put(bx, y_top, right, hz, 1, bstyle, false);
            }
            grid.put(right - 1, y_top, right, tr, 1, bstyle, false);

            let mid = y_top + 1;
            grid.put(x, mid, right, vt, 1, bstyle, false);
            grid.fill(x + 1, mid, right - 1, style);
            put_text(grid, x + 1, mid, inner, &body, 0, style);
            grid.put(right - 1, mid, right, vt, 1, bstyle, false);

            let bot = y_top + 2;
            grid.put(x, bot, right, bl, 1, bstyle, false);
            for bx in x + 1..right - 1 {
                grid.put(bx, bot, right, hz, 1, bstyle, false);
            }
            grid.put(right - 1, bot, right, br, 1, bstyle, false);
        } else {
            let cells = text_width(&body).min(usize::from(width)) as u16;
            if cells == 0 {
                continue;
            }
            let x = match pos {
                ToastPosition::BottomRight | ToastPosition::TopRight => width - cells,
                ToastPosition::BottomLeft | ToastPosition::TopLeft => 0,
                ToastPosition::TopCenter => (width - cells) / 2,
            };
            grid.fill(x, y_top, x + cells, style);
            put_text(grid, x, y_top, cells, &body, 0, style);
        }
    }
}

/// Bold, patched over a style.
const BOLD: Style = Style {
    fg: flash_core::theme::Color::Reset,
    bg: flash_core::theme::Color::Reset,
    attributes: flash_core::theme::Attributes::BOLD,
};

/// Blank cells between the prompt's input (and its cursor) and a
/// message drawn after it.
const PROMPT_GAP: usize = 2;

/// Most rows and text columns the popup takes.
const POPUP_ROWS: usize = 10;
const POPUP_COLUMNS: usize = 80;

/// Draws [`Editor::popup`] (hover text, or the completion list with its
/// selected item kept in view) in a box of `ui.popup` cells with a rounded
/// `ui.popup.border` border, inside the `width` × `rows` text area: below
/// the cursor's row if it fits there, else on the side with more room;
/// left-aligned with the cursor, moved left to stay on screen. Without
/// room for a border and one line (three rows on neither side, or fewer
/// than five columns), the box is drawn without one. O(popup lines).
fn draw_popup(
    grid: &mut Grid,
    editor: &Editor,
    (cx, cy): (u16, u16),
    (width, rows): (u16, u16),
    ui: &UiStyles,
) {
    let Some(popup) = editor.popup() else {
        return;
    };
    if let Some((items, selected)) = popup.completion_items() {
        draw_completion_popup(grid, editor, items, selected, (cx, cy), (width, rows), ui);
        return;
    }
    let lines = popup.lines();
    if lines.is_empty() || width < 3 || cy >= rows {
        return;
    }
    let below = usize::from(rows - cy - 1);
    let above = usize::from(cy);
    let popup_box = border_chars(editor.popup_border());
    let bordered = popup_box.is_some() && width >= 5 && below.max(above) >= 3;
    // Rows and columns the frame takes: the border, and a space each side.
    let (frame_rows, pad) = if bordered { (2, 2) } else { (0, 1) };
    let want = lines.len().min(POPUP_ROWS) + frame_rows;
    let (top, height) = if below >= want || below >= above {
        (cy + 1, want.min(below))
    } else {
        let height = want.min(above);
        (cy - height as u16, height)
    };
    if height <= frame_rows {
        return;
    }
    let shown = height - frame_rows;
    let inner = lines
        .iter()
        .map(|l| text_width(l))
        .max()
        .unwrap_or(0)
        .clamp(1, POPUP_COLUMNS);
    let w = (inner + 2 * pad).min(usize::from(width)) as u16;
    let x = cx.min(width - w);
    let right = x + w;
    let selected = popup.selected();
    let first = selected.map_or(0, |s| s.saturating_sub(shown - 1));
    let body = if bordered { top + 1 } else { top };
    for (i, line) in lines.iter().skip(first).take(shown).enumerate() {
        let y = body + i as u16;
        let style = if selected == Some(first + i) {
            ui.popup_selected
        } else {
            ui.popup
        };
        let (left, end) = if bordered {
            (x + 1, right - 1)
        } else {
            (x, right)
        };
        grid.fill(left, y, end, style);
        put_text(grid, x + pad as u16, y, w - 2 * pad as u16, line, 0, style);
        if bordered && let Some(b) = popup_box {
            grid.put(x, y, right, b.v, 1, ui.popup_border, false);
            grid.put(right - 1, y, right, b.v, 1, ui.popup_border, false);
        }
    }
    if bordered && let Some(b) = popup_box {
        let bottom = top + height as u16 - 1;
        for (y, (l, r)) in [(top, (b.tl, b.tr)), (bottom, (b.bl, b.br))] {
            grid.put(x, y, right, l, 1, ui.popup_border, false);
            for bx in x + 1..right - 1 {
                grid.put(bx, y, right, b.h, 1, ui.popup_border, false);
            }
            grid.put(right - 1, y, right, r, 1, ui.popup_border, false);
        }
    }
}

/// The secondary hint shown beside a completion item's kind (e.g., an
/// auto-import path or type signature).
fn completion_info(item: &CompletionItem) -> Option<&str> {
    item.label_detail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.label_description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            item.detail
                .as_deref()
                .and_then(|d| d.lines().next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

/// Draws a Helix-style completion popup with aligned columns:
/// `<label>  <kind>  <detail/import>` when kind or detail metadata is present,
/// falling back to a compact `<label>` box when items carry only labels.
fn draw_completion_popup(
    grid: &mut Grid,
    editor: &Editor,
    items: &[CompletionItem],
    selected: usize,
    (cx, cy): (u16, u16),
    (width, rows): (u16, u16),
    ui: &UiStyles,
) {
    if items.is_empty() || width < 3 || cy >= rows {
        return;
    }
    let below = usize::from(rows - cy - 1);
    let above = usize::from(cy);
    let popup_box = border_chars(editor.popup_border());
    let bordered = popup_box.is_some() && width >= 5 && below.max(above) >= 3;
    let (frame_rows, pad) = if bordered { (2, 2) } else { (0, 1) };
    let want = items.len().min(POPUP_ROWS) + frame_rows;
    let (top, height) = if below >= want || below >= above {
        (cy + 1, want.min(below))
    } else {
        let height = want.min(above);
        (cy - height as u16, height)
    };
    if height <= frame_rows {
        return;
    }
    let shown = height - frame_rows;
    let first = selected.saturating_sub(shown - 1);
    let visible = &items[first..(first + shown).min(items.len())];

    let max_inner = POPUP_COLUMNS.min(usize::from(width).saturating_sub(2 * pad));
    if max_inner == 0 {
        return;
    }
    let raw_label_w = visible
        .iter()
        .map(|it| text_width(&it.label))
        .max()
        .unwrap_or(1)
        .max(1);
    let raw_kind_w = visible
        .iter()
        .filter_map(|it| it.kind.map(completion_kind_name))
        .map(text_width)
        .max()
        .unwrap_or(0);
    let raw_info_w = visible
        .iter()
        .filter_map(completion_info)
        .map(text_width)
        .max()
        .unwrap_or(0);

    // Budget columns within `max_inner`: label first, then kind, then info.
    let (label_w, kind_w, info_w) = if raw_kind_w == 0 && raw_info_w == 0 {
        (raw_label_w.min(max_inner), 0, 0)
    } else {
        let kind_w = if raw_kind_w > 0 && max_inner >= raw_kind_w + 4 {
            raw_kind_w
        } else {
            0
        };
        let label_cap = if kind_w > 0 {
            max_inner.saturating_sub(kind_w + 2).clamp(1, 40)
        } else {
            max_inner.clamp(1, 44)
        };
        let label_w = raw_label_w.min(label_cap);
        let used = label_w + if kind_w > 0 { 2 + kind_w } else { 0 };
        let rem = max_inner.saturating_sub(used);
        let info_w = if raw_info_w > 0 && rem >= 6 {
            raw_info_w.min(rem - 2).min(36)
        } else {
            0
        };
        (label_w, kind_w, info_w)
    };

    let inner = (label_w
        + if kind_w > 0 { 2 + kind_w } else { 0 }
        + if info_w > 0 { 2 + info_w } else { 0 })
    .clamp(1, max_inner);
    let w = (inner + 2 * pad).min(usize::from(width)) as u16;
    let x = cx.min(width - w);
    let right = x + w;
    let body = if bordered { top + 1 } else { top };
    let content_x = x + pad as u16;
    let theme = editor.theme();

    for (i, item) in visible.iter().enumerate() {
        let y = body + i as u16;
        let is_selected = selected == first + i;
        let row_style = if is_selected {
            ui.popup_selected
        } else {
            ui.popup
        };
        let (left, end) = if bordered {
            (x + 1, right - 1)
        } else {
            (x, right)
        };
        grid.fill(left, y, end, row_style);

        // Column 1: label
        put_text(grid, content_x, y, label_w as u16, &item.label, 0, row_style);

        // Column 2: Helix-style completion kind, color-coded from syntax theme
        let mut cursor_x = content_x + label_w as u16;
        if kind_w > 0 {
            cursor_x += 2;
            if let Some(k) = item.kind {
                let kind_style = if is_selected {
                    row_style
                } else {
                    let fg_only = theme
                        .get(completion_kind_scope(k))
                        .map(|s| Style {
                            fg: s.fg,
                            bg: Color::Reset,
                            attributes: Attributes::NONE,
                        })
                        .unwrap_or_default();
                    row_style.patch(fg_only)
                };
                put_text(
                    grid,
                    cursor_x,
                    y,
                    kind_w as u16,
                    completion_kind_name(k),
                    0,
                    kind_style,
                );
            }
            cursor_x += kind_w as u16;
        }

        // Column 3: dimmed detail / auto-import path
        if info_w > 0 {
            cursor_x += 2;
            if let Some(info) = completion_info(item) {
                let info_style = row_style.patch(Style {
                    attributes: Attributes::DIM,
                    ..Style::default()
                });
                put_text(grid, cursor_x, y, info_w as u16, info, 0, info_style);
            }
        }

        if bordered && let Some(b) = popup_box {
            grid.put(x, y, right, b.v, 1, ui.popup_border, false);
            grid.put(right - 1, y, right, b.v, 1, ui.popup_border, false);
        }
    }
    if bordered && let Some(b) = popup_box {
        let bottom = top + height as u16 - 1;
        for (y, (l, r)) in [(top, (b.tl, b.tr)), (bottom, (b.bl, b.br))] {
            grid.put(x, y, right, l, 1, ui.popup_border, false);
            for bx in x + 1..right - 1 {
                grid.put(bx, y, right, b.h, 1, ui.popup_border, false);
            }
            grid.put(right - 1, y, right, r, 1, ui.popup_border, false);
        }
    }
}

/// A message's first line: a multi-line diagnostic shows its headline on
/// the one-row status line.
fn first_line(message: &str) -> &str {
    message.lines().next().unwrap_or("")
}

/// The prompt's text and the display column of its cursor.
fn prompt_line(prompt: &Prompt) -> (String, usize) {
    let before = format!("{}{}", prompt.label(), &prompt.input()[..prompt.cursor()]);
    (
        format!("{}{}", prompt.label(), prompt.input()),
        text_width(&before),
    )
}

/// Puts `s` (without its first `skip` cells) at `(x, y)`, at most `width`
/// cells, by grapheme cluster: control characters as U+FFFD, bidi
/// controls dropped, disputed clusters marked as the text area's are.
fn put_text(grid: &mut Grid, x: u16, y: u16, width: u16, s: &str, skip: usize, style: Style) {
    let right = x + width;
    let mut column = 0usize;
    for g in s.graphemes(true) {
        let cells = text_cells(g);
        let end = column + cells;
        if end > skip + usize::from(width) {
            break;
        }
        if column >= skip && cells > 0 {
            let cx = x + (column - skip) as u16;
            put_grapheme(grid, cx, y, right, g, cells, style);
        }
        column = end;
    }
}

/// The cells grapheme `g` takes in status and prompt text: as in the text
/// area, a control grapheme one cell (drawn as U+FFFD).
fn text_cells(g: &str) -> usize {
    if g.chars().any(char::is_control) {
        1
    } else {
        grapheme_width(g, 0, NonZeroU8::MIN)
    }
}

/// Display width of `s` by grapheme cluster, as [`put_text`] draws it.
fn text_width(s: &str) -> usize {
    s.graphemes(true).map(text_cells).sum()
}

#[cfg(test)]
mod tests;
