//! The plugin host in the app (Stage 12c, DECISIONS 141–144): the init
//! script, the plugin requests, the limits, the collector; and (Stage
//! 13a-2) the bundled plugins, lazy until first used, and packages read
//! from directories.
//!
//! The VM is made only when something is loaded: with no init script,
//! no `plugin-load` and no bundled plugin used, Flash runs without one.
//!
//! A lazy bundled plugin has two owners while it waits: `<name>-stub`
//! holds a command per manifest entry, each asking for the plugin to load
//! and then running the real command; `<name>-keys` holds the manifest's
//! keys, bound again by name whenever the plugin loads, unloads or
//! reloads (a binding holds a command, which those replace).

use std::collections::HashMap;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flash_core::{
    Context, Editor, Effects, OptionId, OptionValue, Owner, PluginOp, Text, ViewId, trace,
};
use flash_plugin::{Host, Limits, Loaded, PackageFiles, PackageSource};

use crate::bundled::{self, Bundled, MANIFEST};
use crate::manifest::Manifest;

/// The init script: `cli` (`--init`), else
/// `$XDG_CONFIG_HOME/flash/init.luau`, else `$HOME/.config/flash/init.luau`.
pub fn init_path(cli: Option<PathBuf>) -> Option<PathBuf> {
    init_path_from(cli, env::var_os("XDG_CONFIG_HOME"), env::var_os("HOME"))
}

/// [`init_path`] with the environment given (an empty variable is unset).
pub fn init_path_from(
    cli: Option<PathBuf>,
    xdg: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    let nonempty = |v: Option<OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    cli.or_else(|| nonempty(xdg).map(|d| d.join("flash/init.luau")))
        .or_else(|| nonempty(home).map(|h| h.join(".config/flash/init.luau")))
}

/// The plugin folder: `$XDG_CONFIG_HOME/flash/plugins`, else
/// `$HOME/.config/flash/plugins`. A bundled plugin's package there,
/// `<folder>/<name>/`, is run instead of the compiled-in one (owner
/// 2026-12-03, DECISIONS 178).
pub fn plugin_dir() -> Option<PathBuf> {
    plugin_dir_from(env::var_os("XDG_CONFIG_HOME"), env::var_os("HOME"))
}

/// [`plugin_dir`] with the environment given (an empty variable is unset).
pub fn plugin_dir_from(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let nonempty = |v: Option<OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    nonempty(xdg)
        .map(|d| d.join("flash/plugins"))
        .or_else(|| nonempty(home).map(|h| h.join(".config/flash/plugins")))
}

/// The plugin limits the options set (DECISIONS 143).
pub fn limits_from(editor: &Editor) -> Limits {
    let int = |id: OptionId, default: i64| match editor.option(id, None) {
        Some(OptionValue::Int(n)) => n,
        _ => default,
    };
    let ms = |id, default| Duration::from_millis(u64::try_from(int(id, default)).unwrap_or(1));
    Limits {
        memory: usize::try_from(int(OptionId::PLUGIN_MEMORY_MIB, 16)).unwrap_or(16) << 20,
        command_budget: ms(OptionId::PLUGIN_COMMAND_MS, 50),
        hook_budget: ms(OptionId::PLUGIN_HOOK_MS, 1),
    }
}

/// The plugin VM, once something has been loaded.
#[derive(Default)]
pub struct Plugins {
    host: Option<Host>,
    /// Every source read, in order: the init script's, then each plugin
    /// file's (its canonical path), with its content hash: a trace's
    /// fingerprint (owner review of 12c).
    loaded: Vec<(String, u64)>,
    /// The limits the host last had set.
    applied: Option<Limits>,
    /// The bundled plugins not disabled (Stage 13a-2).
    lazy: Vec<Lazy>,
    /// Whether they were registered.
    registered: bool,
    /// Home, start and trash directories for plugin files (Stage 13a-2),
    /// read from the environment once.
    places: Option<crate::files::Places>,
    /// Plugin programs on their threads (Stage 13b); none: run at once,
    /// here (a replay, a test).
    procs: Option<crate::procs::Procs>,
    /// Programs found on `PATH`, by name (looked up once).
    which: HashMap<String, Option<PathBuf>>,
    /// Long-lived plugin programs (Stage 13b); none: `ed:spawn` is
    /// refused (a replay, a test without one).
    jobs: Option<crate::procs::Jobs>,
    /// File watches (Stage 13d); none: `ed:watch` fails (a replay, a test
    /// without one).
    watcher: Option<crate::watch::Watcher>,
    /// Plugin terminals (Stage 13d-2); none: `ed:terminal` fails (a
    /// replay, a test without them).
    terminals: Option<crate::terminals::Terminals>,
    /// `path.shell()`, if not `$SHELL` (tests).
    shell: Option<String>,
    /// The plugin folder ([`plugin_dir`]); none: only compiled-in
    /// plugins (tests, unless they set one).
    plugin_dir: Option<PathBuf>,
}

/// A bundled plugin, and what stands in for it until it loads.
struct Lazy {
    bundle: &'static Bundled,
    /// Its copy in the plugin folder, run instead of the compiled-in one.
    dir: Option<PathBuf>,
    manifest: Manifest,
    /// Its stub commands' owner, while it is not loaded.
    stub: Option<Owner>,
    /// The owner of its manifest's keys.
    keys: Option<Owner>,
    /// A user plugin of its name replaced it.
    shadowed: bool,
}

/// Files in a package directory, at most, and the bytes of each.
const MAX_PACKAGE_FILES: usize = 256;
const MAX_MODULE_BYTES: u64 = 1 << 20;
/// Directories deep inside a package, at most.
const MAX_PACKAGE_DEPTH: usize = 8;

/// Reads the package at `dir` (canonical): its manifest, whose name must
/// be the directory's, and its `.luau` modules (symlinks are not
/// followed). Errors are `InvalidData` with the reason.
pub fn read_package(dir: &Path) -> io::Result<(Manifest, PackageFiles)> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let text = fs::read_to_string(dir.join(MANIFEST))?;
    let manifest = crate::manifest::parse(&text).map_err(bad)?;
    let stem = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    if stem.as_deref() != Some(manifest.name.as_str()) {
        return Err(bad(format!(
            "{MANIFEST} names {:?}, its directory {:?}",
            manifest.name,
            stem.unwrap_or_default()
        )));
    }
    let mut files = PackageFiles::new();
    let mut todo = vec![(dir.to_owned(), String::new(), 0usize)];
    while let Some((at, prefix, depth)) = todo.pop() {
        for entry in fs::read_dir(&at)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = format!("{prefix}{name}");
            if kind.is_dir() && depth < MAX_PACKAGE_DEPTH {
                todo.push((entry.path(), format!("{rel}/"), depth + 1));
            } else if kind.is_file() && name.ends_with(".luau") {
                if files.len() >= MAX_PACKAGE_FILES {
                    return Err(bad(format!("over {MAX_PACKAGE_FILES} modules")));
                }
                if entry.metadata()?.len() > MAX_MODULE_BYTES {
                    return Err(bad(format!("{rel}: over {MAX_MODULE_BYTES} bytes")));
                }
                files.insert(rel, fs::read_to_string(entry.path())?);
            }
        }
    }
    Ok((manifest, files))
}

/// A hash of a package's files, for a trace's fingerprint.
fn package_hash(files: &PackageFiles) -> u64 {
    let joined: String = files
        .iter()
        .map(|(path, source)| format!("{path}\0{source}\0"))
        .collect();
    trace::content_hash(&Text::from(joined.as_str()))
}

impl Plugins {
    /// The host, if a VM was made.
    pub fn host(&self) -> Option<&Host> {
        self.host.as_ref()
    }

    /// Runs the init script at `path` as plugin `init`, if it exists. A
    /// failure is the editor's message; the editor goes on (§2.11). The
    /// plugins it asks for are queued as requests, served next.
    pub fn load_init(&mut self, editor: &mut Editor, path: Option<&Path>) -> Effects {
        // The core's capability gate resolves grants where the workers do
        // (ADR-019).
        self.sync_places(editor);
        // The bundled plugins' stubs first: the init script may run them,
        // or load a plugin of the same name in their place.
        let bundled = self.register_bundled(editor);
        let Some(path) = path else {
            return bundled;
        };
        let source = match fs::read_to_string(path) {
            Ok(source) => source,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Effects::default(),
            Err(e) => return editor.notify(format_args!("init {}: {e}", path.display())),
        };
        self.loaded.push((
            "init".to_owned(),
            trace::content_hash(&Text::from(source.as_str())),
        ));
        let Some(host) = self.ensure(editor) else {
            return Effects::default();
        };
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        match host.load_init(editor, &path, &source) {
            Ok(fx) => fx,
            Err(e) => editor.notify(format_args!("init: {e}")),
        }
    }

    /// Serves a plugin request (`Host::serve`, reading files and package
    /// directories from disk), and the requests only the app can serve: a
    /// lazy plugin's activation, a load that replaces a bundled plugin,
    /// the list with the lazy ones. With no VM yet, only a load makes one.
    pub fn serve(&mut self, editor: &mut Editor, by: Owner, op: PluginOp) -> Effects {
        match op {
            PluginOp::Activate {
                name,
                command,
                arg,
                count,
                view,
            } => return self.activate(editor, by, &name, &command, arg, count, view),
            PluginOp::List => return self.list(editor),
            // A bundled plugin run from its folder copy: read again.
            PluginOp::Reload { ref name } if self.folder_loaded(name).is_some() => {
                return self.reload_from_folder(editor, name);
            }
            _ => {}
        }
        if self.host.is_none() {
            match &op {
                PluginOp::Unload { name } | PluginOp::Reload { name } => {
                    return editor.notify(format_args!("no plugin {name:?}"));
                }
                _ => {}
            }
        }
        // A plugin loaded under a bundled one's name replaces it (design
        // §1): the stub, or the bundled plugin itself, goes first.
        let name = match &op {
            PluginOp::Load { path } => {
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.shadow(editor, &name);
                name
            }
            PluginOp::Unload { name } | PluginOp::Reload { name } => name.clone(),
            _ => String::new(),
        };
        // Its programs go with it (Stage 13b): killed once it is gone.
        let before = self.host.as_ref().and_then(|h| h.owner(&name));
        let read = std::cell::RefCell::new(Vec::new());
        let fx = match self.ensure(editor) {
            // The canonical path: what a grant in config.toml names.
            Some(host) => host.serve(editor, by, op, &|p| {
                let path = fs::canonicalize(p)?;
                if path.is_dir() {
                    let (_, files) = read_package(&path)?;
                    read.borrow_mut()
                        .push((path.display().to_string(), package_hash(&files)));
                    return Ok(Loaded::Package { dir: path, files });
                }
                let text = fs::read_to_string(&path)?;
                let hash = trace::content_hash(&Text::from(text.as_str()));
                read.borrow_mut().push((path.display().to_string(), hash));
                Ok(Loaded::File { path, source: text })
            }),
            None => Effects::default(),
        };
        self.loaded.extend(read.into_inner());
        if let Some(old) = before
            && self.host.as_ref().and_then(|h| h.owner(&name)) != Some(old)
        {
            if let Some(procs) = &self.procs {
                procs.kill_owner(old);
            }
            if let Some(jobs) = &self.jobs {
                jobs.kill_owner(old);
            }
            if let Some(watcher) = &self.watcher {
                watcher.remove_owner(old);
            }
            if let Some(terminals) = &mut self.terminals {
                terminals.kill_owner(old);
            }
        }
        fx.or(self.settle(editor, &name))
    }

    /// Registers the bundled plugins the config leaves on: a stub and its
    /// keys for each lazy one, a load for one with no commands (once).
    fn register_bundled(&mut self, editor: &mut Editor) -> Effects {
        if self.registered {
            return Effects::default();
        }
        self.registered = true;
        let mut fx = Effects::default();
        for bundle in bundled::all() {
            if editor.plugin_disabled(bundle.name) {
                continue;
            }
            let (dir, manifest) = match self.folder_copy(editor, bundle.name, &mut fx) {
                Some((dir, m)) => (Some(dir), m),
                None => match bundle.manifest() {
                    Ok(m) => (None, m),
                    Err(e) => {
                        fx = fx.or(editor.notify(e));
                        continue;
                    }
                },
            };
            let eager = manifest.commands.is_empty()
                && manifest.events.is_empty()
                && manifest.overrides.is_empty();
            self.lazy.push(Lazy {
                bundle,
                dir,
                manifest,
                stub: None,
                keys: None,
                shadowed: false,
            });
            let i = self.lazy.len() - 1;
            fx = fx.or(if eager {
                self.load_bundled(editor, i).unwrap_or_else(|fx| fx)
            } else {
                self.settle(editor, bundle.name)
            });
        }
        fx
    }

    /// Sets the plugin folder ([`plugin_dir`]); before [`Self::load_init`].
    pub fn set_plugin_dir(&mut self, dir: Option<PathBuf>) {
        self.plugin_dir = dir;
    }

    /// Bundled plugin `name`'s copy in the plugin folder, if there is one
    /// that reads as a package: its directory and manifest. One that does
    /// not is reported, and the compiled-in plugin is used.
    fn folder_copy(
        &self,
        editor: &mut Editor,
        name: &str,
        fx: &mut Effects,
    ) -> Option<(PathBuf, Manifest)> {
        let dir = self.plugin_dir.as_ref()?.join(name);
        if !dir.join(MANIFEST).is_file() {
            return None;
        }
        let dir = fs::canonicalize(&dir).unwrap_or(dir);
        match read_package(&dir) {
            Ok((manifest, _)) => Some((dir, manifest)),
            Err(e) => {
                *fx = fx.or(editor.notify(format_args!(
                    "{}: {e}; the built-in {name} is used",
                    dir.display()
                )));
                None
            }
        }
    }

    /// The files bundled plugin `i` runs: its folder copy's, read now (so
    /// an edit shows at the next load), else the compiled-in ones.
    fn bundled_files(&self, i: usize) -> Result<PackageFiles, String> {
        let l = &self.lazy[i];
        match &l.dir {
            Some(dir) => read_package(dir)
                .map(|(_, files)| files)
                .map_err(|e| format!("{}: {e}", dir.display())),
            None => Ok(l.bundle.package()),
        }
    }

    /// The lazy entry of `name` if it is loaded from its folder copy.
    fn folder_loaded(&self, name: &str) -> Option<usize> {
        let i = self.lazy_index(name)?;
        let loaded = self.host.as_ref().is_some_and(|h| h.owner(name).is_some());
        (loaded && self.lazy[i].dir.is_some()).then_some(i)
    }

    /// `:plugin-reload` of a plugin run from its folder copy: its files
    /// read again and run in place of the loaded ones.
    fn reload_from_folder(&mut self, editor: &mut Editor, name: &str) -> Effects {
        let Some(i) = self.folder_loaded(name) else {
            return Effects::default();
        };
        let files = match self.bundled_files(i) {
            Ok(files) => files,
            Err(e) => return editor.notify(e),
        };
        let Some(host) = self.host.as_mut() else {
            return Effects::default();
        };
        let fx = match host.reload_package(editor, name, &files) {
            Ok(fx) if fx.message => fx,
            Ok(fx) => fx.or(editor.notify(format_args!("reloaded {name}"))),
            Err(e) if host.owner(name).is_none() => {
                editor.notify(format_args!("{name}: {e}; unloaded"))
            }
            Err(e) => editor.notify(format_args!("{name}: {e}")),
        };
        self.loaded
            .push((flash_core::bundled_source(name), package_hash(&files)));
        fx.or(self.settle(editor, name))
    }

    /// The live lazy entry for `name`, not replaced.
    fn lazy_index(&self, name: &str) -> Option<usize> {
        self.lazy
            .iter()
            .position(|l| l.bundle.name == name && !l.shadowed)
    }

    /// After a load, unload or reload of `name`: if it is a bundled plugin
    /// not loaded now, its stub is back; its manifest keys are bound again
    /// by name, to whichever command holds the name now.
    fn settle(&mut self, editor: &mut Editor, name: &str) -> Effects {
        let Some(i) = self.lazy_index(name) else {
            return Effects::default();
        };
        let loaded = self.host.as_ref().is_some_and(|h| h.owner(name).is_some());
        let mut fx = Effects::default();
        if !loaded && self.lazy[i].stub.is_none() {
            fx = fx.or(self.add_stub(editor, i));
        }
        fx.or(self.bind_manifest_keys(editor, i))
    }

    /// `<name>-stub` with a command per manifest entry, each activating
    /// the plugin.
    fn add_stub(&mut self, editor: &mut Editor, i: usize) -> Effects {
        let name = self.lazy[i].bundle.name;
        let owner = match editor.new_owner(&format!("{name}-stub")) {
            Ok(o) => o,
            Err(e) => return editor.notify(format_args!("bundled {name}: {e}")),
        };
        let mut fx = Effects::default();
        for (command, doc) in &self.lazy[i].manifest.commands {
            let (plugin, cmd) = (name.to_owned(), command.clone());
            let body =
                move |ed: &mut Editor, cx: &Context<'_>| ed.activate_plugin(&plugin, &cmd, cx);
            if let Err(e) = editor.register_command(command, owner, doc, body) {
                fx = fx.or(editor.notify(format_args!("bundled {name}: {command}: {e}")));
            }
        }
        // An override: its first run loads the plugin, whose own override
        // then runs (Stage 13e).
        for (command, doc) in &self.lazy[i].manifest.overrides {
            let (plugin, cmd) = (name.to_owned(), command.clone());
            let body =
                move |ed: &mut Editor, cx: &Context<'_>| ed.activate_plugin(&plugin, &cmd, cx);
            if let Err(e) = editor.override_command(command, owner, doc, body) {
                fx = fx.or(editor.notify(format_args!("bundled {name}: {command}: {e}")));
            }
        }
        // An event trigger: the first such event loads it (Stage 13c).
        if !self.lazy[i].manifest.events.is_empty() {
            let plugin = name.to_owned();
            let body = move |ed: &mut Editor, _: &[flash_core::EditorEvent]| {
                ed.activate_plugin(&plugin, "", &Context::default())
            };
            if let Err(e) = editor.subscribe(flash_core::EventKinds::PENDING, owner, body) {
                fx = fx.or(editor.notify(format_args!("bundled {name}: {e}")));
            }
        }
        self.lazy[i].stub = Some(owner);
        fx
    }

    /// Binds the manifest's keys under `<name>-keys`, by mode.
    fn bind_manifest_keys(&mut self, editor: &mut Editor, i: usize) -> Effects {
        let name = self.lazy[i].bundle.name;
        let owner = match self.lazy[i].keys {
            Some(o) => o,
            None => match editor.new_owner(&format!("{name}-keys")) {
                Ok(o) => {
                    self.lazy[i].keys = Some(o);
                    o
                }
                Err(e) => return editor.notify(format_args!("bundled {name}: {e}")),
            },
        };
        let mut modes: Vec<&str> = self.lazy[i]
            .manifest
            .keys
            .iter()
            .map(|(m, _, _)| m.as_str())
            .collect();
        modes.dedup();
        let mut fx = Effects::default();
        for mode in modes {
            let Some(id) = editor.modes().id(mode) else {
                fx = fx.or(editor.notify(format_args!("bundled {name}: no mode {mode:?}")));
                continue;
            };
            let binds: Vec<(&str, &str)> = self.lazy[i]
                .manifest
                .keys
                .iter()
                .filter(|(m, _, _)| m == mode)
                .map(|(_, k, c)| (k.as_str(), c.as_str()))
                .collect();
            if let Err(e) = editor.bind_keys(owner, id, &binds) {
                fx = fx.or(editor.notify(format_args!("bundled {name}: {e}")));
            }
        }
        fx
    }

    /// Loads bundled plugin `i` in place of its stub. On failure the stub
    /// is back and the message says why (`Err`).
    fn load_bundled(&mut self, editor: &mut Editor, i: usize) -> Result<Effects, Effects> {
        let bundle = self.lazy[i].bundle;
        let files = match self.bundled_files(i) {
            Ok(files) => files,
            Err(e) => return Err(editor.notify(e)),
        };
        if let Some(stub) = self.lazy[i].stub.take() {
            editor.remove_owner(stub);
        }
        let loaded = match self.ensure(editor) {
            Some(host) => host.load_package(editor, bundle.name, &files, PackageSource::Bundled),
            None => return Err(self.settle(editor, bundle.name)),
        };
        match loaded {
            Ok(fx) => {
                self.loaded.push((
                    flash_core::bundled_source(bundle.name),
                    package_hash(&files),
                ));
                Ok(fx.or(self.settle(editor, bundle.name)))
            }
            Err(e) => {
                let fx = editor.notify(format_args!("{}: {e}", bundle.name));
                Err(fx.or(self.settle(editor, bundle.name)))
            }
        }
    }

    /// A stub ran: loads its plugin (if it is not loaded yet), then runs
    /// the command it stood for with the stub's context.
    /// The command runs as `by`, who ran the stub (review of 13e: a stub
    /// of an override of a core command must not run it as the editor).
    #[allow(clippy::too_many_arguments)]
    fn activate(
        &mut self,
        editor: &mut Editor,
        by: Owner,
        name: &str,
        command: &str,
        arg: Option<String>,
        count: Option<usize>,
        view: Option<ViewId>,
    ) -> Effects {
        let Some(i) = self.lazy_index(name) else {
            return editor.notify(format_args!("no lazy plugin {name:?}"));
        };
        let mut fx = Effects::default();
        let cx = Context {
            view: view.filter(|&v| editor.view(v).is_some()),
            count: count.and_then(std::num::NonZeroUsize::new),
            arg: arg.as_deref(),
        };
        if self.lazy[i].stub.is_some() {
            match self.load_bundled(editor, i) {
                Ok(loaded) => fx = loaded,
                // An overridden command still runs, as if not overridden
                // (a save is never lost to a plugin that failed).
                Err(failed) => {
                    let overridden = self.lazy[i]
                        .manifest
                        .overrides
                        .iter()
                        .any(|(c, _)| c == command);
                    return match self.lazy[i].stub {
                        Some(stub) if overridden => {
                            failed.or(editor.acting_as(by, |ed| ed.run_beneath(stub, command, &cx)))
                        }
                        _ => failed,
                    };
                }
            }
        }
        // An event trigger loads it and runs nothing.
        if command.is_empty() {
            return fx;
        }
        fx.or(editor.acting_as(by, |ed| ed.run_named(command, &cx)))
    }

    /// A plugin of bundled `name`'s name is about to load: the bundled
    /// one's stub and keys go, and the bundled plugin if it is loaded.
    fn shadow(&mut self, editor: &mut Editor, name: &str) {
        let Some(i) = self.lazy_index(name) else {
            return;
        };
        let bundled_loaded = self.host.as_ref().and_then(|h| h.owner(name)).is_some();
        if bundled_loaded && let Some(host) = &mut self.host {
            host.unload(editor, name);
        }
        let lazy = &mut self.lazy[i];
        lazy.shadowed = true;
        for owner in [lazy.stub.take(), lazy.keys.take()].into_iter().flatten() {
            editor.remove_owner(owner);
        }
    }

    /// `:plugin-list`: the loaded plugins, then the lazy ones.
    fn list(&mut self, editor: &mut Editor) -> Effects {
        let mut names: Vec<String> = self
            .host
            .as_ref()
            .map(|h| h.names().map(str::to_owned).collect())
            .unwrap_or_default();
        for l in &self.lazy {
            if !l.shadowed && l.stub.is_some() {
                names.push(format!("{} (lazy)", l.bundle.name));
            }
        }
        if names.is_empty() {
            editor.notify("no plugins loaded")
        } else {
            editor.notify(format_args!("plugins: {}", names.join(", ")))
        }
    }

    /// Gives the editor the places plugin paths resolve under, so the
    /// core's capability gate checks paths as the workers here do
    /// (ADR-019).
    pub fn sync_places(&mut self, editor: &mut Editor) {
        let places = self.places().to_core();
        if editor.plugin_places() != Some(&places) {
            editor.set_plugin_places(places);
        }
    }

    /// Where plugin paths resolve (the environment's, unless set).
    pub fn places(&mut self) -> &crate::files::Places {
        self.places
            .get_or_insert_with(crate::files::Places::from_env)
    }

    /// Runs plugin jobs (`ed:spawn`) on `jobs` from now on.
    pub fn set_jobs(&mut self, jobs: crate::procs::Jobs) {
        self.jobs = Some(jobs);
    }

    /// Applies the scripts' job ops: to jobs started; kept for jobs whose
    /// spawn is not served yet; dropped for jobs gone.
    fn apply_job_ops(&mut self) {
        let (Some(host), Some(jobs)) = (&mut self.host, &self.jobs) else {
            return;
        };
        let mut kept = Vec::new();
        for (owner, id, op) in host.take_job_ops() {
            if jobs.knows(id) {
                jobs.apply(owner, id, op);
            } else if host.job_alive(id) {
                kept.push((owner, id, op));
            }
        }
        host.keep_job_ops(kept);
    }

    /// A job's output or exit, for its plugin's callbacks.
    pub fn job_event(&mut self, owner: Owner, id: u64, event: flash_core::procjob::JobEvent) {
        if let Some(host) = &mut self.host {
            host.job_event(owner, id, event);
        }
    }

    /// Serves plugin watches (`ed:watch`) with `watcher` from now on.
    pub fn set_watcher(&mut self, watcher: crate::watch::Watcher) {
        self.watcher = Some(watcher);
    }

    /// A watch's batch of events, for its plugin's function.
    pub fn watch_event(
        &mut self,
        owner: Owner,
        id: u64,
        events: Vec<flash_core::fsjob::WatchEvent>,
    ) {
        if let Some(host) = &mut self.host {
            host.watch_event(owner, id, events);
        }
    }

    /// Sets `path.shell()` (tests; `$SHELL` otherwise).
    pub fn set_shell(&mut self, shell: &str) {
        if let Some(host) = &self.host {
            host.set_shell(shell);
        }
        self.shell = Some(shell.to_owned());
    }

    /// Serves plugin terminals (`ed:terminal`) with `terminals` from now
    /// on.
    pub fn set_terminals(&mut self, terminals: crate::terminals::Terminals) {
        self.terminals = Some(terminals);
    }

    /// The plugin terminals, if served.
    pub fn terminals(&self) -> Option<&crate::terminals::Terminals> {
        self.terminals.as_ref()
    }

    /// Bytes for terminal `doc`'s program ([`flash_core::Request::TerminalInput`]).
    pub fn terminal_write(&self, doc: flash_core::DocumentId, bytes: Vec<u8>) {
        if let Some(t) = &self.terminals {
            t.write(doc, bytes);
        }
    }

    /// Terminal `doc`'s program goes ([`flash_core::Request::TerminalClose`]).
    pub fn terminal_close(&mut self, doc: flash_core::DocumentId) {
        if let Some(t) = &mut self.terminals {
            t.kill(doc);
        }
    }

    /// Terminal `doc`'s program ended: its last screen, then its plugin's
    /// `on_exit`.
    pub fn terminal_exit(
        &mut self,
        editor: &mut Editor,
        doc: flash_core::DocumentId,
        code: Option<i32>,
    ) -> Effects {
        let Some((owner, id)) = self
            .terminals
            .as_mut()
            .and_then(|t| t.exited(editor, doc, code))
        else {
            return Effects::default();
        };
        self.job_event(
            owner,
            id,
            flash_core::procjob::JobEvent::Exit {
                code,
                signal: None,
                error: None,
            },
        );
        Effects {
            markers: true,
            ..Effects::default()
        }
    }

    /// Once a frame, before drawing: the screens of the terminals that
    /// drew.
    pub fn refresh_terminals(&self, editor: &mut Editor) -> Effects {
        self.terminals
            .as_ref()
            .map_or_else(Effects::default, |t| t.refresh(editor))
    }

    /// After a frame's layout: each terminal sized to its pane.
    pub fn sync_terminal_sizes(&mut self, editor: &Editor) {
        if let Some(t) = &mut self.terminals {
            t.sync_sizes(&editor.terminal_sizes());
        }
    }

    /// Runs plugin programs on `procs`' threads from now on.
    pub fn set_procs(&mut self, procs: crate::procs::Procs) {
        self.procs = Some(procs);
    }

    /// Sets where plugin paths resolve (tests; a frontend with its own).
    pub fn set_places(&mut self, places: crate::files::Places) {
        if let Some(host) = &self.host {
            host.set_places(&places.home, &places.start, &places.data());
        }
        self.places = Some(places);
    }

    /// Serves a plugin task's file operation or open (Stage 13a-2):
    /// files on `worker` (or here, at once, without one: a replay, a
    /// test), opens through the plugin's `open:` grants. The answer goes
    /// to the host for `ticket`.
    pub fn serve_io(
        &mut self,
        editor: &mut Editor,
        by: Owner,
        ticket: u64,
        op: flash_core::PluginIoOp,
        worker: Option<&crate::files::Files>,
    ) -> Effects {
        self.sync_places(editor);
        let places = self.places().clone();
        match op {
            flash_core::PluginIoOp::Fs(op) => {
                let job = crate::files::job_for(editor, by, op, &places);
                match worker {
                    Some(files) => {
                        if let Err(now) = files.submit(by, ticket, job) {
                            self.deliver_for(editor, by, ticket, flash_core::IoAnswer::Fs(now));
                        }
                    }
                    None => {
                        let result = crate::files::run(&job);
                        self.deliver_for(editor, by, ticket, flash_core::IoAnswer::Fs(result));
                    }
                }
                Effects::default()
            }
            flash_core::PluginIoOp::Run(job) => {
                let checked = crate::procs::check(editor, by, *job, &places, &mut self.which);
                match (checked, &self.procs) {
                    (Err(e), _) => self.deliver_for(editor, by, ticket, flash_core::IoAnswer::Run(Err(e))),
                    (Ok(run), Some(procs)) => {
                        if let Err(now) = procs.submit(by, ticket, run) {
                            self.deliver_for(editor, by, ticket, flash_core::IoAnswer::Run(now));
                        }
                    }
                    (Ok(run), None) => {
                        let result = crate::procs::run_now(&run, |_| {});
                        self.deliver_for(editor, by, ticket, flash_core::IoAnswer::Run(result));
                    }
                }
                Effects::default()
            }
            flash_core::PluginIoOp::Spawn(job) => {
                let fail = |error: String| flash_core::procjob::JobEvent::Exit {
                    code: None,
                    signal: None,
                    error: Some(error),
                };
                let checked = crate::procs::check(editor, by, *job, &places, &mut self.which);
                let started = match (checked, &self.jobs) {
                    (Err(e), _) => Err(e),
                    (Ok(run), Some(jobs)) => jobs.start(by, ticket, run),
                    // A replay starts no long-lived program.
                    (Ok(_), None) => {
                        Err("spawn: not available here (a replay runs no jobs)".into())
                    }
                };
                match started {
                    Err(e) => self.job_event(by, ticket, fail(e)),
                    // Writes made right after `spawn`, at once.
                    Ok(()) => self.apply_job_ops(),
                }
                Effects::default()
            }
            flash_core::PluginIoOp::Secret { name } => {
                let answer = crate::secrets::read(
                    editor,
                    by,
                    &name,
                    |var| std::env::var(var).ok(),
                    &places.home,
                );
                self.deliver(by, ticket, flash_core::IoAnswer::Secret(answer));
                Effects::default()
            }
            flash_core::PluginIoOp::Http(job) => {
                let answer = self.start_http(editor, by, ticket, *job, &places);
                if let Some(now) = answer {
                    self.deliver(by, ticket, flash_core::IoAnswer::Http(now));
                }
                Effects::default()
            }
            flash_core::PluginIoOp::Watch { path } => {
                use flash_core::fsjob::{WatchEvent, WatchKind, encode_path};
                use std::os::unix::ffi::OsStrExt;
                let fail = |why: String| {
                    vec![WatchEvent {
                        path: encode_path(path.as_os_str().as_bytes()),
                        kind: WatchKind::Error(why),
                    }]
                };
                let job = crate::files::job_for(
                    editor,
                    by,
                    flash_core::fsjob::FsOpKind::Stat(path.clone()),
                    &places,
                );
                let checked = crate::files::check(&job, flash_core::FsOp::Read, &path, true);
                match (checked, &self.watcher) {
                    (Err(e), _) => self.watch_event(by, ticket, fail(e)),
                    (Ok(_), None) => self.watch_event(
                        by,
                        ticket,
                        fail("watch: not available here (no watcher)".into()),
                    ),
                    (Ok(real), Some(watcher)) => {
                        if real.is_dir() {
                            watcher.add(by, ticket, real, None);
                        } else {
                            match (real.parent(), real.file_name()) {
                                (Some(dir), Some(name)) => {
                                    watcher.add(by, ticket, dir.to_owned(), Some(name.to_owned()))
                                }
                                _ => self.watch_event(by, ticket, fail("watch: not a file".into())),
                            }
                        }
                    }
                }
                Effects::default()
            }
            flash_core::PluginIoOp::Terminal(job) => {
                let flash_core::term::TermJob { doc, run, env } = *job;
                let fail = |error: String| flash_core::procjob::JobEvent::Exit {
                    code: None,
                    signal: None,
                    error: Some(error),
                };
                // The size of the pane showing it, if one does yet.
                let size = editor
                    .terminal_sizes()
                    .into_iter()
                    .find(|(d, _, _)| *d == doc)
                    .map_or((80, 24), |(_, c, r)| (c, r));
                let checked = crate::procs::check(editor, by, run, &places, &mut self.which);
                let started = match (checked, &mut self.terminals) {
                    _ if !editor.is_terminal(doc) => Err("terminal: its buffer closed".into()),
                    (Err(e), _) => Err(e),
                    (Ok(run), Some(terminals)) => terminals.start(crate::terminals::Start {
                        owner: by,
                        id: ticket,
                        doc,
                        run,
                        env,
                        size,
                    }),
                    (Ok(_), None) => Err("terminal: not available here".into()),
                };
                if let Err(e) = started {
                    let mut screen = editor
                        .terminal_screen(doc)
                        .cloned()
                        .unwrap_or_else(|| flash_core::term::TermScreen::blank(80, 24));
                    screen.exited = Some(None);
                    screen.cursor = None;
                    let fx = editor.set_terminal_screen(doc, screen);
                    self.job_event(by, ticket, fail(e));
                    return fx;
                }
                Effects::default()
            }
            flash_core::PluginIoOp::StopRuns => {
                if let Some(procs) = &self.procs {
                    procs.kill_owner(by);
                }
                Effects::default()
            }
            flash_core::PluginIoOp::Open { path, place } => {
                let grants = crate::files::open_grants(editor, by, &places);
                let dirs: Vec<&Path> = grants.iter().map(PathBuf::as_path).collect();
                let name = editor.owner_name(by).unwrap_or("?").to_owned();
                let checked = crate::files::check_in(&path, &dirs, true, |p| {
                    format!(
                        "plugin {name} may not open {}: add \"open:{}\" to [plugins.{name}] allow",
                        p.display(),
                        p.parent().unwrap_or(p).display()
                    )
                });
                match checked {
                    Ok(path) => {
                        self.deliver(by, ticket, flash_core::IoAnswer::Open(Ok(())));
                        editor.open_file(path, place)
                    }
                    Err(e) => {
                        self.deliver(by, ticket, flash_core::IoAnswer::Open(Err(e)));
                        Effects::default()
                    }
                }
            }
        }
    }

    /// Starts `job` for `by` (Stage 13d D2): its `net:` grant checked,
    /// then curl on the program threads (or here, at once, without them).
    /// `Some` is the answer to give now (a refusal, or the run done here).
    fn start_http(
        &mut self,
        editor: &Editor,
        by: Owner,
        ticket: u64,
        job: flash_core::netjob::HttpJob,
        places: &crate::files::Places,
    ) -> Option<Result<flash_core::netjob::HttpResponse, String>> {
        use flash_core::netjob::{UrlError, check_url};
        let grants = editor.plugin_grants(by).caps;
        match check_url(&job.url, &grants) {
            Ok(_) => {}
            Err(UrlError::Bad(why)) => return Some(Err(why)),
            Err(UrlError::NotGranted(host)) => {
                return Some(Err(editor.refusal(by, flash_core::Capability::Net { host })));
            }
        }
        let curl = self
            .which
            .entry("curl".to_owned())
            .or_insert_with(|| crate::procs::find_on_path("curl"))
            .clone();
        let Some(program) = curl else {
            return Some(Err("http: needs curl on PATH".into()));
        };
        let stdin = match crate::http::config(&job) {
            Ok(c) => c,
            Err(e) => return Some(Err(e)),
        };
        let run = crate::procs::Checked {
            program,
            args: crate::http::args(job.timeout),
            cwd: places.start.clone(),
            stdin: Some(stdin),
            // curl's own `--max-time` ends it first, with its message.
            timeout: job.timeout + std::time::Duration::from_secs(5),
            // The headers fit in the extra MiB; the body is cut after.
            max_output: job.max_bytes.saturating_add(1 << 20),
        };
        match &self.procs {
            Some(procs) => procs
                .submit_http(by, ticket, run, job.max_bytes)
                .err()
                .map(Err),
            None => {
                let raw = crate::procs::run_raw(&run, |_| {});
                match crate::procs::http_answer(raw, job.max_bytes) {
                    flash_core::IoAnswer::Http(r) => Some(r),
                    _ => None,
                }
            }
        }
    }

    /// The answer for `owner`'s `ticket`, for its task.
    pub fn deliver(&mut self, owner: Owner, ticket: u64, answer: flash_core::IoAnswer) {
        if let Some(host) = &mut self.host {
            host.deliver(owner, ticket, answer);
        }
    }

    /// Delivers `answer` either to `editor`'s plugin queue (for WASM plugins,
    /// consumed by `WasmHost::pump`) or to the Luau plugin host.
    pub fn deliver_for(
        &mut self,
        editor: &mut Editor,
        owner: Owner,
        ticket: u64,
        answer: flash_core::IoAnswer,
    ) {
        if editor
            .owner_name(owner)
            .is_some_and(|n| n.starts_with("wasm:"))
        {
            editor.deliver_plugin_io(owner, ticket, answer);
        } else {
            self.deliver(owner, ticket, answer);
        }
    }

    /// The lazy bundled plugins not loaded yet, by name.
    pub fn lazy_names(&self) -> impl Iterator<Item = &str> {
        self.lazy
            .iter()
            .filter(|l| !l.shadowed && l.stub.is_some())
            .map(|l| l.bundle.name)
    }

    /// Serves the plugin requests queued (the init script's loads, and the
    /// loads those queue), leaving every other request queued: what
    /// startup and a replay's start do before the first key.
    pub fn serve_startup(&mut self, editor: &mut Editor) -> Effects {
        let mut fx = Effects::default();
        for _ in 0..crate::replay::ROUNDS {
            let requests = editor.take_plugin_requests();
            if requests.is_empty() {
                break;
            }
            for (by, op) in requests {
                fx = fx.or(self.serve(editor, by, op));
            }
        }
        fx
    }

    /// What a trace records of the plugins: a hash of every source read so
    /// far, in order (the init script and the plugins it loaded), or `None`
    /// when nothing was.
    pub fn fingerprint(&self) -> Option<u64> {
        if self.loaded.is_empty() {
            return None;
        }
        let joined: String = self
            .loaded
            .iter()
            .map(|(name, hash)| format!("{name}\0{hash:x}\n"))
            .collect();
        Some(trace::content_hash(&Text::from(joined.as_str())))
    }

    /// Applies the limit options if they changed since they were last
    /// applied: called after every event's requests, so a `:set` applies
    /// at once, as a config reload does (owner audit 2026-11-29; before,
    /// only `:config-reload` applied them). Three option reads when
    /// nothing changed.
    pub fn sync_limits(&mut self, editor: &Editor) {
        if let Some(host) = &mut self.host {
            let limits = limits_from(editor);
            if self.applied != Some(limits) {
                host.set_limits(limits);
                self.applied = Some(limits);
            }
        }
    }

    /// Keeps plugins' start directory (`path.start()`, `.` in grants, a
    /// run's default `cwd`) on the editor's working directory: after a
    /// `:cd`, a terminal or a formatter starts there (owner 2026-12-02).
    pub fn sync_working_dir(&mut self, editor: &Editor) {
        let Some(dir) = editor.working_dir() else {
            return;
        };
        if self.places().start == dir {
            return;
        }
        let mut places = self.places().clone();
        places.start = dir.to_owned();
        self.set_places(places);
    }

    /// The resumes of one frame together, at most (design §3).
    pub const FRAME_BUDGET: Duration = Duration::from_millis(2);

    /// Once a frame, before drawing: answers delivered, fired timers run,
    /// tasks resumed until [`FRAME_BUDGET`](Self::FRAME_BUDGET) is spent.
    pub fn resume_due(&mut self, editor: &mut Editor) -> Effects {
        self.resume_within(editor, Self::FRAME_BUDGET)
    }

    /// [`resume_due`](Self::resume_due) with another budget (a replay
    /// resumes everything due, to be exact).
    pub fn resume_within(&mut self, editor: &mut Editor, budget: Duration) -> Effects {
        // What scripts asked of their jobs, before their next callbacks;
        // a job's spawn not served yet keeps them for when it starts.
        self.apply_job_ops();
        // Watches cancelled from Luau stop (Stage 13d).
        if let (Some(host), Some(watcher)) = (&mut self.host, &self.watcher) {
            for id in host.take_unwatched() {
                watcher.remove(id);
            }
        }
        match &mut self.host {
            Some(host) => host.resume_due(editor, budget),
            None => {
                // No VM, so nothing of a plugin's to answer.
                editor.take_plugin_answers();
                editor.take_fired_timers();
                Effects::default()
            }
        }
    }

    /// Whether plugin work waits for the next frame: the frontend should
    /// not block on input before it.
    pub fn has_work(&self, editor: &Editor) -> bool {
        editor.has_plugin_work() || self.host.as_ref().is_some_and(Host::has_ready)
    }

    /// One incremental collection step, if a VM exists (after each frame,
    /// DECISIONS 144).
    pub fn gc_step(&self) {
        if let Some(host) = &self.host {
            host.gc_step();
        }
    }

    /// The VM's memory after a full collection (soak tests).
    #[cfg(test)]
    pub(crate) fn collected_memory(&self) -> usize {
        self.host.as_ref().map_or(0, |h| {
            h.collect();
            h.used_memory()
        })
    }

    fn ensure(&mut self, editor: &mut Editor) -> Option<&mut Host> {
        if self.host.is_none() {
            let limits = limits_from(editor);
            match Host::new(limits) {
                Ok(host) => {
                    let places = self
                        .places
                        .get_or_insert_with(crate::files::Places::from_env);
                    host.set_places(&places.home, &places.start, &places.data());
                    if let Some(shell) = &self.shell {
                        host.set_shell(shell);
                    }
                    self.host = Some(host);
                    self.applied = Some(limits);
                }
                Err(e) => {
                    editor.notify(format_args!("plugin: {e}"));
                    return None;
                }
            }
        }
        self.host.as_mut()
    }
}

#[cfg(test)]
#[path = "plugins_tests.rs"]
mod tests;
