//! First-class WebAssembly plugin manager for Flash (`apps/flash`).
//!
//! Flash boots with its core features implemented as sandboxed, fuel-metered
//! WebAssembly plugins:
//! - `helix-mode`: Helix selection-first modal keymap (swappable with `neovim-mode`,
//!   `chord-mode`, or custom)
//! - `workbench`: Keymap-agnostic ABI v2 toolkit (overlays, buffer menu, prompts, local keys)
//! - `quickfix`: Compile runner, error navigation, and quickfix dock panel
//! - `pickers`: File finder, global text search, buffer picker, command palette, symbols, diagnostics
//! - `statusline`: Customizable 3-zone styled statusline renderer
//! - `cmdline`: The command line's look: the Flash 2.0 minibuffer, or the menu (ADR-011)
//! - `flash2-theme`: The Flash 2.0 look's colors as a base theme layer
//!
//! Users can override any bundled `.wasm` plugin by placing `<name>.wasm` in
//! `~/.config/flash/wasm/`, or load/unload/swap plugins live via `:wasm-load`,
//! `:wasm-unload`, `:wasm-reload`, `:wasm-list`, and `:wasm-switch-keymap`.

use std::borrow::Cow;
use std::cell::RefCell;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use flash_core::{Capability, Editor, Effects, FsOp, GrantDir, Owner};
use flash_wasm::{CompiledPlugin, WasmError, WasmHost, WasmLimits, WasmPluginInfo};

/// One compiled-in WebAssembly plugin.
pub struct BundledWasm {
    pub name: &'static str,
    pub bytes: &'static [u8],
    pub default_enabled: bool,
    pub description: &'static str,
}

/// The bundled modal keymaps: their global keys run Flash's built-in
/// commands as the user (see `load_resolved`).
const BUNDLED_KEYMAPS: [&str; 3] = ["helix-mode", "neovim-mode", "chord-mode"];

/// All WebAssembly plugins bundled with Flash.
pub const BUNDLED_WASM: &[BundledWasm] = &[
    BundledWasm {
        name: "helix-mode",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/helix_mode.wasm"),
        default_enabled: true,
        description: "Helix selection-first modal keymap",
    },
    BundledWasm {
        name: "neovim-mode",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/neovim_mode.wasm"),
        default_enabled: false,
        description: "Neovim-style modal keymap (swappable alternative to helix-mode)",
    },
    BundledWasm {
        name: "chord-mode",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/chord_mode.wasm"),
        default_enabled: false,
        description: "Chorded stay-in-flow keymap (swappable alternative to helix-mode/neovim-mode)",
    },
    BundledWasm {
        name: "workbench",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/workbench.wasm"),
        default_enabled: true,
        description: "Keymap-agnostic ABI v2 toolkit: TODO overlays, buffer menu, minibuffer prompts, local keymaps",
    },
    BundledWasm {
        name: "quickfix",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/quickfix.wasm"),
        default_enabled: true,
        description: "Compile runner, error jumping, and quickfix dock panel",
    },
    BundledWasm {
        name: "pickers",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/pickers.wasm"),
        default_enabled: true,
        description: "File finder, global text search, buffer, command, and symbol pickers",
    },
    BundledWasm {
        name: "statusline",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/statusline.wasm"),
        default_enabled: true,
        description: "Customizable 3-zone styled statusline renderer",
    },
    BundledWasm {
        name: "cmdline",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/cmdline.wasm"),
        default_enabled: true,
        description: "Customizable command-line overlay and styling",
    },
    BundledWasm {
        name: "flash2-theme",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/flash2_theme.wasm"),
        default_enabled: true,
        description: "The Flash 2.0 look's colors, under the theme preset (:flash2-theme on|off)",
    },
    BundledWasm {
        name: "jupyter",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/jupyter.wasm"),
        default_enabled: false,
        description: "Jupyter Notebook (.ipynb) cell frontend, execution, and Python kernel/env picker",
    },
    BundledWasm {
        name: "colab",
        bytes: include_bytes!("../../../wasm-plugins/prebuilt/colab.wasm"),
        default_enabled: false,
        description: "Google Colab CLI integration for sign-in, GPU/TPU runtimes, and remote execution",
    },
];

/// Returns the user's WASM plugin directory:
/// `$XDG_CONFIG_HOME/flash/wasm`, else `$HOME/.config/flash/wasm`.
pub fn wasm_dir() -> Option<PathBuf> {
    wasm_dir_from(env::var_os("XDG_CONFIG_HOME"), env::var_os("HOME"))
}

pub fn wasm_dir_from(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let nonempty = |v: Option<OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    nonempty(xdg)
        .map(|d| d.join("flash/wasm"))
        .or_else(|| nonempty(home).map(|h| h.join(".config/flash/wasm")))
}

/// Manages Flash's WebAssembly plugin runtime and lifecycle commands.
pub struct WasmPlugins {
    host: Rc<WasmHost>,
    dir: Option<PathBuf>,
    mgr_owner: Option<Owner>,
    /// The keymap plugin `:wasm-switch-keymap` loaded last (bundled name or
    /// a path's stem), so a switch also unloads a keymap loaded from a path.
    active_keymap: Rc<RefCell<Option<String>>>,
}

/// Bundled keymap plugins; at most one is loaded at a time.
const KEYMAP_PLUGINS: [&str; 3] = ["helix-mode", "neovim-mode", "chord-mode"];

impl Default for WasmPlugins {
    fn default() -> Self {
        Self::new(WasmLimits::default(), wasm_dir())
    }
}

impl WasmPlugins {
    pub fn new(limits: WasmLimits, dir: Option<PathBuf>) -> Self {
        Self {
            host: Rc::new(WasmHost::new(limits)),
            dir,
            mgr_owner: None,
            active_keymap: Rc::new(RefCell::new(Some("helix-mode".to_owned()))),
        }
    }

    /// Returns the underlying [`WasmHost`].
    pub fn host(&self) -> &WasmHost {
        &self.host
    }

    /// Lists currently loaded WASM plugins.
    pub fn loaded(&self) -> Vec<WasmPluginInfo> {
        self.host.loaded()
    }

    /// Delivers completed interactive answers (custom pickers, prompts,
    /// confirmations) and fired timers to the WASM plugins that own them;
    /// once a frame, before the Luau host takes the rest.
    pub fn pump(&self, editor: &mut Editor) -> Effects {
        self.host.pump(editor)
    }

    /// Boots Flash's default WASM plugin suite and registers runtime
    /// management commands (`:wasm-load`, `:wasm-unload`, `:wasm-reload`,
    /// `:wasm-list`, `:wasm-switch-keymap`).
    pub fn boot(&mut self, editor: &mut Editor) -> Effects {
        let mut fx = Effects::default();
        register_bundled_wasm_grants(editor);
        self.register_manager_commands(editor);

        // Bundled plugins off by default (not the keymaps, which
        // `:wasm-switch-keymap` picks) load only when the config enables
        // them: `[plugins] enabled = ["jupyter", "colab"]` (ADR-012).
        for plugin in BUNDLED_WASM
            .iter()
            .filter(|p| !p.default_enabled && !BUNDLED_KEYMAPS.contains(&p.name))
        {
            editor.set_bundled_off_by_default(plugin.name);
        }
        // `[plugins] only = [...]` names every plugin to start, the keymap
        // too: the first one listed, as two would fight over the keys.
        let only = editor.only_plugins();
        let keymap = only.and_then(|only| {
            only.iter()
                .find(|n| BUNDLED_KEYMAPS.contains(&n.as_str()) && !editor.plugin_disabled(n))
        });
        let starts = |p: &&BundledWasm| {
            let is_keymap = BUNDLED_KEYMAPS.contains(&p.name);
            !editor.plugin_disabled(p.name)
                && match only {
                    Some(_) if is_keymap => keymap.is_some_and(|k| k == p.name),
                    Some(_) => true,
                    None => p.default_enabled || !is_keymap,
                }
        };
        let startup: Vec<&BundledWasm> = BUNDLED_WASM.iter().filter(starts).collect();

        // Load all startup bundled WASM plugins (preferring user
        // overrides in `~/.config/flash/wasm/<name>.wasm` when present).
        // By name only: a project-local file with the same name is never a
        // startup plugin.
        let (resolved, missing): (Vec<_>, Vec<_>) = startup
            .iter()
            .map(|p| resolve_named(self.dir.as_deref(), p.name).map_err(|e| (p.name, e)))
            .partition(Result::is_ok);
        let resolved: Vec<Resolved> = resolved.into_iter().filter_map(Result::ok).collect();
        let sources: Vec<(&str, &[u8])> = resolved
            .iter()
            .map(|r| (r.name.as_str(), &*r.bytes))
            .collect();
        let compiled = self.host.compile_all(&sources);
        let mut failed: Vec<(&str, WasmError)> =
            missing.into_iter().filter_map(Result::err).collect();
        for (r, compiled) in resolved.iter().zip(compiled) {
            let loaded = compiled
                .and_then(|code| load_code(&self.host, editor, code, r.path.clone(), r.bundled));
            match loaded {
                Ok(e) => fx = fx.or(e),
                Err(e) => failed.push((&r.name, e)),
            }
        }
        for (name, err) in failed {
            fx = fx.or(editor.notify(format!("wasm boot {name}: {err}")));
        }

        // Auto-load any extra user `.wasm` plugins placed in
        // `~/.config/flash/wasm/`, if `only` does not leave them out.
        if let Some(dir) = &self.dir
            && let Ok(entries) = fs::read_dir(dir)
        {
            let mut paths: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "wasm"))
                .collect();
            paths.sort();
            for path in paths {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if stem.is_empty() || self.host.is_loaded(&stem) || editor.plugin_disabled(&stem) {
                    continue;
                }
                let left_out = match editor.only_plugins() {
                    Some(_) => BUNDLED_KEYMAPS.contains(&stem.as_str()),
                    None => BUNDLED_WASM
                        .iter()
                        .any(|b| b.name == stem && !b.default_enabled),
                };
                if left_out {
                    continue;
                }
                let result = fs::read(&path)
                    .map_err(|e| WasmError::Compile(format!("{}: {e}", path.display())))
                    .and_then(|bytes| self.host.load_bytes(editor, &stem, &bytes, Some(path)));
                fx = fx.or(match result {
                    Ok(e) => e,
                    Err(err) => editor.notify(format!("wasm boot {stem}: {err}")),
                });
            }
        }
        fx.or(editor.reapply_config())
    }

    /// Loads a WASM plugin by bundled name, `~/.config/flash/wasm/<name>.wasm`,
    /// or explicit filesystem path.
    pub fn load_by_name_or_path(
        &self,
        editor: &mut Editor,
        target: &str,
    ) -> Result<Effects, WasmError> {
        let fx = load_target(&self.host, self.dir.as_deref(), editor, target)?;
        Ok(fx.or(editor.reapply_config()))
    }

    /// Unloads a loaded WASM plugin by name.
    pub fn unload(&self, editor: &mut Editor, name: &str) -> Result<Effects, WasmError> {
        let fx = self.host.unload(editor, name)?;
        Ok(fx.or(editor.reapply_config()))
    }

    fn register_manager_commands(&mut self, editor: &mut Editor) {
        let Ok(owner) = editor.new_owner("flash-wasm-manager") else {
            return;
        };
        self.mgr_owner = Some(owner);

        // :wasm-load <name-or-path>
        let host = Rc::clone(&self.host);
        let dir = self.dir.clone();
        let _ = editor.register_command(
            "wasm-load",
            owner,
            "Load a WebAssembly plugin by bundled name or .wasm path",
            move |ed, cx| {
                let Some(arg) = cx.arg.map(str::trim).filter(|s| !s.is_empty()) else {
                    return ed.notify("usage: :wasm-load <name-or-path>");
                };
                match load_target(&host, dir.as_deref(), ed, arg) {
                    Ok(fx) => fx
                        .or(ed.reapply_config())
                        .or(ed.notify(format!("loaded wasm plugin: {arg}"))),
                    Err(e) => ed.notify(format!("wasm-load failed: {e}")),
                }
            },
        );

        // :wasm-unload <name>
        let host = Rc::clone(&self.host);
        let _ = editor.register_command(
            "wasm-unload",
            owner,
            "Unload a WebAssembly plugin and remove all its modes/keys/UI",
            move |ed, cx| {
                let Some(arg) = cx.arg.map(str::trim).filter(|s| !s.is_empty()) else {
                    return ed.notify("usage: :wasm-unload <name>");
                };
                match host.unload(ed, arg) {
                    Ok(fx) => fx
                        .or(ed.reapply_config())
                        .or(ed.notify(format!("unloaded wasm plugin: {arg}"))),
                    Err(e) => ed.notify(format!("wasm-unload failed: {e}")),
                }
            },
        );

        // :wasm-reload <name>
        let host = Rc::clone(&self.host);
        let dir = self.dir.clone();
        let _ = editor.register_command(
            "wasm-reload",
            owner,
            "Reload a WebAssembly plugin",
            move |ed, cx| {
                let Some(arg) = cx.arg.map(str::trim).filter(|s| !s.is_empty()) else {
                    return ed.notify("usage: :wasm-reload <name>");
                };
                // Read and compile the new code first: a missing or broken
                // file does not touch the running plugin.
                let new = resolve_target(dir.as_deref(), arg).and_then(|r| {
                    let code = host.compile(&r.name, &r.bytes)?;
                    Ok((code, r))
                });
                let (
                    code,
                    Resolved {
                        name,
                        path,
                        bundled,
                        ..
                    },
                ) = match new {
                    Ok(new) => new,
                    Err(e) => {
                        return ed
                            .notify(format!("wasm-reload aborted (kept running plugin): {e}"));
                    }
                };
                let previous = host.running(&name);
                let mut fx = host.unload(ed, &name).unwrap_or_default();
                let message = match load_code(&host, ed, code, path, bundled) {
                    Ok(loaded) => {
                        fx = fx.or(loaded);
                        format!("reloaded wasm plugin: {name}")
                    }
                    // It compiles but does not start: the old code again.
                    Err(e) => match previous.map(|(code, source)| {
                        let bundled = source.is_none();
                        load_code(&host, ed, code, source, bundled)
                    }) {
                        Some(Ok(restored)) => {
                            fx = fx.or(restored);
                            format!("wasm-reload aborted (kept running plugin): {e}")
                        }
                        _ => format!("wasm-reload failed: {e}"),
                    },
                };
                fx.or(ed.reapply_config()).or(ed.notify(message))
            },
        );

        // :wasm-list
        let host = Rc::clone(&self.host);
        let _ = editor.register_command(
            "wasm-list",
            owner,
            "List loaded WebAssembly plugins",
            move |ed, _| {
                let list: Vec<String> = host
                    .loaded()
                    .into_iter()
                    .map(|p| format!("{} ({} KiB)", p.name, p.bytes / 1024))
                    .collect();
                if list.is_empty() {
                    ed.notify("no wasm plugins loaded")
                } else {
                    ed.notify(format!("wasm plugins: {}", list.join(", ")))
                }
            },
        );

        // :wasm-switch-keymap <helix-mode|neovim-mode|chord-mode|path>
        let host = Rc::clone(&self.host);
        let dir = self.dir.clone();
        let active_keymap = Rc::clone(&self.active_keymap);
        let _ = editor.register_command(
            "wasm-switch-keymap",
            owner,
            "Swap the active keymap WASM plugin (helix-mode, neovim-mode, chord-mode, or a path)",
            move |ed, cx| {
                let Some(arg) = cx.arg.map(str::trim).filter(|s| !s.is_empty()) else {
                    return ed.notify(
                        "usage: :wasm-switch-keymap <helix-mode|neovim-mode|chord-mode|path>",
                    );
                };
                // Read the new keymap first: an unknown name or missing
                // file keeps the current keymap instead of leaving none.
                let resolved = match resolve_target(dir.as_deref(), arg) {
                    Ok(r) => r,
                    Err(e) => return ed.notify(format!("wasm-switch-keymap failed: {e}")),
                };
                let previous = active_keymap.borrow_mut().take();
                // Where each unloaded keymap came from, to put it back if
                // the new one fails to compile or initialize.
                let sources: Vec<WasmPluginInfo> = host.loaded();
                let mut unloaded = Vec::new();
                for existing in previous.iter().map(String::as_str).chain(KEYMAP_PLUGINS) {
                    if host.is_loaded(existing) && host.unload(ed, existing).is_ok() {
                        let source = sources
                            .iter()
                            .find(|p| p.name == existing)
                            .and_then(|p| p.source.clone());
                        unloaded.push((existing.to_owned(), source));
                    }
                }
                let name = resolved.name.clone();
                match load_resolved(&host, ed, resolved) {
                    Ok(fx) => {
                        *active_keymap.borrow_mut() = Some(name);
                        fx.or(ed.reapply_config())
                            .or(ed.notify(format!("switched keymap to wasm:{arg}")))
                    }
                    Err(e) => {
                        let restored = restore_keymaps(&host, dir.as_deref(), ed, unloaded);
                        let kept = restored
                            .as_deref()
                            .map_or_else(|| "no keymap loaded".to_owned(), |n| format!("kept {n}"));
                        *active_keymap.borrow_mut() = restored;
                        ed.reapply_config()
                            .or(ed.notify(format!("wasm-switch-keymap failed ({kept}): {e}")))
                    }
                }
            },
        );
    }
}

/// A plugin's bytes, read before anything is unloaded.
struct Resolved {
    name: String,
    bytes: Cow<'static, [u8]>,
    path: Option<PathBuf>,
    /// Compiled into the binary (not a file on disk).
    bundled: bool,
}

/// Loads again the keymaps a failed switch unloaded, each from where it
/// was loaded (its file, else its bundled copy); the name of the last one
/// back, which is the active keymap again.
fn restore_keymaps(
    host: &WasmHost,
    dir: Option<&Path>,
    editor: &mut Editor,
    unloaded: Vec<(String, Option<PathBuf>)>,
) -> Option<String> {
    let mut restored = None;
    for (name, source) in unloaded {
        let resolved = match &source {
            Some(path) => resolve_path(path, &name),
            None => resolve_named(dir, &name),
        };
        if let Ok(r) = resolved
            && load_resolved(host, editor, r).is_ok()
        {
            restored = Some(name);
        }
    }
    restored
}

/// `target` as a file path, else as a name ([`resolve_named`]).
fn resolve_target(dir: Option<&Path>, target: &str) -> Result<Resolved, WasmError> {
    let as_path = Path::new(target);
    if as_path.is_file() {
        return resolve_path(as_path, target);
    }
    resolve_named(dir, target)
}

/// The plugin in file `path`, named by its stem (else `fallback`).
fn resolve_path(path: &Path, fallback: &str) -> Result<Resolved, WasmError> {
    let bytes = fs::read(path).map_err(|e| WasmError::Compile(e.to_string()))?;
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| fallback.to_owned());
    Ok(Resolved {
        name,
        bytes: Cow::Owned(bytes),
        path: Some(path.to_path_buf()),
        bundled: false,
    })
}

/// `~/.config/flash/wasm/<target>.wasm`, else the compiled-in bundle.
fn resolve_named(dir: Option<&Path>, target: &str) -> Result<Resolved, WasmError> {
    if let Some(d) = dir {
        let candidate = d.join(format!("{target}.wasm"));
        if candidate.is_file() {
            let bytes = fs::read(&candidate).map_err(|e| WasmError::Compile(e.to_string()))?;
            return Ok(Resolved {
                name: target.to_owned(),
                bytes: Cow::Owned(bytes),
                path: Some(candidate),
                bundled: false,
            });
        }
    }
    if let Some(bundled) = BUNDLED_WASM.iter().find(|b| b.name == target) {
        return Ok(Resolved {
            name: bundled.name.to_owned(),
            bytes: Cow::Borrowed(bundled.bytes),
            path: None,
            bundled: true,
        });
    }
    Err(WasmError::NotLoaded(format!(
        "no bundled or file wasm plugin found for {target:?}"
    )))
}

fn load_resolved(
    host: &WasmHost,
    editor: &mut Editor,
    resolved: Resolved,
) -> Result<Effects, WasmError> {
    let code = host.compile(&resolved.name, &resolved.bytes)?;
    load_code(host, editor, code, resolved.path, resolved.bundled)
}

/// Starts compiled `code`, from the file `source` or `bundled`.
fn load_code(
    host: &WasmHost,
    editor: &mut Editor,
    code: CompiledPlugin,
    source: Option<PathBuf>,
    bundled: bool,
) -> Result<Effects, WasmError> {
    let name = code.name().to_owned();
    let fx = host.load_compiled(editor, code, source)?;
    delegate_keys(host, editor, &name, bundled)?;
    Ok(fx)
}

/// Lets the keys of the component `name`, just loaded, run commands as the
/// user, if it is `bundled`.
fn delegate_keys(
    host: &WasmHost,
    editor: &mut Editor,
    name: &str,
    bundled: bool,
) -> Result<(), WasmError> {
    // A key of a bundled component is the user pressing it, so some of
    // its built-in commands run as the user rather than as the plugin:
    // quickfix's error keys open the error's file, and a bundled keymap
    // is Flash's own keys (`g d` may open the definition's file, which
    // a plugin may not). Disk overrides do not inherit this delegation.
    let delegated: Vec<String> = match name {
        _ if !bundled => Vec::new(),
        "quickfix" => vec!["next-error".into(), "previous-error".into()],
        name if BUNDLED_KEYMAPS.contains(&name) => editor
            .commands()
            .iter()
            .filter(|c| c.owner == flash_core::Owner::BUILTIN)
            .map(|c| c.name.to_owned())
            .collect(),
        _ => Vec::new(),
    };
    if !delegated.is_empty()
        && let Some(plugin) = host.loaded().into_iter().find(|p| p.name == name)
    {
        // A bundled keymap's own commands are its keys too (`g d` through
        // `nvim-lsp`).
        let own: Vec<String> = editor
            .commands()
            .iter()
            .filter(|c| c.owner == plugin.owner && name != "quickfix")
            .map(|c| c.name.to_owned())
            .collect();
        let names: Vec<&str> = delegated.iter().chain(&own).map(String::as_str).collect();
        editor
            .delegate_global_key_commands(plugin.owner, &names)
            .map_err(|e| WasmError::Owner(e.to_string()))?;
    }
    Ok(())
}

fn load_target(
    host: &WasmHost,
    dir: Option<&Path>,
    editor: &mut Editor,
    target: &str,
) -> Result<Effects, WasmError> {
    load_resolved(host, editor, resolve_target(dir, target)?)
}

/// The default grants of the bundled WASM plugins that run programs: the
/// programs each runs, in the start directory (a program runs only in a
/// directory its plugin may read). `jupyter` runs a cell with Python (or
/// with `colab exec` on a Colab runtime); `colab` runs the Colab CLI, and
/// `gcloud` to sign in. Neither reads or writes files itself: a notebook
/// is saved by the editor's own save ([`Editor::claim_saves`]). A user's
/// `[plugins."wasm:<name>"]` config grants more or less.
fn register_bundled_wasm_grants(editor: &mut Editor) {
    let run = |programs: &[&str]| -> Vec<Capability> {
        let mut caps = vec![Capability::Fs {
            op: FsOp::Read,
            dir: GrantDir::Start(PathBuf::new()),
        }];
        caps.extend(programs.iter().map(|p| Capability::Run {
            program: (*p).to_owned(),
        }));
        caps
    };
    editor.set_bundled_defaults("wasm:jupyter", run(&["python3", "python", "colab"]));
    editor.set_bundled_defaults("wasm:colab", run(&["colab", "gcloud"]));
}
