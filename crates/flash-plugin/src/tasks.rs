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
pub(crate) const YIELDING: &[&str] = &["input", "confirm"];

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
        if yielding[k] then
            local start = "__start_" .. k
            f = function(_, ...)
                local h = live()
                return coroutine.yield(h[start](h, ...))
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

/// Every plugin's tasks and timer functions.
#[derive(Default)]
pub(crate) struct Tasks {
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
    }
}

/// An answer as the Luau values the waiting call returns.
pub(crate) fn answer_value(lua: &Lua, answer: IoAnswer) -> mlua::Result<Value> {
    Ok(match answer {
        IoAnswer::Input(Some(text)) => Value::String(lua.create_string(&text)?),
        IoAnswer::Input(None) => Value::Nil,
        IoAnswer::Confirm(yes) => Value::Boolean(yes),
    })
}
