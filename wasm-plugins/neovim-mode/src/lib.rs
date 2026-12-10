//! Neovim-style modal editing plugin for Flash (WASM).
//!
//! Demonstrates that Flash's editing paradigm is 100% pluggable: load this
//! plugin in place of `helix-mode` (or switch at runtime with `:neovim-mode`)
//! to get classic Vim/Neovim motions, line operators (`dd`, `yy`, `cc`),
//! visual mode (`v`/`V`), and `Ctrl-W` window splits.

use flash_wasm_sdk as d;
use serde::Deserialize;

const CMD_ACTIVATE: u32 = 1;
const CMD_DD: u32 = 2;
const CMD_YY: u32 = 3;
const CMD_CC: u32 = 4;
const CMD_VISUAL_EXIT: u32 = 5;
const CMD_VISUAL_DELETE: u32 = 6;
const CMD_VISUAL_YANK: u32 = 7;

/// The primary selection's start, from `selection_get`.
#[derive(Deserialize)]
struct SelStart {
    start: usize,
}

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
    // Folds (ADR-021): the cursor line's innermost fold or folding range,
    // or the whole buffer.
    ("z c", "fold-close"),
    ("z o", "fold-open"),
    ("z a", "fold-toggle"),
    ("z f", "fold-selection"),
    ("z M", "fold-close-all"),
    ("z R", "fold-open-all"),
];

/// Visual mode (`v`): Flash's extend mode, where motions grow the
/// selection. The core binds nothing here, so every way out lives in this
/// table; each exit also collapses the selection, as leaving visual mode
/// does, so a following `x` acts on the cursor alone.
const NVIM_EXTEND: &[(&str, &str)] = &[
    ("h", "extend-left"),
    ("j", "extend-visual-line-down"),
    ("k", "extend-visual-line-up"),
    ("l", "extend-right"),
    ("left", "extend-left"),
    ("down", "extend-visual-line-down"),
    ("up", "extend-visual-line-up"),
    ("right", "extend-right"),
    ("w", "extend-next-word-start"),
    ("b", "extend-prev-word-start"),
    ("e", "extend-next-word-end"),
    ("0", "extend-line-start"),
    ("$", "extend-line-last-char"),
    ("g g", "extend-to-file-start"),
    ("G", "extend-to-last-line"),
    ("v", "nvim-visual-exit"),
    ("esc", "nvim-visual-exit"),
    ("C-c", "nvim-visual-exit"),
    ("d", "nvim-visual-delete"),
    ("x", "nvim-visual-delete"),
    ("y", "nvim-visual-yank"),
    ("c", "change-selection"),
    (">", "indent"),
    ("<", "unindent"),
    (":", "command-line"),
    ("z f", "fold-selection"),
];

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command("neovim-mode", "Activate Neovim-style modal editing", CMD_ACTIVATE);
    d::register_command("nvim-delete-line", "Delete the current line (dd)", CMD_DD);
    d::register_command("nvim-yank-line", "Yank the current line (yy)", CMD_YY);
    d::register_command("nvim-change-line", "Change the current line (cc)", CMD_CC);
    d::register_command("nvim-visual-exit", "Leave visual mode (esc)", CMD_VISUAL_EXIT);
    d::register_command("nvim-visual-delete", "Delete the visual selection (d)", CMD_VISUAL_DELETE);
    d::register_command("nvim-visual-yank", "Yank the visual selection (y)", CMD_VISUAL_YANK);
    for &(seq, cmd) in NVIM_NORMAL {
        d::bind_key("normal", seq, cmd);
    }
    for &(seq, cmd) in NVIM_EXTEND {
        d::bind_key("extend", seq, cmd);
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, _arg_ptr: i32, _arg_len: i32) -> i32 {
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
        CMD_VISUAL_EXIT => {
            d::run_command("collapse", "");
            d::set_mode("normal");
        }
        CMD_VISUAL_DELETE => {
            d::run_command("delete-selection", "");
            d::set_mode("normal");
        }
        CMD_VISUAL_YANK => {
            // The cursor returns to the start of what was yanked.
            let start = serde_json::from_str::<SelStart>(&d::selection_get_json())
                .ok()
                .map(|s| s.start);
            d::run_command("copy", "");
            match start {
                Some(at) => {
                    d::selection_set(at, at);
                }
                None => {
                    d::run_command("collapse", "");
                }
            }
            d::set_mode("normal");
        }
        _ => {}
    }
    0
}
