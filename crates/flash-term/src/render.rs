//! Frames: the views on screen with their selections, the separators
//! between split views, the status line or prompt, and the cursor.
//!
//! Each frame is composed into a [`Grid`] of cells and compared with the
//! grid the terminal shows; only what changed is written ([`crate::emit`]).
//! Styles come from the theme ([`flash_core::theme`]).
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

mod borders;
mod cells;
mod cmdline;
mod gutter;
mod highlight;
mod panels;
mod picker;
mod popup;
mod span;
mod status;
mod toasts;
mod view;

use std::io;
use std::io::Write;

use cells::{BOLD, put_text, text_width};
use flash_core::{CursorShape, Editor, Rect, Row};
use highlight::{Highlights, WordHighlights};
use panels::draw_panels;
use popup::draw_popup;
use span::Decoration;
use status::{Bottom, document_name, draw_bottom};
use toasts::draw_toasts;
use view::draw_pane;

use crate::emit::{CursorState, Emitter, Shape, Stats, Strategy};
use crate::grid::Grid;

pub use picker::preview_title;
pub use status::{display_name, display_path};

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
    /// Whether the frontend draws the blocks' frames ([`Grid::blocks`]):
    /// their headers then have no background in the cells.
    frames: bool,
}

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

    /// The frontend draws the frames of [`Grid::blocks`], headers included
    /// (default: no, the cells have the headers' background).
    pub fn set_frames(&mut self, frames: bool) {
        self.scratch.frames = frames;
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
    let picker_frame = editor.picker().and_then(|p| {
        let frame = editor.picker_frame_for_grid(width, height)?;
        Some((frame, picker::full_preview(p, &frame).is_some()))
    });
    let query_cursor = |(x, y)| CursorState {
        x,
        y,
        shape: shape(editor.cursor_shape(focus)),
    };
    // A full preview paints every cell. Don't compose hidden panes,
    // popups or plugin status lines while navigating its results.
    if let Some((frame, true)) = picker_frame {
        return picker::draw_picker(grid, editor, frame, &ui).map(query_cursor);
    }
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
    // Docks beside the tiles, then floats over them.
    if let Some(at) = draw_panels(grid, scratch, editor, use_layout, &ui, height) {
        cursor = Some(at);
    }
    // The rows under the views: the status line, and the echo area
    // under it while `echo-area` is on.
    let text_rows = height.saturating_sub(editor.bottom_rows());
    // The popup over the text, near the focused view's cursor.
    if let Some(at) = cursor {
        draw_popup(grid, editor, at, (width, text_rows), &ui);
    }
    if !skip_toasts {
        // Toasts above the status line, newest lowest.
        draw_toasts(grid, editor, (width, text_rows), &ui);
    }
    let bottom = Bottom {
        cursor,
        size: (width, height),
        latency_ns,
        use_layout,
    };
    // The picker: a box over the views, or minibuffer rows at the bottom
    // with the status line above them; the cursor on its query.
    if let Some((frame, _)) = picker_frame {
        let top = frame.minibuffer.then_some(frame.y);
        draw_bottom(grid, editor, &bottom, &ui, None, top);
        return picker::draw_picker(grid, editor, frame, &ui).map(query_cursor);
    }
    // The command line: its suggestions in a menu over the views, or as
    // minibuffer rows under the prompt; the prompt on the bottom row, or
    // the minibuffer's first. The plugin's appearance is asked once a
    // frame.
    let appearance = editor.prompt().and_then(|p| editor.cmdline_appearance(p));
    let mut top = None;
    if editor.prompt().is_some() {
        if appearance.as_ref().is_some_and(|a| a.minibuffer()) {
            let rows = cmdline::minibuffer_rows(editor, appearance.as_ref(), height);
            top = (rows > 0).then(|| height - 1 - rows);
        } else {
            cmdline::draw_menu(grid, editor, appearance.as_ref(), (width, text_rows), &ui);
        }
    }
    let at = draw_bottom(grid, editor, &bottom, &ui, appearance.as_ref(), top);
    if let Some(top) = top {
        cmdline::draw_minibuffer_rows(grid, editor, (width, top + 1, height), &ui);
    }
    at
}

#[cfg(test)]
mod tests;
