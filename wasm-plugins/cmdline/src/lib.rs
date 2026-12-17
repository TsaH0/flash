//! Command-line appearance plugin for Flash (WASM).
//!
//! Flash's command line (`:`, `/`, `?`, `!`, …) is drawn by the core in
//! the look this plugin returns per prompt (a `CmdlineAppearance`): where
//! the suggestions go, the prompt's prefix and placeholder, a menu's
//! border, title, footer and accent, the rows shown.
//!
//! As shipped the look is Flash 2.0's minibuffer: the prompt on the last row
//! (`:`, `I-search: `, `Find file: `) with its completions listed under
//! it, the mode-line right above. `:cmdline-look menu` switches to the
//! menu above the prompt; `:cmdline-look flash2` back. Edit this
//! file, or replace it with your own `.wasm`.

use core::sync::atomic::{AtomicBool, Ordering};
use flash_wasm_sdk::{self as d, CmdlineAppearance};

const CMD_LOOK: u32 = 1;
/// The minibuffer look (else the core's default menu).
static FLASH2: AtomicBool = AtomicBool::new(true);

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_cmdline();
    d::register_command(
        "cmdline-look",
        "Switch the command line's look: flash2 (minibuffer) or menu",
        CMD_LOOK,
    );
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32 {
    if cb_id == CMD_LOOK {
        let flash2 = match d::read_slice(arg_ptr, arg_len).trim() {
            "" | "flash2" | "minibuffer" => true,
            "menu" | "helix" => false,
            other => {
                d::set_message(&format!(
                    "unknown command-line look {other:?} (flash2, menu)"
                ));
                return 0;
            }
        };
        FLASH2.store(flash2, Ordering::Relaxed);
        // Drops the cached look along with the status line's.
        d::mark_statusline_dirty();
        d::set_message(if flash2 {
            "command-line look: flash2"
        } else {
            "command-line look: menu"
        });
    }
    0
}

/// The Flash 2.0 prompt for a kind of prompt; `None` keeps the prompt's own
/// label (`:` for a command, a plugin's question, `ask_input`'s label).
fn flash2_prefix(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "search" => "I-search: ",
        "search_backward" => "I-search backward: ",
        "regex" => "Regexp: ",
        "shell" => "Shell command: ",
        "open" => "Find file: ",
        "save_as" => "Write file: ",
        _ => return None,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_render_cmdline(
    kind_ptr: i32,
    kind_len: i32,
    _input_ptr: i32,
    _input_len: i32,
) -> i64 {
    // `kind` is "command", "search", "search_backward", "regex", "shell",
    // "open", "save_as", "question" or "prompt": a look per prompt.
    let kind = d::read_slice(kind_ptr, kind_len);
    if !FLASH2.load(Ordering::Relaxed) {
        return d::return_json(&CmdlineAppearance::default());
    }
    d::return_json(&CmdlineAppearance {
        layout: Some("minibuffer".into()),
        prefix: flash2_prefix(kind).map(str::to_owned),
        ..CmdlineAppearance::default()
    })
}
