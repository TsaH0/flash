//! Finding `file:line[:col]` places in compiler and tool output.
//!
//! Hand-written, no regular expressions: one pass over a bounded prefix of
//! the line.

use std::time::Duration;

/// A place an output line names. Line and column are 1-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorPlace<'a> {
    pub path: &'a str,
    pub line: u32,
    pub col: Option<u32>,
}

/// Longer lines are scanned only this far.
pub const ERROR_SCAN_MAX: usize = 4096;

/// The place `line` names, trying rustc (`--> path:line:col`), Python
/// (`File "path", line N`), then the general `path:line[:col]` at column 0.
pub fn parse_error_line(line: &str) -> Option<ErrorPlace<'_>> {
    let mut end = line.len().min(ERROR_SCAN_MAX);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let number_cut = line.as_bytes().get(end).is_some_and(|&b| !ends_a_number(b));
    parse_error_prefix(&line[..end], number_cut)
}

/// Whether byte `b`, right after a number, ends it as a place may: `:` or
/// whitespace. A line cut before any other byte may have had its last
/// number cut (`4` of `42`) or spoiled (`7` of `7x`).
pub fn ends_a_number(b: u8) -> bool {
    b == b':' || b.is_ascii_whitespace()
}

/// [`parse_error_line`] of the first part of a line; `number_cut` says the
/// line went on after it with a byte that does not [end a
/// number](ends_a_number). A number at the end of the prefix is then not
/// read: the place ends before it, or there is none.
pub fn parse_error_prefix(line: &str, number_cut: bool) -> Option<ErrorPlace<'_>> {
    let line = if number_cut {
        line.trim_end_matches(|c: char| c.is_ascii_digit())
    } else {
        line
    };
    let indented = line.trim_start();
    if let Some(rest) = indented.strip_prefix("--> ") {
        return rustc(rest);
    }
    if let Some(rest) = indented.strip_prefix("File \"") {
        return python(rest);
    }
    general(line)
}

/// A decimal number of at least 1 that fits a `u32`.
fn number(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|&n| n >= 1)
}

/// `path:line:col`.
fn rustc(rest: &str) -> Option<ErrorPlace<'_>> {
    let (head, col) = rest.trim_end().rsplit_once(':')?;
    let (path, line) = head.rsplit_once(':')?;
    if path.is_empty() {
        return None;
    }
    Some(ErrorPlace {
        path,
        line: number(line)?,
        col: Some(number(col)?),
    })
}

/// `path", line N...` (after `File "`).
fn python(rest: &str) -> Option<ErrorPlace<'_>> {
    let (path, after) = rest.split_once("\", line ")?;
    if path.is_empty() {
        return None;
    }
    let digits = after
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after.len());
    Some(ErrorPlace {
        path,
        line: number(&after[..digits])?,
        col: None,
    })
}

/// `path:line[:col]` followed by `:`, whitespace or the end.
fn general(line: &str) -> Option<ErrorPlace<'_>> {
    let colon = line.find(':')?;
    let path = &line[..colon];
    if path.is_empty()
        || path.bytes().all(|b| b.is_ascii_digit())
        || path.chars().any(char::is_whitespace)
    {
        return None;
    }
    let rest = &line[colon + 1..];
    let (line_no, rest) = split_number(rest)?;
    let col = match rest.strip_prefix(':') {
        Some(after) => match split_number(after) {
            Some((c, tail)) if ends_here(tail) => return Some(place(path, line_no, Some(c))),
            _ => None,
        },
        None => None,
    };
    if rest.is_empty() || rest.starts_with(':') || rest.starts_with(char::is_whitespace) {
        return Some(place(path, line_no, col));
    }
    None
}

fn place(path: &str, line: u32, col: Option<u32>) -> ErrorPlace<'_> {
    ErrorPlace { path, line, col }
}

/// Whether what follows a number may end a place.
fn ends_here(tail: &str) -> bool {
    tail.is_empty() || tail.starts_with(':') || tail.starts_with(char::is_whitespace)
}

/// A leading number of at least 1, and the rest after it.
fn split_number(s: &str) -> Option<(u32, &str)> {
    let digits = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    Some((number(&s[..digits])?, &s[digits..]))
}

/// A run's elapsed time: `3.2s` under a minute, else `4m05s`. Seconds are
/// truncated to tenths.
pub fn format_elapsed(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 60_000 {
        format!("{}.{}s", ms / 1000, (ms % 1000) / 100)
    } else {
        let secs = ms / 1000;
        format!("{}m{:02}s", secs / 60, secs % 60)
    }
}

#[cfg(test)]
#[path = "errors_tests.rs"]
mod tests;
