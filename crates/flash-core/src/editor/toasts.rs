//! Toasts and rich notifications (Stage 13c D3 + rich leveled notifications):
//! short messages drawn at a configurable screen corner or top-center, each
//! gone at its deadline on the editor's clock (so a replay shows the same).
//! Progress is a toast replaced in place by its ID. Recent notifications are
//! retained in a bounded history ring buffer for `:notifications`.

use std::time::Duration;

use super::options::{
    NotificationMode, OptionId, OptionValue, ToastBorder, ToastIcons, ToastPosition,
};
use super::Editor;
use crate::marker::ScopeId;
use crate::{Effects, Owner, Timestamp};

/// Default maximum toasts shown at once (configurable via `toast-max`).
pub const MAX_TOASTS: usize = 3;
/// A toast's text, at most (bytes, one line).
pub const MAX_TOAST_BYTES: usize = 256;
/// Maximum notification history entries retained.
pub const MAX_TOAST_HISTORY: usize = 64;
/// How long a toast stays when not told (configurable via `toast-timeout-ms`).
pub const TOAST_DEFAULT: Duration = Duration::from_secs(3);
/// How long a toast may stay, at most.
pub const TOAST_MAX: Duration = Duration::from_secs(60);
/// The scope a toast is drawn in when not told.
pub const TOAST_SCOPE: &str = "ui.toast";

/// Semantic notification severity / kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToastLevel {
    Info,
    Success,
    Warning,
    Error,
    Progress,
}

impl ToastLevel {
    /// Icon glyph rendered when toast icons are enabled.
    pub fn icon(self) -> &'static str {
        match self {
            ToastLevel::Info => "ℹ",
            ToastLevel::Success => "✓",
            ToastLevel::Warning => "▲",
            ToastLevel::Error => "✖",
            ToastLevel::Progress => "◌",
        }
    }

    /// Short uppercase badge label.
    pub fn label(self) -> &'static str {
        match self {
            ToastLevel::Info => "INFO",
            ToastLevel::Success => "OK",
            ToastLevel::Warning => "WARN",
            ToastLevel::Error => "ERROR",
            ToastLevel::Progress => "WORK",
        }
    }

    /// Theme scope associated with this notification level.
    pub fn scope(self) -> &'static str {
        match self {
            ToastLevel::Info | ToastLevel::Progress => "ui.toast.info",
            ToastLevel::Success => "ui.toast.success",
            ToastLevel::Warning => "ui.toast.warning",
            ToastLevel::Error => "ui.toast.error",
        }
    }

    /// Parses a level name for `:notify <level> <message>`.
    pub fn from_name(name: &str) -> Option<ToastLevel> {
        match name.to_ascii_lowercase().as_str() {
            "info" | "i" => Some(ToastLevel::Info),
            "success" | "ok" | "s" => Some(ToastLevel::Success),
            "warn" | "warning" | "w" => Some(ToastLevel::Warning),
            "error" | "err" | "e" => Some(ToastLevel::Error),
            "progress" | "work" | "p" => Some(ToastLevel::Progress),
            _ => None,
        }
    }

    /// Infers a level from a scope name (e.g. `ui.toast.error`, `ui.sign.added`).
    pub fn from_scope(scope: &str) -> Option<ToastLevel> {
        match scope {
            "ui.toast.error" | "ui.sign.error" | "diagnostic.error" => Some(ToastLevel::Error),
            "ui.toast.warning" | "ui.sign.warning" | "diagnostic.warning" => {
                Some(ToastLevel::Warning)
            }
            "ui.toast.success" | "ui.sign.added" => Some(ToastLevel::Success),
            "ui.toast.info" | "diagnostic.info" => Some(ToastLevel::Info),
            _ => None,
        }
    }
}

/// One toast as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub text: Box<str>,
    pub scope: ScopeId,
    pub due: Timestamp,
    pub created: Timestamp,
    pub owner: Owner,
    /// Semantic notification level, if created with one (or inferred).
    pub level: Option<ToastLevel>,
    /// Optional short header title (e.g., `"Theme"`, `"Diagnostics"`, `"LSP"`).
    pub title: Option<Box<str>>,
}

/// One entry in the editor's notification history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastHistoryEntry {
    pub id: u64,
    pub level: ToastLevel,
    pub title: Option<Box<str>>,
    pub text: Box<str>,
    pub at: Timestamp,
}

/// Why a toast is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastError {
    /// More than [`MAX_TOAST_BYTES`], or more than one line.
    Text,
    /// Longer than [`TOAST_MAX`].
    Duration,
    /// The scope name is refused (too long, or past the scope limit).
    Scope(&'static str),
}

impl std::fmt::Display for ToastError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ToastError::Text => write!(f, "toast: one line of at most {MAX_TOAST_BYTES} bytes"),
            ToastError::Duration => write!(f, "toast: at most {} ms", TOAST_MAX.as_millis()),
            ToastError::Scope(why) => write!(f, "toast: {why}"),
        }
    }
}

impl std::error::Error for ToastError {}

#[derive(Debug, Clone, Default)]
pub(crate) struct Toasts {
    pub(crate) shown: Vec<Toast>,
    pub(crate) history: Vec<ToastHistoryEntry>,
    next: u64,
}

impl Editor {
    /// Shows `text` for `ms` (or `toast-timeout-ms`, default [`TOAST_DEFAULT`])
    /// in `scope` (or [`TOAST_SCOPE`]), as `owner`; returns its ID. With `id`,
    /// the toast of that ID `owner` still shows is replaced in place (its clock
    /// starts again); otherwise a new one is added, and the oldest goes past
    /// `toast-max` (default [`MAX_TOASTS`]).
    pub fn toast(
        &mut self,
        owner: Owner,
        text: &str,
        ms: Option<Duration>,
        scope: Option<&str>,
        id: Option<u64>,
    ) -> Result<(u64, Effects), ToastError> {
        let inferred = scope.and_then(ToastLevel::from_scope);
        self.push_toast(owner, text, ms, scope, id, inferred, None)
    }

    /// Shows a rich leveled notification toast with an optional short `title`.
    pub fn toast_level(
        &mut self,
        owner: Owner,
        level: ToastLevel,
        title: Option<&str>,
        text: &str,
        ms: Option<Duration>,
        id: Option<u64>,
    ) -> Result<(u64, Effects), ToastError> {
        self.push_toast(
            owner,
            text,
            ms,
            Some(level.scope()),
            id,
            Some(level),
            title,
        )
    }

    /// Emits a user-facing notification honoring the `notifications` option
    /// (`toasts`, `statusline`, `all`, or `off`).
    pub fn notify_toast(
        &mut self,
        level: ToastLevel,
        title: Option<&str>,
        text: impl std::fmt::Display,
    ) -> Effects {
        let raw = text.to_string();
        let line = raw.lines().next().unwrap_or("").trim();
        if line.is_empty() {
            return Effects::default();
        }
        // Truncate safely on a UTF-8 char boundary if longer than MAX_TOAST_BYTES.
        let mut end = line.len().min(MAX_TOAST_BYTES);
        while end > 0 && !line.is_char_boundary(end) {
            end -= 1;
        }
        let clipped = &line[..end];
        match self.notification_mode() {
            NotificationMode::Off => Effects::default(),
            NotificationMode::Statusline => self.notify(clipped),
            NotificationMode::Toasts => {
                let fx = self
                    .toast_level(Owner::BUILTIN, level, title, clipped, None, None)
                    .map_or_else(|_| Effects::default(), |(_, fx)| fx);
                fx
            }
            NotificationMode::All => {
                let status_fx = self.notify(clipped);
                let toast_fx = self
                    .toast_level(Owner::BUILTIN, level, title, clipped, None, None)
                    .map_or_else(|_| Effects::default(), |(_, fx)| fx);
                status_fx.or(toast_fx)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_toast(
        &mut self,
        owner: Owner,
        text: &str,
        ms: Option<Duration>,
        scope: Option<&str>,
        id: Option<u64>,
        level: Option<ToastLevel>,
        title: Option<&str>,
    ) -> Result<(u64, Effects), ToastError> {
        if text.len() > MAX_TOAST_BYTES || text.contains(['\n', '\r']) {
            return Err(ToastError::Text);
        }
        let ms = ms.unwrap_or_else(|| self.toast_timeout());
        if ms > TOAST_MAX {
            return Err(ToastError::Duration);
        }
        let scope_name = scope.unwrap_or(TOAST_SCOPE);
        let scope = self
            .plugin_scope(scope_name)
            .map_err(ToastError::Scope)?;
        let created = self.now;
        let due = self.now.saturating_add(ms);
        let fx = Effects {
            message: true,
            ..Effects::default()
        };
        let title_box: Option<Box<str>> = title
            .map(str::trim)
            .filter(|t| !t.is_empty() && !t.contains(['\n', '\r']))
            .map(Box::from);
        if let Some(t) = id.and_then(|id| {
            self.toasts
                .shown
                .iter_mut()
                .find(|t| t.id == id && t.owner == owner)
        }) {
            t.text = text.into();
            t.scope = scope;
            t.created = created;
            t.due = due;
            t.level = level;
            t.title = title_box;
            return Ok((t.id, fx));
        }
        self.toasts.next += 1;
        let id = self.toasts.next;
        let max_shown = self.toast_max();
        while self.toasts.shown.len() >= max_shown {
            self.toasts.shown.remove(0);
        }
        self.toasts.shown.push(Toast {
            id,
            text: text.into(),
            scope,
            due,
            created,
            owner,
            level,
            title: title_box.clone(),
        });
        if self.toasts.history.len() >= MAX_TOAST_HISTORY {
            self.toasts.history.remove(0);
        }
        self.toasts.history.push(ToastHistoryEntry {
            id,
            level: level.unwrap_or(ToastLevel::Info),
            title: title_box,
            text: text.into(),
            at: created,
        });
        Ok((id, fx))
    }

    /// Dismisses all currently visible toasts.
    pub fn dismiss_toasts(&mut self) -> Effects {
        if self.toasts.shown.is_empty() {
            return Effects::default();
        }
        self.toasts.shown.clear();
        Effects {
            message: true,
            ..Effects::default()
        }
    }

    /// The toasts shown now, oldest first.
    pub fn toasts(&self) -> &[Toast] {
        &self.toasts.shown
    }

    /// Recent notification history, oldest first.
    pub fn toast_history(&self) -> &[ToastHistoryEntry] {
        &self.toasts.history
    }

    /// Configured toast position (`toast-position`).
    pub fn toast_position(&self) -> ToastPosition {
        match self.option(OptionId::TOAST_POSITION, None) {
            Some(OptionValue::Choice(1)) => ToastPosition::TopRight,
            Some(OptionValue::Choice(2)) => ToastPosition::TopLeft,
            Some(OptionValue::Choice(3)) => ToastPosition::BottomLeft,
            Some(OptionValue::Choice(4)) => ToastPosition::TopCenter,
            _ => ToastPosition::BottomRight,
        }
    }

    /// Configured toast border (`toast-border`).
    pub fn toast_border(&self) -> ToastBorder {
        match self.option(OptionId::TOAST_BORDER, None) {
            Some(OptionValue::Choice(1)) => ToastBorder::Rounded,
            Some(OptionValue::Choice(2)) => ToastBorder::Single,
            Some(OptionValue::Choice(3)) => ToastBorder::Double,
            Some(OptionValue::Choice(4)) => ToastBorder::Heavy,
            Some(OptionValue::Choice(5)) => ToastBorder::None,
            _ => ToastBorder::Auto,
        }
    }

    /// Configured toast icon mode (`toast-icons`).
    pub fn toast_icons(&self) -> ToastIcons {
        match self.option(OptionId::TOAST_ICONS, None) {
            Some(OptionValue::Choice(1)) => ToastIcons::On,
            Some(OptionValue::Choice(2)) => ToastIcons::Off,
            _ => ToastIcons::Auto,
        }
    }

    /// Configured default toast duration (`toast-timeout-ms`).
    pub fn toast_timeout(&self) -> Duration {
        match self.option(OptionId::TOAST_TIMEOUT_MS, None) {
            Some(OptionValue::Int(ms)) if ms > 0 => Duration::from_millis(ms as u64),
            _ => TOAST_DEFAULT,
        }
    }

    /// Configured maximum simultaneous toasts (`toast-max`).
    pub fn toast_max(&self) -> usize {
        match self.option(OptionId::TOAST_MAX, None) {
            Some(OptionValue::Int(n)) if n >= 1 => n as usize,
            _ => MAX_TOASTS,
        }
    }

    /// Configured notification routing mode (`notifications`).
    pub fn notification_mode(&self) -> NotificationMode {
        match self.option(OptionId::NOTIFICATIONS, None) {
            Some(OptionValue::Choice(1)) => NotificationMode::Statusline,
            Some(OptionValue::Choice(2)) => NotificationMode::All,
            Some(OptionValue::Choice(3)) => NotificationMode::Off,
            _ => NotificationMode::Toasts,
        }
    }

    /// The first toast's deadline.
    pub(crate) fn toast_deadline(&self) -> Option<Timestamp> {
        self.toasts.shown.iter().map(|t| t.due).min()
    }

    /// Drops the toasts due by `now`; whether any went.
    pub(crate) fn fire_toasts(&mut self, now: Timestamp) -> bool {
        let before = self.toasts.shown.len();
        self.toasts.shown.retain(|t| t.due > now);
        self.toasts.shown.len() != before
    }

    /// Drops `owner`'s toasts (an unload).
    pub(crate) fn remove_toasts(&mut self, owner: Owner) {
        self.toasts.shown.retain(|t| t.owner != owner);
    }
}
