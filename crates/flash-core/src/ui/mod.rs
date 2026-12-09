//! Declarative plugin UI (ADR-020): a plugin describes what a panel shows
//! as a tree of widgets, and the core lays it out, draws it and turns keys
//! on it into events for the plugin.
//!
//! The tree is data: rows and columns of text, lists, tables, badges,
//! dividers, progress bars, inputs and spacers. A plugin sends a whole tree
//! (`core.ui`'s `open_surface` and `update_surface`); the core keeps it in
//! a [`UiSurface`], lays it out for the panel's rectangle with
//! [`layout`] (pure, memoized on the rectangle and the surface's
//! revision), and answers keys on the focused widget (moving a list's
//! selection, typing into an input) itself, telling the owner with a
//! [`UiEvent`]. The renderer draws the layout's [`DrawOp`]s with theme
//! styles; it never sees the tree.
//!
//! Bounds (12c rule: a plugin's call is bounded): a tree nests at most
//! [`MAX_UI_DEPTH`] levels and holds at most [`MAX_UI_NODES`] nodes, list
//! items and table rows together; a text or item at most
//! [`MAX_UI_SPANS`] spans; all its strings at most [`MAX_UI_TEXT`] bytes.
//! Through a service a tree is also bounded by the value depth
//! ([`MAX_SERVICE_DEPTH`]): each level of nesting is a map and a list.
//!
//! [`MAX_SERVICE_DEPTH`]: crate::service::MAX_SERVICE_DEPTH

mod layout;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;

use compact_str::CompactString;

use crate::editor::{ColorSpec, Owner, Rect, StatusSpan};
use crate::service::ServiceValue;

pub use layout::{DrawOp, Role, SpanStyle, UiLayout, layout};

/// Levels a tree nests, at most (the root is level 1).
pub const MAX_UI_DEPTH: usize = 32;
/// Nodes, list items and table rows in a tree, at most.
pub const MAX_UI_NODES: usize = 4096;
/// Spans in one text or list item, at most.
pub const MAX_UI_SPANS: usize = 64;
/// Bytes of text in a tree's strings, at most.
pub const MAX_UI_TEXT: usize = 1 << 20;

/// A widget, or a container of them.
#[derive(Debug, Clone, PartialEq)]
pub enum UiNode {
    /// Children side by side, `gap` columns apart.
    Row { gap: u16, children: Vec<UiNode> },
    /// Children stacked, `gap` rows apart.
    Column { gap: u16, children: Vec<UiNode> },
    /// Styled text; lines break at `\n`, and at the width if `wrap`.
    Text { spans: Vec<StatusSpan>, wrap: bool },
    /// Items one per row, `selected` highlighted and kept in view, from
    /// `scroll` if that shows it.
    List {
        id: CompactString,
        items: Vec<ListItem>,
        selected: usize,
        scroll: usize,
    },
    /// A header row and rows of cells, `selected` highlighted.
    Table {
        id: CompactString,
        headers: Vec<CompactString>,
        rows: Vec<TableRow>,
        selected: usize,
    },
    /// A short label in a theme scope's style (`diagnostic.error`).
    Badge {
        label: CompactString,
        scope: CompactString,
    },
    /// A horizontal rule, with a title in it if given.
    Divider { title: Option<CompactString> },
    /// A bar `fraction` (0 to 1) full, and a label (else a percentage).
    Progress {
        fraction: f32,
        label: Option<CompactString>,
    },
    /// One line of text the user types into while it has the focus.
    Input {
        id: CompactString,
        value: String,
        placeholder: CompactString,
        /// Takes the focus when the surface opens.
        focused: bool,
    },
    /// Empty space, shared with other flexible children by weight.
    Spacer { flex: u16 },
}

/// A list's item: `key` is the plugin's, given back in events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub key: CompactString,
    pub spans: Vec<StatusSpan>,
    /// Given back when the item is activated.
    pub action_id: Option<CompactString>,
}

/// A table's row: `key` is the plugin's, given back in events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRow {
    pub key: CompactString,
    pub cells: Vec<CompactString>,
    pub action_id: Option<CompactString>,
}

/// What the user did on a surface, for its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEvent {
    /// A list's or table's selection moved to `index` (item `key`).
    Select {
        widget_id: CompactString,
        key: CompactString,
        index: usize,
    },
    /// A list's or table's selected item was activated (`ret`).
    Activate {
        widget_id: CompactString,
        key: CompactString,
        index: usize,
    },
    /// An input's text changed.
    InputChanged {
        widget_id: CompactString,
        value: String,
    },
    /// `ret` in an input.
    InputSubmit {
        widget_id: CompactString,
        value: String,
    },
    /// A key no widget took, by name (`C-x`, `f`).
    Key { key: CompactString },
    /// The surface closed (the user closed it, or its owner did not).
    Closed,
}

impl UiEvent {
    /// The event's name, as plugins see it in `type`.
    pub fn name(&self) -> &'static str {
        match self {
            UiEvent::Select { .. } => "select",
            UiEvent::Activate { .. } => "activate",
            UiEvent::InputChanged { .. } => "input_changed",
            UiEvent::InputSubmit { .. } => "input_submit",
            UiEvent::Key { .. } => "key",
            UiEvent::Closed => "closed",
        }
    }

    /// As plugins get it: `{type, widget?, key?, index?, value?,
    /// action?}`, with `panel` (the surface's panel, as a number) and
    /// `action` (an activated item's `action_id`) added by the caller.
    pub fn to_json(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        m.insert("type".into(), self.name().into());
        match self {
            UiEvent::Select {
                widget_id,
                key,
                index,
            }
            | UiEvent::Activate {
                widget_id,
                key,
                index,
            } => {
                m.insert("widget".into(), widget_id.as_str().into());
                m.insert("key".into(), key.as_str().into());
                m.insert("index".into(), (*index).into());
            }
            UiEvent::InputChanged { widget_id, value }
            | UiEvent::InputSubmit { widget_id, value } => {
                m.insert("widget".into(), widget_id.as_str().into());
                m.insert("value".into(), value.as_str().into());
            }
            UiEvent::Key { key } => {
                m.insert("key".into(), key.as_str().into());
            }
            UiEvent::Closed => {}
        }
        serde_json::Value::Object(m)
    }
}

/// Why a tree was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiError {
    /// Nested past [`MAX_UI_DEPTH`].
    TooDeep,
    /// More than [`MAX_UI_NODES`] nodes, items and rows.
    TooMany,
    /// More than [`MAX_UI_SPANS`] spans somewhere, or [`MAX_UI_TEXT`]
    /// bytes of text.
    TooLong,
    /// Not a tree: what is wrong where.
    Invalid(String),
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UiError::TooDeep => write!(f, "a UI tree nests at most {MAX_UI_DEPTH} levels"),
            UiError::TooMany => write!(
                f,
                "a UI tree holds at most {MAX_UI_NODES} nodes, items and rows"
            ),
            UiError::TooLong => write!(
                f,
                "at most {MAX_UI_SPANS} spans a text and {MAX_UI_TEXT} bytes of text a tree"
            ),
            UiError::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for UiError {}

impl UiNode {
    /// The node's children (none for a widget).
    pub fn children(&self) -> &[UiNode] {
        match self {
            UiNode::Row { children, .. } | UiNode::Column { children, .. } => children,
            _ => &[],
        }
    }

    /// The id of a list, table or input: the widgets that take keys.
    pub fn widget_id(&self) -> Option<&str> {
        match self {
            UiNode::List { id, .. } | UiNode::Table { id, .. } | UiNode::Input { id, .. } => {
                Some(id)
            }
            _ => None,
        }
    }

    /// Checks the bounds; O(nodes), no recursion.
    pub fn validate(&self) -> Result<(), UiError> {
        let mut count = 0usize;
        let mut text = 0usize;
        let mut stack: Vec<(&UiNode, usize)> = vec![(self, 1)];
        while let Some((node, depth)) = stack.pop() {
            if depth > MAX_UI_DEPTH {
                return Err(UiError::TooDeep);
            }
            count += 1;
            let spans = |spans: &[StatusSpan], text: &mut usize| {
                *text += spans.iter().map(|s| s.text.len()).sum::<usize>();
                spans.len() <= MAX_UI_SPANS
            };
            let fits = match node {
                UiNode::Row { children, .. } | UiNode::Column { children, .. } => {
                    stack.extend(children.iter().map(|c| (c, depth + 1)));
                    true
                }
                UiNode::Text { spans: s, .. } => spans(s, &mut text),
                UiNode::List { id, items, .. } => {
                    count += items.len();
                    text += id.len();
                    items.iter().all(|i| {
                        text += i.key.len() + i.action_id.as_ref().map_or(0, |a| a.len());
                        spans(&i.spans, &mut text)
                    })
                }
                UiNode::Table {
                    id, headers, rows, ..
                } => {
                    count += rows.len();
                    text += id.len() + headers.iter().map(|h| h.len()).sum::<usize>();
                    for r in rows {
                        text += r.key.len()
                            + r.action_id.as_ref().map_or(0, |a| a.len())
                            + r.cells.iter().map(|c| c.len()).sum::<usize>();
                    }
                    headers.len() <= MAX_UI_SPANS
                        && rows.iter().all(|r| r.cells.len() <= MAX_UI_SPANS)
                }
                UiNode::Badge { label, scope } => {
                    text += label.len() + scope.len();
                    true
                }
                UiNode::Divider { title } | UiNode::Progress { label: title, .. } => {
                    text += title.as_ref().map_or(0, |t| t.len());
                    true
                }
                UiNode::Input {
                    id,
                    value,
                    placeholder,
                    ..
                } => {
                    text += id.len() + value.len() + placeholder.len();
                    true
                }
                UiNode::Spacer { .. } => true,
            };
            if count > MAX_UI_NODES {
                return Err(UiError::TooMany);
            }
            if !fits || text > MAX_UI_TEXT {
                return Err(UiError::TooLong);
            }
        }
        Ok(())
    }

    /// Lists, tables and inputs in tree order.
    pub fn widgets(&self) -> Vec<&UiNode> {
        let mut out = Vec::new();
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            if node.widget_id().is_some() {
                out.push(node);
            }
            stack.extend(node.children().iter().rev());
        }
        out
    }

    /// The list, table or input `id` (the first, if ids repeat).
    pub fn widget_mut(&mut self, id: &str) -> Option<&mut UiNode> {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            if node.widget_id() == Some(id) {
                return Some(node);
            }
            match node {
                UiNode::Row { children, .. } | UiNode::Column { children, .. } => {
                    stack.extend(children.iter_mut().rev());
                }
                _ => {}
            }
        }
        None
    }

    /// A tree from a service value (see the docs of `core.ui`): a map with
    /// a `type` and the type's fields. Checked against the bounds.
    pub fn from_value(v: &ServiceValue) -> Result<UiNode, UiError> {
        let mut budget = Budget { nodes: 0, text: 0 };
        let node = parse(v, 1, &mut budget)?;
        node.validate()?;
        Ok(node)
    }
}

/// What a parse has used so far, so a huge value is refused early.
struct Budget {
    nodes: usize,
    text: usize,
}

impl Budget {
    fn node(&mut self, n: usize) -> Result<(), UiError> {
        self.nodes += n;
        if self.nodes > MAX_UI_NODES {
            return Err(UiError::TooMany);
        }
        Ok(())
    }

    fn text(&mut self, s: &str) -> Result<CompactString, UiError> {
        self.text += s.len();
        if self.text > MAX_UI_TEXT {
            return Err(UiError::TooLong);
        }
        Ok(CompactString::from(s))
    }
}

type Fields = BTreeMap<CompactString, ServiceValue>;

fn invalid(m: impl Into<String>) -> UiError {
    UiError::Invalid(m.into())
}

fn str_field(map: &Fields, name: &str, b: &mut Budget) -> Result<Option<CompactString>, UiError> {
    match map.get(name) {
        None | Some(ServiceValue::Null) => Ok(None),
        Some(ServiceValue::Str(s)) => b.text(s).map(Some),
        Some(_) => Err(invalid(format!("`{name}` is a string"))),
    }
}

fn int_field(map: &Fields, name: &str) -> Result<Option<i64>, UiError> {
    match map.get(name) {
        None | Some(ServiceValue::Null) => Ok(None),
        Some(ServiceValue::Int(i)) => Ok(Some(*i)),
        Some(ServiceValue::Float(f)) if f.fract() == 0.0 && f.is_finite() => Ok(Some(*f as i64)),
        Some(_) => Err(invalid(format!("`{name}` is an integer"))),
    }
}

fn bool_field(map: &Fields, name: &str) -> Result<bool, UiError> {
    match map.get(name) {
        None | Some(ServiceValue::Null) => Ok(false),
        Some(ServiceValue::Bool(b)) => Ok(*b),
        Some(_) => Err(invalid(format!("`{name}` is a boolean"))),
    }
}

fn count(i: Option<i64>, max: u64) -> usize {
    i.map_or(0, |i| i.clamp(0, max as i64) as usize)
}

fn list_field<'a>(map: &'a Fields, name: &str) -> Result<&'a [ServiceValue], UiError> {
    match map.get(name) {
        None | Some(ServiceValue::Null) => Ok(&[]),
        Some(ServiceValue::List(items)) => Ok(items),
        Some(_) => Err(invalid(format!("`{name}` is a list"))),
    }
}

fn color(v: &ServiceValue) -> Result<Option<ColorSpec>, UiError> {
    let bad = || invalid("a color is \"#rrggbb\", \"reset\" or 0 to 255");
    match v {
        ServiceValue::Null => Ok(None),
        ServiceValue::Int(i) => u8::try_from(*i)
            .map(|index| Some(ColorSpec::Indexed { index }))
            .map_err(|_| bad()),
        ServiceValue::Str(s) if s.as_str() == "reset" => Ok(Some(ColorSpec::Reset)),
        ServiceValue::Str(s) => {
            let hex = s
                .strip_prefix('#')
                .filter(|h| h.len() == 6)
                .ok_or_else(bad)?;
            let n = u32::from_str_radix(hex, 16).map_err(|_| bad())?;
            Ok(Some(ColorSpec::Rgb {
                r: (n >> 16) as u8,
                g: (n >> 8) as u8,
                b: n as u8,
            }))
        }
        _ => Err(bad()),
    }
}

/// A span: a string, or `{text, fg?, bg?, bold?, dim?, italic?,
/// underline?, reverse?}`.
fn span(v: &ServiceValue, b: &mut Budget) -> Result<StatusSpan, UiError> {
    match v {
        ServiceValue::Str(s) => Ok(StatusSpan::plain(b.text(s)?.as_str())),
        ServiceValue::Map(m) => Ok(StatusSpan {
            text: str_field(m, "text", b)?.unwrap_or_default().into(),
            fg: color(m.get("fg").unwrap_or(&ServiceValue::Null))?,
            bg: color(m.get("bg").unwrap_or(&ServiceValue::Null))?,
            bold: bool_field(m, "bold")?,
            dim: bool_field(m, "dim")?,
            italic: bool_field(m, "italic")?,
            underline: bool_field(m, "underline")?,
            reverse: bool_field(m, "reverse")?,
        }),
        _ => Err(invalid("a span is a string or a map")),
    }
}

/// `spans = [..]`, else `text = ".."`.
fn spans_of(m: &Fields, b: &mut Budget) -> Result<Vec<StatusSpan>, UiError> {
    let list = list_field(m, "spans")?;
    if list.len() > MAX_UI_SPANS {
        return Err(UiError::TooLong);
    }
    if list.is_empty() {
        return Ok(str_field(m, "text", b)?
            .map(|t| vec![StatusSpan::plain(t.as_str())])
            .unwrap_or_default());
    }
    list.iter().map(|s| span(s, b)).collect()
}

fn required_id(m: &Fields, what: &str, b: &mut Budget) -> Result<CompactString, UiError> {
    str_field(m, "id", b)?
        .filter(|id| !id.is_empty())
        .ok_or_else(|| invalid(format!("a {what} needs an `id`")))
}

fn parse(v: &ServiceValue, depth: usize, b: &mut Budget) -> Result<UiNode, UiError> {
    if depth > MAX_UI_DEPTH {
        return Err(UiError::TooDeep);
    }
    b.node(1)?;
    let ServiceValue::Map(m) = v else {
        return Err(invalid("a UI node is a map with a `type`"));
    };
    let kind = m
        .get("type")
        .and_then(ServiceValue::as_str)
        .ok_or_else(|| invalid("a UI node needs a `type`"))?;
    let gap = || int_field(m, "gap").map(|g| count(g, u64::from(u16::MAX)) as u16);
    Ok(match kind {
        "row" | "column" => {
            let gap = gap()?;
            let children = list_field(m, "children")?
                .iter()
                .map(|c| parse(c, depth + 1, b))
                .collect::<Result<Vec<_>, _>>()?;
            if kind == "row" {
                UiNode::Row { gap, children }
            } else {
                UiNode::Column { gap, children }
            }
        }
        "text" => UiNode::Text {
            spans: spans_of(m, b)?,
            wrap: bool_field(m, "wrap")?,
        },
        "list" => {
            let id = required_id(m, "list", b)?;
            let raw = list_field(m, "items")?;
            b.node(raw.len())?;
            let items = raw
                .iter()
                .map(|item| match item {
                    ServiceValue::Str(s) => {
                        let t = b.text(s)?;
                        Ok(ListItem {
                            key: t.clone(),
                            spans: vec![StatusSpan::plain(t.as_str())],
                            action_id: None,
                        })
                    }
                    ServiceValue::Map(im) => {
                        let spans = spans_of(im, b)?;
                        let key = match str_field(im, "key", b)? {
                            Some(k) => k,
                            None => spans.iter().map(|s| s.text.as_str()).collect(),
                        };
                        Ok(ListItem {
                            key,
                            spans,
                            action_id: str_field(im, "action", b)?,
                        })
                    }
                    _ => Err(invalid("a list item is a string or a map")),
                })
                .collect::<Result<Vec<_>, UiError>>()?;
            UiNode::List {
                id,
                items,
                selected: count(int_field(m, "selected")?, u64::MAX >> 1),
                scroll: count(int_field(m, "scroll")?, u64::MAX >> 1),
            }
        }
        "table" => {
            let id = required_id(m, "table", b)?;
            let headers = list_field(m, "headers")?
                .iter()
                .map(|h| {
                    h.as_str()
                        .ok_or_else(|| invalid("a table header is a string"))
                        .and_then(|h| b.text(h))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let raw = list_field(m, "rows")?;
            b.node(raw.len())?;
            let cells_of = |cells: &[ServiceValue], b: &mut Budget| {
                if cells.len() > MAX_UI_SPANS {
                    return Err(UiError::TooLong);
                }
                cells
                    .iter()
                    .map(|c| match c {
                        ServiceValue::Str(s) => b.text(s),
                        ServiceValue::Int(i) => b.text(&i.to_string()),
                        ServiceValue::Float(f) => b.text(&f.to_string()),
                        ServiceValue::Bool(v) => b.text(if *v { "true" } else { "false" }),
                        ServiceValue::Null => Ok(CompactString::default()),
                        _ => Err(invalid("a table cell is a string or a number")),
                    })
                    .collect::<Result<Vec<_>, _>>()
            };
            let rows = raw
                .iter()
                .map(|row| match row {
                    ServiceValue::List(cells) => {
                        let cells = cells_of(cells, b)?;
                        Ok(TableRow {
                            key: cells.first().cloned().unwrap_or_default(),
                            cells,
                            action_id: None,
                        })
                    }
                    ServiceValue::Map(rm) => {
                        let cells = cells_of(list_field(rm, "cells")?, b)?;
                        Ok(TableRow {
                            key: match str_field(rm, "key", b)? {
                                Some(k) => k,
                                None => cells.first().cloned().unwrap_or_default(),
                            },
                            cells,
                            action_id: str_field(rm, "action", b)?,
                        })
                    }
                    _ => Err(invalid("a table row is a list of cells or a map")),
                })
                .collect::<Result<Vec<_>, UiError>>()?;
            UiNode::Table {
                id,
                headers,
                rows,
                selected: count(int_field(m, "selected")?, u64::MAX >> 1),
            }
        }
        "badge" => UiNode::Badge {
            label: str_field(m, "label", b)?.unwrap_or_default(),
            scope: str_field(m, "scope", b)?.unwrap_or_else(|| "ui.text".into()),
        },
        "divider" => UiNode::Divider {
            title: str_field(m, "title", b)?,
        },
        "progress" => UiNode::Progress {
            fraction: match m.get("fraction") {
                None | Some(ServiceValue::Null) => 0.0,
                Some(ServiceValue::Int(i)) => *i as f32,
                Some(ServiceValue::Float(f)) => *f as f32,
                Some(_) => return Err(invalid("`fraction` is a number")),
            },
            label: str_field(m, "label", b)?,
        },
        "input" => UiNode::Input {
            id: required_id(m, "input", b)?,
            value: str_field(m, "value", b)?.unwrap_or_default().into(),
            placeholder: str_field(m, "placeholder", b)?.unwrap_or_default(),
            focused: bool_field(m, "focused")?,
        },
        "spacer" => UiNode::Spacer {
            flex: match int_field(m, "flex")? {
                None => 1,
                some => count(some, u64::from(u16::MAX)) as u16,
            },
        },
        other => return Err(invalid(format!("no UI node type {other:?}"))),
    })
}

/// A plugin's tree on a panel, and what the core keeps of it: the
/// revision (one more per change, by the plugin or a key), the focused
/// widget, and the last layout.
#[derive(Debug, Clone)]
pub struct UiSurface {
    pub owner: Owner,
    pub tree: UiNode,
    pub revision: u64,
    pub focused_widget: Option<CompactString>,
    /// The layout for `(rect, revision)`.
    cache: Option<(Rect, u64, UiLayout)>,
}

impl UiSurface {
    /// `tree` (already checked) for `owner`, the focus on its input marked
    /// `focused`, else its first list, table or input.
    pub fn new(owner: Owner, tree: UiNode) -> UiSurface {
        let mut s = UiSurface {
            owner,
            tree,
            revision: 1,
            focused_widget: None,
            cache: None,
        };
        s.focused_widget = s.default_focus();
        s
    }

    fn default_focus(&self) -> Option<CompactString> {
        let widgets = self.tree.widgets();
        widgets
            .iter()
            .find(|w| matches!(w, UiNode::Input { focused: true, .. }))
            .or(widgets.first())
            .and_then(|w| w.widget_id())
            .map(CompactString::from)
    }

    /// Replaces the tree; the focus stays on its widget if the new tree
    /// still has it.
    pub fn set_tree(&mut self, tree: UiNode) {
        self.tree = tree;
        self.revision += 1;
        let kept = self.focused_widget.as_deref().is_some_and(|id| {
            self.tree
                .widgets()
                .iter()
                .any(|w| w.widget_id() == Some(id))
        });
        if !kept {
            self.focused_widget = self.default_focus();
        }
    }

    /// Marks a change made in place (a key on a widget).
    pub fn touch(&mut self) {
        self.revision += 1;
    }

    /// The layout for `rect`: computed if the rectangle or the revision
    /// changed since the last, else the last.
    pub fn layout(&mut self, rect: Rect) -> &UiLayout {
        let fresh = matches!(&self.cache, Some((r, rev, _)) if *r == rect && *rev == self.revision);
        if !fresh {
            let l = layout(&self.tree, rect, self.focused_widget.as_deref());
            self.cache = Some((rect, self.revision, l));
        }
        &self.cache.as_ref().expect("laid out above").2
    }

    /// The last layout, if it is for `rect` and this revision.
    pub fn cached(&self, rect: Rect) -> Option<&UiLayout> {
        match &self.cache {
            Some((r, rev, l)) if *r == rect && *rev == self.revision => Some(l),
            _ => None,
        }
    }
}
