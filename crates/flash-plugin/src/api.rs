//! The script API (Stage 12c, DECISIONS 137): the editor handle's
//! methods, each a thin adapter over one core call.
//!
//! Offsets are bytes and lines are 0-based; arrays in and out are flat
//! sequences. Every method is bounded (the interrupt cannot pre-empt a
//! host call): at most [`MAX_TEXT_BYTES`] of text, at most [`MAX_BULK`]
//! entries in one array. The reference is `docs/reference/plugins.md`.

use std::any::Any;
use std::num::NonZeroUsize;
use std::sync::Arc;

use flash_core::fsjob::FsOpKind;
use flash_core::marker::MarkerSpec;
use flash_core::{
    BatchProposeError, ChangeSet, Context, CursorShape, DocProposal, Editor, Effects, ModeFlags,
    OptionKind, OptionValue, ProposalMode, ProposeError, Range, Revision, Scope, Selection,
    Transaction, ViewId,
};
use mlua::{AnyUserData, Function, Lua, Table, UserDataMethods, Value};

use crate::boundary::{
    Buffer, Kept, Panel, buffer_of, command_body, document, hook_body, kinds_of, noted,
    segment_body, shared_of, view_object, view_of,
};

/// The most text one `ed:text` call returns.
pub const MAX_TEXT_BYTES: usize = 1 << 20;
/// The most entries one array passed to or returned by a method holds.
pub const MAX_BULK: usize = 1 << 20;
/// The most bytes of one string argument (a message, a command's
/// argument), checked before it is copied out of the VM (owner review of
/// 12c). A proposal's text is bounded by the VM's memory limit instead.
pub const MAX_ARG_BYTES: usize = 64 << 10;
/// Luau numbers hold integers exactly up to here.
const EXACT: i64 = 1 << 53;

/// A size: `n` cells, or `"n%"`.
fn size_of(v: Value) -> mlua::Result<Option<flash_core::Size>> {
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
fn task_ticket(lua: &Lua) -> mlua::Result<u64> {
    let shared = shared_of(lua)?;
    let id = shared
        .current_task
        .get()
        .ok_or_else(|| err("only in a task (ed:task(function(ed) ... end))"))?;
    shared.tasks.borrow_mut().ticket(id)
}

/// A file call's path: a string, or the exact form of a non-UTF-8 one.
fn fs_path(s: &str) -> mlua::Result<std::path::PathBuf> {
    if s.len() > 4096 * 4 {
        return Err(err("a path over 16 KiB"));
    }
    flash_core::fsjob::decode_path(s).ok_or_else(|| err(format!("a malformed exact path: {s:?}")))
}

/// An options table's boolean `key` (false if absent).
fn flag(o: &Option<Table>, key: &str) -> mlua::Result<bool> {
    match o {
        Some(t) => Ok(t.get::<Option<bool>>(key)?.unwrap_or(false)),
        None => Ok(false),
    }
}

/// Asks for file operation `op` for the task being resumed; its ticket.
fn start_fs(lua: &Lua, ed: &mut Editor, op: FsOpKind) -> mlua::Result<u64> {
    let ticket = task_ticket(lua)?;
    let fx = ed.ask_plugin_io(ed.acting(), ticket, flash_core::PluginIoOp::Fs(op));
    noted(lua, fx);
    Ok(ticket)
}

/// A panel spec table (`ed:panel`).
fn panel_spec(t: &Table) -> mlua::Result<flash_core::PanelSpec> {
    let kind: String = t
        .get::<Option<String>>("kind")?
        .unwrap_or_else(|| "float".into());
    let kind = match kind.as_str() {
        "float" => flash_core::PanelKind::Float {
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
        other => return Err(err(format!("panel: kind {other:?}: float or dock"))),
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
fn hook_filter(ed: &Editor, t: &Table) -> mlua::Result<flash_core::HookFilter> {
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

fn err(message: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(message.into())
}

/// A core error as a script sees every API error: `runtime error:
/// <message>` (owner review of 12c: one form, the one documented).
fn ext(e: impl std::fmt::Display) -> mlua::Error {
    err(e.to_string())
}

/// A whole, non-negative number (offsets, lines, counts).
fn whole(v: &Value) -> mlua::Result<usize> {
    match *v {
        Value::Integer(n) if n >= 0 => usize::try_from(n).map_err(|_| err("offset too large")),
        Value::Number(f) if f >= 0.0 && f.fract() == 0.0 && f < 2f64.powi(53) => Ok(f as usize),
        _ => Err(err("offsets are whole numbers")),
    }
}

/// The entries of `t` (a sequence), at most [`MAX_BULK`] of them.
/// `b`, a terminal buffer of the acting plugin's (Stage 13d-2).
fn own_terminal(ed: &Editor, b: &AnyUserData, what: &str) -> mlua::Result<flash_core::DocumentId> {
    let doc = buffer_of(b)?;
    if !ed.is_terminal(doc) || ed.scratch_owner(doc) != Some(ed.acting()) {
        return Err(err(format!("{what}: not a terminal of this plugin's")));
    }
    Ok(doc)
}

fn bulk(t: &Table, what: &str) -> mlua::Result<Vec<Value>> {
    let n = t.raw_len();
    if n > MAX_BULK {
        return Err(err(format!("{what}: at most {MAX_BULK} entries")));
    }
    (1..=n).map(|i| t.raw_get::<Value>(i)).collect()
}

fn wholes(t: &Table, what: &str) -> mlua::Result<Vec<usize>> {
    bulk(t, what)?.iter().map(whole).collect()
}

fn proposal_mode(mode: Option<String>) -> mlua::Result<ProposalMode> {
    match mode.as_deref() {
        None => Ok(ProposalMode::Strict),
        Some(m) => ProposalMode::parse(m).ok_or_else(|| err("mode is strict or map")),
    }
}

/// The length of `doc`'s text at `revision` (`None`: no longer known).
fn proposal_len(doc: &flash_core::Document, revision: u64) -> Option<usize> {
    doc.text_len_at(Revision::from_raw(revision))
}

/// Edits as a flat array: from, to, text, ... (sorted, not overlapping),
/// against a text of `len` bytes.
fn proposal_changes(lua: &Lua, len: usize, edits: &Table) -> mlua::Result<ChangeSet> {
    let values = bulk(edits, "propose")?;
    if !values.len().is_multiple_of(3) {
        return Err(err("edits: from, to, text triples"));
    }
    // The replacement text is copied out of the VM: bounded, before any
    // of it is, by the VM's own memory limit.
    let cap = shared_of(lua)?.limits().memory;
    let mut bytes = 0usize;
    for edit in values.chunks(3) {
        match &edit[2] {
            Value::String(s) => bytes = bytes.saturating_add(s.as_bytes().len()),
            _ => return Err(err("edits: `text` is a string")),
        }
    }
    if bytes > cap {
        return Err(err(format!(
            "propose: at most {cap} bytes of text (plugin-memory-mib)"
        )));
    }
    let mut triples = Vec::with_capacity(values.len() / 3);
    for edit in values.chunks(3) {
        let (from, to) = (whole(&edit[0])?, whole(&edit[1])?);
        let text = match &edit[2] {
            Value::String(s) => s.to_str()?.to_owned(),
            _ => return Err(err("edits: `text` is a string")),
        };
        if to < from {
            return Err(err("edits: from <= to"));
        }
        triples.push((from..to, text));
    }
    ChangeSet::from_edits(len, triples).map_err(ext)
}

fn sequence(lua: &Lua, values: impl ExactSizeIterator<Item = usize>) -> mlua::Result<Table> {
    let t = lua.create_table_with_capacity(values.len(), 0)?;
    for (i, v) in values.enumerate() {
        t.raw_set(i + 1, v)?;
    }
    Ok(t)
}

fn context(arg: Option<&str>, count: Option<usize>) -> Context<'_> {
    Context {
        arg,
        count: count.and_then(NonZeroUsize::new),
        ..Context::default()
    }
}

/// A count given to `run`: whole, or none.
fn count(v: Option<Value>) -> mlua::Result<Option<usize>> {
    match v {
        None | Some(Value::Nil) => Ok(None),
        Some(v) => whole(&v)
            .map(Some)
            .map_err(|_| err("counts are whole numbers")),
    }
}

/// `s`, if it is at most [`MAX_ARG_BYTES`], checked before it is copied.
fn short(s: &mlua::LuaString, what: &str) -> mlua::Result<String> {
    if s.as_bytes().len() > MAX_ARG_BYTES {
        return Err(err(format!("{what}: at most {MAX_ARG_BYTES} bytes")));
    }
    Ok(s.to_str()?.to_owned())
}

/// A view argument that names a view still open.
fn open_view(ed: &Editor, handle: &AnyUserData) -> mlua::Result<ViewId> {
    let view = view_of(handle)?;
    ed.view(view)
        .map(|_| view)
        .ok_or_else(|| err("no such view"))
}

/// What an edit to `view` changes on screen: a pane other than the
/// focused one too (owner review of 12c).
fn redraw() -> Effects {
    Effects {
        text: true,
        selection: true,
        scroll: true,
        ..Effects::default()
    }
}

/// The acting plugin's marker namespace: its name and owner, so no plugin
/// file name can collide with a built-in namespace or another plugin's
/// (owner review of 12c).
fn namespace_name(ed: &Editor) -> mlua::Result<String> {
    Ok(format!("{}#{}", plugin_name(ed)?, ed.acting().get()))
}

/// The name of the plugin acting (its owner's name).
fn plugin_name(ed: &Editor) -> mlua::Result<String> {
    ed.owner_name(ed.acting())
        .map(str::to_owned)
        .ok_or_else(|| err("no plugin is acting"))
}

fn option_kind(spec: &Table) -> mlua::Result<OptionKind> {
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
fn to_option(name: &str, kind: &OptionKind, value: Value) -> mlua::Result<OptionValue> {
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

/// `n`, if a Luau number holds it exactly (owner review of 12c: never
/// round).
fn exact(name: &str, n: i64) -> mlua::Result<i64> {
    if n.unsigned_abs() > EXACT as u64 {
        return Err(err(format!(
            "{name}: {n} is past 2^53, which Luau numbers hold exactly"
        )));
    }
    Ok(n)
}

fn from_option(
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

fn option_id(ed: &Editor, name: &str) -> mlua::Result<flash_core::OptionId> {
    ed.options()
        .id(name)
        .ok_or_else(|| err(format!("no option {name:?}")))
}

fn cursor_shape(name: Option<String>) -> mlua::Result<CursorShape> {
    match name.as_deref() {
        None | Some("block") => Ok(CursorShape::Block),
        Some("bar") => Ok(CursorShape::Bar),
        Some("underline") => Ok(CursorShape::Underline),
        Some(other) => Err(err(format!("cursor {other:?}: block, bar or underline"))),
    }
}

fn mode_id(ed: &Editor, name: &str) -> mlua::Result<flash_core::ModeId> {
    ed.modes()
        .id(name)
        .ok_or_else(|| err(format!("no mode {name:?}")))
}

/// The handle's methods.
pub(crate) fn register_editor(lua: &Lua) -> mlua::Result<()> {
    lua.register_userdata_type::<Editor>(|reg| {
        reads(reg);
        selections_and_edits(reg);
        registrations(reg);
        crate::services::register(reg);
        options_and_markers(reg);
        control(reg);
    })
}

/// Views, revisions, text and lines.
fn reads(reg: &mut mlua::UserDataRegistry<Editor>) {
    reg.add_method("focus", |lua, ed, ()| {
        ed.focus().map(|v| view_object(lua, ed, v)).transpose()
    });
    // Every open view.
    reg.add_method("views", |lua, ed, ()| {
        let views = ed
            .views()
            .map(|(v, _)| view_object(lua, ed, v))
            .collect::<mlua::Result<Vec<_>>>()?;
        lua.create_sequence_from(views)
    });
    // The primary range's place in `ranges`, 1-based.
    reg.add_method("primary", |_, ed, view: AnyUserData| {
        let sel = ed
            .selection(view_of(&view)?)
            .ok_or_else(|| err("no such view"))?;
        Ok(sel.primary_index() + 1)
    });
    reg.add_method("revision", |_, ed, view: AnyUserData| {
        Ok(document(ed, view_of(&view)?)?.revision().get())
    });
    reg.add_method("len", |_, ed, view: AnyUserData| {
        Ok(document(ed, view_of(&view)?)?.text().byte_len())
    });
    reg.add_method("line_count", |_, ed, view: AnyUserData| {
        Ok(document(ed, view_of(&view)?)?.text().line_count())
    });
    reg.add_method(
        "text",
        |lua, ed, (view, from, to): (AnyUserData, Value, Value)| {
            let (from, to) = (whole(&from)?, whole(&to)?);
            if to < from || to - from > MAX_TEXT_BYTES {
                return Err(err(format!(
                    "text: at most {MAX_TEXT_BYTES} bytes, from <= to"
                )));
            }
            let text = document(ed, view_of(&view)?)?.text();
            let slice = text.slice(from..to).map_err(ext)?;
            lua.create_string(slice.to_string())
        },
    );
    // The line of each offset.
    reg.add_method("lines", |lua, ed, (view, offsets): (AnyUserData, Table)| {
        let text = document(ed, view_of(&view)?)?.text();
        let lines = wholes(&offsets, "lines")?
            .into_iter()
            .map(|o| text.line_of_offset(o).map_err(ext))
            .collect::<mlua::Result<Vec<_>>>()?;
        sequence(lua, lines.into_iter())
    });
    // `move_graphemes(v, offset, count)` (Stage 14 review): the offset
    // `count` grapheme clusters on (back if negative), stopping at either
    // end: a block cursor's cluster is `move_graphemes(v, head, -1)`.
    reg.add_method(
        "move_graphemes",
        |_, ed, (view, offset, count): (AnyUserData, usize, i64)| {
            let text = document(ed, view_of(&view)?)?.text();
            let direction = if count < 0 {
                flash_core::Direction::Backward
            } else {
                flash_core::Direction::Forward
            };
            let steps = usize::try_from(count.unsigned_abs()).unwrap_or(usize::MAX);
            text.move_graphemes(offset, steps, direction).map_err(ext)
        },
    );
    // Each line's start and end (past its terminator): 2 entries a line.
    reg.add_method(
        "line_spans",
        |lua, ed, (view, lines): (AnyUserData, Table)| {
            let text = document(ed, view_of(&view)?)?.text();
            let lines = wholes(&lines, "line_spans")?;
            if 2 * lines.len() > MAX_BULK {
                return Err(err(format!("line_spans: at most {MAX_BULK} entries")));
            }
            let mut spans = Vec::with_capacity(2 * lines.len());
            for line in lines {
                let r = text.line_range_with_terminator(line).map_err(ext)?;
                spans.extend([r.start, r.end]);
            }
            sequence(lua, spans.into_iter())
        },
    );
}

/// Selections, proposals and per-view state.
fn selections_and_edits(reg: &mut mlua::UserDataRegistry<Editor>) {
    // Every range, as one flat array: anchor, head, anchor, head, ...
    reg.add_method("ranges", |lua, ed, view: AnyUserData| {
        let sel = ed
            .selection(view_of(&view)?)
            .ok_or_else(|| err("no such view"))?;
        if 2 * sel.ranges().len() > MAX_BULK {
            return Err(err(format!("ranges: at most {MAX_BULK} entries")));
        }
        let t = lua.create_table_with_capacity(2 * sel.ranges().len(), 0)?;
        for r in sel.ranges() {
            t.raw_push(r.anchor())?;
            t.raw_push(r.head())?;
        }
        Ok(t)
    });
    // `ed:set_ranges(v, {anchor, head, ...}, primary)`, primary 1-based.
    reg.add_method_mut(
        "set_ranges",
        |lua, ed, (view, flat, primary): (AnyUserData, Table, Option<Value>)| {
            let view = view_of(&view)?;
            let ends = wholes(&flat, "set_ranges")?;
            if ends.is_empty() || !ends.len().is_multiple_of(2) {
                return Err(err("ranges: anchor, head pairs, at least one"));
            }
            let primary = primary.as_ref().map(whole).transpose()?.unwrap_or(1);
            if primary == 0 || primary > ends.len() / 2 {
                return Err(err("set_ranges: the primary is one of the ranges"));
            }
            let ranges = ends
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[a, h]| Range::new(a, h));
            let sel = Selection::new(ranges, primary - 1).map_err(ext)?;
            ed.set_selection(view, sel).map_err(ext)?;
            noted(
                lua,
                Effects {
                    selection: true,
                    scroll: true,
                    ..Effects::default()
                },
            );
            Ok(())
        },
    );
    // Edits as one flat array: from, to, text, from, to, text, ... (sorted,
    // not overlapping). The new revision, or nil and "stale" (or, with
    // mode "map", "conflict": ADR-016).
    reg.add_method_mut(
        "propose",
        |lua, ed, (view, revision, edits, mode): (AnyUserData, Value, Table, Option<String>)| {
            let view = view_of(&view)?;
            let revision = whole(&revision)? as u64;
            let mode = proposal_mode(mode)?;
            let doc = document(ed, view)?;
            // Stale first: the offsets were for a text that is gone, so
            // they are not checked against this one (owner review of 12c).
            if mode == ProposalMode::Strict && doc.revision().get() != revision {
                return Ok((None, Some("stale")));
            }
            let len = proposal_len(doc, revision);
            let Some(len) = len else {
                return Ok((None, Some("stale")));
            };
            let changes = proposal_changes(lua, len, &edits)?;
            match ed.propose_with(
                view,
                Revision::from_raw(revision),
                Transaction::new(changes, None),
                mode,
            ) {
                Ok(r) => {
                    noted(lua, redraw());
                    Ok((Some(r.get()), None))
                }
                Err(ProposeError::Stale { .. }) => Ok((None, Some("stale"))),
                Err(ProposeError::Conflict { .. }) => Ok((None, Some("conflict"))),
                Err(e) => Err(ext(e)),
            }
        },
    );
    // `ed:propose_batch({{v, revision, edits}, ...}, mode?)`: proposals
    // to several buffers, all committed or none, undone together
    // (ADR-016). The group's number, or nil and "stale" or "conflict".
    reg.add_method_mut(
        "propose_batch",
        |lua, ed, (items, mode): (Table, Option<String>)| {
            let mode = proposal_mode(mode)?;
            let mut batch = Vec::new();
            for item in bulk(&items, "propose_batch")? {
                let Value::Table(t) = item else {
                    return Err(err("propose_batch: each item is {view, revision, edits}"));
                };
                let view = view_of(&t.raw_get::<AnyUserData>(1)?)?;
                let revision = whole(&t.raw_get::<Value>(2)?)? as u64;
                let edits: Table = t.raw_get(3)?;
                let doc = document(ed, view)?;
                let Some(len) = proposal_len(doc, revision) else {
                    return Ok((None, Some("stale")));
                };
                let changes = proposal_changes(lua, len, &edits)?;
                batch.push(DocProposal {
                    doc: ed.view(view).ok_or_else(|| err("no such view"))?.doc(),
                    expected: Revision::from_raw(revision),
                    changes,
                });
            }
            match ed.propose_batch(batch, mode) {
                Ok(group) => {
                    noted(lua, redraw());
                    Ok((Some(group.0), None))
                }
                Err(BatchProposeError::Proposal { error, .. }) => match error {
                    ProposeError::Stale { .. } => Ok((None, Some("stale"))),
                    ProposeError::Conflict { .. } => Ok((None, Some("conflict"))),
                    e => Err(ext(e)),
                },
                Err(e) => Err(ext(e)),
            }
        },
    );
    // `ed:state(view, key)` reads, `ed:state(view, key, value)` keeps.
    reg.add_method_mut(
        "state",
        |lua, ed, (view, key, value): (AnyUserData, String, Option<Value>)| {
            let view = view_of(&view)?;
            let owner = ed.acting();
            match value {
                Some(value) => {
                    let kept: Arc<dyn Any> = Arc::new(Kept(lua.create_registry_value(value)?));
                    ed.set_view_state(view, owner, &key, kept).map_err(ext)?;
                    Ok(Value::Nil)
                }
                None => match ed
                    .view_state(view, owner, &key)
                    .and_then(|v| v.downcast_ref::<Kept>())
                {
                    Some(Kept(k)) => lua.registry_value::<Value>(k),
                    None => Ok(Value::Nil),
                },
            }
        },
    );
    reg.add_method_mut(
        "clear_state",
        |_, ed, (view, key): (AnyUserData, String)| {
            let view = view_of(&view)?;
            let owner = ed.acting();
            ed.remove_view_state(view, owner, &key);
            Ok(())
        },
    );
}

/// Commands, overrides, modes, keys and hooks.
fn registrations(reg: &mut mlua::UserDataRegistry<Editor>) {
    reg.add_method_mut(
        "command",
        |lua, ed, (name, doc, f): (String, String, Function)| {
            let owner = ed.acting();
            let body = command_body(lua, owner, lua.create_registry_value(f)?, None)?;
            ed.register_command(&name, owner, &doc, body)
                .map(drop)
                .map_err(ext)
        },
    );
    reg.add_method_mut(
        "override",
        |lua, ed, (name, doc, f): (String, String, Function)| {
            let owner = ed.acting();
            let body = command_body(
                lua,
                owner,
                lua.create_registry_value(f)?,
                Some(name.clone()),
            )?;
            ed.override_command(&name, owner, &doc, body)
                .map(drop)
                .map_err(ext)
        },
    );
    // `ed:on(kinds, fn)` or `ed:on(kinds, {pane?, mode?, language?}, fn)`:
    // the filter is matched in Rust, before the VM (Stage 13a-1).
    reg.add_method_mut("on", |lua, ed, args: mlua::MultiValue| {
        let mut args = args.into_iter();
        let kinds = match args.next() {
            Some(Value::String(s)) => kinds_of(&s.to_str()?)?,
            _ => return Err(err("on: kinds are a string")),
        };
        let (filter, f) = match (args.next(), args.next()) {
            (Some(Value::Function(f)), None) => (flash_core::HookFilter::default(), f),
            (Some(Value::Table(t)), Some(Value::Function(f))) => (hook_filter(ed, &t)?, f),
            _ => return Err(err("on: expected (kinds, fn) or (kinds, filter, fn)")),
        };
        let owner = ed.acting();
        let body = hook_body(lua, owner, lua.create_registry_value(f)?, kinds)?;
        let id = ed
            .subscribe_filtered(kinds, filter, owner, body)
            .map_err(ext)?;
        lua.create_any_userdata(crate::boundary::Hook(id))
    });
    // `ed:off(hook)` (Stage 14; Emacs's remove-hook): whether the
    // plugin's hook was removed.
    reg.add_method_mut("off", |_, ed, hook: AnyUserData| {
        let id = hook.borrow::<crate::boundary::Hook>()?.0;
        Ok(ed.unsubscribe_as(ed.acting(), id))
    });
    // `ed:segments_stale()`: the plugin's segments made again at the end
    // of the operation (Stage 13e).
    reg.add_method_mut("segments_stale", |lua, ed, ()| {
        ed.segments_stale(ed.acting());
        noted(
            lua,
            flash_core::Effects {
                message: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:segment(name, fn(ed, view) -> text?)` (Stage 13c D4): a
    // status-line segment, made again only when the focused view, its
    // revision or its mode changed; `ed:segment(name, nil)` removes it.
    reg.add_method_mut(
        "segment",
        |lua, ed, (name, f): (String, Option<Function>)| {
            let owner = ed.acting();
            let Some(f) = f else {
                return Ok(ed.remove_segment(&name, owner));
            };
            let body = segment_body(lua, owner, lua.create_registry_value(f)?)?;
            ed.add_segment(&name, owner, body).map_err(ext)?;
            noted(
                lua,
                flash_core::Effects {
                    message: true,
                    ..flash_core::Effects::default()
                },
            );
            Ok(true)
        },
    );
    // `ed:refresh_segments()` (Stage 14a): the plugin's segments are made
    // again at the end of this operation (its own state changed).
    reg.add_method_mut("refresh_segments", |lua, ed, ()| {
        ed.refresh_segments_of(ed.acting());
        noted(
            lua,
            flash_core::Effects {
                message: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // ---- Tasks, asking the user, timers (Stage 13a-2 T5) ----
    // `ed:task(fn)`: `fn(ed)` as a coroutine, started at the next resume.
    reg.add_method_mut("task", |lua, ed, f: Function| {
        let shared = shared_of(lua)?;
        // Always a plugin's: only plugin code reaches this method.
        shared.tasks.borrow_mut().spawn(lua, ed.acting(), f)
    });
    // Outside a task, the waiting calls raise (a task's handle yields).
    for name in crate::tasks::YIELDING
        .iter()
        .chain(crate::tasks::YIELDING_PICK)
    {
        reg.add_method(
            *name,
            move |_, _, _: mlua::MultiValue| -> mlua::Result<()> {
                Err(err(format!(
                    "{name}: only in a task (ed:task(function(ed) ... end))"
                )))
            },
        );
    }
    // `__start_input{prompt, default?}` -> ticket (the task handle's).
    // Also `ed:input(prompt, default?)` (Stage 14; Emacs's read-string).
    reg.add_method_mut(
        "__start_input",
        |lua, ed, (spec, second): (Value, Option<String>)| {
            let ticket = task_ticket(lua)?;
            let (prompt, default) = match spec {
                Value::Table(t) => (
                    t.get::<Option<String>>("prompt")?.unwrap_or_default(),
                    t.get::<Option<String>>("default")?.unwrap_or_default(),
                ),
                Value::String(s) => (s.to_str()?.to_owned(), second.unwrap_or_default()),
                _ => {
                    return Err(err(
                        "input: expected (prompt, default?) or {prompt, default?}",
                    ));
                }
            };
            if prompt.len() + default.len() > MAX_TEXT_BYTES {
                return Err(err(format!("input: over {MAX_TEXT_BYTES} bytes")));
            }
            let fx = ed.ask_plugin_input(ed.acting(), ticket, &prompt, &default);
            noted(lua, fx);
            Ok(ticket)
        },
    );
    // `__start_pick{title?, items = {{text, detail?, preview?}, ...}}` ->
    // ticket (Stage 13c D5): the editor's picker over the items; the
    // handle turns the answered index into the chosen item.
    reg.add_method_mut("__start_pick", |lua, ed, t: Table| {
        let ticket = task_ticket(lua)?;
        let title = t
            .get::<Option<String>>("title")?
            .unwrap_or_else(|| "Pick".to_owned());
        let items: Table = t
            .get::<Option<Table>>("items")?
            .ok_or_else(|| err("pick: expected {items = {{text = ...}, ...}}"))?;
        if items.raw_len() > flash_core::MAX_PICK_ITEMS {
            return Err(err(format!(
                "pick: at most {} items",
                flash_core::MAX_PICK_ITEMS
            )));
        }
        let mut bytes = title.len();
        let mut specs = Vec::with_capacity(items.raw_len());
        for item in bulk(&items, "pick: items")? {
            let Value::Table(item) = item else {
                return Err(err(
                    "pick: each item is a table {text, detail?, preview?, language?}",
                ));
            };
            let text: String = item
                .get::<Option<String>>("text")?
                .ok_or_else(|| err("pick: an item needs its text"))?;
            let detail = item.get::<Option<String>>("detail")?.unwrap_or_default();
            let preview = item.get::<Option<String>>("preview")?;
            // The language its preview is highlighted in (Stage 13e).
            let language = item.get::<Option<String>>("language")?;
            bytes += text.len() + detail.len() + preview.as_ref().map_or(0, String::len);
            if bytes > 64 * MAX_TEXT_BYTES {
                return Err(err(format!("pick: over {} bytes", 64 * MAX_TEXT_BYTES)));
            }
            specs.push(flash_core::PickSpec {
                text,
                detail,
                preview: preview.map(|p| flash_core::Text::from(p.as_str())),
                language,
            });
        }
        let fx = ed.ask_plugin_pick(ed.acting(), ticket, &title, specs);
        noted(lua, fx);
        Ok(ticket)
    });
    // `__start_syntax_node(v, offset)` -> ticket (Stage 13c D8): the
    // named node around `offset` from the syntax worker's tree, with its
    // `parent`s, or nil without a tree.
    reg.add_method_mut(
        "__start_syntax_node",
        |lua, ed, (v, offset): (AnyUserData, Value)| {
            let ticket = task_ticket(lua)?;
            let view = view_of(&v)?;
            let offset = whole(&offset)?;
            let fx = ed.ask_plugin_syntax_node(ed.acting(), ticket, view, offset);
            noted(lua, fx);
            Ok(ticket)
        },
    );
    // `__start_secret(name)` -> ticket (Stage 13d D1): the value of a
    // `[secrets]` entry, through a `secret:<name>` grant the app checks.
    reg.add_method_mut("__start_secret", |lua, ed, name: String| {
        if !flash_core::valid_secret_name(&name) {
            return Err(err("secret: a name of [a-z0-9-]+"));
        }
        let ticket = task_ticket(lua)?;
        let fx = ed.ask_plugin_io(ed.acting(), ticket, flash_core::PluginIoOp::Secret { name });
        noted(lua, fx);
        Ok(ticket)
    });
    // `__start_http{url, method?, headers?, body?, timeout_ms?, max_bytes?}`
    // -> ticket (Stage 13d D2): a request through a `net:` grant, run by
    // the app through `curl`. Checked here so a bad request fails at once.
    reg.add_method_mut("__start_http", |lua, ed, t: Table| {
        use flash_core::netjob::{
            DEFAULT_RESPONSE, DEFAULT_TIMEOUT, HttpJob, MAX_BODY, MAX_HEADERS, MAX_RESPONSE,
            MAX_TIMEOUT, is_token,
        };
        let text = |v: mlua::LuaString, what: &str| -> mlua::Result<String> {
            v.to_str()
                .map(|s| s.to_owned())
                .map_err(|_| err(format!("http: {what} is text (UTF-8)")))
        };
        let url = t
            .get::<Option<mlua::LuaString>>("url")?
            .ok_or_else(|| err("http: expected {url = ...}"))?;
        let url = text(url, "the url")?;
        let body = t
            .get::<Option<mlua::LuaString>>("body")?
            .map(|b| text(b, "the body"))
            .transpose()?;
        if let Some(b) = &body {
            if b.len() > MAX_BODY {
                return Err(err(format!("http: a body of at most {MAX_BODY} bytes")));
            }
            if b.contains('\0') {
                return Err(err("http: the body holds a NUL byte"));
            }
        }
        let method = match t.get::<Option<String>>("method")? {
            Some(m) => m.to_ascii_uppercase(),
            None if body.is_some() => "POST".into(),
            None => "GET".into(),
        };
        if !is_token(&method) || method.len() > 32 {
            return Err(err(format!("http: not a method: {method:?}")));
        }
        let mut headers = Vec::new();
        if let Some(h) = t.get::<Option<Table>>("headers")? {
            for pair in h.pairs::<String, mlua::LuaString>() {
                let (name, value) = pair?;
                let value = text(value, "a header")?;
                if !is_token(&name) || name.len() > 256 {
                    return Err(err(format!("http: not a header name: {name:?}")));
                }
                if value.len() > 16 << 10 || value.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
                    return Err(err(format!(
                        "http: header {name}: one line of at most 16 KiB"
                    )));
                }
                headers.push((name, value));
                if headers.len() > MAX_HEADERS {
                    return Err(err(format!("http: at most {MAX_HEADERS} headers")));
                }
            }
            headers.sort();
        }
        let timeout = t
            .get::<Option<f64>>("timeout_ms")?
            .filter(|ms| ms.is_finite() && *ms > 0.0)
            .map_or(DEFAULT_TIMEOUT, |ms| {
                std::time::Duration::try_from_secs_f64(ms / 1000.0)
                    .unwrap_or(MAX_TIMEOUT)
                    .min(MAX_TIMEOUT)
            });
        let max_bytes = t
            .get::<Option<usize>>("max_bytes")?
            .unwrap_or(DEFAULT_RESPONSE)
            .min(MAX_RESPONSE);
        let ticket = task_ticket(lua)?;
        let job = HttpJob {
            url,
            method,
            headers,
            body,
            timeout,
            max_bytes,
        };
        let fx = ed.ask_plugin_io(
            ed.acting(),
            ticket,
            flash_core::PluginIoOp::Http(Box::new(job)),
        );
        noted(lua, fx);
        Ok(ticket)
    });
    // `__start_symbols(v)` -> ticket (Stage 13c D8): the document's
    // symbols from its language server.
    reg.add_method_mut("__start_symbols", |lua, ed, v: AnyUserData| {
        let ticket = task_ticket(lua)?;
        let view = view_of(&v)?;
        let fx = ed.ask_plugin_lsp(
            ed.acting(),
            ticket,
            view,
            0,
            flash_core::lsp::CallKind::PluginSymbols,
        );
        noted(lua, fx);
        Ok(ticket)
    });
    // `__start_lsp_request(v, method, params?, {at?})` -> ticket (Stage
    // 13c D8): a request of the document's server, its result as JSON
    // values. `at` (a byte offset) fills `params.position`.
    reg.add_method_mut(
        "__start_lsp_request",
        |lua, ed, (v, method, params, opts): (AnyUserData, String, Value, Option<Table>)| {
            let ticket = task_ticket(lua)?;
            let view = view_of(&v)?;
            if method.is_empty() || method.len() > 256 {
                return Err(err("lsp_request: a method of 1 to 256 bytes"));
            }
            let null = crate::services::json_null(lua)?;
            let params = match params {
                Value::Nil => serde_json::Value::Object(serde_json::Map::new()),
                v => crate::libs::to_json(&v, &null, 0)?,
            };
            let at = match opts.as_ref().map(|t| t.get::<Value>("at")).transpose()? {
                None | Some(Value::Nil) => None,
                Some(v) => Some(whole(&v)?),
            };
            let kind = flash_core::lsp::CallKind::PluginRequest {
                method,
                params,
                position: at.is_some(),
            };
            let fx = ed.ask_plugin_lsp(ed.acting(), ticket, view, at.unwrap_or(0), kind);
            noted(lua, fx);
            Ok(ticket)
        },
    );
    // `__start_confirm(text)` -> ticket.
    reg.add_method_mut("__start_confirm", |lua, ed, text: String| {
        let ticket = task_ticket(lua)?;
        if text.len() > MAX_TEXT_BYTES {
            return Err(err(format!("confirm: over {MAX_TEXT_BYTES} bytes")));
        }
        let fx = ed.ask_plugin_confirm(ed.acting(), ticket, &text);
        noted(lua, fx);
        Ok(ticket)
    });
    // ---- Files and opening files (Stage 13a-2 T6, design §10–11) ----
    // Each `__start_fs_<op>(…)` asks the frontend and returns a ticket;
    // the task handle yields on it. Paths are strings, the exact form of
    // a non-UTF-8 name included.
    reg.add_method_mut(
        "__start_fs_list",
        |lua, ed, (dir, o): (String, Option<Table>)| {
            let hidden = flag(&o, "hidden")?;
            start_fs(
                lua,
                ed,
                FsOpKind::List {
                    dir: fs_path(&dir)?,
                    hidden,
                },
            )
        },
    );
    reg.add_method_mut("__start_fs_stat", |lua, ed, path: String| {
        start_fs(lua, ed, FsOpKind::Stat(fs_path(&path)?))
    });
    reg.add_method_mut(
        "__start_fs_read",
        |lua, ed, (path, o): (String, Option<Table>)| {
            let max = match &o {
                Some(t) => t.get::<Option<usize>>("max_bytes")?,
                None => None,
            }
            .unwrap_or(flash_core::fsjob::MAX_READ)
            .min(flash_core::fsjob::MAX_READ);
            start_fs(
                lua,
                ed,
                FsOpKind::Read {
                    path: fs_path(&path)?,
                    max,
                },
            )
        },
    );
    reg.add_method_mut(
        "__start_fs_write",
        |lua, ed, (path, text): (String, mlua::LuaString)| {
            // Any bytes: a Luau string is not always UTF-8 (Stage 13e).
            let text = text.as_bytes().to_vec();
            if text.len() > flash_core::fsjob::MAX_READ {
                return Err(err(format!(
                    "fs_write: over {} bytes",
                    flash_core::fsjob::MAX_READ
                )));
            }
            start_fs(
                lua,
                ed,
                FsOpKind::Write {
                    path: fs_path(&path)?,
                    text,
                },
            )
        },
    );
    reg.add_method_mut("__start_fs_mkdir", |lua, ed, path: String| {
        start_fs(lua, ed, FsOpKind::Mkdir(fs_path(&path)?))
    });
    reg.add_method_mut("__start_fs_create", |lua, ed, path: String| {
        start_fs(lua, ed, FsOpKind::Create(fs_path(&path)?))
    });
    reg.add_method_mut(
        "__start_fs_rename",
        |lua, ed, (from, to, o): (String, String, Option<Table>)| {
            let overwrite = flag(&o, "overwrite")?;
            start_fs(
                lua,
                ed,
                FsOpKind::Rename {
                    from: fs_path(&from)?,
                    to: fs_path(&to)?,
                    overwrite,
                },
            )
        },
    );
    reg.add_method_mut(
        "__start_fs_copy",
        |lua, ed, (from, to, o): (String, String, Option<Table>)| {
            let overwrite = flag(&o, "overwrite")?;
            start_fs(
                lua,
                ed,
                FsOpKind::Copy {
                    from: fs_path(&from)?,
                    to: fs_path(&to)?,
                    overwrite,
                },
            )
        },
    );
    reg.add_method_mut("__start_fs_trash", |lua, ed, path: String| {
        start_fs(lua, ed, FsOpKind::Trash(fs_path(&path)?))
    });
    reg.add_method_mut(
        "__start_fs_remove",
        |lua, ed, (path, o): (String, Option<Table>)| {
            let recursive = flag(&o, "recursive")?;
            start_fs(
                lua,
                ed,
                FsOpKind::Remove {
                    path: fs_path(&path)?,
                    recursive,
                },
            )
        },
    );
    // `ed:open(path, {target = "here" | "split" | "vsplit"})`, through an
    // `open:` grant (design §11).
    reg.add_method_mut(
        "__start_open",
        |lua, ed, (path, o): (String, Option<Table>)| {
            let target = match &o {
                Some(t) => t.get::<Option<String>>("target")?,
                None => None,
            };
            let place = match target.as_deref().unwrap_or("here") {
                "here" => flash_core::Place::Focused,
                "split" => flash_core::Place::Split { vertical: false },
                "vsplit" => flash_core::Place::Split { vertical: true },
                other => {
                    return Err(err(format!(
                        "open: target {other:?}: here, split or vsplit"
                    )));
                }
            };
            let path = fs_path(&path)?;
            let ticket = task_ticket(lua)?;
            let fx = ed.ask_plugin_io(
                ed.acting(),
                ticket,
                flash_core::PluginIoOp::Open { path, place },
            );
            noted(lua, fx);
            Ok(ticket)
        },
    );
    // `__start_run{cmd, cwd?, stdin?, timeout_ms?, max_output?}` (Stage
    // 13b): a program through a `run:` grant; the task handle yields.
    reg.add_method_mut("__start_run", |lua, ed, t: Table| {
        use flash_core::procjob::{DEFAULT_OUTPUT, DEFAULT_TIMEOUT, MAX_ARGS, MAX_TIMEOUT, RunJob};
        let cmd: Table = t
            .get::<Option<Table>>("cmd")?
            .ok_or_else(|| err("run: expected {cmd = {program, args...}}"))?;
        if cmd.raw_len() > MAX_ARGS {
            return Err(err(format!("run: at most {MAX_ARGS} arguments")));
        }
        let mut list = Vec::new();
        for v in bulk(&cmd, "run: cmd")? {
            match v {
                Value::String(s) => list.push(s.to_str()?.to_owned()),
                Value::Integer(n) => list.push(n.to_string()),
                Value::Number(n) => list.push(n.to_string()),
                _ => return Err(err("run: cmd holds strings")),
            }
        }
        let cwd = t
            .get::<Option<String>>("cwd")?
            .map(|c| fs_path(&c))
            .transpose()?;
        let stdin = t.get::<Option<String>>("stdin")?;
        let timeout = t
            .get::<Option<f64>>("timeout_ms")?
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
            .map_or(DEFAULT_TIMEOUT, |ms| {
                std::time::Duration::try_from_secs_f64(ms / 1000.0)
                    .unwrap_or(MAX_TIMEOUT)
                    .min(MAX_TIMEOUT)
            });
        let max_output = t
            .get::<Option<usize>>("max_output")?
            .unwrap_or(DEFAULT_OUTPUT);
        let ticket = task_ticket(lua)?;
        let job = RunJob {
            cmd: list,
            cwd,
            stdin,
            timeout,
            max_output,
        };
        let fx = ed.ask_plugin_io(
            ed.acting(),
            ticket,
            flash_core::PluginIoOp::Run(Box::new(job)),
        );
        noted(lua, fx);
        Ok(ticket)
    });
    // `ed:stop_runs()`: ends the plugin's running `ed:run` programs (their
    // whole process groups); each one's task gets its answer, killed. Jobs
    // and terminals are left (Stage 13e).
    reg.add_method_mut("stop_runs", |lua, ed, ()| {
        // No answer comes: no task waits on it (ticket 0 is never one's).
        let fx = ed.ask_plugin_io(ed.acting(), 0, flash_core::PluginIoOp::StopRuns);
        noted(lua, fx);
        Ok(())
    });
    // `ed:spawn{cmd, cwd?, on_stdout?, on_stderr?, on_exit?}` -> Job (Stage
    // 13b): a long-lived program; not a task call, it does not wait.
    reg.add_method_mut("spawn", |lua, ed, t: Table| {
        use flash_core::procjob::{DEFAULT_OUTPUT, MAX_ARGS, MAX_JOBS, RunJob};
        let cmd: Table = t
            .get::<Option<Table>>("cmd")?
            .ok_or_else(|| err("spawn: expected {cmd = {program, args...}}"))?;
        if cmd.raw_len() > MAX_ARGS {
            return Err(err(format!("spawn: at most {MAX_ARGS} arguments")));
        }
        let mut list = Vec::new();
        for v in bulk(&cmd, "spawn: cmd")? {
            match v {
                Value::String(s) => list.push(s.to_str()?.to_owned()),
                Value::Integer(n) => list.push(n.to_string()),
                Value::Number(n) => list.push(n.to_string()),
                _ => return Err(err("spawn: cmd holds strings")),
            }
        }
        let cwd = t
            .get::<Option<String>>("cwd")?
            .map(|c| fs_path(&c))
            .transpose()?;
        let owner = ed.acting();
        let shared = shared_of(lua)?;
        let id = {
            let mut tasks = shared.tasks.borrow_mut();
            if tasks.jobs.values().filter(|j| j.owner == owner).count() >= MAX_JOBS {
                return Err(err(format!("spawn: at most {MAX_JOBS} jobs per plugin")));
            }
            let key = |k: &str| -> mlua::Result<Option<mlua::RegistryKey>> {
                t.get::<Option<Function>>(k)?
                    .map(|f| lua.create_registry_value(f))
                    .transpose()
            };
            let fns = crate::tasks::JobFns {
                owner,
                on_stdout: key("on_stdout")?,
                on_stderr: key("on_stderr")?,
                on_exit: key("on_exit")?,
            };
            tasks.next_job += 1;
            let id = tasks.next_job;
            tasks.jobs.insert(id, fns);
            id
        };
        let job = RunJob {
            cmd: list,
            cwd,
            stdin: None,
            timeout: flash_core::procjob::MAX_TIMEOUT,
            max_output: DEFAULT_OUTPUT,
        };
        let fx = ed.ask_plugin_io(owner, id, flash_core::PluginIoOp::Spawn(Box::new(job)));
        noted(lua, fx);
        lua.create_any_userdata(crate::boundary::Job(owner, id))
    });
    // `ed:watch(path, fn(ed, events))` -> Watch (Stage 13d D3): a file, or
    // a directory's entries, through an `fs.read` grant the frontend
    // checks; `fn` gets each batch of `{path, kind}`. Not a task call.
    reg.add_method_mut("watch", |lua, ed, (path, f): (String, Function)| {
        use flash_core::fsjob::MAX_WATCHES;
        let path = fs_path(&path)?;
        let owner = ed.acting();
        let shared = shared_of(lua)?;
        let id = {
            let mut tasks = shared.tasks.borrow_mut();
            if tasks.watches.values().filter(|w| w.owner == owner).count() >= MAX_WATCHES {
                return Err(err(format!("watch: at most {MAX_WATCHES} per plugin")));
            }
            let f = lua.create_registry_value(f)?;
            tasks.next_job += 1;
            let id = tasks.next_job;
            tasks.watches.insert(id, crate::tasks::WatchFn { owner, f });
            id
        };
        let fx = ed.ask_plugin_io(owner, id, flash_core::PluginIoOp::Watch { path });
        noted(lua, fx);
        lua.create_any_userdata(crate::boundary::Watch(id))
    });
    // `ed:terminal{cmd, cwd?, env?, title?, on_exit?}` -> Buffer (Stage
    // 13d-2 D8): `cmd` in a pseudo-terminal, through a `run:` grant the
    // frontend checks; the buffer shows its screen. `on_exit(ed, code)`
    // after it ends. Not a task call.
    reg.add_method_mut("terminal", |lua, ed, t: Table| {
        use flash_core::procjob::{DEFAULT_OUTPUT, MAX_ARGS, MAX_TIMEOUT, RunJob};
        use flash_core::term::{MAX_TERM_ENV, TermJob};
        let cmd: Table = t
            .get::<Option<Table>>("cmd")?
            .ok_or_else(|| err("terminal: expected {cmd = {program, args...}}"))?;
        if cmd.raw_len() > MAX_ARGS {
            return Err(err(format!("terminal: at most {MAX_ARGS} arguments")));
        }
        let mut list = Vec::new();
        for v in bulk(&cmd, "terminal: cmd")? {
            match v {
                Value::String(s) => list.push(s.to_str()?.to_owned()),
                Value::Integer(n) => list.push(n.to_string()),
                Value::Number(n) => list.push(n.to_string()),
                _ => return Err(err("terminal: cmd holds strings")),
            }
        }
        let Some(first) = list.first().cloned() else {
            return Err(err("terminal: cmd is empty"));
        };
        let cwd = t
            .get::<Option<String>>("cwd")?
            .map(|c| fs_path(&c))
            .transpose()?;
        let mut env = Vec::new();
        if let Some(e) = t.get::<Option<Table>>("env")? {
            for pair in e.pairs::<String, String>() {
                let (k, v) = pair?;
                if k.is_empty() || k.contains(['=', '\0']) || v.contains('\0') {
                    return Err(err(format!("terminal: bad env entry {k:?}")));
                }
                env.push((k, v));
                if env.len() > MAX_TERM_ENV {
                    return Err(err(format!("terminal: at most {MAX_TERM_ENV} env entries")));
                }
            }
        }
        env.sort();
        let title = t.get::<Option<String>>("title")?.unwrap_or(first);
        let on_exit = t
            .get::<Option<Function>>("on_exit")?
            .map(|f| lua.create_registry_value(f))
            .transpose()?;
        let owner = ed.acting();
        let shared = shared_of(lua)?;
        let listed = t.get::<Option<bool>>("listed")?.unwrap_or(false);
        let doc = ed
            .open_terminal(owner, &title, (80, 24), listed)
            .map_err(ext)?;
        let id = {
            let mut tasks = shared.tasks.borrow_mut();
            tasks.next_job += 1;
            let id = tasks.next_job;
            tasks.jobs.insert(
                id,
                crate::tasks::JobFns {
                    owner,
                    on_stdout: None,
                    on_stderr: None,
                    on_exit,
                },
            );
            id
        };
        let job = TermJob {
            doc,
            run: RunJob {
                cmd: list,
                cwd,
                stdin: None,
                timeout: MAX_TIMEOUT,
                max_output: DEFAULT_OUTPUT,
            },
            env,
        };
        let fx = ed.ask_plugin_io(owner, id, flash_core::PluginIoOp::Terminal(Box::new(job)));
        noted(lua, fx);
        lua.create_any_userdata(Buffer(doc))
    });
    // `ed:terminal_send(buffer, text)`: bytes for the plugin's own
    // terminal's program.
    reg.add_method_mut(
        "terminal_send",
        |lua, ed, (b, text): (AnyUserData, mlua::LuaString)| {
            let doc = own_terminal(ed, &b, "terminal_send")?;
            let fx = ed.terminal_send(doc, text.as_bytes().to_vec());
            noted(lua, fx);
            Ok(())
        },
    );
    // `ed:terminal_kill(buffer)`: ends the plugin's own terminal's program
    // (its `on_exit` runs); the buffer stays.
    reg.add_method_mut("terminal_kill", |lua, ed, b: AnyUserData| {
        let doc = own_terminal(ed, &b, "terminal_kill")?;
        let fx = ed.terminal_kill(doc);
        noted(lua, fx);
        Ok(())
    });
    // `ed:terminal_enter(view)`: focuses a terminal pane, its keys going
    // to the program.
    reg.add_method_mut("terminal_enter", |lua, ed, v: AnyUserData| {
        let view = view_of(&v)?;
        let fx = ed.terminal_enter(view);
        noted(lua, fx);
        Ok(())
    });
    // `ed:theme(styles)` -> count (Stage 13d D4): the plugin's theme
    // layer, under the user's `[theme]`; each value `"bold italic"` or
    // `{fg?, bg?, modifiers?}`. nil or `{}` clears it; an unload too.
    reg.add_method_mut("theme", |lua, ed, styles: Option<Table>| {
        use flash_core::theme::Style;
        let mut out = std::collections::BTreeMap::new();
        if let Some(styles) = styles {
            for pair in styles.pairs::<String, Value>() {
                let (scope, value) = pair?;
                if scope.is_empty() || scope.len() > 128 {
                    return Err(err("theme: a scope name of 1 to 128 bytes"));
                }
                if !Editor::themable_scope(&scope) {
                    return Err(err(format!("theme: unknown ui scope {scope:?}")));
                }
                let style = match value {
                    Value::String(s) => {
                        let words: Vec<String> =
                            s.to_str()?.split_whitespace().map(str::to_owned).collect();
                        Style::from_parts(None, None, &words)
                    }
                    Value::Table(t) => {
                        let fg = t.get::<Option<String>>("fg")?;
                        let bg = t.get::<Option<String>>("bg")?;
                        let modifiers = t
                            .get::<Option<Vec<String>>>("modifiers")?
                            .unwrap_or_default();
                        Style::from_parts(fg.as_deref(), bg.as_deref(), &modifiers)
                    }
                    _ => Err("a style is a string or {fg?, bg?, modifiers?}".into()),
                }
                .map_err(|why| err(format!("theme: {scope}: {why}")))?;
                out.insert(scope, style);
                if out.len() > 4096 {
                    return Err(err("theme: at most 4096 scopes"));
                }
            }
        }
        let n = out.len();
        let fx = ed.set_plugin_theme(ed.acting(), out);
        noted(lua, fx);
        Ok(n)
    });
    // `ed:set_focus(v)`: focuses view `v` (shown in the focused tile if it
    // is not on screen) (Stage 13e).
    reg.add_method_mut("set_focus", |lua, ed, v: AnyUserData| {
        ed.set_focus(view_of(&v)?).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                selection: true,
                scroll: true,
                resize: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:modified(v)`: whether view `v`'s document has changes not saved
    // (Stage 13e review).
    reg.add_method("modified", |_, ed, v: AnyUserData| {
        let (_, doc) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        Ok(doc.is_modified())
    });
    // `ed:saves_claimed(v)`: whether a plugin writes the saves of view
    // `v`'s document in place of its text (`Editor::claim_saves`: a
    // notebook shown as cells saves as its JSON). Its text is then not the
    // file's form, so a formatter for the file's name must not read it.
    reg.add_method("saves_claimed", |_, ed, v: AnyUserData| {
        let (view, _) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        Ok(ed.saves_claimed(view.doc()))
    });
    // `ed:language(v)`: the name of the language view `v`'s document is
    // in, or nil (Stage 13e).
    reg.add_method("language", |_, ed, v: AnyUserData| {
        let (view, _) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        Ok(ed.language_name(view.doc()).map(str::to_owned))
    });
    // `ed:indent(v)`: the indent level view `v`'s document uses, as the
    // editor indents (its detected style, else `tab-width` spaces): the
    // width in columns and whether it is a tab (DECISIONS 165).
    reg.add_method("indent", |_, ed, v: AnyUserData| {
        let view = view_of(&v)?;
        let (vw, _) = ed.view_document(view).ok_or_else(|| err("no such view"))?;
        let tab = vw.options().tab_width;
        let style = ed.indent_style(view).ok_or_else(|| err("no such view"))?;
        Ok((
            style.width(tab),
            style == flash_core::indent::IndentStyle::Tabs,
        ))
    });
    // ---- What the explorer and `:plugin-panel` read (Stage 13a-2 T7) ----
    // `ed:path(v)`: the file view `v` shows (its exact form), or nil.
    // Absolute (Stage 14): a file opened by a relative path is named
    // from where Flash started, so plugins can compare paths (an agent's
    // edits name absolute ones).
    reg.add_method("path", |lua, ed, v: AnyUserData| {
        let (_, doc) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        let start = shared_of(lua)?.places.borrow().1.clone();
        let base = ed.working_dir().map_or(start, std::path::Path::to_path_buf);
        let absolute = doc.path().map(|p| {
            if p.is_relative() {
                base.join(p).components().collect::<std::path::PathBuf>()
            } else {
                p.to_path_buf()
            }
        });
        Ok(absolute.as_deref().map(|p| {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                flash_core::fsjob::encode_path(p.as_os_str().as_bytes())
            }
            #[cfg(not(unix))]
            {
                p.to_string_lossy().into_owned()
            }
        }))
    });
    // `ed:granted(scope)`: whether the calling plugin holds grant `scope`
    // (`"save"`, `"run:git"`, …) as written (Stage 13e).
    reg.add_method("granted", |_, ed, scope: String| {
        let Some(want) = flash_core::Capability::from_name(&scope) else {
            return Err(err(format!("granted: {scope:?} is not a grant")));
        };
        Ok(ed.plugin_grants(ed.acting()).caps.contains(&want))
    });
    // `ed:plugins()`: `{name, state = "loaded" | "lazy", cost_us, entries,
    // grants = {{scope, default}}, error?}` per plugin.
    reg.add_method("plugins", |lua, ed, ()| {
        let shared = shared_of(lua)?;
        let list = lua.create_table()?;
        let grants_table = |g: flash_core::GrantSet| -> mlua::Result<Table> {
            let t = lua.create_table()?;
            for c in &g.caps {
                let row = lua.create_table()?;
                row.raw_set("scope", c.name())?;
                row.raw_set("default", g.default)?;
                t.raw_push(row)?;
            }
            Ok(t)
        };
        let loaded = shared.loaded.borrow().clone();
        for (name, owner) in &loaded {
            let row = lua.create_table()?;
            row.raw_set("name", name.as_str())?;
            row.raw_set("state", "loaded")?;
            let (sum, n) = shared
                .costs
                .borrow()
                .get(owner)
                .map_or((0u64, 0usize), |r| {
                    (r.iter().map(|&ns| u64::from(ns)).sum(), r.len())
                });
            row.raw_set(
                "cost_us",
                if n == 0 {
                    0.0
                } else {
                    sum as f64 / n as f64 / 1000.0
                },
            )?;
            row.raw_set("entries", n)?;
            row.raw_set("grants", grants_table(ed.plugin_grants(*owner))?)?;
            if let Some(e) = shared.errors.borrow().get(owner) {
                row.raw_set("error", e.as_str())?;
            }
            list.raw_push(row)?;
        }
        for name in ed.bundled_names() {
            if loaded.iter().any(|(n, _)| n == name) || ed.plugin_disabled(name) {
                continue;
            }
            let row = lua.create_table()?;
            row.raw_set("name", name)?;
            row.raw_set("state", "lazy")?;
            row.raw_set("cost_us", 0.0)?;
            row.raw_set("entries", 0)?;
            row.raw_set(
                "grants",
                grants_table(ed.grants_of(name, &flash_core::bundled_source(name)))?,
            )?;
            list.raw_push(row)?;
        }
        Ok(list)
    });
    // `ed:vm_heap()`: the one shared VM's heap, in bytes.
    reg.add_method("vm_heap", |lua, _, ()| Ok(lua.used_memory()));
    // `ed:clipboard(text)`: the system clipboard, with a `clipboard` grant.
    reg.add_method_mut("clipboard", |lua, ed, text: String| {
        if text.len() > MAX_TEXT_BYTES {
            return Err(err(format!("clipboard: over {MAX_TEXT_BYTES} bytes")));
        }
        ed.set_clipboard(&text).map_err(err)?;
        noted(
            lua,
            flash_core::Effects {
                requests: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:after(ms, fn)` / `ed:every(ms, fn)` -> Timer (`timer:cancel()`).
    for (name, every) in [("after", false), ("every", true)] {
        reg.add_method_mut(name, move |lua, ed, (ms, f): (f64, Function)| {
            if !(0.0..=86_400_000.0).contains(&ms) {
                return Err(err(format!("{name}: 0 to 86400000 ms")));
            }
            let owner = ed.acting();
            let id = ed
                .add_plugin_timer(
                    owner,
                    std::time::Duration::from_secs_f64(ms / 1000.0),
                    every,
                )
                .map_err(ext)?;
            let shared = shared_of(lua)?;
            shared.tasks.borrow_mut().timers.insert(
                id,
                crate::tasks::TimerFn {
                    owner,
                    run: lua.create_registry_value(f)?,
                    every,
                },
            );
            lua.create_any_userdata(crate::boundary::Timer(id))
        });
    }
    // `ed:mode(name, {insert = bool, extend = bool, cursor = "bar"})`.
    reg.add_method_mut("mode", |_, ed, (name, spec): (String, Option<Table>)| {
        let get = |k: &str| -> mlua::Result<bool> {
            spec.as_ref()
                .map_or(Ok(None), |t| t.get::<Option<bool>>(k))
                .map(Option::unwrap_or_default)
        };
        let insert = get("insert")?;
        // A plugin's mode never sends keys to a terminal (Stage 13d-2).
        let flags = ModeFlags {
            insert_unbound: insert,
            terminal_unbound: false,
            min_grapheme: !insert,
            extend: get("extend")?,
        };
        let cursor = cursor_shape(
            spec.as_ref()
                .map_or(Ok(None), |t| t.get::<Option<String>>("cursor"))?,
        )?;
        ed.register_mode(&name, ed.acting(), flags, cursor)
            .map(drop)
            .map_err(ext)
    });
    reg.add_method("mode_of", |_, ed, view: AnyUserData| {
        let view = ed
            .view(view_of(&view)?)
            .ok_or_else(|| err("no such view"))?;
        Ok(ed.modes().info(view.mode()).map(|m| m.name.to_owned()))
    });
    reg.add_method_mut(
        "set_mode",
        |lua, ed, (view, name): (AnyUserData, String)| {
            let view = open_view(ed, &view)?;
            let mode = mode_id(ed, &name)?;
            noted(lua, ed.set_mode(view, mode));
            Ok(())
        },
    );
    // `ed:bind(mode, { keys = command, ... })`: the plugin's key layer for
    // that mode, replacing the one it had.
    reg.add_method_mut("bind", |_, ed, (mode, binds): (String, Table)| {
        let mode = mode_id(ed, &mode)?;
        let pairs: Vec<(String, String)> = binds
            .pairs::<String, String>()
            .collect::<mlua::Result<_>>()?;
        let pairs: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(k, c)| (k.as_str(), c.as_str()))
            .collect();
        ed.bind_keys(ed.acting(), mode, &pairs).map_err(ext)
    });
    // `ed:bind_local(buffer_or_view, mode, {keys = command})` (Stage 13a-1).
    reg.add_method_mut(
        "bind_local",
        |_, ed, (target, mode, binds): (AnyUserData, String, Table)| {
            let target = match target.borrow::<Buffer>() {
                Ok(b) => flash_core::LocalTarget::Doc(b.0),
                Err(_) => flash_core::LocalTarget::View(view_of(&target)?),
            };
            let mode = mode_id(ed, &mode)?;
            let pairs: Vec<(String, String)> = binds
                .pairs::<String, String>()
                .collect::<mlua::Result<_>>()?;
            let pairs: Vec<(&str, &str)> = pairs
                .iter()
                .map(|(k, c)| (k.as_str(), c.as_str()))
                .collect();
            ed.bind_local(ed.acting(), target, mode, &pairs)
                .map_err(ext)
        },
    );
    // `ed:buffer{name, text?, language?, read_only?, listed?}` (Stage 13a-1).
    reg.add_method_mut("buffer", |lua, ed, spec: Table| {
        let name: String = spec.get("name")?;
        let text: String = spec.get::<Option<String>>("text")?.unwrap_or_default();
        if text.len() > MAX_TEXT_BYTES {
            return Err(err(format!("buffer: text over {MAX_TEXT_BYTES} bytes")));
        }
        let spec = flash_core::ScratchSpec {
            name,
            text: flash_core::Text::from(text.as_str()),
            language: spec.get("language")?,
            read_only: spec.get::<Option<bool>>("read_only")?.unwrap_or(false),
            listed: spec.get::<Option<bool>>("listed")?.unwrap_or(false),
        };
        let doc = ed.open_scratch(ed.acting(), spec).map_err(ext)?;
        lua.create_any_userdata(Buffer(doc))
    });
    // `ed:buffer_close(buffer)`: the plugin's own buffer and its views go
    // (a terminal's program too; Stage 13d-2).
    reg.add_method_mut("buffer_close", |lua, ed, b: AnyUserData| {
        let doc = buffer_of(&b)?;
        ed.close_scratch(ed.acting(), doc).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                selection: true,
                requests: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:set_text(buffer, text)`: the plugin's own buffer, whole.
    reg.add_method_mut("set_text", |lua, ed, (b, text): (AnyUserData, String)| {
        if text.len() > MAX_TEXT_BYTES {
            return Err(err(format!("set_text: text over {MAX_TEXT_BYTES} bytes")));
        }
        let doc = buffer_of(&b)?;
        let fx = ed
            .replace_scratch_text(ed.acting(), doc, &text)
            .map_err(|_| err("set_text: not a buffer of this plugin"))?;
        noted(lua, fx);
        Ok(())
    });
    // `ed:append(buffer, text)` -> the buffer's new length (Stage 14a):
    // the plugin's own buffer, at its end; O(text) for a read-only one.
    reg.add_method_mut("append", |lua, ed, (b, text): (AnyUserData, String)| {
        if text.len() > MAX_TEXT_BYTES {
            return Err(err(format!("append: text over {MAX_TEXT_BYTES} bytes")));
        }
        let doc = buffer_of(&b)?;
        let fx = ed
            .append_scratch_text(ed.acting(), doc, &text)
            .map_err(|_| err("append: not a buffer of this plugin"))?;
        noted(lua, fx);
        Ok(ed.document(doc).map_or(0, |d| d.text().byte_len()))
    });
    // `ed:data_dir()` -> the plugin's own directory (Stage 14a):
    // `$XDG_DATA_HOME/flash/plugins/<name>`, readable and writable by it
    // without a grant (made on its first file operation).
    reg.add_method("data_dir", |lua, ed, ()| {
        let name = ed
            .owner_name(ed.acting())
            .map(str::to_owned)
            .ok_or_else(|| err("data_dir: no plugin is acting"))?;
        let data = shared_of(lua)?.places.borrow().2.clone();
        let dir = data.join("flash/plugins").join(name);
        Ok(crate::boundary::encode_path(&dir))
    });
    // `ed:panel{kind, side?, size?, collapse_below?, title?, header?,
    // footer?, panes = {{buffer, width?, primary?}, …}, focus?}` -> Panel
    // (Stage 13a-1; laid out in Rust).
    reg.add_method_mut("panel", |lua, ed, spec: Table| {
        let spec_rs = panel_spec(&spec)?;
        let focus = spec
            .get::<Option<usize>>("focus")?
            .map(|i| {
                i.checked_sub(1)
                    .ok_or_else(|| err("panel: focus is 1-based"))
            })
            .transpose()?;
        let id = ed.open_panel(ed.acting(), spec_rs, focus).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                ..flash_core::Effects::default()
            },
        );
        lua.create_any_userdata(Panel(id))
    });
    // `ed:panel_pane(panel, i)` -> the View of pane `i` (1-based).
    reg.add_method("panel_pane", |lua, ed, (p, i): (AnyUserData, usize)| {
        let id = p.borrow::<Panel>()?.0;
        let v = *i
            .checked_sub(1)
            .and_then(|i| ed.panel_views(id).get(i))
            .ok_or_else(|| err("no such pane"))?;
        view_object(lua, ed, v)
    });
    // `ed:panel_set(panel, {title?, header?, footer?})`.
    reg.add_method_mut("panel_set", |lua, ed, (p, t): (AnyUserData, Table)| {
        let id = p.borrow::<Panel>()?.0;
        let get = |k: &str| t.get::<Option<String>>(k);
        ed.set_panel_text(
            ed.acting(),
            id,
            get("title")?,
            get("header")?,
            get("footer")?,
        )
        .map_err(ext)?;
        if let Some(size) = size_of(t.get("size")?)? {
            ed.set_panel_size(ed.acting(), id, size).map_err(ext)?;
        }
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:panel_focus(panel, i)`.
    reg.add_method_mut("panel_focus", |lua, ed, (p, i): (AnyUserData, usize)| {
        let id = p.borrow::<Panel>()?.0;
        let i = i.checked_sub(1).ok_or_else(|| err("panes are 1-based"))?;
        ed.focus_panel(ed.acting(), id, i).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                selection: true,
                scroll: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:panel_close(panel)`.
    reg.add_method_mut("panel_close", |lua, ed, p: AnyUserData| {
        let id = p.borrow::<Panel>()?.0;
        ed.close_panel(ed.acting(), id).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                selection: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:show(buffer, {target = "here" | "split" | "vsplit" | "auto"})`
    // -> View (DECISIONS 174): the plugin's own buffer in the focused
    // tile (a hidden view of it reused), or in a new tile below, beside,
    // or along the focused tile's longer side; focused.
    reg.add_method_mut("show", |lua, ed, (b, o): (AnyUserData, Option<Table>)| {
        let doc = buffer_of(&b)?;
        let target = match &o {
            Some(t) => t.get::<Option<String>>("target")?,
            None => None,
        };
        let at = match target.as_deref().unwrap_or("here") {
            "here" => flash_core::ShowAt::Here,
            "split" => flash_core::ShowAt::Split { vertical: false },
            "vsplit" => flash_core::ShowAt::Split { vertical: true },
            "auto" => flash_core::ShowAt::Auto,
            other => {
                return Err(err(format!(
                    "show: target {other:?}: here, split, vsplit or auto"
                )));
            }
        };
        let view = ed.show_buffer(ed.acting(), doc, at).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                selection: true,
                scroll: true,
                ..flash_core::Effects::default()
            },
        );
        view_object(lua, ed, view)
    });
    // `ed:buffer_of(view)`: the buffer a view shows.
    reg.add_method("buffer_of", |lua, ed, v: AnyUserData| {
        let (view, _) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        lua.create_any_userdata(Buffer(view.doc()))
    });
}

/// Options and markers.
fn options_and_markers(reg: &mut mlua::UserDataRegistry<Editor>) {
    // `ed:option{name, doc, kind, default, min, max, choices, max_len}`.
    reg.add_method_mut("option", |_, ed, spec: Table| {
        let name: String = spec.get("name")?;
        let doc: String = spec.get::<Option<String>>("doc")?.unwrap_or_default();
        let kind = option_kind(&spec)?;
        let default = to_option(&name, &kind, spec.get("default")?)?;
        ed.register_option(&name, ed.acting(), &doc, kind, default)
            .map(drop)
            .map_err(ext)
    });
    // The value `view` sees, or the global one without a view.
    reg.add_method(
        "get",
        |lua, ed, (name, view): (String, Option<AnyUserData>)| {
            let id = option_id(ed, &name)?;
            let view = view.as_ref().map(|v| open_view(ed, v)).transpose()?;
            let info = ed.options().info(id).ok_or_else(|| err("no such option"))?;
            match ed.option(id, view) {
                Some(v) => from_option(lua, &name, info.kind, &v),
                None => Ok(Value::Nil),
            }
        },
    );
    // Sets the value for `view`, or globally without a view.
    reg.add_method_mut(
        "set",
        |lua, ed, (name, value, view): (String, Value, Option<AnyUserData>)| {
            let id = option_id(ed, &name)?;
            let scope = match view.as_ref().map(|v| open_view(ed, v)).transpose()? {
                Some(v) => Scope::View(v),
                None => Scope::Global,
            };
            let kind = ed
                .options()
                .info(id)
                .ok_or_else(|| err("no such option"))?
                .kind
                .clone();
            let value = to_option(&name, &kind, value)?;
            ed.set_option(scope, id, value).map_err(ext)?;
            noted(
                lua,
                Effects {
                    text: true,
                    scroll: true,
                    ..Effects::default()
                },
            );
            Ok(())
        },
    );
    // One marker per `start, end` pair in the view's document, in the
    // plugin's own namespace, drawn in theme scope `scope`;
    // `{read_only = true}` refuses edits inside them (Stage 13c D9).
    reg.add_method_mut(
        "mark",
        |lua, ed, (view, flat, scope, opts): (AnyUserData, Table, String, Option<Table>)| {
            let read_only = opts
                .as_ref()
                .map(|t| t.get::<Option<bool>>("read_only"))
                .transpose()?
                .flatten()
                .unwrap_or(false);
            let view = view_of(&view)?;
            let doc = ed.view(view).ok_or_else(|| err("no such view"))?.doc();
            let ends = wholes(&flat, "mark")?;
            if !ends.len().is_multiple_of(2) {
                return Err(err("mark: start, end pairs"));
            }
            let owner = ed.acting();
            let ns = ed
                .register_namespace(&namespace_name(ed)?, owner)
                .map_err(ext)?;
            let scope = ed.plugin_scope(&scope).map_err(err)?;
            let specs = ends
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[start, end]| MarkerSpec {
                    decoration: Some(scope),
                    read_only,
                    ..MarkerSpec::new(start, end, ns, owner)
                });
            let n = ed.add_markers(doc, specs).map_err(ext)?.len();
            noted(
                lua,
                Effects {
                    markers: true,
                    ..Effects::default()
                },
            );
            Ok(n)
        },
    );
    // `ed:decorate(v, {{line, sign?, sign_scope?, line_scope?, text?,
    // text_scope?}, ...})` (Stage 13c): line decorations as markers in
    // the plugin's namespace (gone with `unmark`); a count.
    reg.add_method_mut(
        "decorate",
        |lua, ed, (view, items): (AnyUserData, Table)| {
            use flash_core::marker::{Decor, Sign};
            let view = view_of(&view)?;
            let doc = ed.view(view).ok_or_else(|| err("no such view"))?.doc();
            let owner = ed.acting();
            let ns = ed
                .register_namespace(&namespace_name(ed)?, owner)
                .map_err(ext)?;
            let mut list = Vec::new();
            for item in bulk(&items, "decorate")? {
                let Value::Table(t) = item else {
                    return Err(err("decorate: each item is a table {line, ...}"));
                };
                let line = whole(&t.get::<Value>("line")?)?;
                let scope = |ed: &mut Editor,
                             key: &str,
                             default: &str|
                 -> mlua::Result<flash_core::marker::ScopeId> {
                    let name = t
                        .get::<Option<String>>(key)?
                        .unwrap_or_else(|| default.to_owned());
                    ed.plugin_scope(&name).map_err(err)
                };
                let sign = match t.get::<Option<String>>("sign")? {
                    Some(s) => {
                        let mut chars = s.chars();
                        match (chars.next(), chars.next()) {
                            (Some(ch), None) if !ch.is_control() => Some(Sign {
                                ch,
                                scope: scope(ed, "sign_scope", "ui.sign.changed")?,
                            }),
                            _ => return Err(err("decorate: a sign is one character")),
                        }
                    }
                    None => None,
                };
                let line_scope = match t.get::<Option<String>>("line_scope")? {
                    Some(name) => Some(ed.plugin_scope(&name).map_err(err)?),
                    None => None,
                };
                let text = match t.get::<Option<String>>("text")? {
                    Some(s) if s.len() > 256 || s.contains(['\n', '\r']) => {
                        return Err(err("decorate: text is one line of at most 256 bytes"));
                    }
                    Some(s) => Some((
                        s.into_boxed_str(),
                        scope(ed, "text_scope", "ui.virtual-text")?,
                    )),
                    None => None,
                };
                list.push((
                    line,
                    Decor {
                        sign,
                        line_scope,
                        text,
                    },
                ));
            }
            let n = ed.decorate_lines(doc, ns, owner, list).map_err(ext)?.len();
            noted(
                lua,
                Effects {
                    markers: true,
                    resize: true,
                    ..Effects::default()
                },
            );
            Ok(n)
        },
    );
    // Inlays, folds and blocks (ADR-015), in the view's document, owned
    // by the plugin (gone with it).
    fn display_noted(lua: &Lua) {
        noted(
            lua,
            Effects {
                markers: true,
                scroll: true,
                ..Effects::default()
            },
        );
    }
    fn view_doc(ed: &Editor, view: &AnyUserData) -> mlua::Result<flash_core::DocumentId> {
        let view = view_of(view)?;
        Ok(ed.view(view).ok_or_else(|| err("no such view"))?.doc())
    }
    // `ed:inlays(v, {{offset, text, kind?, scope?}, ...})`: replaces the
    // plugin's inlays; a count.
    reg.add_method_mut("inlays", |lua, ed, (view, items): (AnyUserData, Table)| {
        use flash_core::display::InlayKind;
        let doc = view_doc(ed, &view)?;
        let mut list = Vec::new();
        for item in bulk(&items, "inlays")? {
            let Value::Table(t) = item else {
                return Err(err("inlays: each item is a table {offset, text, ...}"));
            };
            let offset = whole(&t.get::<Value>("offset")?)?;
            let text: String = t.get("text")?;
            let kind = match t.get::<Option<String>>("kind")? {
                None => InlayKind::Custom,
                Some(k) => InlayKind::parse(&k)
                    .ok_or_else(|| err("inlays: kind is type, parameter, blame or custom"))?,
            };
            let scope = t.get::<Option<String>>("scope")?;
            let text = ed.plugin_styled(&text, scope.as_deref()).map_err(err)?;
            list.push((offset, kind, text));
        }
        let owner = ed.acting();
        let n = ed.set_inlays(doc, owner, list).map_err(ext)?.len();
        display_noted(lua);
        Ok(n)
    });
    // `ed:fold(v, start, end, {collapsed?, placeholder?})`: folds the
    // lines of `start..end` (collapsed unless `collapsed = false`); its ID.
    reg.add_method_mut(
        "fold",
        |lua, ed, (view, start, end, opts): (AnyUserData, Value, Value, Option<Table>)| {
            let doc = view_doc(ed, &view)?;
            let (start, end) = (whole(&start)?, whole(&end)?);
            let (collapsed, placeholder) = match &opts {
                Some(o) => (
                    o.get::<Option<bool>>("collapsed")?.unwrap_or(true),
                    o.get::<Option<String>>("placeholder")?,
                ),
                None => (true, None),
            };
            let placeholder = match placeholder {
                Some(p) => Some(ed.plugin_styled(&p, None).map_err(err)?),
                None => None,
            };
            let owner = ed.acting();
            let id = ed
                .add_fold(doc, owner, start..end, placeholder, collapsed)
                .map_err(ext)?;
            display_noted(lua);
            Ok(id.0)
        },
    );
    // `ed:unfold(v, id)`: removes one of the plugin's folds; whether it was.
    reg.add_method_mut("unfold", |lua, ed, (view, id): (AnyUserData, u64)| {
        let doc = view_doc(ed, &view)?;
        let owner = ed.acting();
        let removed = ed.remove_fold_of(doc, owner, flash_core::display::FoldId(id));
        if removed {
            display_noted(lua);
        }
        Ok(removed)
    });
    // `ed:toggle_fold(v, offset)`: collapses or opens the innermost fold
    // over the line holding `offset`; collapsed after, or nil if none.
    reg.add_method_mut(
        "toggle_fold",
        |lua, ed, (view, offset): (AnyUserData, Value)| {
            let doc = view_doc(ed, &view)?;
            let collapsed = ed.toggle_fold_at(doc, whole(&offset)?);
            if collapsed.is_some() {
                display_noted(lua);
            }
            Ok(collapsed)
        },
    );
    // `ed:block(v, offset, "above"|"below", rows)`: rows of virtual text
    // at the line holding `offset`; each row a string or a sequence of
    // `{text, scope?}`. Its ID.
    reg.add_method_mut(
        "block",
        |lua, ed, (view, offset, placement, rows): (AnyUserData, Value, String, Table)| {
            use flash_core::display::BlockPlacement;
            let doc = view_doc(ed, &view)?;
            let placement = BlockPlacement::parse(&placement)
                .ok_or_else(|| err("block: placement is above or below"))?;
            let mut lines = Vec::new();
            for row in bulk(&rows, "block")? {
                let pieces = match row {
                    Value::String(s) => vec![ed.plugin_styled(&s.to_str()?, None).map_err(err)?],
                    Value::Table(pieces) => {
                        let mut out = Vec::new();
                        for piece in bulk(&pieces, "block")? {
                            let Value::Table(p) = piece else {
                                return Err(err("block: a piece is a table {text, scope?}"));
                            };
                            let text: String = p.get("text")?;
                            let scope = p.get::<Option<String>>("scope")?;
                            out.push(ed.plugin_styled(&text, scope.as_deref()).map_err(err)?);
                        }
                        out
                    }
                    _ => return Err(err("block: a row is a string or a sequence of pieces")),
                };
                lines.push(pieces);
            }
            let owner = ed.acting();
            let id = ed
                .add_block(doc, owner, whole(&offset)?, placement, lines)
                .map_err(ext)?;
            display_noted(lua);
            Ok(id.0)
        },
    );
    // `ed:unblock(v, id)`: removes one of the plugin's blocks.
    reg.add_method_mut("unblock", |lua, ed, (view, id): (AnyUserData, u64)| {
        let doc = view_doc(ed, &view)?;
        let owner = ed.acting();
        let removed = ed.remove_block_of(doc, owner, flash_core::display::BlockId(id));
        if removed {
            display_noted(lua);
        }
        Ok(removed)
    });
    // `ed:clear_display(kind?)`: removes the plugin's inlays, folds or
    // blocks (`kind` "inlays", "folds", "blocks"; nil: all) from every
    // buffer; how many.
    reg.add_method_mut("clear_display", |lua, ed, kind: Option<String>| {
        use flash_core::display::DisplayKind;
        let kinds: &[DisplayKind] = match kind.as_deref() {
            None => &[DisplayKind::Inlays, DisplayKind::Folds, DisplayKind::Blocks],
            Some("inlays") => &[DisplayKind::Inlays],
            Some("folds") => &[DisplayKind::Folds],
            Some("blocks") => &[DisplayKind::Blocks],
            Some(_) => return Err(err("clear_display: kind is inlays, folds or blocks")),
        };
        let owner = ed.acting();
        let n: usize = kinds
            .iter()
            .map(|&k| ed.clear_display(None, owner, k))
            .sum();
        display_noted(lua);
        Ok(n)
    });
    // Multibuffers (ADR-018): `ed:multibuffer(title)` an ID;
    // `ed:excerpt(mb, v, first, last, context?)` lines of `v`'s buffer
    // (0-based, `context` more around), an excerpt ID;
    // `ed:clear_multibuffer(mb)`; `ed:show_multibuffer(mb)` its view.
    fn multibuffer_id(id: &Value) -> mlua::Result<flash_core::MultiBufferId> {
        use slotmap::KeyData;
        Ok(flash_core::MultiBufferId::from(KeyData::from_ffi(
            whole(id)? as u64,
        )))
    }
    reg.add_method_mut("multibuffer", |_, ed, title: String| {
        use slotmap::Key;
        let mb = ed.create_multibuffer(ed.acting(), &title).map_err(ext)?;
        Ok(mb.data().as_ffi())
    });
    reg.add_method_mut(
        "excerpt",
        |lua, ed, (mb, view, first, last, context): (Value, AnyUserData, Value, Value, Option<Value>)| {
            let mb = multibuffer_id(&mb)?;
            let doc = view_doc(ed, &view)?;
            let context = context.as_ref().map(whole).transpose()?.unwrap_or(0);
            let (id, fx) = ed
                .push_excerpt(
                    mb,
                    ed.acting(),
                    flash_core::ExcerptSource::Document(doc),
                    whole(&first)?,
                    whole(&last)?,
                    context,
                )
                .map_err(ext)?;
            noted(lua, fx.or(redraw()));
            Ok(id.0)
        },
    );
    reg.add_method_mut("clear_multibuffer", |lua, ed, mb: Value| {
        let mb = multibuffer_id(&mb)?;
        let fx = ed.clear_multibuffer(mb, ed.acting()).map_err(ext)?;
        noted(lua, fx.or(redraw()));
        Ok(())
    });
    reg.add_method_mut("show_multibuffer", |lua, ed, mb: Value| {
        let mb = multibuffer_id(&mb)?;
        let doc = ed
            .multibuffer_document(mb)
            .ok_or_else(|| err("no such multibuffer"))?;
        let view = ed.open_view(doc).map_err(ext)?;
        noted(lua, redraw());
        view_object(lua, ed, view)
    });
    // Removes the plugin's markers from the view's document.
    reg.add_method_mut("unmark", |lua, ed, view: AnyUserData| {
        let view = view_of(&view)?;
        let doc = ed.view(view).ok_or_else(|| err("no such view"))?.doc();
        let owner = ed.acting();
        let Some(ns) = ed
            .namespace(&namespace_name(ed)?)
            .filter(|&ns| ed.namespace_info(ns).is_some_and(|(_, o)| o == owner))
        else {
            return Ok(0);
        };
        let n = ed.clear_namespace_in(doc, ns);
        if n > 0 {
            noted(
                lua,
                Effects {
                    markers: true,
                    ..Effects::default()
                },
            );
        }
        Ok(n)
    });
}

/// Messages, running commands, and the plugin's own lifecycle.
fn control(reg: &mut mlua::UserDataRegistry<Editor>) {
    reg.add_method_mut("notify", |lua, ed, text: mlua::LuaString| {
        let text = short(&text, "notify")?;
        noted(lua, ed.notify(text));
        Ok(())
    });
    // `ed:diagnostics(v)` -> `{{line, col, end_line, end_col, start, end,
    // severity, message}, ...}` (Stage 13c D8): the document's, as they
    // stand now, by start; lines from 0, columns in bytes from 0.
    reg.add_method("diagnostics", |lua, ed, v: AnyUserData| {
        let (w, doc) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        let text = doc.text();
        let list = ed.diagnostics_of(w.doc());
        let out = lua.create_table_with_capacity(list.len(), 0)?;
        let place = |at: usize| -> (usize, usize) {
            let line = text.line_of_offset(at).unwrap_or(0);
            (line, at - text.line_start(line).unwrap_or(0))
        };
        for (start, end, severity, message) in list {
            let t = lua.create_table_with_capacity(0, 8)?;
            let (line, col) = place(start);
            let (end_line, end_col) = place(end);
            t.raw_set("line", line)?;
            t.raw_set("col", col)?;
            t.raw_set("end_line", end_line)?;
            t.raw_set("end_col", end_col)?;
            t.raw_set("start", start)?;
            t.raw_set("end", end)?;
            t.raw_set("severity", severity.name())?;
            t.raw_set("message", message)?;
            out.raw_push(t)?;
        }
        Ok(out)
    });
    // `ed:screen()` -> width, height in cells (Stage 13c).
    reg.add_method("screen", |_, ed, ()| Ok(ed.screen()));
    // `ed:pending()` -> `{keys = {name, ...}, next = {{key, command?,
    // doc?, prefix}, ...}}` or nil (Stage 13c D6): the unfinished key
    // sequence and what may follow it.
    reg.add_method("pending", |lua, ed, ()| {
        let Some(p) = ed.pending_keys() else {
            return Ok(Value::Nil);
        };
        let keys = lua.create_table_with_capacity(p.keys.len(), 0)?;
        for k in &p.keys {
            keys.raw_push(flash_core::key_name(*k))?;
        }
        let next = lua.create_table_with_capacity(p.next.len(), 0)?;
        for c in &p.next {
            let row = lua.create_table_with_capacity(0, 4)?;
            row.raw_set("key", flash_core::key_name(c.key))?;
            if let Some((name, doc)) = &c.command {
                row.raw_set("command", name.as_str())?;
                row.raw_set("doc", doc.as_str())?;
            }
            row.raw_set("prefix", c.prefix)?;
            next.raw_push(row)?;
        }
        let t = lua.create_table_with_capacity(0, 2)?;
        t.raw_set("keys", keys)?;
        t.raw_set("next", next)?;
        Ok(Value::Table(t))
    });
    // `ed:toast(text, {ms?, scope?, id?})` -> id (Stage 13c D3): a short
    // message bottom-right; with `id`, that toast is replaced (progress).
    reg.add_method_mut("toast", |lua, ed, (text, opts): (String, Option<Table>)| {
        let get = |k: &str| -> mlua::Result<Value> {
            opts.as_ref().map_or(Ok(Value::Nil), |t| t.get::<Value>(k))
        };
        let ms = match get("ms")? {
            Value::Nil => None,
            v => {
                let ms = whole(&v)?;
                Some(std::time::Duration::from_millis(ms as u64))
            }
        };
        let scope = match get("scope")? {
            Value::Nil => None,
            Value::String(s) => Some(s.to_str()?.to_owned()),
            _ => return Err(err("toast: scope is a string")),
        };
        let id = match get("id")? {
            Value::Nil => None,
            v => Some(whole(&v)? as u64),
        };
        let (id, fx) = ed
            .toast(ed.acting(), &text, ms, scope.as_deref(), id)
            .map_err(ext)?;
        noted(lua, fx);
        Ok(id)
    });
    // The init script's alone: queues a load, served after its chunk
    // (DECISIONS 141–142).
    reg.add_method_mut("load_plugin", |lua, ed, path: String| {
        if shared_of(lua)?.init.get() != Some(ed.acting()) {
            return Err(err("load_plugin: only the init script loads plugins"));
        }
        noted(
            lua,
            ed.run_named("plugin-load", &context(Some(&path), None)),
        );
        Ok(())
    });
    // Removes the calling plugin at once (it registers nothing more) and
    // queues its unload, so the host forgets it too.
    reg.add_method_mut("unload", |lua, ed, ()| {
        let owner = ed.acting();
        let name = plugin_name(ed)?;
        ed.remove_owner(owner);
        noted(
            lua,
            ed.run_named("plugin-unload", &context(Some(&name), None)),
        );
        Ok(())
    });
    // Can enter the VM again: borrows the handle for the nested entry.
    reg.add_function(
        "run",
        |lua,
         (handle, name, arg, n, view): (
            AnyUserData,
            Value,
            Option<mlua::LuaString>,
            Option<Value>,
            Option<AnyUserData>,
        )| {
            let name = match name {
                Value::String(s) => s.to_str()?.to_owned(),
                // `ed:run{cmd = ...}`: a program, which waits (Stage 13b).
                Value::Table(_) => {
                    return Err(err(
                        "run{cmd = ...}: only in a task (ed:task(function(ed) ... end))",
                    ));
                }
                _ => return Err(err("run: a command name, or {cmd = {...}} in a task")),
            };
            let arg = arg.map(|a| short(&a, "run")).transpose()?;
            let n = count(n)?;
            // On view `view`, if given (Stage 13e), else the focused one.
            let view = view.as_ref().map(view_of).transpose()?;
            let fx = handle.borrow_mut_scoped::<Editor, _>(|ed| {
                if let Some(v) = view
                    && ed.view(v).is_none()
                {
                    return Err(err("run: no such view"));
                }
                let cx = Context {
                    view,
                    ..context(arg.as_deref(), n)
                };
                Ok(ed.run_named(&name, &cx))
            })??;
            noted(lua, fx);
            Ok(())
        },
    );
    // `ed:caller()`: inside an override, the name of the plugin that made
    // the call it handles, or nil for the user (Stage 13e review: an
    // override must not do with its own grants what its caller may not).
    reg.add_function("caller", |lua, handle: AnyUserData| {
        let call = shared_of(lua)?.call.borrow().clone();
        handle.borrow_scoped::<Editor, _>(|ed| {
            call.filter(|c| c.caller != flash_core::Owner::BUILTIN)
                .and_then(|c| ed.owner_name(c.caller).map(str::to_owned))
        })
    });
    // `ed:target()`: the view the running command acts on (its caller's,
    // else the focused one), or nil (Stage 13e: an override's view).
    reg.add_function("target", |lua, handle: AnyUserData| {
        let target = shared_of(lua)?.target.get();
        handle.borrow_scoped::<Editor, _>(|ed| {
            match target
                .filter(|&v| ed.view(v).is_some())
                .or_else(|| ed.focus())
            {
                Some(v) => view_object(lua, ed, v).map(Value::UserData),
                None => Ok(Value::Nil),
            }
        })?
    });
    // What the caller's override of `name` hides (DECISIONS 138).
    reg.add_function(
        "run_beneath",
        |lua,
         (handle, name, arg, n): (AnyUserData, String, Option<mlua::LuaString>, Option<Value>)| {
            let arg = arg.map(|a| short(&a, "run_beneath")).transpose()?;
            let n = count(n)?;
            // No arguments, for the command being overridden: the call as
            // it came, as its caller (Stage 13e: a save-as still asks
            // about an existing file, as the user would).
            let call = shared_of(lua)?.call.borrow().clone();
            let acting = handle.borrow_scoped::<Editor, _>(Editor::acting)?;
            // Only the override's own plugin passes its call on (another
            // running inside it, a service's provider, acts as itself).
            if arg.is_none()
                && n.is_none()
                && let Some(call) = call.filter(|c| c.name == name && c.owner == acting)
            {
                let fx = handle.borrow_mut_scoped::<Editor, _>(|ed| {
                    let owner = ed.acting();
                    let cx = Context {
                        view: call.view,
                        arg: call.arg.as_deref(),
                        count: call.count.and_then(NonZeroUsize::new),
                    };
                    ed.acting_as(call.caller, |ed| ed.run_beneath(owner, &name, &cx))
                })?;
                noted(lua, fx);
                return Ok(());
            }
            // On the view the override's caller targeted (owner review).
            let target = shared_of(lua)?.target.get();
            let fx = handle.borrow_mut_scoped::<Editor, _>(|ed| {
                let owner = ed.acting();
                let cx = Context {
                    view: target,
                    ..context(arg.as_deref(), n)
                };
                ed.run_beneath(owner, &name, &cx)
            })?;
            noted(lua, fx);
            Ok(())
        },
    );
}
