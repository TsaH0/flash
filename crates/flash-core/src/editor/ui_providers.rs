//! Plugin-owned UI providers for the status line, the command line and
//! the pickers.
//!
//! Flash's microkernel has no hardcoded statusline, command-line or picker
//! look: a plugin registers a statusline provider or a command-line
//! provider (called on the frame's inputs, memoized), and sets the
//! pickers' [`PickerAppearance`] (plain data: drawing and paging a picker
//! never call a plugin). Without them, frontends fall back to a plain
//! line, a menu above the prompt and a centred box.

use std::cell::RefCell;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::owner::{Owner, OwnerError};
use super::prompt::Prompt;
use super::{CmdlineBorder, Editor};
use crate::theme::{Attributes, Color, Style};

/// Maximum styled spans per statusline zone (left / center / right).
pub const MAX_STATUS_SPANS: usize = 32;

/// A single styled span in the status line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusSpan {
    pub text: String,
    #[serde(default)]
    pub fg: Option<ColorSpec>,
    #[serde(default)]
    pub bg: Option<ColorSpec>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub dim: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default)]
    pub reverse: bool,
}

/// Serializable color specification crossing the plugin boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ColorSpec {
    Reset,
    Indexed { index: u8 },
    Rgb { r: u8, g: u8, b: u8 },
}

impl ColorSpec {
    pub fn to_color(self) -> Color {
        match self {
            ColorSpec::Reset => Color::Reset,
            ColorSpec::Indexed { index } => Color::Indexed(index),
            ColorSpec::Rgb { r, g, b } => Color::Rgb(r, g, b),
        }
    }
}

impl StatusSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            fg: None,
            bg: None,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            reverse: false,
        }
    }

    pub fn to_style(&self, base: Style) -> Style {
        let mut attrs = Attributes::default();
        if self.bold {
            attrs = attrs | Attributes::BOLD;
        }
        if self.dim {
            attrs = attrs | Attributes::DIM;
        }
        if self.italic {
            attrs = attrs | Attributes::ITALIC;
        }
        if self.underline {
            attrs = attrs | Attributes::UNDERLINE;
        }
        if self.reverse {
            attrs = attrs | Attributes::REVERSE;
        }
        base.patch(Style {
            fg: self.fg.map_or(Color::Reset, ColorSpec::to_color),
            bg: self.bg.map_or(Color::Reset, ColorSpec::to_color),
            attributes: attrs,
        })
    }
}

/// Complete three-zone statusline layout produced by a plugin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatuslineLayout {
    #[serde(default)]
    pub left: Vec<StatusSpan>,
    #[serde(default)]
    pub center: Vec<StatusSpan>,
    #[serde(default)]
    pub right: Vec<StatusSpan>,
    #[serde(default)]
    pub bar_fg: Option<ColorSpec>,
    #[serde(default)]
    pub bar_bg: Option<ColorSpec>,
}

/// Snapshot passed to a statusline provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatuslineContext {
    pub mode: String,
    pub pending: String,
    pub recording: Option<String>,
    pub count: Option<usize>,
    pub document: String,
    pub modified: bool,
    pub line: usize,
    pub column: usize,
    pub cursors: usize,
    pub latency_us: Option<u64>,
    pub errors: usize,
    pub warnings: usize,
    pub message: String,
    pub language: Option<String>,
    pub segments: Vec<String>,
    pub width: usize,
    /// The editor-global plugin variables ([`Editor::set_global_var`]), by
    /// key: what plugins publish for the statusline to show (a notebook's
    /// kernel). In the context, not read from the editor while rendering,
    /// so a changed variable renders again and an unchanged frame does not.
    #[serde(default)]
    pub vars: std::collections::BTreeMap<String, String>,
}

/// Command-line appearance returned by a plugin's [`CmdlineProvider`]:
/// the one look (a Helix-style prompt on the bottom row, suggestions in a
/// menu above it) with the plugin's border, prefix, title, footer,
/// placeholder, row limit and accent. Unknown fields are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CmdlineAppearance {
    /// Border glyphs of the suggestion menu: `"rounded"`, `"single"`, `"double"`, `"heavy"`, `"none"`.
    #[serde(default)]
    pub border: Option<String>,
    /// Custom prompt prefix (e.g. `"🐉 "`, `"❯ "`, `":"`).
    #[serde(default)]
    pub prefix: Option<String>,
    /// Custom title in the menu's top border.
    #[serde(default)]
    pub title: Option<String>,
    /// Custom footer hint in the menu's bottom border.
    #[serde(default)]
    pub footer: Option<String>,
    /// Custom placeholder shown when command input is empty.
    #[serde(default)]
    pub placeholder: Option<String>,
    /// Maximum suggestion rows to display.
    #[serde(default)]
    pub max_suggestions: Option<usize>,
    /// Optional border/accent color.
    #[serde(default)]
    pub accent: Option<ColorSpec>,
    /// Where the suggestions go: `"menu"` (the default: a box above the
    /// prompt) or `"minibuffer"` (the prompt and its suggestions as rows
    /// at the bottom of the screen, the status line right above them).
    #[serde(default)]
    pub layout: Option<String>,
}

impl CmdlineAppearance {
    /// Whether the suggestions are minibuffer rows under the prompt.
    pub fn minibuffer(&self) -> bool {
        self.layout.as_deref() == Some("minibuffer")
    }
}

/// The pickers' look, set by a plugin ([`Editor::set_picker_appearance`])
/// and read by the editor (paging, previews) and the renderer alike.
/// Unknown fields are ignored; each `None` keeps the default look (a
/// centred box, `> ` before the query, `▸` on the current row, the
/// count on the right, a preview beside the list).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickerAppearance {
    /// `"box"` (the default) or `"minibuffer"`: the query and its rows at
    /// the bottom of the screen, the status line right above them.
    #[serde(default)]
    pub layout: Option<String>,
    /// The query's prefix (default `"> "`).
    #[serde(default)]
    pub prompt: Option<String>,
    /// Prefixes by picker title (`"Files"`, `"Buffers"`, a plugin's own
    /// title), before `prompt`.
    #[serde(default)]
    pub prompts: std::collections::BTreeMap<String, String>,
    /// Before the current row (default `"▸"`); empty for none: the row's
    /// highlight alone marks it.
    #[serde(default)]
    pub marker: Option<String>,
    /// Where `matched/total` goes: `"right"` (default), `"left"` (before
    /// the prompt) or `"none"`.
    #[serde(default)]
    pub count: Option<String>,
    /// A minibuffer's most rows (default 10).
    #[serde(default)]
    pub rows: Option<u16>,
    /// The preview: `"auto"` (the default: beside a box's list, above a
    /// minibuffer) or `"none"`.
    #[serde(default)]
    pub preview: Option<String>,
}

/// Where a picker's `matched/total` goes ([`PickerAppearance::count`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PickerCount {
    /// Right-aligned on the query row, when it fits after the input.
    #[default]
    Right,
    /// Before the query's prefix.
    Left,
    /// Not shown (`"none"`).
    Hidden,
}

impl PickerAppearance {
    /// Whether pickers are minibuffer rows rather than a box.
    pub fn minibuffer(&self) -> bool {
        self.layout.as_deref() == Some("minibuffer")
    }

    /// The query's prefix for a picker titled `title`.
    pub fn prompt_for(&self, title: &str) -> &str {
        self.prompts
            .get(title)
            .or(self.prompt.as_ref())
            .map_or("> ", String::as_str)
    }

    /// The current row's marker.
    pub fn marker(&self) -> &str {
        self.marker.as_deref().unwrap_or("▸")
    }

    /// Where the count goes; an unknown value is the default, right.
    pub fn count(&self) -> PickerCount {
        match self.count.as_deref() {
            Some("left") => PickerCount::Left,
            Some("none") => PickerCount::Hidden,
            _ => PickerCount::Right,
        }
    }

    /// Whether a preview is shown at all.
    pub fn preview(&self) -> bool {
        self.preview.as_deref() != Some("none")
    }

    /// A minibuffer's most rows.
    pub fn rows(&self) -> u16 {
        self.rows.unwrap_or(10).clamp(1, 100)
    }
}

impl CmdlineAppearance {
    pub fn resolved_border(&self) -> Option<CmdlineBorder> {
        match self.border.as_deref()? {
            "rounded" => Some(CmdlineBorder::Rounded),
            "single" => Some(CmdlineBorder::Single),
            "double" => Some(CmdlineBorder::Double),
            "heavy" => Some(CmdlineBorder::Heavy),
            "none" => Some(CmdlineBorder::None),
            _ => None,
        }
    }
}

/// Callback type for a plugin-owned statusline provider.
pub type StatuslineFn = dyn Fn(&StatuslineContext) -> Option<StatuslineLayout>;

/// Callback type for a plugin-owned command-line appearance provider.
pub type CmdlineFn = dyn Fn(&str, &str) -> Option<CmdlineAppearance>;

#[derive(Clone)]
struct RegisteredStatusline {
    owner: Owner,
    run: Arc<StatuslineFn>,
}

#[derive(Clone)]
struct RegisteredCmdline {
    owner: Owner,
    run: Arc<CmdlineFn>,
}

#[derive(Clone, Default)]
pub(crate) struct UiProviders {
    statusline: Option<RegisteredStatusline>,
    cmdline: Option<RegisteredCmdline>,
    picker: Option<(Owner, PickerAppearance)>,
    status_cache: RefCell<Option<(StatuslineContext, StatuslineLayout)>>,
    cmdline_cache: RefCell<Option<(String, String, Option<CmdlineAppearance>)>>,
    status_dirty: bool,
}

impl std::fmt::Debug for UiProviders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiProviders")
            .field("has_statusline", &self.statusline.is_some())
            .field("has_cmdline", &self.cmdline.is_some())
            .finish()
    }
}

impl Editor {
    /// Registers a plugin-owned statusline provider (replaces any previous one).
    pub fn set_statusline_provider(
        &mut self,
        owner: Owner,
        run: impl Fn(&StatuslineContext) -> Option<StatuslineLayout> + 'static,
    ) -> Result<(), OwnerError> {
        self.owners.check(owner)?;
        self.ui_providers.statusline = Some(RegisteredStatusline {
            owner,
            run: Arc::new(run),
        });
        self.ui_providers.status_dirty = true;
        self.ui_providers.status_cache.borrow_mut().take();
        Ok(())
    }

    /// Clears the statusline provider if owned by `owner`.
    pub fn clear_statusline_provider(&mut self, owner: Owner) {
        if self
            .ui_providers
            .statusline
            .as_ref()
            .is_some_and(|p| p.owner == owner)
        {
            self.ui_providers.statusline = None;
            self.ui_providers.status_cache.borrow_mut().take();
        }
    }

    /// Marks the cached statusline layout dirty so it refreshes on the next frame.
    pub fn mark_statusline_dirty(&mut self) {
        self.ui_providers.status_dirty = true;
        self.ui_providers.status_cache.borrow_mut().take();
        self.ui_providers.cmdline_cache.borrow_mut().take();
    }

    /// Whether a plugin-owned statusline provider is currently registered.
    pub fn has_statusline_provider(&self) -> bool {
        self.ui_providers.statusline.is_some()
    }

    /// Evaluates the registered statusline provider for `ctx` with zero-WASM-call
    /// memoization whenever `ctx` is unchanged and not marked dirty.
    pub fn render_statusline_layout(&self, ctx: &StatuslineContext) -> Option<StatuslineLayout> {
        let provider = self.ui_providers.statusline.as_ref()?;
        if let Some((cached_ctx, cached_layout)) = self.ui_providers.status_cache.borrow().as_ref()
            && cached_ctx == ctx
        {
            return Some(cached_layout.clone());
        }
        let mut layout = (provider.run)(ctx)?;
        layout.left.truncate(MAX_STATUS_SPANS);
        layout.center.truncate(MAX_STATUS_SPANS);
        layout.right.truncate(MAX_STATUS_SPANS);
        *self.ui_providers.status_cache.borrow_mut() = Some((ctx.clone(), layout.clone()));
        Some(layout)
    }

    /// Registers a plugin-owned command-line appearance provider.
    pub fn set_cmdline_provider(
        &mut self,
        owner: Owner,
        run: impl Fn(&str, &str) -> Option<CmdlineAppearance> + 'static,
    ) -> Result<(), OwnerError> {
        self.owners.check(owner)?;
        self.ui_providers.cmdline_cache.borrow_mut().take();
        self.ui_providers.cmdline = Some(RegisteredCmdline {
            owner,
            run: Arc::new(run),
        });
        Ok(())
    }

    /// Clears the command-line provider if owned by `owner`.
    pub fn clear_cmdline_provider(&mut self, owner: Owner) {
        if self
            .ui_providers
            .cmdline
            .as_ref()
            .is_some_and(|p| p.owner == owner)
        {
            self.ui_providers.cmdline = None;
            self.ui_providers.cmdline_cache.borrow_mut().take();
        }
    }

    /// Whether a plugin-owned command-line provider is currently registered.
    pub fn has_cmdline_provider(&self) -> bool {
        self.ui_providers.cmdline.is_some()
    }

    /// Queries the active command-line provider for `prompt`.
    pub fn cmdline_appearance(&self, prompt: &Prompt) -> Option<CmdlineAppearance> {
        let provider = self.ui_providers.cmdline.as_ref()?;
        let kind = match prompt.kind() {
            super::PromptKind::Command => "command",
            super::PromptKind::Search { backward: false } => "search",
            super::PromptKind::Search { backward: true } => "search_backward",
            super::PromptKind::Regex(_) => "regex",
            super::PromptKind::Shell(_) => "shell",
            super::PromptKind::Open => "open",
            super::PromptKind::SaveAs(_) => "save_as",
            k if k.is_question() => "question",
            _ => "prompt",
        };
        if let Some((ck, ci, cached)) = self.ui_providers.cmdline_cache.borrow().as_ref()
            && ck == kind
            && ci == prompt.input()
        {
            return cached.clone();
        }
        let res = (provider.run)(kind, prompt.input());
        *self.ui_providers.cmdline_cache.borrow_mut() =
            Some((kind.to_owned(), prompt.input().to_owned(), res.clone()));
        res
    }

    /// Sets the pickers' look, owned by `owner` (`None`: back to the
    /// default, if `owner` set the current one). A later plugin's look
    /// replaces an earlier one's. An open picker pages by the new look.
    pub fn set_picker_appearance(
        &mut self,
        owner: Owner,
        appearance: Option<PickerAppearance>,
    ) -> Result<(), OwnerError> {
        self.owners.check(owner)?;
        match appearance {
            Some(a) => self.ui_providers.picker = Some((owner, a)),
            None => self.clear_picker_appearance(owner),
        }
        Ok(())
    }

    /// Clears the pickers' look if `owner` set it.
    pub fn clear_picker_appearance(&mut self, owner: Owner) {
        if self
            .ui_providers
            .picker
            .as_ref()
            .is_some_and(|(o, _)| *o == owner)
        {
            self.ui_providers.picker = None;
        }
    }

    /// The pickers' look a plugin set, if any.
    pub fn picker_appearance(&self) -> Option<&PickerAppearance> {
        self.ui_providers.picker.as_ref().map(|(_, a)| a)
    }

    /// Removes any UI providers belonging to `owner`.
    pub(crate) fn remove_ui_providers(&mut self, owner: Owner) {
        self.clear_statusline_provider(owner);
        self.clear_cmdline_provider(owner);
        self.clear_picker_appearance(owner);
    }
}
