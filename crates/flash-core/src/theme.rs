//! Styles for what the editor draws (PLAN Stage 7c; 2.11: the default
//! theme is configuration).
//!
//! A theme maps *scope names* to [`Style`]s. The names a renderer uses are
//! the fields of [`UiStyles`] (`ui.text`, `ui.selection`, …); Stage 9 adds
//! syntax scopes. Layers resolve from highest to lowest precedence:
//! user (`[theme]` in `config.toml`), plugins (`ed:theme`), active built-in
//! preset (`theme = "..."` / `:theme`), and defaults (`default-config.toml`).
//! The layers are resolved into a [`UiStyles`] when any changes, so drawing
//! reads fields, not a map.
//!
//! ```toml
//! [options]
//! theme = "tokyo-night"
//!
//! [theme]
//! "ui.selection" = { bg = "#264f78" }
//! "ui.statusline" = { fg = "black", bg = "white", modifiers = ["bold"] }
//! "ui.search" = "underline"          # modifiers alone
//! ```

use std::collections::BTreeMap;
use std::fmt;

/// A terminal color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Color {
    /// The terminal's own foreground or background.
    #[default]
    Reset,
    /// One of the 16 ANSI colors (0–7 normal, 8–15 bright).
    Ansi(u8),
    /// The 256-color palette.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright-black",
    "bright-red",
    "bright-green",
    "bright-yellow",
    "bright-blue",
    "bright-magenta",
    "bright-cyan",
    "bright-white",
];

impl Color {
    /// `default`, an ANSI name (`red`, `bright-blue`, also `gray` for
    /// bright black), a palette index `0`–`255`, or `#rrggbb`.
    pub fn parse(s: &str) -> Result<Color, String> {
        let s = s.trim();
        if s == "default" || s == "reset" {
            return Ok(Color::Reset);
        }
        if s == "gray" || s == "grey" {
            return Ok(Color::Ansi(8));
        }
        if let Some(i) = ANSI_NAMES.iter().position(|n| *n == s) {
            return Ok(Color::Ansi(i as u8));
        }
        if let Some(hex) = s.strip_prefix('#') {
            if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
                let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0);
                return Ok(Color::Rgb(byte(0), byte(2), byte(4)));
            }
            return Err(format!("bad color {s:?} (expected #rrggbb)"));
        }
        s.parse::<u8>()
            .map(Color::Indexed)
            .map_err(|_| format!("unknown color {s:?}"))
    }
}

/// Text attributes, as a set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Attributes(u8);

impl Attributes {
    pub const NONE: Attributes = Attributes(0);
    pub const BOLD: Attributes = Attributes(1);
    pub const DIM: Attributes = Attributes(2);
    pub const ITALIC: Attributes = Attributes(4);
    pub const UNDERLINE: Attributes = Attributes(8);
    pub const REVERSE: Attributes = Attributes(16);
    pub const STRIKE: Attributes = Attributes(32);

    const NAMES: [(&'static str, Attributes); 6] = [
        ("bold", Attributes::BOLD),
        ("dim", Attributes::DIM),
        ("italic", Attributes::ITALIC),
        ("underline", Attributes::UNDERLINE),
        ("reverse", Attributes::REVERSE),
        ("strike", Attributes::STRIKE),
    ];

    pub fn contains(self, other: Attributes) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// `bold`, `dim`, `italic`, `underline`, `reverse`, or `strike`.
    pub fn parse(s: &str) -> Result<Attributes, String> {
        Attributes::NAMES
            .iter()
            .find(|(n, _)| *n == s.trim())
            .map(|&(_, a)| a)
            .ok_or_else(|| format!("unknown modifier {s:?}"))
    }
}

impl std::ops::BitOr for Attributes {
    type Output = Attributes;
    fn bitor(self, rhs: Attributes) -> Attributes {
        Attributes(self.0 | rhs.0)
    }
}

/// Foreground, background, and attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub attributes: Attributes,
}

impl Style {
    /// `over` drawn on top of `self`: its colors where it sets them, and
    /// both sets of attributes.
    pub fn patch(self, over: Style) -> Style {
        Style {
            fg: if over.fg == Color::Reset {
                self.fg
            } else {
                over.fg
            },
            bg: if over.bg == Color::Reset {
                self.bg
            } else {
                over.bg
            },
            attributes: self.attributes | over.attributes,
        }
    }

    /// `self` drawn over `under` at `strength` (0 to 1; the yank flash's
    /// fade, owner 2026-11-30): where both colors are RGB, a blend of the
    /// two; any other color, and `self`'s modifiers, shown while the
    /// strength is at least half. At 1, `under.patch(self)`; at 0, `under`.
    pub fn faded_over(self, under: Style, strength: f32) -> Style {
        let s = strength.clamp(0.0, 1.0);
        if s >= 1.0 {
            return under.patch(self);
        }
        let shown = s >= 0.5;
        let mix = |over: Color, base: Color| match (over, base) {
            (Color::Reset, _) => base,
            (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => {
                let lerp =
                    |a: u8, b: u8| (f32::from(a) * s + f32::from(b) * (1.0 - s)).round() as u8;
                Color::Rgb(lerp(r1, r2), lerp(g1, g2), lerp(b1, b2))
            }
            _ if shown => over,
            _ => base,
        };
        Style {
            fg: mix(self.fg, under.fg),
            bg: mix(self.bg, under.bg),
            attributes: if shown {
                under.attributes | self.attributes
            } else {
                under.attributes
            },
        }
    }

    /// A style from its parts, as `[theme]` spells them (Stage 13d D4: a
    /// plugin's `ed:theme`): `fg` and `bg` colors, and modifiers. Through
    /// the config's own parser, so both accept the same.
    pub fn from_parts(
        fg: Option<&str>,
        bg: Option<&str>,
        modifiers: &[String],
    ) -> Result<Style, String> {
        let mut t = toml::Table::new();
        if let Some(fg) = fg {
            t.insert("fg".into(), toml::Value::String(fg.into()));
        }
        if let Some(bg) = bg {
            t.insert("bg".into(), toml::Value::String(bg.into()));
        }
        if !modifiers.is_empty() {
            let list = modifiers.iter().cloned().map(toml::Value::String).collect();
            t.insert("modifiers".into(), toml::Value::Array(list));
        }
        Style::from_toml(&toml::Value::Table(t))
    }

    pub(crate) fn from_toml(value: &toml::Value) -> Result<Style, String> {
        let mut style = Style::default();
        match value {
            toml::Value::String(s) => {
                for word in s.split_whitespace() {
                    style.attributes = style.attributes | Attributes::parse(word)?;
                }
            }
            toml::Value::Table(t) => {
                for (key, v) in t {
                    match (key.as_str(), v) {
                        ("fg", toml::Value::String(c)) => style.fg = Color::parse(c)?,
                        ("bg", toml::Value::String(c)) => style.bg = Color::parse(c)?,
                        ("modifiers", toml::Value::Array(list)) => {
                            for m in list {
                                let toml::Value::String(m) = m else {
                                    return Err("modifiers are strings".into());
                                };
                                style.attributes = style.attributes | Attributes::parse(m)?;
                            }
                        }
                        (key, _) => {
                            return Err(format!(
                                "unexpected {key:?} (expected fg, bg, or modifiers)"
                            ));
                        }
                    }
                }
            }
            other => {
                return Err(format!(
                    "expected a table or a string, got {}",
                    other.type_str()
                ));
            }
        }
        Ok(style)
    }
}

/// The styles a renderer draws with, resolved from the theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct UiStyles {
    /// Document text (`ui.text`).
    pub text: Style,
    /// Selected text (`ui.selection`), and the primary selection's
    /// (`ui.selection.primary`, else `ui.selection`).
    pub selection: Style,
    pub primary_selection: Style,
    /// A secondary cursor (`ui.cursor`).
    pub cursor: Style,
    /// Search matches (`ui.search`).
    pub search: Style,
    /// The brief highlight of copied text (`ui.yank`).
    pub yank: Style,
    /// The cursor word's other occurrences (`ui.cursor-word`).
    pub cursor_word: Style,
    /// A panel's frame and hairlines, its title, its footer (Stage 13a-1).
    pub panel_border: Style,
    pub panel_title: Style,
    pub panel_footer: Style,
    /// The cursor's row where `cursor-line` is on.
    pub cursor_line: Style,
    /// The status line (`ui.statusline`).
    pub statusline: Style,
    /// The prompt line (`ui.prompt`), and its label or prefix
    /// (`ui.prompt.label`, else `ui.prompt`).
    pub prompt: Style,
    pub prompt_label: Style,
    /// A minibuffer list's current row (`ui.minibuffer.selected`, else
    /// `ui.selection`).
    pub minibuffer_selected: Style,
    /// Lines between split views (`ui.separator`).
    pub separator: Style,
    /// The popup (`ui.popup`: hover text, completion), its selected item
    /// (`ui.popup.selected`, else `ui.popup`), and its rounded border
    /// (`ui.popup.border`, else `ui.popup`).
    pub popup: Style,
    pub popup_selected: Style,
    pub popup_border: Style,
    /// Line numbers (`ui.linenr`), and the primary cursor's line's
    /// (`ui.linenr.selected`, else `ui.linenr`; Stage 11a).
    pub linenr: Style,
    pub linenr_selected: Style,
    /// Jump labels over the text (`ui.virtual.jump-label`; Stage 11b-2).
    pub jump_label: Style,
    /// A picker row's characters that match the query (`ui.picker.match`;
    /// Stage 11c-2), drawn over the row's style.
    pub picker_match: Style,
    /// Helix-style inline diagnostic text next to lines (`ui.diagnostic.*`).
    pub diag_error: Style,
    pub diag_warning: Style,
    pub diag_info: Style,
    pub diag_hint: Style,
    /// Toast notification styles (`ui.toast`, `ui.toast.*`).
    pub toast: Style,
    pub toast_info: Style,
    pub toast_success: Style,
    pub toast_warning: Style,
    pub toast_error: Style,
    pub toast_border: Style,
    /// Visual guides (`ui.indent-guide`, `ui.ruler`, `ui.whitespace`).
    pub indent_guide: Style,
    pub ruler: Style,
    pub whitespace: Style,
}

/// The theme: default, built-in preset, plugin, and user layers, resolved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Theme {
    defaults: BTreeMap<String, Style>,
    preset_name: String,
    preset: BTreeMap<String, Style>,
    user: BTreeMap<String, Style>,
    /// Plugins' layers (Stage 13d D4), in the order first set: a later
    /// one wins over an earlier one, the user's over all.
    plugins: Vec<(crate::editor::Owner, BTreeMap<String, Style>)>,
    /// Plugins' base layers: over the defaults, under the preset, so a
    /// look plugin replaces Flash's default colors and `:theme <preset>`
    /// still changes them. In the same order as `plugins`.
    bases: Vec<(crate::editor::Owner, BTreeMap<String, Style>)>,
    ui: UiStyles,
}

/// The `ui.*` scope names the editor uses: those [`UiStyles`] reads, and
/// the decorations `ui.mark`, `ui.compile.error` and `ui.compile.current`
/// (drawn through [`crate::Editor::scope_style`]).
pub const UI_SCOPES: [&str; 82] = [
    "ui.text",
    "ui.selection",
    "ui.selection.primary",
    "ui.cursor",
    "ui.search",
    "ui.yank",
    "ui.cursor-word",
    // Panels and list panes (Stage 13a-1).
    "ui.panel.border",
    "ui.panel.title",
    "ui.panel.footer",
    "ui.cursor-line",
    // Visual guides.
    "ui.indent-guide",
    "ui.ruler",
    "ui.whitespace",
    // The `mark` command's default decoration (Stage 8).
    "ui.mark",
    // The output's error lines, and the current error (Stage 11c-1).
    "ui.compile.error",
    "ui.compile.current",
    "ui.statusline",
    "ui.prompt",
    "ui.separator",
    "ui.popup",
    "ui.popup.selected",
    "ui.popup.border",
    "ui.linenr",
    "ui.linenr.selected",
    "ui.virtual.jump-label",
    "ui.picker.match",
    // The prompt's label or prefix (`M-x `, `Find file: `), and a
    // minibuffer list's current row (the minibuffer layouts).
    "ui.prompt.label",
    "ui.minibuffer.selected",
    // A directory's name in a file list (the explorer).
    "ui.directory",
    // Decorations plugins draw (Stage 13c), through `scope_style`.
    "ui.sign.added",
    "ui.sign.changed",
    "ui.sign.removed",
    "ui.sign.error",
    "ui.sign.warning",
    "ui.virtual-text",
    "ui.line.highlight",
    // Helix-style inline diagnostics next to lines.
    "ui.diagnostic.error",
    "ui.diagnostic.warning",
    "ui.diagnostic.info",
    "ui.diagnostic.hint",
    // Toasts and notifications (Stage 13c D3 + rich levels).
    "ui.toast",
    "ui.toast.info",
    "ui.toast.success",
    "ui.toast.warning",
    "ui.toast.error",
    "ui.toast.border",
    // The todo plugin's words (Stage 13c).
    "ui.todo",
    "ui.todo.fixme",
    "ui.todo.note",
    // The rainbow plugin's brackets, by depth (Stage 13e).
    "ui.rainbow.1",
    "ui.rainbow.2",
    "ui.rainbow.3",
    "ui.rainbow.4",
    "ui.rainbow.5",
    "ui.rainbow.6",
    // Lines an agent changed (Stage 14, agent-files).
    "ui.sign.agent",
    // Markdown in notes (Stage 14, the notes plugin).
    "ui.notes.heading",
    "ui.notes.markup",
    "ui.notes.code",
    "ui.notes.bold",
    "ui.notes.italic",
    "ui.notes.strike",
    "ui.notes.highlight",
    "ui.notes.link",
    "ui.notes.link.missing",
    "ui.notes.tag",
    "ui.notes.quote",
    "ui.notes.done",
    // Mail (Stage 14, the mail plugin).
    "ui.mail.unread",
    "ui.mail.header",
    // Notebook cells (the jupyter plugin).
    "ui.notebook.cell.code",
    "ui.notebook.cell.markdown",
    "ui.notebook.cell.raw",
    "ui.notebook.cell.active",
    "ui.notebook.cell.running",
    "ui.notebook.cell.error",
    "ui.notebook.output",
    "ui.notebook.output.error",
    "ui.notebook.gutter.code",
    "ui.notebook.gutter.markdown",
    "ui.notebook.gutter.active",
];

impl Theme {
    /// The resolved styles.
    pub fn ui(&self) -> &UiStyles {
        &self.ui
    }

    /// Name of the active built-in theme preset (empty or `"default"` for default).
    pub fn preset_name(&self) -> &str {
        if self.preset_name.is_empty() {
            "default"
        } else {
            &self.preset_name
        }
    }

    /// The style of `scope`: the user's entry, else the latest plugin
    /// layer's, else the active preset's, else the latest plugin base
    /// layer's, else the default's.
    pub fn get(&self, scope: &str) -> Option<Style> {
        self.user
            .get(scope)
            .or_else(|| self.plugins.iter().rev().find_map(|(_, l)| l.get(scope)))
            .or_else(|| self.preset.get(scope))
            .or_else(|| self.bases.iter().rev().find_map(|(_, l)| l.get(scope)))
            .or_else(|| self.defaults.get(scope))
            .copied()
    }

    /// Sets the active built-in theme preset layer.
    pub(crate) fn set_preset(&mut self, name: &str, styles: BTreeMap<String, Style>) {
        self.preset_name = name.to_owned();
        self.preset = styles;
        self.resolve();
    }

    /// Replaces `owner`'s layer (Stage 13d D4); an empty one removes it.
    /// A layer set again keeps its place among the others.
    /// `base`: the base layer, under the preset, instead.
    pub(crate) fn set_plugin_layer(
        &mut self,
        owner: crate::editor::Owner,
        styles: BTreeMap<String, Style>,
        base: bool,
    ) {
        let layers = if base {
            &mut self.bases
        } else {
            &mut self.plugins
        };
        let at = layers.iter().position(|(o, _)| *o == owner);
        match (at, styles.is_empty()) {
            (Some(i), true) => {
                layers.remove(i);
            }
            (Some(i), false) => layers[i].1 = styles,
            (None, false) => layers.push((owner, styles)),
            (None, true) => return,
        }
        self.resolve();
    }

    /// Replaces the default layer (`user`: the user layer) as a whole.
    pub(crate) fn set_layer(&mut self, user: bool, styles: BTreeMap<String, Style>) {
        if user {
            self.user = styles;
        } else {
            self.defaults = styles;
        }
        self.resolve();
    }

    fn resolve(&mut self) {
        let get = |name| self.get(name).unwrap_or_default();
        let italic = Style {
            attributes: Attributes::ITALIC,
            ..Style::default()
        };
        let selection = get("ui.selection");
        let toast = get("ui.toast");
        let diag_fallback = |ui_scope, diag_scope| {
            self.get(ui_scope)
                .unwrap_or_else(|| get(diag_scope).patch(italic))
        };
        self.ui = UiStyles {
            text: get("ui.text"),
            selection,
            primary_selection: self.get("ui.selection.primary").unwrap_or(selection),
            cursor: get("ui.cursor"),
            search: get("ui.search"),
            yank: get("ui.yank"),
            cursor_word: get("ui.cursor-word"),
            panel_border: get("ui.panel.border"),
            panel_title: get("ui.panel.title"),
            panel_footer: get("ui.panel.footer"),
            cursor_line: get("ui.cursor-line"),
            statusline: get("ui.statusline"),
            prompt: get("ui.prompt"),
            prompt_label: self.get("ui.prompt.label").unwrap_or_else(|| get("ui.prompt")),
            minibuffer_selected: self.get("ui.minibuffer.selected").unwrap_or(selection),
            separator: get("ui.separator"),
            popup: get("ui.popup"),
            popup_selected: self
                .get("ui.popup.selected")
                .unwrap_or_else(|| get("ui.popup")),
            popup_border: self
                .get("ui.popup.border")
                .unwrap_or_else(|| get("ui.popup")),
            linenr: get("ui.linenr"),
            linenr_selected: self
                .get("ui.linenr.selected")
                .unwrap_or_else(|| get("ui.linenr")),
            jump_label: get("ui.virtual.jump-label"),
            picker_match: get("ui.picker.match"),
            diag_error: diag_fallback("ui.diagnostic.error", "diagnostic.error"),
            diag_warning: diag_fallback("ui.diagnostic.warning", "diagnostic.warning"),
            diag_info: diag_fallback("ui.diagnostic.info", "diagnostic.info"),
            diag_hint: diag_fallback("ui.diagnostic.hint", "diagnostic.hint"),
            toast,
            toast_info: self.get("ui.toast.info").unwrap_or(toast),
            toast_success: self.get("ui.toast.success").unwrap_or(toast),
            toast_warning: self.get("ui.toast.warning").unwrap_or(toast),
            toast_error: self.get("ui.toast.error").unwrap_or(toast),
            toast_border: self
                .get("ui.toast.border")
                .unwrap_or_else(|| get("ui.popup.border")),
            indent_guide: self
                .get("ui.indent-guide")
                .unwrap_or_else(|| get("ui.linenr")),
            ruler: self
                .get("ui.ruler")
                .unwrap_or_else(|| get("ui.cursor-line")),
            whitespace: self
                .get("ui.whitespace")
                .unwrap_or_else(|| get("ui.linenr")),
        };
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Color::Reset => f.write_str("default"),
            Color::Ansi(i) => f.write_str(ANSI_NAMES[usize::from(*i) % 16]),
            Color::Indexed(i) => write!(f, "{i}"),
            Color::Rgb(r, g, b) => write!(f, "#{r:02x}{g:02x}{b:02x}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The yank flash fades (owner, 2026-11-30): RGB colors blend toward
    /// what is under them; other colors and the modifiers go at half way.
    #[test]
    fn a_style_fades_over_another() {
        let over = Style {
            fg: Color::Rgb(255, 255, 255),
            bg: Color::Rgb(200, 100, 0),
            attributes: Attributes::BOLD,
        };
        let under = Style {
            fg: Color::Rgb(0, 0, 0),
            bg: Color::Rgb(0, 100, 200),
            attributes: Attributes::ITALIC,
        };
        assert_eq!(over.faded_over(under, 1.0), under.patch(over));
        assert_eq!(over.faded_over(under, 0.0), under);
        let half = over.faded_over(under, 0.5);
        assert_eq!(half.fg, Color::Rgb(128, 128, 128));
        assert_eq!(half.bg, Color::Rgb(100, 100, 100));
        assert_eq!(half.attributes, Attributes::BOLD | Attributes::ITALIC);
        let late = over.faded_over(under, 0.25);
        assert_eq!(late.bg, Color::Rgb(50, 100, 150));
        assert_eq!(late.attributes, Attributes::ITALIC);
        // Not blendable: the over color until half way, then the under one.
        let ansi = Style {
            bg: Color::Ansi(3),
            ..Style::default()
        };
        assert_eq!(ansi.faded_over(under, 0.6).bg, Color::Ansi(3));
        assert_eq!(ansi.faded_over(under, 0.4).bg, under.bg);
        // Nothing set over: what is under shows through.
        assert_eq!(ansi.faded_over(under, 0.9).fg, under.fg);
        // Over the terminal's own color (unknown): kept, then gone.
        let plain = Style::default();
        assert_eq!(over.faded_over(plain, 0.6).bg, over.bg);
        assert_eq!(over.faded_over(plain, 0.4).bg, Color::Reset);
    }

    #[test]
    fn colors_parse() {
        assert_eq!(Color::parse("default"), Ok(Color::Reset));
        assert_eq!(Color::parse("red"), Ok(Color::Ansi(1)));
        assert_eq!(Color::parse("bright-blue"), Ok(Color::Ansi(12)));
        assert_eq!(Color::parse("gray"), Ok(Color::Ansi(8)));
        assert_eq!(Color::parse("208"), Ok(Color::Indexed(208)));
        assert_eq!(Color::parse("#264F78"), Ok(Color::Rgb(0x26, 0x4f, 0x78)));
        for bad in ["#12345", "#gggggg", "256", "chartreuse", ""] {
            assert!(Color::parse(bad).is_err(), "{bad:?}");
        }
        for c in [
            Color::Reset,
            Color::Ansi(9),
            Color::Indexed(7),
            Color::Rgb(1, 2, 3),
        ] {
            assert_eq!(Color::parse(&c.to_string()), Ok(c));
        }
    }

    #[test]
    fn styles_parse_and_patch() {
        let v: toml::Value = toml::from_str::<toml::Table>(
            "a = { fg = \"red\", bg = \"#000000\", modifiers = [\"bold\", \"underline\"] }\nb = \"reverse dim\"",
        )
        .unwrap()
        .into();
        let a = Style::from_toml(&v["a"]).unwrap();
        assert_eq!(a.fg, Color::Ansi(1));
        assert_eq!(a.bg, Color::Rgb(0, 0, 0));
        assert!(
            a.attributes
                .contains(Attributes::BOLD | Attributes::UNDERLINE)
        );
        let b = Style::from_toml(&v["b"]).unwrap();
        assert!(b.attributes.contains(Attributes::REVERSE | Attributes::DIM));
        let p = a.patch(Style {
            fg: Color::Reset,
            bg: Color::Ansi(4),
            attributes: Attributes::ITALIC,
        });
        assert_eq!((p.fg, p.bg), (Color::Ansi(1), Color::Ansi(4)));
        assert!(p.attributes.contains(Attributes::BOLD | Attributes::ITALIC));
        for bad in ["blink", "{ fg = 3 }", "{ color = \"red\" }", "[1]"] {
            let v: toml::Value = toml::from_str::<toml::Table>(&format!(
                "x = {}",
                if bad.starts_with('{') || bad.starts_with('[') {
                    bad.to_owned()
                } else {
                    format!("{bad:?}")
                }
            ))
            .unwrap()
            .into();
            assert!(Style::from_toml(&v["x"]).is_err(), "{bad}");
        }
    }

    #[test]
    fn user_entries_replace_defaults_and_primary_falls_back() {
        let mut theme = Theme::default();
        let reverse = Style {
            attributes: Attributes::REVERSE,
            ..Style::default()
        };
        theme.set_layer(false, [("ui.selection".to_owned(), reverse)].into());
        assert_eq!(theme.ui().primary_selection, reverse);
        let blue = Style {
            bg: Color::Ansi(4),
            ..Style::default()
        };
        theme.set_layer(true, [("ui.selection".to_owned(), blue)].into());
        assert_eq!(theme.ui().selection, blue);
        assert_eq!(theme.ui().primary_selection, blue);
        theme.set_layer(true, BTreeMap::new());
        assert_eq!(theme.ui().selection, reverse);
    }

    #[test]
    fn preset_sits_between_defaults_and_user_overrides() {
        let mut theme = Theme::default();
        let default_style = Style {
            fg: Color::Ansi(7),
            ..Style::default()
        };
        let preset_style = Style {
            fg: Color::Rgb(0x7a, 0xa2, 0xf7),
            ..Style::default()
        };
        let user_style = Style {
            fg: Color::Rgb(0xff, 0x00, 0x80),
            ..Style::default()
        };
        theme.set_layer(false, [("ui.text".to_owned(), default_style)].into());
        assert_eq!(theme.ui().text, default_style);
        theme.set_preset("tokyo-night", [("ui.text".to_owned(), preset_style)].into());
        assert_eq!(theme.preset_name(), "tokyo-night");
        assert_eq!(theme.ui().text, preset_style);
        theme.set_layer(true, [("ui.text".to_owned(), user_style)].into());
        assert_eq!(theme.ui().text, user_style);
    }
}
