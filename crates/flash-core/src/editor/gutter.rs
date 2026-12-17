//! Line numbers: the gutter's width, the text width every reader of a
//! view's width uses, and the labels a renderer paints. All of it is
//! computed from the option, the document's line count and the view's
//! width, never stored, so it cannot go stale.

use super::{Editor, View, ViewId};
use crate::document::{Document, Excerpts};
use crate::text::Text;

/// The `line-numbers` option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineNumbers {
    #[default]
    Off,
    Absolute,
    Relative,
}

/// The `sign-column` option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SignColumn {
    /// Shown while the document has a marker with a sign, or a language
    /// server attached (with `diagnostic-signs`).
    #[default]
    Auto,
    Yes,
    No,
}

/// The sign column's width, when shown: a sign and a space.
pub const SIGN_WIDTH: u16 = 2;

/// A view's gutter (the sign column, then the line numbers) and the
/// columns left for text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Geometry {
    pub gutter: u16,
    pub text_width: u16,
}

/// The fewest text columns a view keeps when it shows line numbers: with
/// fewer, the gutter is hidden.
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

/// The largest line number a view of `doc` shows: its own last line's, or
/// its excerpts' files'.
fn last_number(doc: &Document) -> usize {
    doc.excerpt_state()
        .map_or_else(|| file_lines(doc.text()), Excerpts::last_number)
}

pub(super) fn digits(mut n: usize) -> u16 {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

/// A view's gutter resolved once (for a frame): its geometry, its
/// document's file lines and the primary cursor's line, so labelling a row
/// is arithmetic, not a rope lookup.
#[derive(Debug, Clone, Copy)]
pub struct Gutter<'a> {
    pub geometry: Geometry,
    /// The sign column's width at the gutter's left (0 or
    /// [`SIGN_WIDTH`]); the line numbers take the rest.
    pub signs: u16,
    numbers: LineNumbers,
    file_lines: usize,
    cursor_line: Option<usize>,
    /// The lines numbered as their own files number them.
    excerpts: Option<&'a Excerpts>,
}

impl Gutter<'_> {
    /// The label of visual row `row` (0: the line's first) of file line
    /// `line`: `None` with no gutter, for a wrapped continuation row, and
    /// for the uncounted last row ([`file_lines`]). Relative numbers count
    /// file lines from the primary cursor's line, which shows its own
    /// number; with the cursor on the uncounted row, the others count from
    /// it. In a buffer of excerpts, the line's number in its own file, and
    /// none on the lines between. O(1), O(log excerpts) with them.
    pub fn label(&self, line: usize, row: usize) -> Option<Label> {
        if row > 0 || self.geometry.gutter == self.signs || line >= self.file_lines {
            return None;
        }
        let current = self.cursor_line == Some(line);
        if let Some(excerpts) = self.excerpts {
            let number = excerpts.source_line(line)? + 1;
            return Some(Label { number, current });
        }
        let number = match (self.numbers, self.cursor_line) {
            (LineNumbers::Relative, Some(c)) if !current => line.abs_diff(c),
            _ => line + 1,
        };
        Some(Label { number, current })
    }
}

impl View {
    /// The gutter and text width for this view showing `doc`.
    pub fn geometry(&self, doc: &Document) -> Geometry {
        self.geometry_for(last_number(doc), self.has_signs(doc)).0
    }

    /// Whether the automatic sign column is shown for `doc`: while it has a
    /// marker with a sign, or (with `diagnostic-signs`) while a server that
    /// has not given up is attached, diagnostics or not. Diagnostics come
    /// and go, mostly on leaving insert mode, where they are held: the
    /// column with them moved the text at each `Esc` (Helix keeps its
    /// diagnostics column too).
    fn has_signs(&self, doc: &Document) -> bool {
        doc.markers().signs() > 0
            || (self.options.diagnostic_signs
                && doc.lsp_state().is_some_and(|l| l.failed.is_none()))
    }

    /// The gutter and text width for a document of `lines` file lines
    /// (with signs or not), and the sign column's share of the gutter.
    /// The gutter is hidden whole when it would leave fewer than
    /// [`MIN_TEXT_WIDTH`] text columns.
    fn geometry_for(&self, lines: usize, has_signs: bool) -> (Geometry, u16) {
        let none = Geometry {
            gutter: 0,
            text_width: self.width,
        };
        let signs = match self.options.sign_column {
            SignColumn::Yes => SIGN_WIDTH,
            SignColumn::Auto if has_signs => SIGN_WIDTH,
            _ => 0,
        };
        let numbers = if self.options.line_numbers == LineNumbers::Off {
            0
        } else {
            digits(lines) + 1
        };
        let gutter = signs + numbers;
        if gutter > 0 && self.width >= gutter.saturating_add(MIN_TEXT_WIDTH) {
            (
                Geometry {
                    gutter,
                    text_width: self.width - gutter,
                },
                signs,
            )
        } else {
            (none, 0)
        }
    }
}

impl Editor {
    /// `view`'s gutter and text width.
    pub fn geometry(&self, view: ViewId) -> Option<Geometry> {
        let (v, doc) = self.view_document(view)?;
        Some(v.geometry(doc))
    }

    /// `view`'s gutter, resolved once: label rows with [`Gutter::label`].
    /// O(log n).
    pub fn gutter(&self, view: ViewId) -> Option<Gutter<'_>> {
        let (v, doc) = self.view_document(view)?;
        let lines = file_lines(doc.text());
        let (geometry, signs) = v.geometry_for(last_number(doc), v.has_signs(doc));
        let cursor_line = if geometry.gutter == signs {
            None
        } else {
            self.cursor_position(view)
                .and_then(|at| doc.text().line_of_offset(at).ok())
        };
        Some(Gutter {
            geometry,
            signs,
            numbers: v.options.line_numbers,
            file_lines: lines,
            cursor_line,
            excerpts: doc.excerpt_state(),
        })
    }

    /// The label of one row of `view` ([`Gutter::label`]); a renderer
    /// drawing many rows resolves [`Editor::gutter`] once instead.
    pub fn row_label(&self, view: ViewId, line: usize, row: usize) -> Option<Label> {
        self.gutter(view)?.label(line, row)
    }
}
