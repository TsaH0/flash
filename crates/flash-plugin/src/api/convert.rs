//! Script values as core types and back, with the messages a wrong one gets.

use std::num::NonZeroUsize;
use std::sync::Arc;

use flash_core::fsjob::FsOpKind;
use flash_core::{Context, CursorShape, Editor, Effects, OptionKind, OptionValue, ViewId};
use mlua::{AnyUserData, Lua, Table, Value};

use super::{MAX_BULK, MAX_TEXT_BYTES};
use crate::boundary::{buffer_of, noted, shared_of, view_of};

/// The most bytes of one string argument (a message, a command's argument),
/// checked before it is copied out of the VM. A proposal's text is bounded
/// by the VM's memory limit instead.
pub const MAX_ARG_BYTES: usize = 64 << 10;

/// Luau numbers hold integers exactly up to here.
const EXACT: i64 = 1 << 53;

/// A size: `n` cells, or `"n%"`.
pub(super) fn size_of(v: Value) -> mlua::Result<Option<flash_core::Size>> {
    match v {
        Value::Nil => Ok(None),
        Value::Integer(n) => u16::try_from(n)
            .map(|n| Some(flash_core::Size::Cells(n)))
            .map_err(|_| err("a size is 0..65535 cells or \"n%\"")),
        Value::Number(n) if n.fract() == 0.0 && (0.0..=65535.0).contains(&n) => {
            Ok(Some(flash_core::Size::Cells(n as u16)))
        }
        Value::String(s) => {
            let s = s.to_str()?;
            s.strip_suffix('%')
                .and_then(|p| p.parse::<u8>().ok())
                .filter(|&p| p <= 100)
                .map(|p| Some(flash_core::Size::Percent(p)))
                .ok_or_else(|| err(format!("size {:?}: expected \"0%\"..\"100%\"", &*s)))
        }
        _ => Err(err("a size is a number of cells or \"n%\"")),
    }
}

/// A ticket for the task being resumed, which is about to wait (the
/// task handle's `__start_*` calls): "only in a task" outside one.
pub(super) fn task_ticket(lua: &Lua) -> mlua::Result<u64> {
    let shared = shared_of(lua)?;
    let id = shared
        .current_task
        .get()
        .ok_or_else(|| err("only in a task (ed:task(function(ed) ... end))"))?;
    shared.tasks.borrow_mut().ticket(id)
}

/// A file call's path: a string, or the exact form of a non-UTF-8 one.
pub(super) fn fs_path(s: &str) -> mlua::Result<std::path::PathBuf> {
    if s.len() > 4096 * 4 {
        return Err(err("a path over 16 KiB"));
    }
    flash_core::fsjob::decode_path(s).ok_or_else(|| err(format!("a malformed exact path: {s:?}")))
}

/// An options table's boolean `key` (false if absent).
pub(super) fn flag(o: &Option<Table>, key: &str) -> mlua::Result<bool> {
    match o {
        Some(t) => Ok(t.get::<Option<bool>>(key)?.unwrap_or(false)),
        None => Ok(false),
    }
}

/// Asks for file operation `op` for the task being resumed; its ticket.
pub(super) fn start_fs(lua: &Lua, ed: &mut Editor, op: FsOpKind) -> mlua::Result<u64> {
    let ticket = task_ticket(lua)?;
    let fx = ed.ask_plugin_io(ed.acting(), ticket, flash_core::PluginIoOp::Fs(op));
    noted(lua, fx);
    Ok(ticket)
}

/// A panel spec table (`ed:panel`).
pub(super) fn panel_spec(t: &Table) -> mlua::Result<flash_core::PanelSpec> {
    let kind: String = t
        .get::<Option<String>>("kind")?
        .unwrap_or_else(|| "float".into());
    let kind = match kind.as_str() {
        "float" => flash_core::PanelKind::Float {
            collapse_below: t.get::<Option<u16>>("collapse_below")?.unwrap_or(85),
        },
        "full" => flash_core::PanelKind::Full {
            collapse_below: t.get::<Option<u16>>("collapse_below")?.unwrap_or(85),
        },
        "dock" => flash_core::PanelKind::Dock {
            side: match t
                .get::<Option<String>>("side")?
                .as_deref()
                .unwrap_or("bottom")
            {
                "bottom" => flash_core::DockSide::Bottom,
                "left" => flash_core::DockSide::Left,
                "right" => flash_core::DockSide::Right,
                other => return Err(err(format!("panel: side {other:?}: bottom, left or right"))),
            },
            size: size_of(t.get("size")?)?.unwrap_or(flash_core::Size::Percent(30)),
        },
        other => return Err(err(format!("panel: kind {other:?}: float, full or dock"))),
    };
    let panes: Table = t.get("panes")?;
    // Counted before it is read (the editor refuses more too).
    if panes.raw_len() > flash_core::MAX_PANES {
        return Err(err(format!(
            "panel: at most {} panes",
            flash_core::MAX_PANES
        )));
    }
    let mut list = Vec::new();
    for pane in bulk(&panes, "panel: panes")? {
        let Value::Table(pane) = pane else {
            return Err(err("panel: each pane is a table {buffer = b, ...}"));
        };
        let b: AnyUserData = pane.get("buffer")?;
        list.push(flash_core::PaneSpec {
            doc: buffer_of(&b)?,
            width: size_of(pane.get("width")?)?,
            primary: pane.get::<Option<bool>>("primary")?.unwrap_or(false),
        });
    }
    let text = |k: &str| -> mlua::Result<String> {
        let s = t.get::<Option<String>>(k)?.unwrap_or_default();
        if s.len() > MAX_TEXT_BYTES {
            return Err(err(format!("panel: {k} over {MAX_TEXT_BYTES} bytes")));
        }
        Ok(s)
    };
    Ok(flash_core::PanelSpec {
        kind,
        title: text("title")?,
        header: text("header")?,
        footer: text("footer")?,
        panes: list,
    })
}

/// A hook filter table: `pane` (a View), `mode` (a mode's name),
/// `language` (a language's name); any other key is refused.
pub(super) fn hook_filter(ed: &Editor, t: &Table) -> mlua::Result<flash_core::HookFilter> {
    let mut filter = flash_core::HookFilter::default();
    for pair in t.pairs::<String, Value>() {
        let (key, value) = pair?;
        match (key.as_str(), value) {
            ("pane", Value::UserData(v)) => filter.view = Some(view_of(&v)?),
            ("buffer", Value::UserData(b)) => filter.doc = Some(buffer_of(&b)?),
            ("mode", Value::String(m)) => {
                let name = m.to_str()?;
                filter.mode = Some(
                    ed.modes()
                        .id(&name)
                        .ok_or_else(|| err(format!("no mode {:?}", &*name)))?,
                );
            }
            ("language", Value::String(l)) => filter.language = Some(l.to_str()?.to_owned()),
            ("name", Value::String(n)) => filter.name = Some(n.to_str()?.to_owned()),
            ("pane" | "buffer" | "mode" | "language" | "name", _) => {
                return Err(err(format!("filter key {key:?} has the wrong type")));
            }
            _ => return Err(err(format!("unknown filter key {key:?}"))),
        }
    }
    Ok(filter)
}

pub(super) fn err(message: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(message.into())
}

/// A core error as a script sees every API error: `runtime error:
/// <message>` (one form, the one documented).
pub(super) fn ext(e: impl std::fmt::Display) -> mlua::Error {
    err(e.to_string())
}

/// A whole, non-negative number (offsets, lines, counts).
pub(super) fn whole(v: &Value) -> mlua::Result<usize> {
    match *v {
        Value::Integer(n) if n >= 0 => usize::try_from(n).map_err(|_| err("offset too large")),
        Value::Number(f) if f >= 0.0 && f.fract() == 0.0 && f < 2f64.powi(53) => Ok(f as usize),
        _ => Err(err("offsets are whole numbers")),
    }
}

/// The entries of `t` (a sequence), at most [`MAX_BULK`] of them. `b`, a
/// terminal buffer of the acting plugin's.
pub(super) fn own_terminal(
    ed: &Editor,
    b: &AnyUserData,
    what: &str,
) -> mlua::Result<flash_core::DocumentId> {
    let doc = buffer_of(b)?;
    if !ed.is_terminal(doc) || ed.scratch_owner(doc) != Some(ed.acting()) {
        return Err(err(format!("{what}: not a terminal of this plugin's")));
    }
    Ok(doc)
}

pub(super) fn bulk(t: &Table, what: &str) -> mlua::Result<Vec<Value>> {
    let n = t.raw_len();
    if n > MAX_BULK {
        return Err(err(format!("{what}: at most {MAX_BULK} entries")));
    }
    (1..=n).map(|i| t.raw_get::<Value>(i)).collect()
}

pub(super) fn wholes(t: &Table, what: &str) -> mlua::Result<Vec<usize>> {
    bulk(t, what)?.iter().map(whole).collect()
}

pub(super) fn sequence(
    lua: &Lua,
    values: impl ExactSizeIterator<Item = usize>,
) -> mlua::Result<Table> {
    let t = lua.create_table_with_capacity(values.len(), 0)?;
    for (i, v) in values.enumerate() {
        t.raw_set(i + 1, v)?;
    }
    Ok(t)
}

pub(super) fn context(arg: Option<&str>, count: Option<usize>) -> Context<'_> {
    Context {
        arg,
        count: count.and_then(NonZeroUsize::new),
        ..Context::default()
    }
}

/// A count given to `run`: whole, or none.
pub(super) fn count(v: Option<Value>) -> mlua::Result<Option<usize>> {
    match v {
        None | Some(Value::Nil) => Ok(None),
        Some(v) => whole(&v)
            .map(Some)
            .map_err(|_| err("counts are whole numbers")),
    }
}

/// `s`, if it is at most [`MAX_ARG_BYTES`], checked before it is copied.
pub(super) fn short(s: &mlua::LuaString, what: &str) -> mlua::Result<String> {
    if s.as_bytes().len() > MAX_ARG_BYTES {
        return Err(err(format!("{what}: at most {MAX_ARG_BYTES} bytes")));
    }
    Ok(s.to_str()?.to_owned())
}

/// A view argument that names a view still open.
pub(super) fn open_view(ed: &Editor, handle: &AnyUserData) -> mlua::Result<ViewId> {
    let view = view_of(handle)?;
    ed.view(view)
        .map(|_| view)
        .ok_or_else(|| err("no such view"))
}

/// What an edit to `view` changes on screen: a pane other than the focused
/// one too.
pub(super) fn redraw() -> Effects {
    Effects {
        text: true,
        selection: true,
        scroll: true,
        ..Effects::default()
    }
}

/// The acting plugin's marker namespace: its name and owner, so no plugin
/// file name can collide with a built-in namespace or another plugin's.
pub(super) fn namespace_name(ed: &Editor) -> mlua::Result<String> {
    Ok(format!("{}#{}", plugin_name(ed)?, ed.acting().get()))
}

/// The name of the plugin acting (its owner's name).
pub(super) fn plugin_name(ed: &Editor) -> mlua::Result<String> {
    ed.owner_name(ed.acting())
        .map(str::to_owned)
        .ok_or_else(|| err("no plugin is acting"))
}

pub(super) fn option_kind(spec: &Table) -> mlua::Result<OptionKind> {
    let kind: String = spec.get("kind")?;
    Ok(match kind.as_str() {
        "bool" => OptionKind::Bool,
        "int" => OptionKind::Int {
            min: spec.get::<Option<i64>>("min")?.unwrap_or(i64::MIN),
            max: spec.get::<Option<i64>>("max")?.unwrap_or(i64::MAX),
        },
        "choice" => {
            let names: Vec<String> = spec.get("choices")?;
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            OptionKind::choice(&names)
        }
        "string" => OptionKind::Str {
            max_len: spec.get::<Option<usize>>("max_len")?.unwrap_or(1024),
        },
        other => {
            return Err(err(format!(
                "option kind {other:?}: bool, int, choice or string"
            )));
        }
    })
}

/// `value` as option kind `kind` (the registry validates ranges).
pub(super) fn to_option(name: &str, kind: &OptionKind, value: Value) -> mlua::Result<OptionValue> {
    match (kind, value) {
        (OptionKind::Bool, Value::Boolean(b)) => Ok(OptionValue::Bool(b)),
        (OptionKind::Int { .. }, Value::Integer(n)) => exact(name, n).map(OptionValue::Int),
        (OptionKind::Int { .. }, Value::Number(f))
            if f.fract() == 0.0 && f.abs() < 2f64.powi(63) =>
        {
            exact(name, f as i64).map(OptionValue::Int)
        }
        (OptionKind::Choice(names), Value::String(s)) => {
            let s = s.to_str()?;
            names
                .iter()
                .position(|n| **n == *s)
                .and_then(|i| u16::try_from(i).ok())
                .map(OptionValue::Choice)
                .ok_or_else(|| err(format!("{s:?}: one of {}", names.join(", "))))
        }
        (OptionKind::Str { .. }, Value::String(s)) => {
            Ok(OptionValue::Str(Arc::from(&*s.to_str()?)))
        }
        (kind, value) => Err(err(format!(
            "a {} is not a value for this option ({kind:?})",
            value.type_name()
        ))),
    }
}

/// `n`, if a Luau number holds it exactly (never round).
fn exact(name: &str, n: i64) -> mlua::Result<i64> {
    if n.unsigned_abs() > EXACT as u64 {
        return Err(err(format!(
            "{name}: {n} is past 2^53, which Luau numbers hold exactly"
        )));
    }
    Ok(n)
}

pub(super) fn from_option(
    lua: &Lua,
    name: &str,
    kind: &OptionKind,
    value: &OptionValue,
) -> mlua::Result<Value> {
    Ok(match (kind, value) {
        (_, OptionValue::Bool(b)) => Value::Boolean(*b),
        (_, OptionValue::Int(n)) => Value::Number(exact(name, *n)? as f64),
        (OptionKind::Choice(names), OptionValue::Choice(i)) => names
            .get(usize::from(*i))
            .map(|n| lua.create_string(&**n))
            .transpose()?
            .map_or(Value::Nil, Value::String),
        (_, OptionValue::Choice(i)) => Value::Number(f64::from(*i)),
        (_, OptionValue::Str(s)) => Value::String(lua.create_string(&**s)?),
    })
}

pub(super) fn option_id(ed: &Editor, name: &str) -> mlua::Result<flash_core::OptionId> {
    ed.options()
        .id(name)
        .ok_or_else(|| err(format!("no option {name:?}")))
}

pub(super) fn cursor_shape(name: Option<String>) -> mlua::Result<CursorShape> {
    match name.as_deref() {
        None | Some("block") => Ok(CursorShape::Block),
        Some("bar") => Ok(CursorShape::Bar),
        Some("underline") => Ok(CursorShape::Underline),
        Some(other) => Err(err(format!("cursor {other:?}: block, bar or underline"))),
    }
}

pub(super) fn mode_id(ed: &Editor, name: &str) -> mlua::Result<flash_core::ModeId> {
    ed.modes()
        .id(name)
        .ok_or_else(|| err(format!("no mode {name:?}")))
}
