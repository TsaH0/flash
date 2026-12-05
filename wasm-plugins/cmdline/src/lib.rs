//! Command-line appearance plugin for Flash (WASM).
//!
//! Flash's command line (`:`, `/`, `?`, `!`, …) has one look, as Helix's:
//! the prompt on the bottom row, its suggestions in a menu right above it.
//! This plugin is where that look is customized: it returns a
//! `CmdlineAppearance` per prompt (the menu's border, title, footer and
//! accent, the prompt's prefix and placeholder, the rows shown). As
//! shipped it changes nothing, so the default stands; edit it, or replace
//! it with your own `.wasm`.

use flash_wasm_sdk::{self as d, CmdlineAppearance};

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_cmdline();
    0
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
    let _kind = d::read_slice(kind_ptr, kind_len);
    // For example `border: Some("single".into())`, `prefix: Some("❯ ".into())`,
    // `accent: Some(ColorSpec::Rgb { r: 137, g: 180, b: 250 })`.
    d::return_json(&CmdlineAppearance::default())
}
