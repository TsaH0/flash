//! Declarative UI surfaces (ADR-020) through the core's `core.ui`
//! service: describe a panel as a tree of widgets, and get what the user
//! does on it as events.
//!
//! ```ignore
//! use flash_wasm_sdk::ui::{self, Event};
//!
//! #[unsafe(no_mangle)]
//! pub extern "C" fn flash_init() -> i32 {
//!     let tree = ui::column(0, vec![
//!         ui::divider(Some("Files")),
//!         ui::list("files", vec![ui::item("a", "alpha").action("open")], 0),
//!         ui::badge("1 file", "diagnostic.info"),
//!     ]);
//!     ui::open_surface(&ui::Surface::float("Demo"), tree).map_or(1, |_| 0)
//! }
//!
//! #[unsafe(no_mangle)]
//! pub extern "C" fn flash_on_ui(ptr: i32, len: i32) -> i32 {
//!     if let Some(Event { panel, kind, .. }) = ui::event(ptr, len)
//!         && kind == "activate"
//!     {
//!         let _ = ui::update_surface(panel, ui::text("opened"));
//!     }
//!     0
//! }
//! ```
//!
//! The module's `flash_on_ui(ptr, len) -> i32` export, if it has one, is
//! given each event of its surfaces as JSON (see [`Event`]).

use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::service::{self, Outcome, Value};

/// Where a surface shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    spec: serde_json::Map<String, Json>,
}

impl Surface {
    /// A float over the text area.
    pub fn float(title: &str) -> Surface {
        let mut spec = serde_json::Map::new();
        spec.insert("kind".into(), "float".into());
        spec.insert("title".into(), title.into());
        Surface { spec }
    }

    /// A dock on `side` (`bottom`, `left`, `right`), `size` deep: cells
    /// (`json!(12)`) or a percentage (`json!("30%")`).
    pub fn dock(side: &str, size: Json, title: &str) -> Surface {
        let mut s = Surface::float(title);
        s.spec.insert("kind".into(), "dock".into());
        s.spec.insert("side".into(), side.into());
        let along = if side == "bottom" { "height" } else { "width" };
        s.spec.insert(along.into(), size);
        s
    }

    /// Text after the title in the top border.
    pub fn header(mut self, header: &str) -> Surface {
        self.spec.insert("header".into(), header.into());
        self
    }

    /// Text in a float's bottom border.
    pub fn footer(mut self, footer: &str) -> Surface {
        self.spec.insert("footer".into(), footer.into());
        self
    }

    /// Whether it takes the keys when it opens (it does unless told).
    pub fn focus(mut self, focus: bool) -> Surface {
        self.spec.insert("focus".into(), focus.into());
        self
    }
}

fn call(method: &str, args: &[Value]) -> Result<Value, String> {
    match service::call("core.ui", 1, method, args) {
        Ok(Outcome::Ready(v)) => Ok(v),
        Ok(Outcome::Pending(_)) => Err("core.ui answered later".into()),
        Err(e) => Err(e.message),
    }
}

fn tree_value(tree: &Json) -> Result<Value, String> {
    Value::from_json(tree).ok_or_else(|| "a malformed tree".to_string())
}

/// Opens `tree` on a new panel: the panel's number.
pub fn open_surface(surface: &Surface, tree: Json) -> Result<u64, String> {
    let mut spec = surface.spec.clone();
    spec.insert("tree".into(), tree);
    match call("open_surface", &[tree_value(&Json::Object(spec))?])? {
        Value::Panel(p) => Ok(p),
        other => Err(format!("open_surface answered {other:?}")),
    }
}

/// Replaces surface `panel`'s tree; `false` if it closed.
pub fn update_surface(panel: u64, tree: Json) -> Result<bool, String> {
    let v = call("update_surface", &[Value::Panel(panel), tree_value(&tree)?])?;
    Ok(v == Value::Bool(true))
}

/// Closes surface `panel`; `false` if it was gone.
pub fn close_surface(panel: u64) -> Result<bool, String> {
    Ok(call("close_surface", &[Value::Panel(panel)])? == Value::Bool(true))
}

/// Gives surface `panel` the keys.
pub fn focus_surface(panel: u64) -> Result<bool, String> {
    Ok(call("focus_surface", &[Value::Panel(panel)])? == Value::Bool(true))
}

/// What the user did on a surface: `kind` is `select`, `activate`,
/// `input_changed`, `input_submit`, `key` or `closed`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Event {
    pub panel: u64,
    #[serde(rename = "type")]
    pub kind: String,
    /// The list, table or input.
    #[serde(default)]
    pub widget: Option<String>,
    /// The item's key (`select`, `activate`), or the key's name (`key`).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub index: Option<u64>,
    /// The input's text.
    #[serde(default)]
    pub value: Option<String>,
    /// An activated item's action.
    #[serde(default)]
    pub action: Option<String>,
}

/// The event `flash_on_ui(ptr, len)` was given.
pub fn event(ptr: i32, len: i32) -> Option<Event> {
    serde_json::from_str(crate::read_slice(ptr, len)).ok()
}

/// Children side by side, `gap` columns apart.
pub fn row(gap: u16, children: Vec<Json>) -> Json {
    json!({ "type": "row", "gap": gap, "children": children })
}

/// Children stacked, `gap` rows apart.
pub fn column(gap: u16, children: Vec<Json>) -> Json {
    json!({ "type": "column", "gap": gap, "children": children })
}

/// Plain text (lines break at `\n`).
pub fn text(s: &str) -> Json {
    json!({ "type": "text", "text": s })
}

/// Styled spans: each a string or `{text, fg?, bg?, bold?, ...}`
/// (colors `"#rrggbb"`, `"reset"` or 0 to 255), wrapped at the width if
/// `wrap`.
pub fn spans(spans: Vec<Json>, wrap: bool) -> Json {
    json!({ "type": "text", "spans": spans, "wrap": wrap })
}

/// A list's item.
#[derive(Debug, Clone, PartialEq)]
pub struct Item(Json);

impl Item {
    /// Given back as the event's `action` when the item is activated.
    pub fn action(mut self, action: &str) -> Item {
        self.0["action"] = action.into();
        self
    }
}

/// An item `key` showing `text`.
pub fn item(key: &str, text: &str) -> Item {
    Item(json!({ "key": key, "text": text }))
}

/// A list, item `selected` highlighted.
pub fn list(id: &str, items: Vec<Item>, selected: usize) -> Json {
    let items: Vec<Json> = items.into_iter().map(|i| i.0).collect();
    json!({ "type": "list", "id": id, "items": items, "selected": selected })
}

/// A table: each row its cells, keyed by its first cell.
pub fn table(id: &str, headers: &[&str], rows: Vec<Vec<String>>, selected: usize) -> Json {
    json!({ "type": "table", "id": id, "headers": headers, "rows": rows, "selected": selected })
}

/// A label in a theme scope's style.
pub fn badge(label: &str, scope: &str) -> Json {
    json!({ "type": "badge", "label": label, "scope": scope })
}

/// A rule, titled if given.
pub fn divider(title: Option<&str>) -> Json {
    json!({ "type": "divider", "title": title })
}

/// A bar `fraction` full, labelled (else with a percentage).
pub fn progress(fraction: f32, label: Option<&str>) -> Json {
    json!({ "type": "progress", "fraction": fraction, "label": label })
}

/// A line to type into.
pub fn input(id: &str, value: &str, placeholder: &str, focused: bool) -> Json {
    json!({ "type": "input", "id": id, "value": value, "placeholder": placeholder, "focused": focused })
}

/// Space shared by weight.
pub fn spacer(flex: u16) -> Json {
    json!({ "type": "spacer", "flex": flex })
}
