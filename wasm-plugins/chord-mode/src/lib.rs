//! Flash Chord Mode WASM plugin (`chord-mode.wasm`).
//!
//! A chorded, stay-in-flow keymap alternative to `helix-mode` and `neovim-mode`,
//! swappable live via `:wasm-switch-keymap chord-mode`.

use flash_wasm_sdk as d;
use serde::Deserialize;

const CMD_KILL_LINE: u32 = 1;
const CMD_YANK: u32 = 2;

/// The register `chord-kill-line` fills and `chord-yank` reads.
const KILL_REGISTER: char = '"';

/// The primary cursor and the byte bounds of its line, from `selection_get`.
#[derive(Deserialize)]
struct SelInfo {
    /// Where the cursor is drawn (the block cursor's grapheme start).
    cursor: usize,
    /// End of the line's content (before its terminator).
    line_end: usize,
    /// End of the line including its terminator.
    line_next: usize,
}

/// Core command names (verified against `flash-core`; a test binds them
/// all). `bind_keys` is all-or-nothing per layer, so a single misspelt name
/// would drop every binding of its mode.
const NORMAL_BINDS: &[(&str, &str)] = &[
    ("C-f", "move-right"),
    ("C-b", "move-left"),
    ("C-n", "move-line-down"),
    ("C-p", "move-line-up"),
    ("C-a", "move-line-start"),
    ("C-e", "move-line-end"),
    ("C-d", "delete-selection"),
    ("C-k", "chord-kill-line"),
    ("C-y", "chord-yank"),
    ("C-g", "collapse"),
    ("C-/", "undo"),
    ("A-x", "command-line"),
    ("C-x 2", "split"),
    ("C-x 3", "vsplit"),
    ("C-x 1", "only"),
    ("C-x o", "next-tile"),
    ("C-x s", "save"),
    ("i", "insert-mode"),
    (":", "command-line"),
];

const INSERT_BINDS: &[(&str, &str)] = &[
    ("C-f", "move-right"),
    ("C-b", "move-left"),
    ("C-n", "move-line-down"),
    ("C-p", "move-line-up"),
    ("C-a", "move-line-start"),
    ("C-e", "move-line-end"),
    ("C-k", "chord-kill-line"),
    ("C-y", "chord-yank"),
    ("C-g", "normal-mode"),
    ("A-x", "command-line"),
];

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command(
        "chord-kill-line",
        "Kill text from cursor to end of line",
        CMD_KILL_LINE,
    );
    d::register_command(
        "chord-yank",
        "Yank text from the kill register at cursor",
        CMD_YANK,
    );

    // A plugin has one layer per mode (each flush replaces it), and a layer
    // naming a command that is not loaded is refused whole. So `C-x b`, a
    // command of `workbench`, is tried with the rest; without `workbench`
    // the keymap is bound again without it.
    if !bind_all(true) {
        bind_all(false);
    }

    d::set_mode("normal");
    0
}

/// Binds the normal and insert layers; whether both were accepted.
fn bind_all(with_buffer_menu: bool) -> bool {
    for &(seq, cmd) in NORMAL_BINDS {
        d::bind_key("normal", seq, cmd);
    }
    if with_buffer_menu {
        d::bind_key("normal", "C-x b", "workbench-buffer-menu");
    }
    for &(seq, cmd) in INSERT_BINDS {
        d::bind_key("insert", seq, cmd);
    }
    d::flush_keys()
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(id: u32, _arg_ptr: i32, _arg_len: i32) -> i32 {
    match id {
        CMD_KILL_LINE => {
            let Ok(sel) = serde_json::from_str::<SelInfo>(&d::selection_get_json()) else {
                return -1;
            };
            // To the end of the line's content; at its end, the line break
            // (joining the next line). Only this line is read, never the
            // whole buffer.
            let start = sel.cursor;
            let end = if start < sel.line_end {
                sel.line_end
            } else {
                sel.line_next
            };
            if end <= start {
                return 0;
            }
            let Some(killed) = d::buffer_slice(start, end) else {
                return -1;
            };
            d::set_register(KILL_REGISTER, &killed);
            d::buffer_replace(start, end, "");
            d::set_message(&format!("killed {} bytes", end - start));
            0
        }
        CMD_YANK => {
            match d::get_register(KILL_REGISTER) {
                Some(yanked) if !yanked.is_empty() => {
                    d::buffer_insert_at_cursor(&yanked);
                    d::set_message(&format!("yanked {} bytes", yanked.len()));
                }
                _ => {
                    d::set_message("kill register is empty");
                }
            }
            0
        }
        _ => -1,
    }
}
