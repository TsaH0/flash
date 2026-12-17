//! Ergonomic Rust SDK for writing Flash WebAssembly plugins.
//!
//! Compile any crate depending on `flash-wasm-sdk` with:
//! `cargo build --target wasm32-unknown-unknown --release`
//!
//! The resulting `.wasm` file can be loaded directly by Flash.
//!
//! # Safety
//!
//! The wrappers here are safe to call. Every host import takes plain numbers
//! or the address and length of a buffer that the calling wrapper borrows for
//! the whole call, and the host checks both against the guest's memory.

#![expect(
    clippy::undocumented_unsafe_blocks,
    reason = "every block relies on the one contract in the crate's documentation"
)]

use serde::{Deserialize, Serialize};

/// Mode flag bitmask values for [`register_mode`].
pub const MODE_INSERT_UNBOUND: u32 = 1;
pub const MODE_MIN_GRAPHEME: u32 = 2;
pub const MODE_EXTEND: u32 = 4;

/// Cursor shape values for [`register_mode`].
pub const CURSOR_BLOCK: u32 = 0;
pub const CURSOR_BAR: u32 = 1;
pub const CURSOR_UNDERLINE: u32 = 2;

#[link(wasm_import_module = "flash")]
unsafe extern "C" {
    #[link_name = "register_mode"]
    fn host_register_mode(name_ptr: i32, name_len: i32, flags: u32, cursor: u32) -> i32;
    #[link_name = "set_mode"]
    fn host_set_mode(name_ptr: i32, name_len: i32) -> i32;
    #[link_name = "get_mode"]
    fn host_get_mode(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "bind_key"]
    fn host_bind_key(
        mode_ptr: i32,
        mode_len: i32,
        seq_ptr: i32,
        seq_len: i32,
        cmd_ptr: i32,
        cmd_len: i32,
    ) -> i32;
    #[link_name = "unbind_key"]
    fn host_unbind_key(mode_ptr: i32, mode_len: i32, seq_ptr: i32, seq_len: i32) -> i32;
    #[link_name = "flush_keys"]
    fn host_flush_keys() -> i32;
    #[link_name = "register_command"]
    fn host_register_command(
        name_ptr: i32,
        name_len: i32,
        doc_ptr: i32,
        doc_len: i32,
        cb_id: u32,
    ) -> i32;
    #[link_name = "override_command"]
    fn host_override_command(
        name_ptr: i32,
        name_len: i32,
        doc_ptr: i32,
        doc_len: i32,
        cb_id: u32,
    ) -> i32;
    #[link_name = "run_command"]
    fn host_run_command(name_ptr: i32, name_len: i32, arg_ptr: i32, arg_len: i32) -> i32;
    #[link_name = "on_event"]
    fn host_on_event(kind_ptr: i32, kind_len: i32, cb_id: u32) -> i32;
    #[link_name = "register_statusline"]
    fn host_register_statusline() -> i32;
    #[link_name = "mark_statusline_dirty"]
    fn host_mark_statusline_dirty() -> i32;
    #[link_name = "register_cmdline"]
    fn host_register_cmdline() -> i32;
    #[link_name = "set_picker_appearance"]
    fn host_set_picker_appearance(ptr: i32, len: i32) -> i32;
    #[link_name = "set_theme"]
    fn host_set_theme(ptr: i32, len: i32) -> i32;
    #[link_name = "set_base_theme"]
    fn host_set_base_theme(ptr: i32, len: i32) -> i32;
    #[link_name = "split_pane"]
    fn host_split_pane(vertical: u32) -> i32;
    #[link_name = "close_pane"]
    fn host_close_pane() -> i32;
    #[link_name = "focus_pane"]
    fn host_focus_pane(dir_ptr: i32, dir_len: i32) -> i32;
    #[link_name = "create_scratch"]
    fn host_create_scratch(name_ptr: i32, name_len: i32, text_ptr: i32, text_len: i32) -> i64;
    #[link_name = "set_scratch_text"]
    fn host_set_scratch_text(doc_id: i64, text_ptr: i32, text_len: i32) -> i32;
    #[link_name = "open_panel"]
    fn host_open_panel(spec_ptr: i32, spec_len: i32) -> i64;
    #[link_name = "close_panel"]
    fn host_close_panel(panel_id: i64) -> i32;
    #[link_name = "open_picker"]
    fn host_open_picker(kind_ptr: i32, kind_len: i32) -> i32;
    #[link_name = "open_custom_picker"]
    fn host_open_custom_picker(
        title_ptr: i32,
        title_len: i32,
        items_ptr: i32,
        items_len: i32,
    ) -> i32;
    #[link_name = "compile_run"]
    fn host_compile_run(cmd_ptr: i32, cmd_len: i32) -> i32;
    #[link_name = "quickfix_next"]
    fn host_quickfix_next() -> i32;
    #[link_name = "quickfix_prev"]
    fn host_quickfix_prev() -> i32;
    #[link_name = "set_option"]
    fn host_set_option(name_ptr: i32, name_len: i32, val_ptr: i32, val_len: i32) -> i32;
    #[link_name = "set_option_default"]
    fn host_set_option_default(name_ptr: i32, name_len: i32, val_ptr: i32, val_len: i32) -> i32;
    #[link_name = "set_message"]
    fn host_set_message(msg_ptr: i32, msg_len: i32) -> i32;
    #[link_name = "notify"]
    fn host_notify(lvl_ptr: i32, lvl_len: i32, msg_ptr: i32, msg_len: i32) -> i32;
    #[link_name = "get_buffer_info"]
    fn host_get_buffer_info(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "buffer_text"]
    fn host_buffer_text(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "buffer_slice"]
    fn host_buffer_slice(start: i32, end: i32, out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "buffer_line"]
    fn host_buffer_line(line_idx: i32, out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "buffer_replace"]
    fn host_buffer_replace(start: i32, end: i32, text_ptr: i32, text_len: i32) -> i32;
    #[link_name = "buffer_insert_at_cursor"]
    fn host_buffer_insert_at_cursor(text_ptr: i32, text_len: i32) -> i32;
    #[link_name = "buffer_undo"]
    fn host_buffer_undo() -> i32;
    #[link_name = "buffer_redo"]
    fn host_buffer_redo() -> i32;
    #[link_name = "selection_get"]
    fn host_selection_get(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "selection_set"]
    fn host_selection_set(anchor: i32, head: i32) -> i32;
    #[link_name = "list_buffers"]
    fn host_list_buffers(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "open_file"]
    fn host_open_file(path_ptr: i32, path_len: i32) -> i32;
    #[link_name = "switch_buffer"]
    fn host_switch_buffer(doc_id: i64) -> i32;
    #[link_name = "list_views"]
    fn host_list_views(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "focus_view"]
    fn host_focus_view(view_id: i64) -> i32;
    #[link_name = "set_local_keymap"]
    fn host_set_local_keymap(
        target_kind: i32,
        mode_ptr: i32,
        mode_len: i32,
        pairs_ptr: i32,
        pairs_len: i32,
    ) -> i32;
    #[link_name = "set_buffer_var"]
    fn host_set_buffer_var(key_ptr: i32, key_len: i32, val_ptr: i32, val_len: i32) -> i32;
    #[link_name = "get_buffer_var"]
    fn host_get_buffer_var(key_ptr: i32, key_len: i32, out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "overlay_add"]
    fn host_overlay_add(
        ns_ptr: i32,
        ns_len: i32,
        start: i32,
        end: i32,
        scope_ptr: i32,
        scope_len: i32,
    ) -> i32;
    #[link_name = "overlay_clear"]
    fn host_overlay_clear(ns_ptr: i32, ns_len: i32) -> i32;
    #[link_name = "ask_input"]
    fn host_ask_input(label_ptr: i32, label_len: i32, init_ptr: i32, init_len: i32) -> i32;
    #[link_name = "ask_confirm"]
    fn host_ask_confirm(text_ptr: i32, text_len: i32) -> i32;
    #[link_name = "add_timer"]
    fn host_add_timer(delay_ms: i64, repeat: i32) -> i64;
    #[link_name = "cancel_timer"]
    fn host_cancel_timer(timer_id: i64) -> i32;
    #[link_name = "get_register"]
    fn host_get_register(reg_char: i32, out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "set_register"]
    fn host_set_register(reg_char: i32, text_ptr: i32, text_len: i32) -> i32;
    #[link_name = "get_option"]
    fn host_get_option(name_ptr: i32, name_len: i32, out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "set_buffer_option"]
    fn host_set_buffer_option(name_ptr: i32, name_len: i32, val_ptr: i32, val_len: i32) -> i32;
    #[link_name = "run_process"]
    fn host_run_process(spec_ptr: i32, spec_len: i32) -> i32;
    #[link_name = "fs_read"]
    fn host_fs_read(path_ptr: i32, path_len: i32) -> i32;
    #[link_name = "fs_write"]
    fn host_fs_write(path_ptr: i32, path_len: i32, data_ptr: i32, data_len: i32) -> i32;
    #[link_name = "fs_list"]
    fn host_fs_list(path_ptr: i32, path_len: i32) -> i32;
    #[link_name = "open_terminal"]
    fn host_open_terminal(spec_ptr: i32, spec_len: i32) -> i64;
    #[link_name = "terminal_send"]
    fn host_terminal_send(doc_id: i64, ptr: i32, len: i32) -> i32;
    #[link_name = "decorate_lines"]
    fn host_decorate_lines(ns_ptr: i32, ns_len: i32, items_ptr: i32, items_len: i32) -> i32;
    #[link_name = "set_buffer_language"]
    fn host_set_buffer_language(lang_ptr: i32, lang_len: i32) -> i32;
    #[link_name = "get_working_dir"]
    fn host_get_working_dir(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "buffer_line_count"]
    fn host_buffer_line_count() -> i32;
    #[link_name = "set_global_var"]
    fn host_set_global_var(key_ptr: i32, key_len: i32, val_ptr: i32, val_len: i32) -> i32;
    #[link_name = "get_global_var"]
    fn host_get_global_var(key_ptr: i32, key_len: i32, out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "doc_text"]
    fn host_doc_text(doc_id: i64, out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "claim_saves"]
    fn host_claim_saves(doc_id: i64) -> i64;
    #[link_name = "release_saves"]
    fn host_release_saves(doc_id: i64) -> i32;
    #[link_name = "read_key"]
    fn host_read_key(ptr: i32, len: i32) -> i32;
    #[link_name = "read_line"]
    fn host_read_line(
        label_ptr: i32,
        label_len: i32,
        init_ptr: i32,
        init_len: i32,
        ptr: i32,
        len: i32,
    ) -> i32;
    #[link_name = "stop_replay"]
    fn host_stop_replay();
    #[link_name = "change_origin_set"]
    fn host_change_origin_set(ptr: i32, len: i32) -> i32;
    #[link_name = "redo_origin"]
    fn host_redo_origin() -> i32;
    #[link_name = "track_ranges"]
    fn host_track_ranges(ptr: i32, len: i32) -> i32;
    #[link_name = "tracked_range"]
    fn host_tracked_range(i: i32, out: i32) -> i32;
    #[link_name = "buffer_id"]
    fn host_buffer_id() -> i64;
    #[link_name = "indent_unit"]
    fn host_indent_unit(out: i32, cap: i32) -> i32;
    #[link_name = "command_count"]
    fn host_command_count() -> i32;
    #[link_name = "command_register"]
    fn host_command_register() -> i32;
    #[link_name = "register_pieces"]
    fn host_register_pieces(name: i32, out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "set_register_pieces"]
    fn host_set_register_pieces(name: i32, ptr: i32, len: i32) -> i32;
    #[link_name = "yank_flash"]
    fn host_yank_flash(ptr: i32, len: i32) -> i32;
    #[link_name = "run_command_with"]
    fn host_run_command_with(
        name_ptr: i32,
        name_len: i32,
        arg_ptr: i32,
        arg_len: i32,
        count: i32,
        register: i32,
        after: i32,
    ) -> i32;
    #[link_name = "selections_get"]
    fn host_selections_get(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "selections_set"]
    fn host_selections_set(ptr: i32, len: i32) -> i32;
    #[link_name = "buffer_edit"]
    fn host_buffer_edit(ptr: i32, len: i32) -> i32;
    #[link_name = "line_info"]
    fn host_line_info(by_offset: i32, at: i32, out: i32) -> i32;
    #[link_name = "buffer_search"]
    fn host_buffer_search(
        ptr: i32,
        len: i32,
        start: i32,
        end: i32,
        limit: i32,
        out_ptr: i32,
        out_cap: i32,
    ) -> i32;
    #[link_name = "set_search"]
    fn host_set_search(ptr: i32, len: i32, regex_ptr: i32, regex_len: i32) -> i32;
    #[link_name = "last_find"]
    fn host_last_find() -> i64;
    #[link_name = "mark_set"]
    fn host_mark_set(ptr: i32, len: i32, local: i32, offset: i32) -> i32;
    #[link_name = "mark_del"]
    fn host_mark_del(ptr: i32, len: i32, local: i32) -> i32;
    #[link_name = "marks_get"]
    fn host_marks_get(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "whole_keys"]
    fn host_whole_keys() -> i32;
    #[link_name = "register_command_line"]
    fn host_register_command_line() -> i32;
    #[link_name = "register_search_syntax"]
    fn host_register_search_syntax() -> i32;
}

/// Standard guest memory allocator exported for the Flash host.
#[unsafe(no_mangle)]
pub extern "C" fn flash_alloc(len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let mut buf = Vec::<u8>::with_capacity(len as usize);
    let ptr = buf.as_mut_ptr();
    core::mem::forget(buf);
    ptr as i32
}

/// Standard guest memory deallocator exported for the Flash host.
#[unsafe(no_mangle)]
pub extern "C" fn flash_dealloc(ptr: i32, len: i32) {
    if ptr != 0 && len > 0 {
        // SAFETY: the host passes back a pointer from `flash_alloc` (or a
        // returned boxed slice) with the capacity it was allocated with.
        unsafe {
            let _ = Vec::from_raw_parts(ptr as *mut u8, 0, len as usize);
        }
    }
}

/// Reads a UTF-8 slice from a host-passed `(ptr, len)` pair.
pub fn read_slice<'a>(ptr: i32, len: i32) -> &'a str {
    if ptr == 0 || len <= 0 {
        return "";
    }
    // SAFETY: the host wrote `len` bytes at `ptr`, in this guest's memory, and
    // frees them only after the export it called with them returns.
    unsafe {
        let bytes = core::slice::from_raw_parts(ptr as *const u8, len as usize);
        core::str::from_utf8(bytes).unwrap_or("")
    }
}

/// Packs a serialized JSON return buffer into `i64` (`(ptr << 32) | len`).
///
/// The host frees it with `flash_dealloc(ptr, len)`, which must see the
/// allocation's exact size: the buffer is shrunk to `len` bytes first.
pub fn return_json<T: Serialize>(value: &T) -> i64 {
    let Ok(bytes) = serde_json::to_vec(value) else {
        return 0;
    };
    let bytes = bytes.into_boxed_slice();
    let len = bytes.len() as u64;
    let ptr = Box::into_raw(bytes) as *mut u8 as u32 as u64;
    ((ptr << 32) | len) as i64
}

pub fn register_mode(name: &str, flags: u32, cursor: u32) -> bool {
    unsafe { host_register_mode(name.as_ptr() as i32, name.len() as i32, flags, cursor) == 0 }
}

pub fn set_mode(name: &str) -> bool {
    unsafe { host_set_mode(name.as_ptr() as i32, name.len() as i32) == 0 }
}

pub fn get_mode() -> String {
    read_host_buf(64, |ptr, cap| unsafe { host_get_mode(ptr as i32, cap) }).unwrap_or_default()
}

pub fn bind_key(mode: &str, seq: &str, cmd: &str) -> bool {
    unsafe {
        host_bind_key(
            mode.as_ptr() as i32,
            mode.len() as i32,
            seq.as_ptr() as i32,
            seq.len() as i32,
            cmd.as_ptr() as i32,
            cmd.len() as i32,
        ) == 0
    }
}

pub fn unbind_key(mode: &str, seq: &str) -> bool {
    unsafe {
        host_unbind_key(
            mode.as_ptr() as i32,
            mode.len() as i32,
            seq.as_ptr() as i32,
            seq.len() as i32,
        ) == 0
    }
}

pub fn flush_keys() -> bool {
    unsafe { host_flush_keys() == 0 }
}

pub fn register_command(name: &str, doc: &str, cb_id: u32) -> bool {
    unsafe {
        host_register_command(
            name.as_ptr() as i32,
            name.len() as i32,
            doc.as_ptr() as i32,
            doc.len() as i32,
            cb_id,
        ) == 0
    }
}

pub fn override_command(name: &str, doc: &str, cb_id: u32) -> bool {
    unsafe {
        host_override_command(
            name.as_ptr() as i32,
            name.len() as i32,
            doc.as_ptr() as i32,
            doc.len() as i32,
            cb_id,
        ) == 0
    }
}

pub fn run_command(name: &str, arg: &str) -> bool {
    unsafe {
        host_run_command(
            name.as_ptr() as i32,
            name.len() as i32,
            arg.as_ptr() as i32,
            arg.len() as i32,
        ) == 0
    }
}

pub fn on_event(kind: &str, cb_id: u32) -> bool {
    unsafe { host_on_event(kind.as_ptr() as i32, kind.len() as i32, cb_id) == 0 }
}

pub fn register_statusline() -> bool {
    unsafe { host_register_statusline() == 0 }
}

pub fn mark_statusline_dirty() {
    unsafe {
        let _ = host_mark_statusline_dirty();
    }
}

pub fn register_cmdline() -> bool {
    unsafe { host_register_cmdline() == 0 }
}

/// Sets the pickers' look (`None`: back to Flash's default box). Plain
/// data: drawing and paging a picker never call the plugin.
pub fn set_picker_appearance(look: Option<&PickerAppearance>) -> bool {
    let json = match look {
        Some(look) => serde_json::to_string(look).unwrap_or_default(),
        None => String::new(),
    };
    unsafe { host_set_picker_appearance(json.as_ptr() as i32, json.len() as i32) == 0 }
}

/// Sets this plugin's theme layer from a JSON object of scope ->
/// `"bold italic"` or `{"fg": .., "bg": .., "modifiers": [..]}` (colors as
/// `[theme]` takes them: `"#rrggbb"`, 0-255, ANSI names). `"{}"` clears it.
/// The user's `[theme]` still wins. The scopes set, or `None` if refused
/// (bad JSON, an unknown `ui.*` scope).
pub fn set_theme_json(json: &str) -> Option<usize> {
    let n = unsafe { host_set_theme(json.as_ptr() as i32, json.len() as i32) };
    (n >= 0).then_some(n as usize)
}

/// Sets this plugin's base theme layer, as [`set_theme_json`] takes it,
/// but over Flash's default colors and under the `theme` preset: a look
/// plugin's colors, which `:theme <preset>` and the user's `[theme]`
/// still replace. `"{}"` clears it.
pub fn set_base_theme_json(json: &str) -> Option<usize> {
    let n = unsafe { host_set_base_theme(json.as_ptr() as i32, json.len() as i32) };
    (n >= 0).then_some(n as usize)
}

pub fn split_pane(vertical: bool) -> bool {
    unsafe { host_split_pane(u32::from(vertical)) == 0 }
}

pub fn close_pane() -> bool {
    unsafe { host_close_pane() == 0 }
}

pub fn focus_pane(dir: &str) -> bool {
    unsafe { host_focus_pane(dir.as_ptr() as i32, dir.len() as i32) == 0 }
}

pub fn create_scratch(name: &str, text: &str) -> u64 {
    unsafe {
        host_create_scratch(
            name.as_ptr() as i32,
            name.len() as i32,
            text.as_ptr() as i32,
            text.len() as i32,
        ) as u64
    }
}

pub fn set_scratch_text(doc_id: u64, text: &str) -> bool {
    unsafe { host_set_scratch_text(doc_id as i64, text.as_ptr() as i32, text.len() as i32) == 0 }
}

pub fn open_panel(spec: &PanelSpec) -> u64 {
    let Ok(json) = serde_json::to_string(spec) else {
        return 0;
    };
    unsafe { host_open_panel(json.as_ptr() as i32, json.len() as i32) as u64 }
}

pub fn close_panel(panel_id: u64) -> bool {
    unsafe { host_close_panel(panel_id as i64) == 0 }
}

pub fn open_picker(kind: &str) -> bool {
    unsafe { host_open_picker(kind.as_ptr() as i32, kind.len() as i32) == 0 }
}

pub fn open_custom_picker(title: &str, items: &[PickItem]) -> bool {
    open_custom_picker_ticket(title, items) >= 0
}

/// Opens a custom fuzzy picker and returns its positive ticket ID (delivered to `flash_on_pick`),
/// or `-1` on failure.
pub fn open_custom_picker_ticket(title: &str, items: &[PickItem]) -> i32 {
    let Ok(json) = serde_json::to_string(items) else {
        return -1;
    };
    unsafe {
        host_open_custom_picker(
            title.as_ptr() as i32,
            title.len() as i32,
            json.as_ptr() as i32,
            json.len() as i32,
        )
    }
}

pub fn compile_run(cmd: &str) -> bool {
    unsafe { host_compile_run(cmd.as_ptr() as i32, cmd.len() as i32) == 0 }
}

pub fn quickfix_next() -> bool {
    unsafe { host_quickfix_next() == 0 }
}

pub fn quickfix_prev() -> bool {
    unsafe { host_quickfix_prev() == 0 }
}

pub fn set_option(name: &str, val: &str) -> bool {
    unsafe {
        host_set_option(
            name.as_ptr() as i32,
            name.len() as i32,
            val.as_ptr() as i32,
            val.len() as i32,
        ) == 0
    }
}

/// Makes `val` this plugin's default for option `name` (a look plugin
/// turning `echo-area` on): the user's config and `:set` still win, and
/// the option's own default is back when the plugin unloads.
pub fn set_option_default(name: &str, val: &str) -> bool {
    unsafe {
        host_set_option_default(
            name.as_ptr() as i32,
            name.len() as i32,
            val.as_ptr() as i32,
            val.len() as i32,
        ) == 0
    }
}

pub fn set_message(msg: &str) -> bool {
    unsafe { host_set_message(msg.as_ptr() as i32, msg.len() as i32) == 0 }
}

pub fn notify(level: &str, msg: &str) -> bool {
    unsafe {
        host_notify(
            level.as_ptr() as i32,
            level.len() as i32,
            msg.as_ptr() as i32,
            msg.len() as i32,
        ) == 0
    }
}

/// Returns JSON for the focused buffer (`path`, `name`, `lines`, `bytes`,
/// `modified`, `mode`); `"{}"` when there is none. Long paths are read in
/// full (the buffer grows to fit).
pub fn get_buffer_info() -> String {
    read_host_buf(4096, |ptr, cap| unsafe {
        host_get_buffer_info(ptr as i32, cap)
    })
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| "{}".to_owned())
}

/// Shared UI & panel types matching `flash-core`'s JSON schema.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ColorSpec {
    Reset,
    Indexed { index: u8 },
    Rgb { r: u8, g: u8, b: u8 },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StatusSpan {
    pub text: String,
    #[serde(default)]
    pub fg: Option<ColorSpec>,
    #[serde(default)]
    pub bg: Option<ColorSpec>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub dim: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default)]
    pub reverse: bool,
}

impl StatusSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    pub fn styled(
        text: impl Into<String>,
        fg: Option<ColorSpec>,
        bg: Option<ColorSpec>,
        bold: bool,
    ) -> Self {
        Self {
            text: text.into(),
            fg,
            bg,
            bold,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StatuslineLayout {
    #[serde(default)]
    pub left: Vec<StatusSpan>,
    #[serde(default)]
    pub center: Vec<StatusSpan>,
    #[serde(default)]
    pub right: Vec<StatusSpan>,
    #[serde(default)]
    pub bar_fg: Option<ColorSpec>,
    #[serde(default)]
    pub bar_bg: Option<ColorSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatuslineContext {
    pub mode: String,
    pub pending: String,
    pub recording: Option<String>,
    pub count: Option<usize>,
    pub document: String,
    pub modified: bool,
    pub line: usize,
    pub column: usize,
    pub cursors: usize,
    pub latency_us: Option<u64>,
    pub errors: usize,
    pub warnings: usize,
    pub message: String,
    pub language: Option<String>,
    pub segments: Vec<String>,
    pub width: usize,
    /// The editor-global plugin variables ([`set_global_var`]), by key.
    /// Read them here: the editor is not reachable while rendering, so
    /// [`get_global_var`] finds nothing in a render callback.
    #[serde(default)]
    pub vars: std::collections::BTreeMap<String, String>,
}

/// What a cmdline provider may change on the command line's look (the
/// prompt on the bottom row, suggestions in a menu above it, or as
/// minibuffer rows under it). `None` keeps Flash's default.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CmdlineAppearance {
    /// The menu's border: `"rounded"`, `"single"`, `"double"`, `"heavy"`, `"none"`.
    #[serde(default)]
    pub border: Option<String>,
    /// The prompt's prefix, in place of its label (`:`, `/`, …).
    #[serde(default)]
    pub prefix: Option<String>,
    /// A title in the menu's top border.
    #[serde(default)]
    pub title: Option<String>,
    /// A hint in the menu's bottom border.
    #[serde(default)]
    pub footer: Option<String>,
    /// Dim text after the cursor of an empty command.
    #[serde(default)]
    pub placeholder: Option<String>,
    /// The most menu rows shown.
    #[serde(default)]
    pub max_suggestions: Option<usize>,
    /// The menu border's color.
    #[serde(default)]
    pub accent: Option<ColorSpec>,
    /// `"menu"` (the default: a box above the prompt) or `"minibuffer"`:
    /// the prompt and its suggestions as rows at the bottom of the screen,
    /// the status line right above them.
    #[serde(default)]
    pub layout: Option<String>,
}

/// The pickers' look ([`set_picker_appearance`]). `None` keeps Flash's
/// default: a centred box, `> ` before the query, `▸` on the current row,
/// the count on the right, a preview beside the list.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PickerAppearance {
    /// `"box"` or `"minibuffer"` (the query and its rows at the bottom,
    /// the status line above them, the preview above that).
    #[serde(default)]
    pub layout: Option<String>,
    /// The query's prefix (default `"> "`).
    #[serde(default)]
    pub prompt: Option<String>,
    /// Prefixes by picker title (`"Files"`, `"Buffers"`, …), before `prompt`.
    #[serde(default)]
    pub prompts: std::collections::BTreeMap<String, String>,
    /// Before the current row (default `"▸"`); `""`: the highlight alone.
    #[serde(default)]
    pub marker: Option<String>,
    /// `matched/total`: `"right"` (default), `"left"` (before the prompt), `"none"`.
    #[serde(default)]
    pub count: Option<String>,
    /// A minibuffer's most rows (default 10).
    #[serde(default)]
    pub rows: Option<u16>,
    /// `"auto"` (default) or `"none"`.
    #[serde(default)]
    pub preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelSpec {
    pub kind: String,
    pub size: u16,
    pub percent: bool,
    pub collapse_below: u16,
    pub title: String,
    pub header: String,
    pub footer: String,
    pub panes: Vec<PaneSpec>,
    /// Which pane takes focus: `None` focuses the first pane (the ABI v1
    /// behaviour), `Some(None)` keeps focus where it is, `Some(Some(i))`
    /// focuses pane `i`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<Option<usize>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaneSpec {
    pub doc_id: u64,
    pub width: Option<u16>,
    pub width_percent: bool,
    pub primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickItem {
    pub text: String,
    pub detail: String,
    pub preview: Option<String>,
    pub language: Option<String>,
}

// ---------------------------------------------------------------------------
// Deep Extensibility API (Flash WASM ABI v2)
// ---------------------------------------------------------------------------

/// Calls a host reader with a `cap`-byte buffer. The host answers
/// `-(needed)` when the value is larger than the buffer, so one retry at
/// that size reads values of any length (`-1` alone is an error; every
/// `cap` here is at least 64 bytes, so the two never collide).
fn read_host_buf(cap: usize, mut f: impl FnMut(*mut u8, i32) -> i32) -> Option<String> {
    let mut buf = vec![0u8; cap];
    let mut n = f(buf.as_mut_ptr(), cap as i32);
    if n < 0 {
        let needed = n.unsigned_abs() as usize;
        if needed <= cap {
            return None;
        }
        buf = vec![0u8; needed];
        n = f(buf.as_mut_ptr(), needed as i32);
        if n < 0 {
            return None;
        }
    }
    buf.truncate(n as usize);
    String::from_utf8(buf).ok()
}

/// What `f` writes, as [`read_host_buf`] without the text check.
fn read_host_bytes(cap: usize, mut f: impl FnMut(*mut u8, i32) -> i32) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; cap];
    let mut n = f(buf.as_mut_ptr(), cap as i32);
    if n < 0 {
        let needed = n.unsigned_abs() as usize;
        if needed <= cap {
            return None;
        }
        buf = vec![0u8; needed];
        n = f(buf.as_mut_ptr(), needed as i32);
        if n < 0 {
            return None;
        }
    }
    buf.truncate(n as usize);
    Some(buf)
}

/// A missing number among the words passed to and from the host.
const NONE: u32 = u32::MAX;

/// The little-endian words of `bytes`.
fn words(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&w| u32::from_le_bytes(w) as usize)
}

/// The bytes of `words`, as the host reads them.
fn word_bytes(words: &[u32]) -> &[u8] {
    // SAFETY: a `u32` has no padding, wasm32 is little-endian, and bytes
    // need no alignment.
    unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), words.len() * 4) }
}

/// Reads the full UTF-8 text of the active buffer with dynamic sizing.
pub fn buffer_text() -> String {
    let needed = unsafe { host_buffer_text(0, 0) };
    if needed <= 0 {
        return String::new();
    }
    read_host_buf(needed as usize, |ptr, cap| unsafe {
        host_buffer_text(ptr as i32, cap)
    })
    .unwrap_or_default()
}

/// Reads a byte slice `[start, end)` from the active buffer.
pub fn buffer_slice(start: usize, end: usize) -> Option<String> {
    let cap = (end.saturating_sub(start)).max(64);
    read_host_buf(cap, |ptr, c| unsafe {
        host_buffer_slice(start as i32, end as i32, ptr as i32, c)
    })
}

/// Reads a single 0-based line from the active buffer.
pub fn buffer_line(line_idx: usize) -> Option<String> {
    read_host_buf(64 * 1024, |ptr, cap| unsafe {
        host_buffer_line(line_idx as i32, ptr as i32, cap)
    })
}

/// Atomically replaces `[start, end)` bytes in the active buffer with `text`.
/// Use `start == end` to insert, or `text == ""` to delete a region.
pub fn buffer_replace(start: usize, end: usize, text: &str) -> bool {
    unsafe {
        host_buffer_replace(
            start as i32,
            end as i32,
            text.as_ptr() as i32,
            text.len() as i32,
        ) == 0
    }
}

/// Inserts `text` at the primary cursor and advances point.
pub fn buffer_insert_at_cursor(text: &str) -> bool {
    unsafe { host_buffer_insert_at_cursor(text.as_ptr() as i32, text.len() as i32) == 0 }
}

/// Undoes the last edit in the active view.
pub fn buffer_undo() -> bool {
    unsafe { host_buffer_undo() == 0 }
}

/// Redoes the last undone edit in the active view.
pub fn buffer_redo() -> bool {
    unsafe { host_buffer_redo() == 0 }
}

/// Returns JSON for the primary selection (`anchor`, `head`, `start`, `end`, `line`, `col`, `bytes`, `lines`).
pub fn selection_get_json() -> String {
    read_host_buf(1024, |ptr, cap| unsafe {
        host_selection_get(ptr as i32, cap)
    })
    .unwrap_or_else(|| "{}".to_owned())
}

/// Sets the primary selection's `(anchor, head)` byte offsets (point & mark).
pub fn selection_set(anchor: usize, head: usize) -> bool {
    unsafe { host_selection_set(anchor as i32, head as i32) == 0 }
}

/// Returns JSON array of all open buffers (`doc_id`, `path`, `name`, `modified`, `lines`, `bytes`, `active`).
pub fn list_buffers_json() -> String {
    read_host_buf(64 * 1024, |ptr, cap| unsafe {
        host_list_buffers(ptr as i32, cap)
    })
    .unwrap_or_else(|| "[]".to_owned())
}

/// Opens a file path in the active pane.
pub fn open_file(path: &str) -> bool {
    unsafe { host_open_file(path.as_ptr() as i32, path.len() as i32) == 0 }
}

/// Switches focus to the given `doc_id`.
pub fn switch_buffer(doc_id: u64) -> bool {
    unsafe { host_switch_buffer(doc_id as i64) == 0 }
}

/// Returns JSON array of all open views/panes (`view_id`, `doc_id`, `mode`, `active`).
pub fn list_views_json() -> String {
    read_host_buf(16 * 1024, |ptr, cap| unsafe {
        host_list_views(ptr as i32, cap)
    })
    .unwrap_or_else(|| "[]".to_owned())
}

/// Focuses the given `view_id` pane (Flash `select-window`).
pub fn focus_view(view_id: u64) -> bool {
    unsafe { host_focus_view(view_id as i64) == 0 }
}

/// Sets a buffer-local (`pane_local = false`) or pane-local (`pane_local = true`) keymap
/// for `mode` using a JSON array of `[keys, command]` pairs (pass `"[]"` to clear).
pub fn set_local_keymap_json(pane_local: bool, mode: &str, pairs_json: &str) -> bool {
    let target_kind = if pane_local { 1 } else { 0 };
    unsafe {
        host_set_local_keymap(
            target_kind,
            mode.as_ptr() as i32,
            mode.len() as i32,
            pairs_json.as_ptr() as i32,
            pairs_json.len() as i32,
        ) == 0
    }
}

/// Stores a string variable owned by this plugin in the focused pane (view).
/// Despite the ABI name it is per pane: a second pane on the same buffer
/// has its own value, so pair it with pane-local keymaps
/// (`set_local_keymap_json(true, ..)`).
pub fn set_buffer_var(key: &str, val: &str) -> bool {
    unsafe {
        host_set_buffer_var(
            key.as_ptr() as i32,
            key.len() as i32,
            val.as_ptr() as i32,
            val.len() as i32,
        ) == 0
    }
}

/// Reads this plugin's variable `key` in the focused pane (see [`set_buffer_var`]).
pub fn get_buffer_var(key: &str) -> Option<String> {
    read_host_buf(16 * 1024, |ptr, cap| unsafe {
        host_get_buffer_var(key.as_ptr() as i32, key.len() as i32, ptr as i32, cap)
    })
}

/// Adds a styled overlay/marker over `[start, end)` in namespace `ns` using theme `scope`.
pub fn overlay_add(ns: &str, start: usize, end: usize, scope: &str) -> bool {
    unsafe {
        host_overlay_add(
            ns.as_ptr() as i32,
            ns.len() as i32,
            start as i32,
            end as i32,
            scope.as_ptr() as i32,
            scope.len() as i32,
        ) == 0
    }
}

/// Clears all overlays in namespace `ns` for the active buffer.
pub fn overlay_clear(ns: &str) -> i32 {
    unsafe { host_overlay_clear(ns.as_ptr() as i32, ns.len() as i32) }
}

/// Prompts the user in the minibuffer for text input.
/// Returns a positive ticket ID; the result is delivered to `flash_on_input`.
pub fn ask_input(label: &str, initial: &str) -> i32 {
    unsafe {
        host_ask_input(
            label.as_ptr() as i32,
            label.len() as i32,
            initial.as_ptr() as i32,
            initial.len() as i32,
        )
    }
}

/// Prompts the user for y/n confirmation (Flash `yes-or-no-p`).
/// Returns a positive ticket ID; the result is delivered to `flash_on_confirm`.
pub fn ask_confirm(text: &str) -> i32 {
    unsafe { host_ask_confirm(text.as_ptr() as i32, text.len() as i32) }
}

/// Schedules a one-shot or repeating timer in milliseconds.
/// Returns a positive timer ID; ticks are delivered to `flash_on_timer`.
pub fn add_timer(delay_ms: u64, repeat: bool) -> i64 {
    unsafe { host_add_timer(delay_ms as i64, if repeat { 1 } else { 0 }) }
}

/// Cancels a previously scheduled timer.
pub fn cancel_timer(timer_id: u64) -> bool {
    unsafe { host_cancel_timer(timer_id as i64) == 0 }
}

/// Reads a register (e.g. `'"'`, `'a'`, `'+'`).
pub fn get_register(reg: char) -> Option<String> {
    read_host_buf(64 * 1024, |ptr, cap| unsafe {
        host_get_register(reg as u32 as i32, ptr as i32, cap)
    })
}

/// Writes a string to a register (e.g. `'"'`, `'a'`).
pub fn set_register(reg: char, text: &str) -> bool {
    unsafe { host_set_register(reg as u32 as i32, text.as_ptr() as i32, text.len() as i32) == 0 }
}

/// Reads the current value of an editor option.
pub fn get_option(name: &str) -> Option<String> {
    read_host_buf(4096, |ptr, cap| unsafe {
        host_get_option(name.as_ptr() as i32, name.len() as i32, ptr as i32, cap)
    })
}

/// Sets a buffer-local editor option on the active document.
pub fn set_buffer_option(name: &str, val: &str) -> bool {
    unsafe {
        host_set_buffer_option(
            name.as_ptr() as i32,
            name.len() as i32,
            val.as_ptr() as i32,
            val.len() as i32,
        ) == 0
    }
}

/// Specification for [`run_process`]: executes a program off the UI thread.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunProcessSpec {
    pub cmd: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// Output delivered to `flash_on_run` as JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunProcessOutput {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub truncated: bool,
    pub ms: u64,
    pub error: Option<String>,
}

/// Directory entry returned by [`fs_list`] inside [`FsOutput`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub size: u64,
}

/// Result delivered to `flash_on_fs` as JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsOutput {
    pub kind: String,
    pub text: Option<String>,
    pub entries: Vec<FsEntry>,
    pub error: Option<String>,
}

/// Specification for [`open_terminal`]: opens an interactive PTY pane.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalSpec {
    pub title: String,
    pub cmd: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// `"auto"`, `"here"`, `"vsplit"`, or `"hsplit"`.
    #[serde(default)]
    pub show_at: String,
    /// If true, focus the terminal and enter terminal mode immediately.
    #[serde(default)]
    pub enter: bool,
}

/// Per-line decoration for [`decorate_lines`]: gutter sign, line background
/// tint, and end-of-line virtual text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineDecorSpec {
    pub line: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<(String, String)>,
}

/// Runs an external program asynchronously off the UI thread.
/// Returns a positive ticket ID; the result arrives via `flash_on_run`.
pub fn run_process(spec: &RunProcessSpec) -> i32 {
    let Ok(json) = serde_json::to_vec(spec) else {
        return -1;
    };
    unsafe { host_run_process(json.as_ptr() as i32, json.len() as i32) }
}

/// Reads a UTF-8 file asynchronously. Result arrives via `flash_on_fs`.
pub fn fs_read(path: &str) -> i32 {
    unsafe { host_fs_read(path.as_ptr() as i32, path.len() as i32) }
}

/// Writes UTF-8 content to a file asynchronously. Result arrives via `flash_on_fs`.
pub fn fs_write(path: &str, data: &str) -> i32 {
    unsafe {
        host_fs_write(
            path.as_ptr() as i32,
            path.len() as i32,
            data.as_ptr() as i32,
            data.len() as i32,
        )
    }
}

/// Lists directory entries asynchronously. Result arrives via `flash_on_fs`.
pub fn fs_list(path: &str) -> i32 {
    unsafe { host_fs_list(path.as_ptr() as i32, path.len() as i32) }
}

/// Opens a live interactive PTY terminal pane running `spec.cmd`.
/// Returns the terminal buffer's document ID, or `-1` on error.
pub fn open_terminal(spec: &TerminalSpec) -> i64 {
    let Ok(json) = serde_json::to_vec(spec) else {
        return -1;
    };
    unsafe { host_open_terminal(json.as_ptr() as i32, json.len() as i32) }
}

/// Sends raw text/bytes to a running terminal buffer.
pub fn terminal_send(doc_id: i64, text: &str) -> bool {
    unsafe { host_terminal_send(doc_id, text.as_ptr() as i32, text.len() as i32) == 0 }
}

/// Applies gutter signs, line background scopes, and end-of-line virtual text
/// to lines of the active buffer in namespace `ns`.
pub fn decorate_lines(ns: &str, items: &[LineDecorSpec]) -> bool {
    let Ok(json) = serde_json::to_vec(items) else {
        return false;
    };
    unsafe {
        host_decorate_lines(
            ns.as_ptr() as i32,
            ns.len() as i32,
            json.as_ptr() as i32,
            json.len() as i32,
        ) == 0
    }
}

/// [`decorate_lines`] with the items already as their JSON array (the
/// fields of [`LineDecorSpec`]). For a plugin that decorates many lines:
/// writing the JSON itself saves building and serializing a
/// [`LineDecorSpec`] per line, which in the interpreter costs more than
/// the host's work.
pub fn decorate_lines_json(ns: &str, json: &str) -> bool {
    unsafe {
        host_decorate_lines(
            ns.as_ptr() as i32,
            ns.len() as i32,
            json.as_ptr() as i32,
            json.len() as i32,
        ) == 0
    }
}

/// Sets the Tree-sitter syntax language of the active buffer (empty clears it).
pub fn set_buffer_language(lang: &str) -> bool {
    unsafe { host_set_buffer_language(lang.as_ptr() as i32, lang.len() as i32) == 0 }
}

/// Returns the editor's current working directory.
pub fn get_working_dir() -> String {
    read_host_buf(1024, |ptr, cap| unsafe {
        host_get_working_dir(ptr as i32, cap)
    })
    .unwrap_or_default()
}

/// Returns the number of lines in the active buffer.
pub fn buffer_line_count() -> usize {
    let n = unsafe { host_buffer_line_count() };
    if n < 0 { 0 } else { n as usize }
}

/// Sets or clears a cross-plugin editor-global variable (empty value clears).
pub fn set_global_var(key: &str, val: &str) -> bool {
    unsafe {
        host_set_global_var(
            key.as_ptr() as i32,
            key.len() as i32,
            val.as_ptr() as i32,
            val.len() as i32,
        ) == 0
    }
}

/// Reads a cross-plugin editor-global variable.
pub fn get_global_var(key: &str) -> Option<String> {
    read_host_buf(4096, |ptr, cap| unsafe {
        host_get_global_var(key.as_ptr() as i32, key.len() as i32, ptr as i32, cap)
    })
}

/// Reads the full text of any document/scratch buffer by its `doc_id`.
pub fn doc_text(doc_id: u64) -> Option<String> {
    read_host_buf(64 * 1024, |ptr, cap| unsafe {
        host_doc_text(doc_id as i64, ptr as i32, cap)
    })
}

/// Makes every save of `doc_id` (`0`: the focused buffer) write what the
/// plugin's `flash_on_save(doc_id: i64) -> i64` export returns (a
/// [`return_text`] buffer; `0` fails the save, writing nothing). For a
/// buffer that shows its file in another form. Returns the document's id,
/// or `-1`.
pub fn claim_saves(doc_id: u64) -> i64 {
    unsafe { host_claim_saves(doc_id as i64) }
}

/// Ends this plugin's [`claim_saves`] on `doc_id`.
pub fn release_saves(doc_id: u64) -> bool {
    unsafe { host_release_saves(doc_id as i64) == 0 }
}

/// Hands `text` to the host as a callback's `(ptr << 32) | len` return
/// value; the host frees it.
pub fn return_text(text: String) -> i64 {
    if text.is_empty() {
        return 0;
    }
    // Shrunk to its length, which `flash_dealloc` must see (as
    // [`return_json`]).
    let bytes = text.into_bytes().into_boxed_slice();
    let len = bytes.len() as u64;
    let ptr = Box::into_raw(bytes) as *mut u8 as u32 as u64;
    ((ptr << 32) | len) as i64
}

// ---------------------------------------------------------------------------
// Modal keymaps
// ---------------------------------------------------------------------------

/// One range: anchor, head, and the display column vertical motion keeps.
pub type SelRange = (usize, usize, Option<usize>);

/// Every selection of the focused pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selections {
    pub ranges: Vec<SelRange>,
    pub primary: usize,
}

impl Selections {
    fn pack(&self, out: &mut Vec<u32>) {
        out.extend([self.primary as u32, self.ranges.len() as u32]);
        for &(anchor, head, goal) in &self.ranges {
            out.extend([anchor as u32, head as u32, goal.map_or(NONE, |g| g as u32)]);
        }
    }
}

/// Several edits made as one transaction ([`buffer_edit`]).
#[derive(Debug, Clone, Default)]
pub struct Edits {
    /// `(start, end, text)`, sorted by start, not overlapping.
    pub edits: Vec<(usize, usize, String)>,
    /// What is selected afterwards, in the new text.
    pub selections: Option<Selections>,
    /// Joins the open undo group, as typing does.
    pub group: bool,
}

/// A line's number and byte offsets: its text is `start..end`, the next
/// line starts at `next` (the line break is between).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineInfo {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub next: usize,
}

/// A mark made with [`mark_set`], where it is now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Mark {
    pub name: String,
    pub local: bool,
    pub doc_id: u64,
    pub offset: usize,
}

/// Gives the next key to `command` as its argument (`x`, `space`, `C-a`,
/// `esc`), before any keymap. A change of focus, mode, text or selection
/// meanwhile ends the wait.
pub fn read_key(command: &str) -> bool {
    unsafe { host_read_key(command.as_ptr() as i32, command.len() as i32) == 0 }
}

/// Asks for a line, `label` before it and `initial` typed, and runs
/// `command` with it when it ends; nothing runs if the prompt is left. The
/// command runs within the key that ends the line, so a macro can hold
/// both: [`ask_input`]'s answer comes later.
pub fn read_line(label: &str, initial: &str, command: &str) -> bool {
    unsafe {
        host_read_line(
            label.as_ptr() as i32,
            label.len() as i32,
            initial.as_ptr() as i32,
            initial.len() as i32,
            command.as_ptr() as i32,
            command.len() as i32,
        ) == 0
    }
}

/// Ends the macro replaying, if one is: for a command that could not do
/// its part, as a motion with nowhere to go.
pub fn stop_replay() {
    unsafe { host_stop_replay() }
}

/// The focused buffer's `doc_id`.
pub fn buffer_id() -> Option<u64> {
    u64::try_from(unsafe { host_buffer_id() }).ok()
}

/// One level of the buffer's indentation, as its text shows it.
pub fn indent_unit() -> Option<String> {
    read_host_buf(32, |ptr, cap| unsafe { host_indent_unit(ptr as i32, cap) })
        .filter(|unit| !unit.is_empty())
}

/// The count typed before the running command, if one was.
pub fn command_count() -> Option<usize> {
    usize::try_from(unsafe { host_command_count() })
        .ok()
        .filter(|&n| n > 0)
}

/// The register selected for the running command, if one was.
pub fn command_register() -> Option<char> {
    char::from_u32(unsafe { host_command_register() } as u32).filter(|&c| c != '\0')
}

/// A register's pieces, one per selection they were taken from; `None` if
/// it cannot be read.
pub fn register_pieces(name: char) -> Option<Vec<String>> {
    let bytes = read_host_bytes(4 * 1024, |ptr, cap| unsafe {
        host_register_pieces(name as i32, ptr as i32, cap)
    })?;
    let n = words(&bytes).next()?;
    let mut texts = bytes.get(4 + 4 * n..)?;
    words(&bytes[4..])
        .take(n)
        .map(|len| {
            let (text, rest) = texts.split_at_checked(len)?;
            texts = rest;
            std::str::from_utf8(text).ok().map(str::to_owned)
        })
        .collect()
}

/// Writes a register, a piece per selection.
pub fn set_register_pieces(name: char, pieces: &[String]) -> bool {
    let mut head = vec![pieces.len() as u32];
    head.extend(pieces.iter().map(|p| p.len() as u32));
    let mut bytes = word_bytes(&head).to_vec();
    for p in pieces {
        bytes.extend_from_slice(p.as_bytes());
    }
    unsafe { host_set_register_pieces(name as i32, bytes.as_ptr() as i32, bytes.len() as i32) == 0 }
}

fn pack_ranges(ranges: &[(usize, usize)]) -> Vec<u32> {
    let mut out = vec![ranges.len() as u32];
    out.extend(ranges.iter().flat_map(|&(s, e)| [s as u32, e as u32]));
    out
}

/// Follows `ranges` of the focused buffer through edits, in place of those
/// tracked before: [`tracked_range`] tells where each is. Cheaper than a
/// mark each for a command that visits many lines.
pub fn track_ranges(ranges: &[(usize, usize)]) -> bool {
    let out = pack_ranges(ranges);
    let bytes = word_bytes(&out);
    unsafe { host_track_ranges(bytes.as_ptr() as i32, bytes.len() as i32) == 0 }
}

/// Where the `i`th of the [`track_ranges`] is now; empty once its text was
/// deleted.
pub fn tracked_range(i: usize) -> Option<(usize, usize)> {
    let mut out = [0u32; 2];
    let found = unsafe { host_tracked_range(i as i32, out.as_mut_ptr() as i32) } == 0;
    found.then_some((out[0] as usize, out[1] as usize))
}

/// Briefly highlights `ranges` as text just copied.
pub fn yank_flash(ranges: &[(usize, usize)]) -> bool {
    let out = pack_ranges(ranges);
    let bytes = word_bytes(&out);
    unsafe { host_yank_flash(bytes.as_ptr() as i32, bytes.len() as i32) == 0 }
}

fn run_with(
    name: &str,
    arg: &str,
    count: Option<usize>,
    register: Option<char>,
    after: i32,
) -> bool {
    unsafe {
        host_run_command_with(
            name.as_ptr() as i32,
            name.len() as i32,
            arg.as_ptr() as i32,
            arg.len() as i32,
            count.map_or(0, |n| i32::try_from(n).unwrap_or(i32::MAX)),
            register.map_or(0, |c| c as i32),
            after,
        ) == 0
    }
}

/// [`run_command`] with a count and a register.
pub fn run_command_with(
    name: &str,
    arg: &str,
    count: Option<usize>,
    register: Option<char>,
) -> bool {
    run_with(name, arg, count, register, 0)
}

/// [`run_command_with`] once this callback has returned: the command may
/// then call back into this plugin. `false` if there is no such command.
pub fn run_command_after(
    name: &str,
    arg: &str,
    count: Option<usize>,
    register: Option<char>,
) -> bool {
    run_with(name, arg, count, register, 1)
}

/// Every selection of the focused pane.
pub fn selections() -> Option<Selections> {
    let bytes = read_host_bytes(256, |ptr, cap| unsafe {
        host_selections_get(ptr as i32, cap)
    })?;
    let mut from = words(&bytes);
    let (primary, n) = (from.next()?, from.next()?);
    let mut ranges = Vec::with_capacity(n);
    for _ in 0..n {
        let (anchor, head, goal) = (from.next()?, from.next()?, from.next()?);
        ranges.push((anchor, head, Some(goal).filter(|&g| g != NONE as usize)));
    }
    Some(Selections { ranges, primary })
}

/// Replaces every selection of the focused pane.
pub fn set_selections(selections: &Selections) -> bool {
    let mut out = Vec::with_capacity(2 + 3 * selections.ranges.len());
    selections.pack(&mut out);
    let bytes = word_bytes(&out);
    unsafe { host_selections_set(bytes.as_ptr() as i32, bytes.len() as i32) == 0 }
}

/// Undoing the next change selects `selections` (places in the text now),
/// not what is selected just before it: for a command that moves the cursor
/// before the typing it starts. Until the text or a selection changes.
pub fn set_change_origin(selections: &Selections) -> bool {
    let mut out = Vec::new();
    selections.pack(&mut out);
    let bytes = word_bytes(&out);
    unsafe { host_change_origin_set(bytes.as_ptr() as i32, bytes.len() as i32) == 0 }
}

/// The byte the cursor was at before the change `redo` would make again.
pub fn redo_origin() -> Option<usize> {
    usize::try_from(unsafe { host_redo_origin() }).ok()
}

/// Makes `edits` as one transaction. `false`, with nothing changed, if a
/// range or the selection is not valid.
pub fn buffer_edit(edits: &Edits) -> bool {
    let mut head = vec![u32::from(edits.group), edits.edits.len() as u32];
    for (start, end, text) in &edits.edits {
        head.extend([*start as u32, *end as u32, text.len() as u32]);
    }
    match &edits.selections {
        Some(s) => s.pack(&mut head),
        None => head.extend([0, 0]),
    }
    let texts: usize = edits.edits.iter().map(|e| e.2.len()).sum();
    let mut bytes = Vec::with_capacity(4 * head.len() + texts);
    bytes.extend_from_slice(word_bytes(&head));
    for (_, _, text) in &edits.edits {
        bytes.extend_from_slice(text.as_bytes());
    }
    unsafe { host_buffer_edit(bytes.as_ptr() as i32, bytes.len() as i32) == 0 }
}

fn line_info(by_offset: i32, at: usize) -> Option<LineInfo> {
    let mut out = [0u32; 4];
    let at = i32::try_from(at).ok()?;
    if unsafe { host_line_info(by_offset, at, out.as_mut_ptr() as i32) } != 0 {
        return None;
    }
    let [line, start, end, next] = out.map(|n| n as usize);
    Some(LineInfo {
        line,
        start,
        end,
        next,
    })
}

/// Line number `line` (from 0).
pub fn line_at(line: usize) -> Option<LineInfo> {
    line_info(0, line)
}

/// The line holding byte `offset`.
pub fn line_of(offset: usize) -> Option<LineInfo> {
    line_info(1, offset)
}

/// A match's groups, the whole match first: the bytes each took, or `None`
/// if it took no part.
pub type Groups = Vec<Option<(usize, usize)>>;

/// The matches of the regular expression `pattern` starting in
/// `start..end`, at most `limit`: each its groups' byte ranges, the match
/// itself first. `None`, with the reason as the message, if the pattern
/// does not compile.
pub fn buffer_search(pattern: &str, start: usize, end: usize, limit: usize) -> Option<Vec<Groups>> {
    let clamp = |n: usize| i32::try_from(n).unwrap_or(i32::MAX);
    let bytes = read_host_bytes(1024, |ptr, cap| unsafe {
        host_buffer_search(
            pattern.as_ptr() as i32,
            pattern.len() as i32,
            clamp(start),
            clamp(end),
            clamp(limit),
            ptr as i32,
            cap,
        )
    })?;
    let mut from = words(&bytes);
    let (n, groups) = (from.next()?, from.next()?);
    let mut found = Vec::with_capacity(n);
    for _ in 0..n {
        let mut of = Vec::with_capacity(groups);
        for _ in 0..groups {
            let (start, end) = (from.next()?, from.next()?);
            of.push((start != NONE as usize).then_some((start, end)));
        }
        found.push(of);
    }
    Some(found)
}

/// Puts the mark `name` at `offset` of the focused buffer; it follows
/// edits. A `local` mark is one per buffer.
pub fn mark_set(name: &str, local: bool, offset: usize) -> bool {
    unsafe {
        host_mark_set(
            name.as_ptr() as i32,
            name.len() as i32,
            i32::from(local),
            offset as i32,
        ) == 0
    }
}

/// Removes the mark `name`.
pub fn mark_del(name: &str, local: bool) -> bool {
    unsafe { host_mark_del(name.as_ptr() as i32, name.len() as i32, i32::from(local)) == 0 }
}

/// The focused buffer's marks and the global ones.
pub fn marks() -> Vec<Mark> {
    read_host_buf(4 * 1024, |ptr, cap| unsafe {
        host_marks_get(ptr as i32, cap)
    })
    .and_then(|json| serde_json::from_str(&json).ok())
    .unwrap_or_default()
}

/// Makes the plugin's key layers whole, as a keymap's are: a key of its own
/// hides the longer ones other plugins start with it, and the keys its own
/// sequences start with are only prefixes. So none waits for a key that
/// could still come.
pub fn whole_keys() -> bool {
    unsafe { host_whole_keys() == 0 }
}

/// Reads every `:` line first: export `flash_on_command_line(ptr, len) ->
/// i32`, which answers 0 for a line it leaves to the editor.
pub fn register_command_line() -> bool {
    unsafe { host_register_command_line() == 0 }
}

/// Reads typed search patterns: export `flash_search_pattern(ptr, len) ->
/// i64`, which answers the regular expression to search for
/// ([`return_text`]), or 0 to take the pattern as typed. It must not call
/// the host.
pub fn register_search_syntax() -> bool {
    unsafe { host_register_search_syntax() == 0 }
}

/// Makes `regex` the editor's search pattern, shown and read back (the `/`
/// register) as `typed`. `false` if it does not compile.
pub fn set_search(typed: &str, regex: &str) -> bool {
    unsafe {
        host_set_search(
            typed.as_ptr() as i32,
            typed.len() as i32,
            regex.as_ptr() as i32,
            regex.len() as i32,
        ) == 0
    }
}

/// The editor's last find-a-character motion: the character, whether it
/// stopped before it, and whether it went backward.
pub fn last_find() -> Option<(char, bool, bool)> {
    let packed = unsafe { host_last_find() };
    if packed < 0 {
        return None;
    }
    Some((
        char::from_u32(packed as u32)?,
        packed & (1 << 32) != 0,
        packed & (1 << 33) != 0,
    ))
}
