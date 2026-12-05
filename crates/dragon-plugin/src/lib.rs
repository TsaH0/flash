//! Dragon plugins (Stage 12b): the Luau VM and its boundary with the core
//! (DECISIONS 129–130).
//!
//! `dragon-core` never links the VM. The [`Host`] owns one Luau state on the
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
//! [`Editor::acting_as`]: dragon_core::Editor::acting_as

#![forbid(unsafe_code)]

mod api;
mod boundary;
mod libs;
mod services;
mod tasks;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use dragon_core::{Editor, Effects, Owner, PluginOp};
use mlua::{Lua, Table};

pub use api::{MAX_BULK, MAX_TEXT_BYTES};
pub use boundary::MAX_NESTING;
pub use tasks::{JobOp, MAX_REQUESTS, MAX_TASKS};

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
    /// A plugin of this name is loaded already.
    AlreadyLoaded(String),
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
            PluginError::AlreadyLoaded(n) => {
                write!(f, "{n} is already loaded; plugin-reload {n}")
            }
            PluginError::Runtime(e) => f.write_str(e),
            PluginError::Interrupted => f.write_str("interrupted: ran past its time budget"),
            PluginError::Memory => f.write_str("out of memory"),
        }
    }
}

impl std::error::Error for PluginError {}

/// The plugin API version this Dragon serves: a manifest's `api` may not
/// be newer (Stage 13a-2).
pub const API_VERSION: u32 = 1;

/// The plugin the init script is loaded as (DECISIONS 141).
pub const INIT: &str = "init";

/// A package's files (Stage 13a-2, design §1): each module's path inside
/// it (`init.luau`, `lib/x.luau`) and its source.
pub type PackageFiles = BTreeMap<String, String>;

/// Where a package comes from: compiled into Dragon, or a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageSource {
    Bundled,
    Dir(PathBuf),
}

/// What a plugin request's reader found at a path: a plugin file, or a
/// package directory (`plugin.toml` and `init.luau`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loaded {
    File { path: PathBuf, source: String },
    Package { dir: PathBuf, files: PackageFiles },
}

/// Where a loaded plugin came from, for reload and for its grants.
#[derive(Clone)]
enum Origin {
    /// Given as text ([`Host::load`]): nothing to reload, no grants.
    Inline,
    File(PathBuf),
    Package {
        source: PackageSource,
        files: Rc<PackageFiles>,
    },
}

impl Origin {
    /// What a grant must name (`Editor::set_plugin_source`).
    fn grant_source(&self, name: &str) -> Option<String> {
        match self {
            Origin::Inline => None,
            Origin::File(path) => Some(path.to_string_lossy().into_owned()),
            Origin::Package {
                source: PackageSource::Bundled,
                ..
            } => Some(dragon_core::bundled_source(name)),
            Origin::Package {
                source: PackageSource::Dir(dir),
                ..
            } => Some(dir.to_string_lossy().into_owned()),
        }
    }

    fn files(&self) -> Option<&Rc<PackageFiles>> {
        match self {
            Origin::Package { files, .. } => Some(files),
            _ => None,
        }
    }
}

/// A package's entry module.
const ENTRY: &str = "init.luau";

struct Plugin {
    name: String,
    owner: Owner,
    /// Where it was loaded from, for reload.
    origin: Origin,
    /// Loaded by [`Host::load_init`]: may load plugins (DECISIONS 142).
    init: bool,
    /// The plugin's globals (reads fall through to the shared, read-only
    /// standard library).
    _env: Table,
}

/// What an unload may have changed on screen: the views' modes, their
/// decorations, their key layers' effect on the status line.
fn unloaded() -> Effects {
    Effects {
        text: true,
        selection: true,
        scroll: true,
        mode: true,
        markers: true,
        ..Effects::default()
    }
}

/// The plugin VM, and the plugins loaded into it, by name.
pub struct Host {
    lua: Lua,
    shared: Rc<boundary::Shared>,
    plugins: Vec<Plugin>,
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
    /// fails is undone: what it registered is removed. A name already
    /// loaded is refused. Returns what the chunk changed.
    pub fn load(
        &mut self,
        editor: &mut Editor,
        name: &str,
        source: &str,
    ) -> Result<Effects, PluginError> {
        self.load_as(editor, name, source, Origin::Inline, false, None)
    }

    /// Loads package `name` (design §1): its `init.luau` runs as a plugin
    /// would, with `require` loading its other modules. A bundled one's
    /// grants are its name's (`bundled:<name>`); a directory's are its
    /// path's.
    pub fn load_package(
        &mut self,
        editor: &mut Editor,
        name: &str,
        files: &PackageFiles,
        source: PackageSource,
    ) -> Result<Effects, PluginError> {
        let entry = files
            .get(ENTRY)
            .cloned()
            .ok_or_else(|| PluginError::Load(format!("package {name} has no {ENTRY}")))?;
        let origin = Origin::Package {
            source,
            files: Rc::new(files.clone()),
        };
        self.load_as(editor, name, &entry, origin, false, None)
    }

    /// Loads the init script at `path` as plugin [`INIT`]: the one plugin
    /// that may load others (DECISIONS 141–142).
    pub fn load_init(
        &mut self,
        editor: &mut Editor,
        path: &Path,
        source: &str,
    ) -> Result<Effects, PluginError> {
        self.load_as(
            editor,
            INIT,
            source,
            Origin::File(path.to_owned()),
            true,
            None,
        )
    }

    fn load_as(
        &mut self,
        editor: &mut Editor,
        name: &str,
        source: &str,
        origin: Origin,
        init: bool,
        owner: Option<Owner>,
    ) -> Result<Effects, PluginError> {
        // A path without a file stem gave "" (owner audit 2026-11-29).
        if name.trim().is_empty() {
            return Err(PluginError::Load("a plugin needs a name".into()));
        }
        if self.index(name).is_some() {
            return Err(PluginError::AlreadyLoaded(name.to_owned()));
        }
        let owner = match owner {
            Some(owner) => owner,
            None => editor
                .new_owner(name)
                .map_err(|e| PluginError::Load(e.to_string()))?,
        };
        // A grant in the user's config applies to the file it names
        // (owner review of 12c).
        if let Some(source) = origin.grant_source(name) {
            editor.set_plugin_source(owner, &source);
        }
        if init {
            self.shared.init.set(Some(owner));
        }
        let loaded = boundary::run_chunk(
            &self.lua,
            &self.shared,
            editor,
            owner,
            name,
            source,
            origin.files(),
        );
        match loaded {
            Ok((env, fx)) => {
                // Its hooks see the events of its load only once it has
                // loaded (owner review of 12c).
                editor.flush_events();
                // The user's config may name what it registered.
                let fx = fx.or(editor.reapply_config());
                self.shared
                    .loaded
                    .borrow_mut()
                    .push((name.to_owned(), owner));
                self.plugins.push(Plugin {
                    name: name.to_owned(),
                    owner,
                    origin,
                    init,
                    _env: env,
                });
                Ok(fx)
            }
            Err(e) => {
                // Undone before any event is delivered: none of its hooks
                // runs (owner review of 12c).
                editor.remove_owner(owner);
                self.shared.tasks.borrow_mut().drop_owner(owner);
                self.shared.services.borrow_mut().drop_owner(owner);
                self.shared.costs.borrow_mut().remove(&owner);
                self.shared.errors.borrow_mut().remove(&owner);
                if init {
                    self.shared.init.set(None);
                }
                editor.flush_events();
                self.collect();
                Err(e)
            }
        }
    }

    fn index(&self, name: &str) -> Option<usize> {
        self.plugins.iter().position(|p| p.name == name)
    }

    /// Removes plugin `name` and everything it registered (its owner goes);
    /// what that may have changed on screen, or `None` if it was not
    /// loaded. Its VM memory is reclaimed here.
    pub fn unload(&mut self, editor: &mut Editor, name: &str) -> Option<Effects> {
        let plugin = self.plugins.remove(self.index(name)?);
        editor.remove_owner(plugin.owner);
        // Its tasks, tickets and timers: nothing resumes into it again.
        self.shared.tasks.borrow_mut().drop_owner(plugin.owner);
        self.shared.services.borrow_mut().drop_owner(plugin.owner);
        self.shared
            .loaded
            .borrow_mut()
            .retain(|(_, o)| *o != plugin.owner);
        self.shared.costs.borrow_mut().remove(&plugin.owner);
        self.shared.errors.borrow_mut().remove(&plugin.owner);
        // Its globals go before the collection, or it keeps them (owner
        // review of 12c).
        drop(plugin);
        self.collect();
        editor.reapply_config();
        Some(unloaded())
    }

    /// Loads `source` in place of plugin `name`, compiled first: if it
    /// does not compile, the loaded version stays (DECISIONS 140). If it
    /// compiles but fails while running, it is undone and `name` is left
    /// unloaded. A package keeps its other modules.
    pub fn reload(
        &mut self,
        editor: &mut Editor,
        name: &str,
        source: &str,
    ) -> Result<Effects, PluginError> {
        let i = self
            .index(name)
            .ok_or_else(|| PluginError::Load(format!("no plugin {name:?}")))?;
        let origin = self.plugins[i].origin.clone();
        self.reload_as(editor, name, source, origin)
    }

    /// Reloads package `name` from `files` (its directory, read again).
    pub fn reload_package(
        &mut self,
        editor: &mut Editor,
        name: &str,
        files: &PackageFiles,
    ) -> Result<Effects, PluginError> {
        let i = self
            .index(name)
            .ok_or_else(|| PluginError::Load(format!("no plugin {name:?}")))?;
        let source = match &self.plugins[i].origin {
            Origin::Package { source, .. } => source.clone(),
            _ => return Err(PluginError::Load(format!("{name} is not a package"))),
        };
        let entry = files
            .get(ENTRY)
            .cloned()
            .ok_or_else(|| PluginError::Load(format!("package {name} has no {ENTRY}")))?;
        let origin = Origin::Package {
            source,
            files: Rc::new(files.clone()),
        };
        self.reload_as(editor, name, &entry, origin)
    }

    fn reload_as(
        &mut self,
        editor: &mut Editor,
        name: &str,
        source: &str,
        origin: Origin,
    ) -> Result<Effects, PluginError> {
        let i = self
            .index(name)
            .ok_or_else(|| PluginError::Load(format!("no plugin {name:?}")))?;
        boundary::compile(&self.lua, name, source)?;
        let init = self.plugins[i].init;
        // The new version's keys rank where the old one's did (owner
        // review of 12c): its owner is made before the old one goes.
        let owner = editor
            .new_owner_succeeding(name, self.plugins[i].owner)
            .map_err(|e| PluginError::Load(e.to_string()))?;
        let fx = self.unload(editor, name).unwrap_or_default();
        self.load_as(editor, name, source, origin, init, Some(owner))
            .map(|loaded| fx.or(loaded))
    }

    /// The owner of plugin `name`, while it is loaded.
    pub fn owner(&self, name: &str) -> Option<Owner> {
        self.plugins
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.owner)
    }

    /// The loaded plugins' names, in load order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.plugins.iter().map(|p| p.name.as_str())
    }

    /// Evaluates `code` as the user (`:lua`): as an expression if it is
    /// one, else as statements, in the init script's globals if it is
    /// loaded, else in plugin `user`'s (loaded empty on first use, with no
    /// grants unless the config names it). Returns what it gave back, as
    /// text.
    pub fn eval(
        &mut self,
        editor: &mut Editor,
        code: &str,
    ) -> Result<(String, Effects), PluginError> {
        if code.len() > 64 * 1024 {
            return Err(PluginError::Load("over 64 KiB".into()));
        }
        if !self.plugins.iter().any(|p| p.init) && self.index("user").is_none() {
            self.load(editor, "user", "")?;
        }
        let target = self
            .plugins
            .iter()
            .find(|p| p.init)
            .or_else(|| self.plugins.iter().find(|p| p.name == "user"))
            .ok_or_else(|| PluginError::Load("no user context".into()))?;
        let (owner, env) = (target.owner, target._env.clone());
        boundary::eval(&self.lua, &self.shared, editor, owner, &env, code)
    }

    /// Serves a [`dragon_core::Request::Plugin`]: `op`, asked for while
    /// `by` acted, reading files with `read`. Only the user
    /// ([`Owner::BUILTIN`]) and the init script may load, unload or
    /// reload; a plugin may unload itself (DECISIONS 142). The outcome is
    /// the editor's message.
    pub fn serve(
        &mut self,
        editor: &mut Editor,
        by: Owner,
        op: PluginOp,
        read: &dyn Fn(&Path) -> io::Result<Loaded>,
    ) -> Effects {
        let by_init = self
            .plugins
            .iter()
            .find(|p| p.owner == by)
            .is_some_and(|p| p.init);
        // Evaluating code is the user's alone (Stage 14).
        if matches!(op, PluginOp::Eval { .. }) && by != Owner::BUILTIN {
            let who = editor.owner_name(by).unwrap_or("?").to_owned();
            return editor.notify(format_args!("plugin {who} may not evaluate code"));
        }
        let allowed = by == Owner::BUILTIN
            || by_init
            // `:plugin-panel`'s keys (Stage 13a-2).
            || editor.plugin_may(by, dragon_core::Capability::Plugins)
            || matches!(&op, PluginOp::List | PluginOp::Activate { .. })
            || matches!(&op, PluginOp::Unload { name } if self.owner(name) == Some(by));
        if !allowed {
            let who = editor.owner_name(by).unwrap_or("?").to_owned();
            let verb = match op {
                PluginOp::Load { .. } => "load",
                PluginOp::Unload { .. } => "unload",
                PluginOp::Reload { .. }
                | PluginOp::List
                | PluginOp::Activate { .. }
                | PluginOp::Eval { .. } => "reload",
            };
            return editor.notify(format_args!("plugin {who} may not {verb} plugins"));
        }
        match op {
            PluginOp::Eval { code } => match self.eval(editor, &code) {
                Ok((shown, fx)) => fx.or(editor.notify(shown)),
                Err(e) => editor.notify(format_args!("lua: {e}")),
            },
            PluginOp::Load { path } => {
                let path = match self.init_dir() {
                    Some(dir) if by_init && path.is_relative() => dir.join(path),
                    _ => path,
                };
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match read(&path) {
                    Err(e) => editor.notify(format_args!("plugin-load {}: {e}", path.display())),
                    Ok(Loaded::File { path, source }) => {
                        let loaded =
                            self.load_as(editor, &name, &source, Origin::File(path), false, None);
                        self.report(editor, &name, loaded, "loaded")
                    }
                    Ok(Loaded::Package { dir, files }) => {
                        let loaded =
                            self.load_package(editor, &name, &files, PackageSource::Dir(dir));
                        self.report(editor, &name, loaded, "loaded")
                    }
                }
            }
            PluginOp::Unload { name } => match self.unload(editor, &name) {
                Some(fx) => fx.or(editor.notify(format_args!("unloaded {name}"))),
                None => editor.notify(format_args!("no plugin {name:?}")),
            },
            PluginOp::Reload { name } => {
                let Some(i) = self.index(&name) else {
                    return editor.notify(format_args!("no plugin {name:?}"));
                };
                let path = match self.plugins[i].origin.clone() {
                    Origin::Inline => {
                        return editor.notify(format_args!("{name} has no file to reload"));
                    }
                    // Compiled in: its files are the same; it runs again.
                    Origin::Package {
                        source: PackageSource::Bundled,
                        files,
                    } => {
                        let reloaded = self.reload_package(editor, &name, &files);
                        return self.report(editor, &name, reloaded, "reloaded");
                    }
                    Origin::File(path)
                    | Origin::Package {
                        source: PackageSource::Dir(path),
                        ..
                    } => path,
                };
                let reloaded = match read(&path) {
                    Err(e) => {
                        return editor
                            .notify(format_args!("plugin-reload {}: {e}", path.display()));
                    }
                    Ok(Loaded::File { source, .. }) => self.reload(editor, &name, &source),
                    Ok(Loaded::Package { files, .. }) => self.reload_package(editor, &name, &files),
                };
                self.report(editor, &name, reloaded, "reloaded")
            }
            PluginOp::Activate { name, .. } => {
                // The app serves lazy plugins; a host alone has none.
                editor.notify(format_args!("no lazy plugin {name:?}"))
            }
            PluginOp::List => {
                let names: Vec<&str> = self.names().collect();
                if names.is_empty() {
                    editor.notify("no plugins loaded")
                } else {
                    editor.notify(format_args!("plugins: {}", names.join(", ")))
                }
            }
        }
    }

    /// The message for a load or reload of `name`: `done` unless the
    /// plugin set one itself; the error, and whether `name` is still
    /// loaded after a failed reload.
    fn report(
        &self,
        editor: &mut Editor,
        name: &str,
        outcome: Result<Effects, PluginError>,
        done: &str,
    ) -> Effects {
        match outcome {
            Ok(fx) if fx.message => fx,
            Ok(fx) => fx.or(editor.notify(format_args!("{done} {name}"))),
            Err(e @ PluginError::AlreadyLoaded(_)) => editor.notify(e),
            Err(e) if done == "reloaded" && self.owner(name).is_none() => {
                unloaded().or(editor.notify(format_args!("{name}: {e}; unloaded")))
            }
            Err(e) => editor.notify(format_args!("{name}: {e}")),
        }
    }

    /// The directory of the init script, if one is loaded.
    fn init_dir(&self) -> Option<&Path> {
        self.plugins
            .iter()
            .find(|p| p.init)
            .and_then(|p| match &p.origin {
                Origin::File(path) => Some(path.as_path()),
                _ => None,
            })
            .and_then(Path::parent)
    }

    /// Applies new limits: the memory limit now, the budgets from the next
    /// entry on (DECISIONS 143).
    pub fn set_limits(&mut self, limits: Limits) {
        self.shared.set_limits(limits);
        // Below what is in use, the next allocation fails (and is reported
        // as `Memory`); the VM stays usable.
        let _ = self.lua.set_memory_limit(limits.memory);
    }

    /// The last error a plugin's command or hook raised, taken (each is
    /// also the editor's message).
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

    /// One incremental collection step (after each frame, DECISIONS 144).
    pub fn gc_step(&self) {
        // References the editor dropped (cleared state, removed commands)
        // are released here too, not only at an unload (owner review).
        self.lua.expire_registry_values();
        let _ = self.lua.gc_step();
    }

    /// The editor's answers and fired timers since the last call, then
    /// the tasks to resume, oldest first, until `budget` is spent (at
    /// least one resume if any is due): once a frame, before drawing
    /// (design §3). What they changed.
    pub fn resume_due(&mut self, editor: &mut Editor, budget: Duration) -> Effects {
        let start = std::time::Instant::now();
        for (owner, ticket, answer) in editor.take_plugin_answers() {
            self.deliver(owner, ticket, answer);
        }
        let mut fx = Effects::default();
        let mut ran = false;
        for (owner, id) in editor.take_fired_timers() {
            ran = true;
            fx = fx.or(self.fire_timer(editor, owner, id));
        }
        let cancelled: Vec<u64> = self.shared.tasks.borrow_mut().cancelled.drain().collect();
        for id in cancelled {
            for p in &self.plugins {
                editor.cancel_plugin_timer(p.owner, id);
            }
        }
        let mut first = true;
        // Watches' batches (Stage 13d), oldest first, in the budget.
        loop {
            if !first && start.elapsed() >= budget {
                break;
            }
            let next = self.shared.tasks.borrow_mut().watch_events.pop_front();
            let Some((owner, id, events)) = next else {
                break;
            };
            first = false;
            ran = true;
            fx = fx.or(self.watch_callback(editor, owner, id, events));
        }
        // Jobs' output and exits (Stage 13b), oldest first, in the budget.
        loop {
            if !first && start.elapsed() >= budget {
                break;
            }
            let next = self.shared.tasks.borrow_mut().job_events.pop_front();
            let Some((owner, id, event)) = next else {
                break;
            };
            first = false;
            ran = true;
            fx = fx.or(self.job_callback(editor, owner, id, event));
        }
        loop {
            if !first && start.elapsed() >= budget {
                break;
            }
            let next = self.shared.tasks.borrow_mut().ready.pop_front();
            let Some((id, answer)) = next else {
                break;
            };
            first = false;
            ran = true;
            fx = fx.or(self.resume(editor, id, answer));
        }
        // What they emitted and queued is delivered, and the status-line
        // segments they made stale are made again, now: not at the next
        // key (Stage 13e).
        if ran {
            fx = fx.or(editor.flush_events());
        }
        fx
    }

    /// Queues the answer for `owner`'s `ticket` (an answer the frontend
    /// produced: files, opens); the task resumes at the next
    /// [`resume_due`](Self::resume_due).
    pub fn deliver(&mut self, owner: Owner, ticket: u64, answer: dragon_core::IoAnswer) {
        self.shared
            .tasks
            .borrow_mut()
            .deliver(owner, ticket, answer);
    }

    /// Whether tasks are queued to resume or job events wait: the
    /// frontend should not wait for input before the next
    /// [`resume_due`](Self::resume_due).
    pub fn has_ready(&self) -> bool {
        let tasks = self.shared.tasks.borrow();
        !tasks.ready.is_empty() || !tasks.job_events.is_empty() || !tasks.watch_events.is_empty()
    }

    /// A watch's batch of events, for its function at the next
    /// [`resume_due`](Self::resume_due); dropped if the watch is gone. An
    /// error ends the watch.
    pub fn watch_event(
        &mut self,
        owner: Owner,
        id: u64,
        events: Vec<dragon_core::fsjob::WatchEvent>,
    ) {
        let mut tasks = self.shared.tasks.borrow_mut();
        if tasks.watches.get(&id).is_some_and(|w| w.owner == owner) && !events.is_empty() {
            tasks.watch_events.push_back((owner, id, events));
        }
    }

    /// Watches cancelled from Luau since the last call: to stop.
    pub fn take_unwatched(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.shared.tasks.borrow_mut().unwatched)
    }

    /// Runs watch `id`'s function with `events` as `{path, kind}` tables
    /// (an error's with `error`, which ends the watch).
    fn watch_callback(
        &mut self,
        editor: &mut Editor,
        owner: Owner,
        id: u64,
        events: Vec<dragon_core::fsjob::WatchEvent>,
    ) -> Effects {
        use dragon_core::fsjob::WatchKind;
        let f = {
            let mut tasks = self.shared.tasks.borrow_mut();
            let f = match tasks.watches.get(&id) {
                Some(w) if w.owner == owner => self.lua.registry_value::<mlua::Function>(&w.f),
                _ => return Effects::default(),
            };
            if events.iter().any(|e| matches!(e.kind, WatchKind::Error(_))) {
                tasks.watches.remove(&id);
            }
            f
        };
        let due = std::time::Instant::now() + self.shared.limits().hook_budget;
        let before = boundary::seen(editor);
        let lua = &self.lua;
        let result = f
            .and_then(|f| {
                let list = lua.create_table_with_capacity(events.len(), 0)?;
                for e in &events {
                    let t = lua.create_table_with_capacity(0, 3)?;
                    t.raw_set("path", e.path.as_str())?;
                    let kind = match &e.kind {
                        WatchKind::Change => "change",
                        WatchKind::Create => "create",
                        WatchKind::Remove => "remove",
                        WatchKind::Overflow => "overflow",
                        WatchKind::Error(why) => {
                            t.raw_set("error", why.as_str())?;
                            "error"
                        }
                    };
                    t.raw_set("kind", kind)?;
                    list.raw_push(t)?;
                }
                Ok((f, list))
            })
            .map_err(|e| PluginError::Runtime(e.to_string()))
            .and_then(|(f, list)| {
                boundary::enter(lua, &self.shared, owner, due, editor, |h| {
                    f.call::<()>((h, list))
                })
            });
        boundary::settle(editor, &self.shared, owner, before, result)
    }

    /// A job's output or exit, for its callbacks at the next
    /// [`resume_due`](Self::resume_due); dropped if the job is gone.
    pub fn job_event(&mut self, owner: Owner, id: u64, event: dragon_core::procjob::JobEvent) {
        let mut tasks = self.shared.tasks.borrow_mut();
        if tasks.jobs.get(&id).is_some_and(|j| j.owner == owner) {
            tasks.job_events.push_back((owner, id, event));
        }
    }

    /// What scripts asked of their jobs since the last call.
    pub fn take_job_ops(&mut self) -> Vec<(Owner, u64, JobOp)> {
        std::mem::take(&mut self.shared.tasks.borrow_mut().job_ops)
    }

    /// Puts back ops for jobs not started yet, ahead of newer ones.
    pub fn keep_job_ops(&mut self, mut ops: Vec<(Owner, u64, JobOp)>) {
        let mut tasks = self.shared.tasks.borrow_mut();
        ops.append(&mut tasks.job_ops);
        tasks.job_ops = ops;
    }

    /// Whether job `id` is live for its plugin (spawned, not exited).
    pub fn job_alive(&self, id: u64) -> bool {
        self.shared.tasks.borrow().jobs.contains_key(&id)
    }

    /// Runs job `id`'s function for `event` (an exit ends the job).
    fn job_callback(
        &mut self,
        editor: &mut Editor,
        owner: Owner,
        id: u64,
        event: dragon_core::procjob::JobEvent,
    ) -> Effects {
        use dragon_core::procjob::JobEvent;
        let f = {
            let mut tasks = self.shared.tasks.borrow_mut();
            let exit = matches!(event, JobEvent::Exit { .. });
            let fns = match tasks.jobs.get(&id) {
                Some(j) if j.owner == owner => j,
                _ => return Effects::default(),
            };
            let key = match &event {
                JobEvent::Stdout(_) => fns.on_stdout.as_ref(),
                JobEvent::Stderr(_) => fns.on_stderr.as_ref(),
                JobEvent::Exit { .. } => fns.on_exit.as_ref(),
            };
            let f = key.map(|k| self.lua.registry_value::<mlua::Function>(k));
            if exit {
                tasks.jobs.remove(&id);
            }
            f
        };
        let Some(f) = f else {
            return Effects::default();
        };
        let due = std::time::Instant::now() + self.shared.limits().hook_budget;
        let before = boundary::seen(editor);
        let lua = &self.lua;
        let result = f
            .map_err(|e| PluginError::Runtime(e.to_string()))
            .and_then(|f| {
                boundary::enter(lua, &self.shared, owner, due, editor, |h| match event {
                    JobEvent::Stdout(s) | JobEvent::Stderr(s) => f.call::<()>((h, s)),
                    JobEvent::Exit {
                        code,
                        signal,
                        error,
                    } => f.call::<()>((h, code, signal, error)),
                })
            });
        boundary::settle(editor, &self.shared, owner, before, result)
    }

    /// The user's shell, for `path.shell()` (`$SHELL` until set).
    pub fn set_shell(&self, shell: &str) {
        *self.shared.shell.borrow_mut() = shell.to_owned();
    }

    /// The home directory and the directory Dragon started in, for
    /// `path.home()` and `path.start()`.
    pub fn set_places(&self, home: &Path, start: &Path, data: &Path) {
        *self.shared.places.borrow_mut() = (home.to_owned(), start.to_owned(), data.to_owned());
    }

    /// Live tasks of `owner`.
    pub fn live_tasks(&self, owner: Owner) -> usize {
        self.shared.tasks.borrow().live(owner)
    }

    /// Resumes task `id` (starts it with `None`): an entry with a fresh
    /// command budget, its handle live for the resume only.
    fn resume(
        &mut self,
        editor: &mut Editor,
        id: u64,
        answer: Option<dragon_core::IoAnswer>,
    ) -> Effects {
        let found = self
            .shared
            .tasks
            .borrow()
            .list
            .iter()
            .find(|t| t.id == id)
            .map(|t| (t.owner, t.thread.clone(), t.slot.clone(), t.handle.clone()));
        let Some((owner, thread, slot, handle)) = found else {
            return Effects::default();
        };
        let due = std::time::Instant::now() + self.shared.limits().command_budget;
        let before = boundary::seen(editor);
        let shared = Rc::clone(&self.shared);
        let lua = &self.lua;
        let result = boundary::enter(lua, &shared, owner, due, editor, |h| {
            let args = match answer {
                None => None,
                Some(answer) => Some(tasks::answer_values(lua, answer)?),
            };
            slot.raw_set("h", h)?;
            shared.current_task.set(Some(id));
            let resumed = match args {
                None => thread.resume::<mlua::MultiValue>(handle),
                Some(values) => thread.resume::<mlua::MultiValue>(values),
            };
            shared.current_task.set(None);
            slot.raw_set("h", mlua::Value::Nil)?;
            resumed.map(drop)
        });
        let waiting = self
            .shared
            .tasks
            .borrow()
            .list
            .iter()
            .any(|t| t.id == id && t.waiting.is_some());
        let result = match (result, thread.status()) {
            (Err(e), _) => Err(e),
            (Ok(()), mlua::thread::ThreadStatus::Resumable) if !waiting => Err(PluginError::Runtime(
                "a task waits only in ed calls (input, confirm, files); coroutine.yield ended it"
                    .into(),
            )),
            (Ok(()), _) => Ok(()),
        };
        if result.is_err() || thread.status() != mlua::thread::ThreadStatus::Resumable {
            self.shared.tasks.borrow_mut().end(id);
        }
        boundary::settle(editor, &self.shared, owner, before, result)
    }

    /// Runs timer `id`'s function, if it still has one; a one-shot
    /// timer's goes after.
    fn fire_timer(&mut self, editor: &mut Editor, owner: Owner, id: u64) -> Effects {
        let run = {
            let tasks = self.shared.tasks.borrow();
            match tasks.timers.get(&id) {
                Some(t) if t.owner == owner => {
                    Some((self.lua.registry_value::<mlua::Function>(&t.run), t.every))
                }
                _ => None,
            }
        };
        let Some((run, every)) = run else {
            editor.cancel_plugin_timer(owner, id);
            return Effects::default();
        };
        if !every {
            self.shared.tasks.borrow_mut().timers.remove(&id);
        }
        let due = std::time::Instant::now() + self.shared.limits().command_budget;
        let before = boundary::seen(editor);
        let result = run
            .map_err(|e| PluginError::Runtime(e.to_string()))
            .and_then(|f| {
                boundary::enter(&self.lua, &self.shared, owner, due, editor, |h| {
                    f.call::<()>(h)
                })
            });
        boundary::settle(editor, &self.shared, owner, before, result)
    }

    /// The VM, for benchmarks.
    #[doc(hidden)]
    pub fn lua(&self) -> &Lua {
        &self.lua
    }
}
#[cfg(test)]
mod api_tests;
#[cfg(test)]
mod audit_tests;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod lines_tests;
#[cfg(test)]
mod operator_tests;
#[cfg(test)]
mod platform_tests;
#[cfg(test)]
mod review_tests;
