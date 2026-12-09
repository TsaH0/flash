//! Tasks (Stage 13a-2 T5, design §3): plugin code that waits without
//! blocking, as coroutines.
//!
//! - `ed:task(fn)` queues `fn(ed)` as a coroutine; it starts at the host's
//!   next [`Host::resume_due`](crate::Host::resume_due), once a frame.
//! - The `ed` a task gets is a **task handle**: a table whose methods
//!   forward to the live editor handle, which the host puts in the task's
//!   slot before each resume and takes out after, so the handle stays good
//!   across yields and raises `task handle used outside its task` anywhere
//!   else.
//! - A waiting call (`input`, `confirm`, and in Task 6 the files calls and
//!   `open`) is the editor method `__start_<name>`, which asks and returns
//!   a ticket, then `coroutine.yield(ticket)` in the handle's Luau; the
//!   answer for that ticket resumes the task with the call's result. A
//!   Rust callback cannot yield through mlua's safe API, so the yield is
//!   in Luau.
//! - Each resume is an entry with a fresh command budget; the resumes of
//!   one frame stop once they took the frame's budget (2 ms), oldest
//!   first, the rest waiting for the next frame.
//! - At most [`MAX_TASKS`] live tasks and [`MAX_REQUESTS`] tickets
//!   outstanding per plugin. An unload or reload drops the plugin's tasks,
//!   its tickets (a late answer resumes nothing) and its timers.

use std::collections::{HashMap, HashSet, VecDeque};

use flash_core::{IoAnswer, Owner};
use mlua::{Lua, RegistryKey, Table, Thread, Value};

/// Live tasks per plugin, at most.
pub const MAX_TASKS: usize = 64;
/// Outstanding requests (tickets) per plugin, at most.
pub const MAX_REQUESTS: usize = 32;

/// The calls a task handle yields on, by method name (each has an editor
/// method `__start_<name>`).
pub(crate) const YIELDING: &[&str] = &[
    "input",
    "confirm",
    // Task 6: files and opening files.
    "fs_list",
    "fs_stat",
    "fs_read",
    "fs_write",
    "fs_mkdir",
    "fs_create",
    "fs_rename",
    "fs_copy",
    "fs_trash",
    "fs_remove",
    "open",
    // Stage 13c: the syntax node at an offset; language-server calls.
    "syntax_node",
    "symbols",
    "lsp_request",
    // Stage 13d: secrets, HTTP.
    "secret",
    "http",
];

/// Calls a task handle yields on only when their first argument is a
/// table: `ed:run{cmd = ...}` runs a program (Stage 13b), `ed:run(name)`
/// a command, at once.
pub(crate) const YIELDING_WITH_TABLE: &[&str] = &["run"];

/// Calls whose answer the handle turns into one of their arguments' own
/// values: `ed:pick{items}` returns the chosen item (Stage 13c D5).
pub(crate) const YIELDING_PICK: &[&str] = &["pick"];

/// The task handle's Luau: `slot.h` is the live editor handle during a
/// resume, `nil` otherwise.
const HANDLE: &str = r#"local slot, yielding = ...
local cache = {}
local function live()
    local h = slot.h
    if h == nil then
        error("task handle used outside its task", 3)
    end
    return h
end
return setmetatable({}, {
    __index = function(_, k)
        local f = cache[k]
        if f ~= nil then
            return f
        end
        local how = yielding[k]
        if how == true then
            local start = "__start_" .. k
            f = function(_, ...)
                local h = live()
                return coroutine.yield(h[start](h, ...))
            end
        elseif how == "pick" then
            -- The answer is the chosen item's index: its own table back.
            f = function(_, spec, ...)
                local h = live()
                local i = coroutine.yield(h.__start_pick(h, spec, ...))
                return i and spec.items[i] or nil
            end
        elseif how == "table" then
            local start = "__start_" .. k
            f = function(_, first, ...)
                local h = live()
                if type(first) == "table" then
                    return coroutine.yield(h[start](h, first, ...))
                end
                return h[k](h, first, ...)
            end
        else
            f = function(_, ...)
                local h = live()
                return h[k](h, ...)
            end
        end
        cache[k] = f
        return f
    end,
    __newindex = function()
        error("the task handle is read-only", 2)
    end,
    __metatable = false,
})"#;

pub(crate) struct Task {
    pub(crate) id: u64,
    pub(crate) owner: Owner,
    pub(crate) thread: Thread,
    /// `{h = handle}` during a resume.
    pub(crate) slot: Table,
    /// The task handle (passed to `fn` at the start).
    pub(crate) handle: Table,
    /// The ticket it waits on.
    pub(crate) waiting: Option<u64>,
}

/// A timer's function.
pub(crate) struct TimerFn {
    pub(crate) owner: Owner,
    pub(crate) run: RegistryKey,
    pub(crate) every: bool,
}

/// What a plugin asks of one of its jobs (`job:write`, …), applied by the
/// frontend once a frame (Stage 13b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOp {
    Write(String),
    CloseStdin,
    Kill,
}

/// A job's functions.
pub(crate) struct JobFns {
    pub(crate) owner: Owner,
    pub(crate) on_stdout: Option<RegistryKey>,
    pub(crate) on_stderr: Option<RegistryKey>,
    pub(crate) on_exit: Option<RegistryKey>,
}

/// A watch's function (Stage 13d D3).
pub(crate) struct WatchFn {
    pub(crate) owner: Owner,
    pub(crate) f: RegistryKey,
}

/// Every plugin's tasks and timer functions.
#[derive(Default)]
pub(crate) struct Tasks {
    /// Watches (Stage 13d): their functions by ID, their batches waiting
    /// to run, and those cancelled from Luau, still to stop in the
    /// frontend.
    pub(crate) watches: HashMap<u64, WatchFn>,
    pub(crate) watch_events: VecDeque<(Owner, u64, Vec<flash_core::fsjob::WatchEvent>)>,
    pub(crate) unwatched: Vec<u64>,
    /// Jobs (Stage 13b): their functions by ID, what scripts asked of
    /// them, and their events waiting to run.
    pub(crate) jobs: HashMap<u64, JobFns>,
    pub(crate) job_ops: Vec<(Owner, u64, JobOp)>,
    pub(crate) job_events: VecDeque<(Owner, u64, flash_core::procjob::JobEvent)>,
    pub(crate) next_job: u64,
    pub(crate) list: Vec<Task>,
    /// Tasks to resume, oldest first: `None` starts one.
    pub(crate) ready: VecDeque<(u64, Option<IoAnswer>)>,
    next_task: u64,
    next_ticket: u64,
    pub(crate) timers: HashMap<u64, TimerFn>,
    /// Timers cancelled from Luau, still to cancel in the editor.
    pub(crate) cancelled: HashSet<u64>,
}

impl Tasks {
    /// Live tasks of `owner`.
    pub(crate) fn live(&self, owner: Owner) -> usize {
        self.list.iter().filter(|t| t.owner == owner).count()
    }

    /// Tickets `owner` waits on.
    pub(crate) fn outstanding(&self, owner: Owner) -> usize {
        self.list
            .iter()
            .filter(|t| t.owner == owner && t.waiting.is_some())
            .count()
    }

    /// A new task of `owner` running `run`, queued to start.
    pub(crate) fn spawn(
        &mut self,
        lua: &Lua,
        owner: Owner,
        run: mlua::Function,
    ) -> mlua::Result<()> {
        if self.live(owner) >= MAX_TASKS {
            return Err(mlua::Error::runtime(format!(
                "task: at most {MAX_TASKS} tasks per plugin"
            )));
        }
        let thread = lua.create_thread(run)?;
        let slot = lua.create_table()?;
        let yielding = lua.create_table()?;
        for name in YIELDING {
            yielding.raw_set(*name, true)?;
        }
        for name in YIELDING_WITH_TABLE {
            yielding.raw_set(*name, "table")?;
        }
        for name in YIELDING_PICK {
            yielding.raw_set(*name, "pick")?;
        }
        let handle: Table = lua
            .load(HANDLE)
            .set_name("=task")
            .call((slot.clone(), yielding))?;
        self.next_task += 1;
        let id = self.next_task;
        self.list.push(Task {
            id,
            owner,
            thread,
            slot,
            handle,
            waiting: None,
        });
        self.ready.push_back((id, None));
        Ok(())
    }

    /// A ticket for task `id`'s next wait, after the caps' checks.
    pub(crate) fn ticket(&mut self, id: u64) -> mlua::Result<u64> {
        let owner = self
            .list
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.owner)
            .ok_or_else(|| mlua::Error::runtime("only in a task"))?;
        if self.outstanding(owner) >= MAX_REQUESTS {
            return Err(mlua::Error::runtime(format!(
                "at most {MAX_REQUESTS} requests per plugin"
            )));
        }
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        if let Some(t) = self.list.iter_mut().find(|t| t.id == id) {
            t.waiting = Some(ticket);
        }
        Ok(ticket)
    }

    /// Task `id` waits on `ticket`, one the editor gave (a pending service
    /// answer, ADR-019): as on its own tickets, after the caps' checks.
    pub(crate) fn wait_on(&mut self, id: u64, ticket: u64) -> mlua::Result<()> {
        let owner = self
            .list
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.owner)
            .ok_or_else(|| mlua::Error::runtime("only in a task"))?;
        if self.outstanding(owner) >= MAX_REQUESTS {
            return Err(mlua::Error::runtime(format!(
                "at most {MAX_REQUESTS} requests per plugin"
            )));
        }
        if let Some(t) = self.list.iter_mut().find(|t| t.id == id) {
            t.waiting = Some(ticket);
        }
        Ok(())
    }

    /// The answer for `owner`'s `ticket`: its task is queued to resume
    /// with it. An answer no task waits on is dropped.
    pub(crate) fn deliver(&mut self, owner: Owner, ticket: u64, answer: IoAnswer) {
        if let Some(t) = self
            .list
            .iter_mut()
            .find(|t| t.owner == owner && t.waiting == Some(ticket))
        {
            t.waiting = None;
            self.ready.push_back((t.id, Some(answer)));
        }
    }

    /// Task `id` ended (finished, failed, or dropped).
    pub(crate) fn end(&mut self, id: u64) {
        self.list.retain(|t| t.id != id);
        self.ready.retain(|&(t, _)| t != id);
    }

    /// `owner`'s tasks, queued resumes and timer functions go.
    pub(crate) fn drop_owner(&mut self, owner: Owner) {
        let ids: Vec<u64> = self
            .list
            .iter()
            .filter(|t| t.owner == owner)
            .map(|t| t.id)
            .collect();
        for id in ids {
            self.end(id);
        }
        self.timers.retain(|_, t| t.owner != owner);
        self.jobs.retain(|_, j| j.owner != owner);
        self.job_ops.retain(|&(o, _, _)| o != owner);
        self.job_events.retain(|&(o, _, _)| o != owner);
        self.watches.retain(|_, w| w.owner != owner);
        self.watch_events.retain(|(o, _, _)| *o != owner);
    }
}

impl Tasks {
    /// Task `id`'s live editor handle, during its resume.
    pub(crate) fn live_handle(&self, id: u64) -> Option<mlua::AnyUserData> {
        let task = self.list.iter().find(|t| t.id == id)?;
        task.slot.raw_get::<Option<mlua::AnyUserData>>("h").ok()?
    }
}

/// An answer as the Luau values the waiting call returns: a value, or
/// `nil` and why (`"binary"`, `"too large"`, an error's message).
pub(crate) fn answer_values(lua: &Lua, answer: IoAnswer) -> mlua::Result<mlua::MultiValue> {
    use flash_core::fsjob::FsResult;
    let fail = |why: &str| -> mlua::Result<mlua::MultiValue> {
        Ok(mlua::MultiValue::from_vec(vec![
            Value::Nil,
            Value::String(lua.create_string(why)?),
        ]))
    };
    let one = |v: Value| Ok(mlua::MultiValue::from_vec(vec![v]));
    match answer {
        IoAnswer::Input(Some(text)) => one(Value::String(lua.create_string(&text)?)),
        IoAnswer::Input(None) => one(Value::Nil),
        IoAnswer::Confirm(yes) => one(Value::Boolean(yes)),
        IoAnswer::Pick(Some(i)) => one(Value::Integer(i as i64 + 1)),
        IoAnswer::Pick(None) => one(Value::Nil),
        // The innermost node, each with its `parent` (Stage 13c).
        IoAnswer::Secret(Ok(value)) => one(Value::String(lua.create_string(&value.0)?)),
        IoAnswer::Secret(Err(why)) => fail(&why),
        IoAnswer::Http(Err(why)) => fail(&why),
        IoAnswer::Http(Ok(r)) => {
            let t = lua.create_table_with_capacity(0, 4)?;
            t.raw_set("status", r.status)?;
            // Repeated names joined with ", " (RFC 9110 §5.3).
            let headers = lua.create_table_with_capacity(0, r.headers.len())?;
            for (name, value) in &r.headers {
                let joined = match headers.raw_get::<Option<String>>(name.as_str())? {
                    Some(before) => format!("{before}, {value}"),
                    None => value.clone(),
                };
                headers.raw_set(name.as_str(), joined)?;
            }
            t.raw_set("headers", headers)?;
            t.raw_set("body", lua.create_string(&r.body)?)?;
            t.raw_set("truncated", r.truncated)?;
            one(Value::Table(t))
        }
        IoAnswer::Lsp(Err(why)) => fail(&why),
        IoAnswer::Lsp(Ok(flash_core::PluginLsp::Json(value))) => {
            let null = crate::services::json_null(lua)?;
            one(crate::libs::from_json(lua, &value, &null, 0)?)
        }
        IoAnswer::Lsp(Ok(flash_core::PluginLsp::Symbols(symbols))) => {
            let list = lua.create_table_with_capacity(symbols.len(), 0)?;
            for s in &symbols {
                let t = lua.create_table_with_capacity(0, 7)?;
                t.raw_set("name", s.name.as_str())?;
                t.raw_set("kind", flash_core::lsp::symbol_kind_name(s.kind))?;
                if let Some(c) = &s.container {
                    t.raw_set("container", c.as_str())?;
                }
                let l = &s.location;
                t.raw_set("line", l.line)?;
                t.raw_set("character", l.character)?;
                if let Some((_, _, at)) = l.open {
                    t.raw_set("start", at)?;
                }
                if let Some(end) = l.end.and_then(|e| e.offset) {
                    t.raw_set("end", end)?;
                }
                list.raw_push(t)?;
            }
            one(Value::Table(list))
        }
        IoAnswer::Node(None) => one(Value::Nil),
        IoAnswer::Node(Some(nodes)) => {
            let mut parent = Value::Nil;
            for n in nodes.iter().rev() {
                let t = lua.create_table_with_capacity(0, 4)?;
                t.raw_set("kind", n.kind.as_str())?;
                t.raw_set("start", n.start)?;
                t.raw_set("end", n.end)?;
                t.raw_set("parent", parent)?;
                parent = Value::Table(t);
            }
            one(parent)
        }
        IoAnswer::Open(Ok(())) => one(Value::Boolean(true)),
        IoAnswer::Open(Err(e)) => fail(&e),
        IoAnswer::Run(Ok(out)) => {
            let t = lua.create_table_with_capacity(0, 6)?;
            if let Some(code) = out.code {
                t.raw_set("code", code)?;
            }
            if let Some(signal) = out.signal {
                t.raw_set("signal", signal)?;
            }
            t.raw_set("stdout", out.stdout)?;
            t.raw_set("stderr", out.stderr)?;
            t.raw_set("timed_out", out.timed_out)?;
            t.raw_set("truncated", out.truncated)?;
            t.raw_set("ms", out.ms as f64)?;
            one(Value::Table(t))
        }
        IoAnswer::Run(Err(e)) => fail(&e),
        IoAnswer::Fs(result) => match result {
            FsResult::Entries { entries, truncated } => {
                let list = lua.create_table_with_capacity(entries.len(), 0)?;
                for e in &entries {
                    list.raw_push(entry_table(lua, e)?)?;
                }
                Ok(mlua::MultiValue::from_vec(vec![
                    Value::Table(list),
                    Value::Boolean(truncated),
                ]))
            }
            FsResult::Stat(Some(e)) => one(Value::Table(entry_table(lua, &e)?)),
            FsResult::Stat(None) => one(Value::Nil),
            FsResult::Text(text) => one(Value::String(lua.create_string(&text)?)),
            FsResult::Binary => fail("binary"),
            FsResult::TooLarge => fail("too large"),
            FsResult::Done => one(Value::Boolean(true)),
            FsResult::Err(e) => fail(&e),
        },
    }
}

/// `{name, path, kind, size, mtime, link_target?}`: `path` exact (see
/// `flash_core::fsjob`), `name` lossy.
fn entry_table(lua: &Lua, e: &flash_core::fsjob::Entry) -> mlua::Result<Table> {
    let t = lua.create_table_with_capacity(0, 6)?;
    t.raw_set("name", e.name.as_str())?;
    t.raw_set("path", flash_core::fsjob::encode_path(&e.path))?;
    t.raw_set("kind", e.kind.name())?;
    t.raw_set("size", e.size as f64)?;
    t.raw_set("mtime", e.mtime as f64)?;
    if let Some(target) = &e.link_target {
        t.raw_set("link_target", target.as_str())?;
    }
    Ok(t)
}
