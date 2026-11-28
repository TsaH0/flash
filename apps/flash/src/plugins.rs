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

/// The [`trace::content_hash`] of the init script at `path`, if it can be
/// read: a trace's `init` (Stage 12c).
pub fn init_hash(path: Option<&Path>) -> Option<u64> {
    let source = fs::read_to_string(path?).ok()?;
    Some(trace::content_hash(&Text::from(source.as_str())))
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
        match self.ensure(editor) {
            // The canonical path: what a grant in config.toml names.
            Some(host) => host.serve(editor, by, op, &|p| {
                let path = fs::canonicalize(p)?;
                let text = fs::read_to_string(&path)?;
                Ok((path, text))
            }),
            None => Effects::default(),
        }
    }

    /// Applies the limit options again (after a config reload).
    pub fn reload_limits(&mut self, editor: &Editor) {
        if let Some(host) = &mut self.host {
            host.set_limits(limits_from(editor));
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
            match Host::new(limits_from(editor)) {
                Ok(host) => self.host = Some(host),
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
