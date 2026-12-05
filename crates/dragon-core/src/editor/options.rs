//! The typed option registry (PLAN 2.11).
//!
//! Every tunable is a registered option with a name, an owner, a kind, and
//! a default. A value resolves through scopes, most specific first: view,
//! document, global, default. (PLAN's language scope arrives with
//! languages in Stage 9.) Reading an option on the hot path is a field
//! read: the editor resolves the options it needs into each view's
//! [`ViewOptions`] whenever any option value changes, never per key.

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroU8;
use std::sync::Arc;

use slotmap::SecondaryMap;

use super::ids::{DocumentId, ViewId};
use super::owner::Owner;
use super::slots::{SlotKey, Slots};

/// A registered option. A removed option's ID stays invalid: its slot is
/// reused under a new generation (DECISIONS 123).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OptionId(pub(crate) SlotKey);

impl OptionId {
    /// The ID at `index`, generation 0 (built-ins; tests).
    pub(crate) const fn at(index: u32) -> OptionId {
        OptionId(SlotKey::builtin(index))
    }

    pub const TAB_WIDTH: OptionId = OptionId::at(0);
    pub const UNDO_GROUP_PAUSE_MS: OptionId = OptionId::at(1);
    pub const SEQUENCE_TIMEOUT_MS: OptionId = OptionId::at(2);
    pub const NORMAL_MIN_GRAPHEME: OptionId = OptionId::at(3);
    pub const DEFAULT_LINE_ENDING: OptionId = OptionId::at(4);
    pub const UNDO_GROUP_MAX_BYTES: OptionId = OptionId::at(5);
    pub const KITTY_KEYBOARD: OptionId = OptionId::at(6);
    pub const SOFT_WRAP: OptionId = OptionId::at(7);
    pub const STATUS_LATENCY: OptionId = OptionId::at(8);
    pub const SYNTAX: OptionId = OptionId::at(9);
    pub const SYNTAX_MAX_BYTES: OptionId = OptionId::at(10);
    pub const LSP: OptionId = OptionId::at(11);
    pub const LINE_NUMBERS: OptionId = OptionId::at(12);
    pub const AUTO_COMPLETION: OptionId = OptionId::at(13);
    pub const AUTO_COMPLETION_DELAY_MS: OptionId = OptionId::at(14);
    pub const AUTO_PAIRS: OptionId = OptionId::at(15);
    /// The plugin limits (Stage 12c, DECISIONS 143): global only, read by
    /// the frontend's plugin host.
    pub const PLUGIN_MEMORY_MIB: OptionId = OptionId::at(16);
    pub const PLUGIN_COMMAND_MS: OptionId = OptionId::at(17);
    pub const PLUGIN_HOOK_MS: OptionId = OptionId::at(18);
    /// The key that unloads every plugin, past their keys, modes and hooks
    /// (owner review of 12c).
    pub const PLUGIN_RECOVERY_KEY: OptionId = OptionId::at(19);
    /// The cursor word's other occurrences show after a pause (owner
    /// request 2026-11-29).
    pub const CURSOR_WORD: OptionId = OptionId::at(20);
    /// The cursor's row is drawn in `ui.cursor-line` (Stage 13a-1; list
    /// panes turn it on).
    pub const CURSOR_LINE: OptionId = OptionId::at(21);
    /// The sign column: auto (while the document has signs), yes, no
    /// (Stage 13c).
    pub const SIGN_COLUMN: OptionId = OptionId::at(22);
    /// How long a key sequence is pending before hooks are told to show
    /// it (Stage 13c, which-key).
    pub const WHICH_KEY_MS: OptionId = OptionId::at(23);
    /// New lines keep the indent, brackets add and remove a level, Tab
    /// and Backspace go by indent stops (owner request 2026-11-30,
    /// DECISIONS 165).
    pub const AUTO_INDENT: OptionId = OptionId::at(24);
    /// Command-line presentation: auto, noice, flow, or classic.
    pub const CMDLINE_STYLE: OptionId = OptionId::at(25);
    /// Floating command-line placement: center, top-right, top, or bottom.
    pub const CMDLINE_POSITION: OptionId = OptionId::at(26);
    /// Command-line popup border: rounded, single, double, heavy, or none.
    pub const CMDLINE_BORDER: OptionId = OptionId::at(27);
    /// Show live command/option suggestions while typing in the command line.
    pub const CMDLINE_SUGGESTIONS: OptionId = OptionId::at(28);
    /// The GUI's font family; empty: the system's monospace font.
    pub const GUI_FONT: OptionId = OptionId::at(29);
    /// The GUI's font size in logical pixels.
    pub const GUI_FONT_SIZE: OptionId = OptionId::at(30);
    /// Built-in color theme preset name.
    pub const THEME: OptionId = OptionId::at(31);
    /// Helix-style inline diagnostics next to lines: off, cursor-line, or all.
    pub const INLINE_DIAGNOSTICS: OptionId = OptionId::at(32);
    /// Minimum severity shown inline on the cursor line: hint, info, warning, error.
    pub const INLINE_DIAGNOSTICS_SEVERITY: OptionId = OptionId::at(33);
    /// Minimum severity shown inline on non-cursor lines: disable, error, warning, info, hint.
    pub const INLINE_DIAGNOSTICS_OTHER_LINES: OptionId = OptionId::at(34);
    /// Maximum display width of an inline diagnostic message.
    pub const INLINE_DIAGNOSTICS_MAX_LEN: OptionId = OptionId::at(35);
    /// Prefix style for inline diagnostics: helix, icons, minimal, or ascii.
    pub const INLINE_DIAGNOSTICS_PREFIX: OptionId = OptionId::at(36);
    /// Show severity signs in the gutter for lines with LSP diagnostics.
    pub const DIAGNOSTIC_SIGNS: OptionId = OptionId::at(37);
    /// Toast notification screen placement.
    pub const TOAST_POSITION: OptionId = OptionId::at(38);
    /// Toast notification border style.
    pub const TOAST_BORDER: OptionId = OptionId::at(39);
    /// Show severity icons inside toast notifications: auto, on, or off.
    pub const TOAST_ICONS: OptionId = OptionId::at(40);
    /// Default toast lifetime in milliseconds.
    pub const TOAST_TIMEOUT_MS: OptionId = OptionId::at(41);
    /// Maximum simultaneous toasts shown at once.
    pub const TOAST_MAX: OptionId = OptionId::at(42);
    /// Notification routing mode: toasts, statusline, all, or off.
    pub const NOTIFICATIONS: OptionId = OptionId::at(43);
    /// Minimum context lines kept above and below the cursor when scrolling.
    pub const SCROLLOFF: OptionId = OptionId::at(44);
    /// Vertical ruler column (0 disables).
    pub const COLOR_COLUMN: OptionId = OptionId::at(45);
    /// Draw vertical indent guides in leading whitespace.
    pub const INDENT_GUIDES: OptionId = OptionId::at(46);
    /// Render visible whitespace characters: none, trailing, or all.
    pub const RENDER_WHITESPACE: OptionId = OptionId::at(47);
    /// Hover and completion popup border style.
    pub const POPUP_BORDER: OptionId = OptionId::at(48);
    /// Show compact LSP diagnostic error/warning counts on the status line.
    pub const STATUSLINE_DIAGNOSTICS: OptionId = OptionId::at(49);
    /// Separator glyph between status-line segments.
    pub const STATUSLINE_SEPARATOR: OptionId = OptionId::at(50);
    /// Enable Neovide-style smooth cursor animation in the GUI.
    pub const GUI_CURSOR_ANIMATION: OptionId = OptionId::at(51);
    /// Look of the picker overlay, including the command palette.
    pub const PICKER_STYLE: OptionId = OptionId::at(52);
    /// How long a lone `esc` waits in the terminal mode before it is
    /// sent (it may be `esc esc`); other sequences there keep
    /// `sequence-timeout-ms` (DECISIONS 174).
    pub const TERMINAL_ESC_TIMEOUT_MS: OptionId = OptionId::at(53);
    /// Options only the user sets: plugins cannot raise their own limits
    /// or take the way out away.
    pub const USER_ONLY: [OptionId; 4] = [
        OptionId::PLUGIN_MEMORY_MIB,
        OptionId::PLUGIN_COMMAND_MS,
        OptionId::PLUGIN_HOOK_MS,
        OptionId::PLUGIN_RECOVERY_KEY,
    ];
}

/// What values an option takes. Kinds own their data, so an option
/// registered at run time (a plugin's) needs nothing `'static`
/// (DECISIONS 124).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionKind {
    Bool,
    /// An integer in `min..=max`.
    Int {
        min: i64,
        max: i64,
    },
    /// One of these names, stored as its index.
    Choice(Arc<[Box<str>]>),
    /// Text of at most `max_len` bytes.
    Str {
        max_len: usize,
    },
}

impl OptionKind {
    /// A [`OptionKind::Choice`] of copies of `names`.
    pub fn choice(names: &[&str]) -> OptionKind {
        OptionKind::Choice(names.iter().map(|&n| Box::from(n)).collect())
    }
}

/// An option value. A `Choice` holds the index of the chosen name. Cloning
/// is a copy, or a reference count for `Str`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionValue {
    Bool(bool),
    Int(i64),
    Choice(u16),
    Str(Arc<str>),
}

/// Command-line presentation style (`cmdline-style`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CmdlineStyle {
    /// Zed for `:`, frontend default for other prompts.
    #[default]
    Auto,
    /// Floating Noice.nvim-style popup card with border and attached suggestions.
    Noice,
    /// Flow Control-style wide top-anchored command palette with live dropdown.
    Flow,
    /// Classic one-line bottom command bar.
    Classic,
    /// Compact top-centered command palette.
    Zed,
    /// Borderless bottom-docked input with suggestions above.
    Minimal,
}

/// Floating command-line position (`cmdline-position`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CmdlinePosition {
    #[default]
    Center,
    TopRight,
    Top,
    Bottom,
}

/// Popup / command-line border style (`cmdline-border`, `popup-border`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CmdlineBorder {
    #[default]
    Rounded,
    Single,
    Double,
    Heavy,
    None,
}

/// Helix-style inline diagnostics display mode (`inline-diagnostics`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InlineDiagnosticsMode {
    Off,
    CursorLine,
    #[default]
    All,
}

/// Prefix decoration for inline diagnostic messages (`inline-diagnostics-prefix`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InlineDiagnosticsPrefix {
    #[default]
    Helix,
    Icons,
    Minimal,
    Ascii,
}

/// Toast notification placement (`toast-position`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToastPosition {
    #[default]
    BottomRight,
    TopRight,
    TopLeft,
    BottomLeft,
    TopCenter,
}

/// Toast notification border style (`toast-border`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToastBorder {
    #[default]
    Auto,
    Rounded,
    Single,
    Double,
    Heavy,
    None,
}

/// Toast icon display mode (`toast-icons`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToastIcons {
    #[default]
    Auto,
    On,
    Off,
}

/// Notification routing mode (`notifications`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NotificationMode {
    #[default]
    Toasts,
    Statusline,
    All,
    Off,
}

/// Visible whitespace rendering mode (`render-whitespace`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RenderWhitespace {
    #[default]
    None,
    Trailing,
    All,
}

/// Statusline segment separator style (`statusline-separator`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StatuslineSeparator {
    #[default]
    Plain,
    Pipe,
    Dot,
    Arrow,
}

impl StatuslineSeparator {
    pub fn as_str(self) -> &'static str {
        match self {
            StatuslineSeparator::Plain => "  ",
            StatuslineSeparator::Pipe => " │ ",
            StatuslineSeparator::Dot => " · ",
            StatuslineSeparator::Arrow => " › ",
        }
    }
}

/// Where a value is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    View(ViewId),
    Document(DocumentId),
    Global,
}

/// The built-in options a view reads on the hot path, resolved for that
/// view (view, then its document, then global, then default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewOptions {
    pub tab_width: NonZeroU8,
    pub sequence_timeout_ms: u64,
    /// A pending `esc` in the terminal mode (DECISIONS 174).
    pub terminal_esc_timeout_ms: u64,
    pub normal_min_grapheme: bool,
    pub soft_wrap: bool,
    pub line_numbers: super::gutter::LineNumbers,
    pub cursor_line: bool,
    pub sign_column: super::gutter::SignColumn,
    pub scrolloff: u8,
    pub color_column: u16,
    pub indent_guides: bool,
    pub render_whitespace: RenderWhitespace,
    pub inline_diagnostics: InlineDiagnosticsMode,
    pub diagnostic_signs: bool,
}

impl Default for ViewOptions {
    fn default() -> Self {
        ViewOptions {
            tab_width: NonZeroU8::new(4).unwrap(),
            sequence_timeout_ms: 1000,
            terminal_esc_timeout_ms: 200,
            normal_min_grapheme: true,
            soft_wrap: false,
            line_numbers: super::gutter::LineNumbers::Off,
            cursor_line: false,
            sign_column: super::gutter::SignColumn::Auto,
            scrolloff: 0,
            color_column: 0,
            indent_guides: false,
            render_whitespace: RenderWhitespace::None,
            inline_diagnostics: InlineDiagnosticsMode::All,
            diagnostic_signs: true,
        }
    }
}

/// Error from registering, setting, or parsing an option.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OptionError {
    /// No live option has this name or ID.
    Unknown(String),
    /// A live option already has this name.
    Duplicate(String),
    /// The value does not fit the option's kind.
    Invalid { name: String, reason: String },
    /// The view or document of the scope does not exist.
    NoSuchScope,
    /// The owner was removed (DECISIONS 122).
    Retired(Owner),
    /// The user's alone: a plugin's limits and the recovery key (owner
    /// review of 12c).
    UserOnly(String),
}

impl fmt::Display for OptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OptionError::Unknown(name) => write!(f, "unknown option {name:?}"),
            OptionError::Duplicate(name) => write!(f, "option {name:?} already exists"),
            OptionError::Invalid { name, reason } => write!(f, "option {name}: {reason}"),
            OptionError::NoSuchScope => write!(f, "no such view or document"),
            OptionError::Retired(o) => write!(f, "owner {} was removed", o.get()),
            OptionError::UserOnly(name) => {
                write!(f, "option {name} is the user's: plugins cannot set it")
            }
        }
    }
}

impl std::error::Error for OptionError {}

#[derive(Debug, Clone)]
struct Def {
    name: String,
    owner: Owner,
    doc: String,
    kind: OptionKind,
    default: OptionValue,
    global: Option<OptionValue>,
    /// Whether `global` was set by the user config (a reload replaces it)
    /// rather than at runtime (`:set`, a plugin: kept; Stage 10b #8).
    global_from_config: bool,
}

/// One option as listed by [`Options::iter`].
#[derive(Debug, Clone, Copy)]
pub struct OptionInfo<'a> {
    pub id: OptionId,
    pub name: &'a str,
    pub owner: Owner,
    pub doc: &'a str,
    pub kind: &'a OptionKind,
    pub default: &'a OptionValue,
}

/// The registry and every scope's values.
#[derive(Debug, Clone, Default)]
pub struct Options {
    defs: Slots<Def>,
    by_name: HashMap<String, OptionId>,
    views: SecondaryMap<ViewId, Vec<(OptionId, OptionValue)>>,
    documents: SecondaryMap<DocumentId, Vec<(OptionId, OptionValue)>>,
}

impl Options {
    /// The registry with the built-in options (owner [`Owner::BUILTIN`]),
    /// at the IDs of the `OptionId` constants.
    pub(crate) fn with_builtins() -> Options {
        let mut o = Options::default();
        let builtins: [(&str, &str, OptionKind, OptionValue); 54] = [
            (
                "tab-width",
                "Columns per tab stop.",
                OptionKind::Int { min: 1, max: 255 },
                OptionValue::Int(4),
            ),
            (
                "undo-group-pause-ms",
                "Typing after a pause this long starts a new undo step.",
                OptionKind::Int {
                    min: 0,
                    max: 60_000,
                },
                OptionValue::Int(1000),
            ),
            (
                "sequence-timeout-ms",
                "A key arriving this long after a pending key starts a new sequence.",
                OptionKind::Int {
                    min: 0,
                    max: 60_000,
                },
                OptionValue::Int(1000),
            ),
            (
                "normal-min-grapheme",
                "Normal and extend mode keep every selection at least one grapheme wide.",
                OptionKind::Bool,
                OptionValue::Bool(true),
            ),
            (
                "default-line-ending",
                "Line ending of new documents.",
                OptionKind::choice(&["lf", "crlf"]),
                OptionValue::Choice(0),
            ),
            (
                "undo-group-max-bytes",
                "Typing that has inserted and deleted this many bytes starts a new undo step (0: every edit is its own step).",
                OptionKind::Int {
                    min: 0,
                    max: 1 << 30,
                },
                OptionValue::Int(64 * 1024),
            ),
            (
                "kitty-keyboard",
                "Ask the terminal for unambiguous escape codes (kitty keyboard protocol), so a split escape sequence is never read as Esc and keys.",
                OptionKind::Bool,
                OptionValue::Bool(true),
            ),
            (
                "soft-wrap",
                "Wrap long lines at the view's width (at a space if one fits) instead of scrolling sideways.",
                OptionKind::Bool,
                OptionValue::Bool(false),
            ),
            (
                "status-latency",
                "Show the last key's latency (read to flush) on the status line.",
                OptionKind::Bool,
                OptionValue::Bool(false),
            ),
            (
                "syntax",
                "Parse documents in their detected language and highlight them (off: no parsing at all).",
                OptionKind::Bool,
                OptionValue::Bool(true),
            ),
            (
                "syntax-max-bytes",
                "Documents larger than this many bytes are not parsed (a syntax tree takes about 35 bytes per byte of text).",
                OptionKind::Int {
                    min: 0,
                    max: i64::MAX,
                },
                OptionValue::Int(8 << 20),
            ),
            (
                "lsp",
                "Start the language servers configured for documents' languages ([language-server.<name>], [languages.<name>]).",
                OptionKind::Bool,
                OptionValue::Bool(false),
            ),
            (
                "line-numbers",
                "Line numbers in a column left of the text: off, absolute, or relative (distance in file lines from the primary cursor's line, which shows its own number). Hidden in a view too narrow to keep 8 text columns.",
                OptionKind::choice(&["off", "absolute", "relative"]),
                OptionValue::Choice(0),
            ),
            (
                "auto-completion",
                "In insert mode, ask the language server for completions after a typing pause (auto-completion-delay-ms) once two word characters are before the cursor; C-space and C-x ask at once either way.",
                OptionKind::Bool,
                OptionValue::Bool(false),
            ),
            (
                "auto-completion-delay-ms",
                "The typing pause before auto-completion asks.",
                OptionKind::Int {
                    min: 0,
                    max: 60_000,
                },
                OptionValue::Int(250),
            ),
            (
                "auto-pairs",
                "Pair brackets and quotes while typing in insert mode.",
                OptionKind::Bool,
                OptionValue::Bool(false),
            ),
            (
                "plugin-memory-mib",
                "The plugin VM's heap, for every plugin together, in MiB.",
                OptionKind::Int { min: 1, max: 1024 },
                OptionValue::Int(16),
            ),
            (
                "plugin-command-ms",
                "How long a plugin command or load may run before it is interrupted.",
                OptionKind::Int {
                    min: 1,
                    max: 10_000,
                },
                OptionValue::Int(50),
            ),
            (
                "plugin-hook-ms",
                "How long one call of a plugin's event hook may run.",
                OptionKind::Int { min: 1, max: 1000 },
                OptionValue::Int(1),
            ),
            (
                "plugin-recovery-key",
                "The key that unloads every plugin, whatever their keys and modes.",
                OptionKind::Str { max_len: 32 },
                OptionValue::Str("C-A-p".into()),
            ),
            (
                "cursor-word",
                "In normal mode, once the cursor rests on a word for a moment, mark the word's other whole-word occurrences on screen (ui.cursor-word).",
                OptionKind::Bool,
                OptionValue::Bool(true),
            ),
            (
                "cursor-line",
                "Draw the row of the primary cursor in ui.cursor-line.",
                OptionKind::Bool,
                OptionValue::Bool(false),
            ),
            (
                "sign-column",
                "The two-cell sign column left of the line numbers: auto (while the document has signs, from plugins such as git, or a language server attached with diagnostic-signs on), yes, or no.",
                OptionKind::choice(&["auto", "yes", "no"]),
                OptionValue::Choice(0),
            ),
            (
                "which-key-ms",
                "How long a key sequence is pending before plugins (which-key) are told to show what may follow it.",
                OptionKind::Int {
                    min: 0,
                    max: 60_000,
                },
                OptionValue::Int(500),
            ),
            (
                "auto-indent",
                "In insert mode, a new line keeps its line's indent (one level more after an opening bracket), a typed closing bracket takes its opener's indent, and Tab and Backspace go by indent levels. The level is the file's (detected), else tab-width spaces.",
                OptionKind::Bool,
                OptionValue::Bool(true),
            ),
            (
                "cmdline-style",
                "Command-line look: auto, zed (compact top panel), minimal (borderless bottom), noice, flow, or classic.",
                OptionKind::choice(&["auto", "noice", "flow", "classic", "zed", "minimal"]),
                OptionValue::Choice(0),
            ),
            (
                "cmdline-position",
                "Where a floating command-line popup appears: center, top-right, top, or bottom.",
                OptionKind::choice(&["center", "top-right", "top", "bottom"]),
                OptionValue::Choice(0),
            ),
            (
                "cmdline-border",
                "Border style of the command-line popup: rounded, single, double, heavy, or none.",
                OptionKind::choice(&["rounded", "single", "double", "heavy", "none"]),
                OptionValue::Choice(0),
            ),
            (
                "cmdline-suggestions",
                "Show live command and option suggestions while typing in the command line.",
                OptionKind::Bool,
                OptionValue::Bool(true),
            ),
            (
                "gui-font",
                "The GUI's font family (as fc-list names it); empty: the system's monospace font. dragon-gui --font overrides it.",
                OptionKind::Str { max_len: 256 },
                OptionValue::Str("".into()),
            ),
            (
                "gui-font-size",
                "The GUI's font size in logical pixels; Ctrl + and Ctrl - zoom from it. dragon-gui --font-size overrides it.",
                OptionKind::Int { min: 8, max: 48 },
                OptionValue::Int(15),
            ),
            (
                "theme",
                "Built-in color theme preset (user [theme] entries override individual scopes).",
                OptionKind::choice(&crate::themes::BUILTIN_THEMES),
                OptionValue::Choice(0),
            ),
            (
                "inline-diagnostics",
                "Show Helix-style inline diagnostic messages next to lines: off, cursor-line, or all.",
                OptionKind::choice(&["off", "cursor-line", "all"]),
                OptionValue::Choice(2),
            ),
            (
                "inline-diagnostics-severity",
                "Minimum severity for inline diagnostics on the cursor line: hint, info, warning, or error.",
                OptionKind::choice(&["hint", "info", "warning", "error"]),
                OptionValue::Choice(0),
            ),
            (
                "inline-diagnostics-other-lines",
                "Minimum severity for inline diagnostics on non-cursor lines: disable, error, warning, info, or hint.",
                OptionKind::choice(&["disable", "error", "warning", "info", "hint"]),
                OptionValue::Choice(2),
            ),
            (
                "inline-diagnostics-max-len",
                "Maximum display columns for an inline diagnostic message before truncation.",
                OptionKind::Int { min: 20, max: 240 },
                OptionValue::Int(80),
            ),
            (
                "inline-diagnostics-prefix",
                "Prefix decoration for inline diagnostics: helix (■/▲/●/◆), icons (✖/▲/ℹ/✦), minimal (│), or ascii (E:/W:/I:/H:).",
                OptionKind::choice(&["helix", "icons", "minimal", "ascii"]),
                OptionValue::Choice(0),
            ),
            (
                "diagnostic-signs",
                "Show severity signs in the gutter for lines with LSP diagnostics.",
                OptionKind::Bool,
                OptionValue::Bool(true),
            ),
            (
                "toast-position",
                "Screen placement for toast notifications: bottom-right, top-right, top-left, bottom-left, or top-center.",
                OptionKind::choice(&[
                    "bottom-right",
                    "top-right",
                    "top-left",
                    "bottom-left",
                    "top-center",
                ]),
                OptionValue::Choice(0),
            ),
            (
                "toast-border",
                "Border style for toast notifications: auto, rounded, single, double, heavy, or none.",
                OptionKind::choice(&["auto", "rounded", "single", "double", "heavy", "none"]),
                OptionValue::Choice(0),
            ),
            (
                "toast-icons",
                "Show severity icons inside toast notifications: auto, on, or off.",
                OptionKind::choice(&["auto", "on", "off"]),
                OptionValue::Choice(0),
            ),
            (
                "toast-timeout-ms",
                "Default duration in milliseconds before a toast notification fades out.",
                OptionKind::Int {
                    min: 500,
                    max: 60_000,
                },
                OptionValue::Int(3000),
            ),
            (
                "toast-max",
                "Maximum number of toast notifications displayed simultaneously.",
                OptionKind::Int { min: 1, max: 10 },
                OptionValue::Int(3),
            ),
            (
                "notifications",
                "Where built-in notifications appear: toasts, statusline, all, or off.",
                OptionKind::choice(&["toasts", "statusline", "all", "off"]),
                OptionValue::Choice(0),
            ),
            (
                "scrolloff",
                "Minimum lines kept visible above and below the cursor when scrolling.",
                OptionKind::Int { min: 0, max: 50 },
                OptionValue::Int(0),
            ),
            (
                "color-column",
                "Column at which to draw a vertical ruler guide in ui.ruler (0 disables).",
                OptionKind::Int { min: 0, max: 300 },
                OptionValue::Int(0),
            ),
            (
                "indent-guides",
                "Draw subtle vertical indent guides (│) in leading whitespace.",
                OptionKind::Bool,
                OptionValue::Bool(false),
            ),
            (
                "render-whitespace",
                "Render visible whitespace symbols (· for spaces, → for tabs): none, trailing, or all.",
                OptionKind::choice(&["none", "trailing", "all"]),
                OptionValue::Choice(0),
            ),
            (
                "popup-border",
                "Border style for hover and completion popups: rounded, single, double, heavy, or none.",
                OptionKind::choice(&["rounded", "single", "double", "heavy", "none"]),
                OptionValue::Choice(0),
            ),
            (
                "statusline-diagnostics",
                "Show compact LSP error and warning counts on the status line when non-zero.",
                OptionKind::Bool,
                OptionValue::Bool(true),
            ),
            (
                "statusline-separator",
                "Separator between status-line segments: plain, pipe (│), dot (·), or arrow (›).",
                OptionKind::choice(&["plain", "pipe", "dot", "arrow"]),
                OptionValue::Choice(0),
            ),
            (
                "gui-cursor-animation",
                "Enable Neovide-style smooth cursor spring animation in dragon-gui.",
                OptionKind::Bool,
                OptionValue::Bool(true),
            ),
            (
                "picker-style",
                "Look of pickers and the command palette: classic or zed.",
                OptionKind::choice(&["classic", "zed"]),
                OptionValue::Choice(0),
            ),
            (
                "terminal-esc-timeout-ms",
                "In a terminal pane, a lone esc reaches the program after this long (esc esc leaves).",
                OptionKind::Int {
                    min: 0,
                    max: 60_000,
                },
                OptionValue::Int(200),
            ),
        ];
        for (i, (name, doc, kind, default)) in builtins.into_iter().enumerate() {
            let id = o.register(name, Owner::BUILTIN, doc, kind, default);
            debug_assert_eq!(id, Ok(OptionId::at(i as u32)));
        }
        o
    }

    /// Registers an option. Fails if the name is taken or the default does
    /// not fit `kind`.
    pub fn register(
        &mut self,
        name: &str,
        owner: Owner,
        doc: &str,
        kind: OptionKind,
        default: OptionValue,
    ) -> Result<OptionId, OptionError> {
        if self.by_name.contains_key(name) {
            return Err(OptionError::Duplicate(name.to_owned()));
        }
        check(name, &kind, &default)?;
        let id = OptionId(
            self.defs
                .insert(Def {
                    name: name.to_owned(),
                    owner,
                    doc: doc.to_owned(),
                    kind,
                    default,
                    global: None,
                    global_from_config: false,
                })
                .ok_or_else(|| OptionError::Invalid {
                    name: name.to_owned(),
                    reason: "too many options".to_owned(),
                })?,
        );
        self.by_name.insert(name.to_owned(), id);
        Ok(id)
    }

    /// Removes an option and every value set for it.
    pub fn remove(&mut self, id: OptionId) -> Result<(), OptionError> {
        let def = self
            .defs
            .remove(id.0)
            .ok_or_else(|| OptionError::Unknown(format!("#{}", id.0.index)))?;
        self.by_name.remove(&def.name);
        for values in self.views.values_mut().chain(self.documents.values_mut()) {
            values.retain(|(o, _)| *o != id);
        }
        Ok(())
    }

    /// Removes every option registered by `owner`.
    pub fn remove_owner(&mut self, owner: Owner) {
        let ids: Vec<OptionId> = self
            .iter()
            .filter(|o| o.owner == owner)
            .map(|o| o.id)
            .collect();
        for id in ids {
            let _ = self.remove(id);
        }
    }

    pub fn id(&self, name: &str) -> Option<OptionId> {
        self.by_name.get(name).copied()
    }

    fn def(&self, id: OptionId) -> Result<&Def, OptionError> {
        self.defs
            .get(id.0)
            .ok_or_else(|| OptionError::Unknown(format!("#{}", id.0.index)))
    }

    pub fn info(&self, id: OptionId) -> Option<OptionInfo<'_>> {
        let d = self.def(id).ok()?;
        Some(OptionInfo {
            id,
            name: &d.name,
            owner: d.owner,
            doc: &d.doc,
            kind: &d.kind,
            default: &d.default,
        })
    }

    /// Every live option, by slot: the built-ins in registration order,
    /// then the rest (a removed option's slot is reused).
    pub fn iter(&self) -> impl Iterator<Item = OptionInfo<'_>> {
        self.defs.iter().map(|(key, d)| OptionInfo {
            id: OptionId(key),
            name: &d.name,
            owner: d.owner,
            doc: &d.doc,
            kind: &d.kind,
            default: &d.default,
        })
    }

    /// Slots in use or free (bounded by the most options live at once).
    pub(crate) fn capacity(&self) -> usize {
        self.defs.capacity()
    }

    /// Parses `text` as a value of option `id`: `true`/`false`/`on`/`off`
    /// for booleans, a decimal integer, or one of the choice names.
    pub fn parse(&self, id: OptionId, text: &str) -> Result<OptionValue, OptionError> {
        let d = self.def(id)?;
        let invalid = |reason: String| OptionError::Invalid {
            name: d.name.clone(),
            reason,
        };
        let value = match &d.kind {
            OptionKind::Bool => match text {
                "true" | "on" | "yes" => OptionValue::Bool(true),
                "false" | "off" | "no" => OptionValue::Bool(false),
                _ => return Err(invalid(format!("expected true or false, got {text:?}"))),
            },
            OptionKind::Int { .. } => OptionValue::Int(
                text.parse()
                    .map_err(|_| invalid(format!("expected an integer, got {text:?}")))?,
            ),
            OptionKind::Choice(names) => OptionValue::Choice(
                names
                    .iter()
                    .position(|n| **n == *text)
                    .and_then(|i| u16::try_from(i).ok())
                    .ok_or_else(|| invalid(format!("expected one of {names:?}, got {text:?}")))?,
            ),
            OptionKind::Str { .. } => OptionValue::Str(text.into()),
        };
        check(&d.name, &d.kind, &value)?;
        Ok(value)
    }

    /// Writes `value` at `scope`. The caller checks that the scope's view
    /// or document exists.
    pub(crate) fn set(
        &mut self,
        scope: Scope,
        id: OptionId,
        value: OptionValue,
    ) -> Result<(), OptionError> {
        let d = self.def(id)?;
        check(&d.name, &d.kind, &value)?;
        let slot = match scope {
            Scope::Global => {
                if let Some(d) = self.defs.get_mut(id.0) {
                    d.global = Some(value);
                    d.global_from_config = false;
                }
                return Ok(());
            }
            Scope::View(v) => entry(&mut self.views, v),
            Scope::Document(d) => entry(&mut self.documents, d),
        }
        .ok_or(OptionError::NoSuchScope)?;
        match slot.iter_mut().find(|(o, _)| *o == id) {
            Some((_, v)) => *v = value,
            None => slot.push((id, value)),
        }
        Ok(())
    }

    /// Removes the value set at `scope`, so the next scope applies.
    pub(crate) fn unset(&mut self, scope: Scope, id: OptionId) -> Result<(), OptionError> {
        self.def(id)?;
        match scope {
            Scope::Global => {
                if let Some(d) = self.defs.get_mut(id.0) {
                    d.global = None;
                    d.global_from_config = false;
                }
            }
            Scope::View(v) => {
                if let Some(values) = self.views.get_mut(v) {
                    values.retain(|(o, _)| *o != id);
                }
            }
            Scope::Document(d) => {
                if let Some(values) = self.documents.get_mut(d) {
                    values.retain(|(o, _)| *o != id);
                }
            }
        }
        Ok(())
    }

    /// Changes the default of `id` (the default config's `[options]`).
    pub(crate) fn set_default(
        &mut self,
        id: OptionId,
        value: OptionValue,
    ) -> Result<(), OptionError> {
        let d = self.def(id)?;
        check(&d.name, &d.kind, &value)?;
        if let Some(d) = self.defs.get_mut(id.0) {
            d.default = value;
        }
        Ok(())
    }

    /// Sets the global value of `id` from the user config: like
    /// [`set`](Self::set) at [`Scope::Global`], but the next reload
    /// replaces it ([`unset_config_globals`](Self::unset_config_globals)).
    pub(crate) fn set_from_config(
        &mut self,
        id: OptionId,
        value: OptionValue,
    ) -> Result<(), OptionError> {
        self.set(Scope::Global, id, value)?;
        if let Some(d) = self.defs.get_mut(id.0) {
            d.global_from_config = true;
        }
        Ok(())
    }

    /// Clears the global values the user config set (a reload replaces
    /// them); values set at runtime stay.
    pub(crate) fn unset_config_globals(&mut self) {
        for d in self.defs.values_mut() {
            if d.global_from_config {
                d.global = None;
                d.global_from_config = false;
            }
        }
    }

    /// Gives view `to` a copy of the values set at view `from` (a split
    /// starts with the options of the view it splits).
    pub(crate) fn copy_view(&mut self, from: ViewId, to: ViewId) {
        let values = self.views.get(from).cloned().unwrap_or_default();
        if let Some(slot) = entry(&mut self.views, to) {
            *slot = values;
        }
    }

    /// Forgets a closed view's or document's values.
    pub(crate) fn forget_view(&mut self, view: ViewId) {
        self.views.remove(view);
    }

    pub(crate) fn forget_document(&mut self, doc: DocumentId) {
        self.documents.remove(doc);
    }

    /// The value of `id` for `view` showing `doc`: view, document, global,
    /// default. `None` for an unknown option.
    pub fn get(
        &self,
        id: OptionId,
        view: Option<ViewId>,
        doc: Option<DocumentId>,
    ) -> Option<OptionValue> {
        let d = self.def(id).ok()?;
        let find = |values: Option<&Vec<(OptionId, OptionValue)>>| {
            values.and_then(|v| v.iter().find(|(o, _)| *o == id).map(|(_, x)| x.clone()))
        };
        find(view.and_then(|v| self.views.get(v)))
            .or_else(|| find(doc.and_then(|d| self.documents.get(d))))
            .or_else(|| d.global.clone())
            .or_else(|| Some(d.default.clone()))
    }

    /// The built-in options for `view` showing `doc`.
    pub(crate) fn resolve(&self, view: Option<ViewId>, doc: Option<DocumentId>) -> ViewOptions {
        let int = |id| match self.get(id, view, doc) {
            Some(OptionValue::Int(n)) => n,
            _ => 0,
        };
        ViewOptions {
            tab_width: u8::try_from(int(OptionId::TAB_WIDTH))
                .ok()
                .and_then(NonZeroU8::new)
                .unwrap_or(ViewOptions::default().tab_width),
            sequence_timeout_ms: u64::try_from(int(OptionId::SEQUENCE_TIMEOUT_MS)).unwrap_or(0),
            terminal_esc_timeout_ms: u64::try_from(int(OptionId::TERMINAL_ESC_TIMEOUT_MS))
                .unwrap_or(0),
            normal_min_grapheme: self.get(OptionId::NORMAL_MIN_GRAPHEME, view, doc)
                != Some(OptionValue::Bool(false)),
            soft_wrap: self.get(OptionId::SOFT_WRAP, view, doc) == Some(OptionValue::Bool(true)),
            cursor_line: self.get(OptionId::CURSOR_LINE, view, doc)
                == Some(OptionValue::Bool(true)),
            sign_column: match self.get(OptionId::SIGN_COLUMN, view, doc) {
                Some(OptionValue::Choice(1)) => super::gutter::SignColumn::Yes,
                Some(OptionValue::Choice(2)) => super::gutter::SignColumn::No,
                _ => super::gutter::SignColumn::Auto,
            },
            line_numbers: match self.get(OptionId::LINE_NUMBERS, view, doc) {
                Some(OptionValue::Choice(1)) => super::gutter::LineNumbers::Absolute,
                Some(OptionValue::Choice(2)) => super::gutter::LineNumbers::Relative,
                _ => super::gutter::LineNumbers::Off,
            },
            scrolloff: u8::try_from(int(OptionId::SCROLLOFF)).unwrap_or(0),
            color_column: u16::try_from(int(OptionId::COLOR_COLUMN)).unwrap_or(0),
            indent_guides: self.get(OptionId::INDENT_GUIDES, view, doc)
                == Some(OptionValue::Bool(true)),
            render_whitespace: match self.get(OptionId::RENDER_WHITESPACE, view, doc) {
                Some(OptionValue::Choice(1)) => RenderWhitespace::Trailing,
                Some(OptionValue::Choice(2)) => RenderWhitespace::All,
                _ => RenderWhitespace::None,
            },
            inline_diagnostics: match self.get(OptionId::INLINE_DIAGNOSTICS, view, doc) {
                Some(OptionValue::Choice(0)) => InlineDiagnosticsMode::Off,
                Some(OptionValue::Choice(1)) => InlineDiagnosticsMode::CursorLine,
                _ => InlineDiagnosticsMode::All,
            },
            diagnostic_signs: self.get(OptionId::DIAGNOSTIC_SIGNS, view, doc)
                != Some(OptionValue::Bool(false)),
        }
    }

    /// Formats a value of `id` as [`parse`](Self::parse) reads it.
    pub fn format(&self, id: OptionId, value: OptionValue) -> String {
        match (value, self.def(id).map(|d| &d.kind)) {
            (OptionValue::Bool(b), _) => b.to_string(),
            (OptionValue::Int(n), _) => n.to_string(),
            (OptionValue::Choice(i), Ok(OptionKind::Choice(names))) => names
                .get(usize::from(i))
                .map_or_else(|| i.to_string(), |n| n.to_string()),
            (OptionValue::Choice(i), _) => i.to_string(),
            (OptionValue::Str(s), _) => s.to_string(),
        }
    }
}

fn entry<K: slotmap::Key, V: Default>(map: &mut SecondaryMap<K, V>, key: K) -> Option<&mut V> {
    Some(map.entry(key)?.or_default())
}

/// Whether `value` fits `kind`.
fn check(name: &str, kind: &OptionKind, value: &OptionValue) -> Result<(), OptionError> {
    let ok = match (kind, value) {
        (OptionKind::Bool, OptionValue::Bool(_)) => true,
        (OptionKind::Int { min, max }, OptionValue::Int(n)) => (*min..=*max).contains(n),
        (OptionKind::Choice(names), OptionValue::Choice(i)) => usize::from(*i) < names.len(),
        (OptionKind::Str { max_len }, OptionValue::Str(s)) => s.len() <= *max_len,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        let reason = match kind {
            OptionKind::Int { min, max } => format!("expected an integer in {min}..={max}"),
            OptionKind::Bool => "expected true or false".to_owned(),
            OptionKind::Choice(names) => format!("expected one of {names:?}"),
            OptionKind::Str { max_len } => format!("expected text of at most {max_len} bytes"),
        };
        Err(OptionError::Invalid {
            name: name.to_owned(),
            reason,
        })
    }
}
