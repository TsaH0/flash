//! Programs, watches and terminals.

use flash_core::Editor;
use mlua::{AnyUserData, Function, Table, UserDataMethods, Value};

use super::convert::{bulk, err, ext, fs_path, own_terminal, task_ticket};
use crate::boundary::{Buffer, noted, shared_of, view_of};

/// Programs, watches and terminals.
pub(super) fn programs(reg: &mut mlua::UserDataRegistry<Editor>) {
    // `__start_run{cmd, cwd?, stdin?, timeout_ms?, max_output?}`: a program
    // through a `run:` grant; the task handle yields.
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
    // and terminals are left.
    reg.add_method_mut("stop_runs", |lua, ed, ()| {
        // No answer comes: no task waits on it (ticket 0 is never one's).
        let fx = ed.ask_plugin_io(ed.acting(), 0, flash_core::PluginIoOp::StopRuns);
        noted(lua, fx);
        Ok(())
    });
    // `ed:spawn{cmd, cwd?, on_stdout?, on_stderr?, on_exit?}` -> Job: a
    // long-lived program; not a task call, it does not wait.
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
    // `ed:watch(path, fn(ed, events))` -> Watch: a file, or a directory's
    // entries, through an `fs.read` grant the frontend checks; `fn` gets
    // each batch of `{path, kind}`. Not a task call.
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
    // `ed:terminal{cmd, cwd?, env?, title?, on_exit?}` -> Buffer: `cmd` in
    // a pseudo-terminal, through a `run:` grant the frontend checks; the
    // buffer shows its screen. `on_exit(ed, code)` after it ends. Not a
    // task call.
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
}
