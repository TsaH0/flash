//! What a plugin registers: commands, overrides, hooks, segments, modes and
//! keys.

use flash_core::{Editor, ModeFlags};
use mlua::{AnyUserData, Function, Table, UserDataMethods, Value};

use super::convert::{cursor_shape, err, ext, hook_filter, mode_id, open_view};
use crate::boundary::{Buffer, command_body, hook_body, kinds_of, noted, segment_body, view_of};

/// Commands, overrides, modes, keys and hooks.
pub(super) fn registrations(reg: &mut mlua::UserDataRegistry<Editor>) {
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
    // the filter is matched in Rust, before the VM.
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
    // `ed:off(hook)` (Emacs's remove-hook): whether the plugin's hook was
    // removed.
    reg.add_method_mut("off", |_, ed, hook: AnyUserData| {
        let id = hook.borrow::<crate::boundary::Hook>()?.0;
        Ok(ed.unsubscribe_as(ed.acting(), id))
    });
    // `ed:segments_stale()`: the plugin's segments made again at the end of
    // the operation.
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
    // `ed:segment(name, fn(ed, view) -> text?)`: a status-line segment,
    // made again only when the focused view, its revision or its mode
    // changed; `ed:segment(name, nil)` removes it.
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
    // `ed:refresh_segments()`: the plugin's segments are made again at the
    // end of this operation (its own state changed).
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
}

/// Modes and keys.
pub(super) fn modes(reg: &mut mlua::UserDataRegistry<Editor>) {
    // `ed:mode(name, {insert = bool, extend = bool, cursor = "bar"})`.
    reg.add_method_mut("mode", |_, ed, (name, spec): (String, Option<Table>)| {
        let get = |k: &str| -> mlua::Result<bool> {
            spec.as_ref()
                .map_or(Ok(None), |t| t.get::<Option<bool>>(k))
                .map(Option::unwrap_or_default)
        };
        let insert = get("insert")?;
        // A plugin's mode never sends keys to a terminal.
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
    // `ed:bind_local(buffer_or_view, mode, {keys = command})`.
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
}
