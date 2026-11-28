//! What the core keeps for plugins (Stage 12a T4, DECISIONS 126–127):
//! per-view state that the core owns but never looks into, the owner
//! acting right now, and which pending work that owner started, so
//! removing it removes that too.
//!
//! - **View state:** `(view, owner, key) → Arc<dyn Any>`, at most
//!   [`MAX_VIEW_KEYS`] keys per view and owner. Gone when the view closes
//!   or the owner is removed. Values are replaced, never changed in place
//!   (`Arc`, so a cloned `Editor` shares them).
//! - **The acting owner:** [`Editor::acting_as`] sets it for a call;
//!   [`Owner::BUILTIN`] otherwise. Only work started while another owner
//!   acts is recorded.
//! - **Owned work:** compiles and filters (stopped with
//!   [`Request::StopRun`]), the outstanding language-server call (its
//!   reply is then dropped), the picker (closed), and the automatic
//!   completion and yank-flash deadlines (cleared). Queued saves and opens
//!   are left to finish: they change only core state, and dropping a save
//!   loses data. A key prefix being typed is the user's, never a plugin's.

use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use slotmap::SecondaryMap;

use super::{Editor, Owner, Request, ViewId};
use crate::run::RunId;

/// Keys one owner may keep on one view.
pub const MAX_VIEW_KEYS: usize = 256;

/// Why view state was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewStateError {
    NoView,
    /// The owner was removed (DECISIONS 122).
    Retired(Owner),
    /// The owner already keeps [`MAX_VIEW_KEYS`] keys on this view.
    TooMany,
}

impl fmt::Display for ViewStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ViewStateError::NoView => f.write_str("no such view"),
            ViewStateError::Retired(o) => write!(f, "owner {} was removed", o.get()),
            ViewStateError::TooMany => {
                write!(f, "at most {MAX_VIEW_KEYS} state keys per view and owner")
            }
        }
    }
}

impl std::error::Error for ViewStateError {}

#[derive(Clone)]
struct Value {
    owner: Owner,
    key: Box<str>,
    value: Arc<dyn Any>,
}

/// What a plugin may do beyond the editor itself, only when the user's
/// config grants it (`[plugins.<name>] allow = ["save", "shell"]`; owner
/// review of 12c). Opening files, writing other paths and the system
/// clipboard are never granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    /// Save a document to its own path.
    Save,
    /// Start a shell command: a compile (`recompile` included) or a
    /// selection filter.
    Shell,
}

impl Capability {
    pub const ALL: [Capability; 2] = [Capability::Save, Capability::Shell];

    /// Its name in the config.
    pub fn name(self) -> &'static str {
        match self {
            Capability::Save => "save",
            Capability::Shell => "shell",
        }
    }

    pub fn from_name(name: &str) -> Option<Capability> {
        Capability::ALL.into_iter().find(|c| c.name() == name)
    }

    /// What a refusal says the plugin may not do without it.
    fn refused(self) -> &'static str {
        match self {
            Capability::Save => "save files",
            Capability::Shell => "run shell commands",
        }
    }
}

/// The plugin bookkeeping of one [`Editor`].
#[derive(Clone)]
pub(crate) struct PluginState {
    acting: Owner,
    /// What the user's config grants each plugin, by name
    /// (`[plugins.<name>] allow = [...]`; owner review of 12c).
    pub(crate) grants: HashMap<String, Vec<Capability>>,
    views: SecondaryMap<ViewId, Vec<Value>>,
    /// Runs started while a non-built-in owner acted, not known to have
    /// ended (pruned as new ones start).
    runs: Vec<(RunId, Owner)>,
    /// Who opened the picker, asked the outstanding language-server call,
    /// and set the automatic-completion and yank-flash deadlines, while
    /// each exists.
    pub(crate) picker: Owner,
    pub(crate) lsp_call: Owner,
    pub(crate) auto_completion: Owner,
    pub(crate) yank_flash: Owner,
}

impl Default for PluginState {
    fn default() -> Self {
        PluginState {
            acting: Owner::BUILTIN,
            grants: HashMap::new(),
            views: SecondaryMap::new(),
            runs: Vec::new(),
            picker: Owner::BUILTIN,
            lsp_call: Owner::BUILTIN,
            auto_completion: Owner::BUILTIN,
            yank_flash: Owner::BUILTIN,
        }
    }
}

impl fmt::Debug for PluginState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginState")
            .field("acting", &self.acting)
            .field("views", &self.views.len())
            .field("runs", &self.runs)
            .finish_non_exhaustive()
    }
}

impl Editor {
    /// Runs `f` with `owner` acting: work `f` starts is `owner`'s (see the
    /// module docs). Nested calls restore the outer owner.
    pub fn acting_as<R>(&mut self, owner: Owner, f: impl FnOnce(&mut Editor) -> R) -> R {
        let outer = std::mem::replace(&mut self.plugins.acting, owner);
        let result = f(self);
        self.plugins.acting = outer;
        result
    }

    /// The owner acting now: [`Owner::BUILTIN`] outside
    /// [`acting_as`](Self::acting_as).
    pub fn acting(&self) -> Owner {
        self.plugins.acting
    }

    /// Keeps `value` under `key` for `owner` on `view`; returns the value
    /// it replaces.
    pub fn set_view_state(
        &mut self,
        view: ViewId,
        owner: Owner,
        key: &str,
        value: Arc<dyn Any>,
    ) -> Result<Option<Arc<dyn Any>>, ViewStateError> {
        if !self.views.contains_key(view) {
            return Err(ViewStateError::NoView);
        }
        self.owners
            .check(owner)
            .map_err(|_| ViewStateError::Retired(owner))?;
        let values = self
            .plugins
            .views
            .entry(view)
            .ok_or(ViewStateError::NoView)?
            .or_default();
        if let Some(v) = values
            .iter_mut()
            .find(|v| v.owner == owner && *v.key == *key)
        {
            return Ok(Some(std::mem::replace(&mut v.value, value)));
        }
        if values.iter().filter(|v| v.owner == owner).count() >= MAX_VIEW_KEYS {
            return Err(ViewStateError::TooMany);
        }
        values.push(Value {
            owner,
            key: key.into(),
            value,
        });
        Ok(None)
    }

    /// The value `owner` keeps under `key` on `view`.
    pub fn view_state(&self, view: ViewId, owner: Owner, key: &str) -> Option<&Arc<dyn Any>> {
        self.plugins
            .views
            .get(view)?
            .iter()
            .find(|v| v.owner == owner && *v.key == *key)
            .map(|v| &v.value)
    }

    /// Removes and returns the value `owner` keeps under `key` on `view`.
    pub fn remove_view_state(
        &mut self,
        view: ViewId,
        owner: Owner,
        key: &str,
    ) -> Option<Arc<dyn Any>> {
        let values = self.plugins.views.get_mut(view)?;
        let i = values
            .iter()
            .position(|v| v.owner == owner && *v.key == *key)?;
        Some(values.swap_remove(i).value)
    }

    /// A run with `id` is starting: it is the acting owner's, if a plugin
    /// acts. Runs that ended are forgotten first, so the list holds only
    /// live ones.
    pub(super) fn record_run(&mut self, id: RunId) {
        let owner = self.plugins.acting;
        if owner == Owner::BUILTIN {
            return;
        }
        let mut runs = std::mem::take(&mut self.plugins.runs);
        runs.retain(|&(run, _)| self.run_live(run));
        runs.push((id, owner));
        self.plugins.runs = runs;
    }

    /// Whether run `id` is a compile or filter still running.
    fn run_live(&self, id: RunId) -> bool {
        self.compile_running() == Some(id) || self.filters.iter().any(|f| f.id() == id)
    }

    /// The view closed: its plugin state goes.
    pub(super) fn forget_view_state(&mut self, view: ViewId) {
        self.plugins.views.remove(view);
    }

    /// Part of [`Editor::remove_owner`]: `owner`'s view state and pending
    /// work go (the module docs say which).
    pub(super) fn remove_plugin_work(&mut self, owner: Owner) {
        for values in self.plugins.views.values_mut() {
            values.retain(|v| v.owner != owner);
        }
        let runs = std::mem::take(&mut self.plugins.runs);
        let (theirs, rest): (Vec<_>, Vec<_>) = runs.into_iter().partition(|&(_, o)| o == owner);
        self.plugins.runs = rest;
        for (id, _) in theirs {
            if self.run_live(id) {
                self.request(Request::StopRun(id));
            }
        }
        if self.picker.is_some() && self.plugins.picker == owner {
            self.picker_requery = None;
            self.close_picker();
        }
        if self.lsp_call.is_some() && self.plugins.lsp_call == owner {
            self.lsp_call = None;
        }
        if self.auto_completion.is_some() && self.plugins.auto_completion == owner {
            self.auto_completion = None;
        }
        if self.yank_flash.is_some() && self.plugins.yank_flash == owner {
            self.yank_flash = None;
        }
    }
}

impl Editor {
    /// Whether the user's config grants plugin `owner` `capability`.
    pub fn plugin_may(&self, owner: Owner, capability: Capability) -> bool {
        self.owner_name(owner)
            .and_then(|name| self.plugins.grants.get(name))
            .is_some_and(|granted| granted.contains(&capability))
    }

    /// The refusal of `capability` to the plugin acting, if one acts
    /// without it: the message, and its effects.
    pub(crate) fn refuse_to_plugin(&mut self, capability: Capability) -> Option<super::Effects> {
        let plugin = self.plugin_acting()?;
        if self.plugin_may(plugin, capability) {
            return None;
        }
        Some(self.notify(self.refusal(plugin, capability)))
    }

    pub(crate) fn refusal(&self, plugin: Owner, capability: Capability) -> String {
        let name = self.owner_name(plugin).unwrap_or("?");
        format!(
            "plugin {name} may not {} without [plugins.{name}] allow = [\"{}\"]",
            capability.refused(),
            capability.name()
        )
    }
}
