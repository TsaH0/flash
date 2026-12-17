//! Calls from the editor into a plugin's exports.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use flash_core::{
    CmdlineAppearance, Context, DocumentId, Editor, Effects, StatuslineContext, StatuslineLayout,
};
use slotmap::Key;

use crate::guest::{free_guest, take_returned, write_guest};
use crate::host::input::apply_binds_reporting;
use crate::{HostInner, WasmPlugin, command_budget, modal};

/// Invokes a command callback on a loaded WASM plugin.
pub(crate) fn invoke_command(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    cb_id: u32,
    editor: &mut Editor,
    cx: &Context<'_>,
) -> Effects {
    let register = editor.command_register();
    let (Some(plugin_rc), Some(host_rc)) = (plugin_weak.upgrade(), host_weak.upgrade()) else {
        return Effects::default();
    };
    let (editor_cell, fuel) = {
        let h = host_rc.borrow();
        (Rc::clone(&h.editor_cell), command_budget(h.limits, editor))
    };
    let Ok(_guard) = editor_cell.enter(editor) else {
        return Effects::default();
    };
    let Ok(mut plugin) = plugin_rc.try_borrow_mut() else {
        return Effects::default();
    };
    let Some(func) = plugin.on_command else {
        return Effects::default();
    };
    let _ = plugin.store.set_fuel(fuel);
    plugin.store.data_mut().effects = Effects::default();
    plugin.store.data_mut().count = cx.count;
    plugin.store.data_mut().register = register;
    let arg = cx.arg.unwrap_or("");
    let Ok((ptr, len)) = write_guest(&mut plugin, arg.as_bytes()) else {
        return Effects::default();
    };
    let res = func.call(&mut plugin.store, (cb_id, ptr, len));
    free_guest(&mut plugin, ptr, len);
    let pending = std::mem::take(&mut plugin.store.data_mut().pending_binds);
    let owner = plugin.owner;
    let name = plugin.name.clone();
    let mut fx = std::mem::take(&mut plugin.store.data_mut().effects);
    let deferred = std::mem::take(&mut plugin.store.data_mut().deferred);
    drop(plugin);
    drop(_guard);
    editor.mark_statusline_dirty();
    fx = fx.or(apply_binds_reporting(editor, owner, &name, pending));
    if let Err(e) = res {
        fx = fx.or(editor.notify(format!("wasm:{name}: {e}")));
    }
    fx.or(modal::run_deferred(editor, deferred))
}

/// Largest text a `flash_on_save` callback may give (a notebook with
/// its outputs).
const MAX_SAVE_TEXT: usize = 64 << 20;

/// Invokes `flash_on_save` for a document whose saves the plugin claimed
/// (`claim_saves`): the text to write, or why the save must fail.
pub(crate) fn invoke_save(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    editor: &mut Editor,
    doc: DocumentId,
) -> Result<String, String> {
    let (Some(plugin_rc), Some(host_rc)) = (plugin_weak.upgrade(), host_weak.upgrade()) else {
        return Err("plugin is gone".into());
    };
    let (editor_cell, fuel) = {
        let h = host_rc.borrow();
        (Rc::clone(&h.editor_cell), command_budget(h.limits, editor))
    };
    let Ok(_guard) = editor_cell.enter(editor) else {
        return Err("plugin is busy".into());
    };
    let Ok(mut plugin) = plugin_rc.try_borrow_mut() else {
        return Err("plugin is busy".into());
    };
    let Some(func) = plugin.on_save else {
        return Err("plugin has no flash_on_save".into());
    };
    let _ = plugin.store.set_fuel(fuel);
    plugin.store.data_mut().effects = Effects::default();
    let packed = func
        .call(&mut plugin.store, doc.data().as_ffi() as i64)
        .map_err(|e| e.to_string())?;
    let buf = take_returned(&mut plugin, packed, MAX_SAVE_TEXT)
        .ok_or_else(|| "plugin gave nothing to save".to_owned())?;
    String::from_utf8(buf).map_err(|_| "plugin gave text that is not UTF-8".into())
}

/// Invokes an event hook callback on a loaded WASM plugin.
pub(crate) fn invoke_event(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    cb_id: u32,
    editor: &mut Editor,
    payload: &str,
) -> Effects {
    let (Some(plugin_rc), Some(host_rc)) = (plugin_weak.upgrade(), host_weak.upgrade()) else {
        return Effects::default();
    };
    let (editor_cell, fuel) = {
        let h = host_rc.borrow();
        (Rc::clone(&h.editor_cell), h.limits.render_fuel)
    };
    let Ok(_guard) = editor_cell.enter(editor) else {
        return Effects::default();
    };
    let Ok(mut plugin) = plugin_rc.try_borrow_mut() else {
        return Effects::default();
    };
    let Some(func) = plugin.on_event else {
        return Effects::default();
    };
    let _ = plugin.store.set_fuel(fuel);
    plugin.store.data_mut().effects = Effects::default();
    let Ok((ptr, len)) = write_guest(&mut plugin, payload.as_bytes()) else {
        return Effects::default();
    };
    let _ = func.call(&mut plugin.store, (cb_id, ptr, len));
    free_guest(&mut plugin, ptr, len);
    let pending = std::mem::take(&mut plugin.store.data_mut().pending_binds);
    let owner = plugin.owner;
    let name = plugin.name.clone();
    let mut fx = std::mem::take(&mut plugin.store.data_mut().effects);
    let deferred = std::mem::take(&mut plugin.store.data_mut().deferred);
    drop(plugin);
    drop(_guard);
    if !pending.is_empty() {
        fx = fx.or(apply_binds_reporting(editor, owner, &name, pending));
    }
    fx.or(modal::run_deferred(editor, deferred))
}

/// Invokes `flash_render_statusline` on a loaded WASM plugin.
pub(crate) fn invoke_statusline(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    ctx: &StatuslineContext,
) -> Option<StatuslineLayout> {
    let (plugin_rc, host_rc) = (plugin_weak.upgrade()?, host_weak.upgrade()?);
    let fuel = host_rc.borrow().limits.render_fuel;
    let mut plugin = plugin_rc.try_borrow_mut().ok()?;
    let func = plugin.render_statusline?;
    let _ = plugin.store.set_fuel(fuel);
    let json = serde_json::to_vec(ctx).ok()?;
    let (ptr, len) = write_guest(&mut plugin, &json).ok()?;
    let packed = func.call(&mut plugin.store, (ptr, len));
    free_guest(&mut plugin, ptr, len);
    let buf = take_returned(&mut plugin, packed.ok()?, 65_536)?;
    serde_json::from_slice(&buf).ok()
}

/// Invokes `flash_render_cmdline` on a loaded WASM plugin.
pub(crate) fn invoke_cmdline(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    kind: &str,
    input: &str,
) -> Option<CmdlineAppearance> {
    let (plugin_rc, host_rc) = (plugin_weak.upgrade()?, host_weak.upgrade()?);
    let fuel = host_rc.borrow().limits.render_fuel;
    let mut plugin = plugin_rc.try_borrow_mut().ok()?;
    let func = plugin.render_cmdline?;
    let _ = plugin.store.set_fuel(fuel);
    let (kptr, klen) = write_guest(&mut plugin, kind.as_bytes()).ok()?;
    let (iptr, ilen) = match write_guest(&mut plugin, input.as_bytes()) {
        Ok(written) => written,
        Err(_) => {
            free_guest(&mut plugin, kptr, klen);
            return None;
        }
    };
    let packed = func.call(&mut plugin.store, (kptr, klen, iptr, ilen));
    free_guest(&mut plugin, kptr, klen);
    free_guest(&mut plugin, iptr, ilen);
    let buf = take_returned(&mut plugin, packed.ok()?, 32_768)?;
    serde_json::from_slice(&buf).ok()
}
