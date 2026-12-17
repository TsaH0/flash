//! Panes, scratch buffers and panels.

use flash_core::{
    Context, DockSide, DocumentId, PaneSpec, PanelKind, PanelSpec, ScratchSpec, Size, Text, ViewId,
};
use serde::Deserialize;
use slotmap::{Key, KeyData};
use wasmi::{Caller, Linker};

use crate::PluginStoreData;
use crate::guest::{read_str, write_out};

/// Registers this module's imports.
pub(super) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "flash",
        "split_pane",
        |mut caller: Caller<'_, PluginStoreData>, vertical: u32| -> i32 {
            let cmd = if vertical != 0 { "vsplit" } else { "split" };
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
        "close_pane",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named("close-view", &Context::default()))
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
        "focus_pane",
        |mut caller: Caller<'_, PluginStoreData>, dir_ptr: i32, dir_len: i32| -> i32 {
            let Some(dir) = read_str(&caller, dir_ptr, dir_len) else {
                return -1;
            };
            let cmd = match dir.as_str() {
                "left" => "jump-view-left",
                "right" => "jump-view-right",
                "up" => "jump-view-up",
                "down" => "jump-view-down",
                "next" => "next-tile",
                "prev" => "previous-tile",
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
        "create_scratch",
        |caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         text_ptr: i32,
         text_len: i32|
         -> i64 {
            let (Some(name), Some(text)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, text_ptr, text_len),
            ) else {
                return 0;
            };
            let owner = caller.data().owner;
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let spec = ScratchSpec {
                        name,
                        text: Text::from(text.as_str()),
                        read_only: true,
                        listed: false,
                        language: None,
                    };
                    ed.open_scratch(owner, spec)
                        .map(|id| id.data().as_ffi() as i64)
                        .unwrap_or(0)
                })
                .unwrap_or(0)
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_scratch_text",
        |mut caller: Caller<'_, PluginStoreData>,
         doc_bits: i64,
         text_ptr: i32,
         text_len: i32|
         -> i32 {
            let Some(text) = read_str(&caller, text_ptr, text_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let doc = DocumentId::from(KeyData::from_ffi(doc_bits as u64));
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.replace_scratch_text(owner, doc, &text));
            match res {
                Some(Ok(fx)) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "open_panel",
        |mut caller: Caller<'_, PluginStoreData>, spec_ptr: i32, spec_len: i32| -> i64 {
            let Some(json) = read_str(&caller, spec_ptr, spec_len) else {
                return 0;
            };
            let Ok(spec): Result<WasmPanelSpec, _> = serde_json::from_str(&json) else {
                return 0;
            };
            let owner = caller.data().owner;
            let size = if spec.percent {
                Size::Percent(spec.size.min(100) as u8)
            } else {
                Size::Cells(spec.size)
            };
            let kind = match spec.kind.as_str() {
                "bottom" => PanelKind::Dock {
                    side: DockSide::Bottom,
                    size,
                },
                "left" => PanelKind::Dock {
                    side: DockSide::Left,
                    size,
                },
                "right" => PanelKind::Dock {
                    side: DockSide::Right,
                    size,
                },
                "full" => PanelKind::Full {
                    collapse_below: spec.collapse_below,
                },
                _ => PanelKind::Float {
                    collapse_below: spec.collapse_below,
                },
            };
            let panes = spec
                .panes
                .into_iter()
                .map(|p| PaneSpec {
                    doc: DocumentId::from(KeyData::from_ffi(p.doc_id)),
                    width: p.width.map(|w| {
                        if p.width_percent {
                            Size::Percent(w.min(100) as u8)
                        } else {
                            Size::Cells(w)
                        }
                    }),
                    primary: p.primary,
                })
                .collect();
            let panel_spec = PanelSpec {
                kind,
                title: spec.title,
                header: spec.header,
                footer: spec.footer,
                panes,
            };
            let focus = spec.focus.unwrap_or(Some(0));
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.open_panel(owner, panel_spec, focus));
            match res {
                Some(Ok(panel_id)) => {
                    let data = caller.data_mut();
                    let handle = data.next_panel;
                    data.next_panel += 1;
                    data.panels.insert(handle, panel_id);
                    data.effects.resize = true;
                    handle as i64
                }
                _ => 0,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "close_panel",
        |mut caller: Caller<'_, PluginStoreData>, panel_bits: i64| -> i32 {
            let owner = caller.data().owner;
            let Some(panel_id) = caller.data_mut().panels.remove(&(panel_bits as u64)) else {
                return -1;
            };
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.close_panel(owner, panel_id));
            match res {
                Some(Ok(())) => {
                    caller.data_mut().effects.resize = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "list_views",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let json = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let focus = ed.focus();
                    let items: Vec<serde_json::Value> = ed
                        .views()
                        .map(|(vid, v)| {
                            let mode = ed
                                .modes()
                                .info(v.mode())
                                .map(|m| m.name)
                                .unwrap_or("normal");
                            serde_json::json!({
                                "view_id": vid.data().as_ffi(),
                                "doc_id": v.doc().data().as_ffi(),
                                "mode": mode,
                                "active": focus == Some(vid),
                            })
                        })
                        .collect();
                    serde_json::Value::Array(items).to_string()
                })
                .unwrap_or_else(|| "[]".to_owned());
            write_out(&mut caller, out_ptr, out_cap, json.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "focus_view",
        |caller: Caller<'_, PluginStoreData>, view_bits: i64| -> i32 {
            let view_id = ViewId::from(KeyData::from_ffi(view_bits as u64));
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_focus(view_id));
            match res {
                Some(Ok(())) => 0,
                _ => -1,
            }
        },
    )?;

    Ok(())
}

#[derive(Deserialize)]
struct WasmPanelSpec {
    kind: String, // "float" | "full" | "bottom" | "left" | "right"
    #[serde(default = "default_size")]
    size: u16,
    #[serde(default)]
    percent: bool,
    #[serde(default = "default_collapse")]
    collapse_below: u16,
    #[serde(default)]
    title: String,
    #[serde(default)]
    header: String,
    #[serde(default)]
    footer: String,
    panes: Vec<WasmPaneSpec>,
    /// Which pane takes focus: absent focuses the first; `null` none.
    #[serde(default, deserialize_with = "present")]
    focus: Option<Option<usize>>,
}

/// A field that is present (even `null`) is `Some`: tells `"focus": null`
/// from a missing field, which plain `Option<Option<_>>` cannot.
fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

fn default_size() -> u16 {
    35
}

fn default_collapse() -> u16 {
    80
}

#[derive(Deserialize)]
struct WasmPaneSpec {
    doc_id: u64,
    #[serde(default)]
    width: Option<u16>,
    #[serde(default)]
    width_percent: bool,
    #[serde(default)]
    primary: bool,
}

#[cfg(test)]
mod panel_spec_tests {
    use super::WasmPanelSpec;

    fn focus(json_focus: &str) -> Option<Option<usize>> {
        let json = format!(r#"{{"kind":"bottom","panes":[]{json_focus}}}"#);
        serde_json::from_str::<WasmPanelSpec>(&json).unwrap().focus
    }

    #[test]
    fn panel_focus_tells_null_from_absent() {
        assert_eq!(focus(""), None, "absent: the first pane, as in ABI v1");
        assert_eq!(focus(r#","focus":null"#), Some(None), "null: keep focus");
        assert_eq!(focus(r#","focus":1"#), Some(Some(1)));
    }
}
