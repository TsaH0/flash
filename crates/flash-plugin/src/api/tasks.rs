//! Tasks, asking the user, timers, and the files a task reads and writes.

use flash_core::Editor;
use flash_core::fsjob::FsOpKind;
use mlua::{AnyUserData, Function, Table, UserDataMethods, Value};

use super::MAX_TEXT_BYTES;
use super::convert::{bulk, err, flag, fs_path, start_fs, task_ticket, whole};
use crate::boundary::{noted, shared_of, view_of};

/// Tasks, asking the user, timers.
pub(super) fn tasks(reg: &mut mlua::UserDataRegistry<Editor>) {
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
    // `__start_input{prompt, default?}` -> ticket (the task handle's). Also
    // `ed:input(prompt, default?)` (Emacs's read-string).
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
    // ticket: the editor's picker over the items; the handle turns the
    // answered index into the chosen item.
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
            // The language its preview is highlighted in.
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
    // `__start_syntax_node(v, offset)` -> ticket: the named node around
    // `offset` from the syntax worker's tree, with its `parent`s, or nil
    // without a tree.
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
    // `__start_secret(name)` -> ticket: the value of a `[secrets]` entry,
    // through a `secret:<name>` grant the app checks.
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
    // -> ticket: a request through a `net:` grant, run by the app through
    // `curl`. Checked here so a bad request fails at once.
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
    // `__start_symbols(v)` -> ticket: the document's symbols from its
    // language server.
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
    // `__start_lsp_request(v, method, params?, {at?})` -> ticket: a request
    // of the document's server, its result as JSON values. `at` (a byte
    // offset) fills `params.position`.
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
}

/// Files, and opening them.
pub(super) fn files(reg: &mut mlua::UserDataRegistry<Editor>) {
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
            // Any bytes: a Luau string is not always UTF-8.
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
    // `open:` grant.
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
}
