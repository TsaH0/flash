//! What a plugin may ask of its host, and running commands.

use std::num::NonZeroUsize;

use flash_core::{Context, Editor};
use mlua::{AnyUserData, Function, Table, UserDataMethods, Value};

use super::MAX_TEXT_BYTES;
use super::convert::{context, count, err, ext, plugin_name, short, whole};
use crate::boundary::{noted, shared_of, view_object, view_of};

/// What a plugin may ask of its host: paths, grants, the other plugins, the clipboard.
pub(super) fn host(reg: &mut mlua::UserDataRegistry<Editor>) {
    // `ed:path(v)`: the file view `v` shows (its exact form), or nil.
    // Absolute: a file opened by a relative path is named from where Flash
    // started, so plugins can compare paths (an agent's edits name absolute
    // ones).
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
    // (`"save"`, `"run:git"`, …) as written.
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
}

/// Messages, running commands, and the plugin's own lifecycle.
pub(super) fn control(reg: &mut mlua::UserDataRegistry<Editor>) {
    reg.add_method_mut("notify", |lua, ed, text: mlua::LuaString| {
        let text = short(&text, "notify")?;
        noted(lua, ed.notify(text));
        Ok(())
    });
    // `ed:diagnostics(v)` -> `{{line, col, end_line, end_col, start, end,
    // severity, message}, ...}`: the document's, as they stand now, by
    // start; lines from 0, columns in bytes from 0.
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
    // `ed:screen()` -> width, height in cells.
    reg.add_method("screen", |_, ed, ()| Ok(ed.screen()));
    // `ed:pending()` -> `{keys = {name, ...}, next = {{key, command?, doc?,
    // prefix}, ...}}` or nil: the unfinished key sequence and what may
    // follow it.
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
            if let Some(arg) = &c.arg {
                row.raw_set("arg", arg.as_str())?;
            }
            row.raw_set("prefix", c.prefix)?;
            next.raw_push(row)?;
        }
        let t = lua.create_table_with_capacity(0, 2)?;
        t.raw_set("keys", keys)?;
        t.raw_set("next", next)?;
        Ok(Value::Table(t))
    });
    // `ed:toast(text, {ms?, scope?, id?})` -> id: a short message
    // bottom-right; with `id`, that toast is replaced (progress).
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
    // The init script's alone: queues a load, served after its chunk.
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
                // `ed:run{cmd = ...}`: a program, which waits.
                Value::Table(_) => {
                    return Err(err(
                        "run{cmd = ...}: only in a task (ed:task(function(ed) ... end))",
                    ));
                }
                _ => return Err(err("run: a command name, or {cmd = {...}} in a task")),
            };
            let arg = arg.map(|a| short(&a, "run")).transpose()?;
            let n = count(n)?;
            // On view `view`, if given, else the focused one.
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
    // the call it handles, or nil for the user (an override must not do
    // with its own grants what its caller may not).
    reg.add_function("caller", |lua, handle: AnyUserData| {
        let call = shared_of(lua)?.call.borrow().clone();
        handle.borrow_scoped::<Editor, _>(|ed| {
            call.filter(|c| c.caller != flash_core::Owner::BUILTIN)
                .and_then(|c| ed.owner_name(c.caller).map(str::to_owned))
        })
    });
    // `ed:target()`: the view the running command acts on (its caller's,
    // else the focused one), or nil (an override's view).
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
    // What the caller's override of `name` hides.
    reg.add_function(
        "run_beneath",
        |lua,
         (handle, name, arg, n): (AnyUserData, String, Option<mlua::LuaString>, Option<Value>)| {
            let arg = arg.map(|a| short(&a, "run_beneath")).transpose()?;
            let n = count(n)?;
            // No arguments, for the command being overridden: the call as
            // it came, as its caller (a save-as still asks about an
            // existing file, as the user would).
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
            // On the view the override's caller targeted.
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
