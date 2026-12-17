//! Built-in curated theme presets for Flash.
//!
//! Each preset defines a cohesive palette across editor UI scopes, diagnostics,
//! notifications (toasts), rainbow brackets, TODO highlights, and syntax
//! captures. A preset sits between the default config layer and the user's
//! `[theme]` overrides, so picking any theme still lets the user tweak
//! individual scopes in `config.toml`.

use std::collections::BTreeMap;

use crate::theme::{Attributes, Color, Style};

/// Names of all built-in themes (also used for the `theme` option's choices).
pub const BUILTIN_THEMES: [&str; 12] = [
    "default",
    "tokyo-night",
    "catppuccin-mocha",
    "catppuccin-latte",
    "gruvbox-dark",
    "gruvbox-light",
    "kanagawa",
    "rose-pine",
    "nord",
    "dracula",
    "one-dark",
    "everforest",
];

/// Metadata for a built-in theme preset (for `:theme`, pickers, and help).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePreset {
    pub name: &'static str,
    pub description: &'static str,
    pub dark: bool,
}

const PRESETS: [ThemePreset; 12] = [
    ThemePreset {
        name: "default",
        description: "Terminal-native default palette using ANSI colors.",
        dark: true,
    },
    ThemePreset {
        name: "tokyo-night",
        description: "Deep midnight indigo with electric blue, violet, and cyan accents.",
        dark: true,
    },
    ThemePreset {
        name: "catppuccin-mocha",
        description: "Soothing pastel dark palette with mauve, lavender, peach, and teal.",
        dark: true,
    },
    ThemePreset {
        name: "catppuccin-latte",
        description: "Crisp warm pastel light theme with high-contrast syntax colors.",
        dark: false,
    },
    ThemePreset {
        name: "gruvbox-dark",
        description: "Retro earthy dark theme with warm amber, aqua, and terracotta.",
        dark: true,
    },
    ThemePreset {
        name: "gruvbox-light",
        description: "Warm parchment light theme with retro earthy contrast.",
        dark: false,
    },
    ThemePreset {
        name: "kanagawa",
        description: "Japanese ink-wash dark palette inspired by The Great Wave.",
        dark: true,
    },
    ThemePreset {
        name: "rose-pine",
        description: "Soho minimalist dark theme with muted rose, gold, foam, and iris.",
        dark: true,
    },
    ThemePreset {
        name: "nord",
        description: "Arctic north-bluish dark palette with frost and aurora accents.",
        dark: true,
    },
    ThemePreset {
        name: "dracula",
        description: "Vibrant classic dark theme with purple, pink, cyan, and green.",
        dark: true,
    },
    ThemePreset {
        name: "one-dark",
        description: "Balanced dark theme with coral red, chalky gold, and malibu blue.",
        dark: true,
    },
    ThemePreset {
        name: "everforest",
        description: "Comfortable low-glare forest dark palette with sage and aqua.",
        dark: true,
    },
];

/// Metadata for every built-in theme preset, in display order.
pub fn builtin_theme_presets() -> &'static [ThemePreset] {
    &PRESETS
}

/// Resolves a built-in theme preset by name into its scope-to-style map.
/// `"default"` returns an empty map so `default-config.toml` applies unchanged.
pub fn builtin_theme(name: &str) -> Option<BTreeMap<String, Style>> {
    match name {
        "default" => Some(BTreeMap::new()),
        "tokyo-night" => Some(build_palette(Palette {
            bg: rgb(0x1a, 0x1b, 0x26),
            bg_alt: rgb(0x16, 0x16, 0x1e),
            surface: rgb(0x24, 0x28, 0x3b),
            selection: rgb(0x2e, 0x3c, 0x64),
            selection_dim: rgb(0x28, 0x34, 0x57),
            cursor_line: rgb(0x20, 0x24, 0x36),
            border: rgb(0x3b, 0x42, 0x61),
            fg: rgb(0xc0, 0xca, 0xf5),
            fg_muted: rgb(0x56, 0x5f, 0x89),
            fg_subtle: rgb(0x3b, 0x42, 0x61),
            red: rgb(0xf7, 0x76, 0x8e),
            orange: rgb(0xff, 0x9e, 0x64),
            yellow: rgb(0xe0, 0xaf, 0x68),
            green: rgb(0x9e, 0xce, 0x6a),
            cyan: rgb(0x7d, 0xcf, 0xff),
            blue: rgb(0x7a, 0xa2, 0xf7),
            purple: rgb(0xbb, 0x9a, 0xf7),
            diag_err_bg: rgb(0x2d, 0x1e, 0x2a),
            diag_warn_bg: rgb(0x2c, 0x26, 0x22),
            diag_info_bg: rgb(0x1e, 0x28, 0x38),
            diag_hint_bg: rgb(0x1d, 0x2a, 0x2f),
        })),
        "catppuccin-mocha" => Some(build_palette(Palette {
            bg: rgb(0x1e, 0x1e, 0x2e),
            bg_alt: rgb(0x18, 0x18, 0x25),
            surface: rgb(0x31, 0x32, 0x44),
            selection: rgb(0x45, 0x47, 0x5a),
            selection_dim: rgb(0x38, 0x3a, 0x4e),
            cursor_line: rgb(0x26, 0x26, 0x38),
            border: rgb(0x58, 0x5b, 0x70),
            fg: rgb(0xcd, 0xd6, 0xf4),
            fg_muted: rgb(0x6c, 0x70, 0x86),
            fg_subtle: rgb(0x45, 0x47, 0x5a),
            red: rgb(0xf3, 0x8b, 0xa8),
            orange: rgb(0xfa, 0xb3, 0x87),
            yellow: rgb(0xf9, 0xe2, 0xaf),
            green: rgb(0xa6, 0xe3, 0xa1),
            cyan: rgb(0x94, 0xe2, 0xd5),
            blue: rgb(0x89, 0xb4, 0xfa),
            purple: rgb(0xcb, 0xa6, 0xf7),
            diag_err_bg: rgb(0x34, 0x23, 0x33),
            diag_warn_bg: rgb(0x35, 0x30, 0x2c),
            diag_info_bg: rgb(0x24, 0x2d, 0x42),
            diag_hint_bg: rgb(0x23, 0x32, 0x38),
        })),
        "catppuccin-latte" => Some(build_palette(Palette {
            bg: rgb(0xef, 0xf1, 0xf5),
            bg_alt: rgb(0xe6, 0xe9, 0xef),
            surface: rgb(0xdc, 0xe0, 0xe8),
            selection: rgb(0xcc, 0xd0, 0xda),
            selection_dim: rgb(0xd8, 0xdc, 0xe6),
            cursor_line: rgb(0xe6, 0xe9, 0xef),
            border: rgb(0xbc, 0xc0, 0xcc),
            fg: rgb(0x4c, 0x4f, 0x69),
            fg_muted: rgb(0x8c, 0x8f, 0xa1),
            fg_subtle: rgb(0xbc, 0xc0, 0xcc),
            red: rgb(0xd2, 0x0f, 0x39),
            orange: rgb(0xfe, 0x64, 0x0b),
            yellow: rgb(0xdf, 0x8e, 0x1d),
            green: rgb(0x40, 0xa0, 0x2b),
            cyan: rgb(0x17, 0x92, 0x99),
            blue: rgb(0x1e, 0x66, 0xf5),
            purple: rgb(0x88, 0x39, 0xef),
            diag_err_bg: rgb(0xf2, 0xd8, 0xdf),
            diag_warn_bg: rgb(0xf3, 0xe8, 0xd4),
            diag_info_bg: rgb(0xdc, 0xe5, 0xf6),
            diag_hint_bg: rgb(0xd9, 0xeb, 0xec),
        })),
        "gruvbox-dark" => Some(build_palette(Palette {
            bg: rgb(0x28, 0x28, 0x28),
            bg_alt: rgb(0x1d, 0x20, 0x21),
            surface: rgb(0x3c, 0x38, 0x36),
            selection: rgb(0x50, 0x49, 0x45),
            selection_dim: rgb(0x42, 0x3d, 0x3a),
            cursor_line: rgb(0x32, 0x30, 0x2f),
            border: rgb(0x66, 0x5c, 0x54),
            fg: rgb(0xeb, 0xdb, 0xb2),
            fg_muted: rgb(0x92, 0x83, 0x74),
            fg_subtle: rgb(0x50, 0x49, 0x45),
            red: rgb(0xfb, 0x49, 0x34),
            orange: rgb(0xfe, 0x80, 0x19),
            yellow: rgb(0xfa, 0xbd, 0x2f),
            green: rgb(0xb8, 0xbb, 0x26),
            cyan: rgb(0x8e, 0xc0, 0x7c),
            blue: rgb(0x83, 0xa5, 0x98),
            purple: rgb(0xd3, 0x86, 0x9b),
            diag_err_bg: rgb(0x3d, 0x25, 0x24),
            diag_warn_bg: rgb(0x3d, 0x34, 0x22),
            diag_info_bg: rgb(0x28, 0x34, 0x34),
            diag_hint_bg: rgb(0x2b, 0x36, 0x2b),
        })),
        "gruvbox-light" => Some(build_palette(Palette {
            bg: rgb(0xfb, 0xf1, 0xc7),
            bg_alt: rgb(0xf2, 0xe5, 0xbc),
            surface: rgb(0xeb, 0xdb, 0xb2),
            selection: rgb(0xd5, 0xc4, 0xa1),
            selection_dim: rgb(0xe2, 0xd2, 0xae),
            cursor_line: rgb(0xf2, 0xe5, 0xbc),
            border: rgb(0xbd, 0xae, 0x93),
            fg: rgb(0x3c, 0x38, 0x36),
            fg_muted: rgb(0x7c, 0x6f, 0x64),
            fg_subtle: rgb(0xbd, 0xae, 0x93),
            red: rgb(0x9d, 0x00, 0x06),
            orange: rgb(0xaf, 0x3a, 0x03),
            yellow: rgb(0xb5, 0x76, 0x14),
            green: rgb(0x79, 0x74, 0x0e),
            cyan: rgb(0x42, 0x7b, 0x58),
            blue: rgb(0x07, 0x66, 0x78),
            purple: rgb(0x8f, 0x3f, 0x71),
            diag_err_bg: rgb(0xf3, 0xd8, 0xc7),
            diag_warn_bg: rgb(0xf2, 0xe3, 0xb8),
            diag_info_bg: rgb(0xde, 0xe5, 0xd6),
            diag_hint_bg: rgb(0xe3, 0xe8, 0xcf),
        })),
        "kanagawa" => Some(build_palette(Palette {
            bg: rgb(0x1f, 0x1f, 0x28),
            bg_alt: rgb(0x16, 0x16, 0x1d),
            surface: rgb(0x2a, 0x2a, 0x37),
            selection: rgb(0x2d, 0x4f, 0x67),
            selection_dim: rgb(0x25, 0x3c, 0x4f),
            cursor_line: rgb(0x28, 0x28, 0x34),
            border: rgb(0x54, 0x54, 0x6d),
            fg: rgb(0xdc, 0xd7, 0xba),
            fg_muted: rgb(0x72, 0x71, 0x69),
            fg_subtle: rgb(0x36, 0x36, 0x46),
            red: rgb(0xe8, 0x24, 0x24),
            orange: rgb(0xff, 0xa0, 0x66),
            yellow: rgb(0xe6, 0xc3, 0x84),
            green: rgb(0x98, 0xbb, 0x6c),
            cyan: rgb(0x7a, 0xa8, 0x9f),
            blue: rgb(0x7e, 0x9c, 0xd8),
            purple: rgb(0x95, 0x7f, 0xb8),
            diag_err_bg: rgb(0x34, 0x20, 0x27),
            diag_warn_bg: rgb(0x34, 0x2e, 0x24),
            diag_info_bg: rgb(0x22, 0x2c, 0x3c),
            diag_hint_bg: rgb(0x22, 0x30, 0x30),
        })),
        "rose-pine" => Some(build_palette(Palette {
            bg: rgb(0x19, 0x17, 0x24),
            bg_alt: rgb(0x1f, 0x1d, 0x2e),
            surface: rgb(0x26, 0x23, 0x3a),
            selection: rgb(0x40, 0x3d, 0x52),
            selection_dim: rgb(0x32, 0x2f, 0x44),
            cursor_line: rgb(0x21, 0x20, 0x2e),
            border: rgb(0x52, 0x4f, 0x67),
            fg: rgb(0xe0, 0xde, 0xf4),
            fg_muted: rgb(0x6e, 0x6a, 0x86),
            fg_subtle: rgb(0x40, 0x3d, 0x52),
            red: rgb(0xeb, 0x6f, 0x92),
            orange: rgb(0xea, 0x9a, 0x97),
            yellow: rgb(0xf6, 0xc1, 0x77),
            green: rgb(0x31, 0x74, 0x8f),
            cyan: rgb(0x9c, 0xcf, 0xd8),
            blue: rgb(0xc4, 0xa7, 0xe7),
            purple: rgb(0xc4, 0xa7, 0xe7),
            diag_err_bg: rgb(0x33, 0x20, 0x30),
            diag_warn_bg: rgb(0x34, 0x2c, 0x29),
            diag_info_bg: rgb(0x24, 0x2b, 0x3b),
            diag_hint_bg: rgb(0x25, 0x24, 0x3a),
        })),
        "nord" => Some(build_palette(Palette {
            bg: rgb(0x2e, 0x34, 0x40),
            bg_alt: rgb(0x27, 0x2c, 0x36),
            surface: rgb(0x3b, 0x42, 0x52),
            selection: rgb(0x43, 0x4c, 0x5e),
            selection_dim: rgb(0x3d, 0x45, 0x56),
            cursor_line: rgb(0x35, 0x3b, 0x49),
            border: rgb(0x4c, 0x56, 0x6a),
            fg: rgb(0xec, 0xef, 0xf4),
            fg_muted: rgb(0x7b, 0x88, 0xa1),
            fg_subtle: rgb(0x4c, 0x56, 0x6a),
            red: rgb(0xbf, 0x61, 0x6a),
            orange: rgb(0xd0, 0x87, 0x70),
            yellow: rgb(0xeb, 0xcb, 0x8b),
            green: rgb(0xa3, 0xbe, 0x8c),
            cyan: rgb(0x88, 0xc0, 0xd0),
            blue: rgb(0x81, 0xa1, 0xc1),
            purple: rgb(0xb4, 0x8e, 0xad),
            diag_err_bg: rgb(0x3f, 0x33, 0x3c),
            diag_warn_bg: rgb(0x41, 0x3e, 0x38),
            diag_info_bg: rgb(0x31, 0x3d, 0x4c),
            diag_hint_bg: rgb(0x32, 0x40, 0x47),
        })),
        "dracula" => Some(build_palette(Palette {
            bg: rgb(0x28, 0x2a, 0x36),
            bg_alt: rgb(0x21, 0x22, 0x2c),
            surface: rgb(0x34, 0x37, 0x46),
            selection: rgb(0x44, 0x47, 0x5a),
            selection_dim: rgb(0x3b, 0x3e, 0x4f),
            cursor_line: rgb(0x31, 0x33, 0x42),
            border: rgb(0x62, 0x72, 0xa4),
            fg: rgb(0xf8, 0xf8, 0xf2),
            fg_muted: rgb(0x62, 0x72, 0xa4),
            fg_subtle: rgb(0x44, 0x47, 0x5a),
            red: rgb(0xff, 0x55, 0x55),
            orange: rgb(0xff, 0xb8, 0x6c),
            yellow: rgb(0xf1, 0xfa, 0x8c),
            green: rgb(0x50, 0xfa, 0x7b),
            cyan: rgb(0x8b, 0xe9, 0xfd),
            blue: rgb(0xbd, 0x93, 0xf9),
            purple: rgb(0xff, 0x79, 0xc6),
            diag_err_bg: rgb(0x41, 0x2b, 0x36),
            diag_warn_bg: rgb(0x40, 0x3b, 0x32),
            diag_info_bg: rgb(0x2c, 0x3b, 0x48),
            diag_hint_bg: rgb(0x32, 0x33, 0x49),
        })),
        "one-dark" => Some(build_palette(Palette {
            bg: rgb(0x28, 0x2c, 0x34),
            bg_alt: rgb(0x21, 0x25, 0x2b),
            surface: rgb(0x32, 0x38, 0x42),
            selection: rgb(0x3e, 0x44, 0x51),
            selection_dim: rgb(0x35, 0x3b, 0x46),
            cursor_line: rgb(0x2c, 0x31, 0x3c),
            border: rgb(0x4b, 0x52, 0x63),
            fg: rgb(0xab, 0xb2, 0xbf),
            fg_muted: rgb(0x5c, 0x63, 0x70),
            fg_subtle: rgb(0x3e, 0x44, 0x51),
            red: rgb(0xe0, 0x6c, 0x75),
            orange: rgb(0xd1, 0x9a, 0x66),
            yellow: rgb(0xe5, 0xc0, 0x7b),
            green: rgb(0x98, 0xc3, 0x79),
            cyan: rgb(0x56, 0xb6, 0xc2),
            blue: rgb(0x61, 0xaf, 0xef),
            purple: rgb(0xc6, 0x78, 0xdd),
            diag_err_bg: rgb(0x3e, 0x2d, 0x33),
            diag_warn_bg: rgb(0x3d, 0x38, 0x2f),
            diag_info_bg: rgb(0x28, 0x37, 0x46),
            diag_hint_bg: rgb(0x27, 0x37, 0x3c),
        })),
        "everforest" => Some(build_palette(Palette {
            bg: rgb(0x2d, 0x35, 0x3b),
            bg_alt: rgb(0x27, 0x2e, 0x33),
            surface: rgb(0x34, 0x3f, 0x44),
            selection: rgb(0x47, 0x52, 0x58),
            selection_dim: rgb(0x3d, 0x48, 0x4d),
            cursor_line: rgb(0x34, 0x3f, 0x44),
            border: rgb(0x56, 0x63, 0x5f),
            fg: rgb(0xd3, 0xc6, 0xaa),
            fg_muted: rgb(0x85, 0x92, 0x89),
            fg_subtle: rgb(0x47, 0x52, 0x58),
            red: rgb(0xe6, 0x7e, 0x80),
            orange: rgb(0xe6, 0x98, 0x75),
            yellow: rgb(0xdb, 0xbc, 0x7f),
            green: rgb(0xa7, 0xc0, 0x80),
            cyan: rgb(0x83, 0xc0, 0x92),
            blue: rgb(0x7f, 0xbb, 0xb3),
            purple: rgb(0xd6, 0x99, 0xb6),
            diag_err_bg: rgb(0x42, 0x36, 0x3a),
            diag_warn_bg: rgb(0x42, 0x3f, 0x37),
            diag_info_bg: rgb(0x31, 0x42, 0x44),
            diag_hint_bg: rgb(0x33, 0x42, 0x3c),
        })),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Palette {
    bg: Color,
    bg_alt: Color,
    surface: Color,
    selection: Color,
    selection_dim: Color,
    cursor_line: Color,
    border: Color,
    fg: Color,
    fg_muted: Color,
    fg_subtle: Color,
    red: Color,
    orange: Color,
    yellow: Color,
    green: Color,
    cyan: Color,
    blue: Color,
    purple: Color,
    diag_err_bg: Color,
    diag_warn_bg: Color,
    diag_info_bg: Color,
    diag_hint_bg: Color,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb(r, g, b)
}

const fn fg(c: Color) -> Style {
    Style {
        fg: c,
        bg: Color::Reset,
        attributes: Attributes::NONE,
    }
}

const fn fg_bg(f: Color, b: Color) -> Style {
    Style {
        fg: f,
        bg: b,
        attributes: Attributes::NONE,
    }
}

const fn fg_attr(f: Color, attributes: Attributes) -> Style {
    Style {
        fg: f,
        bg: Color::Reset,
        attributes,
    }
}

const fn fg_bg_attr(f: Color, b: Color, attributes: Attributes) -> Style {
    Style {
        fg: f,
        bg: b,
        attributes,
    }
}

const fn bg(b: Color) -> Style {
    Style {
        fg: Color::Reset,
        bg: b,
        attributes: Attributes::NONE,
    }
}

fn build_palette(p: Palette) -> BTreeMap<String, Style> {
    let mut m = BTreeMap::new();
    let mut put = |k: &str, s: Style| {
        m.insert(k.to_owned(), s);
    };

    // Core UI
    put("ui.text", fg_bg(p.fg, p.bg));
    put("ui.selection", bg(p.selection_dim));
    put("ui.selection.primary", bg(p.selection));
    put("ui.cursor", fg_bg(p.bg, p.blue));
    put("ui.search", fg_bg_attr(p.bg, p.yellow, Attributes::BOLD));
    put("ui.yank", fg_bg_attr(p.bg, p.orange, Attributes::BOLD));
    put("ui.cursor-word", bg(p.surface));
    put("ui.cursor-line", bg(p.cursor_line));
    put("ui.indent-guide", fg(p.fg_subtle));
    put("ui.ruler", bg(p.cursor_line));
    put("ui.whitespace", fg(p.fg_subtle));

    // Panels, statusline, prompt, separators, popups
    put("ui.panel.border", fg(p.border));
    put("ui.panel.title", fg_attr(p.blue, Attributes::BOLD));
    put("ui.panel.footer", fg(p.fg_muted));
    put("ui.statusline", fg_bg(p.fg, p.bg_alt));
    put("ui.prompt", fg_bg(p.fg, p.bg_alt));
    put("ui.separator", fg(p.border));
    put("ui.popup", fg_bg(p.fg, p.surface));
    put(
        "ui.popup.selected",
        fg_bg_attr(p.fg, p.selection, Attributes::BOLD),
    );
    put("ui.popup.border", fg_bg(p.border, p.surface));

    // Gutter, jump labels, picker
    put("ui.linenr", fg(p.fg_muted));
    put("ui.linenr.selected", fg_attr(p.yellow, Attributes::BOLD));
    put(
        "ui.virtual.jump-label",
        fg_bg_attr(p.bg, p.red, Attributes::BOLD),
    );
    put("ui.picker.match", fg_attr(p.cyan, Attributes::BOLD));

    // Signs & virtual text
    put("ui.sign.added", fg(p.green));
    put("ui.sign.changed", fg(p.yellow));
    put("ui.sign.removed", fg(p.red));
    put("ui.sign.error", fg_attr(p.red, Attributes::BOLD));
    put("ui.sign.warning", fg_attr(p.yellow, Attributes::BOLD));
    put("ui.virtual-text", fg_attr(p.fg_muted, Attributes::ITALIC));
    put("ui.line.highlight", bg(p.surface));
    put("ui.block.header", bg(p.surface));
    put("ui.block.title", fg_attr(p.fg, Attributes::BOLD));

    // Notifications / toasts
    put("ui.toast", fg_bg(p.fg, p.surface));
    put("ui.toast.info", fg_bg(p.blue, p.surface));
    put("ui.toast.success", fg_bg(p.green, p.surface));
    put("ui.toast.warning", fg_bg(p.yellow, p.surface));
    put("ui.toast.error", fg_bg(p.red, p.surface));
    put("ui.toast.border", fg_bg(p.border, p.surface));

    // Helix-style inline diagnostics (soft tinted background + italic)
    put(
        "ui.diagnostic.error",
        fg_bg_attr(p.red, p.diag_err_bg, Attributes::ITALIC),
    );
    put(
        "ui.diagnostic.warning",
        fg_bg_attr(p.yellow, p.diag_warn_bg, Attributes::ITALIC),
    );
    put(
        "ui.diagnostic.info",
        fg_bg_attr(p.blue, p.diag_info_bg, Attributes::ITALIC),
    );
    put(
        "ui.diagnostic.hint",
        fg_bg_attr(p.cyan, p.diag_hint_bg, Attributes::ITALIC),
    );

    // Preserve token syntax colors under diagnostics (underline only; severity
    // color is shown in the Helix-style inline diagnostic and gutter sign).
    put(
        "diagnostic.error",
        Style {
            fg: Color::Reset,
            bg: Color::Reset,
            attributes: Attributes::UNDERLINE,
        },
    );
    put(
        "diagnostic.warning",
        Style {
            fg: Color::Reset,
            bg: Color::Reset,
            attributes: Attributes::UNDERLINE,
        },
    );
    put(
        "diagnostic.info",
        Style {
            fg: Color::Reset,
            bg: Color::Reset,
            attributes: Attributes::UNDERLINE,
        },
    );
    put("diagnostic.hint", Style::default());

    // Compile & marks
    put("ui.mark", fg_attr(p.orange, Attributes::UNDERLINE));
    put("ui.compile.error", fg_attr(p.red, Attributes::UNDERLINE));
    put(
        "ui.compile.current",
        fg_bg_attr(p.bg, p.red, Attributes::BOLD),
    );

    // Todo highlights
    put("ui.todo", fg_bg_attr(p.bg, p.yellow, Attributes::BOLD));
    put("ui.todo.fixme", fg_bg_attr(p.bg, p.red, Attributes::BOLD));
    put("ui.todo.note", fg_bg_attr(p.bg, p.cyan, Attributes::BOLD));

    // Rainbow brackets
    put("ui.rainbow.1", fg(p.red));
    put("ui.rainbow.2", fg(p.yellow));
    put("ui.rainbow.3", fg(p.blue));
    put("ui.rainbow.4", fg(p.purple));
    put("ui.rainbow.5", fg(p.green));
    put("ui.rainbow.6", fg(p.cyan));

    // Syntax highlighting (full Tree-sitter capture coverage)
    put("syntax.keyword", fg(p.purple));
    put(
        "syntax.keyword.control",
        fg_attr(p.purple, Attributes::ITALIC),
    );
    put(
        "syntax.keyword.return",
        fg_attr(p.purple, Attributes::ITALIC),
    );
    put("syntax.keyword.operator", fg(p.purple));
    put("syntax.string", fg(p.green));
    put("syntax.string.special", fg(p.cyan));
    put("syntax.string.special.key", fg(p.blue));
    put("syntax.escape", fg(p.cyan));
    put("syntax.comment", fg_attr(p.fg_muted, Attributes::ITALIC));
    put(
        "syntax.comment.documentation",
        fg_attr(p.fg_muted, Attributes::ITALIC),
    );
    put("syntax.function", fg(p.blue));
    put("syntax.function.builtin", fg(p.cyan));
    put("syntax.function.method", fg(p.blue));
    put("syntax.function.macro", fg(p.cyan));
    put("syntax.type", fg(p.yellow));
    put("syntax.type.builtin", fg(p.cyan));
    put("syntax.constructor", fg(p.yellow));
    put("syntax.constant", fg(p.orange));
    put("syntax.constant.builtin", fg(p.orange));
    put("syntax.number", fg(p.orange));
    put("syntax.boolean", fg(p.orange));
    put("syntax.attribute", fg(p.yellow));
    put("syntax.label", fg(p.cyan));
    put("syntax.variable", fg(p.fg));
    put(
        "syntax.variable.builtin",
        fg_attr(p.red, Attributes::ITALIC),
    );
    put(
        "syntax.variable.parameter",
        fg_attr(p.orange, Attributes::ITALIC),
    );
    put("syntax.property", fg(p.cyan));
    put("syntax.operator", fg(p.cyan));
    put("syntax.punctuation", fg(p.fg_muted));
    put("syntax.punctuation.bracket", fg(p.fg_muted));
    put("syntax.punctuation.delimiter", fg(p.fg_muted));
    put("syntax.module", fg(p.yellow));
    put("syntax.namespace", fg(p.yellow));
    put("syntax.tag", fg(p.red));
    put("syntax.embedded", fg(p.fg));

    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::UI_SCOPES;

    #[test]
    fn every_builtin_theme_resolves_and_uses_valid_ui_scopes() {
        assert_eq!(BUILTIN_THEMES.len(), builtin_theme_presets().len());
        for (name, preset) in BUILTIN_THEMES.iter().zip(builtin_theme_presets()) {
            assert_eq!(*name, preset.name);
            let styles = builtin_theme(name).expect("preset exists");
            if *name == "default" {
                assert!(styles.is_empty());
            } else {
                assert!(styles.contains_key("ui.text"), "{name}");
                assert!(styles.contains_key("ui.diagnostic.error"), "{name}");
                assert!(styles.contains_key("ui.toast.info"), "{name}");
                assert!(styles.contains_key("syntax.keyword"), "{name}");
                for scope in styles.keys() {
                    if scope.starts_with("ui.") {
                        assert!(
                            UI_SCOPES.contains(&scope.as_str()),
                            "{name} uses unknown ui scope {scope:?}"
                        );
                    }
                }
            }
        }
        assert!(builtin_theme("nonexistent-theme").is_none());
    }
}
