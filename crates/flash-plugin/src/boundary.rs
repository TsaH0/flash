//! The boundary (DECISIONS 129): the VM, every entry into a script, and
//! the methods of the editor handle scripts get.
//!
//! An entry lends the `&mut Editor` it was called with through
//! [`Lua::scope`]: the handle is valid for that call only (a handle kept
//! past it is "destructed"). Leaf methods borrow the handle; `run`, which
//! can enter the VM again, borrows it with `borrow_mut_scoped` and lends a
//! reborrow to the nested entry, so an inner script that touches an outer
//! handle gets a borrow error instead of aliasing. Entries nest at most
//! [`MAX_NESTING`] deep, each under the tighter of its own budget and its
//! caller's deadline, with its plugin's owner acting.

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flash_core::{
    ChangeSet, Context, CursorShape, Editor, EditorEvent, Effects, EventKinds, ModeFlags, Owner,
    ProposeError, Range, Revision, Selection, Transaction, ViewId,
};
use mlua::{
    AnyUserData, Function, Lua, LuaOptions, RegistryKey, StdLib, Table, UserDataMethods, Value,
    VmState,
};

use crate::{Limits, PluginError};

/// Entries into scripts in progress at once, at most.
pub const MAX_NESTING: u32 = 64;
/// The most text one `ed:text` call returns.
pub const MAX_TEXT_BYTES: usize = 1 << 20;

/// State every entry shares: in `Cell`s, never borrowed across a call.
pub(crate) struct Shared {
    limits: Cell<Limits>,
    depth: Cell<u32>,
    deadline: Cell<Option<Instant>>,
    error: Cell<Option<PluginError>>,
    /// What editor calls inside the current entry reported (a mode
    /// change, a message, a nested command), for the entry's result.
    fx: Cell<Effects>,
}

impl Shared {
    pub(crate) fn take_error(&self) -> Option<PluginError> {
        self.error.take()
    }

    pub(crate) fn set_limits(&self, limits: Limits) {
        self.limits.set(limits);
    }
}

/// The error the interrupt raises when the deadline has passed.
#[derive(Debug)]
struct Interrupt;

impl fmt::Display for Interrupt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("interrupted")
    }
}

impl std::error::Error for Interrupt {}

/// A view, as scripts hold it.
#[derive(Clone, Copy)]
struct View(ViewId);

/// A Lua value a script keeps in view state.
struct Kept(RegistryKey);

/// Globals the sandbox removes: loading code, printing to the terminal,
/// and the environment functions.
const REMOVED: &[&str] = &[
    "print",
    "loadstring",
    "load",
    "dofile",
    "require",
    "getfenv",
    "setfenv",
];

/// The VM: safe libraries only, the removals above and random numbers
/// gone (a recorded trace must replay the same), the standard library
/// read-only, the memory limit, the interrupt, and the editor handle's
/// methods.
pub(crate) fn new_vm(limits: Limits) -> mlua::Result<(Lua, Rc<Shared>)> {
    let libs = StdLib::TABLE
        | StdLib::STRING
        | StdLib::UTF8
        | StdLib::BIT
        | StdLib::MATH
        | StdLib::BUFFER
        | StdLib::COROUTINE;
    let lua = Lua::new_with(libs, LuaOptions::new())?;
    let globals = lua.globals();
    for &name in REMOVED {
        globals.raw_set(name, Value::Nil)?;
    }
    let math: Table = globals.raw_get("math")?;
    math.raw_set("random", Value::Nil)?;
    math.raw_set("randomseed", Value::Nil)?;
    lua.sandbox(true)?;
    lua.set_memory_limit(limits.memory)?;
    let shared = Rc::new(Shared {
        limits: Cell::new(limits),
        depth: Cell::new(0),
        deadline: Cell::new(None),
        error: Cell::new(None),
        fx: Cell::new(Effects::default()),
    });
    let clock = Rc::clone(&shared);
    lua.set_interrupt(move |_| match clock.deadline.get() {
        Some(due) if Instant::now() >= due => Err(mlua::Error::external(Interrupt)),
        _ => Ok(VmState::Continue),
    });
    lua.set_app_data(Rc::clone(&shared));
    lua.register_userdata_type::<View>(|_| {})?;
    register_editor(&lua)?;
    Ok((lua, shared))
}

/// Compiles `source` without running it: whether it would load.
pub(crate) fn compile(lua: &Lua, name: &str, source: &str) -> Result<(), PluginError> {
    lua.load(source)
        .set_name(format!("={name}"))
        .into_function()
        .map(drop)
        .map_err(|e| PluginError::Load(innermost(&e)))
}

/// Compiles `source` with its own globals and runs it with the handle;
/// its globals, and what it changed (as a command reports it, editor
/// calls' effects included).
pub(crate) fn run_chunk(
    lua: &Lua,
    shared: &Shared,
    editor: &mut Editor,
    owner: Owner,
    name: &str,
    source: &str,
) -> Result<(Table, Effects), PluginError> {
    let env = plugin_env(lua).map_err(classify)?;
    let chunk = lua
        .load(source)
        .set_name(format!("={name}"))
        .set_environment(env.clone())
        .into_function()
        .map_err(|e| PluginError::Load(innermost(&e)))?;
    let budget = shared.limits.get().command_budget;
    let before = seen(editor);
    let result = enter(lua, shared, owner, budget, editor, |handle| {
        chunk.call::<()>(handle)
    });
    // Taken either way: a failed load's effects are not the next entry's.
    let fx = changed(editor, before).or(shared.fx.take());
    result.map(|()| (env, fx))
}

/// A plugin's globals: its own writes, the shared library underneath.
fn plugin_env(lua: &Lua) -> mlua::Result<Table> {
    let env = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.raw_set("__index", lua.globals())?;
    env.set_metatable(Some(meta))?;
    Ok(env)
}

/// One entry into the VM: `call` gets a handle to `editor`, valid for the
/// call, with `owner` acting.
fn enter(
    lua: &Lua,
    shared: &Shared,
    owner: Owner,
    budget: Duration,
    editor: &mut Editor,
    call: impl FnOnce(AnyUserData) -> mlua::Result<()>,
) -> Result<(), PluginError> {
    let depth = shared.depth.get();
    if depth >= MAX_NESTING {
        return Err(PluginError::Runtime(format!(
            "command nesting over {MAX_NESTING}"
        )));
    }
    shared.depth.set(depth + 1);
    let outer = shared.deadline.get();
    let mine = Instant::now() + budget;
    shared
        .deadline
        .set(Some(outer.map_or(mine, |due| due.min(mine))));
    let result = editor.acting_as(owner, |ed| {
        lua.scope(|scope| {
            let handle = scope.create_any_userdata_ref_mut(ed)?;
            call(handle)
        })
    });
    shared.deadline.set(outer);
    shared.depth.set(depth);
    result.map_err(classify)
}

fn classify(e: mlua::Error) -> PluginError {
    if e.downcast_ref::<Interrupt>().is_some() {
        PluginError::Interrupted
    } else if is_memory(&e) {
        PluginError::Memory
    } else {
        PluginError::Runtime(innermost(&e))
    }
}

fn is_memory(e: &mlua::Error) -> bool {
    match e {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. }
        | mlua::Error::WithContext { cause, .. }
        | mlua::Error::BadArgument { cause, .. } => is_memory(cause),
        _ => false,
    }
}

/// The message of the error under the wrapping layers (callback errors
/// carry a traceback the editor's one-line message has no room for).
fn innermost(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, .. } | mlua::Error::WithContext { cause, .. } => {
            innermost(cause)
        }
        mlua::Error::RuntimeError(m) | mlua::Error::SyntaxError { message: m, .. } => m.clone(),
        other => other.to_string(),
    }
}

/// The focused view, its document's revision and its selection version:
/// compared before and after an entry, to report what it changed.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    focus: Option<ViewId>,
    revision: Option<Revision>,
    selection: Option<u64>,
}

fn seen(ed: &Editor) -> Seen {
    let focus = ed.focus();
    let doc = focus.and_then(|v| ed.view_document(v));
    Seen {
        focus,
        revision: doc.map(|(_, d)| d.revision()),
        selection: focus
            .zip(doc)
            .and_then(|(v, (_, d))| d.selection_version(v)),
    }
}

/// What a finished entry reports: the focused view's text or selection if
/// they changed (and so its scroll), as a native command would; an error
/// is the editor's message and the host's last error. Reporting more makes
/// the frontend redo work for nothing on every key (12b, M5).
fn settle(
    ed: &mut Editor,
    shared: &Shared,
    owner: Owner,
    before: Seen,
    result: Result<(), PluginError>,
) -> Effects {
    let mut fx = changed(ed, before).or(shared.fx.take());
    if let Err(e) = result {
        let name = ed.owner_name(owner).unwrap_or("plugin").to_owned();
        fx = fx.or(ed.notify(format_args!("{name}: {e}")));
        shared.error.set(Some(e));
    }
    fx
}

/// The focused view's text or selection, if they changed since `before`
/// (and so its scroll).
fn changed(ed: &Editor, before: Seen) -> Effects {
    let after = seen(ed);
    let text = after.revision != before.revision || after.focus != before.focus;
    let selection = text || after.selection != before.selection;
    Effects {
        text,
        selection,
        scroll: selection,
        ..Effects::default()
    }
}

/// Keeps `fx`, which an editor call inside an entry returned, for the
/// entry's result.
fn noted(lua: &Lua, fx: Effects) {
    if let Some(shared) = lua.app_data_ref::<Rc<Shared>>() {
        shared.fx.set(shared.fx.get().or(fx));
    }
}

fn shared_of(lua: &Lua) -> mlua::Result<Rc<Shared>> {
    lua.app_data_ref::<Rc<Shared>>()
        .map(|s| Rc::clone(&s))
        .ok_or_else(|| mlua::Error::runtime("no plugin host"))
}

/// A core command whose body is the script function `key`.
fn command_body(
    lua: &Lua,
    owner: Owner,
    key: RegistryKey,
) -> mlua::Result<impl Fn(&mut Editor, &Context<'_>) -> Effects + 'static> {
    let weak = lua.weak();
    let shared = shared_of(lua)?;
    Ok(move |ed: &mut Editor, cx: &Context<'_>| {
        let Some(lua) = weak.try_upgrade() else {
            return ed.notify("the plugin VM is gone");
        };
        let arg = cx.arg.map(str::to_owned);
        let count = cx.count.map(std::num::NonZeroUsize::get);
        let budget = shared.limits.get().command_budget;
        let before = seen(ed);
        let result = lua
            .registry_value::<Function>(&key)
            .map_err(classify)
            .and_then(|f| {
                enter(&lua, &shared, owner, budget, ed, |h| {
                    f.call::<()>((h, arg, count))
                })
            });
        settle(ed, &shared, owner, before, result)
    })
}

/// A hook whose body is the script function `key`; it gets the batch's
/// event kinds, in order.
fn hook_body(
    lua: &Lua,
    owner: Owner,
    key: RegistryKey,
) -> mlua::Result<impl Fn(&mut Editor, &[EditorEvent]) -> Effects + 'static> {
    let weak = lua.weak();
    let shared = shared_of(lua)?;
    Ok(move |ed: &mut Editor, events: &[EditorEvent]| {
        let Some(lua) = weak.try_upgrade() else {
            return Effects::default();
        };
        let budget = shared.limits.get().hook_budget;
        let before = seen(ed);
        let kinds = events.iter().map(|e| kind_name(e.kind()));
        let result = lua
            .create_sequence_from(kinds)
            .and_then(|batch| Ok((lua.registry_value::<Function>(&key)?, batch)))
            .map_err(classify)
            .and_then(|(f, batch)| {
                enter(&lua, &shared, owner, budget, ed, |h| {
                    f.call::<()>((h, batch))
                })
            });
        settle(ed, &shared, owner, before, result)
    })
}

fn kind_name(kind: EventKinds) -> &'static str {
    if kind == EventKinds::DOCUMENT {
        "document"
    } else if kind == EventKinds::SELECTION {
        "selection"
    } else if kind == EventKinds::MODE {
        "mode"
    } else {
        "view"
    }
}

fn kinds_of(names: &str) -> mlua::Result<EventKinds> {
    names
        .split(',')
        .map(str::trim)
        .try_fold(EventKinds::NONE, |k, name| {
            Ok(k | match name {
                "document" => EventKinds::DOCUMENT,
                "selection" => EventKinds::SELECTION,
                "mode" => EventKinds::MODE,
                "view" => EventKinds::VIEW,
                "all" => EventKinds::ALL,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "unknown event kind {other:?}"
                    )));
                }
            })
        })
}

fn view_of(handle: &AnyUserData) -> mlua::Result<ViewId> {
    Ok(handle.borrow::<View>()?.0)
}

fn document(ed: &Editor, view: ViewId) -> mlua::Result<&flash_core::Document> {
    ed.view_document(view)
        .map(|(_, d)| d)
        .ok_or_else(|| mlua::Error::runtime("no such view"))
}

/// The handle's methods: the measurement API (12c designs the real one).
fn register_editor(lua: &Lua) -> mlua::Result<()> {
    lua.register_userdata_type::<Editor>(|reg| {
        reg.add_method("focus", |lua, ed, ()| {
            ed.focus()
                .map(|v| lua.create_any_userdata(View(v)))
                .transpose()
        });
        reg.add_method("revision", |_, ed, view: AnyUserData| {
            Ok(document(ed, view_of(&view)?)?.revision().get())
        });
        // Every range, as one flat array: anchor, head, anchor, head, ...
        reg.add_method("ranges", |lua, ed, view: AnyUserData| {
            let sel = ed
                .selection(view_of(&view)?)
                .ok_or_else(|| mlua::Error::runtime("no such view"))?;
            let flat = lua.create_table_with_capacity(2 * sel.ranges().len(), 0)?;
            for (i, r) in sel.ranges().iter().enumerate() {
                flat.raw_seti(2 * i + 1, r.anchor())?;
                flat.raw_seti(2 * i + 2, r.head())?;
            }
            Ok(flat)
        });
        reg.add_method_mut("set_ranges", |_, ed, (view, flat): (AnyUserData, Table)| {
            let view = view_of(&view)?;
            let ends: Vec<usize> = flat
                .sequence_values::<usize>()
                .collect::<mlua::Result<_>>()?;
            if ends.is_empty() || !ends.len().is_multiple_of(2) {
                return Err(mlua::Error::runtime(
                    "ranges: anchor, head pairs, at least one",
                ));
            }
            let ranges = ends
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[a, h]| Range::new(a, h));
            let sel = Selection::new(ranges, 0).map_err(mlua::Error::external)?;
            ed.set_selection(view, sel).map_err(mlua::Error::external)
        });
        reg.add_method(
            "text",
            |lua, ed, (view, from, to): (AnyUserData, usize, usize)| {
                if to < from || to - from > MAX_TEXT_BYTES {
                    return Err(mlua::Error::runtime(format!(
                        "text: at most {MAX_TEXT_BYTES} bytes, from <= to"
                    )));
                }
                let text = document(ed, view_of(&view)?)?.text();
                let slice = text.slice(from..to).map_err(mlua::Error::external)?;
                lua.create_string(slice.to_string())
            },
        );
        // Edits as one flat array: from, to, text, from, to, text, ...
        // (sorted, not overlapping). The new revision, or nil and "stale".
        reg.add_method_mut(
            "propose",
            |_, ed, (view, revision, edits): (AnyUserData, u64, Table)| {
                let view = view_of(&view)?;
                let len = document(ed, view)?.text().byte_len();
                let mut triples = Vec::new();
                let mut values = edits.sequence_values::<Value>();
                while let Some(from) = values.next() {
                    let (from, to, text) = match (from?, values.next(), values.next()) {
                        (Value::Integer(f), Some(t), Some(s)) => (f as f64, t?, s?),
                        (Value::Number(f), Some(t), Some(s)) => (f, t?, s?),
                        _ => return Err(mlua::Error::runtime("edits: from, to, text triples")),
                    };
                    let to = match to {
                        Value::Integer(n) => n as f64,
                        Value::Number(n) => n,
                        _ => return Err(mlua::Error::runtime("edits: `to` is a number")),
                    };
                    let text = match text {
                        Value::String(s) => s.to_str()?.to_owned(),
                        _ => return Err(mlua::Error::runtime("edits: `text` is a string")),
                    };
                    if from < 0.0 || to < from {
                        return Err(mlua::Error::runtime("edits: 0 <= from <= to"));
                    }
                    triples.push((from as usize..to as usize, text));
                }
                let changes = ChangeSet::from_edits(len, triples).map_err(mlua::Error::external)?;
                match ed.propose(
                    view,
                    Revision::from_raw(revision),
                    Transaction::new(changes, None),
                ) {
                    Ok(r) => Ok((Some(r.get()), None)),
                    Err(ProposeError::Stale { .. }) => Ok((None, Some("stale"))),
                    Err(e) => Err(mlua::Error::external(e)),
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
                        ed.set_view_state(view, owner, &key, kept)
                            .map_err(mlua::Error::external)?;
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
        reg.add_method_mut("notify", |lua, ed, text: String| {
            noted(lua, ed.notify(text));
            Ok(())
        });
        reg.add_method_mut("command", |lua, ed, (name, f): (String, Function)| {
            let owner = ed.acting();
            let body = command_body(lua, owner, lua.create_registry_value(f)?)?;
            ed.register_command(&name, owner, "", body)
                .map(drop)
                .map_err(mlua::Error::external)
        });
        reg.add_method_mut("on", |lua, ed, (kinds, f): (String, Function)| {
            let owner = ed.acting();
            let kinds = kinds_of(&kinds)?;
            let body = hook_body(lua, owner, lua.create_registry_value(f)?)?;
            ed.subscribe(kinds, owner, body)
                .map(drop)
                .map_err(mlua::Error::external)
        });
        // Removes the calling plugin (its owner) from inside its own call.
        reg.add_method_mut("unload", |_, ed, ()| {
            let owner = ed.acting();
            ed.remove_owner(owner);
            Ok(())
        });
        // A mode of the plugin's: normal mode's flags, an underline cursor.
        reg.add_method_mut("mode", |_, ed, name: String| {
            let flags = ModeFlags {
                min_grapheme: true,
                ..ModeFlags::default()
            };
            ed.register_mode(&name, ed.acting(), flags, CursorShape::Underline)
                .map(drop)
                .map_err(mlua::Error::external)
        });
        reg.add_method_mut("set_mode", |lua, ed, (view, name): (AnyUserData, String)| {
            let view = view_of(&view)?;
            let mode = ed
                .modes()
                .id(&name)
                .ok_or_else(|| mlua::Error::runtime(format!("no mode {name:?}")))?;
            noted(lua, ed.set_mode(view, mode));
            Ok(())
        });
        // `ed:bind(mode, { keys = command, ... })`: the plugin's key layer
        // for that mode, replacing the one it had.
        reg.add_method_mut("bind", |_, ed, (mode, binds): (String, Table)| {
            let mode = ed
                .modes()
                .id(&mode)
                .ok_or_else(|| mlua::Error::runtime(format!("no mode {mode:?}")))?;
            let pairs: Vec<(String, String)> = binds
                .pairs::<String, String>()
                .collect::<mlua::Result<_>>()?;
            let pairs: Vec<(&str, &str)> = pairs
                .iter()
                .map(|(k, c)| (k.as_str(), c.as_str()))
                .collect();
            ed.bind_keys(ed.acting(), mode, &pairs)
                .map_err(mlua::Error::external)
        });
        // Can enter the VM again: borrows the handle for the nested entry.
        reg.add_function(
            "run",
            |lua, (handle, name, arg, count): (AnyUserData, String, Option<String>, Option<usize>)| {
                let fx = handle.borrow_mut_scoped::<Editor, _>(|ed| {
                    ed.run_named(
                        &name,
                        &Context {
                            arg: arg.as_deref(),
                            count: count.and_then(std::num::NonZeroUsize::new),
                            ..Context::default()
                        },
                    )
                })?;
                noted(lua, fx);
                Ok(())
            },
        );
    })
}
