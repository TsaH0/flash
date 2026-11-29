//! The plugin host in the app (Stage 12c, DECISIONS 141–144): the init
//! script, the plugin requests, the limits, the collector.
//!
//! The VM is made only when something is loaded: with no init script
//! and no `plugin-load`, Flash runs without one.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flash_core::{Editor, Effects, OptionId, OptionValue, Owner, PluginOp, Text, trace};
use flash_plugin::{Host, Limits};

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
        let Some(path) = path else {
            return Effects::default();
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

    /// Serves a plugin request (`Host::serve`, reading files from disk). With
    /// no VM yet, only a load makes one.
    pub fn serve(&mut self, editor: &mut Editor, by: Owner, op: PluginOp) -> Effects {
        if self.host.is_none() {
            match &op {
                PluginOp::List => return editor.notify("no plugins loaded"),
                PluginOp::Unload { name } | PluginOp::Reload { name } => {
                    return editor.notify(format_args!("no plugin {name:?}"));
                }
                PluginOp::Load { .. } => {}
            }
        }
        let read = std::cell::RefCell::new(Vec::new());
        let fx = match self.ensure(editor) {
            // The canonical path: what a grant in config.toml names.
            Some(host) => host.serve(editor, by, op, &|p| {
                let path = fs::canonicalize(p)?;
                let text = fs::read_to_string(&path)?;
                let hash = trace::content_hash(&Text::from(text.as_str()));
                read.borrow_mut().push((path.display().to_string(), hash));
                Ok((path, text))
            }),
            None => Effects::default(),
        };
        self.loaded.extend(read.into_inner());
        fx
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

    /// One incremental collection step, if a VM exists (after each frame,
    /// DECISIONS 144).
    pub fn gc_step(&self) {
        if let Some(host) = &self.host {
            host.gc_step();
        }
    }

    fn ensure(&mut self, editor: &mut Editor) -> Option<&mut Host> {
        if self.host.is_none() {
            let limits = limits_from(editor);
            match Host::new(limits) {
                Ok(host) => {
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
