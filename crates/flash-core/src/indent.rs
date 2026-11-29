//! Indentation: a document's indent style and the indent a new or changed
//! line gets (owner request 2026-11-30, DECISIONS 165).
//!
//! The style is detected from the text as Helix 25.07.1 does
//! (`helix-core/src/indent.rs`, `auto_detect_indent_style`, MPL-2.0): a
//! histogram of the indent increases between the first 1000 lines. A text
//! it cannot decide uses `tab-width` spaces. The editor's keys and the
//! formatter (`ed:indent`) read the same style, so what the editor types
//! and what a formatter or language server writes agree.
//!
//! A new line keeps its line's indent, one unit more after an opening
//! bracket (and after `:` in Python). These are text rules, not syntax
//! trees: a bracket in a string or comment counts too.

#[cfg(test)]
mod tests;

use std::num::NonZeroU8;

use crate::text::{Text, TextError};
use crate::textobject::pairs::{chars_before, chars_from};

/// How far back a typed closer looks for its opener (Helix's
/// `MAX_PLAINTEXT_SCAN`).
const MAX_SCAN: usize = 10_000;

/// Lines read by [`detect`] (Helix's).
const DETECT_LINES: usize = 1000;

/// The widest space indent [`detect`] reports (Helix's `MAX_INDENT`).
const MAX_DETECTED: usize = 8;

/// One indent level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndentStyle {
    Tabs,
    /// This many spaces (at least one).
    Spaces(u8),
}

impl IndentStyle {
    /// The style of a text [`detect`] cannot decide: `tab_width` spaces.
    pub fn fallback(tab_width: NonZeroU8) -> IndentStyle {
        IndentStyle::Spaces(tab_width.get())
    }

    /// One level's text.
    pub fn unit(self) -> String {
        match self {
            IndentStyle::Tabs => "\t".to_owned(),
            IndentStyle::Spaces(n) => " ".repeat(usize::from(n.max(1))),
        }
    }

    /// One level's width in columns.
    pub fn width(self, tab_width: NonZeroU8) -> usize {
        match self {
            IndentStyle::Tabs => usize::from(tab_width.get()),
            IndentStyle::Spaces(n) => usize::from(n.max(1)),
        }
    }
}

/// The indent style of `text`'s first 1000 lines, or `None` when they do
/// not show one clearly (Helix's `auto_detect_indent_style`). Reads each
/// line's leading whitespace and skips the rest with a byte search.
pub fn detect(text: &Text) -> Option<IndentStyle> {
    // Index 0 counts tab increases, 1..=8 space increases of that size.
    let mut histogram = [0usize; MAX_DETECTED + 1];
    let mut prev_tabs = false;
    let mut prev_count = 0usize;
    let mut lines = 0usize;
    // The line being read: its first byte (tab or space), the leading
    // run's length, and whether the run ended at other whitespace.
    let mut first: Option<u8> = None;
    let mut count = 0usize;
    let mut done = false;
    // Whether the rest of the line is skipped (it is decided).
    let mut skip = false;
    let mut record = |is_tabs: bool, count: usize, prev_tabs: &mut bool, prev: &mut usize| {
        if (*prev_tabs == is_tabs || *prev == 0) && *prev < count {
            if is_tabs {
                histogram[0] += 1;
            } else if count - *prev <= MAX_DETECTED {
                histogram[count - *prev] += 1;
            }
        }
        *prev_tabs = is_tabs;
        *prev = count;
    };
    'chunks: for chunk in text.chunks() {
        let bytes = chunk.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if skip {
                match bytes[i..].iter().position(|&b| b == b'\n') {
                    Some(p) => i += p,
                    None => continue 'chunks,
                }
            }
            let b = bytes[i];
            i += 1;
            if b == b'\n' {
                // A line ends: a blank one (or one decided) changes nothing.
                lines += 1;
                if lines >= DETECT_LINES {
                    break 'chunks;
                }
                (first, count, done, skip) = (None, 0, false, false);
                continue;
            }
            match first {
                None => match b {
                    b'\t' | b' ' => (first, count) = (Some(b), 1),
                    // A blank line: ignored.
                    b'\r' => skip = true,
                    _ => {
                        (prev_tabs, prev_count) = (false, 0);
                        skip = true;
                    }
                },
                Some(f) => {
                    if b == f && !done {
                        count += 1;
                        // Helix bounds weird lines: such a line is ignored.
                        skip = count > 256;
                    } else if b == b' ' || b == b'\t' {
                        done = true;
                    } else if b == b'\r' {
                        skip = true;
                    } else {
                        record(f == b'\t', count, &mut prev_tabs, &mut prev_count);
                        skip = true;
                    }
                }
            }
        }
    }
    // Tabs weigh more: their presence is a strong sign.
    histogram[0] *= 2;
    // The most frequent (the last of equals, as Helix's `max_by_key`;
    // equals are never confident enough anyway).
    let (indent, &freq) = histogram
        .iter()
        .enumerate()
        .max_by_key(|&(_, f)| *f)
        .expect("non-empty");
    let second = histogram
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != indent)
        .map(|(_, &f)| f)
        .max()
        .unwrap_or(0);
    (freq >= 1 && (second as f64 / freq as f64) < 0.66).then_some(match indent {
        0 => IndentStyle::Tabs,
        n => IndentStyle::Spaces(n as u8),
    })
}

/// One edit near a cursor: old `from..to` (around the head) becomes
/// `insert`, and the head lands `head_at` bytes after the edit's start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeadEdit {
    pub from: usize,
    pub to: usize,
    pub insert: String,
    pub head_at: usize,
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// The leading spaces and tabs of the line starting at `start`.
fn leading(text: &Text, start: usize) -> String {
    chars_from(text, start)
        .map(|(_, c)| c)
        .take_while(|&c| is_blank(c))
        .collect()
}

/// The start of the line holding `at`.
fn line_start_of(text: &Text, at: usize) -> Result<usize, TextError> {
    text.line_start(text.line_of_offset(at)?)
}

/// The closer of an opening bracket.
fn closer_of(c: char) -> Option<char> {
    Some(match c {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        _ => return None,
    })
}

/// A line break typed at `head` (Enter, `o`):
/// - The new line gets the indent of `head`'s line (only what is before
///   `head`, if `head` is inside it), and one `unit` more when the last
///   non-blank before `head` opens a bracket (or is `:` with `colon`).
/// - Between a bracket and its closer, the closer goes to a line of its
///   own at the old indent, the head on the line between.
/// - With `trim` (Enter at a cursor), the blanks after the head go, and
///   a line with only blanks before the head keeps none: they move to the
///   new line.
pub(crate) fn newline(
    text: &Text,
    head: usize,
    ending: &str,
    unit: &str,
    colon: bool,
    trim: bool,
) -> Result<HeadEdit, TextError> {
    let start = line_start_of(text, head)?;
    let mut base = leading(text, start);
    base.truncate(head - start);
    // The last char before the head and the blanks before it, if any.
    let last = chars_before(text, head)
        .take_while(|&(at, _)| at >= start)
        .map(|(_, c)| c)
        .find(|&c| !is_blank(c));
    let Some(last) = last else {
        // Only blanks before the head.
        let insert = format!("{ending}{base}");
        let head_at = insert.len();
        let from = if trim { start } else { head };
        return Ok(HeadEdit {
            from,
            to: head,
            insert,
            head_at,
        });
    };
    let mut to = head;
    let mut next = None;
    for (at, c) in chars_from(text, head) {
        if is_blank(c) {
            to = at + c.len_utf8();
        } else {
            next = Some(c);
            break;
        }
    }
    // Blanks after text stay (Enter then Backspace gives the line back);
    // the ones after the head would only push the new line's text right.
    let from = head;
    if !trim {
        to = head;
    }
    let opens = closer_of(last).is_some() || (colon && last == ':');
    let indent = if opens {
        format!("{base}{unit}")
    } else {
        base.clone()
    };
    let mut insert = format!("{ending}{indent}");
    let head_at = insert.len();
    if trim && next.is_some() && next == closer_of(last) {
        insert.push_str(ending);
        insert.push_str(&base);
    }
    Ok(HeadEdit {
        from,
        to,
        insert,
        head_at,
    })
}

/// The indent of a line opened above the line starting at `start` (`O`):
/// that line's, one `unit` more when it starts with a closing bracket.
pub(crate) fn above(text: &Text, start: usize, unit: &str) -> String {
    let mut indent = leading(text, start);
    let first = chars_from(text, start + indent.len())
        .next()
        .map(|(_, c)| c);
    if matches!(first, Some(')' | ']' | '}')) {
        indent.push_str(unit);
    }
    indent
}

/// A closing bracket typed at `head`, where only blanks are before it on
/// its line: the line's indent becomes that of the line holding the
/// matching opener (within 10 000 chars), else one `unit` less. `None`
/// when something else is before `head`.
pub(crate) fn closer(
    text: &Text,
    head: usize,
    close: char,
    unit: &str,
) -> Result<Option<HeadEdit>, TextError> {
    let open = match close {
        ')' => '(',
        ']' => '[',
        '}' => '{',
        _ => return Ok(None),
    };
    let start = line_start_of(text, head)?;
    if chars_before(text, head)
        .take_while(|&(at, _)| at >= start)
        .any(|(_, c)| !is_blank(c))
    {
        return Ok(None);
    }
    let mut depth = 0usize;
    let mut opener = None;
    for (at, c) in chars_before(text, start).take(MAX_SCAN) {
        if c == close {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                opener = Some(at);
                break;
            }
            depth -= 1;
        }
    }
    let indent = match opener {
        Some(at) => leading(text, line_start_of(text, at)?),
        None => {
            let mut s = leading(text, start);
            s.truncate(head - start);
            if s.ends_with(unit) {
                s.truncate(s.len() - unit.len());
            } else {
                s.clear();
            }
            s
        }
    };
    let insert = format!("{indent}{close}");
    let head_at = insert.len();
    Ok(Some(HeadEdit {
        from: start,
        to: head,
        insert,
        head_at,
    }))
}

/// Tab at `head`: a tab, or the spaces to the next multiple of the space
/// unit's width (from the head's display column).
pub(crate) fn tab(
    text: &Text,
    head: usize,
    style: IndentStyle,
    tab_width: NonZeroU8,
) -> Result<String, TextError> {
    Ok(match style {
        IndentStyle::Tabs => "\t".to_owned(),
        IndentStyle::Spaces(_) => {
            let n = style.width(tab_width);
            let column = crate::width::display_column(text, head, tab_width)?;
            " ".repeat(n - column % n)
        }
    })
}

/// Backspace at `head` with only spaces before it on its line (at least
/// one), with a space unit: how many bytes go to reach the previous
/// multiple of the unit's width. `None` otherwise (an ordinary
/// Backspace).
pub(crate) fn backspace(text: &Text, head: usize, style: IndentStyle) -> Option<usize> {
    let IndentStyle::Spaces(n) = style else {
        return None;
    };
    let n = usize::from(n.max(1));
    let mut spaces = 0;
    for (_, c) in chars_before(text, head) {
        match c {
            ' ' => spaces += 1,
            '\n' => break,
            _ => return None,
        }
    }
    (spaces > 0).then(|| {
        let r = spaces % n;
        if r == 0 { n.min(spaces) } else { r }
    })
}

/// The leading blanks of the line starting at `start` (`c` on whole
/// lines keeps the first one's).
pub(crate) fn leading_of(text: &Text, start: usize) -> String {
    leading(text, start)
}
