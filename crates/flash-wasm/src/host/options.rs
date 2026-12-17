//! Options, plugin variables and registers.

use std::sync::Arc;

use flash_core::{Editor, Scope};
use wasmi::{Caller, Linker};

use crate::PluginStoreData;
use crate::guest::{read_str, write_out};

/// Registers this module's imports.
pub(super) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "flash",
        "set_option",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         val_ptr: i32,
         val_len: i32|
         -> i32 {
            let (Some(name), Some(val)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, val_ptr, val_len),
            ) else {
                return -1;
            };
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_option_text(Scope::Global, &name, &val));
            match res {
                Some(Ok(())) => {
                    caller.data_mut().effects.message = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    // The plugin's default for an option (a look plugin turning
    // `echo-area` on): under the user's config and `:set`; it goes when
    // the plugin unloads.
    linker.func_wrap(
        "flash",
        "set_option_default",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         val_ptr: i32,
         val_len: i32|
         -> i32 {
            let (Some(name), Some(val)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, val_ptr, val_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_option_default_text(owner, &name, &val));
            match res {
                Some(Ok(())) => {
                    caller.data_mut().effects.message = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_option",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            let Some(name) = read_str(&caller, name_ptr, name_len) else {
                return -1;
            };
            let val = caller
                .data()
                .editor_cell
                .with_editor(|ed| option_text(ed, &name))
                .flatten();
            let Some(val) = val else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, val.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_buffer_option",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         val_ptr: i32,
         val_len: i32|
         -> i32 {
            let (Some(name), Some(val)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, val_ptr, val_len),
            ) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                ed.set_option_text(Scope::Document(doc), &name, &val).ok()
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.message = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_buffer_var",
        |caller: Caller<'_, PluginStoreData>,
         key_ptr: i32,
         key_len: i32,
         val_ptr: i32,
         val_len: i32|
         -> i32 {
            let (Some(key), Some(val)) = (
                read_str(&caller, key_ptr, key_len),
                read_str(&caller, val_ptr, val_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                ed.set_view_state(view, owner, &key, Arc::new(val)).ok()
            });
            match res {
                Some(Some(_)) => 0,
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_buffer_var",
        |mut caller: Caller<'_, PluginStoreData>,
         key_ptr: i32,
         key_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            let Some(key) = read_str(&caller, key_ptr, key_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let val = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let any = ed.view_state(view, owner, &key)?;
                    any.downcast_ref::<String>().cloned()
                })
                .flatten();
            let Some(val) = val else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, val.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_global_var",
        |mut caller: Caller<'_, PluginStoreData>,
         key_ptr: i32,
         key_len: i32,
         val_ptr: i32,
         val_len: i32|
         -> i32 {
            let (Some(key), Some(val)) = (
                read_str(&caller, key_ptr, key_len),
                read_str(&caller, val_ptr, val_len),
            ) else {
                return -1;
            };
            let ok = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_global_var(&key, &val).is_ok())
                .unwrap_or(false);
            if ok {
                caller.data_mut().effects.message = true;
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_global_var",
        |mut caller: Caller<'_, PluginStoreData>,
         key_ptr: i32,
         key_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            let Some(key) = read_str(&caller, key_ptr, key_len) else {
                return -1;
            };
            let val = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.get_global_var(&key).map(str::to_owned));
            match val {
                Some(Some(s)) => write_out(&mut caller, out_ptr, out_cap, s.as_bytes()),
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_register",
        |mut caller: Caller<'_, PluginStoreData>,
         reg_char: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            let Some(ch) = char::from_u32(reg_char as u32) else {
                return -1;
            };
            let val = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    ed.read_register(ch, view).ok().map(|v| v.join("\n"))
                })
                .flatten();
            let Some(val) = val else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, val.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_register",
        |caller: Caller<'_, PluginStoreData>, reg_char: i32, text_ptr: i32, text_len: i32| -> i32 {
            let (Some(ch), Some(val)) = (
                char::from_u32(reg_char as u32),
                read_str(&caller, text_ptr, text_len),
            ) else {
                return -1;
            };
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.write_register(ch, vec![val]));
            match res {
                Some(Ok(())) => 0,
                _ => -1,
            }
        },
    )?;

    Ok(())
}

/// Option `name`'s value in the focused view, as `set_option` reads it
/// (`true`, `4`, a choice's name), so a plugin can write back what it read.
fn option_text(ed: &Editor, name: &str) -> Option<String> {
    let id = ed.options().id(name)?;
    let value = ed.option(id, ed.focus())?;
    Some(ed.options().format(id, value))
}

#[cfg(test)]
mod option_text_tests {
    use super::option_text;
    use flash_core::{Editor, Scope};

    #[test]
    fn options_read_as_set_option_writes_them() {
        let mut ed = Editor::new_minimal(80, 24);
        for (name, value) in [
            ("soft-wrap", "true"),
            ("tab-width", "3"),
            ("cmdline-border", "heavy"),
        ] {
            ed.set_option_text(Scope::Global, name, value).unwrap();
            assert_eq!(option_text(&ed, name).as_deref(), Some(value), "{name}");
        }
        assert_eq!(option_text(&ed, "no-such-option"), None);
    }
}
