//! Flash plugins (Stage 12b): the Luau VM and its boundary with the core
//! (DECISIONS 129–130).
//!
//! `flash-core` never links the VM. The [`Host`] owns one Luau state on the
//! main thread; what a plugin registers in the core (commands, hooks) is an
//! ordinary closure holding a weak handle to that state and a registry key
//! of the script function. Each call into a script lends the `&mut Editor`
//! the closure was given, for that call only (`Lua::scope`), with the
//! plugin's owner acting ([`Editor::acting_as`]), under a time budget and
//! the VM's memory limit.
//!
//! The script API here is the measurement API of the Stage 12a–12b plan:
//! only what 12b measures. 12c designs the real one.
//!
//! [`Editor::acting_as`]: flash_core::Editor::acting_as

#![forbid(unsafe_code)]

mod boundary;
#[cfg(test)]
mod tests;

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flash_core::{Editor, Owner};
use mlua::{Lua, Table};

pub use boundary::{MAX_NESTING, MAX_TEXT_BYTES};

/// What a plugin may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The VM's whole heap, for every plugin together.
    pub memory: usize,
    /// How long a command (or a load) may run before it is interrupted.
    pub command_budget: Duration,
    /// How long one hook call may run.
    pub hook_budget: Duration,
}

impl Default for Limits {
    /// 12b's measurement values: 16 MiB, 50 ms, 1 ms (12c decides the
    /// shipped ones).
    fn default() -> Self {
        Limits {
            memory: 16 << 20,
            command_budget: Duration::from_millis(50),
            hook_budget: Duration::from_millis(1),
        }
    }
}

/// What went wrong in the VM or a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginError {
    /// The VM could not be made.
    Build(String),
    /// A plugin's source did not compile, or it could not get an owner.
    Load(String),
    /// A script raised an error (or broke a rule of the boundary).
    Runtime(String),
    /// A script ran past its time budget.
    Interrupted,
    /// The VM reached its memory limit.
    Memory,
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::Build(e) => write!(f, "cannot start the plugin VM: {e}"),
            PluginError::Load(e) => write!(f, "cannot load: {e}"),
            PluginError::Runtime(e) => f.write_str(e),
            PluginError::Interrupted => f.write_str("interrupted: ran past its time budget"),
            PluginError::Memory => f.write_str("out of memory"),
        }
    }
}

impl std::error::Error for PluginError {}

/// A loaded plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PluginId(u32);

struct Plugin {
    name: String,
    owner: Owner,
    /// The plugin's globals (reads fall through to the shared, read-only
    /// standard library).
    _env: Table,
}

/// The plugin VM, and the plugins loaded into it.
pub struct Host {
    lua: Lua,
    shared: Rc<boundary::Shared>,
    plugins: Vec<Option<Plugin>>,
}

impl Host {
    /// A VM with the safe libraries only (no `os`, `io`, `debug`, loading
    /// or printing; no random numbers), read-only, with `limits`.
    pub fn new(limits: Limits) -> Result<Host, PluginError> {
        let (lua, shared) =
            boundary::new_vm(limits).map_err(|e| PluginError::Build(e.to_string()))?;
        Ok(Host {
            lua,
            shared,
            plugins: Vec::new(),
        })
    }

    /// Runs `source` as plugin `name` under a new owner: the chunk gets the
    /// editor handle as `...` and registers what it needs. A chunk that
    /// fails is undone: what it registered is removed.
    pub fn load(
        &mut self,
        editor: &mut Editor,
        name: &str,
        source: &str,
    ) -> Result<PluginId, PluginError> {
        let owner = editor
            .new_owner(name)
            .map_err(|e| PluginError::Load(e.to_string()))?;
        let loaded = boundary::run_chunk(&self.lua, &self.shared, editor, owner, name, source);
        editor.flush_events();
        match loaded {
            Ok(env) => {
                let id = PluginId(
                    u32::try_from(self.plugins.len())
                        .map_err(|_| PluginError::Load("too many plugins loaded".into()))?,
                );
                self.plugins.push(Some(Plugin {
                    name: name.to_owned(),
                    owner,
                    _env: env,
                }));
                Ok(id)
            }
            Err(e) => {
                editor.remove_owner(owner);
                self.collect();
                Err(e)
            }
        }
    }

    /// Removes plugin `id` and everything it registered (its owner goes);
    /// its VM memory is reclaimed at the next [`collect`](Self::collect).
    pub fn unload(&mut self, editor: &mut Editor, id: PluginId) {
        if let Some(plugin) = self.plugins.get_mut(id.0 as usize).and_then(Option::take) {
            editor.remove_owner(plugin.owner);
        }
        self.collect();
    }

    /// Unloads `id` and loads `source` under its name and a new owner.
    pub fn reload(
        &mut self,
        editor: &mut Editor,
        id: PluginId,
        source: &str,
    ) -> Result<PluginId, PluginError> {
        let name = self
            .plugins
            .get(id.0 as usize)
            .and_then(Option::as_ref)
            .map(|p| p.name.clone())
            .ok_or_else(|| PluginError::Load("no such plugin".into()))?;
        self.unload(editor, id);
        self.load(editor, &name, source)
    }

    /// The owner of plugin `id`, while it is loaded.
    pub fn owner(&self, id: PluginId) -> Option<Owner> {
        self.plugins
            .get(id.0 as usize)
            .and_then(Option::as_ref)
            .map(|p| p.owner)
    }

    /// The last error a plugin's command, hook or load raised, taken (each
    /// is also the editor's message).
    pub fn take_error(&self) -> Option<PluginError> {
        self.shared.take_error()
    }

    /// The VM's heap now, in bytes.
    pub fn used_memory(&self) -> usize {
        self.lua.used_memory()
    }

    /// Frees what removed registrations held, then runs a full collection.
    pub fn collect(&self) {
        self.lua.expire_registry_values();
        // A collection error (out of memory while collecting) leaves the
        // garbage for the next one.
        let _ = self.lua.gc_collect();
        let _ = self.lua.gc_collect();
    }

    /// One incremental collection step (12b's collector measurement).
    pub fn gc_step(&self) {
        let _ = self.lua.gc_step();
    }

    /// The VM, for benchmarks.
    #[doc(hidden)]
    pub fn lua(&self) -> &Lua {
        &self.lua
    }
}
#[cfg(test)]
mod operator_tests;
