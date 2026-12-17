//! Flash Workbench WASM plugin (`workbench.wasm`).
//!
//! Keymap-agnostic power utilities built on Flash WASM ABI v2:
//! - `:workbench-highlight-todos` / `:workbench-clear-todos` (range overlays)
//! - `:workbench-buffer-menu` (custom fuzzy picker + `flash_on_pick` + `switch_buffer`)
//! - `:workbench-insert-header` (interactive minibuffer prompt + `flash_on_input`)
//! - `:workbench-toggle-local-keys` (pane-local variables + pane-local keymaps)

use std::cell::RefCell;

use flash_wasm_sdk as d;
use serde::Deserialize;

const CMD_HIGHLIGHT_TODOS: u32 = 1;
const CMD_CLEAR_TODOS: u32 = 2;
const CMD_BUFFER_MENU: u32 = 3;
const CMD_INSERT_HEADER: u32 = 4;
const CMD_TOGGLE_LOCAL_KEYS: u32 = 5;

#[derive(Deserialize)]
struct BufEntry {
    doc_id: u64,
    name: String,
    lines: usize,
    modified: bool,
    active: bool,
}

thread_local! {
    static PENDING_BUF_IDS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static PENDING_PICK_TICKET: RefCell<i32> = const { RefCell::new(0) };
    static PENDING_INPUT_TICKET: RefCell<i32> = const { RefCell::new(0) };
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command(
        "workbench-highlight-todos",
        "Highlight all TODO/FIXME markers in the active buffer using overlays",
        CMD_HIGHLIGHT_TODOS,
    );
    d::register_command(
        "workbench-clear-todos",
        "Clear Workbench TODO/FIXME overlays in the active buffer",
        CMD_CLEAR_TODOS,
    );
    d::register_command(
        "workbench-buffer-menu",
        "Open an interactive WASM buffer switcher picker",
        CMD_BUFFER_MENU,
    );
    d::register_command(
        "workbench-insert-header",
        "Prompt in the minibuffer and insert a formatted section header",
        CMD_INSERT_HEADER,
    );
    d::register_command(
        "workbench-toggle-local-keys",
        "Toggle the pane-local Workbench shortcut layer (pane-local var + keymap)",
        CMD_TOGGLE_LOCAL_KEYS,
    );
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(id: u32, _arg_ptr: i32, _arg_len: i32) -> i32 {
    match id {
        CMD_HIGHLIGHT_TODOS => {
            d::overlay_clear("workbench-todos");
            let text = d::buffer_text();
            let mut count = 0usize;
            for needle in ["TODO", "FIXME"] {
                let mut offset = 0;
                while let Some(pos) = text[offset..].find(needle) {
                    let abs = offset + pos;
                    if d::overlay_add("workbench-todos", abs, abs + needle.len(), "warning") {
                        count += 1;
                    }
                    offset = abs + needle.len();
                }
            }
            d::set_message(&format!(
                "workbench: highlighted {count} TODO/FIXME markers"
            ));
            0
        }
        CMD_CLEAR_TODOS => {
            let removed = d::overlay_clear("workbench-todos");
            d::set_message(&format!("workbench: cleared {removed} overlays"));
            0
        }
        CMD_BUFFER_MENU => {
            let raw = d::list_buffers_json();
            let Ok(bufs) = serde_json::from_str::<Vec<BufEntry>>(&raw) else {
                return -1;
            };
            let mut ids = Vec::with_capacity(bufs.len());
            let mut items = Vec::with_capacity(bufs.len());
            for b in bufs {
                ids.push(b.doc_id);
                let mark = if b.active { "*" } else { " " };
                let dirty = if b.modified { " [+]" } else { "" };
                items.push(d::PickItem {
                    text: format!("{mark} {}{dirty}", b.name),
                    detail: format!("{} lines", b.lines),
                    preview: None,
                    language: None,
                });
            }
            let ticket = d::open_custom_picker_ticket("Flash Buffers", &items);
            if ticket > 0 {
                PENDING_BUF_IDS.with(|c| *c.borrow_mut() = ids);
                PENDING_PICK_TICKET.with(|c| *c.borrow_mut() = ticket);
            }
            0
        }
        CMD_INSERT_HEADER => {
            let ticket = d::ask_input("Header title: ", "");
            if ticket > 0 {
                PENDING_INPUT_TICKET.with(|c| *c.borrow_mut() = ticket);
            }
            0
        }
        CMD_TOGGLE_LOCAL_KEYS => {
            // The flag lives in the focused pane (`set_buffer_var` state
            // is per view), so the keys are the pane's too: with one
            // buffer in two panes, each toggle stays in step with its keys.
            let active = d::get_buffer_var("wb-local-active").as_deref() == Some("1");
            if active {
                d::set_buffer_var("wb-local-active", "0");
                d::set_local_keymap_json(true, "normal", "[]");
                d::set_message("workbench local keys: OFF");
            } else {
                d::set_buffer_var("wb-local-active", "1");
                d::set_local_keymap_json(
                    true,
                    "normal",
                    r#"[["C-c t", "workbench-highlight-todos"]]"#,
                );
                d::set_message("workbench local keys: ON (bound C-c t in this pane)");
            }
            0
        }
        _ => -1,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_pick(ticket: i32, index: i32) -> i32 {
    let expected = PENDING_PICK_TICKET.with(|c| *c.borrow());
    if ticket != expected || index < 0 {
        return 0;
    }
    let doc_id = PENDING_BUF_IDS.with(|c| c.borrow().get(index as usize).copied());
    if let Some(id) = doc_id {
        d::switch_buffer(id);
        d::set_message("switched buffer via workbench-buffer-menu");
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_input(ticket: i32, accepted: i32, ptr: i32, len: i32) -> i32 {
    let expected = PENDING_INPUT_TICKET.with(|c| *c.borrow());
    if ticket != expected || accepted == 0 || ptr == 0 || len <= 0 {
        return 0;
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
    if let Ok(title) = core::str::from_utf8(bytes) {
        let header = format!("// === {} ===\n", title.trim());
        d::buffer_insert_at_cursor(&header);
        d::set_message("inserted workbench header");
    }
    0
}
