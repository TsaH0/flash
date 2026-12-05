//! Command-line appearance plugin for Dragon (WASM).
//!
//! Controls how Dragon's command line (`:`, `/`, `?`, `!`, etc.) looks:
//! style, placement, borders, prompt prefix, title, footer, placeholder,
//! and accent color. Switch live with `:cmdline-theme <dragon|zed|noice|minimal|classic>`
//! or replace this plugin with your own `.wasm` implementation.

use core::sync::atomic::{AtomicU8, Ordering};
use dragon_wasm_sdk::{self as d, CmdlineAppearance, ColorSpec};

const CMD_THEME: u32 = 1;
// 0 = dragon, 1 = zed, 2 = noice, 3 = minimal, 4 = classic
static PRESET: AtomicU8 = AtomicU8::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn dragon_init() -> i32 {
    d::register_cmdline();
    d::register_command(
        "cmdline-theme",
        "Switch command-line look: dragon, zed, noice, minimal, or classic",
        CMD_THEME,
    );
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn dragon_on_command(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32 {
    if cb_id == CMD_THEME {
        let arg = d::read_slice(arg_ptr, arg_len).trim();
        let next = match arg {
            "" | "dragon" => 0,
            "zed" => 1,
            "noice" => 2,
            "minimal" => 3,
            "classic" => 4,
            // A typo keeps the current look rather than resetting it.
            other => {
                d::set_message(&format!(
                    "unknown cmdline theme {other:?} (dragon, zed, noice, minimal, classic)"
                ));
                return 0;
            }
        };
        PRESET.store(next, Ordering::Relaxed);
        d::set_message(match next {
            1 => "cmdline theme: zed",
            2 => "cmdline theme: noice",
            3 => "cmdline theme: minimal",
            4 => "cmdline theme: classic",
            _ => "cmdline theme: dragon",
        });
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn dragon_render_cmdline(
    kind_ptr: i32,
    kind_len: i32,
    _input_ptr: i32,
    _input_len: i32,
) -> i64 {
    let kind = d::read_slice(kind_ptr, kind_len);
    // File names, plugin input, and confirmation prompts keep their full
    // prompt labels and native layout.
    if !matches!(kind, "command" | "search" | "search_backward" | "shell" | "regex") {
        return 0;
    }
    let preset = PRESET.load(Ordering::Relaxed);

    let appearance = match preset {
        1 => CmdlineAppearance {
            style: Some("zed".to_owned()),
            border: Some("rounded".to_owned()),
            prefix: if kind == "command" { Some(":".to_owned()) } else { None },
            title: Some(" COMMAND PALETTE ".to_owned()),
            placeholder: Some("Type a command…".to_owned()),
            max_suggestions: Some(8),
            ..Default::default()
        },
        2 => CmdlineAppearance {
            style: Some("noice".to_owned()),
            position: Some("center".to_owned()),
            border: Some("rounded".to_owned()),
            prefix: if kind == "command" { Some("❯ ".to_owned()) } else { None },
            title: Some(match kind {
                "search" => " Search ".to_owned(),
                "search_backward" => " Search Back ".to_owned(),
                _ => " Cmdline ".to_owned(),
            }),
            footer: Some(" Tab: complete · Esc: close ".to_owned()),
            max_suggestions: Some(10),
            accent: Some(ColorSpec::Rgb { r: 137, g: 180, b: 250 }),
            ..Default::default()
        },
        3 => CmdlineAppearance {
            style: Some("minimal".to_owned()),
            border: Some("none".to_owned()),
            prefix: if kind == "command" { Some(":".to_owned()) } else { None },
            max_suggestions: Some(6),
            ..Default::default()
        },
        4 => CmdlineAppearance {
            style: Some("classic".to_owned()),
            ..Default::default()
        },
        _ => CmdlineAppearance {
            // Default Dragon look: sleek centered rounded overlay with crimson-gold accent
            style: Some("noice".to_owned()),
            position: Some("top".to_owned()),
            border: Some("rounded".to_owned()),
            prefix: if kind == "command" { Some("❯ ".to_owned()) } else { None },
            title: Some(match kind {
                "search" => " Dragon Search ".to_owned(),
                "search_backward" => " Dragon Search Back ".to_owned(),
                "shell" => " Dragon Shell ".to_owned(),
                _ => " Dragon Command ".to_owned(),
            }),
            footer: Some(" Tab complete · Enter run · Esc close ".to_owned()),
            placeholder: Some("Run a Dragon command or plugin…".to_owned()),
            max_suggestions: Some(10),
            accent: Some(ColorSpec::Rgb { r: 235, g: 111, b: 146 }),
        },
    };
    d::return_json(&appearance)
}
