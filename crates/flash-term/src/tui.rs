//! Writing a grid through ratatui ([`Strategy::Ratatui`]): the composed
//! [`Grid`] is copied into a ratatui [`Buffer`], diffed against the
//! previous frame's with [`Buffer::diff_iter`], and written by ratatui's
//! [`CrosstermBackend`], as ratatui's own `Terminal::flush` does. Selected
//! with `FLASH_RENDER=ratatui`, to compare with Flash's emitter
//! ([`crate::emit`]) on the same frames.
//!
//! What is kept from Flash's path: the drawing (views, separators,
//! popups, picker, command line compose into the same grid), the
//! synchronized-update wrapping, and the cursor's shape and place. Widths
//! are Flash's: a grapheme covering more than one cell carries ratatui's
//! [`CellDiffOption::ForcedWidth`] and the cells it covers are skipped, so
//! ratatui never measures a cluster differently from the layout.
//!
//! What ratatui does not do that [`crate::emit`] does: join runs across a
//! few unchanged cells, erase to the end of a line, write SGR in one
//! sequence with only what changed. Clusters terminals disagree on
//! ([`crate::grid::Cell::resync`]) are handled here around ratatui, as
//! the emitter handles them: drawn on their own after blanking their
//! cells, with the cells they may overdraw repainted after them.
//!
//! [`Strategy::Ratatui`]: crate::emit::Strategy::Ratatui

use std::num::NonZeroU16;

use flash_core::theme::{Attributes, Color, Style};
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::buffer::{Buffer, Cell, CellDiffOption};
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::queue;
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color as RColor, Modifier};

use crate::emit::{CursorState, Shape, Stats};
use crate::grid::{self, Grid};

/// ratatui's double buffer and backend, and what the terminal shows.
#[derive(Debug)]
pub struct TuiEmitter {
    /// The frame the terminal shows, and the one being written.
    prev: Buffer,
    next: Buffer,
    /// `prev` is what the terminal shows.
    valid: bool,
    /// The cursor as last shown (`None`: hidden or unknown).
    cursor: Option<CursorState>,
    /// The shape last set.
    shape: Option<Shape>,
}

impl Default for TuiEmitter {
    fn default() -> Self {
        TuiEmitter {
            prev: Buffer::empty(Rect::ZERO),
            next: Buffer::empty(Rect::ZERO),
            valid: false,
            cursor: None,
            shape: None,
        }
    }
}

impl TuiEmitter {
    /// Forgets the terminal's state: the next frame clears the screen and
    /// writes everything.
    pub fn reset(&mut self) {
        self.valid = false;
        self.cursor = None;
        self.shape = None;
    }

    /// Appends to `out` what brings the terminal from the last frame to
    /// `grid`, then shows the cursor at `cursor` (or hides it).
    pub fn frame(&mut self, out: &mut Vec<u8>, grid: &Grid, cursor: Option<CursorState>) -> Stats {
        let start = out.len();
        // A backend is only its writer: one per frame, over `out`.
        let mut backend = CrosstermBackend::new(&mut *out);
        let cells = self
            .write(&mut backend, grid, cursor)
            .expect("writing to a Vec does not fail");
        Stats {
            bytes: out.len() - start,
            cells,
        }
    }

    fn write(
        &mut self,
        backend: &mut CrosstermBackend<&mut Vec<u8>>,
        grid: &Grid,
        cursor: Option<CursorState>,
    ) -> std::io::Result<usize> {
        let area = Rect::new(0, 0, grid.width(), grid.height());
        if self.next.area != area {
            self.next.resize(area);
        }
        copy(grid, &mut self.next);
        let mut cleared = false;
        if !self.valid || self.prev.area != area {
            // As `Terminal::resize`: clear the screen and diff against an
            // empty buffer (the blank cells a clear leaves are not
            // written).
            self.prev.resize(area);
            self.prev.reset();
            cleared = true;
        }
        let mut diff = self.prev.diff_iter(&self.next).peekable();
        let changed = cleared || diff.peek().is_some();
        let mut cells = 0;
        if changed {
            queue!(backend, BeginSynchronizedUpdate)?;
            backend.hide_cursor()?;
            if cleared {
                backend.clear()?;
            }
            // ratatui draws runs as given; a cluster terminals disagree
            // on (`resync`) is drawn on its own, as Flash's emitter does:
            // its cells blanked first (a terminal drawing it narrower
            // leaves nothing stale beside it), then it, then the cells a
            // terminal drawing it per char overdraws. Each `draw` starts
            // with a cursor move, so the column after it is not assumed.
            loop {
                let run = std::iter::from_fn(|| diff.next_if(|&(x, y, _)| !grid.cell(x, y).resync));
                backend.draw(run.inspect(|_| cells += 1))?;
                let Some((x, y, cell)) = diff.next() else {
                    break;
                };
                cells += 1;
                let row = grid.row(y);
                let at = usize::from(x);
                let width = grid::cells_at(row, at);
                let mut blank = Cell::EMPTY;
                blank.fg = cell.fg;
                blank.bg = cell.bg;
                blank.modifier = cell.modifier;
                backend.draw((x..x + width as u16).map(|x| (x, y, &blank)))?;
                backend.draw(std::iter::once((x, y, cell)))?;
                let reach = (at + width + usize::from(row[at].spill)).min(row.len());
                let base = usize::from(y) * row.len();
                let spill = (at + width..reach)
                    .filter(|&i| !row[i].is_continuation())
                    .map(|i| (i as u16, y, &self.next.content[base + i]));
                backend.draw(spill)?;
            }
        } else {
            drop(diff);
        }
        // The cursor: hidden for the update, so placed and shown again;
        // else moved only if it moved.
        match cursor {
            Some(c) => {
                if changed || self.cursor.map(|o| (o.x, o.y)) != Some((c.x, c.y)) {
                    backend.set_cursor_position(Position::new(c.x, c.y))?;
                }
                if self.shape != Some(c.shape) {
                    let style = match c.shape {
                        Shape::Block => SetCursorStyle::SteadyBlock,
                        Shape::Bar => SetCursorStyle::SteadyBar,
                        Shape::Underline => SetCursorStyle::SteadyUnderScore,
                    };
                    queue!(backend, style)?;
                    self.shape = Some(c.shape);
                }
                if changed || self.cursor.is_none() {
                    backend.show_cursor()?;
                }
            }
            None => {
                if !changed && self.cursor.is_some() {
                    backend.hide_cursor()?;
                }
            }
        }
        if changed {
            queue!(backend, EndSynchronizedUpdate)?;
        }
        self.cursor = cursor;
        std::mem::swap(&mut self.prev, &mut self.next);
        self.valid = true;
        Ok(cells)
    }
}

/// Copies `grid` into `buf` (of the same size): every cell's grapheme and
/// style, with Flash's widths.
fn copy(grid: &Grid, buf: &mut Buffer) {
    let width = usize::from(grid.width());
    if width == 0 {
        return;
    }
    for (y, out) in buf.content.chunks_exact_mut(width).enumerate() {
        let row = grid.row(y as u16);
        for (x, (from, to)) in row.iter().zip(out.iter_mut()).enumerate() {
            if from.is_continuation() {
                to.reset();
                to.set_diff_option(CellDiffOption::Skip);
                continue;
            }
            set_style(to, from.style);
            to.set_symbol(&from.symbol);
            // ASCII is one cell to everyone; anything else carries the
            // width the layout gave it.
            let option = if from.symbol.len() == 1 {
                CellDiffOption::None
            } else {
                let cells = grid::cells_at(row, x);
                CellDiffOption::ForcedWidth(
                    NonZeroU16::new(cells as u16).unwrap_or(NonZeroU16::MIN),
                )
            };
            to.set_diff_option(option);
        }
    }
}

fn set_style(cell: &mut Cell, style: Style) {
    cell.fg = color(style.fg);
    cell.bg = color(style.bg);
    cell.modifier = modifier(style.attributes);
}

fn color(c: Color) -> RColor {
    const ANSI: [RColor; 16] = [
        RColor::Black,
        RColor::Red,
        RColor::Green,
        RColor::Yellow,
        RColor::Blue,
        RColor::Magenta,
        RColor::Cyan,
        RColor::Gray,
        RColor::DarkGray,
        RColor::LightRed,
        RColor::LightGreen,
        RColor::LightYellow,
        RColor::LightBlue,
        RColor::LightMagenta,
        RColor::LightCyan,
        RColor::White,
    ];
    match c {
        Color::Reset => RColor::Reset,
        Color::Ansi(i) => ANSI[usize::from(i % 16)],
        Color::Indexed(i) => RColor::Indexed(i),
        Color::Rgb(r, g, b) => RColor::Rgb(r, g, b),
    }
}

fn modifier(a: Attributes) -> Modifier {
    const MAP: [(Attributes, Modifier); 6] = [
        (Attributes::BOLD, Modifier::BOLD),
        (Attributes::DIM, Modifier::DIM),
        (Attributes::ITALIC, Modifier::ITALIC),
        (Attributes::UNDERLINE, Modifier::UNDERLINED),
        (Attributes::REVERSE, Modifier::REVERSED),
        (Attributes::STRIKE, Modifier::CROSSED_OUT),
    ];
    let mut m = Modifier::empty();
    if a.is_empty() {
        return m;
    }
    for (from, to) in MAP {
        if a.contains(from) {
            m |= to;
        }
    }
    m
}
