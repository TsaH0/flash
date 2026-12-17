//! What a plugin draws or asks for: the statusline, the command line, the
//! pickers' look, themes, messages, prompts, overlays and line decorations.

use flash_core::marker::{Decor, MarkerSpec, Sign};
use flash_core::{Editor, ToastLevel};
use serde::Deserialize;
use wasmi::{Caller, Linker};

use crate::PluginStoreData;
use crate::calls::{invoke_cmdline, invoke_statusline};
use crate::guest::read_str;

/// Registers this module's imports.
pub(super) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "flash",
        "register_statusline",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.set_statusline_provider(owner, move |ctx| {
                        invoke_statusline(&plugin_weak, &host_weak, ctx)
                    })
                    .map(|_| 0)
                    .unwrap_or(-1)
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "mark_statusline_dirty",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            caller.data().editor_cell.with_editor(|ed| {
                ed.mark_statusline_dirty();
            });
            caller.data_mut().effects.message = true;
            0
        },
    )?;

    linker.func_wrap(
        "flash",
        "register_cmdline",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.set_cmdline_provider(owner, move |kind, input| {
                        invoke_cmdline(&plugin_weak, &host_weak, kind, input)
                    })
                    .map(|_| 0)
                    .unwrap_or(-1)
                })
                .unwrap_or(-1)
        },
    )?;

    // The pickers' look: plain data, read when a picker pages and draws
    // (no call into the plugin then). An empty or `null` JSON clears it.
    linker.func_wrap(
        "flash",
        "set_picker_appearance",
        |mut caller: Caller<'_, PluginStoreData>, ptr: i32, len: i32| -> i32 {
            let Some(json) = read_str(&caller, ptr, len) else {
                return -1;
            };
            let look: Option<flash_core::PickerAppearance> = if json.trim().is_empty() {
                None
            } else {
                match serde_json::from_str(&json) {
                    Ok(look) => look,
                    Err(_) => return -1,
                }
            };
            let owner = caller.data().owner;
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_picker_appearance(owner, look).is_ok());
            caller.data_mut().effects.picker = true;
            if res == Some(true) { 0 } else { -1 }
        },
    )?;

    // The plugin's theme layer (as Luau's `ed:theme`): a JSON object of
    // scope -> "bold italic" or {fg?, bg?, modifiers?}; `{}` clears it,
    // an unload too. An unknown `ui.*` scope refuses the whole layer.
    // `set_base_theme`: its base layer, under the `theme` preset (a look
    // plugin's colors, which `:theme <preset>` still replaces).
    for (name, base) in [("set_theme", false), ("set_base_theme", true)] {
        linker.func_wrap(
            "flash",
            name,
            move |mut caller: Caller<'_, PluginStoreData>, ptr: i32, len: i32| -> i32 {
                let Some(json) = read_str(&caller, ptr, len) else {
                    return -1;
                };
                let Ok(styles) = parse_theme_json(&json) else {
                    return -1;
                };
                let count = styles.len() as i32;
                let owner = caller.data().owner;
                let fx = caller.data().editor_cell.with_editor(|ed| {
                    if base {
                        ed.set_plugin_base_theme(owner, styles)
                    } else {
                        ed.set_plugin_theme(owner, styles)
                    }
                });
                match fx {
                    Some(fx) => {
                        let e = &mut caller.data_mut().effects;
                        *e = e.or(fx);
                        e.message = true;
                        count
                    }
                    None => -1,
                }
            },
        )?;
    }

    linker.func_wrap(
        "flash",
        "set_message",
        |mut caller: Caller<'_, PluginStoreData>, msg_ptr: i32, msg_len: i32| -> i32 {
            let Some(msg) = read_str(&caller, msg_ptr, msg_len) else {
                return -1;
            };
            if let Some(fx) = caller.data().editor_cell.with_editor(|ed| ed.notify(msg)) {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "notify",
        |mut caller: Caller<'_, PluginStoreData>,
         lvl_ptr: i32,
         lvl_len: i32,
         msg_ptr: i32,
         msg_len: i32|
         -> i32 {
            let (Some(lvl), Some(msg)) = (
                read_str(&caller, lvl_ptr, lvl_len),
                read_str(&caller, msg_ptr, msg_len),
            ) else {
                return -1;
            };
            let level = match lvl.as_str() {
                "success" => ToastLevel::Success,
                "warn" | "warning" => ToastLevel::Warning,
                "error" => ToastLevel::Error,
                "progress" => ToastLevel::Progress,
                _ => ToastLevel::Info,
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.notify_toast(level, None, &msg))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "ask_input",
        |mut caller: Caller<'_, PluginStoreData>,
         label_ptr: i32,
         label_len: i32,
         init_ptr: i32,
         init_len: i32|
         -> i32 {
            let (Some(label), Some(initial)) = (
                read_str(&caller, label_ptr, label_len),
                read_str(&caller, init_ptr, init_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = {
                let d = caller.data_mut();
                let t = d.next_ticket;
                d.next_ticket = d.next_ticket.wrapping_add(1).max(1);
                t
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_input(owner, ticket, &label, &initial))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                ticket as i32
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "ask_confirm",
        |mut caller: Caller<'_, PluginStoreData>, text_ptr: i32, text_len: i32| -> i32 {
            let Some(text) = read_str(&caller, text_ptr, text_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = {
                let d = caller.data_mut();
                let t = d.next_ticket;
                d.next_ticket = d.next_ticket.wrapping_add(1).max(1);
                t
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_confirm(owner, ticket, &text))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                ticket as i32
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "overlay_add",
        |mut caller: Caller<'_, PluginStoreData>,
         ns_ptr: i32,
         ns_len: i32,
         start: i32,
         end: i32,
         scope_ptr: i32,
         scope_len: i32|
         -> i32 {
            if start < 0 || end < start {
                return -1;
            }
            let (Some(ns_name), Some(scope_name)) = (
                read_str(&caller, ns_ptr, ns_len),
                read_str(&caller, scope_ptr, scope_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let existing_ns = caller.data().namespaces.get(&ns_name).copied();
            let res = caller.data().editor_cell.with_editor(|ed| {
                let ns = match existing_ns {
                    Some(n) => n,
                    None => ed
                        .namespace(&ns_name)
                        .or_else(|| ed.register_namespace(&ns_name, owner).ok())?,
                };
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                let scope_id = ed.plugin_scope(&scope_name).ok()?;
                let mut spec = MarkerSpec::new(start as usize, end as usize, ns, owner);
                spec.decoration = Some(scope_id);
                ed.add_marker(doc, spec).ok()?;
                Some(ns)
            });
            match res {
                Some(Some(ns)) => {
                    caller.data_mut().namespaces.insert(ns_name, ns);
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "overlay_clear",
        |mut caller: Caller<'_, PluginStoreData>, ns_ptr: i32, ns_len: i32| -> i32 {
            let Some(ns_name) = read_str(&caller, ns_ptr, ns_len) else {
                return -1;
            };
            let existing_ns = caller.data().namespaces.get(&ns_name).copied();
            let res = caller.data().editor_cell.with_editor(|ed| {
                let ns = existing_ns.or_else(|| ed.namespace(&ns_name))?;
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                Some(ed.clear_namespace_in(doc, ns))
            });
            match res {
                Some(Some(n)) => {
                    caller.data_mut().effects.text = true;
                    n as i32
                }
                _ => 0,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "decorate_lines",
        |mut caller: Caller<'_, PluginStoreData>,
         ns_ptr: i32,
         ns_len: i32,
         items_ptr: i32,
         items_len: i32|
         -> i32 {
            let (Some(ns_name), Some(raw)) = (
                read_str(&caller, ns_ptr, ns_len),
                read_str(&caller, items_ptr, items_len),
            ) else {
                return -1;
            };
            let Ok(specs): Result<Vec<WasmLineDecor>, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            let owner = caller.data().owner;
            let cached_ns = caller.data().namespaces.get(&ns_name).copied();
            let res = caller.data().editor_cell.with_editor(|ed| {
                let ns = match cached_ns {
                    Some(ns) => ns,
                    None => ed.register_namespace(&ns_name, owner).ok()?,
                };
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                let line_count = ed.document(doc)?.text().line_count();
                let mut items = Vec::with_capacity(specs.len());
                for s in specs {
                    if s.line >= line_count {
                        continue;
                    }
                    let sign = match s.sign {
                        Some((ch_str, scope_name)) => ch_str.chars().next().and_then(|ch| {
                            ed.plugin_scope(&scope_name)
                                .ok()
                                .map(|scope| Sign { ch, scope })
                        }),
                        None => None,
                    };
                    let line_scope = s
                        .line_scope
                        .as_deref()
                        .and_then(|sc| ed.plugin_scope(sc).ok());
                    let text = match s.text {
                        Some((txt, scope_name)) => ed
                            .plugin_scope(&scope_name)
                            .ok()
                            .map(|scope| (txt.into_boxed_str(), scope)),
                        None => None,
                    };
                    items.push((
                        s.line,
                        Decor {
                            sign,
                            line_scope,
                            text,
                            block: None,
                        },
                    ));
                }
                ed.decorate_lines(doc, ns, owner, items).ok()?;
                Some(ns)
            });
            match res {
                Some(Some(ns)) => {
                    caller.data_mut().namespaces.insert(ns_name, ns);
                    caller.data_mut().effects.markers = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    Ok(())
}

/// A theme layer from `set_theme`'s JSON: scope -> `"bold italic"` or
/// `{fg?, bg?, modifiers?}`. Refused whole for a bad entry or an unknown
/// `ui.*` scope.
fn parse_theme_json(
    json: &str,
) -> Result<std::collections::BTreeMap<String, flash_core::theme::Style>, String> {
    use flash_core::theme::Style;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Words(String),
        Parts {
            #[serde(default)]
            fg: Option<String>,
            #[serde(default)]
            bg: Option<String>,
            #[serde(default)]
            modifiers: Vec<String>,
        },
    }
    let raw: std::collections::BTreeMap<String, Entry> =
        serde_json::from_str(json).map_err(|e| e.to_string())?;
    // As Luau's `ed:theme`.
    if raw.len() > 4096 {
        return Err("at most 4096 scopes".to_owned());
    }
    let mut out = std::collections::BTreeMap::new();
    for (scope, entry) in raw {
        if scope.is_empty() || scope.len() > 128 || !Editor::themable_scope(&scope) {
            return Err(format!("unknown scope {scope:?}"));
        }
        let style = match entry {
            Entry::Words(w) => {
                let words: Vec<String> = w.split_whitespace().map(str::to_owned).collect();
                Style::from_parts(None, None, &words)
            }
            Entry::Parts { fg, bg, modifiers } => {
                Style::from_parts(fg.as_deref(), bg.as_deref(), &modifiers)
            }
        }?;
        out.insert(scope, style);
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
struct WasmLineDecor {
    line: usize,
    #[serde(default)]
    sign: Option<(String, String)>,
    #[serde(default)]
    line_scope: Option<String>,
    #[serde(default)]
    text: Option<(String, String)>,
}
