//! Cells in the percent-format text: their kinds, where they are, and the
//! signatures that follow them through edits.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CellKind {
    Code,
    Markdown,
    Raw,
}

impl CellKind {
    pub(super) fn tag(self) -> &'static str {
        match self {
            CellKind::Code => "code",
            CellKind::Markdown => "markdown",
            CellKind::Raw => "raw",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            CellKind::Code => "Python",
            CellKind::Markdown => "Markdown",
            CellKind::Raw => "Raw",
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct ParsedCell {
    pub(super) index: usize,
    pub(super) kind: CellKind,
    /// The text above the first `# %%` header (or a text with none): a
    /// code cell with no header line; `header_line` is its first line.
    pub(super) headless: bool,
    header_line: usize,
    /// Byte offset of header line start.
    pub(super) start_byte: usize,
    /// Byte offset of first body line start (or header end if empty).
    pub(super) body_start_byte: usize,
    /// Exclusive byte offset of the end of this cell (including trailing newline if any).
    pub(super) end_byte: usize,
    /// Raw source text (for markdown/raw, with `# ` prefix stripped).
    pub(super) source: String,
    /// Its [signature](SigHasher).
    sig: u64,
}

/// A cell's signature: its kind and its lines, the blank lines that end
/// it left out (the blank line between cells is not the cell's). The
/// same for [`parse_cells`] and [`cell_bounds`], which feed it the same
/// lines.
struct SigHasher {
    h: u64,
    blanks: usize,
}

impl SigHasher {
    const K: u64 = 0x517c_c1b7_2722_0a95;

    fn new(kind: CellKind) -> Self {
        let seed = kind as u64 + 1;
        SigHasher {
            h: seed.wrapping_mul(Self::K),
            blanks: 0,
        }
    }

    fn mix(&mut self, w: u64) {
        self.h = (self.h.rotate_left(5) ^ w).wrapping_mul(Self::K);
    }

    /// One line, without its line break.
    fn line(&mut self, line: &str) {
        if line.is_empty() {
            self.blanks += 1;
            return;
        }
        for _ in 0..std::mem::take(&mut self.blanks) {
            self.mix(0xff);
        }
        let bytes = line.as_bytes();
        let (words, tail) = bytes.as_chunks::<8>();
        for &w in words {
            self.mix(u64::from_le_bytes(w));
        }
        if !tail.is_empty() {
            let mut buf = [0u8; 8];
            buf[..tail.len()].copy_from_slice(tail);
            self.mix(u64::from_le_bytes(buf));
        }
        self.mix(bytes.len() as u64 | 1 << 63);
    }

    fn finish(self) -> u64 {
        self.h
    }
}

/// Parses percent-format cell headers: `# %% [code]`, `# %% [markdown]`, `# %% [raw]`, or bare `# %%`.
///
/// The kind is a `[tag]` among the words after `# %%` (jupytext writes
/// one after a title: `# %% Intro [markdown]`), or the one word there.
/// Other words are a code cell's title: `# %% raw data` is code.
fn parse_header_line(line: &str) -> Option<CellKind> {
    let rest = line.trim().strip_prefix("# %%")?.trim();
    let kind = |word: &str| match word {
        "markdown" | "md" => Some(CellKind::Markdown),
        "raw" => Some(CellKind::Raw),
        _ => None,
    };
    let tagged = rest
        .split_whitespace()
        .find_map(|w| w.strip_prefix('[')?.strip_suffix(']').and_then(kind));
    Some(tagged.or_else(|| kind(rest)).unwrap_or(CellKind::Code))
}

pub(super) fn parse_cells(text: &str) -> Vec<ParsedCell> {
    let mut lines: Vec<(&str, usize, usize)> = Vec::new();
    let mut offset = 0usize;
    for chunk in text.split_inclusive('\n') {
        let content = chunk.strip_suffix('\n').unwrap_or(chunk);
        let content = content.strip_suffix('\r').unwrap_or(content);
        let start = offset;
        offset += chunk.len();
        lines.push((content, start, offset));
    }
    if lines.is_empty() {
        lines.push(("", 0, 0));
    }

    // Where each cell starts: its header's line, its kind, and whether it
    // has no header (the text above the first header, if not blank; or
    // the whole text, if it has no header at all).
    let mut starts: Vec<(usize, CellKind, bool)> = Vec::new();
    for (idx, (line, _, _)) in lines.iter().enumerate() {
        if let Some(kind) = parse_header_line(line) {
            if starts.is_empty() && lines[..idx].iter().any(|l| !l.0.trim().is_empty()) {
                starts.push((0, CellKind::Code, true));
            }
            starts.push((idx, kind, false));
        }
    }
    if starts.is_empty() {
        starts.push((0, CellKind::Code, true));
    }

    let mut cells = Vec::with_capacity(starts.len());
    for (ci, &(h_line, kind, headless)) in starts.iter().enumerate() {
        let last = ci + 1 == starts.len();
        let next_h = starts.get(ci + 1).map_or(lines.len(), |&(l, _, _)| l);
        let end_line = next_h.saturating_sub(1).max(h_line);
        let first_body = if headless { h_line } else { h_line + 1 };
        let start_byte = lines[h_line].1;
        let body_start_byte = if headless {
            start_byte
        } else {
            lines
                .get(h_line + 1)
                .map(|l| l.1)
                .unwrap_or(lines[h_line].2)
        };
        let end_byte = lines[end_line].2;

        let mut src_lines = Vec::new();
        let mut sig = SigHasher::new(kind);
        for &(line_str, _, _) in &lines[first_body.min(next_h)..next_h] {
            sig.line(line_str);
            if kind == CellKind::Code {
                src_lines.push(line_str);
            } else if let Some(stripped) = line_str.strip_prefix("# ") {
                src_lines.push(stripped);
            } else if line_str == "#" {
                src_lines.push("");
            } else {
                src_lines.push(line_str);
            }
        }
        // Trim trailing empty separator line between cells
        while src_lines.last() == Some(&"") && !last {
            src_lines.pop();
        }
        cells.push(ParsedCell {
            index: ci,
            kind,
            headless,
            header_line: h_line,
            start_byte,
            body_start_byte,
            end_byte,
            source: src_lines.join("\n"),
            sig: sig.finish(),
        });
    }
    cells
}

/// The index of the cell holding `cursor_line`, as [`cell_at_line`] finds
/// it for the redraw: the last cell starting at or before it, the first
/// for a blank line above the first header (in no cell), the last past
/// the end.
pub(super) fn active_cell_index(cells: &[ParsedCell], cursor_line: usize) -> usize {
    cells
        .partition_point(|c| c.header_line <= cursor_line)
        .saturating_sub(1)
        .min(cells.len().saturating_sub(1))
}

/// A cell's lines, as the decorations need them (no source text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CellBounds {
    pub(super) kind: CellKind,
    /// As [`ParsedCell::headless`].
    pub(super) headless: bool,
    pub(super) header_line: usize,
    /// Inclusive.
    pub(super) end_line: usize,
    /// Its [signature](SigHasher).
    pub(super) sig: u64,
}

/// The cells of `text` by their lines, as [`parse_cells`] finds them, in
/// one pass and without copying any cell's source.
pub(super) fn cell_bounds(text: &str) -> Vec<CellBounds> {
    let mut cells: Vec<CellBounds> = Vec::new();
    let mut line = 0usize;
    // The lines before the first header (a cell with no header if one is
    // not blank), then each cell's.
    let mut sig = SigHasher::new(CellKind::Code);
    let mut text_above = false;
    for chunk in text.split_inclusive('\n') {
        let content = chunk.strip_suffix('\n').unwrap_or(chunk);
        let content = content.strip_suffix('\r').unwrap_or(content);
        // Only a line starting `# %%` (after blanks) can be a header.
        let header = if content.trim_start().starts_with("# %%") {
            parse_header_line(content)
        } else {
            None
        };
        match header {
            Some(kind) => {
                let done = std::mem::replace(&mut sig, SigHasher::new(kind)).finish();
                match cells.last_mut() {
                    Some(prev) => {
                        prev.end_line = line.saturating_sub(1).max(prev.header_line);
                        prev.sig = done;
                    }
                    None if text_above => cells.push(CellBounds {
                        kind: CellKind::Code,
                        headless: true,
                        header_line: 0,
                        end_line: line - 1,
                        sig: done,
                    }),
                    None => {}
                }
                cells.push(CellBounds {
                    kind,
                    headless: false,
                    header_line: line,
                    end_line: line,
                    sig: 0,
                });
            }
            None => {
                if cells.is_empty() && !content.trim().is_empty() {
                    text_above = true;
                }
                sig.line(content);
            }
        }
        line += 1;
    }
    let lines = line.max(1);
    let sig = sig.finish();
    match cells.last_mut() {
        Some(last) => {
            last.end_line = (lines - 1).max(last.header_line);
            last.sig = sig;
        }
        None => cells.push(CellBounds {
            kind: CellKind::Code,
            headless: true,
            header_line: 0,
            end_line: lines - 1,
            sig,
        }),
    }
    cells
}

/// The signatures of `cells`.
pub(super) fn sigs_of(cells: &[ParsedCell]) -> Vec<u64> {
    cells.iter().map(|c| c.sig).collect()
}

/// The index of the cell holding `line` (the last cell past the end).
pub(super) fn cell_at_line(cells: &[CellBounds], line: usize) -> usize {
    // Cells are in line order: the last one starting at or before `line`.
    cells
        .partition_point(|c| c.header_line <= line)
        .saturating_sub(1)
        .min(cells.len().saturating_sub(1))
}
