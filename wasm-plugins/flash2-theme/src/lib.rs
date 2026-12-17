//! The Flash 2.0 look's colors (WASM).
//!
//! The Flash 2.0 look's faces for a dark background, set as this plugin's
//! *base* theme layer: over Flash's default colors, under the `theme`
//! preset and the user's `[theme]`. So `:theme tokyo-night` still changes
//! the colors, and a `[theme]` entry still wins over any face here.
//! `:flash2-theme off` takes the layer away (Flash's own defaults show);
//! `:flash2-theme on` puts it back. Edit the table below, or replace this
//! plugin with your own `.wasm`.
//!
//! The text keeps the terminal's background.

use core::sync::atomic::{AtomicBool, Ordering};
use flash_wasm_sdk as d;

const CMD_TOGGLE: u32 = 1;
static ON: AtomicBool = AtomicBool::new(true);

/// Scope -> style, as `[theme]` takes it: `"bold italic"` or
/// `{"fg": .., "bg": .., "modifiers": [..]}`.
const FACES: &str = r##"{
    "ui.statusline": { "fg": "#000000", "bg": "#bfbfbf" },
    "ui.prompt": {},
    "ui.prompt.label": { "fg": "#00ffff" },
    "ui.minibuffer.selected": { "bg": "#556b2f" },
    "ui.selection": { "bg": "#0000cd" },
    "ui.selection.primary": { "bg": "#0000cd" },
    "ui.search": { "bg": "#668b8b" },
    "ui.cursor-word": { "bg": "#3a3a3a" },
    "ui.linenr": { "fg": "#7f7f7f" },
    "ui.linenr.selected": { "fg": "#bfbfbf", "modifiers": ["bold"] },
    "ui.separator": { "fg": "#4d4d4d" },
    "ui.popup": { "bg": "#262626" },
    "ui.popup.selected": { "fg": "#ffffff", "bg": "#00415e" },
    "ui.popup.border": { "fg": "#4d4d4d", "bg": "#262626" },
    "ui.picker.match": { "fg": "#72a4ff", "modifiers": ["bold"] },
    "ui.directory": { "fg": "#87cefa", "modifiers": ["bold"] },
    "ui.panel.border": { "fg": "#4d4d4d" },
    "ui.panel.title": { "fg": "#87cefa", "modifiers": ["bold"] },
    "ui.panel.footer": { "fg": "#7f7f7f" },
    "ui.virtual.jump-label": { "fg": "#ffffff", "bg": "#e52b50", "modifiers": ["bold"] },
    "ui.toast": { "bg": "#262626" },
    "ui.toast.border": { "fg": "#4d4d4d", "bg": "#262626" },
    "ui.diagnostic.error": { "fg": "#ffc0cb", "modifiers": ["italic"] },
    "ui.diagnostic.warning": { "fg": "#ff8c00", "modifiers": ["italic"] },
    "ui.diagnostic.info": { "fg": "#87cefa", "modifiers": ["italic"] },
    "diagnostic.error": { "fg": "#ffc0cb" },
    "diagnostic.warning": { "fg": "#ff8c00" },
    "diagnostic.info": { "fg": "#87cefa" },

    "syntax.comment": { "fg": "#ff7f24" },
    "syntax.string": { "fg": "#ffa07a" },
    "syntax.string.special.key": { "fg": "#eedd82" },
    "syntax.escape": "bold",
    "syntax.keyword": { "fg": "#00ffff" },
    "syntax.function": { "fg": "#87cefa" },
    "syntax.function.builtin": { "fg": "#b0c4de" },
    "syntax.function.macro": { "fg": "#b0c4de" },
    "syntax.type": { "fg": "#98fb98" },
    "syntax.type.builtin": { "fg": "#98fb98" },
    "syntax.constructor": { "fg": "#98fb98" },
    "syntax.constant": { "fg": "#7fffd4" },
    "syntax.boolean": { "fg": "#7fffd4" },
    "syntax.number": {},
    "syntax.label": { "fg": "#7fffd4" },
    "syntax.module": { "fg": "#7fffd4" },
    "syntax.namespace": { "fg": "#7fffd4" },
    "syntax.attribute": { "fg": "#b0c4de" },
    "syntax.variable.builtin": { "fg": "#b0c4de" },
    "syntax.variable.parameter": { "fg": "#eedd82" },
    "syntax.property": { "fg": "#eedd82" },
    "syntax.tag": { "fg": "#87cefa" },
    "syntax.operator": {},
    "syntax.punctuation": {}
}"##;

fn apply(on: bool) -> bool {
    d::set_base_theme_json(if on { FACES } else { "{}" }).is_some()
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command(
        "flash2-theme",
        "The Flash 2.0 colors under the theme preset: on or off",
        CMD_TOGGLE,
    );
    if apply(ON.load(Ordering::Relaxed)) {
        0
    } else {
        -1
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32 {
    if cb_id == CMD_TOGGLE {
        let on = match d::read_slice(arg_ptr, arg_len).trim() {
            "" => !ON.load(Ordering::Relaxed),
            "on" => true,
            "off" => false,
            other => {
                d::set_message(&format!("flash2-theme: {other:?}: on or off"));
                return 0;
            }
        };
        if apply(on) {
            ON.store(on, Ordering::Relaxed);
            d::set_message(if on {
                "flash2-theme: on"
            } else {
                "flash2-theme: off"
            });
        } else {
            d::set_message("flash2-theme: refused (see the plugin's faces)");
        }
    }
    0
}
