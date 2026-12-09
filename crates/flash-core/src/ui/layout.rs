//! Laying out a [`UiNode`] tree in a rectangle: a list of draw operations
//! in symbolic styles ([`Role`]) the renderer resolves with the theme, so
//! one layout serves every frontend and every theme.
//!
//! Rows and columns give their fixed children their natural size and
//! share what is left among their flexible ones by weight (a spacer's
//! `flex`; lists, tables and nested flexible containers weigh 1, and so
//! do dividers, progress bars and inputs across a row). Everything is
//! clipped to the rectangle: no operation reaches outside it, whatever its
//! size (0×0 included), and arithmetic saturates.

use std::num::NonZeroU8;

use compact_str::CompactString;
use unicode_segmentation::UnicodeSegmentation;

use super::UiNode;
use crate::editor::{ColorSpec, Rect, StatusSpan};
use crate::theme::{Attributes, Color, Style};
use crate::width::grapheme_width;

/// What a drawn thing is, for the renderer's choice of style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    /// Ordinary text on the panel.
    Text,
    /// Placeholders, unfilled bars, quieter text.
    Muted,
    /// A list's or table's selected row.
    Selected,
    /// Table headers, divider titles.
    Accent,
    /// Rules.
    Border,
    /// An input's line.
    Input,
    /// A progress bar's filled part.
    Bar,
    /// A badge, in its theme scope's style.
    Badge(CompactString),
}

/// A span's own colors and attributes, drawn over its role's style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpanStyle {
    pub fg: Option<ColorSpec>,
    pub bg: Option<ColorSpec>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub reverse: bool,
}

impl SpanStyle {
    /// `span`'s style, or `None` if it sets nothing.
    pub fn of(span: &StatusSpan) -> Option<SpanStyle> {
        let s = SpanStyle {
            fg: span.fg,
            bg: span.bg,
            bold: span.bold,
            dim: span.dim,
            italic: span.italic,
            underline: span.underline,
            reverse: span.reverse,
        };
        (s != SpanStyle::default()).then_some(s)
    }

    /// Drawn over `base`.
    pub fn to_style(self, base: Style) -> Style {
        let mut attributes = Attributes::default();
        for (on, a) in [
            (self.bold, Attributes::BOLD),
            (self.dim, Attributes::DIM),
            (self.italic, Attributes::ITALIC),
            (self.underline, Attributes::UNDERLINE),
            (self.reverse, Attributes::REVERSE),
        ] {
            if on {
                attributes = attributes | a;
            }
        }
        base.patch(Style {
            fg: self.fg.map_or(Color::Reset, ColorSpec::to_color),
            bg: self.bg.map_or(Color::Reset, ColorSpec::to_color),
            attributes,
        })
    }
}

/// One thing to draw. Every operation lies inside the layout's rectangle.
#[derive(Debug, Clone, PartialEq)]
pub enum DrawOp {
    /// Blanks `rect` in the role's style.
    Fill { rect: Rect, role: Role },
    /// `text` from `(x, y)`; it is `width` cells wide, already cut to fit.
    Text {
        x: u16,
        y: u16,
        width: u16,
        text: CompactString,
        role: Role,
        span: Option<SpanStyle>,
    },
    /// `glyph` (one cell wide) `width` times from `(x, y)`.
    Repeat {
        x: u16,
        y: u16,
        width: u16,
        glyph: char,
        role: Role,
    },
}

/// A tree laid out: what to draw, and where the cursor goes (the end of
/// the focused input's text), all inside `rect`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UiLayout {
    pub rect: Rect,
    pub ops: Vec<DrawOp>,
    pub cursor: Option<(u16, u16)>,
}

/// `node` laid out in `rect`, the cursor in input `focused` if it is one.
pub fn layout(node: &UiNode, rect: Rect, focused: Option<&str>) -> UiLayout {
    // A rectangle past the coordinate space is cut back into it.
    let rect = Rect {
        width: rect.width.min(u16::MAX - rect.x),
        height: rect.height.min(u16::MAX - rect.y),
        ..rect
    };
    let mut out = UiLayout {
        rect,
        ops: Vec::new(),
        cursor: None,
    };
    place(node, rect, focused, &mut out);
    out
}

/// A grapheme's cells, as the renderer draws it (a control is one).
fn cells(g: &str) -> u16 {
    if g.chars().any(char::is_control) {
        1
    } else {
        grapheme_width(g, 0, NonZeroU8::MIN).min(2) as u16
    }
}

fn width_of(s: &str) -> u32 {
    s.graphemes(true).map(|g| u32::from(cells(g))).sum()
}

/// The longest start of `s` (controls shown as spaces) that fits in `max`
/// cells, and its width.
fn fit(s: &str, max: u16) -> (CompactString, u16) {
    let mut out = CompactString::default();
    let mut used = 0u16;
    for g in s.graphemes(true) {
        let c = cells(g);
        if used + c > max {
            break;
        }
        if g.chars().any(char::is_control) {
            out.push(' ');
        } else {
            out.push_str(g);
        }
        used += c;
    }
    (out, used)
}

/// The shortest end of `s` that leaves `max` cells, as [`fit`] draws it.
fn fit_tail(s: &str, max: u16) -> (CompactString, u16) {
    let mut used = 0u16;
    let mut start = s.len();
    for (i, g) in s.grapheme_indices(true).rev() {
        let c = cells(g);
        if used + c > max {
            break;
        }
        used += c;
        start = i;
    }
    fit(&s[start..], max)
}

fn right(r: Rect) -> u16 {
    r.x + r.width
}

fn bottom(r: Rect) -> u16 {
    r.y + r.height
}

/// Draws `text` at `(x, y)` up to `limit` (exclusive); the cells used.
fn text_op(
    out: &mut UiLayout,
    x: u16,
    y: u16,
    limit: u16,
    text: &str,
    role: Role,
    span: Option<SpanStyle>,
) -> u16 {
    let (text, width) = fit(text, limit.saturating_sub(x));
    if width > 0 {
        out.ops.push(DrawOp::Text {
            x,
            y,
            width,
            text,
            role,
            span,
        });
    }
    width
}

fn repeat_op(out: &mut UiLayout, x: u16, y: u16, width: u16, glyph: char, role: Role) {
    if width > 0 {
        out.ops.push(DrawOp::Repeat {
            x,
            y,
            width,
            glyph,
            role,
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Across,
    Down,
}

/// `node`'s weight when sharing the space along `axis` (0: fixed).
fn flex(node: &UiNode, axis: Axis) -> u32 {
    match node {
        UiNode::Spacer { flex } => u32::from(*flex),
        UiNode::List { .. } | UiNode::Table { .. } => 1,
        UiNode::Divider { .. } | UiNode::Progress { .. } | UiNode::Input { .. } => {
            u32::from(axis == Axis::Across)
        }
        UiNode::Row { children, .. } | UiNode::Column { children, .. } => {
            u32::from(children.iter().any(|c| flex(c, axis) > 0))
        }
        UiNode::Text { .. } | UiNode::Badge { .. } => 0,
    }
}

/// `node`'s natural width.
fn natural_width(node: &UiNode) -> u32 {
    match node {
        UiNode::Row { gap, children } => children
            .iter()
            .map(natural_width)
            .fold(0u32, u32::saturating_add)
            .saturating_add(
                u32::from(*gap).saturating_mul(children.len().saturating_sub(1) as u32),
            ),
        UiNode::Column { children, .. } => children.iter().map(natural_width).max().unwrap_or(0),
        UiNode::Text { spans, .. } => lines(spans)
            .iter()
            .map(|l| l.iter().map(|(t, _)| width_of(t)).sum::<u32>())
            .max()
            .unwrap_or(0),
        UiNode::List { items, .. } => items
            .iter()
            .map(|i| i.spans.iter().map(|s| width_of(&s.text)).sum::<u32>())
            .max()
            .unwrap_or(0),
        UiNode::Table { headers, rows, .. } => {
            let widths = column_widths(headers, rows);
            widths
                .iter()
                .fold(0u32, |a, w| a.saturating_add(*w))
                .saturating_add(2 * widths.len().saturating_sub(1) as u32)
        }
        UiNode::Badge { label, .. } => width_of(label) + 2,
        UiNode::Divider { title } => title.as_ref().map_or(1, |t| width_of(t) + 6),
        UiNode::Progress { label, .. } => label.as_ref().map_or(4, |l| width_of(l)) + 2,
        UiNode::Input {
            value, placeholder, ..
        } => width_of(value).max(width_of(placeholder)) + 1,
        UiNode::Spacer { .. } => 0,
    }
}

/// `node`'s natural height in `width` columns.
fn natural_height(node: &UiNode, width: u16) -> u32 {
    match node {
        UiNode::Row { children, .. } => {
            let widths = shares(children, width, Axis::Across, natural_width, row_gap(node));
            children
                .iter()
                .zip(widths)
                .map(|(c, w)| natural_height(c, w))
                .max()
                .unwrap_or(0)
        }
        UiNode::Column { gap, children } => children
            .iter()
            .map(|c| natural_height(c, width))
            .fold(0u32, u32::saturating_add)
            .saturating_add(
                u32::from(*gap).saturating_mul(children.len().saturating_sub(1) as u32),
            ),
        UiNode::Text { spans, wrap } => {
            if *wrap {
                wrapped(spans, width).len() as u32
            } else {
                lines(spans).len() as u32
            }
        }
        UiNode::List { items, .. } => items.len() as u32,
        UiNode::Table { rows, .. } => rows.len() as u32 + 1,
        UiNode::Badge { .. }
        | UiNode::Divider { .. }
        | UiNode::Progress { .. }
        | UiNode::Input { .. } => 1,
        UiNode::Spacer { .. } => 0,
    }
}

fn row_gap(node: &UiNode) -> u16 {
    match node {
        UiNode::Row { gap, .. } | UiNode::Column { gap, .. } => *gap,
        _ => 0,
    }
}

/// Sizes along `axis` for `children` in `total` cells with `gap` between
/// them: fixed children their natural size (`natural`), flexible ones what
/// is left by weight (the remainder to the first); never more than
/// `total` together with the gaps, the later children cut first.
fn shares(
    children: &[UiNode],
    total: u16,
    axis: Axis,
    natural: impl Fn(&UiNode) -> u32,
    gap: u16,
) -> Vec<u16> {
    let gaps = u32::from(gap).saturating_mul(children.len().saturating_sub(1) as u32);
    let weights: Vec<u32> = children.iter().map(|c| flex(c, axis)).collect();
    let fixed: u32 = children
        .iter()
        .zip(&weights)
        .filter(|(_, w)| **w == 0)
        .map(|(c, _)| natural(c))
        .fold(0u32, u32::saturating_add);
    let left = u32::from(total).saturating_sub(fixed.saturating_add(gaps));
    let weight: u64 = weights.iter().map(|&w| u64::from(w)).sum();
    let mut sizes: Vec<u32> = children
        .iter()
        .zip(&weights)
        .map(|(c, &w)| {
            if w == 0 {
                natural(c)
            } else {
                (u64::from(left) * u64::from(w) / weight.max(1)) as u32
            }
        })
        .collect();
    if weight > 0 {
        let given: u32 = sizes
            .iter()
            .zip(&weights)
            .filter(|(_, w)| **w > 0)
            .map(|(s, _)| *s)
            .sum();
        if let Some(i) = weights.iter().position(|&w| w > 0) {
            sizes[i] += left - given;
        }
    }
    // Cut to what there is, in order.
    let mut room = u32::from(total);
    sizes
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            let s = s.min(room);
            room -= s;
            if i + 1 < children.len() {
                room = room.saturating_sub(u32::from(gap));
            }
            s as u16
        })
        .collect()
}

/// Lays `node` out in `rect` (inside the layout's rectangle).
fn place(node: &UiNode, rect: Rect, focused: Option<&str>, out: &mut UiLayout) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    match node {
        UiNode::Row { gap, children } => {
            let widths = shares(children, rect.width, Axis::Across, natural_width, *gap);
            let mut x = rect.x;
            for (child, w) in children.iter().zip(widths) {
                if x >= right(rect) {
                    break;
                }
                let w = w.min(right(rect) - x);
                place(
                    child,
                    Rect {
                        x,
                        width: w,
                        ..rect
                    },
                    focused,
                    out,
                );
                x = x.saturating_add(w).saturating_add(*gap).min(right(rect));
            }
        }
        UiNode::Column { gap, children } => {
            let width = rect.width;
            let heights = shares(
                children,
                rect.height,
                Axis::Down,
                |c| natural_height(c, width),
                *gap,
            );
            let mut y = rect.y;
            for (child, h) in children.iter().zip(heights) {
                if y >= bottom(rect) {
                    break;
                }
                let h = h.min(bottom(rect) - y);
                place(
                    child,
                    Rect {
                        y,
                        height: h,
                        ..rect
                    },
                    focused,
                    out,
                );
                y = y.saturating_add(h).saturating_add(*gap).min(bottom(rect));
            }
        }
        UiNode::Text { spans, wrap } => {
            let rows = if *wrap {
                wrapped(spans, rect.width)
            } else {
                lines(spans)
            };
            for (line, y) in rows.iter().zip(rect.y..bottom(rect)) {
                let mut x = rect.x;
                for (text, style) in line {
                    x += text_op(out, x, y, right(rect), text, Role::Text, *style);
                }
            }
        }
        UiNode::List {
            items,
            selected,
            scroll,
            ..
        } => {
            let start = window(items.len(), *selected, *scroll, rect.height);
            for (i, y) in (start..items.len()).zip(rect.y..bottom(rect)) {
                let role = if i == *selected {
                    out.ops.push(DrawOp::Fill {
                        rect: Rect {
                            y,
                            height: 1,
                            ..rect
                        },
                        role: Role::Selected,
                    });
                    Role::Selected
                } else {
                    Role::Text
                };
                let mut x = rect.x;
                for s in &items[i].spans {
                    x += text_op(
                        out,
                        x,
                        y,
                        right(rect),
                        &s.text,
                        role.clone(),
                        SpanStyle::of(s),
                    );
                }
            }
        }
        UiNode::Table {
            headers,
            rows,
            selected,
            ..
        } => {
            let natural = column_widths(headers, rows);
            // Columns in order, two cells apart, the last one taking the
            // rest of the width.
            let mut columns = Vec::with_capacity(natural.len());
            let mut x = rect.x;
            for (i, &w) in natural.iter().enumerate() {
                if x >= right(rect) {
                    break;
                }
                let room = right(rect) - x;
                let w = if i + 1 == natural.len() {
                    room
                } else {
                    (w.min(u32::from(room))) as u16
                };
                columns.push((x, w));
                x = x.saturating_add(w).saturating_add(2).min(right(rect));
            }
            let cell = |out: &mut UiLayout, y: u16, cells: &[CompactString], role: Role| {
                for (&(x, w), text) in columns.iter().zip(cells) {
                    text_op(out, x, y, x + w, text, role.clone(), None);
                }
            };
            cell(out, rect.y, headers, Role::Accent);
            let body = Rect {
                y: rect.y + 1,
                height: rect.height - 1,
                ..rect
            };
            let start = window(rows.len(), *selected, 0, body.height);
            for (i, y) in (start..rows.len()).zip(body.y..bottom(body)) {
                let role = if i == *selected {
                    out.ops.push(DrawOp::Fill {
                        rect: Rect {
                            y,
                            height: 1,
                            ..rect
                        },
                        role: Role::Selected,
                    });
                    Role::Selected
                } else {
                    Role::Text
                };
                cell(out, y, &rows[i].cells, role);
            }
        }
        UiNode::Badge { label, scope } => {
            let mut text = CompactString::with_capacity(label.len() + 2);
            text.push(' ');
            text.push_str(label);
            text.push(' ');
            text_op(
                out,
                rect.x,
                rect.y,
                right(rect),
                &text,
                Role::Badge(scope.clone()),
                None,
            );
        }
        UiNode::Divider { title } => {
            let (x, y, end) = (rect.x, rect.y, right(rect));
            match title {
                Some(t) if rect.width > 4 => {
                    repeat_op(out, x, y, 2, '─', Role::Border);
                    let mut at = x + 2;
                    at += text_op(out, at, y, end, " ", Role::Border, None);
                    at += text_op(out, at, y, end, t, Role::Accent, None);
                    at += text_op(out, at, y, end, " ", Role::Border, None);
                    repeat_op(out, at, y, end - at, '─', Role::Border);
                }
                _ => repeat_op(out, x, y, rect.width, '─', Role::Border),
            }
        }
        UiNode::Progress { fraction, label } => {
            let f = if fraction.is_nan() {
                0.0
            } else {
                fraction.clamp(0.0, 1.0)
            };
            let label = match label {
                Some(l) => l.clone(),
                None => compact_str::format_compact!("{:>3}%", (f * 100.0).round() as u32),
            };
            let label_w = width_of(&label).min(u32::from(rect.width)) as u16;
            let bar = rect.width.saturating_sub(label_w.saturating_add(1));
            let filled = ((f * f32::from(bar)).round() as u16).min(bar);
            repeat_op(out, rect.x, rect.y, filled, '█', Role::Bar);
            repeat_op(out, rect.x + filled, rect.y, bar - filled, '░', Role::Muted);
            let at = if bar > 0 { rect.x + bar + 1 } else { rect.x };
            text_op(out, at, rect.y, right(rect), &label, Role::Text, None);
        }
        UiNode::Input {
            id,
            value,
            placeholder,
            ..
        } => {
            let line = Rect { height: 1, ..rect };
            out.ops.push(DrawOp::Fill {
                rect: line,
                role: Role::Input,
            });
            // One cell after the text for the cursor.
            let room = rect.width.saturating_sub(1);
            let used = if value.is_empty() {
                text_op(
                    out,
                    rect.x,
                    rect.y,
                    right(rect),
                    placeholder,
                    Role::Muted,
                    None,
                );
                0
            } else {
                let (text, w) = fit_tail(value, room);
                if w > 0 {
                    out.ops.push(DrawOp::Text {
                        x: rect.x,
                        y: rect.y,
                        width: w,
                        text,
                        role: Role::Input,
                        span: None,
                    });
                }
                w
            };
            if focused == Some(id.as_str()) {
                out.cursor = Some(((rect.x + used).min(right(rect) - 1), rect.y));
            }
        }
        UiNode::Spacer { .. } => {}
    }
}

/// The first row shown of `len` rows in `height`: from `scroll`, moved
/// as little as keeps `selected` in view.
fn window(len: usize, selected: usize, scroll: usize, height: u16) -> usize {
    let h = usize::from(height).max(1);
    let mut start = scroll.min(len.saturating_sub(h));
    let selected = selected.min(len.saturating_sub(1));
    if selected < start {
        start = selected;
    } else if selected >= start + h {
        start = selected + 1 - h;
    }
    start
}

/// Each column's natural width: its widest cell or header.
fn column_widths(headers: &[CompactString], rows: &[super::TableRow]) -> Vec<u32> {
    let n = rows
        .iter()
        .map(|r| r.cells.len())
        .max()
        .unwrap_or(0)
        .max(headers.len());
    let mut widths = vec![0u32; n];
    for (i, h) in headers.iter().enumerate() {
        widths[i] = widths[i].max(width_of(h));
    }
    for r in rows {
        for (i, c) in r.cells.iter().enumerate() {
            widths[i] = widths[i].max(width_of(c));
        }
    }
    widths
}

/// A line of text: its pieces and their styles.
type Line<'a> = Vec<(&'a str, Option<SpanStyle>)>;

/// `spans` cut into lines at `\n`.
fn lines(spans: &[StatusSpan]) -> Vec<Line<'_>> {
    let mut out: Vec<Line<'_>> = vec![Vec::new()];
    for s in spans {
        let style = SpanStyle::of(s);
        for (i, piece) in s.text.split('\n').enumerate() {
            if i > 0 {
                out.push(Vec::new());
            }
            if !piece.is_empty() {
                out.last_mut()
                    .expect("one line at least")
                    .push((piece, style));
            }
        }
    }
    if out.len() == 1 && out[0].is_empty() {
        out.clear();
    }
    out
}

/// `spans` cut into lines at `\n` and before a grapheme that would pass
/// `width` cells (after the last space on the line, if there is one).
fn wrapped(spans: &[StatusSpan], width: u16) -> Vec<Line<'_>> {
    let width = u32::from(width.max(1));
    let mut out = Vec::new();
    for line in lines(spans) {
        let mut current: Line<'_> = Vec::new();
        let mut used = 0u32;
        for (text, style) in line {
            let mut from = 0;
            let mut iter = text.grapheme_indices(true).peekable();
            while let Some((i, g)) = iter.next() {
                let c = u32::from(cells(g));
                if used + c > width && used > 0 {
                    if from < i {
                        current.push((&text[from..i], style));
                    }
                    // Break after the line's last space, if there is one.
                    let carry = split_at_space(&mut current);
                    out.push(std::mem::take(&mut current));
                    used = carry.iter().map(|(t, _)| width_of(t)).sum();
                    current = carry;
                    from = i;
                }
                used += c;
                if iter.peek().is_none() {
                    current.push((&text[from..], style));
                }
            }
        }
        out.push(current);
    }
    out
}

/// Takes from `line` what follows its last space (moved to the next
/// line), unless that is all of it.
fn split_at_space<'a>(line: &mut Line<'a>) -> Line<'a> {
    for p in (0..line.len()).rev() {
        let (text, style) = line[p];
        if let Some(at) = text.rfind(' ') {
            let tail = &text[at + 1..];
            let mut carry: Line<'a> = Vec::new();
            if !tail.is_empty() {
                carry.push((tail, style));
            }
            carry.extend(line.drain(p + 1..));
            line[p] = (&text[..=at], style);
            return carry;
        }
    }
    Vec::new()
}

#[cfg(test)]
pub(super) fn wrap_for_tests(spans: &[StatusSpan], width: u16) -> Vec<String> {
    wrapped(spans, width)
        .into_iter()
        .map(|l| l.into_iter().map(|(t, _)| t).collect())
        .collect()
}
