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
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use slotmap::SecondaryMap;

use super::{DocumentId, Editor, Owner, Request, ViewId};
use crate::run::RunId;

/// What [`Editor::claim_saves`] calls for the text to write.
type SaveFilter = Arc<dyn Fn(&mut Editor, DocumentId) -> Result<String, String>>;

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
/// config grants it (`[plugins.<name>] allow = [...]`; owner review of
/// 12c), or a compiled-in bundled plugin's default does (Stage 13a-2,
/// design §2). The scoped ones (`fs.*`, `open`, `run`) are checked by
/// the frontend, which does the I/O, against [`Editor::plugin_grants`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Capability {
    /// Save a document to its own path.
    Save,
    /// Start a shell command: a compile (`recompile` included) or a
    /// selection filter.
    Shell,
    /// The system clipboard.
    Clipboard,
    /// Load, unload and reload plugins, as the user may (`:plugin-panel`'s
    /// keys; Stage 13a-2).
    Plugins,
    /// Files under `dir`: read (list, stat, read), write (create, write,
    /// rename, copy into, remove) or trash.
    Fs { op: FsOp, dir: GrantDir },
    /// Open files under `dir` into buffers.
    Open { dir: GrantDir },
    /// Run `program` (a name looked up on `PATH`, or an absolute path).
    Run { program: String },
    /// HTTP requests to `host` (Stage 13d): exact and lowercased, or
    /// `*.example.com` for its subdomains (not the domain itself).
    Net { host: String },
    /// Read the secret `name` that `[secrets]` configures (Stage 13d).
    Secret { name: String },
}

/// What an `fs` grant allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FsOp {
    Read,
    Write,
    Trash,
}

impl FsOp {
    pub fn name(self) -> &'static str {
        match self {
            FsOp::Read => "read",
            FsOp::Write => "write",
            FsOp::Trash => "trash",
        }
    }
}

/// A grant's directory: under the home directory (`~`, `~/x`), under the
/// directory Flash started in (`.`, `./x`), or absolute. The frontend
/// resolves it; the core never reads the environment.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GrantDir {
    Home(PathBuf),
    Start(PathBuf),
    Absolute(PathBuf),
}

impl GrantDir {
    /// `~`, `~/x`, `.`, `./x` or an absolute path, with no `..`.
    fn parse(s: &str) -> Option<GrantDir> {
        let rel = |rest: &str| -> Option<PathBuf> {
            let p = Path::new(rest);
            p.components()
                .all(|c| matches!(c, Component::Normal(_)))
                .then(|| p.to_owned())
        };
        let dir = match s {
            "~" => GrantDir::Home(PathBuf::new()),
            "." => GrantDir::Start(PathBuf::new()),
            _ if s.starts_with("~/") => GrantDir::Home(rel(s[2..].trim_end_matches('/'))?),
            _ if s.starts_with("./") => GrantDir::Start(rel(s[2..].trim_end_matches('/'))?),
            _ if s.starts_with('/') => {
                let p = Path::new(s);
                if p.components().any(|c| matches!(c, Component::ParentDir)) {
                    return None;
                }
                GrantDir::Absolute(p.to_owned())
            }
            _ => return None,
        };
        Some(dir)
    }

    fn spelled(&self) -> String {
        let join = |base: &str, p: &Path| {
            if p.as_os_str().is_empty() {
                base.to_owned()
            } else {
                format!("{base}/{}", p.display())
            }
        };
        match self {
            GrantDir::Home(p) => join("~", p),
            GrantDir::Start(p) => join(".", p),
            GrantDir::Absolute(p) => p.display().to_string(),
        }
    }
}

/// A grant in the user's config: the file it is for (`None`: the bundled
/// plugin of that name), and what it allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Grant {
    pub(crate) path: Option<String>,
    pub(crate) allow: Vec<Capability>,
}

/// What a plugin may do, and whether that is a bundled plugin's default
/// (shown as such in `:plugin-panel`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GrantSet {
    pub caps: Vec<Capability>,
    pub default: bool,
}

/// The source a compiled-in bundled plugin is loaded from.
pub fn bundled_source(name: &str) -> String {
    format!("bundled:{name}")
}

impl Capability {
    /// Its name in the config.
    pub fn name(&self) -> String {
        match self {
            Capability::Save => "save".into(),
            Capability::Shell => "shell".into(),
            Capability::Clipboard => "clipboard".into(),
            Capability::Plugins => "plugins".into(),
            Capability::Fs { op, dir } => format!("fs.{}:{}", op.name(), dir.spelled()),
            Capability::Open { dir } => format!("open:{}", dir.spelled()),
            Capability::Run { program } => format!("run:{program}"),
            Capability::Net { host } => format!("net:{host}"),
            Capability::Secret { name } => format!("secret:{name}"),
        }
    }

    /// `save`, `shell`, `clipboard`, `fs.read:<dir>`, `fs.write:<dir>`,
    /// `fs.trash:<dir>`, `open:<dir>`, `run:<program>`, `net:<host>` or
    /// `secret:<name>`.
    pub fn from_name(name: &str) -> Option<Capability> {
        match name {
            "save" => return Some(Capability::Save),
            "shell" => return Some(Capability::Shell),
            "clipboard" => return Some(Capability::Clipboard),
            "plugins" => return Some(Capability::Plugins),
            _ => {}
        }
        let (scope, arg) = name.split_once(':')?;
        match scope {
            "fs.read" | "fs.write" | "fs.trash" => Some(Capability::Fs {
                op: match scope {
                    "fs.read" => FsOp::Read,
                    "fs.write" => FsOp::Write,
                    _ => FsOp::Trash,
                },
                dir: GrantDir::parse(arg)?,
            }),
            "open" => Some(Capability::Open {
                dir: GrantDir::parse(arg)?,
            }),
            "run" => {
                let plain =
                    !arg.is_empty() && !arg.chars().any(|c| c.is_whitespace() || c.is_control());
                // A directory of programs (Stage 13b): `./problems/`, `~/bin/`.
                let dir = arg.len() > 1
                    && arg.ends_with('/')
                    && GrantDir::parse(arg.trim_end_matches('/')).is_some();
                let program = !arg.contains('/')
                    || GrantDir::parse(arg).is_some_and(|d| matches!(d, GrantDir::Absolute(_)));
                (plain && (dir || program)).then(|| Capability::Run {
                    program: arg.to_owned(),
                })
            }
            "net" => {
                let host = arg.strip_prefix("*.").unwrap_or(arg);
                crate::netjob::valid_host(host).then(|| Capability::Net {
                    host: arg.to_ascii_lowercase(),
                })
            }
            "secret" => valid_secret_name(arg).then(|| Capability::Secret {
                name: arg.to_owned(),
            }),
            _ => None,
        }
    }

    /// A `run:<dir>/` grant's directory: the programs under it are
    /// granted (Stage 13b; compiled solutions).
    pub fn run_dir(&self) -> Option<GrantDir> {
        match self {
            Capability::Run { program } if program.len() > 1 && program.ends_with('/') => {
                GrantDir::parse(program.trim_end_matches('/'))
            }
            _ => None,
        }
    }

    /// What a refusal says the plugin may not do without it.
    fn refused(&self) -> String {
        match self {
            Capability::Save => "save files".into(),
            Capability::Shell => "run shell commands".into(),
            Capability::Clipboard => "use the system clipboard".into(),
            Capability::Plugins => "load, unload or reload plugins".into(),
            Capability::Fs { op, dir } => format!("{} files under {}", op.name(), dir.spelled()),
            Capability::Open { dir } => format!("open files under {}", dir.spelled()),
            Capability::Run { program } => format!("run {program}"),
            Capability::Net { host } => format!("make requests to {host}"),
            Capability::Secret { name } => format!("read the secret {name}"),
        }
    }
}

/// A secret's name: `[a-z0-9-]+`, at most 64 bytes (Stage 13d).
pub fn valid_secret_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Where `[secrets]` says a secret's value is (Stage 13d D1): never the
/// value itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretSource {
    /// An environment variable.
    Env(String),
    /// The first line of a file (`~/…` or absolute), trimmed.
    File(String),
}

/// The plugin bookkeeping of one [`Editor`].
#[derive(Clone)]
pub(crate) struct PluginState {
    acting: Owner,
    /// What the user's config grants each plugin, by name, for the file
    /// it names (`[plugins.<name>] path = "…" allow = [...]`; owner review
    /// of 12c).
    pub(crate) grants: HashMap<String, Grant>,
    /// The compiled-in bundled plugins' default grants, by name (only the
    /// app sets them; Stage 13a-2).
    bundled: HashMap<String, Vec<Capability>>,
    /// Cross-plugin shared string variables (e.g. active Jupyter kernel or
    /// Colab runtime), bounded to 256 keys.
    global_vars: HashMap<String, String>,
    /// Documents whose saves a plugin writes for ([`Editor::claim_saves`]).
    save_filters: SecondaryMap<DocumentId, (Owner, SaveFilter)>,
    /// `[plugins] disabled = [...]`: bundled plugins not registered.
    pub(crate) disabled: Vec<String>,
    /// The bundled plugins left off unless the config enables them (only
    /// the app sets them).
    off_by_default: Vec<String>,
    /// `[plugins] enabled = [...]`: bundled plugins off by default that
    /// the config turns on.
    pub(crate) enabled: Vec<String>,
    /// `[secrets]`: where each secret is (Stage 13d).
    pub(crate) secrets: HashMap<String, SecretSource>,
    /// The file each plugin was loaded from, as its host reports it: a
    /// grant applies only to the file it names.
    sources: HashMap<Owner, String>,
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
    /// Where grant directories resolve (ADR-019), once the frontend says.
    pub(crate) places: Option<crate::grant::PluginPlaces>,
}

impl Default for PluginState {
    fn default() -> Self {
        PluginState {
            acting: Owner::BUILTIN,
            grants: HashMap::new(),
            bundled: HashMap::new(),
            global_vars: HashMap::new(),
            save_filters: SecondaryMap::new(),
            disabled: Vec::new(),
            off_by_default: Vec::new(),
            enabled: Vec::new(),
            secrets: HashMap::new(),
            sources: HashMap::new(),
            views: SecondaryMap::new(),
            runs: Vec::new(),
            picker: Owner::BUILTIN,
            lsp_call: Owner::BUILTIN,
            auto_completion: Owner::BUILTIN,
            yank_flash: Owner::BUILTIN,
            places: None,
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
    /// module docs). Nested calls restore the outer owner, also when `f`
    /// panics (a provider's panic caught further out must not leave its
    /// grants acting; ADR-019).
    pub fn acting_as<R>(&mut self, owner: Owner, f: impl FnOnce(&mut Editor) -> R) -> R {
        struct Restore<'a> {
            ed: &'a mut Editor,
            outer: Owner,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.ed.plugins.acting = self.outer;
            }
        }
        let outer = std::mem::replace(&mut self.plugins.acting, owner);
        let restore = Restore { ed: self, outer };
        f(restore.ed)
    }

    /// Makes `owner` the one acting and returns the one that was: for the
    /// plugin host's service calls, which run as their provider and give
    /// the caller back after (Stage 13c). Prefer
    /// [`acting_as`](Self::acting_as).
    pub fn set_acting(&mut self, owner: Owner) -> Owner {
        std::mem::replace(&mut self.plugins.acting, owner)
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
        self.plugins.save_filters.retain(|_, (o, _)| *o != owner);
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
        self.remove_toasts(owner);
        self.remove_segments(owner);
        self.remove_ui_providers(owner);
        self.remove_node_asks(owner);
        // An accept it queued on another's picker goes too (owner review
        // of 12c).
        if self
            .picker_accept_owed
            .is_some_and(|(_, _, by)| by == owner)
        {
            self.picker_accept_owed = None;
        }
        self.plugins.sources.remove(&owner);
    }
}

impl Editor {
    /// The file plugin `owner` was loaded from (its host says so, once it
    /// has read it): what a grant in the user's config must name.
    pub fn set_plugin_source(&mut self, owner: Owner, path: &str) {
        self.plugins.sources.insert(owner, path.to_owned());
    }

    /// Bundled plugin `name` is compiled in, with these default grants
    /// (the app calls this, only for its compiled-in packages, before the
    /// config loads: a config entry for it needs no `path`).
    pub fn set_bundled_defaults(&mut self, name: &str, caps: Vec<Capability>) {
        self.plugins.bundled.insert(name.to_owned(), caps);
    }

    /// Whether `name` is a compiled-in bundled plugin.
    pub fn is_bundled(&self, name: &str) -> bool {
        self.plugins.bundled.contains_key(name)
    }

    /// Leaves bundled plugin `name` off unless the config enables it
    /// (`[plugins] enabled = [...]`).
    pub fn set_bundled_off_by_default(&mut self, name: &str) {
        if !self.plugins.off_by_default.iter().any(|n| n == name) {
            self.plugins.off_by_default.push(name.to_owned());
        }
    }

    /// Whether bundled plugin `name` is off: the config disables it
    /// (`[plugins] disabled = [...]`), or it is off by default and the
    /// config does not enable it (`[plugins] enabled = [...]`). Disabling
    /// wins over enabling.
    pub fn plugin_disabled(&self, name: &str) -> bool {
        let state = &self.plugins;
        state.disabled.iter().any(|d| d == name)
            || (state.off_by_default.iter().any(|n| n == name)
                && !state.enabled.iter().any(|e| e == name))
    }

    /// What plugin `owner` may do: the config's grant for its name and
    /// source, else (for the compiled-in bundled plugin of that name) its
    /// defaults, else nothing. A config grant replaces the defaults, so
    /// `allow = []` revokes them.
    pub fn plugin_grants(&self, owner: Owner) -> GrantSet {
        let (Some(name), Some(source)) = (self.owner_name(owner), self.plugins.sources.get(&owner))
        else {
            return GrantSet::default();
        };
        self.grants_of(name, source)
    }

    /// The compiled-in bundled plugins' names, sorted.
    pub fn bundled_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.plugins.bundled.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    /// What plugin `name` loaded from `source` may do (see
    /// [`plugin_grants`](Self::plugin_grants)): also for a bundled plugin
    /// not loaded yet (`source` its [`bundled_source`]).
    pub fn grants_of(&self, name: &str, source: &str) -> GrantSet {
        let bundled = *source == bundled_source(name);
        let applies = |g: &&Grant| match &g.path {
            Some(path) => path == source,
            None => bundled,
        };
        if let Some(g) = self.plugins.grants.get(name).filter(applies) {
            return GrantSet {
                caps: g.allow.clone(),
                default: false,
            };
        }
        match self.plugins.bundled.get(name) {
            Some(caps) if bundled => GrantSet {
                caps: caps.clone(),
                default: true,
            },
            _ => GrantSet::default(),
        }
    }

    /// Where `[secrets]` says secret `name` is (Stage 13d).
    pub fn secret_source(&self, name: &str) -> Option<&SecretSource> {
        self.plugins.secrets.get(name)
    }

    /// Sets where grant directories resolve (ADR-019): the frontend's
    /// home, starting and data directories. Until it is set, the core's
    /// gate leaves path checks to the frontend's workers.
    pub fn set_plugin_places(&mut self, places: crate::grant::PluginPlaces) {
        self.plugins.places = Some(places);
    }

    /// Where grant directories resolve, if the frontend said.
    pub fn plugin_places(&self) -> Option<&crate::grant::PluginPlaces> {
        self.plugins.places.as_ref()
    }

    /// Whether `owner` may use `capability`, scopes included (ADR-019):
    /// the core's one capability gate. Only plugins are checked; the
    /// built-in, default-config and user-config owners may do anything.
    ///
    /// - `Fs { op, dir }` names a file or directory (`dir` absolute) whose
    ///   contents are read or written: it must lie under a granted
    ///   directory for `op`, or the plugin's own data directory
    ///   ([`crate::grant`]). Without places (see
    ///   [`set_plugin_places`](Self::set_plugin_places)) the frontend
    ///   decides.
    /// - `Open { dir }` likewise, against `open` grants.
    /// - `Run { program }`: [`crate::grant::run_may`].
    /// - `Net { host }`: the host exactly, or a `*.domain` grant for a
    ///   subdomain.
    /// - Anything else: granted exactly.
    pub fn plugin_allows(&self, owner: Owner, capability: &Capability) -> bool {
        use crate::grant;
        if !super::owner::is_plugin(owner) {
            return true;
        }
        let grants = self.plugin_grants(owner).caps;
        let places = self.plugins.places.as_ref();
        match capability {
            Capability::Fs { op, dir } => {
                let (GrantDir::Absolute(path), Some(_)) = (dir, places) else {
                    return places.is_none() || grants.contains(capability);
                };
                let dirs = grant::fs_dirs(&grants, *op, self.owner_name(owner), places);
                let dirs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
                grant::check_in(path, &dirs, *op != FsOp::Trash, |_| String::new()).is_ok()
            }
            Capability::Open { dir } => {
                let (GrantDir::Absolute(path), Some(places)) = (dir, places) else {
                    return places.is_none() || grants.contains(capability);
                };
                let dirs: Vec<PathBuf> = grants
                    .iter()
                    .filter_map(|c| match c {
                        Capability::Open { dir } => Some(places.resolve(dir)),
                        _ => None,
                    })
                    .collect();
                let dirs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
                grant::check_in(path, &dirs, true, |_| String::new()).is_ok()
            }
            Capability::Run { program } => grant::run_may(&grants, program, places),
            Capability::Net { host } => grants.iter().any(|c| match c {
                Capability::Net { host: g } => {
                    g == host
                        || g.strip_prefix("*.").is_some_and(|domain| {
                            host.len() > domain.len() + 1
                                && host.ends_with(domain)
                                && host.as_bytes()[host.len() - domain.len() - 1] == b'.'
                        })
                }
                _ => false,
            }),
            other => grants.contains(other),
        }
    }

    /// The core's check of a plugin's I/O request before it reaches the
    /// frontend (ADR-019): files against `fs` grants (each path as the
    /// file worker checks it), programs against `run` grants. `Err` is
    /// the refusal to answer the plugin with. Other requests are checked
    /// where they are served.
    pub fn gate_plugin_io(&self, owner: Owner, op: &super::PluginIoOp) -> Result<(), String> {
        use super::PluginIoOp;
        use crate::grant;
        if !super::owner::is_plugin(owner) {
            return Ok(());
        }
        let name = self.owner_name(owner).unwrap_or("?");
        match op {
            PluginIoOp::Fs(kind) => {
                let Some(places) = self.plugins.places.as_ref() else {
                    return Ok(());
                };
                let grants = self.plugin_grants(owner).caps;
                for (fs_op, path, follow) in grant::fs_checks(kind) {
                    let dirs = grant::fs_dirs(&grants, fs_op, Some(name), Some(places));
                    let dirs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
                    grant::check_in(path, &dirs, follow, |p| grant::fs_refusal(name, fs_op, p))?;
                }
                Ok(())
            }
            PluginIoOp::Run(job) | PluginIoOp::Spawn(job) => {
                let Some(first) = job.cmd.first() else {
                    return Err("run: cmd is empty".into());
                };
                let grants = self.plugin_grants(owner).caps;
                if grant::run_may(&grants, first, self.plugins.places.as_ref()) {
                    Ok(())
                } else {
                    Err(grant::run_refusal(name, first))
                }
            }
            _ => Ok(()),
        }
    }

    /// Whether plugin `owner` has `capability` exactly (see
    /// [`plugin_grants`](Self::plugin_grants)).
    pub fn plugin_may(&self, owner: Owner, capability: Capability) -> bool {
        self.plugin_grants(owner).caps.contains(&capability)
    }

    /// The refusal of `capability` to the plugin acting, if one acts
    /// without it: the message, and its effects.
    pub(crate) fn refuse_to_plugin(&mut self, capability: Capability) -> Option<super::Effects> {
        let plugin = self.plugin_acting()?;
        if self.plugin_may(plugin, capability.clone()) {
            return None;
        }
        Some(self.notify(self.refusal(plugin, capability)))
    }

    /// Why `plugin` may not use `capability`, and the config that would
    /// let it (valid TOML for any plugin name).
    pub fn refusal(&self, plugin: Owner, capability: Capability) -> String {
        let name = self.owner_name(plugin).unwrap_or("?");
        let what = capability.refused();
        match self.plugins.sources.get(&plugin) {
            None => format!(
                "plugin {name} may not {what}: it was loaded without a file, so it cannot be granted"
            ),
            Some(path) if *path == bundled_source(name) => format!(
                "plugin {name} may not {what}; to allow it, add to config.toml: [plugins.{}] allow = [{}]",
                toml_key(name),
                toml_string(&capability.name()),
            ),
            Some(path) => format!(
                "plugin {name} may not {what}; to allow it, add to config.toml: [plugins.{}] path = {} allow = [{}]",
                toml_key(name),
                toml_string(path),
                toml_string(&capability.name()),
            ),
        }
    }

    /// The body of a lazy plugin's stub command (Stage 13a-2, design §1):
    /// asks the frontend to load plugin `name`, then run `command` with
    /// this context. Queued as a plugin request, so the load happens where
    /// plugin requests are served, before the next key.
    pub fn activate_plugin(
        &mut self,
        name: &str,
        command: &str,
        cx: &super::Context<'_>,
    ) -> super::Effects {
        self.requests.push(Request::Plugin {
            by: self.acting(),
            op: super::PluginOp::Activate {
                name: name.to_owned(),
                command: command.to_owned(),
                arg: cx.arg.map(str::to_owned),
                count: cx.count.map(std::num::NonZeroUsize::get),
                view: cx.view,
            },
        });
        super::Effects {
            requests: true,
            ..super::Effects::default()
        }
    }

    /// Unloads every plugin at once, past their keys, modes and hooks (the
    /// recovery key, `plugin-recover`): their owners go now, so nothing of
    /// theirs runs again, and their hosts are asked to forget them.
    pub fn recover_plugins(&mut self) -> super::Effects {
        if let Some(plugin) = self.plugin_acting() {
            let name = self.owner_name(plugin).unwrap_or("?").to_owned();
            return self.notify(format_args!("plugin {name} may not unload plugins"));
        }
        let plugins: Vec<(Owner, String)> = self
            .owners
            .live()
            .filter_map(|o| Some((o, self.owner_name(o)?.to_owned())))
            .collect();
        if plugins.is_empty() {
            return self.notify("no plugins loaded");
        }
        for (owner, name) in &plugins {
            self.remove_owner(*owner);
            self.request(Request::Plugin {
                by: Owner::BUILTIN,
                op: super::PluginOp::Unload { name: name.clone() },
            });
        }
        let names: Vec<&str> = plugins.iter().map(|(_, n)| n.as_str()).collect();
        let fx = self.notify(format_args!(
            "plugins unloaded (recovery): {}; :plugin-load to load one again",
            names.join(", ")
        ));
        super::Effects {
            text: true,
            selection: true,
            scroll: true,
            mode: true,
            markers: true,
            requests: true,
            ..fx
        }
    }

    /// Whether `key` is the recovery key.
    pub(crate) fn is_recovery_key(&self, key: super::KeyEvent) -> bool {
        self.recovery_key == Some(super::keymap::normalize(key))
    }

    /// Sets or clears a cross-plugin editor-global variable and marks the
    /// statusline dirty so UI chrome reflects the change on the next frame.
    /// An empty value removes `key`.
    pub fn set_global_var(&mut self, key: &str, value: &str) -> Result<(), &'static str> {
        if key.is_empty() || key.len() > 128 {
            return Err("global var key must be 1..=128 bytes");
        }
        if value.len() > 65536 {
            return Err("global var value exceeds 64 KiB");
        }
        if value.is_empty() {
            self.plugins.global_vars.remove(key);
        } else {
            if !self.plugins.global_vars.contains_key(key)
                && self.plugins.global_vars.len() >= 256
            {
                return Err("global var limit (256) reached");
            }
            self.plugins
                .global_vars
                .insert(key.to_owned(), value.to_owned());
        }
        self.mark_statusline_dirty();
        Ok(())
    }

    /// Every cross-plugin editor-global variable, as `(key, value)`, in no
    /// particular order.
    pub fn global_vars(&self) -> impl Iterator<Item = (&str, &str)> {
        self.plugins
            .global_vars
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Reads a cross-plugin editor-global variable.
    pub fn get_global_var(&self, key: &str) -> Option<&str> {
        self.plugins.global_vars.get(key).map(String::as_str)
    }

    /// Makes `owner` write `doc`'s saves: every save of it (`:w`, `:wq`,
    /// save-all, a quit's save) writes what `filter` returns for it
    /// instead of its text, or fails with the filter's error, writing
    /// nothing. For a buffer that shows a file in another form (a
    /// notebook's cells for its JSON), so no save writes the shown form
    /// over the file. Replaces another owner's claim; gone when `owner` is
    /// removed or the document closes.
    pub fn claim_saves(
        &mut self,
        doc: DocumentId,
        owner: Owner,
        filter: impl Fn(&mut Editor, DocumentId) -> Result<String, String> + 'static,
    ) -> Result<(), super::EditorError> {
        if self.owners.check(owner).is_err() {
            return Err(super::EditorError::Plugin("owner was removed"));
        }
        if !self.documents.contains_key(doc) {
            return Err(super::EditorError::NoSuchDocument(doc));
        }
        self.plugins.save_filters.insert(doc, (owner, Arc::new(filter)));
        Ok(())
    }

    /// Ends `owner`'s claim on `doc`'s saves (another owner's stays).
    pub fn release_saves(&mut self, doc: DocumentId, owner: Owner) {
        if self.plugins.save_filters.get(doc).is_some_and(|(o, _)| *o == owner) {
            self.plugins.save_filters.remove(doc);
        }
    }

    /// Drops the claim on closed document `doc`'s saves.
    pub(super) fn forget_save_claim(&mut self, doc: DocumentId) {
        self.plugins.save_filters.remove(doc);
    }

    /// Whether a plugin writes `doc`'s saves ([`Editor::claim_saves`]).
    pub fn saves_claimed(&self, doc: DocumentId) -> bool {
        self.plugins.save_filters.contains_key(doc)
    }

    /// The text a save of `doc` writes in place of its own, from the
    /// plugin that claimed its saves, acting as that plugin: `None` when
    /// none did, `Some(Err)` when the save must fail.
    pub(crate) fn claimed_save_text(&mut self, doc: DocumentId) -> Option<Result<String, String>> {
        let (owner, filter) = self.plugins.save_filters.get(doc).cloned()?;
        let name = self.owner_name(owner).unwrap_or("?").to_owned();
        Some(
            self.acting_as(owner, |ed| filter(ed, doc))
                .map_err(|e| format!("plugin {name}: {e}")),
        )
    }
}

/// `name` as a TOML key: bare when it can be, else a quoted string.
fn toml_key(name: &str) -> String {
    if !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        name.to_owned()
    } else {
        toml_string(name)
    }
}

/// `text` as a TOML basic string.
fn toml_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
