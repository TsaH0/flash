//! A screen of cells (PLAN Stage 7c): what a frame should show, built by
//! composing views, separators, and the status or prompt line, then
//! compared with the previous frame's grid to write only what changed
//! ([`crate::emit`]).

use compact_str::CompactString;
use flash_core::theme::Style;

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
    /// How many cells past its own a terminal that draws this grapheme
    /// per char may cover (0 unless `resync`): a frame that writes it
    /// repaints that many cells after it (Stage 7c review R3).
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
        let n = usize::from(width) * usize::from(height);
        self.cells.clear();
        self.cells.resize(n, Cell::blank(style));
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

    fn index(&self, x: u16, y: u16) -> usize {
        usize::from(y) * usize::from(self.width) + usize::from(x)
    }

    /// Draws `symbol` (`width` cells wide, 1 or 2) at `(x, y)`, clipped to
    /// `right` (exclusive) and the grid: a grapheme that does not fit is
    /// drawn as blanks in its style. Repairs any wide grapheme it cuts in
    /// half. Width 0 draws nothing.
    #[allow(clippy::too_many_arguments)]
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
    #[allow(clippy::too_many_arguments)]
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
        // Judged by the full width (Stage 7c follow-up review F3): a spill
        // a cell cannot record, or that would cross the right edge, falls
        // back to U+FFFD.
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

    /// Sets one cell, blanking the other half of a wide grapheme it
    /// overwrites part of.
    fn set(&mut self, x: u16, y: u16, cell: Cell) {
        let i = self.index(x, y);
        // Overwriting the right half of a wide grapheme: blank its left.
        if self.cells[i].is_continuation() && x > 0 {
            let style = self.cells[i - 1].style;
            self.cells[i - 1] = Cell::blank(style);
        }
        // Overwriting the left half: blank its right, whatever is written
        // here (a wide grapheme's own right half too: Stage 10b). A
        // grapheme is at most two cells, so a continuation after a
        // continuation cannot belong to this cell.
        if !self.cells[i].is_continuation()
            && x + 1 < self.width
            && self.cells[i + 1].is_continuation()
        {
            let style = self.cells[i + 1].style;
            self.cells[i + 1] = Cell::blank(style);
        }
        self.cells[i] = cell;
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

    /// Stage 10b (C, latent): a wide grapheme written one cell left of
    /// another overwrites that one's left half with its own right half;
    /// the other's right half is blanked, not left as a continuation of
    /// nothing.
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
