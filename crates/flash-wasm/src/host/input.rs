//! Modes, key bindings, commands and event hooks.

use std::collections::HashMap;

use flash_core::{
    Context, CursorShape, Editor, Effects, EventKinds, LocalTarget, ModeFlags, Owner,
};
use wasmi::{Caller, Linker};

use crate::PluginStoreData;
use crate::calls::{invoke_command, invoke_event};
use crate::guest::{read_str, write_out};

/// Registers this module's imports.
pub(super) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "flash",
        "register_mode",
        |caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         flags_bits: u32,
         cursor_kind: u32|
         -> i32 {
            let Some(name) = read_str(&caller, name_ptr, name_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let flags = ModeFlags {
                insert_unbound: (flags_bits & 1) != 0,
                terminal_unbound: false,
                min_grapheme: (flags_bits & 2) != 0,
                extend: (flags_bits & 4) != 0,
            };
            let cursor = match cursor_kind {
                1 => CursorShape::Bar,
                2 => CursorShape::Underline,
                _ => CursorShape::Block,
            };
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    if ed.modes().id(&name).is_some() {
                        return 0;
                    }
                    match ed.register_mode(&name, owner, flags, cursor) {
                        Ok(_) => 0,
                        Err(_) => -1,
                    }
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_mode",
        |mut caller: Caller<'_, PluginStoreData>, name_ptr: i32, name_len: i32| -> i32 {
            let Some(name) = read_str(&caller, name_ptr, name_len) else {
                return -1;
            };
            let fx = caller.data().editor_cell.with_editor(|ed| {
                let mode_id = ed.modes().id(&name)?;
                let view = ed.focus()?;
                Some(ed.set_mode(view, mode_id))
            });
            match fx {
                Some(Some(fx)) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_mode",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let mode = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.modes()
                        .info(ed.input_mode())
                        .map(|m| m.name.to_owned())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            write_out(&mut caller, out_ptr, out_cap, mode.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "bind_key",
        |mut caller: Caller<'_, PluginStoreData>,
         mode_ptr: i32,
         mode_len: i32,
         seq_ptr: i32,
         seq_len: i32,
         cmd_ptr: i32,
         cmd_len: i32|
         -> i32 {
            let (Some(mode), Some(seq), Some(cmd)) = (
                read_str(&caller, mode_ptr, mode_len),
                read_str(&caller, seq_ptr, seq_len),
                read_str(&caller, cmd_ptr, cmd_len),
            ) else {
                return -1;
            };
            caller
                .data_mut()
                .pending_binds
                .entry(mode)
                .or_default()
                .push((seq, cmd));
            0
        },
    )?;

    linker.func_wrap(
        "flash",
        "unbind_key",
        |mut caller: Caller<'_, PluginStoreData>,
         mode_ptr: i32,
         mode_len: i32,
         seq_ptr: i32,
         seq_len: i32|
         -> i32 {
            let (Some(mode), Some(seq)) = (
                read_str(&caller, mode_ptr, mode_len),
                read_str(&caller, seq_ptr, seq_len),
            ) else {
                return -1;
            };
            caller
                .data_mut()
                .pending_binds
                .entry(mode)
                .or_default()
                .push((seq, String::new()));
            0
        },
    )?;

    linker.func_wrap(
        "flash",
        "flush_keys",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            let owner = caller.data().owner;
            let pending = std::mem::take(&mut caller.data_mut().pending_binds);
            // No message: a plugin may try a layer and fall back on `-1`.
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    if apply_binds(ed, owner, pending).is_empty() {
                        0
                    } else {
                        -1
                    }
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "register_command",
        |caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         doc_ptr: i32,
         doc_len: i32,
         cb_id: u32|
         -> i32 {
            let (Some(name), Some(doc)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, doc_ptr, doc_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.register_command(&name, owner, &doc, move |ed, cx| {
                        invoke_command(&plugin_weak, &host_weak, cb_id, ed, cx)
                    })
                    .map(|_| 0)
                    .unwrap_or(-1)
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "override_command",
        |caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         doc_ptr: i32,
         doc_len: i32,
         cb_id: u32|
         -> i32 {
            let (Some(name), Some(doc)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, doc_ptr, doc_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.override_command(&name, owner, &doc, move |ed, cx| {
                        invoke_command(&plugin_weak, &host_weak, cb_id, ed, cx)
                    })
                    .map(|_| 0)
                    .unwrap_or(-1)
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "run_command",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         arg_ptr: i32,
         arg_len: i32|
         -> i32 {
            let (Some(name), Some(arg)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, arg_ptr, arg_len),
            ) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let cx = Context {
                    arg: if arg.is_empty() { None } else { Some(&arg) },
                    ..Context::default()
                };
                // An unknown name is still reported to the user by
                // `run_named`, and to the plugin as a failure.
                let known = ed.commands().id(&name).is_some();
                (known, ed.run_named(&name, &cx))
            });
            match res {
                Some((known, fx)) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    if known { 0 } else { -1 }
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "on_event",
        |caller: Caller<'_, PluginStoreData>, kind_ptr: i32, kind_len: i32, cb_id: u32| -> i32 {
            let Some(kind_name) = read_str(&caller, kind_ptr, kind_len) else {
                return -1;
            };
            let Some(kinds) = parse_event_kind(&kind_name) else {
                return -1;
            };
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.subscribe(kinds, owner, move |ed, _ev| {
                        invoke_event(&plugin_weak, &host_weak, cb_id, ed, &kind_name)
                    })
                    .map_or(-1, |_| 0)
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_local_keymap",
        |caller: Caller<'_, PluginStoreData>,
         target_kind: i32,
         mode_ptr: i32,
         mode_len: i32,
         pairs_ptr: i32,
         pairs_len: i32|
         -> i32 {
            let (Some(mode_name), Some(json)) = (
                read_str(&caller, mode_ptr, mode_len),
                read_str(&caller, pairs_ptr, pairs_len),
            ) else {
                return -1;
            };
            let Ok(pairs): Result<Vec<(String, String)>, _> = serde_json::from_str(&json) else {
                return -1;
            };
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let mode_id = ed.modes().id(&mode_name)?;
                let target = if target_kind == 1 {
                    LocalTarget::View(view)
                } else {
                    LocalTarget::Doc(ed.view(view)?.doc())
                };
                let borrowed: Vec<(&str, &str)> = pairs
                    .iter()
                    .map(|(k, c)| (k.as_str(), c.as_str()))
                    .collect();
                ed.bind_local(owner, target, mode_id, &borrowed).ok()
            });
            match res {
                Some(Some(())) => 0,
                _ => -1,
            }
        },
    )?;

    Ok(())
}

/// Keybindings queued by `bind_key`/`unbind_key`, per mode name, in call
/// order. An unbind is a row with an empty command.
pub(crate) type PendingBinds = HashMap<String, Vec<(String, String)>>;

/// The layer one mode's queued rows make: a later row for the same keys
/// replaces an earlier one, and an unbind (empty command) takes the keys'
/// earlier rows out, so `unbind_key` drops a key from the batch rather than
/// naming a command that does not exist (which would refuse the layer).
fn batch_layer(rows: &[(String, String)]) -> Vec<(&str, &str)> {
    let mut layer: Vec<(&str, &str)> = Vec::with_capacity(rows.len());
    for (keys, command) in rows {
        let keys = keys.trim();
        layer.retain(|&(k, _)| k != keys);
        if !command.trim().is_empty() {
            layer.push((keys, command.as_str()));
        }
    }
    layer
}

/// Applies a batch of queued bindings: each mode named in it gets `owner`'s
/// layer replaced by the batch's rows for that mode. Returns one message
/// per mode whose layer was refused (it keeps its previous layer).
fn apply_binds(editor: &mut Editor, owner: Owner, pending: PendingBinds) -> Vec<String> {
    let mut errors = Vec::new();
    for (mode_name, rows) in pending {
        let Some(mode_id) = editor.modes().id(&mode_name) else {
            errors.push(format!("bind_keys({mode_name}): no such mode"));
            continue;
        };
        if let Err(e) = editor.bind_keys(owner, mode_id, &batch_layer(&rows)) {
            errors.push(format!("bind_keys({mode_name}) failed: {e}"));
        }
    }
    errors
}

/// Applies `pending` and reports each refused layer on the status line.
pub(crate) fn apply_binds_reporting(
    editor: &mut Editor,
    owner: Owner,
    name: &str,
    pending: PendingBinds,
) -> Effects {
    let mut fx = Effects::default();
    for e in apply_binds(editor, owner, pending) {
        fx = fx.or(editor.notify(format!("wasm:{name}: {e}")));
    }
    fx
}

fn parse_event_kind(name: &str) -> Option<EventKinds> {
    match name {
        "edit" | "document" => Some(EventKinds::DOCUMENT),
        "selection" => Some(EventKinds::SELECTION),
        "mode" => Some(EventKinds::MODE),
        "view" => Some(EventKinds::VIEW),
        "buffer" | "open" | "close" => Some(EventKinds::BUFFER),
        "save" => Some(EventKinds::SAVE),
        "focus" => Some(EventKinds::FOCUS),
        // The focused view changed (a pane chosen, a buffer shown), as
        // Luau's `view-focus`; `focus` is the terminal's.
        "view-focus" => Some(EventKinds::VIEW_FOCUS),
        "resize" => Some(EventKinds::RESIZE),
        "diagnostics" => Some(EventKinds::DIAGNOSTICS),
        "pending" => Some(EventKinds::PENDING),
        "plugin" => Some(EventKinds::PLUGIN),
        _ => None,
    }
}

#[cfg(test)]
mod bind_batch_tests {
    use super::{PendingBinds, apply_binds, batch_layer};
    use flash_core::{Editor, parse_sequence};

    fn rows(r: &[(&str, &str)]) -> Vec<(String, String)> {
        r.iter()
            .map(|&(k, c)| (k.to_owned(), c.to_owned()))
            .collect()
    }

    #[test]
    fn unbind_takes_the_keys_out_of_the_batch() {
        let batch = rows(&[("h", "move-left"), ("l", "move-right"), ("h", "")]);
        assert_eq!(batch_layer(&batch), [("l", "move-right")]);
    }

    #[test]
    fn a_later_row_replaces_an_earlier_one_for_the_same_keys() {
        let batch = rows(&[("h", "move-left"), ("h", "move-right")]);
        assert_eq!(batch_layer(&batch), [("h", "move-right")]);
    }

    #[test]
    fn a_batch_with_an_unbind_is_applied_not_refused() {
        let mut ed = Editor::new_minimal(80, 24);
        let owner = ed.new_owner("wasm:test").unwrap();
        let normal = ed.modes().id("normal").unwrap();
        let keys = |k| parse_sequence(k).unwrap();

        let mut pending = PendingBinds::new();
        pending.insert(
            "normal".into(),
            rows(&[("F5", "move-left"), ("F6", "move-right")]),
        );
        assert!(apply_binds(&mut ed, owner, pending).is_empty());
        assert!(ed.keymap().lookup(normal, &keys("F6")).is_some());

        let mut pending = PendingBinds::new();
        pending.insert("normal".into(), rows(&[("F5", "move-left"), ("F6", "")]));
        assert!(apply_binds(&mut ed, owner, pending).is_empty());
        assert!(ed.keymap().lookup(normal, &keys("F5")).is_some());
        assert!(ed.keymap().lookup(normal, &keys("F6")).is_none());
    }

    #[test]
    fn refused_layers_and_unknown_modes_are_reported() {
        let mut ed = Editor::new_minimal(80, 24);
        let owner = ed.new_owner("wasm:test").unwrap();
        let mut pending = PendingBinds::new();
        pending.insert("normal".into(), rows(&[("F5", "no-such-command")]));
        pending.insert("no-such-mode".into(), rows(&[("F5", "move-left")]));
        let errors = apply_binds(&mut ed, owner, pending);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors
                .iter()
                .any(|e| e.contains("(normal)") && e.contains("no-such-command")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("(no-such-mode)")),
            "{errors:?}"
        );
    }
}

#[cfg(test)]
mod event_kind_tests {
    use super::{EventKinds, parse_event_kind};

    /// `view-focus` is the focused view changing, as for Luau; `focus`
    /// stays the terminal's.
    #[test]
    fn view_focus_is_its_own_event_kind() {
        assert_eq!(parse_event_kind("view-focus"), Some(EventKinds::VIEW_FOCUS));
        assert_eq!(parse_event_kind("focus"), Some(EventKinds::FOCUS));
        assert_eq!(parse_event_kind("view_focus"), None);
    }
}
