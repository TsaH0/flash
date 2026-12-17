//! Pickers, compile runs and the quickfix list.

use flash_core::{Context, Text};
use serde::Deserialize;
use wasmi::{Caller, Linker};

use crate::PluginStoreData;
use crate::guest::read_str;

/// Registers this module's imports.
pub(super) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "flash",
        "open_picker",
        |mut caller: Caller<'_, PluginStoreData>, kind_ptr: i32, kind_len: i32| -> i32 {
            let Some(kind) = read_str(&caller, kind_ptr, kind_len) else {
                return -1;
            };
            let cmd = match kind.as_str() {
                "files" => "picker-files",
                "files_here" => "picker-files-here",
                "global_search" => "picker-global-search",
                "buffers" => "picker-buffers",
                "commands" => "picker-commands",
                "jumps" => "picker-jumps",
                "diagnostics" => "picker-diagnostics",
                "workspace_diagnostics" => "picker-workspace-diagnostics",
                "symbols" => "picker-symbols",
                "workspace_symbols" => "picker-workspace-symbols",
                "last" => "picker-last",
                _ => return -1,
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named(cmd, &Context::default()))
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
        "open_custom_picker",
        |mut caller: Caller<'_, PluginStoreData>,
         title_ptr: i32,
         title_len: i32,
         items_ptr: i32,
         items_len: i32|
         -> i32 {
            let (Some(title), Some(json)) = (
                read_str(&caller, title_ptr, title_len),
                read_str(&caller, items_ptr, items_len),
            ) else {
                return -1;
            };
            let Ok(raw_items): Result<Vec<WasmPickItem>, _> = serde_json::from_str(&json) else {
                return -1;
            };
            let owner = caller.data().owner;
            let items: Vec<flash_core::PickSpec> = raw_items
                .into_iter()
                .map(|i| flash_core::PickSpec {
                    text: i.text,
                    detail: i.detail,
                    preview: i.preview.map(|s| Text::from(s.as_str())),
                    language: i.language,
                })
                .collect();
            let ticket = {
                let d = caller.data_mut();
                let t = d.next_ticket;
                d.next_ticket = d.next_ticket.wrapping_add(1).max(1);
                t
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_pick(owner, ticket, &title, items))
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
        "compile_run",
        |mut caller: Caller<'_, PluginStoreData>, cmd_ptr: i32, cmd_len: i32| -> i32 {
            let Some(arg) = read_str(&caller, cmd_ptr, cmd_len) else {
                return -1;
            };
            let cx = Context {
                arg: if arg.is_empty() { None } else { Some(&arg) },
                ..Context::default()
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named("compile", &cx))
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
        "quickfix_next",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named("next-error", &Context::default()))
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
        "quickfix_prev",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named("previous-error", &Context::default()))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    Ok(())
}

#[derive(Deserialize)]
struct WasmPickItem {
    text: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    preview: Option<String>,
    #[serde(default)]
    language: Option<String>,
}
