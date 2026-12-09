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

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;
use std::time::Instant;

use flash_core::{Context, Editor, EditorEvent, Effects, EventKinds, Owner, Revision, ViewId};
use mlua::{
    AnyUserData, Function, LightUserData, Lua, LuaOptions, LuaString, MetaMethod, RegistryKey,
    StdLib, Table, UserDataMethods, Value, VmState,
};

use crate::{Limits, PluginError};

/// Entries a plugin's cost is the mean of (`:plugin-panel`).
pub const COST_WINDOW: usize = 1000;

/// Entries into scripts in progress at once, at most.
pub const MAX_NESTING: u32 = 64;

/// State every entry shares: in `Cell`s, never borrowed across a call.
pub(crate) struct Shared {
    limits: Cell<Limits>,
    depth: Cell<u32>,
    deadline: Cell<Option<Instant>>,
    error: Cell<Option<PluginError>>,
    /// What editor calls inside the current entry reported (a mode
    /// change, a message, a nested command), for the entry's result.
    fx: Cell<Effects>,
    /// The init script's owner: the one that may `load_plugin`.
    pub(crate) init: Cell<Option<Owner>>,
    /// The view the running command was asked to act on, if any: what an
    /// override's `run_beneath` passes on (owner review of 12c).
    pub(crate) target: Cell<Option<ViewId>>,
    /// The override call running, if any: what `run_beneath` with no
    /// arguments passes on unchanged, as its caller (Stage 13e).
    pub(crate) call: std::cell::RefCell<Option<OverrideCall>>,
    /// The dispatch the last hook ran in, and when its hooks' shared
    /// budget runs out (owner review of 12c).
    dispatch: Cell<(u64, Option<Instant>)>,
    /// Views in the view cache, live or not (pruned as it grows).
    cached_views: Cell<usize>,
    /// The view cache: view ID → its object (set once the VM is made).
    views: std::cell::OnceCell<Table>,
    /// The event tables' field names and kinds, made once (owner review
    /// of 12c, hook option 2).
    names: std::cell::OnceCell<Names>,
    /// The frozen event table of the last delivery round, and the events
    /// it was made from: every hook of a round given the same events gets
    /// the same table (Stage 13a-1).
    events: std::cell::RefCell<Option<(u64, Vec<EditorEvent>, Table)>>,
    /// Safepoints left before the interrupt reads the clock again.
    ticks: Cell<u16>,
    /// Every plugin's tasks and timer functions (Stage 13a-2).
    pub(crate) tasks: std::cell::RefCell<crate::tasks::Tasks>,
    /// The task being resumed, if one is.
    pub(crate) current_task: Cell<Option<u64>>,
    /// Services plugins provide (Stage 13c).
    pub(crate) services: std::cell::RefCell<crate::services::Services>,
    /// The loaded plugins, by name, in load order (the host's list, for
    /// `ed:plugins()`).
    pub(crate) loaded: std::cell::RefCell<Vec<(String, Owner)>>,
    /// Each plugin's last [`COST_WINDOW`] entries' times, in ns, and its
    /// last error (`:plugin-panel`, design §13).
    pub(crate) costs:
        std::cell::RefCell<std::collections::HashMap<Owner, std::collections::VecDeque<u32>>>,
    pub(crate) errors: std::cell::RefCell<std::collections::HashMap<Owner, String>>,
    /// The home directory and the one Flash started in, for `path.home()`
    /// and `path.start()` (set by the frontend; the environment's until).
    /// Home, the start directory, and the data directory ($XDG_DATA_HOME):
    /// plugins' own data lives under `<data>/flash/plugins/<name>`.
    pub(crate) places:
        std::cell::RefCell<(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)>,
    /// The user's shell, for `path.shell()` (Stage 13d-2): `$SHELL`, else
    /// `sh`.
    pub(crate) shell: std::cell::RefCell<String>,
}

/// The strings an event table is made of.
pub(crate) struct Names {
    kind: LuaString,
    view: LuaString,
    revision: LuaString,
    mode: LuaString,
    document: LuaString,
    selection: LuaString,
    view_opened: LuaString,
    view_closed: LuaString,
    // Stage 13a-2.
    buffer: LuaString,
    buffer_opened: LuaString,
    buffer_closed: LuaString,
    saved: LuaString,
    focus_gained: LuaString,
    focus_lost: LuaString,
    resize: LuaString,
    width: LuaString,
    height: LuaString,
    // Stage 13c.
    visible: LuaString,
    first: LuaString,
    last: LuaString,
    pending: LuaString,
    active: LuaString,
    plugin: LuaString,
    name: LuaString,
    from: LuaString,
    data: LuaString,
    // Stage 13e review.
    diagnostics: LuaString,
    // DECISIONS 174.
    view_focused: LuaString,
}

impl Names {
    fn new(lua: &Lua) -> mlua::Result<Names> {
        Ok(Names {
            kind: lua.create_string("kind")?,
            view: lua.create_string("view")?,
            revision: lua.create_string("revision")?,
            mode: lua.create_string("mode")?,
            document: lua.create_string("document")?,
            selection: lua.create_string("selection")?,
            view_opened: lua.create_string("view-opened")?,
            view_closed: lua.create_string("view-closed")?,
            buffer: lua.create_string("buffer")?,
            buffer_opened: lua.create_string("buffer-opened")?,
            buffer_closed: lua.create_string("buffer-closed")?,
            saved: lua.create_string("saved")?,
            focus_gained: lua.create_string("focus-gained")?,
            focus_lost: lua.create_string("focus-lost")?,
            resize: lua.create_string("resize")?,
            width: lua.create_string("width")?,
            height: lua.create_string("height")?,
            visible: lua.create_string("visible")?,
            first: lua.create_string("first")?,
            last: lua.create_string("last")?,
            pending: lua.create_string("pending")?,
            active: lua.create_string("active")?,
            plugin: lua.create_string("plugin")?,
            name: lua.create_string("name")?,
            from: lua.create_string("from")?,
            data: lua.create_string("data")?,
            diagnostics: lua.create_string("diagnostics")?,
            view_focused: lua.create_string("view-focused")?,
        })
    }
}

impl Shared {
    pub(crate) fn take_error(&self) -> Option<PluginError> {
        self.error.take()
    }

    pub(crate) fn set_limits(&self, limits: Limits) {
        self.limits.set(limits);
    }

    pub(crate) fn limits(&self) -> Limits {
        self.limits.get()
    }

    /// The effects noted so far in this entry, taken.
    pub(crate) fn fx_take(&self) -> Effects {
        self.fx.take()
    }

    /// The effects noted so far, replaced by `fx`.
    pub(crate) fn fx_replace(&self, fx: Effects) -> Effects {
        self.fx.replace(fx)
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
pub(crate) struct View(pub(crate) ViewId);

/// A scratch buffer (or any document), as scripts hold it (Stage 13a-1).
#[derive(Clone, Copy)]
pub(crate) struct Buffer(pub(crate) flash_core::DocumentId);

/// A job, as scripts hold it (Stage 13b): its owner and ID.
#[derive(Clone, Copy)]
pub(crate) struct Job(pub(crate) Owner, pub(crate) u64);

/// A watch, as scripts hold it (Stage 13d): its ID.
#[derive(Clone, Copy)]
pub(crate) struct Watch(pub(crate) u64);

/// A plugin timer, as scripts hold it (Stage 13a-2).
#[derive(Clone, Copy)]
pub(crate) struct Timer(pub(crate) u64);

/// A panel, as scripts hold it (Stage 13a-1).
#[derive(Clone, Copy)]
pub(crate) struct Panel(pub(crate) flash_core::PanelId);

/// A hook a script subscribed (Stage 14): `ed:off(hook)` removes it.
pub(crate) struct Hook(pub(crate) flash_core::HookId);

/// A Lua value a script keeps in view state.
pub(crate) struct Kept(pub(crate) RegistryKey);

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
    globals.raw_set("path", path_library(&lua)?)?;
    // Stage 13b: no grant, no I/O.
    globals.raw_set("json", crate::libs::json_library(&lua)?)?;
    globals.raw_set("hash", crate::libs::hash_library(&lua)?)?;
    globals.raw_set("time", crate::libs::time_library(&lua)?)?;
    globals.raw_set("base64", crate::libs::base64_library(&lua)?)?;
    lua.sandbox(true)?;
    lua.set_memory_limit(limits.memory)?;
    let shared = Rc::new(Shared {
        limits: Cell::new(limits),
        depth: Cell::new(0),
        deadline: Cell::new(None),
        error: Cell::new(None),
        fx: Cell::new(Effects::default()),
        init: Cell::new(None),
        target: Cell::new(None),
        dispatch: Cell::new((0, None)),
        cached_views: Cell::new(0),
        views: std::cell::OnceCell::new(),
        names: std::cell::OnceCell::new(),
        events: std::cell::RefCell::new(None),
        ticks: Cell::new(0),
        tasks: std::cell::RefCell::new(crate::tasks::Tasks::default()),
        current_task: Cell::new(None),
        call: std::cell::RefCell::new(None),
        services: std::cell::RefCell::new(crate::services::Services::default()),
        loaded: std::cell::RefCell::new(Vec::new()),
        costs: std::cell::RefCell::new(std::collections::HashMap::new()),
        errors: std::cell::RefCell::new(std::collections::HashMap::new()),
        places: std::cell::RefCell::new({
            let home = std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map_or_else(|| "/".into(), std::path::PathBuf::from);
            let data = std::env::var_os("XDG_DATA_HOME")
                .filter(|d| !d.is_empty())
                .map_or_else(|| home.join(".local/share"), std::path::PathBuf::from);
            (
                home,
                std::env::current_dir().unwrap_or_else(|_| "/".into()),
                data,
            )
        }),
        shell: std::cell::RefCell::new(
            std::env::var("SHELL")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "sh".into()),
        ),
    });
    let clock = Rc::clone(&shared);
    // The clock is read every `CLOCK_EVERY` safepoints, not at each:
    // reading it at each made a tight loop 5.3× slower (12b M3; Stage
    // 13a-1). `enter` zeroes the count, so an entry's first safepoint
    // checks.
    lua.set_interrupt(move |_| {
        let left = clock.ticks.get();
        if left > 0 {
            clock.ticks.set(left - 1);
            return Ok(VmState::Continue);
        }
        clock.ticks.set(CLOCK_EVERY);
        match clock.deadline.get() {
            Some(due) if Instant::now() >= due => Err(mlua::Error::external(Interrupt)),
            _ => Ok(VmState::Continue),
        }
    });
    let views = lua.create_table()?;
    lua.set_named_registry_value(VIEWS, &views)?;
    let _ = shared.views.set(views);
    let _ = shared.names.set(Names::new(&lua)?);
    lua.set_app_data(Rc::clone(&shared));
    // Views compare by ID: `e.view == ed:focus()` (DECISIONS 145).
    lua.register_userdata_type::<View>(|reg| {
        reg.add_meta_method(MetaMethod::Eq, |_, this, other: AnyUserData| {
            Ok(other.borrow::<View>().is_ok_and(|o| o.0 == this.0))
        });
    })?;
    // A job, as `ed:spawn` returns it (Stage 13b): its methods are queued
    // for the frontend, applied once a frame.
    lua.register_userdata_type::<Job>(|reg| {
        let queue = |lua: &Lua, job: &Job, op: crate::tasks::JobOp| -> mlua::Result<()> {
            let shared = shared_of(lua)?;
            let mut tasks = shared.tasks.borrow_mut();
            if tasks.jobs.contains_key(&job.1) {
                tasks.job_ops.push((job.0, job.1, op));
            }
            Ok(())
        };
        reg.add_method("write", move |lua, this, text: String| {
            if text.len() > flash_core::procjob::MAX_STDIN {
                return Err(mlua::Error::runtime("job:write: over 16 MiB"));
            }
            queue(lua, this, crate::tasks::JobOp::Write(text))
        });
        reg.add_method("close_stdin", move |lua, this, ()| {
            queue(lua, this, crate::tasks::JobOp::CloseStdin)
        });
        reg.add_method("kill", move |lua, this, ()| {
            queue(lua, this, crate::tasks::JobOp::Kill)
        });
        reg.add_method("running", |lua, this, ()| {
            Ok(shared_of(lua)?.tasks.borrow().jobs.contains_key(&this.1))
        });
    })?;
    // A watch, as `ed:watch` returns it (Stage 13d): `cancel` stops its
    // calls at once and the frontend's watch at the next frame.
    lua.register_userdata_type::<Watch>(|reg| {
        reg.add_method("cancel", |lua, this, ()| {
            let shared = shared_of(lua)?;
            let mut tasks = shared.tasks.borrow_mut();
            if tasks.watches.remove(&this.0).is_some() {
                tasks.unwatched.push(this.0);
                tasks.watch_events.retain(|(_, id, _)| *id != this.0);
            }
            Ok(())
        });
        reg.add_method("active", |lua, this, ()| {
            Ok(shared_of(lua)?.tasks.borrow().watches.contains_key(&this.0))
        });
    })?;
    // A timer, as `ed:after` and `ed:every` return it (Stage 13a-2).
    lua.register_userdata_type::<Timer>(|reg| {
        reg.add_method("cancel", |lua, this, ()| {
            let shared = shared_of(lua)?;
            let mut tasks = shared.tasks.borrow_mut();
            if tasks.timers.remove(&this.0).is_some() {
                tasks.cancelled.insert(this.0);
            }
            Ok(())
        });
    })?;
    // Panels compare by ID, and give their number (`p.id`), which a
    // surface's events carry (ADR-020).
    lua.register_userdata_type::<Panel>(|reg| {
        reg.add_meta_method(MetaMethod::Eq, |_, this, other: AnyUserData| {
            Ok(other.borrow::<Panel>().is_ok_and(|o| o.0 == this.0))
        });
        mlua::UserDataFields::add_field_method_get(reg, "id", |_, this| Ok(this.0.to_raw()));
    })?;
    lua.register_userdata_type::<Buffer>(|reg| {
        reg.add_meta_method(MetaMethod::Eq, |_, this, other: AnyUserData| {
            Ok(other.borrow::<Buffer>().is_ok_and(|o| o.0 == this.0))
        });
    })?;
    crate::api::register_editor(&lua)?;
    Ok((lua, shared))
}

/// `p` as the exact path string plugins use (a non-UTF-8 name's form).
pub(crate) fn encode_path(p: &std::path::Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        flash_core::fsjob::encode_path(p.as_os_str().as_bytes())
    }
    #[cfg(not(unix))]
    {
        p.to_string_lossy().into_owned()
    }
}

/// `path` (Stage 13a-2, design §10): string helpers, no I/O, no grant:
/// `join(a, b, …)`, `parent(p)`, `name(p)`, `ext(p)`, `home()`, `start()`.
/// Exact paths (a non-UTF-8 name's form) go in and come out as such.
fn path_library(lua: &Lua) -> mlua::Result<Table> {
    use flash_core::fsjob::{decode_path, encode_path};
    use std::path::{Path, PathBuf};
    fn decode(s: &str) -> mlua::Result<PathBuf> {
        decode_path(s).ok_or_else(|| mlua::Error::runtime(format!("a malformed exact path: {s:?}")))
    }
    #[cfg(unix)]
    fn encode(p: &Path) -> String {
        use std::os::unix::ffi::OsStrExt;
        encode_path(p.as_os_str().as_bytes())
    }
    #[cfg(not(unix))]
    fn encode(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }
    let t = lua.create_table()?;
    t.raw_set(
        "join",
        lua.create_function(|_, parts: mlua::Variadic<String>| {
            let mut out = PathBuf::new();
            for part in parts.iter() {
                out.push(decode(part)?);
            }
            Ok(encode(&out))
        })?,
    )?;
    t.raw_set(
        "parent",
        lua.create_function(|_, p: String| {
            let p = decode(&p)?;
            Ok(encode(p.parent().unwrap_or(&p)))
        })?,
    )?;
    t.raw_set(
        "name",
        lua.create_function(|_, p: String| {
            let p = decode(&p)?;
            Ok(p.file_name().map(|n| encode(Path::new(n))))
        })?,
    )?;
    t.raw_set(
        "ext",
        lua.create_function(|_, p: String| {
            let p = decode(&p)?;
            Ok(p.extension().map(|e| e.to_string_lossy().into_owned()))
        })?,
    )?;
    t.raw_set(
        "home",
        lua.create_function(|lua, ()| Ok(encode(&shared_of(lua)?.places.borrow().0)))?,
    )?;
    t.raw_set(
        "start",
        lua.create_function(|lua, ()| Ok(encode(&shared_of(lua)?.places.borrow().1)))?,
    )?;
    // The user's shell: a program for `ed:terminal` (Stage 13d-2).
    t.raw_set(
        "shell",
        lua.create_function(|lua, ()| Ok(shared_of(lua)?.shell.borrow().clone()))?,
    )?;
    t.set_readonly(true);
    Ok(t)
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
    package: Option<&Rc<crate::PackageFiles>>,
) -> Result<(Table, Effects), PluginError> {
    let env = plugin_env(lua).map_err(classify)?;
    if let Some(files) = package {
        install_require(lua, &env, name, Rc::clone(files)).map_err(classify)?;
    }
    let chunk = lua
        .load(source)
        .set_name(format!("={name}"))
        .set_environment(env.clone())
        .into_function()
        .map_err(|e| PluginError::Load(innermost(&e)))?;
    let due = Instant::now() + shared.limits.get().command_budget;
    let before = seen(editor);
    let result = enter(lua, shared, owner, due, editor, |handle| {
        chunk.call::<()>(handle)
    });
    // Taken either way: a failed load's effects are not the next entry's.
    let fx = changed(editor, before).or(shared.fx.take());
    result.map(|()| (env, fx))
}

/// Runs `code` (an expression, else statements) in `env` as `owner`
/// under the command budget; its results as text (strings as they are,
/// tables through JSON when they can be).
pub(crate) fn eval(
    lua: &Lua,
    shared: &Shared,
    editor: &mut Editor,
    owner: Owner,
    env: &Table,
    code: &str,
) -> Result<(String, Effects), PluginError> {
    let compile = |src: &str| {
        lua.load(src)
            .set_name("=lua")
            .set_environment(env.clone())
            .into_function()
    };
    // `ed` is the handle, as in a plugin's `local ed = ...`.
    let chunk = match compile(&format!("local ed = ...; return {code}")) {
        Ok(f) => f,
        Err(_) => compile(&format!("local ed = ...; {code}"))
            .map_err(|e| PluginError::Load(innermost(&e)))?,
    };
    let due = Instant::now() + shared.limits.get().command_budget;
    let before = seen(editor);
    let out = std::cell::RefCell::new(Vec::new());
    let result = enter(lua, shared, owner, due, editor, |handle| {
        let values = chunk.call::<mlua::MultiValue>(handle)?;
        let json = lua.globals().get::<Table>("json").ok();
        for v in values {
            let text = match &v {
                Value::String(s) => s.to_string_lossy(),
                Value::Table(_) => json
                    .as_ref()
                    .and_then(|j| j.get::<Function>("encode").ok())
                    .and_then(|f| f.call::<String>(v.clone()).ok())
                    .unwrap_or_else(|| "table".into()),
                other => lua
                    .globals()
                    .get::<Function>("tostring")
                    .and_then(|f| f.call::<String>(other.clone()))
                    .unwrap_or_else(|_| other.type_name().into()),
            };
            out.borrow_mut().push(text);
        }
        Ok(())
    });
    let fx = changed(editor, before).or(shared.fx.take());
    result.map(|()| {
        let shown = out.into_inner().join("\t");
        (
            if shown.is_empty() {
                "ok".to_owned()
            } else {
                shown
            },
            fx,
        )
    })
}

/// The module a `require` names: `"./x"`, `"x"` or `"./lib/x"` (an
/// extension `.luau` or `.lua` may be given) is `x.luau` or `lib/x.luau`
/// of the package; `None` for an absolute name, `..`, `.` or an empty
/// part (Stage 13a-2, design §1).
pub(crate) fn module_path(name: &str) -> Option<String> {
    if name.starts_with('/') {
        return None;
    }
    let rest = name.strip_prefix("./").unwrap_or(name);
    let rest = rest
        .strip_suffix(".luau")
        .or_else(|| rest.strip_suffix(".lua"))
        .unwrap_or(rest);
    let fine = !rest.is_empty()
        && rest
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    fine.then(|| format!("{rest}.luau"))
}

/// The Luau side of `require`: caches each module by its resolved path,
/// so `require("./a")` and `require("a")` are one module, loaded once;
/// refuses a module that requires itself while it loads. Its upvalues
/// (the package's globals) form a cycle only Lua holds, so an unload
/// frees it.
const REQUIRE: &str = r#"local resolve, load_module, env = ...
local cache, loading = {}, {}
return function(name)
    if type(name) ~= "string" then
        error("require: expected a module name", 2)
    end
    local path = resolve(name)
    local hit = cache[path]
    if hit ~= nil then
        return hit
    end
    if loading[path] then
        error("require: \"" .. name .. "\" requires itself", 2)
    end
    loading[path] = true
    local ok, value = pcall(load_module, path, env)
    loading[path] = nil
    if not ok then
        error(value, 0)
    end
    if value == nil then
        value = true
    end
    cache[path] = value
    return value
end"#;

/// `require` in package `name`'s globals, reading modules from `files`.
fn install_require(
    lua: &Lua,
    env: &Table,
    name: &str,
    files: Rc<crate::PackageFiles>,
) -> mlua::Result<()> {
    let resolve = lua.create_function(|_, req: String| {
        module_path(&req)
            .ok_or_else(|| mlua::Error::runtime(format!("require: {req:?} is outside the plugin")))
    })?;
    let package = name.to_owned();
    let load_module = lua.create_function(move |lua, (path, env): (String, Table)| {
        let source = files.get(&path).ok_or_else(|| {
            mlua::Error::runtime(format!(
                "require: no module {:?} in plugin {package}",
                path.trim_end_matches(".luau")
            ))
        })?;
        lua.load(source.as_str())
            .set_name(format!("={package}/{path}"))
            .set_environment(env)
            .call::<Value>(())
    })?;
    let require: Function =
        lua.load(REQUIRE)
            .set_name("=require")
            .call((resolve, load_module, env.clone()))?;
    env.raw_set("require", require)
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
pub(crate) fn enter(
    lua: &Lua,
    shared: &Shared,
    owner: Owner,
    due: Instant,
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
    shared.ticks.set(0);
    let outer = shared.deadline.get();
    shared
        .deadline
        .set(Some(outer.map_or(due, |outer| outer.min(due))));
    let started = Instant::now();
    let result = editor.acting_as(owner, |ed| {
        lua.scope(|scope| {
            let handle = scope.create_any_userdata_ref_mut(ed)?;
            call(handle)
        })
    });
    // The entry's time for `:plugin-panel`; an outer entry's includes
    // its nested ones (Stage 13a-2).
    if depth == 0 {
        let ns = u32::try_from(started.elapsed().as_nanos()).unwrap_or(u32::MAX);
        let mut costs = shared.costs.borrow_mut();
        let ring = costs.entry(owner).or_default();
        if ring.len() >= COST_WINDOW {
            ring.pop_front();
        }
        ring.push_back(ns);
    }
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
pub(crate) struct Seen {
    focus: Option<ViewId>,
    revision: Option<Revision>,
    selection: Option<u64>,
    /// The editor's message serial: a message set where no `Effects`
    /// came back (a refusal inside `Editor::request`) is still reported.
    message: u64,
}

pub(crate) fn seen(ed: &Editor) -> Seen {
    let focus = ed.focus();
    let doc = focus.and_then(|v| ed.view_document(v));
    Seen {
        focus,
        revision: doc.map(|(_, d)| d.revision()),
        selection: focus
            .zip(doc)
            .and_then(|(v, (_, d))| d.selection_version(v)),
        message: ed.message_serial(),
    }
}

/// What a finished entry reports: the focused view's text or selection if
/// they changed (and so its scroll), as a native command would; an error
/// is the editor's message and the host's last error. Reporting more makes
/// the frontend redo work for nothing on every key (12b, M5).
pub(crate) fn settle(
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
        shared.errors.borrow_mut().insert(owner, e.to_string());
        shared.error.set(Some(e));
    }
    fx
}

/// The focused view's text or selection, if they changed since `before`
/// (and so its scroll).
pub(crate) fn changed(ed: &Editor, before: Seen) -> Effects {
    let after = seen(ed);
    let text = after.revision != before.revision || after.focus != before.focus;
    let selection = text || after.selection != before.selection;
    Effects {
        text,
        selection,
        scroll: selection,
        message: after.message != before.message,
        ..Effects::default()
    }
}

/// Keeps `fx`, which an editor call inside an entry returned, for the
/// entry's result.
pub(crate) fn noted(lua: &Lua, fx: Effects) {
    if let Some(shared) = lua.app_data_ref::<Rc<Shared>>() {
        shared.fx.set(shared.fx.get().or(fx));
    }
}

pub(crate) fn shared_of(lua: &Lua) -> mlua::Result<Rc<Shared>> {
    lua.app_data_ref::<Rc<Shared>>()
        .map(|s| Rc::clone(&s))
        .ok_or_else(|| mlua::Error::runtime("no plugin host"))
}

/// A core command whose body is the script function `key`.
/// An override's call as it came (Stage 13e): `ed:run_beneath(name)`
/// with no arguments, for this same command, runs what it hides with
/// these, as the caller (it could have run that itself).
#[derive(Debug, Clone)]
pub(crate) struct OverrideCall {
    pub(crate) name: String,
    /// The override's own plugin: only it may pass the call on.
    pub(crate) owner: Owner,
    pub(crate) caller: Owner,
    pub(crate) arg: Option<String>,
    pub(crate) count: Option<usize>,
    pub(crate) view: Option<ViewId>,
}

/// A command's body that runs script function `key` as `owner`; for an
/// override of `overriding`, its call is kept for `run_beneath`.
pub(crate) fn command_body(
    lua: &Lua,
    owner: Owner,
    key: RegistryKey,
    overriding: Option<String>,
) -> mlua::Result<impl Fn(&mut Editor, &Context<'_>) -> Effects + 'static> {
    let weak = lua.weak();
    let shared = shared_of(lua)?;
    Ok(move |ed: &mut Editor, cx: &Context<'_>| {
        let Some(lua) = weak.try_upgrade() else {
            return ed.notify("the plugin VM is gone");
        };
        let arg = cx.arg.map(str::to_owned);
        let count = cx.count.map(std::num::NonZeroUsize::get);
        let due = Instant::now() + shared.limits.get().command_budget;
        let before = seen(ed);
        let outer_target = shared.target.replace(cx.view);
        let outer_call = shared
            .call
            .replace(overriding.as_ref().map(|name| OverrideCall {
                name: name.clone(),
                owner,
                caller: ed.acting(),
                arg: arg.clone(),
                count,
                view: cx.view,
            }));
        let result = lua
            .registry_value::<Function>(&key)
            .map_err(classify)
            .and_then(|f| {
                enter(&lua, &shared, owner, due, ed, |h| {
                    f.call::<()>((h, arg, count))
                })
            });
        shared.target.set(outer_target);
        *shared.call.borrow_mut() = outer_call;
        settle(ed, &shared, owner, before, result)
    })
}

/// A status-line segment whose body is the script function `key`, called
/// as `fn(ed, view)` under the hook budget (Stage 13c D4): its string, or
/// none for nil, any other value or an error (reported as a hook's is).
pub(crate) fn segment_body(
    lua: &Lua,
    owner: Owner,
    key: RegistryKey,
) -> mlua::Result<impl Fn(&mut Editor, ViewId) -> Option<String> + 'static> {
    let weak = lua.weak();
    let shared = shared_of(lua)?;
    Ok(move |ed: &mut Editor, view: ViewId| {
        let lua = weak.try_upgrade()?;
        let due = Instant::now() + shared.limits.get().hook_budget;
        let before = seen(ed);
        let out = std::cell::RefCell::new(None);
        let result = lua
            .registry_value::<Function>(&key)
            .and_then(|f| Ok((f, view_object(&lua, ed, view)?)))
            .map_err(classify)
            .and_then(|(f, v)| {
                enter(&lua, &shared, owner, due, ed, |h| {
                    if let Value::String(s) = f.call::<Value>((h, v))? {
                        *out.borrow_mut() = Some(s.to_string_lossy());
                    }
                    Ok(())
                })
            });
        // Its effects come with the operation the refresh ends.
        let _ = settle(ed, &shared, owner, before, result);
        out.into_inner()
    })
}

/// A hook whose body is the script function `key`; it gets the batch as
/// one table per event (DECISIONS 145).
///
/// The core hands a subscriber the round's whole batch when it holds a
/// kind it wants (DECISIONS 031); a script gets only the kinds it named
/// (Stage 14: an agent's `plugin` hook was handed selection events).
pub(crate) fn hook_body(
    lua: &Lua,
    owner: Owner,
    key: RegistryKey,
    kinds: EventKinds,
) -> mlua::Result<impl Fn(&mut Editor, &[EditorEvent]) -> Effects + 'static> {
    let weak = lua.weak();
    let shared = shared_of(lua)?;
    Ok(move |ed: &mut Editor, events: &[EditorEvent]| {
        let Some(lua) = weak.try_upgrade() else {
            return Effects::default();
        };
        let mine: Vec<EditorEvent>;
        let events = if events.iter().all(|e| kinds.contains(e.kind())) {
            events
        } else {
            mine = events
                .iter()
                .filter(|e| kinds.contains(e.kind()))
                .copied()
                .collect();
            if mine.is_empty() {
                return Effects::default();
            }
            &mine
        };
        // One budget for every hook on this dispatch, counting from the
        // first, before its event tables are built (owner review of 12c).
        let now = Instant::now();
        let due = match shared.dispatch.get() {
            (id, Some(due)) if id == ed.dispatch_id() => due,
            _ => now + shared.limits.get().hook_budget,
        };
        shared.dispatch.set((ed.dispatch_id(), Some(due)));
        let before = seen(ed);
        if now >= due {
            return settle(ed, &shared, owner, before, Err(PluginError::Interrupted));
        }
        let result = round_tables(&lua, &shared, ed, events)
            .and_then(|batch| Ok((lua.registry_value::<Function>(&key)?, batch)))
            .map_err(classify)
            .and_then(|(f, batch)| {
                enter(&lua, &shared, owner, due, ed, |h| f.call::<()>((h, batch)))
            });
        settle(ed, &shared, owner, before, result)
    })
}

/// The view cache's name in the Lua registry.
const VIEWS: &str = "flash.views";

/// View `v`'s object, made once and kept for the view's life (owner
/// review of 12c, hook option 2): hooks and `ed:focus()` hand scripts the
/// same object for a view, and make none per event. Keyed by the view
/// ID's 64 bits as a light userdata, which a Luau number could not hold
/// exactly; closed views are dropped when the cache outgrows the views
/// open.
pub(crate) fn view_object(lua: &Lua, ed: &Editor, v: ViewId) -> mlua::Result<AnyUserData> {
    let shared = lua
        .app_data_ref::<Rc<Shared>>()
        .ok_or_else(|| mlua::Error::runtime("no plugin host"))?;
    let cache = shared
        .views
        .get()
        .ok_or_else(|| mlua::Error::runtime("no view cache"))?;
    let key = view_key(v);
    // Checked, not trusted: where a pointer is narrower than an ID, two
    // generations of a slot share a key, and the newer replaces the older.
    if let Some(object) = cache.raw_get::<Option<AnyUserData>>(key)?
        && object.borrow::<View>().is_ok_and(|w| w.0 == v)
    {
        return Ok(object);
    }
    let open = ed.views().count();
    if shared.cached_views.get() >= 2 * open + 16 {
        let closed: Vec<LightUserData> = cache
            .pairs::<LightUserData, AnyUserData>()
            .filter_map(Result::ok)
            .filter(|(_, object)| {
                object
                    .borrow::<View>()
                    .is_ok_and(|w| ed.view(w.0).is_none())
            })
            .map(|(k, _)| k)
            .collect();
        for k in closed {
            cache.raw_set(k, Value::Nil)?;
        }
        shared
            .cached_views
            .set(cache.pairs::<Value, Value>().count());
    }
    let object = lua.create_any_userdata(View(v))?;
    cache.raw_set(key, &object)?;
    shared.cached_views.set(shared.cached_views.get() + 1);
    Ok(object)
}

fn view_key(v: ViewId) -> LightUserData {
    use slotmap::Key;
    LightUserData(std::ptr::without_provenance_mut(v.data().as_ffi() as usize))
}

/// Safepoints between two reads of the clock by the interrupt.
const CLOCK_EVERY: u16 = 256;

/// The frozen event tables for `events` in this delivery round: made by
/// the round's first hook given these events, reused by the rest.
fn round_tables(
    lua: &Lua,
    shared: &Shared,
    ed: &Editor,
    events: &[EditorEvent],
) -> mlua::Result<Table> {
    let round = ed.delivery_round();
    if let Some((r, seen, table)) = &*shared.events.borrow()
        && *r == round
        && seen.as_slice() == events
    {
        return Ok(table.clone());
    }
    let table = event_tables(lua, ed, events)?;
    *shared.events.borrow_mut() = Some((round, events.to_vec(), table.clone()));
    Ok(table)
}

/// `{kind = "document", revision = n}`, `{kind = "selection", view = v}`,
/// `{kind = "mode", view = v, mode = name}`, `{kind = "view-opened" |
/// "view-closed" | "view-focused", view = v}`, in order.
fn event_tables(lua: &Lua, ed: &Editor, events: &[EditorEvent]) -> mlua::Result<Table> {
    let shared = lua
        .app_data_ref::<Rc<Shared>>()
        .ok_or_else(|| mlua::Error::runtime("no plugin host"))?;
    let n = shared
        .names
        .get()
        .ok_or_else(|| mlua::Error::runtime("no event names"))?;
    let batch = lua.create_table_with_capacity(events.len(), 0)?;
    for e in events {
        let t = lua.create_table_with_capacity(0, 3)?;
        let view = |v: ViewId| view_object(lua, ed, v);
        match *e {
            EditorEvent::DocumentChanged { to, .. } => {
                t.raw_set(&n.kind, &n.document)?;
                t.raw_set(&n.revision, to.get())?;
            }
            EditorEvent::SelectionChanged { view: v } => {
                t.raw_set(&n.kind, &n.selection)?;
                t.raw_set(&n.view, view(v)?)?;
            }
            EditorEvent::ModeChanged { view: v, to, .. } => {
                t.raw_set(&n.kind, &n.mode)?;
                t.raw_set(&n.view, view(v)?)?;
                // Named even if the mode was removed since (owner review).
                t.raw_set(&n.mode, ed.modes().name_of(to))?;
            }
            EditorEvent::ViewOpened { view: v } => {
                t.raw_set(&n.kind, &n.view_opened)?;
                t.raw_set(&n.view, view(v)?)?;
            }
            EditorEvent::ViewClosed { view: v } => {
                t.raw_set(&n.kind, &n.view_closed)?;
                t.raw_set(&n.view, view(v)?)?;
            }
            EditorEvent::ViewFocused { view: v } => {
                t.raw_set(&n.kind, &n.view_focused)?;
                t.raw_set(&n.view, view(v)?)?;
            }
            EditorEvent::BufferOpened { doc }
            | EditorEvent::BufferClosed { doc }
            | EditorEvent::Saved { doc }
            | EditorEvent::DiagnosticsChanged { doc } => {
                let kind = match *e {
                    EditorEvent::BufferOpened { .. } => &n.buffer_opened,
                    EditorEvent::BufferClosed { .. } => &n.buffer_closed,
                    EditorEvent::DiagnosticsChanged { .. } => &n.diagnostics,
                    _ => &n.saved,
                };
                t.raw_set(&n.kind, kind)?;
                t.raw_set(&n.buffer, lua.create_any_userdata(Buffer(doc))?)?;
            }
            EditorEvent::FocusGained => t.raw_set(&n.kind, &n.focus_gained)?,
            EditorEvent::FocusLost => t.raw_set(&n.kind, &n.focus_lost)?,
            EditorEvent::Resized { width, height } => {
                t.raw_set(&n.kind, &n.resize)?;
                t.raw_set(&n.width, width)?;
                t.raw_set(&n.height, height)?;
            }
            EditorEvent::Visible {
                view: v,
                first,
                last,
            } => {
                t.raw_set(&n.kind, &n.visible)?;
                t.raw_set(&n.view, view(v)?)?;
                t.raw_set(&n.first, first)?;
                t.raw_set(&n.last, last)?;
            }
            EditorEvent::Pending { active } => {
                t.raw_set(&n.kind, &n.pending)?;
                t.raw_set(&n.active, active)?;
            }
            EditorEvent::Plugin { id } => {
                let Some((name, data)) = ed.plugin_event(id) else {
                    continue;
                };
                t.raw_set(&n.kind, &n.plugin)?;
                t.raw_set(&n.name, name)?;
                t.raw_set(&n.from, name.split(':').next().unwrap_or(""))?;
                let null = crate::services::json_null(lua)?;
                let data_value = crate::libs::from_json(lua, data, &null, 0)?;
                // A surface's event names its panel by handle (ADR-020).
                if name == flash_core::UI_EVENT
                    && let Value::Table(d) = &data_value
                    && let Some(raw) = data.get("panel").and_then(serde_json::Value::as_u64)
                {
                    let panel = Panel(flash_core::PanelId::from_raw(raw));
                    d.raw_set("panel", lua.create_any_userdata(panel)?)?;
                }
                t.raw_set(&n.data, data_value)?;
            }
            _ => continue,
        }
        // Shared by the round's hooks: frozen, so none sees another's
        // change (Stage 13a-1).
        t.set_readonly(true);
        batch.raw_push(t)?;
    }
    batch.set_readonly(true);
    Ok(batch)
}

pub(crate) fn kinds_of(names: &str) -> mlua::Result<EventKinds> {
    names
        .split(',')
        .map(str::trim)
        .try_fold(EventKinds::NONE, |k, name| {
            Ok(k | match name {
                "document" => EventKinds::DOCUMENT,
                "selection" => EventKinds::SELECTION,
                "mode" => EventKinds::MODE,
                "view" => EventKinds::VIEW,
                "buffer" => EventKinds::BUFFER,
                "save" => EventKinds::SAVE,
                "focus" => EventKinds::FOCUS,
                "resize" => EventKinds::RESIZE,
                "visible" => EventKinds::VISIBLE,
                "pending" => EventKinds::PENDING,
                "plugin" => EventKinds::PLUGIN,
                "diagnostics" => EventKinds::DIAGNOSTICS,
                "view-focus" => EventKinds::VIEW_FOCUS,
                "all" => EventKinds::ALL,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "unknown event kind {other:?}"
                    )));
                }
            })
        })
}

pub(crate) fn view_of(handle: &AnyUserData) -> mlua::Result<ViewId> {
    Ok(handle.borrow::<View>()?.0)
}

pub(crate) fn buffer_of(handle: &AnyUserData) -> mlua::Result<flash_core::DocumentId> {
    Ok(handle.borrow::<Buffer>()?.0)
}

pub(crate) fn document(ed: &Editor, view: ViewId) -> mlua::Result<&flash_core::Document> {
    ed.view_document(view)
        .map(|(_, d)| d)
        .ok_or_else(|| mlua::Error::runtime("no such view"))
}
