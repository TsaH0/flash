//! Pickers plugin for Flash (WASM).
//!
//! Owns all fuzzy-picker commands and keybindings: file finding, global text
//! search (grep), buffer switching, command palette, jumps, diagnostics, and
//! LSP symbols — backed by Flash's native SIMD fuzzy matcher off the main loop.
//!
//! It also sets the pickers' look (plain data: drawing and paging a picker
//! never call this plugin). As shipped that is the Flash 2.0 minibuffer
//! completion: the query on the last row (`Find file: `, `Switch to
//! buffer: `) with the count before it, the candidates under it, the
//! mode-line above them and the preview above that. `:picker-look box`
//! switches to the centred box; `:picker-look flash2` back.

use flash_wasm_sdk::{self as d, PickerAppearance};

const CMD_FILES: u32 = 1;
const CMD_FILES_HERE: u32 = 2;
const CMD_GREP: u32 = 3;
const CMD_BUFFERS: u32 = 4;
const CMD_COMMANDS: u32 = 5;
const CMD_JUMPS: u32 = 6;
const CMD_DIAG: u32 = 7;
const CMD_WDIAG: u32 = 8;
const CMD_SYM: u32 = 9;
const CMD_WSYM: u32 = 10;
const CMD_LAST: u32 = 11;
const CMD_LOOK: u32 = 12;

/// The Flash 2.0 prompt for each of Flash's pickers, by title.
const FLASH2_PROMPTS: &[(&str, &str)] = &[
    ("Files", "Find file: "),
    ("Files (cwd)", "Find file here: "),
    ("Buffers", "Switch to buffer: "),
    ("Jumplist", "Jump to: "),
    ("Symbols", "Imenu: "),
    ("Workspace symbols", "Find symbol: "),
    ("Diagnostics", "Flymake diagnostic: "),
    ("Workspace diagnostics", "Project diagnostic: "),
    ("Global search", "Grep: "),
    ("Commands", "M-x "),
    ("References", "Xref: "),
];

/// The Flash 2.0 look: the minibuffer, `n/m` before the prompt,
/// no marker (the row's highlight marks the current one).
fn flash2_look() -> PickerAppearance {
    PickerAppearance {
        layout: Some("minibuffer".into()),
        prompt: Some("Pick: ".into()),
        prompts: FLASH2_PROMPTS
            .iter()
            .map(|&(title, prompt)| (title.to_owned(), prompt.to_owned()))
            .collect(),
        marker: Some(String::new()),
        count: Some("left".into()),
        rows: Some(10),
        preview: None,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    let cmds: &[(u32, &str, &str, &str)] = &[
        (
            CMD_FILES,
            "pick-files",
            "Find files from workspace root",
            "space f",
        ),
        (
            CMD_FILES_HERE,
            "pick-files-here",
            "Find files from current directory",
            "space F",
        ),
        (
            CMD_GREP,
            "pick-grep",
            "Global live text search across workspace",
            "space /",
        ),
        (
            CMD_BUFFERS,
            "pick-buffers",
            "Switch open buffers",
            "space b",
        ),
        (
            CMD_COMMANDS,
            "pick-commands",
            "Browse all registered commands",
            "space ?",
        ),
        (CMD_JUMPS, "pick-jumps", "Browse jump list", "space j"),
        (
            CMD_DIAG,
            "pick-diagnostics",
            "Browse buffer diagnostics",
            "space d",
        ),
        (
            CMD_WDIAG,
            "pick-workspace-diagnostics",
            "Browse workspace diagnostics",
            "space D",
        ),
        (
            CMD_SYM,
            "pick-symbols",
            "Browse document symbols (LSP)",
            "space s",
        ),
        (
            CMD_WSYM,
            "pick-workspace-symbols",
            "Browse workspace symbols (LSP)",
            "space S",
        ),
        (CMD_LAST, "pick-last", "Reopen the last picker", "space '"),
    ];
    for &(id, name, doc, key) in cmds {
        d::register_command(name, doc, id);
        d::bind_key("normal", key, name);
        d::bind_key("extend", key, name);
    }
    d::register_command(
        "picker-look",
        "Switch the pickers' look: flash2 (minibuffer) or box",
        CMD_LOOK,
    );
    d::set_picker_appearance(Some(&flash2_look()));
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32 {
    if cb_id == CMD_LOOK {
        match d::read_slice(arg_ptr, arg_len).trim() {
            "" | "flash2" | "minibuffer" => {
                d::set_picker_appearance(Some(&flash2_look()));
                d::set_message("picker look: flash2");
            }
            "box" | "helix" => {
                d::set_picker_appearance(None);
                d::set_message("picker look: box");
            }
            other => {
                d::set_message(&format!("unknown picker look {other:?} (flash2, box)"));
            }
        }
        return 0;
    }
    let kind = match cb_id {
        CMD_FILES => "files",
        CMD_FILES_HERE => "files_here",
        CMD_GREP => "global_search",
        CMD_BUFFERS => "buffers",
        CMD_COMMANDS => "commands",
        CMD_JUMPS => "jumps",
        CMD_DIAG => "diagnostics",
        CMD_WDIAG => "workspace_diagnostics",
        CMD_SYM => "symbols",
        CMD_WSYM => "workspace_symbols",
        CMD_LAST => "last",
        _ => return 0,
    };
    d::open_picker(kind);
    0
}
