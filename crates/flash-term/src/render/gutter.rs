//! What a line shows beside its text: its number, its sign, and the text after
//! its end (a plugin's, or a diagnostic).

use flash_core::lsp::Severity;
use flash_core::theme::{Style, UiStyles};
use flash_core::{
    Document, Editor, InlineDiagnosticsMode, InlineDiagnosticsPrefix, Label, LineDiagnostic,
};
use unicode_segmentation::UnicodeSegmentation;

use super::cells::{put_text, text_cells, text_width};
use crate::grid::Grid;

/// Paints one row's line-number cell at `(x, y)`, `gutter` columns wide:
/// the number right-aligned and a space after it, or blank. What the
/// decorations of one line draw: its sign, its background, its end-of-line
/// text.
#[derive(Default)]
pub(super) struct LineDecor {
    pub(super) sign: Option<(char, Style)>,
    pub(super) background: Option<Style>,
    pub(super) text: Option<(String, Style)>,
}

/// The framed blocks of `doc` with a line among `lines`: each one's first
/// and last line, and its header's style.
pub(super) fn line_blocks(
    editor: &Editor,
    doc: &Document,
    lines: std::ops::Range<usize>,
) -> Vec<(usize, usize, Style)> {
    let mut out = Vec::new();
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
        let Some(scope) = markers.decor(m.id).and_then(|d| d.block) else {
            return;
        };
        // Its end is after its last line's break.
        let end = m.end.saturating_sub(1).max(m.start);
        if let (Ok(first), Ok(last)) = (text.line_of_offset(m.start), text.line_of_offset(end)) {
            out.push((first, last, editor.scope_style(scope)));
        }
    });
    out
}

/// The decorated lines among `lines` of `doc`, by line: only markers with
/// a decoration, found through the byte range of those lines. Empty
/// (no allocation) when the document has none.
pub(super) fn line_decor(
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
pub(super) fn draw_sign(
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
pub(super) fn draw_eol_text(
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
pub(super) fn clip_display(text: &str, max_cols: usize) -> String {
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
pub(super) fn inline_diag_for_line(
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
pub(super) fn diag_sign_for_line(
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

pub(super) fn draw_label(
    grid: &mut Grid,
    x: u16,
    y: u16,
    gutter: u16,
    label: Option<Label>,
    ui: &UiStyles,
) {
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
