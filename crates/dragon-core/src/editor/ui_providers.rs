//! Plugin-owned UI providers for the status line and command line.
//!
//! Dragon's microkernel has no hardcoded statusline or command-line look:
//! any WASM or Luau plugin can register a [`StatuslineProvider`] or
//! [`CmdlineProvider`] to control layout, colors, borders, prefixes, titles,
//! footers, and alignment. When no provider is registered, frontends fall
//! back to a minimal plain line.

use std::cell::RefCell;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::owner::{Owner, OwnerError};
use super::prompt::Prompt;
use super::{CmdlineBorder, CmdlinePosition, CmdlineStyle, Editor};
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
}

/// Command-line appearance returned by a plugin's [`CmdlineProvider`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CmdlineAppearance {
    /// Visual style: `"auto"`, `"zed"`, `"noice"`, `"flow"`, `"classic"`, `"minimal"`.
    #[serde(default)]
    pub style: Option<String>,
    /// Position: `"center"`, `"top"`, `"top_right"`, `"bottom"`.
    #[serde(default)]
    pub position: Option<String>,
    /// Border glyphs: `"rounded"`, `"single"`, `"double"`, `"heavy"`, `"none"`.
    #[serde(default)]
    pub border: Option<String>,
    /// Custom prompt prefix (e.g. `"🐉 "`, `"❯ "`, `":"`).
    #[serde(default)]
    pub prefix: Option<String>,
    /// Custom title in the top border.
    #[serde(default)]
    pub title: Option<String>,
    /// Custom footer hint in the bottom border.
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
}

impl CmdlineAppearance {
    pub fn resolved_style(&self) -> Option<CmdlineStyle> {
        match self.style.as_deref()? {
            "auto" => Some(CmdlineStyle::Auto),
            "noice" => Some(CmdlineStyle::Noice),
            "flow" => Some(CmdlineStyle::Flow),
            "classic" => Some(CmdlineStyle::Classic),
            "zed" => Some(CmdlineStyle::Zed),
            "minimal" => Some(CmdlineStyle::Minimal),
            _ => None,
        }
    }

    pub fn resolved_position(&self) -> Option<CmdlinePosition> {
        match self.position.as_deref()? {
            "center" => Some(CmdlinePosition::Center),
            "top_right" | "top-right" => Some(CmdlinePosition::TopRight),
            "top" => Some(CmdlinePosition::Top),
            "bottom" => Some(CmdlinePosition::Bottom),
            _ => None,
        }
    }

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
    pub fn render_statusline_layout(
        &self,
        ctx: &StatuslineContext,
    ) -> Option<StatuslineLayout> {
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

    /// Removes any UI providers belonging to `owner`.
    pub(crate) fn remove_ui_providers(&mut self, owner: Owner) {
        self.clear_statusline_provider(owner);
        self.clear_cmdline_provider(owner);
    }
}
