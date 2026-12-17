//! A screen of cells: what a frame should show, built by composing views,
//! separators, and the status or prompt line, then compared with the
//! previous frame's grid to write only what changed ([`crate::emit`]).

use compact_str::CompactString;
use flash_core::theme::{Color, Style};

/// One cell: the grapheme drawn there and its style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// The grapheme drawn starting here, or `""` for the cell a wide
    /// grapheme to its left also covers.
    pub symbol: CompactString,
    pub style: Style,
    /// Terminals disagree on this grapheme's width (a cluster whose
    /// per-character widths differ from its cluster width): the cursor is
    /// placed explicitly after drawing it.
    pub resync: bool,
    /// How many cells past its own a terminal that draws this grapheme per
    /// char may cover (0 unless `resync`): a frame that writes it repaints
    /// that many cells after it.
    pub spill: u8,
}

impl Cell {
    /// A space in `style`.
    pub fn blank(style: Style) -> Cell {
        Cell {
            symbol: CompactString::const_new(" "),
            style,
            resync: false,
            spill: 0,
        }
    }

    /// Whether this cell is covered by the wide grapheme to its left.
    pub fn is_continuation(&self) -> bool {
        self.symbol.is_empty()
    }
}

/// A `width` × `height` screen of cells, row-major.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grid {
    width: u16,
    height: u16,
    cells: Vec<Cell>,
    /// The framed blocks of lines on screen, for a frontend that draws
    /// frames itself; the terminal has their headers' background in the
    /// cells.
    pub blocks: Vec<Block>,
}

/// The part of a framed block of lines that a view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    /// Its cells, the gutter included.
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    /// The header line's rows at its top: 0 when scrolled off.
    pub header: u16,
    /// Whether its last line shows (else it goes on below).
    pub ends: bool,
    /// Whether the view has a row above it, and one below, for a frame to
    /// reach into.
    pub above: bool,
    pub below: bool,
    /// The header's style.
    pub style: Style,
}

impl Grid {
    pub fn new(width: u16, height: u16) -> Grid {
        let mut g = Grid::default();
        g.reset(width, height, Style::default());
        g
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    /// Resizes to `width` × `height` and fills with blanks in `style`,
    /// keeping the allocation.
    pub fn reset(&mut self, width: u16, height: u16, style: Style) {
        self.width = width;
        self.height = height;
        self.blocks.clear();
        let n = usize::from(width) * usize::from(height);
        if self.cells.len() == n {
            self.cells.fill(Cell::blank(style));
        } else {
            self.cells.clear();
            self.cells.resize(n, Cell::blank(style));
        }
    }

    pub fn cell(&self, x: u16, y: u16) -> &Cell {
        &self.cells[usize::from(y) * usize::from(self.width) + usize::from(x)]
    }

    /// Row `y`'s cells.
    pub fn row(&self, y: u16) -> &[Cell] {
        let w = usize::from(self.width);
        let start = usize::from(y) * w;
        &self.cells[start..start + w]
    }

    #[inline]
    fn index(&self, x: u16, y: u16) -> usize {
        usize::from(y) * usize::from(self.width) + usize::from(x)
    }

    /// Draws `symbol` (`width` cells wide, 1 or more) at `(x, y)`, clipped to
    /// `right` (exclusive) and the grid: a grapheme that does not fit is
    /// drawn as blanks in its style. Repairs any wide grapheme it cuts in
    /// half. Width 0 draws nothing.
    #[expect(
        clippy::too_many_arguments,
        reason = "a cell is its place, its symbol and its style"
    )]
    pub fn put(
        &mut self,
        x: u16,
        y: u16,
        right: u16,
        symbol: &str,
        width: usize,
        style: Style,
        resync: bool,
    ) {
        let right = right.min(self.width);
        if width == 0 || x >= right || y >= self.height {
            return;
        }
        let end = usize::from(x) + width;
        if end > usize::from(right) {
            for cx in x..right {
                self.set(cx, y, Cell::blank(style));
            }
            return;
        }
        self.set(
            x,
            y,
            Cell {
                symbol: CompactString::new(symbol),
                style,
                resync,
                spill: 0,
            },
        );
        for cx in (usize::from(x) + 1)..end {
            self.set(
                cx as u16,
                y,
                Cell {
                    symbol: CompactString::const_new(""),
                    style,
                    resync: false,
                    spill: 0,
                },
            );
        }
    }

    /// Draws `symbol` as [`put`](Self::put) does, as a grapheme terminals
    /// disagree on: one that draws it per char may cover `spill` more
    /// cells than `width`. If those would cross the grid's right edge (a
    /// terminal would wrap there, and at the bottom right scroll), or
    /// `spill` exceeds what a cell records (255), U+FFFD is drawn instead,
    /// padded with blanks to `width`.
    #[expect(
        clippy::too_many_arguments,
        reason = "a cell is its place, its symbol and its style"
    )]
    pub fn put_disputed(
        &mut self,
        x: u16,
        y: u16,
        right: u16,
        symbol: &str,
        width: usize,
        style: Style,
        spill: usize,
    ) {
        let right = right.min(self.width);
        if width == 0 || x >= right || y >= self.height {
            return;
        }
        if usize::from(x) + width > usize::from(right) {
            self.fill(x, y, right, style);
            return;
        }
        // Judged by the full width: a spill a cell cannot record, or that
        // would cross the right edge, falls back to U+FFFD.
        let fits = usize::from(x)
            .checked_add(width)
            .and_then(|end| end.checked_add(spill))
            .is_some_and(|end| end <= usize::from(self.width));
        let Some(spill) = u8::try_from(spill).ok().filter(|_| fits) else {
            self.put(x, y, right, "\u{fffd}", 1, style, false);
            let end = (usize::from(x) + width).min(usize::from(u16::MAX)) as u16;
            self.fill(x.saturating_add(1), y, end.min(right), style);
            return;
        };
        self.put(x, y, right, symbol, width, style, true);
        let right = right.min(self.width);
        if x < right && y < self.height && usize::from(x) + width <= usize::from(right) {
            let i = self.index(x, y);
            self.cells[i].spill = spill;
        }
    }

    /// Sets one cell, blanking the rest of any wide grapheme it overwrites
    /// part of, however many cells that grapheme covers (an Indic conjunct
    /// can be three or more).
    #[inline]
    fn set(&mut self, x: u16, y: u16, cell: Cell) {
        let i = self.index(x, y);
        let row_start = self.index(0, y);
        let row_end = row_start + usize::from(self.width);
        // Fast path: overwriting a normal 1-cell glyph with no wide grapheme
        // spanning across `i` (the common case for source code).
        if !self.cells[i].is_continuation()
            && (i + 1 >= row_end || !self.cells[i + 1].is_continuation())
        {
            self.cells[i] = cell;
            return;
        }
        // The first cell of the grapheme this cell is part of.
        let mut head = i;
        while head > row_start && self.cells[head].is_continuation() {
            head -= 1;
        }
        // Blank it and its continuation cells (this one is written below).
        if head < i || (i + 1 < row_end && self.cells[i + 1].is_continuation()) {
            let mut j = head;
            loop {
                let style = self.cells[j].style;
                self.cells[j] = Cell::blank(style);
                j += 1;
                if j >= row_end || !self.cells[j].is_continuation() {
                    break;
                }
            }
        }
        self.cells[i] = cell;
    }

    /// Patches the style of `x..right` of row `y` with `over` (its colors
    /// where it sets them), keeping the symbols.
    pub fn patch(&mut self, x: u16, y: u16, right: u16, over: Style) {
        if y >= self.height {
            return;
        }
        for cx in x..right.min(self.width) {
            let i = usize::from(y) * usize::from(self.width) + usize::from(cx);
            if let Some(cell) = self.cells.get_mut(i) {
                cell.style = cell.style.patch(over);
            }
        }
    }

    /// Sets the background of `x..right` of row `y` to `bg` where a cell
    /// has none of its own, or the page's, `page` (a line's highlight under
    /// the selection and the syntax colors).
    pub fn underlay(&mut self, x: u16, y: u16, right: u16, bg: Color, page: Color) {
        if y >= self.height {
            return;
        }
        for cx in x..right.min(self.width) {
            let i = usize::from(y) * usize::from(self.width) + usize::from(cx);
            if let Some(cell) = self.cells.get_mut(i)
                && (cell.style.bg == Color::Reset || cell.style.bg == page)
            {
                cell.style.bg = bg;
            }
        }
    }

    /// Fills `x..right` of row `y` with blanks in `style`.
    pub fn fill(&mut self, x: u16, y: u16, right: u16, style: Style) {
        if y >= self.height {
            return;
        }
        for cx in x..right.min(self.width) {
            self.set(cx, y, Cell::blank(style));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(g: &Grid, y: u16) -> String {
        g.row(y).iter().map(|c| c.symbol.as_str()).collect()
    }

    /// A disputed grapheme three cells wide is blanked over all three
    /// before it is drawn (the emitter counted two).
    #[test]
    fn a_disputed_three_cell_grapheme_is_blanked_whole() {
        let mut g = Grid::new(5, 1);
        g.put(0, 0, 5, "W", 3, Style::default(), true);
        g.put(3, 0, 5, "x", 1, Style::default(), false);
        let mut out = Vec::new();
        crate::emit::Emitter::default().frame(
            &mut out,
            None,
            &g,
            None,
            crate::emit::Strategy::Full,
        );
        let out = String::from_utf8_lossy(&out);
        assert!(out.contains("   \x1b[1;1HW"), "{out:?}");
    }

    #[test]
    fn wide_graphemes_are_clipped_and_repaired() {
        let mut g = Grid::new(4, 1);
        g.put(0, 0, 4, "老", 2, Style::default(), false);
        g.put(2, 0, 4, "虎", 2, Style::default(), false);
        assert_eq!(text(&g, 0), "老虎");
        assert!(g.cell(1, 0).is_continuation());
        // Cut by the right edge: blanks.
        g.put(3, 0, 4, "漢", 2, Style::default(), false);
        assert_eq!(text(&g, 0), "老  ");
        // Overwriting half of one blanks the other half.
        g.put(1, 0, 4, "x", 1, Style::default(), false);
        assert_eq!(text(&g, 0), " x  ");
        g.put(0, 0, 4, "a", 1, Style::default(), false);
        g.put(2, 0, 4, "b", 1, Style::default(), false);
        g.put(1, 0, 4, "c", 1, Style::default(), false);
        assert_eq!(text(&g, 0), "acb ");
        // Out of bounds: nothing.
        g.put(9, 0, 4, "z", 1, Style::default(), false);
        g.put(0, 3, 4, "z", 1, Style::default(), false);
        assert_eq!(text(&g, 0), "acb ");
    }

    /// Regression: a grapheme may be wider than two cells (an Indic
    /// conjunct); writing over any of its cells blanks the rest of it, not
    /// just one neighbour, so the old cluster is never left behind.
    #[test]
    fn writing_over_any_cell_of_a_wider_grapheme_blanks_all_of_it() {
        for at in 0..3u16 {
            let mut g = Grid::new(5, 1);
            g.put(0, 0, 5, "W", 3, Style::default(), false);
            g.put(at, 0, 5, "x", 1, Style::default(), false);
            let want: String = (0..5).map(|i| if i == at { 'x' } else { ' ' }).collect();
            assert_eq!(text(&g, 0), want, "x at {at}");
            assert!((0..5).all(|x| !g.cell(x, 0).is_continuation()), "x at {at}");
        }
        // A narrower grapheme over its head leaves no orphan halves.
        let mut g = Grid::new(5, 1);
        g.put(0, 0, 5, "W", 3, Style::default(), false);
        g.put(0, 0, 5, "老", 2, Style::default(), false);
        assert_eq!(text(&g, 0), "老   ");
        assert!(!g.cell(2, 0).is_continuation());
    }

    /// A wide grapheme written one cell left of another overwrites that
    /// one's left half with its own right half; the other's right half is
    /// blanked, not left as a continuation of nothing.
    #[test]
    fn a_wide_grapheme_over_half_of_another_leaves_no_orphan() {
        let mut g = Grid::new(4, 1);
        g.put(1, 0, 4, "老", 2, Style::default(), false);
        g.put(0, 0, 4, "虎", 2, Style::default(), false);
        assert_eq!(text(&g, 0), "虎  ");
        assert!(g.cell(1, 0).is_continuation(), "虎's right half");
        assert!(!g.cell(2, 0).is_continuation(), "老's right half blanked");
        assert_eq!(g.cell(2, 0).symbol.as_str(), " ");
        // Writing at 2 later leaves 虎 whole.
        g.put(2, 0, 4, "x", 1, Style::default(), false);
        assert_eq!(text(&g, 0), "虎x ");
    }
}
