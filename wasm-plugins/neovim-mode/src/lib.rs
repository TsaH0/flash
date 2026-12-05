//! Neovim-style modal editing plugin for Dragon (WASM).
//!
//! Demonstrates that Dragon's editing paradigm is 100% pluggable: load this
//! plugin in place of `helix-mode` (or switch at runtime with `:neovim-mode`)
//! to get classic Vim/Neovim motions, line operators (`dd`, `yy`, `cc`),
//! visual mode (`v`/`V`), and `Ctrl-W` window splits.

use dragon_wasm_sdk as d;

const CMD_ACTIVATE: u32 = 1;
const CMD_DD: u32 = 2;
const CMD_YY: u32 = 3;
const CMD_CC: u32 = 4;

const NVIM_NORMAL: &[(&str, &str)] = &[
    ("h", "move-left"),
    ("j", "move-visual-line-down"),
    ("k", "move-visual-line-up"),
    ("l", "move-right"),
    ("w", "move-next-word-start"),
    ("b", "move-prev-word-start"),
    ("e", "move-next-word-end"),
    ("0", "move-line-start"),
    ("^", "move-line-first-nonblank"),
    ("$", "move-line-last-char"),
    ("g g", "goto-file-start"),
    ("G", "goto-last-line"),
    ("i", "insert-mode"),
    ("a", "append-mode"),
    ("I", "insert-at-line-start"),
    ("A", "append-line-end"),
    ("o", "open-below"),
    ("O", "open-above"),
    ("v", "extend-mode"),
    ("V", "select-line"),
    ("x", "delete-selection"),
    ("d d", "nvim-delete-line"),
    ("y y", "nvim-yank-line"),
    ("c c", "nvim-change-line"),
    ("p", "paste-after"),
    ("P", "paste-before"),
    ("u", "undo"),
    ("C-r", "redo"),
    ("/", "search"),
    ("?", "search-backward"),
    ("n", "search-next"),
    ("N", "search-previous"),
    (":", "command-line"),
    ("C-w v", "vsplit"),
    ("C-w s", "split"),
    ("C-w h", "jump-view-left"),
    ("C-w j", "jump-view-down"),
    ("C-w k", "jump-view-up"),
    ("C-w l", "jump-view-right"),
    ("C-w q", "close-view"),
];

#[unsafe(no_mangle)]
pub extern "C" fn dragon_init() -> i32 {
    d::register_command("neovim-mode", "Activate Neovim-style modal editing", CMD_ACTIVATE);
    d::register_command("nvim-delete-line", "Delete the current line (dd)", CMD_DD);
    d::register_command("nvim-yank-line", "Yank the current line (yy)", CMD_YY);
    d::register_command("nvim-change-line", "Change the current line (cc)", CMD_CC);
    for &(seq, cmd) in NVIM_NORMAL {
        d::bind_key("normal", seq, cmd);
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn dragon_on_command(cb_id: u32, _arg_ptr: i32, _arg_len: i32) -> i32 {
    match cb_id {
        CMD_ACTIVATE => {
            d::set_mode("normal");
            d::set_message("Neovim mode active (WASM)");
        }
        CMD_DD => {
            d::run_command("collapse", "");
            d::run_command("select-line", "");
            d::run_command("delete-selection", "");
        }
        CMD_YY => {
            d::run_command("collapse", "");
            d::run_command("select-line", "");
            d::run_command("copy", "");
            d::run_command("collapse", "");
        }
        CMD_CC => {
            d::run_command("collapse", "");
            d::run_command("select-line", "");
            d::run_command("change-selection", "");
        }
        _ => {}
    }
    0
}
