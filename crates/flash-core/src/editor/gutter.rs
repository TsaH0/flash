//! Line numbers (Stage 11a, design §4.1): the gutter's width, the text
//! width every reader of a view's width uses, and the labels a renderer
//! paints. All of it is computed from the option, the document's line
//! count and the view's width, never stored, so it cannot go stale.

use super::{Editor, View, ViewId};
use crate::document::Document;
use crate::text::Text;

/// The `line-numbers` option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineNumbers {
    #[default]
    Off,
    Absolute,
    Relative,
}

/// A view's gutter and the columns left for text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Geometry {
    pub gutter: u16,
    pub text_width: u16,
}

/// The fewest text columns a view keeps when it shows line numbers: with
/// fewer, the gutter is hidden (owner, 2026-11-21).
pub const MIN_TEXT_WIDTH: u16 = 8;

/// A row's line number, and whether it is the primary cursor's line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Label {
    pub number: usize,
    pub current: bool,
}

/// The number of file lines: the cursor rows, less the empty one after a
/// final line ending (a final `\n`, so CRLF too; a lone final `\r` is
/// content in Flash's line model). The empty text has one. O(log n).
pub fn file_lines(text: &Text) -> usize {
    let rows = text.line_count();
    let synthetic = rows > 1 && text.line_range(rows - 1).is_ok_and(|r| r.is_empty());
    if synthetic { rows - 1 } else { rows }
}

fn digits(mut n: usize) -> u16 {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

impl View {
    /// The gutter and text width for this view showing `doc`.
    pub fn geometry(&self, doc: &Document) -> Geometry {
        let none = Geometry {
            gutter: 0,
            text_width: self.width,
        };
        if self.options.line_numbers == LineNumbers::Off {
            return none;
        }
        let gutter = digits(file_lines(doc.text())) + 1;
        if self.width >= gutter.saturating_add(MIN_TEXT_WIDTH) {
            Geometry {
                gutter,
                text_width: self.width - gutter,
            }
        } else {
            none
        }
    }
}

impl Editor {
    /// `view`'s gutter and text width.
    pub fn geometry(&self, view: ViewId) -> Option<Geometry> {
        let (v, doc) = self.view_document(view)?;
        Some(v.geometry(doc))
    }

    /// The label of visual row `row` (0: the line's first) of file line
    /// `line` in `view`: `None` with no gutter, for a wrapped continuation
    /// row, and for the uncounted last row ([`file_lines`]). Relative
    /// numbers count file lines from the primary cursor's line, which
    /// shows its own number; with the cursor on the uncounted row, the
    /// others count from it. O(log n).
    pub fn row_label(&self, view: ViewId, line: usize, row: usize) -> Option<Label> {
        let (v, doc) = self.view_document(view)?;
        if row > 0 || v.geometry(doc).gutter == 0 || line >= file_lines(doc.text()) {
            return None;
        }
        let cursor = self
            .cursor_position(view)
            .and_then(|at| doc.text().line_of_offset(at).ok());
        let current = cursor == Some(line);
        let number = match (v.options.line_numbers, cursor) {
            (LineNumbers::Relative, Some(c)) if !current => line.abs_diff(c),
            _ => line + 1,
        };
        Some(Label { number, current })
    }
}
