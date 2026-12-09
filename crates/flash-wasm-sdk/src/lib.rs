//! Ergonomic Rust SDK for writing Flash WebAssembly plugins.
//!
//! Compile any crate depending on `flash-wasm-sdk` with:
//! `cargo build --target wasm32-unknown-unknown --release`
//!
//! The resulting `.wasm` file can be loaded directly by Flash.

use serde::{Deserialize, Serialize};

pub mod service;
pub mod ui;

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
    #[link_name = "buffer_revision"]
    fn host_buffer_revision() -> i64;
    #[link_name = "propose"]
    fn host_propose(json_ptr: i32, json_len: i32) -> i64;
    #[link_name = "propose_batch"]
    fn host_propose_batch(json_ptr: i32, json_len: i32) -> i64;
    #[link_name = "multibuffer_create"]
    fn host_multibuffer_create(ptr: i32, len: i32) -> i64;
    #[link_name = "multibuffer_push"]
    fn host_multibuffer_push(mb: i64, doc: i64, first: i64, last: i64, context: i64) -> i64;
    #[link_name = "multibuffer_clear"]
    fn host_multibuffer_clear(id: i64) -> i32;
    #[link_name = "multibuffer_show"]
    fn host_multibuffer_show(id: i64) -> i32;
    #[link_name = "inlay_set"]
    fn host_inlay_set(items_ptr: i32, items_len: i32) -> i32;
    #[link_name = "inlay_clear_owner"]
    fn host_inlay_clear_owner() -> i32;
    #[link_name = "fold_add"]
    fn host_fold_add(start: i64, end: i64, collapsed: i32, ph_ptr: i32, ph_len: i32) -> i64;
    #[link_name = "fold_remove"]
    fn host_fold_remove(id: i64) -> i32;
    #[link_name = "fold_toggle_at"]
    fn host_fold_toggle_at(offset: i64) -> i32;
    #[link_name = "fold_clear_owner"]
    fn host_fold_clear_owner() -> i32;
    #[link_name = "block_add"]
    fn host_block_add(offset: i64, above: i32, rows_ptr: i32, rows_len: i32) -> i64;
    #[link_name = "block_remove"]
    fn host_block_remove(id: i64) -> i32;
    #[link_name = "block_clear_owner"]
    fn host_block_clear_owner() -> i32;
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
    read_host_buf(4096, |ptr, cap| unsafe { host_get_buffer_info(ptr as i32, cap) })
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

    pub fn styled(text: impl Into<String>, fg: Option<ColorSpec>, bg: Option<ColorSpec>, bold: bool) -> Self {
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

/// What a cmdline provider may change on the command line's one look
/// (the prompt on the bottom row, suggestions in a menu above it). `None`
/// keeps Flash's default.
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

/// The focused buffer's revision: it grows with every change to its text.
/// Read it with the text a [`propose`] is built from.
pub fn buffer_revision() -> Option<u64> {
    u64::try_from(unsafe { host_buffer_revision() }).ok()
}

/// Why a proposal did not commit (ABI v2.1). Nothing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposeFail {
    /// The edits do not fit, or no such buffer.
    Invalid,
    /// The buffer changed since the revision (strict), or too long ago.
    Stale,
    /// A change since touched one of the edits (`map`).
    Conflict,
}

fn propose_result(r: i64) -> Result<u64, ProposeFail> {
    match r {
        -2 => Err(ProposeFail::Stale),
        -3 => Err(ProposeFail::Conflict),
        r => u64::try_from(r).map_err(|_| ProposeFail::Invalid),
    }
}

/// One buffer's edits for [`propose_batch`]: `doc` `0` is the focused
/// buffer; `edits` are `(start, end, text)`, sorted, not overlapping, in
/// its text at `revision`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposalSpec {
    pub doc: i64,
    pub revision: u64,
    pub edits: Vec<(usize, usize, String)>,
}

#[derive(Serialize)]
struct ProposalJson<'a> {
    revision: u64,
    edits: &'a [(usize, usize, String)],
    mode: &'static str,
}

#[derive(Serialize)]
struct BatchJson<'a> {
    docs: &'a [ProposalSpec],
    mode: &'static str,
}

fn mode_name(map: bool) -> &'static str {
    if map { "map" } else { "strict" }
}

/// Commits `edits` to the focused buffer if it is still at `revision`
/// (or, with `map`, if no change since touched them: they move with the
/// text). One undo step; the new revision.
pub fn propose(
    revision: u64,
    edits: &[(usize, usize, String)],
    map: bool,
) -> Result<u64, ProposeFail> {
    let json = ProposalJson {
        revision,
        edits,
        mode: mode_name(map),
    };
    let Ok(bytes) = serde_json::to_vec(&json) else {
        return Err(ProposeFail::Invalid);
    };
    propose_result(unsafe { host_propose(bytes.as_ptr() as i32, bytes.len() as i32) })
}

/// Proposals to several buffers, all committed or none; undone and redone
/// together. The group's number.
pub fn propose_batch(docs: &[ProposalSpec], map: bool) -> Result<u64, ProposeFail> {
    let json = BatchJson {
        docs,
        mode: mode_name(map),
    };
    let Ok(bytes) = serde_json::to_vec(&json) else {
        return Err(ProposeFail::Invalid);
    };
    propose_result(unsafe { host_propose_batch(bytes.as_ptr() as i32, bytes.len() as i32) })
}

/// A new, empty multibuffer titled `title` (ABI v2.1, ADR-018): one
/// buffer of editable excerpts of other buffers. Its ID.
pub fn multibuffer_create(title: &str) -> Option<i64> {
    let id = unsafe { host_multibuffer_create(title.as_ptr() as i32, title.len() as i32) };
    (id >= 0).then_some(id)
}

/// Adds lines `first..=last` (0-based) of buffer `doc` (`0`: the focused
/// one), `context` more lines around them, to multibuffer `mb`. Edits in
/// the multibuffer go to that buffer. The excerpt's ID.
pub fn multibuffer_push(
    mb: i64,
    doc: i64,
    first: usize,
    last: usize,
    context: usize,
) -> Option<u64> {
    let n = |v: usize| i64::try_from(v).unwrap_or(i64::MAX);
    u64::try_from(unsafe { host_multibuffer_push(mb, doc, n(first), n(last), n(context)) }).ok()
}

/// Removes every excerpt of multibuffer `mb`.
pub fn multibuffer_clear(mb: i64) -> bool {
    unsafe { host_multibuffer_clear(mb) == 0 }
}

/// Shows multibuffer `mb` in the focused tile.
pub fn multibuffer_show(mb: i64) -> bool {
    unsafe { host_multibuffer_show(mb) == 0 }
}

/// One inlay for [`inlay_set`] (ABI v2.1): virtual text drawn before the
/// grapheme at byte `offset` of the active buffer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InlaySpec {
    pub offset: usize,
    pub text: String,
    /// `type`, `parameter`, `blame` or `custom` (the default). A
    /// `parameter` inlay moves with text typed at its offset; the others
    /// stay before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// One styled piece of a [`block_add`] row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StyledPiece {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// Replaces this plugin's inlays in the active buffer (ABI v2.1): all,
/// or none if an offset is not a char boundary of the text. How many, or
/// `-1`.
pub fn inlay_set(items: &[InlaySpec]) -> i32 {
    let Ok(json) = serde_json::to_vec(items) else {
        return -1;
    };
    unsafe { host_inlay_set(json.as_ptr() as i32, json.len() as i32) }
}

/// Removes this plugin's inlays from every buffer; how many.
pub fn inlay_clear_owner() -> i32 {
    unsafe { host_inlay_clear_owner() }
}

/// Folds the lines of `start..end` in the active buffer (ABI v2.1): when
/// collapsed, the first line shows with `placeholder` (`None`: ` ⋯ `)
/// after it and the rest are hidden. The fold's ID, or `-1`.
pub fn fold_add(start: usize, end: usize, collapsed: bool, placeholder: Option<&str>) -> i64 {
    let ph = placeholder.unwrap_or("");
    unsafe {
        host_fold_add(
            start as i64,
            end as i64,
            i32::from(collapsed),
            ph.as_ptr() as i32,
            ph.len() as i32,
        )
    }
}

/// Removes a fold this plugin added to the active buffer.
pub fn fold_remove(id: i64) -> bool {
    unsafe { host_fold_remove(id) == 0 }
}

/// Collapses or opens the innermost fold (anyone's) over the line holding
/// `offset`: `Some(collapsed)` after, `None` if there is none.
pub fn fold_toggle_at(offset: usize) -> Option<bool> {
    match unsafe { host_fold_toggle_at(offset as i64) } {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// Removes this plugin's folds from every buffer; how many.
pub fn fold_clear_owner() -> i32 {
    unsafe { host_fold_clear_owner() }
}

/// Adds rows of virtual text above (or below) the line holding `offset`
/// in the active buffer (ABI v2.1): at most 64 rows, each of styled
/// pieces. The block's ID, or `-1`.
pub fn block_add(offset: usize, above: bool, rows: &[Vec<StyledPiece>]) -> i64 {
    let Ok(json) = serde_json::to_vec(rows) else {
        return -1;
    };
    unsafe {
        host_block_add(
            offset as i64,
            i32::from(above),
            json.as_ptr() as i32,
            json.len() as i32,
        )
    }
}

/// Removes a block this plugin added to the active buffer.
pub fn block_remove(id: i64) -> bool {
    unsafe { host_block_remove(id) == 0 }
}

/// Removes this plugin's blocks from every buffer; how many.
pub fn block_clear_owner() -> i32 {
    unsafe { host_block_clear_owner() }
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
