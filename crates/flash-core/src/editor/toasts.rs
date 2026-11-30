//! Toasts (Stage 13c D3): short messages drawn bottom-right above the
//! status line, each gone at its deadline on the editor's clock (so a
//! replay shows the same). Progress is a toast replaced in place by its
//! ID.

use std::time::Duration;

use super::Editor;
use crate::marker::ScopeId;
use crate::{Effects, Owner, Timestamp};

/// Toasts shown at once, at most: a new one past this pushes out the
/// oldest.
pub const MAX_TOASTS: usize = 3;
/// A toast's text, at most (bytes, one line).
pub const MAX_TOAST_BYTES: usize = 256;
/// How long a toast stays when not told.
pub const TOAST_DEFAULT: Duration = Duration::from_secs(3);
/// How long a toast may stay, at most.
pub const TOAST_MAX: Duration = Duration::from_secs(60);
/// The scope a toast is drawn in when not told.
pub const TOAST_SCOPE: &str = "ui.toast";

/// One toast as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub text: Box<str>,
    pub scope: ScopeId,
    pub due: Timestamp,
    pub owner: Owner,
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
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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
    next: u64,
}

impl Editor {
    /// Shows `text` for `ms` (or [`TOAST_DEFAULT`]) in `scope` (or
    /// [`TOAST_SCOPE`]), as `owner`; returns its ID. With `id`, the
    /// toast of that ID `owner` still shows is replaced in place (its
    /// clock starts again); otherwise a new one is added, and the oldest
    /// goes past [`MAX_TOASTS`].
    pub fn toast(
        &mut self,
        owner: Owner,
        text: &str,
        ms: Option<Duration>,
        scope: Option<&str>,
        id: Option<u64>,
    ) -> Result<(u64, Effects), ToastError> {
        if text.len() > MAX_TOAST_BYTES || text.contains(['\n', '\r']) {
            return Err(ToastError::Text);
        }
        let ms = ms.unwrap_or(TOAST_DEFAULT);
        if ms > TOAST_MAX {
            return Err(ToastError::Duration);
        }
        let scope = self
            .plugin_scope(scope.unwrap_or(TOAST_SCOPE))
            .map_err(ToastError::Scope)?;
        let due = self.now.saturating_add(ms);
        let fx = Effects {
            message: true,
            ..Effects::default()
        };
        if let Some(t) = id.and_then(|id| {
            self.toasts
                .shown
                .iter_mut()
                .find(|t| t.id == id && t.owner == owner)
        }) {
            t.text = text.into();
            t.scope = scope;
            t.due = due;
            return Ok((t.id, fx));
        }
        self.toasts.next += 1;
        let id = self.toasts.next;
        if self.toasts.shown.len() >= MAX_TOASTS {
            self.toasts.shown.remove(0);
        }
        self.toasts.shown.push(Toast {
            id,
            text: text.into(),
            scope,
            due,
            owner,
        });
        Ok((id, fx))
    }

    /// The toasts shown now, oldest first.
    pub fn toasts(&self) -> &[Toast] {
        &self.toasts.shown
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
