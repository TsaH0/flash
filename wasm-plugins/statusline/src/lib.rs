//! Statusline plugin for Flash (WASM).
//!
//! Renders Flash's entire statusline (left, center, right styled spans) and
//! exposes `:statusline-theme <flash|minimal|powerline>` so users can switch
//! styles live or replace this plugin with their own `.wasm` statusline.

use core::sync::atomic::{AtomicU8, Ordering};
use flash_wasm_sdk::{
    self as d, ColorSpec, StatusSpan, StatuslineContext, StatuslineLayout,
};

const CMD_THEME: u32 = 1;
// 0 = flash (rich badges), 1 = minimal, 2 = powerline
static THEME: AtomicU8 = AtomicU8::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_statusline();
    d::register_command(
        "statusline-theme",
        "Switch statusline look: flash, minimal, or powerline",
        CMD_THEME,
    );
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32 {
    if cb_id == CMD_THEME {
        let arg = d::read_slice(arg_ptr, arg_len).trim();
        let next = match arg {
            "" | "flash" => 0,
            "minimal" => 1,
            "powerline" => 2,
            // A typo keeps the current look rather than resetting it.
            other => {
                d::set_message(&format!(
                    "unknown statusline theme {other:?} (flash, minimal, powerline)"
                ));
                return 0;
            }
        };
        THEME.store(next, Ordering::Relaxed);
        d::mark_statusline_dirty();
        d::set_message(match next {
            1 => "statusline theme: minimal",
            2 => "statusline theme: powerline",
            _ => "statusline theme: flash",
        });
    }
    0
}

fn mode_colors(mode: &str) -> (ColorSpec, ColorSpec) {
    match mode {
        "insert" => (
            ColorSpec::Rgb { r: 20, g: 24, b: 32 },
            ColorSpec::Rgb { r: 122, g: 224, b: 146 },
        ),
        "extend" => (
            ColorSpec::Rgb { r: 20, g: 24, b: 32 },
            ColorSpec::Rgb { r: 245, g: 184, b: 92 },
        ),
        "terminal" => (
            ColorSpec::Rgb { r: 20, g: 24, b: 32 },
            ColorSpec::Rgb { r: 196, g: 148, b: 255 },
        ),
        _ => (
            ColorSpec::Rgb { r: 20, g: 24, b: 32 },
            ColorSpec::Rgb { r: 235, g: 111, b: 146 },
        ),
    }
}

/// The notebook kernel's name, for a Python buffer (a notebook is one):
/// the kernel is the editor's, set once a notebook opens, and runs no
/// other language's cells.
fn notebook_kernel(ctx: &StatuslineContext) -> Option<&String> {
    if ctx.language.as_deref() != Some("python") {
        return None;
    }
    ctx.vars.get("jupyter.kernel").filter(|s| !s.is_empty())
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_render_statusline(ctx_ptr: i32, ctx_len: i32) -> i64 {
    let raw = d::read_slice(ctx_ptr, ctx_len);
    let Ok(ctx): Result<StatuslineContext, _> = serde_json::from_str(raw) else {
        return 0;
    };
    let theme = THEME.load(Ordering::Relaxed);
    let (mode_fg, mode_bg) = mode_colors(&ctx.mode);
    let mode = ctx.mode.to_uppercase();
    // The first span stays visible even when a notification takes the
    // available room from the file path.
    let modified = if ctx.modified { " [+]" } else { "" };
    let mode_label = format!("{mode}{modified} ");

    let mut left = Vec::new();
    let mut center = Vec::new();
    let mut right = Vec::new();

    if theme == 1 {
        // Minimal theme
        left.push(StatusSpan::styled(
            mode_label,
            Some(mode_bg),
            None,
            true,
        ));
        left.push(StatusSpan::plain(format!(" {}", ctx.document)));
        if !ctx.message.is_empty() {
            center.push(StatusSpan::plain(ctx.message.clone()));
        }
        if let Some(hw) = ctx.vars.get("colab.active_hw").filter(|s| !s.is_empty()) {
            right.push(StatusSpan::styled(
                format!(" Colab:{hw} "),
                Some(ColorSpec::Rgb { r: 245, g: 184, b: 92 }),
                None,
                true,
            ));
        }
        if let Some(kernel) = notebook_kernel(&ctx) {
            right.push(StatusSpan::styled(
                format!(" py:{kernel} "),
                Some(ColorSpec::Rgb { r: 125, g: 207, b: 255 }),
                None,
                false,
            ));
        }
        right.push(StatusSpan::plain(format!(
            "  {}:{} ",
            ctx.line, ctx.column
        )));
    } else {
        // Flash / Powerline themes
        let sep = if theme == 2 { "" } else { " " };
        left.push(StatusSpan::styled(
            mode_label,
            Some(mode_fg),
            Some(mode_bg),
            true,
        ));
        if theme == 2 {
            left.push(StatusSpan::styled(
                sep,
                Some(mode_bg),
                Some(ColorSpec::Rgb { r: 42, g: 46, b: 58 }),
                false,
            ));
        }
        if let Some(ref reg) = ctx.recording {
            left.push(StatusSpan::styled(
                format!(" REC[{reg}] "),
                Some(ColorSpec::Rgb { r: 255, g: 120, b: 120 }),
                None,
                true,
            ));
        }
        if let Some(c) = ctx.count {
            left.push(StatusSpan::plain(format!(" {c}")));
        }
        if !ctx.pending.is_empty() {
            left.push(StatusSpan::styled(
                format!(" {} ", ctx.pending),
                Some(ColorSpec::Rgb { r: 245, g: 184, b: 92 }),
                None,
                true,
            ));
        }
        left.push(StatusSpan::styled(
            format!(" {} ", ctx.document),
            Some(ColorSpec::Rgb { r: 230, g: 234, b: 242 }),
            Some(ColorSpec::Rgb { r: 42, g: 46, b: 58 }),
            false,
        ));
        if ctx.cursors > 1 {
            left.push(StatusSpan::styled(
                format!(" {} sel ", ctx.cursors),
                Some(ColorSpec::Rgb { r: 140, g: 200, b: 255 }),
                None,
                true,
            ));
        }

        if !ctx.message.is_empty() {
            center.push(StatusSpan::plain(ctx.message.clone()));
        }

        for seg in &ctx.segments {
            right.push(StatusSpan::plain(format!(" {seg} │")));
        }
        if ctx.errors > 0 {
            right.push(StatusSpan::styled(
                format!(" ✖ {} ", ctx.errors),
                Some(ColorSpec::Rgb { r: 243, g: 139, b: 168 }),
                None,
                true,
            ));
        }
        if ctx.warnings > 0 {
            right.push(StatusSpan::styled(
                format!(" ▲ {} ", ctx.warnings),
                Some(ColorSpec::Rgb { r: 249, g: 226, b: 175 }),
                None,
                true,
            ));
        }
        if let Some(hw) = ctx.vars.get("colab.active_hw").filter(|s| !s.is_empty()) {
            right.push(StatusSpan::styled(
                format!(" Colab:{hw} "),
                Some(ColorSpec::Rgb { r: 20, g: 24, b: 32 }),
                Some(ColorSpec::Rgb { r: 245, g: 184, b: 92 }),
                true,
            ));
        }
        if let Some(kernel) = notebook_kernel(&ctx) {
            right.push(StatusSpan::styled(
                format!(" py:{kernel} "),
                Some(ColorSpec::Rgb { r: 125, g: 207, b: 255 }),
                Some(ColorSpec::Rgb { r: 42, g: 46, b: 58 }),
                false,
            ));
        }
        if let Some(ref lang) = ctx.language {
            right.push(StatusSpan::styled(
                format!(" {lang} "),
                Some(ColorSpec::Rgb { r: 166, g: 209, b: 255 }),
                None,
                false,
            ));
        }
        if let Some(us) = ctx.latency_us {
            right.push(StatusSpan::plain(format!(" {us}µs ")));
        }
        right.push(StatusSpan::styled(
            format!("  {}:{} ", ctx.line, ctx.column),
            Some(mode_fg),
            Some(mode_bg),
            true,
        ));
    }

    let layout = StatuslineLayout {
        left,
        center,
        right,
        bar_fg: Some(ColorSpec::Rgb { r: 205, g: 214, b: 244 }),
        bar_bg: Some(ColorSpec::Rgb { r: 24, g: 26, b: 36 }),
    };
    d::return_json(&layout)
}
