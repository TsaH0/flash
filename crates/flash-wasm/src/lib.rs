//! Flash WebAssembly plugin runtime (`flash-wasm`).
//!
//! `flash-core` never links a plugin VM. [`WasmHost`] owns a single shared
//! `wasmi::Engine` with fuel metering enabled, and one persistent
//! `wasmi::Store`/`Instance` per loaded `.wasm` plugin on the main thread.
//!
//! Each call into a WASM plugin (`flash_init`, `flash_on_command`,
//! `flash_on_event`, `flash_render_statusline`, `flash_render_cmdline`)
//! refills the plugin's fuel budget and temporarily lends `&mut Editor` (or
//! `&Editor` for pure render callbacks) via an RAII drop guard, giving
//! zero-copy synchronous access with deterministic sub-millisecond latency.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use flash_core::display::{BlockId, BlockPlacement, DisplayKind, FoldId, InlayKind};
use flash_core::fsjob::{FsOpKind, FsResult, MAX_READ, encode_path};
use flash_core::marker::{Decor, MarkerSpec, Namespace, Sign};
use flash_core::procjob::{DEFAULT_OUTPUT, DEFAULT_TIMEOUT, MAX_TIMEOUT, RunJob};
use flash_core::term::TermJob;
use flash_core::{
    BatchProposeError, ChangeSet, ChangeSetBuilder, CmdlineAppearance, Context, CursorShape,
    DocProposal, DockSide, DocumentId, Editor, Effects, EventKinds, IoAnswer, LocalTarget,
    ModeFlags, Owner, PaneSpec, PanelId, PanelKind, PanelSpec, Place, PluginIoOp, ProposalMode,
    ProposeError, Range, Revision, Scope, ScratchSpec, Selection, ShowAt, Size, StatuslineContext,
    StatuslineLayout, Text, ToastLevel, Transaction, ViewId,
};
use serde::{Deserialize, Serialize};
use slotmap::{Key, KeyData};
use wasmi::{Caller, CompilationMode, Config, Engine, Linker, Memory, Module, Store, TypedFunc};

mod services;

/// The Flash WASM ABI version served by this runtime.
pub const WASM_ABI_VERSION: u32 = 2;

/// Default fuel budget for plugin initialization and commands (~125M Wasm
/// operators). wasmi 2 charges each Wasm operator (local and constant
/// moves included) where wasmi 0.40 charged its fused register
/// instructions: the same work costs about 2.5x the fuel, so the budgets
/// are 2.5x wasmi 0.40's (50M and 2M), the same headroom and time.
pub const DEFAULT_COMMAND_FUEL: u64 = 125_000_000;

/// Default fuel budget for per-frame UI render callbacks (~5M Wasm
/// operators).
pub const DEFAULT_RENDER_FUEL: u64 = 5_000_000;

/// Maximum re-entrant nesting depth across WASM -> Host -> WASM calls.
pub const MAX_NESTING: u32 = 8;

/// Execution limits for WASM plugins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmLimits {
    pub command_fuel: u64,
    pub render_fuel: u64,
}

impl Default for WasmLimits {
    fn default() -> Self {
        Self {
            command_fuel: DEFAULT_COMMAND_FUEL,
            render_fuel: DEFAULT_RENDER_FUEL,
        }
    }
}

/// Errors returned by [`WasmHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WasmError {
    Compile(String),
    Instantiate(String),
    AlreadyLoaded(String),
    NotLoaded(String),
    Runtime(String),
    Owner(String),
}

impl fmt::Display for WasmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WasmError::Compile(e) => write!(f, "wasm compile error: {e}"),
            WasmError::Instantiate(e) => write!(f, "wasm instantiate error: {e}"),
            WasmError::AlreadyLoaded(n) => write!(f, "wasm plugin {n:?} is already loaded"),
            WasmError::NotLoaded(n) => write!(f, "wasm plugin {n:?} is not loaded"),
            WasmError::Runtime(e) => write!(f, "wasm runtime error: {e}"),
            WasmError::Owner(e) => write!(f, "wasm owner error: {e}"),
        }
    }
}

impl std::error::Error for WasmError {}

/// Metadata about a loaded WASM plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmPluginInfo {
    pub name: String,
    pub owner: Owner,
    pub source: Option<PathBuf>,
    pub bytes: usize,
}

/// Scoped, panic-safe mutable borrow of [`Editor`] for the duration of one
/// WASM invocation on the main thread.
struct EditorCell {
    ptr: Cell<Option<NonNull<Editor>>>,
    depth: Cell<u32>,
}

impl EditorCell {
    fn new() -> Self {
        Self {
            ptr: Cell::new(None),
            depth: Cell::new(0),
        }
    }

    fn enter<'a>(&'a self, editor: &mut Editor) -> Result<EditorGuard<'a>, WasmError> {
        let d = self.depth.get();
        if d >= MAX_NESTING {
            return Err(WasmError::Runtime("wasm re-entrancy limit exceeded".into()));
        }
        let prev = self.ptr.replace(Some(NonNull::from(editor)));
        self.depth.set(d + 1);
        Ok(EditorGuard { cell: self, prev })
    }

    fn with_editor<R>(&self, f: impl FnOnce(&mut Editor) -> R) -> Option<R> {
        let mut ptr = self.ptr.get()?;
        // SAFETY: `ptr` is only populated inside `EditorGuard` on the single
        // main thread and cleared on drop; `with_editor` never re-enters while
        // the `&mut Editor` reference is alive because host functions do not
        // recursively call into WASM without `enter()` replacing the pointer.
        let ed = unsafe { ptr.as_mut() };
        Some(f(ed))
    }
}

struct EditorGuard<'a> {
    cell: &'a EditorCell,
    prev: Option<NonNull<Editor>>,
}

impl Drop for EditorGuard<'_> {
    fn drop(&mut self) {
        self.cell.ptr.set(self.prev);
        self.cell.depth.set(self.cell.depth.get().saturating_sub(1));
    }
}

/// Per-plugin state held inside its `wasmi::Store`.
struct PluginStoreData {
    owner: Owner,
    editor_cell: Rc<EditorCell>,
    host_weak: Weak<RefCell<HostInner>>,
    self_weak: Weak<RefCell<WasmPlugin>>,
    /// Keybindings accumulated per mode during `flash_init` (flushed at end of init).
    pending_binds: PendingBinds,
    /// Accumulated effects during the current host call.
    effects: Effects,
    /// Open panels indexed by opaque guest handle.
    panels: HashMap<u64, PanelId>,
    next_panel: u64,
    /// Monotonic ticket counter for async interactive callbacks (pick/input/confirm).
    next_ticket: u64,
    /// Registered marker/overlay namespaces by name.
    namespaces: HashMap<String, Namespace>,
    /// A `service_call` reply its buffer was too small for (ADR-019).
    service_reply: Option<Vec<u8>>,
}

struct WasmPlugin {
    name: String,
    owner: Owner,
    source: Option<PathBuf>,
    bytes_len: usize,
    store: Store<PluginStoreData>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    dealloc: Option<TypedFunc<(i32, i32), ()>>,
    on_command: Option<TypedFunc<(u32, i32, i32), i32>>,
    on_event: Option<TypedFunc<(u32, i32, i32), i32>>,
    render_statusline: Option<TypedFunc<(i32, i32), i64>>,
    render_cmdline: Option<TypedFunc<(i32, i32, i32, i32), i64>>,
    on_pick: Option<TypedFunc<(i32, i32), i32>>,
    on_input: Option<TypedFunc<(i32, i32, i32, i32), i32>>,
    on_confirm: Option<TypedFunc<(i32, i32), i32>>,
    on_timer: Option<TypedFunc<i64, i32>>,
    on_run: Option<TypedFunc<(i32, i32, i32, i32), i32>>,
    on_fs: Option<TypedFunc<(i32, i32, i32, i32), i32>>,
    on_save: Option<TypedFunc<i64, i64>>,
    /// `flash_service_invoke`, for services the module provides (ADR-019).
    service_invoke: Option<TypedFunc<(i32, i32), i64>>,
    /// `flash_on_ui(ptr, len) -> i32`: its surfaces' events (ADR-020).
    on_ui: Option<TypedFunc<(i32, i32), i32>>,
}

struct HostInner {
    engine: Engine,
    limits: WasmLimits,
    editor_cell: Rc<EditorCell>,
    plugins: Vec<Rc<RefCell<WasmPlugin>>>,
}

/// The WebAssembly plugin host.
pub struct WasmHost {
    inner: Rc<RefCell<HostInner>>,
}

impl WasmHost {
    /// Creates a new WASM host with fuel metering enabled.
    pub fn new(limits: WasmLimits) -> Self {
        let mut cfg = Config::default();
        cfg.consume_fuel(true);
        // Translated when loaded: lazy translation would charge a
        // function's translation to the fuel of the call that first runs
        // it (a render's small budget), and make first calls slow.
        cfg.compilation_mode(CompilationMode::Eager);
        let engine = Engine::new(&cfg);
        Self {
            inner: Rc::new(RefCell::new(HostInner {
                engine,
                limits,
                editor_cell: Rc::new(EditorCell::new()),
                plugins: Vec::new(),
            })),
        }
    }

    /// Updates execution fuel limits.
    pub fn set_limits(&self, limits: WasmLimits) {
        self.inner.borrow_mut().limits = limits;
    }

    /// Lists all currently loaded WASM plugins.
    pub fn loaded(&self) -> Vec<WasmPluginInfo> {
        self.inner
            .borrow()
            .plugins
            .iter()
            .map(|p| {
                let p = p.borrow();
                WasmPluginInfo {
                    name: p.name.clone(),
                    owner: p.owner,
                    source: p.source.clone(),
                    bytes: p.bytes_len,
                }
            })
            .collect()
    }

    /// Pumps completed interactive answers (custom pickers, minibuffer inputs,
    /// confirmations) and fired timers owned by WASM plugins without disturbing
    /// Luau-owned plugin answers or timers.
    pub fn pump(&self, editor: &mut Editor) -> Effects {
        if !editor.has_plugin_work() {
            return Effects::default();
        }
        let (owners, plugins, limits, editor_cell) = {
            let inner = self.inner.borrow();
            let owners: HashSet<Owner> = inner
                .plugins
                .iter()
                .map(|p| p.borrow().owner)
                .collect();
            let plugins: Vec<Rc<RefCell<WasmPlugin>>> = inner.plugins.clone();
            (owners, plugins, inner.limits, Rc::clone(&inner.editor_cell))
        };
        if owners.is_empty() {
            return Effects::default();
        }

        let answers = editor.take_plugin_answers_where(|o| owners.contains(&o));
        let timers = editor.take_fired_timers_where(|o| owners.contains(&o));
        let mut total_fx = Effects::default();

        for (owner, ticket, answer) in answers {
            let Some(plugin_rc) = plugins.iter().find(|p| p.borrow().owner == owner) else {
                continue;
            };
            let fx = {
                let Ok(_guard) = editor_cell.enter(editor) else {
                    continue;
                };
                let Ok(mut p) = plugin_rc.try_borrow_mut() else {
                    continue;
                };
                let _ = p.store.set_fuel(limits.command_fuel);
                let res: Result<(), String> = match answer {
                    IoAnswer::Pick(chosen) => match p.on_pick {
                        Some(cb) => {
                            let idx = chosen.map(|i| i as i32).unwrap_or(-1);
                            cb.call(&mut p.store, (ticket as i32, idx))
                                .map(drop)
                                .map_err(|e| e.to_string())
                        }
                        None => Ok(()),
                    },
                    IoAnswer::Input(opt_text) => match p.on_input {
                        Some(cb) => match opt_text {
                            Some(s) => match write_guest(&mut p, s.as_bytes()) {
                                Ok((ptr, len)) => {
                                    let r = cb.call(&mut p.store, (ticket as i32, 1, ptr, len));
                                    free_guest(&mut p, ptr, len);
                                    r.map(drop).map_err(|e| e.to_string())
                                }
                                Err(e) => Err(e.to_string()),
                            },
                            None => cb
                                .call(&mut p.store, (ticket as i32, 0, 0, 0))
                                .map(drop)
                                .map_err(|e| e.to_string()),
                        },
                        None => Ok(()),
                    },
                    IoAnswer::Confirm(yes) => match p.on_confirm {
                        Some(cb) => cb
                            .call(&mut p.store, (ticket as i32, i32::from(yes)))
                            .map(drop)
                            .map_err(|e| e.to_string()),
                        None => Ok(()),
                    },
                    IoAnswer::Run(run_res) => match p.on_run {
                        Some(cb) => {
                            let (ok, payload) = match run_res {
                                Ok(out) => (
                                    1,
                                    serde_json::to_vec(&WasmRunOutput {
                                        code: out.code,
                                        signal: out.signal,
                                        stdout: out.stdout,
                                        stderr: out.stderr,
                                        timed_out: out.timed_out,
                                        truncated: out.truncated,
                                        ms: out.ms,
                                        error: None,
                                    })
                                    .unwrap_or_default(),
                                ),
                                Err(err) => (
                                    0,
                                    serde_json::to_vec(&WasmRunOutput {
                                        code: None,
                                        signal: None,
                                        stdout: String::new(),
                                        stderr: String::new(),
                                        timed_out: false,
                                        truncated: false,
                                        ms: 0,
                                        error: Some(err),
                                    })
                                    .unwrap_or_default(),
                                ),
                            };
                            match write_guest(&mut p, &payload) {
                                Ok((ptr, len)) => {
                                    let r = cb.call(&mut p.store, (ticket as i32, ok, ptr, len));
                                    free_guest(&mut p, ptr, len);
                                    r.map(drop).map_err(|e| e.to_string())
                                }
                                Err(e) => Err(e.to_string()),
                            }
                        }
                        None => Ok(()),
                    },
                    IoAnswer::Fs(fs_res) => match p.on_fs {
                        Some(cb) => {
                            let (ok, out) = match fs_res {
                                FsResult::Text(text) => (
                                    1,
                                    WasmFsOutput {
                                        kind: "text".into(),
                                        text: Some(text),
                                        entries: Vec::new(),
                                        error: None,
                                    },
                                ),
                                FsResult::Entries { entries, .. } => (
                                    1,
                                    WasmFsOutput {
                                        kind: "entries".into(),
                                        text: None,
                                        entries: entries
                                            .into_iter()
                                            .map(|e| WasmFsEntry {
                                                name: e.name,
                                                path: encode_path(&e.path),
                                                kind: e.kind.name().into(),
                                                size: e.size,
                                            })
                                            .collect(),
                                        error: None,
                                    },
                                ),
                                FsResult::Done => (
                                    1,
                                    WasmFsOutput {
                                        kind: "done".into(),
                                        text: None,
                                        entries: Vec::new(),
                                        error: None,
                                    },
                                ),
                                FsResult::Stat(_) => (
                                    1,
                                    WasmFsOutput {
                                        kind: "stat".into(),
                                        text: None,
                                        entries: Vec::new(),
                                        error: None,
                                    },
                                ),
                                FsResult::Binary => (
                                    0,
                                    WasmFsOutput {
                                        kind: "error".into(),
                                        text: None,
                                        entries: Vec::new(),
                                        error: Some("binary file".into()),
                                    },
                                ),
                                FsResult::TooLarge => (
                                    0,
                                    WasmFsOutput {
                                        kind: "error".into(),
                                        text: None,
                                        entries: Vec::new(),
                                        error: Some("file too large".into()),
                                    },
                                ),
                                FsResult::Err(err) => (
                                    0,
                                    WasmFsOutput {
                                        kind: "error".into(),
                                        text: None,
                                        entries: Vec::new(),
                                        error: Some(err),
                                    },
                                ),
                            };
                            let payload = serde_json::to_vec(&out).unwrap_or_default();
                            match write_guest(&mut p, &payload) {
                                Ok((ptr, len)) => {
                                    let r = cb.call(&mut p.store, (ticket as i32, ok, ptr, len));
                                    free_guest(&mut p, ptr, len);
                                    r.map(drop).map_err(|e| e.to_string())
                                }
                                Err(e) => Err(e.to_string()),
                            }
                        }
                        None => Ok(()),
                    },
                    _ => Ok(()),
                };
                finish_callback(&mut p, res)
            };
            total_fx = total_fx.or(settle_callback(editor, fx));
        }

        for (owner, timer_id) in timers {
            let Some(plugin_rc) = plugins.iter().find(|p| p.borrow().owner == owner) else {
                continue;
            };
            let fx = {
                let Ok(_guard) = editor_cell.enter(editor) else {
                    continue;
                };
                let Ok(mut p) = plugin_rc.try_borrow_mut() else {
                    continue;
                };
                let _ = p.store.set_fuel(limits.command_fuel);
                let res = match p.on_timer {
                    Some(cb) => cb
                        .call(&mut p.store, timer_id as i64)
                        .map(drop)
                        .map_err(|e| e.to_string()),
                    None => Ok(()),
                };
                finish_callback(&mut p, res)
            };
            total_fx = total_fx.or(settle_callback(editor, fx));
        }

        total_fx
    }

    /// Returns whether a plugin named `name` is currently loaded.
    pub fn is_loaded(&self, name: &str) -> bool {
        self.inner
            .borrow()
            .plugins
            .iter()
            .any(|p| p.borrow().name == name)
    }

    /// Loads, instantiates, and initializes a `.wasm` plugin module.
    pub fn load_bytes(
        &self,
        editor: &mut Editor,
        name: &str,
        wasm_bytes: &[u8],
        source: Option<PathBuf>,
    ) -> Result<Effects, WasmError> {
        if self.is_loaded(name) {
            return Err(WasmError::AlreadyLoaded(name.to_owned()));
        }
        let (engine, limits, editor_cell) = {
            let inner = self.inner.borrow();
            (inner.engine.clone(), inner.limits, Rc::clone(&inner.editor_cell))
        };

        let module = Module::new(&engine, wasm_bytes)
            .map_err(|e| WasmError::Compile(format!("{name}: {e}")))?;

        let owner_label = format!("wasm:{name}");
        let owner = editor
            .new_owner(&owner_label)
            .map_err(|e| WasmError::Owner(e.to_string()))?;
        match &source {
            Some(path) => editor.set_plugin_source(owner, &path.display().to_string()),
            None => editor.set_plugin_source(owner, &flash_core::bundled_source(&owner_label)),
        }

        let mut store = Store::new(
            &engine,
            PluginStoreData {
                owner,
                editor_cell: Rc::clone(&editor_cell),
                host_weak: Rc::downgrade(&self.inner),
                self_weak: Weak::new(),
                pending_binds: HashMap::new(),
                effects: Effects::default(),
                panels: HashMap::new(),
                next_panel: 1,
                next_ticket: 1,
                namespaces: HashMap::new(),
                service_reply: None,
            },
        );
        store
            .set_fuel(limits.command_fuel)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;

        let mut linker = Linker::<PluginStoreData>::new(&engine);
        register_host_functions(&mut linker)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;

        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|e| {
                editor.remove_owner(owner);
                WasmError::Instantiate(format!("{name}: {e}"))
            })?;

        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| {
                editor.remove_owner(owner);
                WasmError::Instantiate(format!("{name}: missing exported `memory`"))
            })?;

        let alloc = instance
            .get_typed_func::<i32, i32>(&store, "flash_alloc")
            .map_err(|e| {
                editor.remove_owner(owner);
                WasmError::Instantiate(format!("{name}: missing `flash_alloc`: {e}"))
            })?;
        let dealloc = instance
            .get_typed_func::<(i32, i32), ()>(&store, "flash_dealloc")
            .ok();
        let init_fn = instance
            .get_typed_func::<(), i32>(&store, "flash_init")
            .map_err(|e| {
                editor.remove_owner(owner);
                WasmError::Instantiate(format!("{name}: missing `flash_init`: {e}"))
            })?;
        let on_command = instance
            .get_typed_func::<(u32, i32, i32), i32>(&store, "flash_on_command")
            .ok();
        let on_event = instance
            .get_typed_func::<(u32, i32, i32), i32>(&store, "flash_on_event")
            .ok();
        let render_statusline = instance
            .get_typed_func::<(i32, i32), i64>(&store, "flash_render_statusline")
            .ok();
        let render_cmdline = instance
            .get_typed_func::<(i32, i32, i32, i32), i64>(&store, "flash_render_cmdline")
            .ok();
        let on_pick = instance
            .get_typed_func::<(i32, i32), i32>(&store, "flash_on_pick")
            .ok();
        let on_input = instance
            .get_typed_func::<(i32, i32, i32, i32), i32>(&store, "flash_on_input")
            .ok();
        let on_confirm = instance
            .get_typed_func::<(i32, i32), i32>(&store, "flash_on_confirm")
            .ok();
        let on_timer = instance
            .get_typed_func::<i64, i32>(&store, "flash_on_timer")
            .ok();
        let on_run = instance
            .get_typed_func::<(i32, i32, i32, i32), i32>(&store, "flash_on_run")
            .ok();
        let on_fs = instance
            .get_typed_func::<(i32, i32, i32, i32), i32>(&store, "flash_on_fs")
            .ok();
        let on_save = instance
            .get_typed_func::<i64, i64>(&store, "flash_on_save")
            .ok();
        let service_invoke = instance
            .get_typed_func::<(i32, i32), i64>(&store, "flash_service_invoke")
            .ok();
        let on_ui = instance
            .get_typed_func::<(i32, i32), i32>(&store, "flash_on_ui")
            .ok();

        let plugin = Rc::new(RefCell::new(WasmPlugin {
            name: name.to_owned(),
            owner,
            source,
            bytes_len: wasm_bytes.len(),
            store,
            memory,
            alloc,
            dealloc,
            on_command,
            on_event,
            render_statusline,
            render_cmdline,
            on_pick,
            on_input,
            on_confirm,
            on_timer,
            on_run,
            on_fs,
            on_save,
            service_invoke,
            on_ui,
        }));

        plugin.borrow_mut().store.data_mut().self_weak = Rc::downgrade(&plugin);
        self.inner.borrow_mut().plugins.push(Rc::clone(&plugin));
        if on_ui.is_some() {
            // Its surfaces' events come as plugin events scoped to it.
            let plugin_weak = Rc::downgrade(&plugin);
            let host_weak = Rc::downgrade(&self.inner);
            let subscribed = editor.subscribe(EventKinds::PLUGIN, owner, move |ed, events| {
                invoke_ui(&plugin_weak, &host_weak, ed, events)
            });
            if subscribed.is_err() {
                self.unload_internal(editor, owner);
                return Err(WasmError::Instantiate(format!(
                    "{name}: its owner was removed"
                )));
            }
        }

        let init_res = {
            let _guard = match editor_cell.enter(editor) {
                Ok(guard) => guard,
                Err(e) => {
                    self.unload_internal(editor, owner);
                    return Err(e);
                }
            };
            let mut p = plugin.borrow_mut();
            let _ = p.store.set_fuel(limits.command_fuel);
            init_fn.call(&mut p.store, ())
        };

        // Flush any accumulated keybindings & collect effects.
        let (pending_binds, fx) = {
            let mut p = plugin.borrow_mut();
            let data = p.store.data_mut();
            (
                std::mem::take(&mut data.pending_binds),
                std::mem::take(&mut data.effects),
            )
        };

        match init_res {
            Ok(0) => Ok(fx.or(apply_binds_reporting(editor, owner, name, pending_binds))),
            Ok(code) => {
                self.unload_internal(editor, owner);
                Err(WasmError::Runtime(format!(
                    "{name}: flash_init returned error code {code}"
                )))
            }
            Err(e) => {
                self.unload_internal(editor, owner);
                Err(WasmError::Runtime(format!("{name}: {e}")))
            }
        }
    }

    /// Unloads a loaded WASM plugin by name, cleaning up all its modes,
    /// keymaps, commands, hooks, panels, and UI providers in `flash-core`.
    pub fn unload(&self, editor: &mut Editor, name: &str) -> Result<Effects, WasmError> {
        let owner = self
            .inner
            .borrow()
            .plugins
            .iter()
            .find(|p| p.borrow().name == name)
            .map(|p| p.borrow().owner)
            .ok_or_else(|| WasmError::NotLoaded(name.to_owned()))?;
        self.unload_internal(editor, owner);
        Ok(Effects {
            text: true,
            selection: true,
            scroll: true,
            mode: true,
            markers: true,
            message: true,
            ..Effects::default()
        })
    }

    fn unload_internal(&self, editor: &mut Editor, owner: Owner) {
        editor.remove_owner(owner);
        self.inner
            .borrow_mut()
            .plugins
            .retain(|p| p.borrow().owner != owner);
        services::prune();
    }
}

/// What an asynchronous callback (pick, input, confirm, timer) left to do
/// once the editor is no longer lent: its effects, its queued bindings,
/// and its trap, if it trapped.
struct Settled {
    owner: Owner,
    name: String,
    effects: Effects,
    pending: PendingBinds,
    error: Option<String>,
}

/// Takes what a finished callback left in `plugin`'s store.
fn finish_callback(plugin: &mut WasmPlugin, res: Result<(), String>) -> Settled {
    let data = plugin.store.data_mut();
    Settled {
        owner: data.owner,
        name: plugin.name.clone(),
        effects: std::mem::take(&mut data.effects),
        pending: std::mem::take(&mut data.pending_binds),
        error: res.err(),
    }
}

/// Applies a finished callback's bindings and reports its trap, as command
/// dispatch does; the callback may have changed what the plugin's
/// statusline or command line shows, so both caches are cleared.
fn settle_callback(editor: &mut Editor, done: Settled) -> Effects {
    editor.mark_statusline_dirty();
    let mut fx = done.effects;
    if !done.pending.is_empty() {
        fx = fx.or(apply_binds_reporting(editor, done.owner, &done.name, done.pending));
    }
    if let Some(e) = done.error {
        fx = fx.or(editor.notify(format!("wasm:{}: {e}", done.name)));
    }
    fx
}

/// Option `name`'s value in the focused view, as `set_option` reads it
/// (`true`, `4`, a choice's name), so a plugin can write back what it read.
fn option_text(ed: &Editor, name: &str) -> Option<String> {
    let id = ed.options().id(name)?;
    let value = ed.option(id, ed.focus())?;
    Some(ed.options().format(id, value))
}

/// Keybindings queued by `bind_key`/`unbind_key`, per mode name, in call
/// order. An unbind is a row with an empty command.
type PendingBinds = HashMap<String, Vec<(String, String)>>;

/// The layer one mode's queued rows make: a later row for the same keys
/// replaces an earlier one, and an unbind (empty command) takes the keys'
/// earlier rows out, so `unbind_key` drops a key from the batch rather than
/// naming a command that does not exist (which would refuse the layer).
fn batch_layer(rows: &[(String, String)]) -> Vec<(&str, &str)> {
    let mut layer: Vec<(&str, &str)> = Vec::with_capacity(rows.len());
    for (keys, command) in rows {
        let keys = keys.trim();
        layer.retain(|&(k, _)| k != keys);
        if !command.trim().is_empty() {
            layer.push((keys, command.as_str()));
        }
    }
    layer
}

/// Applies a batch of queued bindings: each mode named in it gets `owner`'s
/// layer replaced by the batch's rows for that mode. Returns one message
/// per mode whose layer was refused (it keeps its previous layer).
fn apply_binds(editor: &mut Editor, owner: Owner, pending: PendingBinds) -> Vec<String> {
    let mut errors = Vec::new();
    for (mode_name, rows) in pending {
        let Some(mode_id) = editor.modes().id(&mode_name) else {
            errors.push(format!("bind_keys({mode_name}): no such mode"));
            continue;
        };
        if let Err(e) = editor.bind_keys(owner, mode_id, &batch_layer(&rows)) {
            errors.push(format!("bind_keys({mode_name}) failed: {e}"));
        }
    }
    errors
}

/// Applies `pending` and reports each refused layer on the status line.
fn apply_binds_reporting(editor: &mut Editor, owner: Owner, name: &str, pending: PendingBinds) -> Effects {
    let mut fx = Effects::default();
    for e in apply_binds(editor, owner, pending) {
        fx = fx.or(editor.notify(format!("wasm:{name}: {e}")));
    }
    fx
}

/// Writes `bytes` into guest linear memory using `flash_alloc`.
fn write_guest(plugin: &mut WasmPlugin, bytes: &[u8]) -> Result<(i32, i32), WasmError> {
    let len = i32::try_from(bytes.len()).map_err(|_| WasmError::Runtime("buffer too large".into()))?;
    if len == 0 {
        return Ok((0, 0));
    }
    let ptr = plugin
        .alloc
        .call(&mut plugin.store, len)
        .map_err(|e| WasmError::Runtime(format!("flash_alloc failed: {e}")))?;
    plugin
        .memory
        .write(&mut plugin.store, ptr as usize, bytes)
        .map_err(|e| WasmError::Runtime(format!("guest memory write failed: {e}")))?;
    Ok((ptr, len))
}

/// Frees a guest buffer if `flash_dealloc` is exported.
fn free_guest(plugin: &mut WasmPlugin, ptr: i32, len: i32) {
    if len > 0
        && let Some(dealloc) = plugin.dealloc
    {
        let _ = dealloc.call(&mut plugin.store, (ptr, len));
    }
}

/// Reads a UTF-8 string from guest linear memory inside a host function.
fn read_str(caller: &Caller<'_, PluginStoreData>, ptr: i32, len: i32) -> Option<String> {
    if len <= 0 {
        return Some(String::new());
    }
    let mem = caller.get_export("memory")?.into_memory()?;
    let mut buf = vec![0u8; len as usize];
    mem.read(caller, ptr as usize, &mut buf).ok()?;
    String::from_utf8(buf).ok()
}

/// Writes bytes into a caller-provided `(out_ptr, out_cap)` buffer, returning
/// the number of bytes written (or negative required length if too small).
fn write_out(
    caller: &mut Caller<'_, PluginStoreData>,
    out_ptr: i32,
    out_cap: i32,
    bytes: &[u8],
) -> i32 {
    if bytes.len() > out_cap.max(0) as usize {
        return -(bytes.len() as i32);
    }
    let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
        return -1;
    };
    if mem.write(caller, out_ptr as usize, bytes).is_err() {
        return -1;
    }
    bytes.len() as i32
}

/// Invokes a command callback on a loaded WASM plugin.
fn invoke_command(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    cb_id: u32,
    editor: &mut Editor,
    cx: &Context<'_>,
) -> Effects {
    let (Some(plugin_rc), Some(host_rc)) = (plugin_weak.upgrade(), host_weak.upgrade()) else {
        return Effects::default();
    };
    let (editor_cell, fuel) = {
        let h = host_rc.borrow();
        (Rc::clone(&h.editor_cell), h.limits.command_fuel)
    };
    let Ok(_guard) = editor_cell.enter(editor) else {
        return Effects::default();
    };
    let Ok(mut plugin) = plugin_rc.try_borrow_mut() else {
        return Effects::default();
    };
    let Some(func) = plugin.on_command else {
        return Effects::default();
    };
    let _ = plugin.store.set_fuel(fuel);
    plugin.store.data_mut().effects = Effects::default();
    let arg = cx.arg.unwrap_or("");
    let Ok((ptr, len)) = write_guest(&mut plugin, arg.as_bytes()) else {
        return Effects::default();
    };
    let res = func.call(&mut plugin.store, (cb_id, ptr, len));
    free_guest(&mut plugin, ptr, len);
    let pending = std::mem::take(&mut plugin.store.data_mut().pending_binds);
    let owner = plugin.owner;
    let name = plugin.name.clone();
    let mut fx = std::mem::take(&mut plugin.store.data_mut().effects);
    drop(plugin);
    drop(_guard);
    editor.mark_statusline_dirty();
    fx = fx.or(apply_binds_reporting(editor, owner, &name, pending));
    if let Err(e) = res {
        fx = fx.or(editor.notify(format!("wasm:{name}: {e}")));
    }
    fx
}

/// Asks the frontend for `op` for `owner`'s `ticket`, once the core's
/// capability gate let it through (ADR-019): a refused file or program is
/// answered here, as the frontend would have answered it, and never
/// reaches the frontend, so every frontend refuses the same requests.
fn ask_gated_io(ed: &mut Editor, owner: Owner, ticket: u64, op: PluginIoOp) -> Effects {
    match ed.gate_plugin_io(owner, &op) {
        Ok(()) => ed.ask_plugin_io(owner, ticket, op),
        Err(refusal) => {
            let answer = match op {
                PluginIoOp::Run(_) | PluginIoOp::Spawn(_) => IoAnswer::Run(Err(refusal)),
                _ => IoAnswer::Fs(FsResult::Err(refusal)),
            };
            ed.deliver_plugin_io(owner, ticket, answer);
            Effects::default()
        }
    }
}

/// Whether `doc` is a terminal `owner` opened: the only ones a plugin may
/// type into.
fn owns_terminal(ed: &Editor, owner: Owner, doc: DocumentId) -> bool {
    ed.is_terminal(doc) && ed.scratch_owner(doc) == Some(owner)
}

/// Largest text a `flash_on_save` callback may give (a notebook with
/// its outputs).
const MAX_SAVE_TEXT: usize = 64 << 20;

/// Invokes `flash_on_save` for a document whose saves the plugin claimed
/// (`claim_saves`): the text to write, or why the save must fail.
fn invoke_save(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    editor: &mut Editor,
    doc: DocumentId,
) -> Result<String, String> {
    let (Some(plugin_rc), Some(host_rc)) = (plugin_weak.upgrade(), host_weak.upgrade()) else {
        return Err("plugin is gone".into());
    };
    let (editor_cell, fuel) = {
        let h = host_rc.borrow();
        (Rc::clone(&h.editor_cell), h.limits.command_fuel)
    };
    let Ok(_guard) = editor_cell.enter(editor) else {
        return Err("plugin is busy".into());
    };
    let Ok(mut plugin) = plugin_rc.try_borrow_mut() else {
        return Err("plugin is busy".into());
    };
    let Some(func) = plugin.on_save else {
        return Err("plugin has no flash_on_save".into());
    };
    let _ = plugin.store.set_fuel(fuel);
    plugin.store.data_mut().effects = Effects::default();
    let packed = func
        .call(&mut plugin.store, doc.data().as_ffi() as i64)
        .map_err(|e| e.to_string())?;
    let buf = take_returned(&mut plugin, packed, MAX_SAVE_TEXT)
        .ok_or_else(|| "plugin gave nothing to save".to_owned())?;
    String::from_utf8(buf).map_err(|_| "plugin gave text that is not UTF-8".into())
}

/// Invokes an event hook callback on a loaded WASM plugin.
/// Gives a module its surfaces' events (ADR-020): each `core.ui` plugin
/// event's data, as JSON, to `flash_on_ui`, under the command fuel.
fn invoke_ui(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    editor: &mut Editor,
    events: &[flash_core::EditorEvent],
) -> Effects {
    let payloads: Vec<Vec<u8>> = events
        .iter()
        .filter_map(|e| match e {
            flash_core::EditorEvent::Plugin { id } => editor.plugin_event(*id),
            _ => None,
        })
        .filter(|(name, _)| *name == flash_core::UI_EVENT)
        .filter_map(|(_, data)| serde_json::to_vec(data).ok())
        .collect();
    if payloads.is_empty() {
        return Effects::default();
    }
    let (Some(plugin_rc), Some(host_rc)) = (plugin_weak.upgrade(), host_weak.upgrade()) else {
        return Effects::default();
    };
    let (editor_cell, fuel) = {
        let h = host_rc.borrow();
        (Rc::clone(&h.editor_cell), h.limits.command_fuel)
    };
    let Ok(guard) = editor_cell.enter(editor) else {
        return Effects::default();
    };
    let Ok(mut plugin) = plugin_rc.try_borrow_mut() else {
        return Effects::default();
    };
    let Some(func) = plugin.on_ui else {
        return Effects::default();
    };
    plugin.store.data_mut().effects = Effects::default();
    for payload in payloads {
        let _ = plugin.store.set_fuel(fuel);
        let Ok((ptr, len)) = write_guest(&mut plugin, &payload) else {
            break;
        };
        let _ = func.call(&mut plugin.store, (ptr, len));
        free_guest(&mut plugin, ptr, len);
    }
    let pending = std::mem::take(&mut plugin.store.data_mut().pending_binds);
    let owner = plugin.owner;
    let name = plugin.name.clone();
    let fx = std::mem::take(&mut plugin.store.data_mut().effects);
    drop(plugin);
    drop(guard);
    if pending.is_empty() {
        return fx;
    }
    fx.or(apply_binds_reporting(editor, owner, &name, pending))
}

fn invoke_event(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    cb_id: u32,
    editor: &mut Editor,
    payload: &str,
) -> Effects {
    let (Some(plugin_rc), Some(host_rc)) = (plugin_weak.upgrade(), host_weak.upgrade()) else {
        return Effects::default();
    };
    let (editor_cell, fuel) = {
        let h = host_rc.borrow();
        (Rc::clone(&h.editor_cell), h.limits.render_fuel)
    };
    let Ok(_guard) = editor_cell.enter(editor) else {
        return Effects::default();
    };
    let Ok(mut plugin) = plugin_rc.try_borrow_mut() else {
        return Effects::default();
    };
    let Some(func) = plugin.on_event else {
        return Effects::default();
    };
    let _ = plugin.store.set_fuel(fuel);
    plugin.store.data_mut().effects = Effects::default();
    let Ok((ptr, len)) = write_guest(&mut plugin, payload.as_bytes()) else {
        return Effects::default();
    };
    let _ = func.call(&mut plugin.store, (cb_id, ptr, len));
    free_guest(&mut plugin, ptr, len);
    let pending = std::mem::take(&mut plugin.store.data_mut().pending_binds);
    let owner = plugin.owner;
    let name = plugin.name.clone();
    let fx = std::mem::take(&mut plugin.store.data_mut().effects);
    drop(plugin);
    drop(_guard);
    if pending.is_empty() {
        return fx;
    }
    fx.or(apply_binds_reporting(editor, owner, &name, pending))
}

/// Invokes `flash_render_statusline` on a loaded WASM plugin.
fn invoke_statusline(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    ctx: &StatuslineContext,
) -> Option<StatuslineLayout> {
    let (plugin_rc, host_rc) = (plugin_weak.upgrade()?, host_weak.upgrade()?);
    let fuel = host_rc.borrow().limits.render_fuel;
    let mut plugin = plugin_rc.try_borrow_mut().ok()?;
    let func = plugin.render_statusline?;
    let _ = plugin.store.set_fuel(fuel);
    let json = serde_json::to_vec(ctx).ok()?;
    let (ptr, len) = write_guest(&mut plugin, &json).ok()?;
    let packed = func.call(&mut plugin.store, (ptr, len));
    free_guest(&mut plugin, ptr, len);
    let buf = take_returned(&mut plugin, packed.ok()?, 65_536)?;
    serde_json::from_slice(&buf).ok()
}

/// Reads and frees the `(ptr << 32) | len` buffer a render callback
/// returned (`0`: none). A buffer over `max` bytes is freed unread, so a
/// misbehaving provider does not leak guest memory every frame.
fn take_returned(plugin: &mut WasmPlugin, packed: i64, max: usize) -> Option<Vec<u8>> {
    if packed == 0 {
        return None;
    }
    let out_ptr = ((packed as u64) >> 32) as u32;
    let out_len = (packed as u64 & 0xFFFF_FFFF) as u32;
    if out_len == 0 {
        return None;
    }
    let mut buf = vec![0u8; (out_len as usize).min(max)];
    let read = out_len as usize <= max
        && plugin
            .memory
            .read(&plugin.store, out_ptr as usize, &mut buf)
            .is_ok();
    free_guest(plugin, out_ptr as i32, out_len as i32);
    read.then_some(buf)
}

/// Invokes `flash_render_cmdline` on a loaded WASM plugin.
fn invoke_cmdline(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    kind: &str,
    input: &str,
) -> Option<CmdlineAppearance> {
    let (plugin_rc, host_rc) = (plugin_weak.upgrade()?, host_weak.upgrade()?);
    let fuel = host_rc.borrow().limits.render_fuel;
    let mut plugin = plugin_rc.try_borrow_mut().ok()?;
    let func = plugin.render_cmdline?;
    let _ = plugin.store.set_fuel(fuel);
    let (kptr, klen) = write_guest(&mut plugin, kind.as_bytes()).ok()?;
    let (iptr, ilen) = match write_guest(&mut plugin, input.as_bytes()) {
        Ok(written) => written,
        Err(_) => {
            free_guest(&mut plugin, kptr, klen);
            return None;
        }
    };
    let packed = func.call(&mut plugin.store, (kptr, klen, iptr, ilen));
    free_guest(&mut plugin, kptr, klen);
    free_guest(&mut plugin, iptr, ilen);
    let buf = take_returned(&mut plugin, packed.ok()?, 32_768)?;
    serde_json::from_slice(&buf).ok()
}

#[derive(Deserialize)]
struct WasmPanelSpec {
    kind: String, // "float" | "bottom" | "left" | "right"
    #[serde(default = "default_size")]
    size: u16,
    #[serde(default)]
    percent: bool,
    #[serde(default = "default_collapse")]
    collapse_below: u16,
    #[serde(default)]
    title: String,
    #[serde(default)]
    header: String,
    #[serde(default)]
    footer: String,
    panes: Vec<WasmPaneSpec>,
    /// Which pane takes focus: absent focuses the first; `null` none.
    #[serde(default, deserialize_with = "present")]
    focus: Option<Option<usize>>,
}

/// A field that is present (even `null`) is `Some`: tells `"focus": null`
/// from a missing field, which plain `Option<Option<_>>` cannot.
fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

fn default_size() -> u16 {
    35
}
fn default_collapse() -> u16 {
    80
}

#[derive(Deserialize)]
struct WasmPaneSpec {
    doc_id: u64,
    #[serde(default)]
    width: Option<u16>,
    #[serde(default)]
    width_percent: bool,
    #[serde(default)]
    primary: bool,
}

#[derive(Deserialize)]
struct WasmPickItem {
    text: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    preview: Option<String>,
    #[serde(default)]
    language: Option<String>,
}

fn parse_event_kind(name: &str) -> Option<EventKinds> {
    match name {
        "edit" | "document" => Some(EventKinds::DOCUMENT),
        "selection" => Some(EventKinds::SELECTION),
        "mode" => Some(EventKinds::MODE),
        "view" => Some(EventKinds::VIEW),
        "buffer" | "open" | "close" => Some(EventKinds::BUFFER),
        "save" => Some(EventKinds::SAVE),
        "focus" => Some(EventKinds::FOCUS),
        // The focused view changed (a pane chosen, a buffer shown), as
        // Luau's `view-focus`; `focus` is the terminal's.
        "view-focus" => Some(EventKinds::VIEW_FOCUS),
        "resize" => Some(EventKinds::RESIZE),
        "diagnostics" => Some(EventKinds::DIAGNOSTICS),
        "pending" => Some(EventKinds::PENDING),
        "plugin" => Some(EventKinds::PLUGIN),
        _ => None,
    }
}

/// Registers the full Flash WASM ABI v1 host import table under module `"flash"`.
fn register_host_functions(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    // 1. Modes
    linker.func_wrap(
        "flash",
        "register_mode",
        |caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         flags_bits: u32,
         cursor_kind: u32|
         -> i32 {
            let Some(name) = read_str(&caller, name_ptr, name_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let flags = ModeFlags {
                insert_unbound: (flags_bits & 1) != 0,
                terminal_unbound: false,
                min_grapheme: (flags_bits & 2) != 0,
                extend: (flags_bits & 4) != 0,
            };
            let cursor = match cursor_kind {
                1 => CursorShape::Bar,
                2 => CursorShape::Underline,
                _ => CursorShape::Block,
            };
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    if ed.modes().id(&name).is_some() {
                        return 0;
                    }
                    match ed.register_mode(&name, owner, flags, cursor) {
                        Ok(_) => 0,
                        Err(_) => -1,
                    }
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_mode",
        |mut caller: Caller<'_, PluginStoreData>, name_ptr: i32, name_len: i32| -> i32 {
            let Some(name) = read_str(&caller, name_ptr, name_len) else {
                return -1;
            };
            let fx = caller.data().editor_cell.with_editor(|ed| {
                let mode_id = ed.modes().id(&name)?;
                let view = ed.focus()?;
                Some(ed.set_mode(view, mode_id))
            });
            match fx {
                Some(Some(fx)) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_mode",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let mode = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.modes()
                        .info(ed.input_mode())
                        .map(|m| m.name.to_owned())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            write_out(&mut caller, out_ptr, out_cap, mode.as_bytes())
        },
    )?;

    // 2. Keymaps
    linker.func_wrap(
        "flash",
        "bind_key",
        |mut caller: Caller<'_, PluginStoreData>,
         mode_ptr: i32,
         mode_len: i32,
         seq_ptr: i32,
         seq_len: i32,
         cmd_ptr: i32,
         cmd_len: i32|
         -> i32 {
            let (Some(mode), Some(seq), Some(cmd)) = (
                read_str(&caller, mode_ptr, mode_len),
                read_str(&caller, seq_ptr, seq_len),
                read_str(&caller, cmd_ptr, cmd_len),
            ) else {
                return -1;
            };
            caller
                .data_mut()
                .pending_binds
                .entry(mode)
                .or_default()
                .push((seq, cmd));
            0
        },
    )?;

    linker.func_wrap(
        "flash",
        "unbind_key",
        |mut caller: Caller<'_, PluginStoreData>,
         mode_ptr: i32,
         mode_len: i32,
         seq_ptr: i32,
         seq_len: i32|
         -> i32 {
            let (Some(mode), Some(seq)) = (
                read_str(&caller, mode_ptr, mode_len),
                read_str(&caller, seq_ptr, seq_len),
            ) else {
                return -1;
            };
            caller
                .data_mut()
                .pending_binds
                .entry(mode)
                .or_default()
                .push((seq, String::new()));
            0
        },
    )?;

    linker.func_wrap(
        "flash",
        "flush_keys",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            let owner = caller.data().owner;
            let pending = std::mem::take(&mut caller.data_mut().pending_binds);
            // No message: a plugin may try a layer and fall back on `-1`.
            caller
                .data()
                .editor_cell
                .with_editor(|ed| if apply_binds(ed, owner, pending).is_empty() { 0 } else { -1 })
                .unwrap_or(-1)
        },
    )?;

    // 3. Commands & Events
    linker.func_wrap(
        "flash",
        "register_command",
        |caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         doc_ptr: i32,
         doc_len: i32,
         cb_id: u32|
         -> i32 {
            let (Some(name), Some(doc)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, doc_ptr, doc_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.register_command(&name, owner, &doc, move |ed, cx| {
                        invoke_command(&plugin_weak, &host_weak, cb_id, ed, cx)
                    })
                    .map(|_| 0)
                    .unwrap_or(-1)
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "override_command",
        |caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         doc_ptr: i32,
         doc_len: i32,
         cb_id: u32|
         -> i32 {
            let (Some(name), Some(doc)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, doc_ptr, doc_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.override_command(&name, owner, &doc, move |ed, cx| {
                        invoke_command(&plugin_weak, &host_weak, cb_id, ed, cx)
                    })
                    .map(|_| 0)
                    .unwrap_or(-1)
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "run_command",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         arg_ptr: i32,
         arg_len: i32|
         -> i32 {
            let (Some(name), Some(arg)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, arg_ptr, arg_len),
            ) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let cx = Context {
                    arg: if arg.is_empty() { None } else { Some(&arg) },
                    ..Context::default()
                };
                // An unknown name is still reported to the user by
                // `run_named`, and to the plugin as a failure.
                let known = ed.commands().id(&name).is_some();
                (known, ed.run_named(&name, &cx))
            });
            match res {
                Some((known, fx)) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    if known { 0 } else { -1 }
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "on_event",
        |caller: Caller<'_, PluginStoreData>,
         kind_ptr: i32,
         kind_len: i32,
         cb_id: u32|
         -> i32 {
            let Some(kind_name) = read_str(&caller, kind_ptr, kind_len) else {
                return -1;
            };
            let Some(kinds) = parse_event_kind(&kind_name) else {
                return -1;
            };
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.subscribe(kinds, owner, move |ed, _ev| {
                        invoke_event(&plugin_weak, &host_weak, cb_id, ed, &kind_name)
                    })
                    .map_or(-1, |_| 0)
                })
                .unwrap_or(-1)
        },
    )?;

    // 4. Statusline & Command Line UI Providers
    linker.func_wrap(
        "flash",
        "register_statusline",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.set_statusline_provider(owner, move |ctx| {
                        invoke_statusline(&plugin_weak, &host_weak, ctx)
                    })
                    .map(|_| 0)
                    .unwrap_or(-1)
                })
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "mark_statusline_dirty",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            caller.data().editor_cell.with_editor(|ed| {
                ed.mark_statusline_dirty();
            });
            caller.data_mut().effects.message = true;
            0
        },
    )?;

    linker.func_wrap(
        "flash",
        "register_cmdline",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    ed.set_cmdline_provider(owner, move |kind, input| {
                        invoke_cmdline(&plugin_weak, &host_weak, kind, input)
                    })
                    .map(|_| 0)
                    .unwrap_or(-1)
                })
                .unwrap_or(-1)
        },
    )?;

    // 5. Panes, Scratch Buffers, Panels
    linker.func_wrap(
        "flash",
        "split_pane",
        |mut caller: Caller<'_, PluginStoreData>, vertical: u32| -> i32 {
            let cmd = if vertical != 0 {
                "vsplit"
            } else {
                "split"
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named(cmd, &Context::default()))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "close_pane",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named("close-view", &Context::default()))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "focus_pane",
        |mut caller: Caller<'_, PluginStoreData>, dir_ptr: i32, dir_len: i32| -> i32 {
            let Some(dir) = read_str(&caller, dir_ptr, dir_len) else {
                return -1;
            };
            let cmd = match dir.as_str() {
                "left" => "jump-view-left",
                "right" => "jump-view-right",
                "up" => "jump-view-up",
                "down" => "jump-view-down",
                "next" => "next-tile",
                "prev" => "previous-tile",
                _ => return -1,
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named(cmd, &Context::default()))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "create_scratch",
        |caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         text_ptr: i32,
         text_len: i32|
         -> i64 {
            let (Some(name), Some(text)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, text_ptr, text_len),
            ) else {
                return 0;
            };
            let owner = caller.data().owner;
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let spec = ScratchSpec {
                        name,
                        text: Text::from(text.as_str()),
                        read_only: true,
                        listed: false,
                        language: None,
                    };
                    ed.open_scratch(owner, spec)
                        .map(|id| id.data().as_ffi() as i64)
                        .unwrap_or(0)
                })
                .unwrap_or(0)
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_scratch_text",
        |mut caller: Caller<'_, PluginStoreData>,
         doc_bits: i64,
         text_ptr: i32,
         text_len: i32|
         -> i32 {
            let Some(text) = read_str(&caller, text_ptr, text_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let doc = DocumentId::from(KeyData::from_ffi(doc_bits as u64));
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.replace_scratch_text(owner, doc, &text));
            match res {
                Some(Ok(fx)) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "open_panel",
        |mut caller: Caller<'_, PluginStoreData>, spec_ptr: i32, spec_len: i32| -> i64 {
            let Some(json) = read_str(&caller, spec_ptr, spec_len) else {
                return 0;
            };
            let Ok(spec): Result<WasmPanelSpec, _> = serde_json::from_str(&json) else {
                return 0;
            };
            let owner = caller.data().owner;
            let size = if spec.percent {
                Size::Percent(spec.size.min(100) as u8)
            } else {
                Size::Cells(spec.size)
            };
            let kind = match spec.kind.as_str() {
                "bottom" => PanelKind::Dock {
                    side: DockSide::Bottom,
                    size,
                },
                "left" => PanelKind::Dock {
                    side: DockSide::Left,
                    size,
                },
                "right" => PanelKind::Dock {
                    side: DockSide::Right,
                    size,
                },
                _ => PanelKind::Float {
                    collapse_below: spec.collapse_below,
                },
            };
            let panes = spec
                .panes
                .into_iter()
                .map(|p| PaneSpec {
                    doc: DocumentId::from(KeyData::from_ffi(p.doc_id)),
                    width: p.width.map(|w| {
                        if p.width_percent {
                            Size::Percent(w.min(100) as u8)
                        } else {
                            Size::Cells(w)
                        }
                    }),
                    primary: p.primary,
                })
                .collect();
            let panel_spec = PanelSpec {
                kind,
                title: spec.title,
                header: spec.header,
                footer: spec.footer,
                panes,
            };
            let focus = spec.focus.unwrap_or(Some(0));
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.open_panel(owner, panel_spec, focus));
            match res {
                Some(Ok(panel_id)) => {
                    let data = caller.data_mut();
                    let handle = data.next_panel;
                    data.next_panel += 1;
                    data.panels.insert(handle, panel_id);
                    data.effects.resize = true;
                    handle as i64
                }
                _ => 0,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "close_panel",
        |mut caller: Caller<'_, PluginStoreData>, panel_bits: i64| -> i32 {
            let owner = caller.data().owner;
            let Some(panel_id) = caller.data_mut().panels.remove(&(panel_bits as u64)) else {
                return -1;
            };
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.close_panel(owner, panel_id));
            match res {
                Some(Ok(())) => {
                    caller.data_mut().effects.resize = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    // 6. Pickers & Quickfix
    linker.func_wrap(
        "flash",
        "open_picker",
        |mut caller: Caller<'_, PluginStoreData>, kind_ptr: i32, kind_len: i32| -> i32 {
            let Some(kind) = read_str(&caller, kind_ptr, kind_len) else {
                return -1;
            };
            let cmd = match kind.as_str() {
                "files" => "picker-files",
                "files_here" => "picker-files-here",
                "global_search" => "picker-global-search",
                "buffers" => "picker-buffers",
                "commands" => "picker-commands",
                "jumps" => "picker-jumps",
                "diagnostics" => "picker-diagnostics",
                "workspace_diagnostics" => "picker-workspace-diagnostics",
                "symbols" => "picker-symbols",
                "workspace_symbols" => "picker-workspace-symbols",
                "last" => "picker-last",
                _ => return -1,
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named(cmd, &Context::default()))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "open_custom_picker",
        |mut caller: Caller<'_, PluginStoreData>,
         title_ptr: i32,
         title_len: i32,
         items_ptr: i32,
         items_len: i32|
         -> i32 {
            let (Some(title), Some(json)) = (
                read_str(&caller, title_ptr, title_len),
                read_str(&caller, items_ptr, items_len),
            ) else {
                return -1;
            };
            let Ok(raw_items): Result<Vec<WasmPickItem>, _> = serde_json::from_str(&json) else {
                return -1;
            };
            let owner = caller.data().owner;
            let items: Vec<flash_core::PickSpec> = raw_items
                .into_iter()
                .map(|i| flash_core::PickSpec {
                    text: i.text,
                    detail: i.detail,
                    preview: i.preview.map(|s| Text::from(s.as_str())),
                    language: i.language,
                })
                .collect();
            let ticket = {
                let d = caller.data_mut();
                let t = d.next_ticket;
                d.next_ticket = d.next_ticket.wrapping_add(1).max(1);
                t
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_pick(owner, ticket, &title, items))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                ticket as i32
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "compile_run",
        |mut caller: Caller<'_, PluginStoreData>, cmd_ptr: i32, cmd_len: i32| -> i32 {
            let Some(arg) = read_str(&caller, cmd_ptr, cmd_len) else {
                return -1;
            };
            let cx = Context {
                arg: if arg.is_empty() { None } else { Some(&arg) },
                ..Context::default()
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named("compile", &cx))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "quickfix_next",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named("next-error", &Context::default()))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "quickfix_prev",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.run_named("previous-error", &Context::default()))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    // 7. Options, Messages, Notifications, Buffer Access
    linker.func_wrap(
        "flash",
        "set_option",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         val_ptr: i32,
         val_len: i32|
         -> i32 {
            let (Some(name), Some(val)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, val_ptr, val_len),
            ) else {
                return -1;
            };
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_option_text(Scope::Global, &name, &val));
            match res {
                Some(Ok(())) => {
                    caller.data_mut().effects.message = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_message",
        |mut caller: Caller<'_, PluginStoreData>, msg_ptr: i32, msg_len: i32| -> i32 {
            let Some(msg) = read_str(&caller, msg_ptr, msg_len) else {
                return -1;
            };
            if let Some(fx) = caller.data().editor_cell.with_editor(|ed| ed.notify(msg)) {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "notify",
        |mut caller: Caller<'_, PluginStoreData>,
         lvl_ptr: i32,
         lvl_len: i32,
         msg_ptr: i32,
         msg_len: i32|
         -> i32 {
            let (Some(lvl), Some(msg)) = (
                read_str(&caller, lvl_ptr, lvl_len),
                read_str(&caller, msg_ptr, msg_len),
            ) else {
                return -1;
            };
            let level = match lvl.as_str() {
                "success" => ToastLevel::Success,
                "warn" | "warning" => ToastLevel::Warning,
                "error" => ToastLevel::Error,
                "progress" => ToastLevel::Progress,
                _ => ToastLevel::Info,
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.notify_toast(level, None, &msg))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_buffer_info",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let json = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let Some(view) = ed.focus() else {
                        return "{}".to_owned();
                    };
                    let Some((v, doc)) = ed.view_document(view) else {
                        return "{}".to_owned();
                    };
                    let mode = ed
                        .modes()
                        .info(v.mode())
                        .map(|m| m.name)
                        .unwrap_or("normal");
                    serde_json::json!({
                        "doc_id": v.doc().data().as_ffi(),
                        "path": doc.path().map(|p| p.display().to_string()),
                        "name": doc.name().map(str::to_owned).or_else(|| doc.path().and_then(|p| p.file_name()).and_then(|s| s.to_str()).map(str::to_owned)).unwrap_or_else(|| "[scratch]".to_owned()),
                        "lines": doc.text().line_count(),
                        "bytes": doc.text().byte_len(),
                        "modified": doc.is_modified(),
                        "mode": mode,
                    })
                    .to_string()
                })
                .unwrap_or_else(|| "{}".to_owned());
            write_out(&mut caller, out_ptr, out_cap, json.as_bytes())
        },
    )?;

    // 8. Deep Deep Extensibility: Buffer R/W, Point/Mark/Selection,
    //    Buffers/Views, Buffer-Local Keymaps & Vars, Overlays/Markers,
    //    Minibuffer Input/Confirm, Timers, Registers, and Options.

    linker.func_wrap(
        "flash",
        "buffer_text",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            if out_cap == 0 {
                return caller
                    .data()
                    .editor_cell
                    .with_editor(|ed| {
                        let view = ed.focus()?;
                        let (_, doc) = ed.view_document(view)?;
                        Some(doc.text().byte_len() as i32)
                    })
                    .flatten()
                    .unwrap_or(0);
            }
            let content = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let (_, doc) = ed.view_document(view)?;
                    let len = doc.text().byte_len().min(out_cap.max(0) as usize);
                    let mut out = String::with_capacity(len);
                    for chunk in doc.text().chunks() {
                        if out.len() >= len {
                            break;
                        }
                        let rem = len - out.len();
                        if chunk.len() <= rem {
                            out.push_str(chunk);
                        } else {
                            let mut cut = rem;
                            while cut > 0 && !chunk.is_char_boundary(cut) {
                                cut -= 1;
                            }
                            out.push_str(&chunk[..cut]);
                            break;
                        }
                    }
                    Some(out)
                })
                .flatten()
                .unwrap_or_default();
            write_out(&mut caller, out_ptr, out_cap, content.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_slice",
        |mut caller: Caller<'_, PluginStoreData>,
         start: i32,
         end: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            if start < 0 || end < start {
                return -1;
            }
            let slice = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let (_, doc) = ed.view_document(view)?;
                    let len = doc.text().byte_len();
                    let s = (start as usize).min(len);
                    let e = (end as usize).min(len);
                    doc.text().slice(s..e).ok().map(|sl| sl.to_string())
                })
                .flatten();
            let Some(slice) = slice else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, slice.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_line",
        |mut caller: Caller<'_, PluginStoreData>, line_idx: i32, out_ptr: i32, out_cap: i32| -> i32 {
            if line_idx < 0 {
                return -1;
            }
            let line = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let (_, doc) = ed.view_document(view)?;
                    let range = doc.text().line_range(line_idx as usize).ok()?;
                    doc.text().slice(range).ok().map(|sl| sl.to_string())
                })
                .flatten();
            let Some(line) = line else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, line.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_replace",
        |mut caller: Caller<'_, PluginStoreData>,
         start: i32,
         end: i32,
         text_ptr: i32,
         text_len: i32|
         -> i32 {
            if start < 0 || end < start {
                return -1;
            }
            let Some(replacement) = read_str(&caller, text_ptr, text_len) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let (_, doc) = ed.view_document(view)?;
                let len = doc.text().byte_len();
                let s = (start as usize).min(len);
                let e = (end as usize).min(len);
                if s > e {
                    return None;
                }
                let mut builder = ChangeSetBuilder::new(len);
                if s > 0 {
                    builder.retain(s);
                }
                if e > s {
                    builder.delete(e - s);
                }
                if !replacement.is_empty() {
                    builder.insert(&replacement);
                }
                builder.retain_rest();
                let cs = builder.finish().ok()?;
                let new_cursor = s + replacement.len();
                let txn = Transaction::new(cs, Some(Selection::point(new_cursor)));
                ed.commit(view, txn).ok()?;
                Some(())
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_insert_at_cursor",
        |mut caller: Caller<'_, PluginStoreData>, text_ptr: i32, text_len: i32| -> i32 {
            let Some(insert_text) = read_str(&caller, text_ptr, text_len) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                // Where the cursor is drawn: before the block cursor's
                // grapheme in normal mode, else at the head.
                let at = ed.cursor_position(view)?;
                let (_, doc) = ed.view_document(view)?;
                let len = doc.text().byte_len();
                let pos = at.min(len);
                let mut builder = ChangeSetBuilder::new(len);
                if pos > 0 {
                    builder.retain(pos);
                }
                if !insert_text.is_empty() {
                    builder.insert(&insert_text);
                }
                builder.retain_rest();
                let cs = builder.finish().ok()?;
                let txn = Transaction::new(cs, Some(Selection::point(pos + insert_text.len())));
                ed.commit(view, txn).ok()?;
                Some(())
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_undo",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                ed.undo(view).ok()
            });
            match res {
                Some(Some(_)) => {
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_redo",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                ed.redo(view).ok()
            });
            match res {
                Some(Some(_)) => {
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "selection_get",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let json = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let sel = ed.selection(view)?;
                    let r = sel.primary();
                    let cursor = ed.cursor_position(view)?;
                    let (v, doc) = ed.view_document(view)?;
                    let loc = v.cursor();
                    // The cursor's line, in O(log n): plugins edit the line
                    // without copying the whole buffer.
                    let text = doc.text();
                    let cursor_line = text.line_of_offset(cursor).ok()?;
                    let content = text.line_range(cursor_line).ok()?;
                    let full = text.line_range_with_terminator(cursor_line).ok()?;
                    Some(
                        serde_json::json!({
                            "anchor": r.anchor(),
                            "head": r.head(),
                            "cursor": cursor,
                            "start": r.start(),
                            "end": r.end(),
                            "line": loc.map(|l| l.line).unwrap_or(0),
                            "col": loc.map(|l| l.column).unwrap_or(0),
                            "bytes": text.byte_len(),
                            "lines": text.line_count(),
                            "line_start": content.start,
                            "line_end": content.end,
                            "line_next": full.end,
                        })
                        .to_string(),
                    )
                })
                .flatten()
                .unwrap_or_else(|| "{}".to_owned());
            write_out(&mut caller, out_ptr, out_cap, json.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "selection_set",
        |caller: Caller<'_, PluginStoreData>, anchor: i32, head: i32| -> i32 {
            if anchor < 0 || head < 0 {
                return -1;
            }
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let (_, doc) = ed.view_document(view)?;
                let len = doc.text().byte_len();
                let a = (anchor as usize).min(len);
                let h = (head as usize).min(len);
                let sel = Selection::single(Range::new(a, h));
                ed.set_selection(view, sel).ok()
            });
            match res {
                Some(Some(())) => 0,
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "list_buffers",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let json = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let active_doc = ed
                        .focus()
                        .and_then(|v| ed.view(v))
                        .map(|v| v.doc());
                    let items: Vec<serde_json::Value> = ed
                        .documents()
                        .map(|(id, doc)| {
                            serde_json::json!({
                                "doc_id": id.data().as_ffi(),
                                "path": doc.path().map(|p| p.display().to_string()),
                                "name": doc.name().map(str::to_owned).or_else(|| doc.path().and_then(|p| p.file_name()).and_then(|s| s.to_str()).map(str::to_owned)).unwrap_or_else(|| "[scratch]".to_owned()),
                                "modified": doc.is_modified(),
                                "lines": doc.text().line_count(),
                                "bytes": doc.text().byte_len(),
                                "active": active_doc == Some(id),
                            })
                        })
                        .collect();
                    serde_json::Value::Array(items).to_string()
                })
                .unwrap_or_else(|| "[]".to_owned());
            write_out(&mut caller, out_ptr, out_cap, json.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "open_file",
        |mut caller: Caller<'_, PluginStoreData>, path_ptr: i32, path_len: i32| -> i32 {
            let Some(path) = read_str(&caller, path_ptr, path_len) else {
                return -1;
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.open_file(PathBuf::from(path), Place::Focused))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "switch_buffer",
        |mut caller: Caller<'_, PluginStoreData>, doc_bits: i64| -> i32 {
            let doc_id = DocumentId::from(KeyData::from_ffi(doc_bits as u64));
            let res = caller.data().editor_cell.with_editor(|ed| {
                let existing = ed
                    .views()
                    .find(|(_, v)| v.doc() == doc_id)
                    .map(|(vid, _)| vid);
                let target_view = match existing {
                    Some(v) => v,
                    None => ed.open_view(doc_id).ok()?,
                };
                ed.set_focus(target_view).ok()
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.resize = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "list_views",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let json = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let focus = ed.focus();
                    let items: Vec<serde_json::Value> = ed
                        .views()
                        .map(|(vid, v)| {
                            let mode = ed
                                .modes()
                                .info(v.mode())
                                .map(|m| m.name)
                                .unwrap_or("normal");
                            serde_json::json!({
                                "view_id": vid.data().as_ffi(),
                                "doc_id": v.doc().data().as_ffi(),
                                "mode": mode,
                                "active": focus == Some(vid),
                            })
                        })
                        .collect();
                    serde_json::Value::Array(items).to_string()
                })
                .unwrap_or_else(|| "[]".to_owned());
            write_out(&mut caller, out_ptr, out_cap, json.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "focus_view",
        |caller: Caller<'_, PluginStoreData>, view_bits: i64| -> i32 {
            let view_id = ViewId::from(KeyData::from_ffi(view_bits as u64));
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_focus(view_id));
            match res {
                Some(Ok(())) => 0,
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_local_keymap",
        |caller: Caller<'_, PluginStoreData>,
         target_kind: i32,
         mode_ptr: i32,
         mode_len: i32,
         pairs_ptr: i32,
         pairs_len: i32|
         -> i32 {
            let (Some(mode_name), Some(json)) = (
                read_str(&caller, mode_ptr, mode_len),
                read_str(&caller, pairs_ptr, pairs_len),
            ) else {
                return -1;
            };
            let Ok(pairs): Result<Vec<(String, String)>, _> = serde_json::from_str(&json) else {
                return -1;
            };
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let mode_id = ed.modes().id(&mode_name)?;
                let target = if target_kind == 1 {
                    LocalTarget::View(view)
                } else {
                    LocalTarget::Doc(ed.view(view)?.doc())
                };
                let borrowed: Vec<(&str, &str)> = pairs
                    .iter()
                    .map(|(k, c)| (k.as_str(), c.as_str()))
                    .collect();
                ed.bind_local(owner, target, mode_id, &borrowed).ok()
            });
            match res {
                Some(Some(())) => 0,
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_buffer_var",
        |caller: Caller<'_, PluginStoreData>,
         key_ptr: i32,
         key_len: i32,
         val_ptr: i32,
         val_len: i32|
         -> i32 {
            let (Some(key), Some(val)) = (
                read_str(&caller, key_ptr, key_len),
                read_str(&caller, val_ptr, val_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                ed.set_view_state(view, owner, &key, Arc::new(val)).ok()
            });
            match res {
                Some(Some(_)) => 0,
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_buffer_var",
        |mut caller: Caller<'_, PluginStoreData>,
         key_ptr: i32,
         key_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            let Some(key) = read_str(&caller, key_ptr, key_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let val = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let any = ed.view_state(view, owner, &key)?;
                    any.downcast_ref::<String>().cloned()
                })
                .flatten();
            let Some(val) = val else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, val.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "overlay_add",
        |mut caller: Caller<'_, PluginStoreData>,
         ns_ptr: i32,
         ns_len: i32,
         start: i32,
         end: i32,
         scope_ptr: i32,
         scope_len: i32|
         -> i32 {
            if start < 0 || end < start {
                return -1;
            }
            let (Some(ns_name), Some(scope_name)) = (
                read_str(&caller, ns_ptr, ns_len),
                read_str(&caller, scope_ptr, scope_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let existing_ns = caller.data().namespaces.get(&ns_name).copied();
            let res = caller.data().editor_cell.with_editor(|ed| {
                let ns = match existing_ns {
                    Some(n) => n,
                    None => ed
                        .namespace(&ns_name)
                        .or_else(|| ed.register_namespace(&ns_name, owner).ok())?,
                };
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                let scope_id = ed.plugin_scope(&scope_name).ok()?;
                let mut spec = MarkerSpec::new(start as usize, end as usize, ns, owner);
                spec.decoration = Some(scope_id);
                ed.add_marker(doc, spec).ok()?;
                Some(ns)
            });
            match res {
                Some(Some(ns)) => {
                    caller.data_mut().namespaces.insert(ns_name, ns);
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "overlay_clear",
        |mut caller: Caller<'_, PluginStoreData>, ns_ptr: i32, ns_len: i32| -> i32 {
            let Some(ns_name) = read_str(&caller, ns_ptr, ns_len) else {
                return -1;
            };
            let existing_ns = caller.data().namespaces.get(&ns_name).copied();
            let res = caller.data().editor_cell.with_editor(|ed| {
                let ns = existing_ns.or_else(|| ed.namespace(&ns_name))?;
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                Some(ed.clear_namespace_in(doc, ns))
            });
            match res {
                Some(Some(n)) => {
                    caller.data_mut().effects.text = true;
                    n as i32
                }
                _ => 0,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "ask_input",
        |mut caller: Caller<'_, PluginStoreData>,
         label_ptr: i32,
         label_len: i32,
         init_ptr: i32,
         init_len: i32|
         -> i32 {
            let (Some(label), Some(initial)) = (
                read_str(&caller, label_ptr, label_len),
                read_str(&caller, init_ptr, init_len),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = {
                let d = caller.data_mut();
                let t = d.next_ticket;
                d.next_ticket = d.next_ticket.wrapping_add(1).max(1);
                t
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_input(owner, ticket, &label, &initial))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                ticket as i32
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "ask_confirm",
        |mut caller: Caller<'_, PluginStoreData>, text_ptr: i32, text_len: i32| -> i32 {
            let Some(text) = read_str(&caller, text_ptr, text_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = {
                let d = caller.data_mut();
                let t = d.next_ticket;
                d.next_ticket = d.next_ticket.wrapping_add(1).max(1);
                t
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_confirm(owner, ticket, &text))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                ticket as i32
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "add_timer",
        |caller: Caller<'_, PluginStoreData>, delay_ms: i64, repeat: i32| -> i64 {
            if delay_ms < 0 {
                return -1;
            }
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                ed.add_plugin_timer(owner, Duration::from_millis(delay_ms as u64), repeat != 0)
            });
            match res {
                Some(Ok(id)) => id as i64,
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "cancel_timer",
        |caller: Caller<'_, PluginStoreData>, timer_id: i64| -> i32 {
            let owner = caller.data().owner;
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.cancel_plugin_timer(owner, timer_id as u64));
            if res == Some(true) { 0 } else { -1 }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_register",
        |mut caller: Caller<'_, PluginStoreData>, reg_char: i32, out_ptr: i32, out_cap: i32| -> i32 {
            let Some(ch) = char::from_u32(reg_char as u32) else {
                return -1;
            };
            let val = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    ed.read_register(ch, view).ok().map(|v| v.join("\n"))
                })
                .flatten();
            let Some(val) = val else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, val.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_register",
        |caller: Caller<'_, PluginStoreData>,
         reg_char: i32,
         text_ptr: i32,
         text_len: i32|
         -> i32 {
            let (Some(ch), Some(val)) = (
                char::from_u32(reg_char as u32),
                read_str(&caller, text_ptr, text_len),
            ) else {
                return -1;
            };
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.write_register(ch, vec![val]));
            match res {
                Some(Ok(())) => 0,
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_option",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            let Some(name) = read_str(&caller, name_ptr, name_len) else {
                return -1;
            };
            let val = caller
                .data()
                .editor_cell
                .with_editor(|ed| option_text(ed, &name))
                .flatten();
            let Some(val) = val else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, val.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_buffer_option",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         val_ptr: i32,
         val_len: i32|
         -> i32 {
            let (Some(name), Some(val)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, val_ptr, val_len),
            ) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                ed.set_option_text(Scope::Document(doc), &name, &val).ok()
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.message = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    // --- Extended ABI v2 host imports (process, fs, terminal, line decor, language, globals) ---

    linker.func_wrap(
        "flash",
        "run_process",
        |mut caller: Caller<'_, PluginStoreData>, spec_ptr: i32, spec_len: i32| -> i32 {
            let Some(raw) = read_str(&caller, spec_ptr, spec_len) else {
                return -1;
            };
            let Ok(spec): Result<WasmRunProcessSpec, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            if spec.cmd.is_empty() {
                return -1;
            }
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let timeout = spec
                .timeout_ms
                .map(|ms| Duration::from_millis(ms).min(MAX_TIMEOUT))
                .unwrap_or(DEFAULT_TIMEOUT);
            let job = RunJob {
                cmd: spec.cmd,
                cwd: spec.cwd.map(PathBuf::from),
                stdin: spec.stdin,
                timeout,
                max_output: DEFAULT_OUTPUT,
            };
            let fx = caller
                .data()
                .editor_cell
                .with_editor(|ed| ask_gated_io(ed, owner, ticket, PluginIoOp::Run(Box::new(job))));
            match fx {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    ticket as i32
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "fs_read",
        |mut caller: Caller<'_, PluginStoreData>, path_ptr: i32, path_len: i32| -> i32 {
            let Some(path) = read_str(&caller, path_ptr, path_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let op = PluginIoOp::Fs(FsOpKind::Read {
                path: PathBuf::from(path),
                max: MAX_READ,
            });
            let fx = caller
                .data()
                .editor_cell
                .with_editor(|ed| ask_gated_io(ed, owner, ticket, op));
            match fx {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    ticket as i32
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "fs_write",
        |mut caller: Caller<'_, PluginStoreData>,
         path_ptr: i32,
         path_len: i32,
         data_ptr: i32,
         data_len: i32|
         -> i32 {
            let Some(path) = read_str(&caller, path_ptr, path_len) else {
                return -1;
            };
            let Some(data) = read_str(&caller, data_ptr, data_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let op = PluginIoOp::Fs(FsOpKind::Write {
                path: PathBuf::from(path),
                text: data.into_bytes(),
            });
            let fx = caller
                .data()
                .editor_cell
                .with_editor(|ed| ask_gated_io(ed, owner, ticket, op));
            match fx {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    ticket as i32
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "fs_list",
        |mut caller: Caller<'_, PluginStoreData>, path_ptr: i32, path_len: i32| -> i32 {
            let Some(path) = read_str(&caller, path_ptr, path_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let op = PluginIoOp::Fs(FsOpKind::List {
                dir: PathBuf::from(path),
                hidden: false,
            });
            let fx = caller
                .data()
                .editor_cell
                .with_editor(|ed| ask_gated_io(ed, owner, ticket, op));
            match fx {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    ticket as i32
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "open_terminal",
        |mut caller: Caller<'_, PluginStoreData>, spec_ptr: i32, spec_len: i32| -> i64 {
            let Some(raw) = read_str(&caller, spec_ptr, spec_len) else {
                return -1;
            };
            let Ok(spec): Result<WasmTerminalSpec, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            if spec.cmd.is_empty() {
                return -1;
            }
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let show_at = match spec.show_at.as_str() {
                "here" => ShowAt::Here,
                "vsplit" => ShowAt::Split { vertical: true },
                "hsplit" => ShowAt::Split { vertical: false },
                _ => ShowAt::Auto,
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let doc = ed.open_terminal(owner, &spec.title, (80, 24), true).ok()?;
                let view = ed.show_buffer(owner, doc, show_at).ok()?;
                let mut fx = Effects {
                    text: true,
                    selection: true,
                    scroll: true,
                    mode: true,
                    markers: true,
                    ..Effects::default()
                };
                if spec.enter {
                    fx = fx.or(ed.terminal_enter(view));
                }
                let job = TermJob {
                    doc,
                    run: RunJob {
                        cmd: spec.cmd,
                        cwd: spec.cwd.map(PathBuf::from),
                        stdin: None,
                        timeout: DEFAULT_TIMEOUT,
                        max_output: DEFAULT_OUTPUT,
                    },
                    env: spec.env,
                };
                fx = fx.or(ed.ask_plugin_io(owner, ticket, PluginIoOp::Terminal(Box::new(job))));
                Some((doc, fx))
            });
            match res {
                Some(Some((doc, fx))) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    doc.data().as_ffi() as i64
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "terminal_send",
        |mut caller: Caller<'_, PluginStoreData>, doc_id: i64, ptr: i32, len: i32| -> i32 {
            let Some(text) = read_str(&caller, ptr, len) else {
                return -1;
            };
            let doc = DocumentId::from(KeyData::from_ffi(doc_id as u64));
            let owner = caller.data().owner;
            // Only the plugin's own terminals, as for Luau's
            // `ed:terminal_send`: typing into the user's shell would run
            // programs past the plugin's `run:` grants.
            let fx = caller.data().editor_cell.with_editor(|ed| {
                owns_terminal(ed, owner, doc).then(|| ed.terminal_send(doc, text.into_bytes()))
            });
            match fx.flatten() {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "decorate_lines",
        |mut caller: Caller<'_, PluginStoreData>,
         ns_ptr: i32,
         ns_len: i32,
         items_ptr: i32,
         items_len: i32|
         -> i32 {
            let (Some(ns_name), Some(raw)) = (
                read_str(&caller, ns_ptr, ns_len),
                read_str(&caller, items_ptr, items_len),
            ) else {
                return -1;
            };
            let Ok(specs): Result<Vec<WasmLineDecor>, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            let owner = caller.data().owner;
            let cached_ns = caller.data().namespaces.get(&ns_name).copied();
            let res = caller.data().editor_cell.with_editor(|ed| {
                let ns = match cached_ns {
                    Some(ns) => ns,
                    None => ed.register_namespace(&ns_name, owner).ok()?,
                };
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                let line_count = ed.document(doc)?.text().line_count();
                let mut items = Vec::with_capacity(specs.len());
                for s in specs {
                    if s.line >= line_count {
                        continue;
                    }
                    let sign = match s.sign {
                        Some((ch_str, scope_name)) => ch_str.chars().next().and_then(|ch| {
                            ed.plugin_scope(&scope_name)
                                .ok()
                                .map(|scope| Sign { ch, scope })
                        }),
                        None => None,
                    };
                    let line_scope = s
                        .line_scope
                        .as_deref()
                        .and_then(|sc| ed.plugin_scope(sc).ok());
                    let text = match s.text {
                        Some((txt, scope_name)) => ed
                            .plugin_scope(&scope_name)
                            .ok()
                            .map(|scope| (txt.into_boxed_str(), scope)),
                        None => None,
                    };
                    items.push((
                        s.line,
                        Decor {
                            sign,
                            line_scope,
                            text,
                        },
                    ));
                }
                ed.decorate_lines(doc, ns, owner, items).ok()?;
                Some(ns)
            });
            match res {
                Some(Some(ns)) => {
                    caller.data_mut().namespaces.insert(ns_name, ns);
                    caller.data_mut().effects.markers = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    // --- ABI v2.1 (ADR-016): revision-checked proposals ---
    fn proposal_doc(ed: &Editor, id: i64) -> Option<DocumentId> {
        if id == 0 {
            Some(ed.view(ed.focus()?)?.doc())
        } else {
            let doc = DocumentId::from(KeyData::from_ffi(id as u64));
            ed.document(doc).is_some().then_some(doc)
        }
    }
    /// `-1` bad input, `-2` stale, `-3` conflict.
    fn propose_code(e: &ProposeError) -> i64 {
        match e {
            ProposeError::Stale { .. } => -2,
            ProposeError::Conflict { .. } => -3,
            ProposeError::Editor(_) => -1,
        }
    }
    fn proposal_of(ed: &Editor, p: WasmProposal) -> Result<DocProposal, i64> {
        let doc = proposal_doc(ed, p.doc).ok_or(-1)?;
        let expected = Revision::from_raw(p.revision);
        let len = ed
            .document(doc)
            .and_then(|d| d.text_len_at(expected))
            .ok_or(-2)?;
        let changes =
            ChangeSet::from_edits(len, p.edits.iter().map(|(a, b, t)| (*a..*b, t.as_str())))
                .map_err(|_| -1)?;
        Ok(DocProposal {
            doc,
            expected,
            changes,
        })
    }
    fn wasm_mode(mode: Option<&str>) -> Option<ProposalMode> {
        mode.map_or(Some(ProposalMode::Strict), ProposalMode::parse)
    }

    linker.func_wrap(
        "flash",
        "buffer_revision",
        |caller: Caller<'_, PluginStoreData>| -> i64 {
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let doc = proposal_doc(ed, 0)?;
                    i64::try_from(ed.document(doc)?.revision().get()).ok()
                })
                .flatten()
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "propose",
        |mut caller: Caller<'_, PluginStoreData>, json_ptr: i32, json_len: i32| -> i64 {
            let Some(raw) = read_str(&caller, json_ptr, json_len) else {
                return -1;
            };
            let Ok(p): Result<WasmProposal, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let mode = wasm_mode(p.mode.as_deref()).ok_or(-1)?;
                let view = ed.focus().ok_or(-1)?;
                let p = proposal_of(ed, WasmProposal { doc: 0, ..p })?;
                ed.propose_with(view, p.expected, Transaction::new(p.changes, None), mode)
                    .map_err(|e| propose_code(&e))
                    .map(|r| i64::try_from(r.get()).unwrap_or(i64::MAX))
            });
            match res {
                Some(Ok(r)) => {
                    let fx = &mut caller.data_mut().effects;
                    fx.text = true;
                    fx.selection = true;
                    r
                }
                Some(Err(code)) => code,
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "propose_batch",
        |mut caller: Caller<'_, PluginStoreData>, json_ptr: i32, json_len: i32| -> i64 {
            let Some(raw) = read_str(&caller, json_ptr, json_len) else {
                return -1;
            };
            let Ok(batch): Result<WasmBatch, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let mode = wasm_mode(batch.mode.as_deref()).ok_or(-1)?;
                let proposals = batch
                    .docs
                    .into_iter()
                    .map(|p| proposal_of(ed, p))
                    .collect::<Result<Vec<_>, i64>>()?;
                match ed.propose_batch(proposals, mode) {
                    Ok(group) => Ok(i64::try_from(group.0).unwrap_or(i64::MAX)),
                    Err(BatchProposeError::Proposal { error, .. }) => Err(propose_code(&error)),
                    Err(_) => Err(-1),
                }
            });
            match res {
                Some(Ok(group)) => {
                    let fx = &mut caller.data_mut().effects;
                    fx.text = true;
                    fx.selection = true;
                    group
                }
                Some(Err(code)) => code,
                None => -1,
            }
        },
    )?;

    // --- ABI v2.1 (ADR-018): multibuffers ---
    fn multibuffer_of_ffi(id: i64) -> flash_core::MultiBufferId {
        flash_core::MultiBufferId::from(KeyData::from_ffi(id as u64))
    }
    linker.func_wrap(
        "flash",
        "multibuffer_create",
        |caller: Caller<'_, PluginStoreData>, title_ptr: i32, title_len: i32| -> i64 {
            let Some(title) = read_str(&caller, title_ptr, title_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.create_multibuffer(owner, &title).ok())
                .flatten()
                .map_or(-1, |mb| mb.data().as_ffi() as i64)
        },
    )?;
    linker.func_wrap(
        "flash",
        "multibuffer_push",
        |mut caller: Caller<'_, PluginStoreData>,
         mb: i64,
         doc: i64,
         first: i64,
         last: i64,
         context: i64|
         -> i64 {
            let (Ok(first), Ok(last), Ok(context)) = (
                usize::try_from(first),
                usize::try_from(last),
                usize::try_from(context),
            ) else {
                return -1;
            };
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                let doc = proposal_doc(ed, doc)?;
                ed.push_excerpt(
                    multibuffer_of_ffi(mb),
                    owner,
                    flash_core::ExcerptSource::Document(doc),
                    first,
                    last,
                    context,
                )
                .ok()
            });
            match res.flatten() {
                Some((id, fx)) => {
                    let all = caller.data().effects.or(fx);
                    caller.data_mut().effects = all;
                    caller.data_mut().effects.text = true;
                    i64::try_from(id.0).unwrap_or(i64::MAX)
                }
                None => -1,
            }
        },
    )?;
    linker.func_wrap(
        "flash",
        "multibuffer_clear",
        |mut caller: Caller<'_, PluginStoreData>, id: i64| -> i32 {
            let owner = caller.data().owner;
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.clear_multibuffer(multibuffer_of_ffi(id), owner).ok())
                .flatten();
            match res {
                Some(fx) => {
                    let all = caller.data().effects.or(fx);
                    caller.data_mut().effects = all;
                    caller.data_mut().effects.text = true;
                    0
                }
                None => -1,
            }
        },
    )?;
    linker.func_wrap(
        "flash",
        "multibuffer_show",
        |mut caller: Caller<'_, PluginStoreData>, id: i64| -> i32 {
            let shown = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let doc = ed.multibuffer_document(multibuffer_of_ffi(id))?;
                    ed.open_view(doc).ok()
                })
                .flatten();
            if shown.is_none() {
                return -1;
            }
            let fx = &mut caller.data_mut().effects;
            fx.text = true;
            fx.selection = true;
            fx.scroll = true;
            fx.resize = true;
            0
        },
    )?;

    // --- ABI v2.1 (ADR-015): inlays, folds and blocks in the focused buffer ---
    fn focused_doc(ed: &Editor) -> Option<DocumentId> {
        Some(ed.view(ed.focus()?)?.doc())
    }
    fn display_changed(caller: &mut Caller<'_, PluginStoreData>) {
        let fx = &mut caller.data_mut().effects;
        fx.markers = true;
        fx.scroll = true;
    }

    linker.func_wrap(
        "flash",
        "inlay_set",
        |mut caller: Caller<'_, PluginStoreData>, items_ptr: i32, items_len: i32| -> i32 {
            let Some(raw) = read_str(&caller, items_ptr, items_len) else {
                return -1;
            };
            let Ok(specs): Result<Vec<WasmInlay>, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                let doc = focused_doc(ed)?;
                let mut items = Vec::with_capacity(specs.len());
                for s in specs {
                    let kind = match s.kind.as_deref() {
                        None => InlayKind::Custom,
                        Some(k) => InlayKind::parse(k)?,
                    };
                    let text = ed.plugin_styled(&s.text, s.scope.as_deref()).ok()?;
                    items.push((s.offset, kind, text));
                }
                ed.set_inlays(doc, owner, items).ok().map(|ids| ids.len())
            });
            match res {
                Some(Some(n)) => {
                    display_changed(&mut caller);
                    i32::try_from(n).unwrap_or(i32::MAX)
                }
                _ => -1,
            }
        },
    )?;

    for (name, kind) in [
        ("inlay_clear_owner", DisplayKind::Inlays),
        ("fold_clear_owner", DisplayKind::Folds),
        ("block_clear_owner", DisplayKind::Blocks),
    ] {
        linker.func_wrap(
            "flash",
            name,
            move |mut caller: Caller<'_, PluginStoreData>| -> i32 {
                let owner = caller.data().owner;
                let n = caller
                    .data()
                    .editor_cell
                    .with_editor(|ed| ed.clear_display(None, owner, kind));
                match n {
                    Some(n) => {
                        display_changed(&mut caller);
                        i32::try_from(n).unwrap_or(i32::MAX)
                    }
                    None => -1,
                }
            },
        )?;
    }

    linker.func_wrap(
        "flash",
        "fold_add",
        |mut caller: Caller<'_, PluginStoreData>,
         start: i64,
         end: i64,
         collapsed: i32,
         ph_ptr: i32,
         ph_len: i32|
         -> i64 {
            let placeholder = if ph_len > 0 {
                match read_str(&caller, ph_ptr, ph_len) {
                    Some(p) => Some(p),
                    None => return -1,
                }
            } else {
                None
            };
            let (Ok(start), Ok(end)) = (usize::try_from(start), usize::try_from(end)) else {
                return -1;
            };
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                let doc = focused_doc(ed)?;
                let placeholder = match placeholder {
                    Some(p) => Some(ed.plugin_styled(&p, None).ok()?),
                    None => None,
                };
                ed.add_fold(doc, owner, start..end, placeholder, collapsed != 0)
                    .ok()
            });
            match res {
                Some(Some(id)) => {
                    display_changed(&mut caller);
                    i64::try_from(id.0).unwrap_or(-1)
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "fold_remove",
        |mut caller: Caller<'_, PluginStoreData>, id: i64| -> i32 {
            let Ok(id) = u64::try_from(id) else {
                return -1;
            };
            let owner = caller.data().owner;
            let removed = caller.data().editor_cell.with_editor(|ed| {
                let doc = focused_doc(ed)?;
                Some(ed.remove_fold_of(doc, owner, FoldId(id)))
            });
            if removed == Some(Some(true)) {
                display_changed(&mut caller);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "fold_toggle_at",
        |mut caller: Caller<'_, PluginStoreData>, offset: i64| -> i32 {
            let Ok(offset) = usize::try_from(offset) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let doc = focused_doc(ed)?;
                ed.toggle_fold_at(doc, offset)
            });
            match res {
                Some(Some(collapsed)) => {
                    display_changed(&mut caller);
                    i32::from(collapsed)
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "block_add",
        |mut caller: Caller<'_, PluginStoreData>,
         offset: i64,
         above: i32,
         rows_ptr: i32,
         rows_len: i32|
         -> i64 {
            let Some(raw) = read_str(&caller, rows_ptr, rows_len) else {
                return -1;
            };
            let Ok(rows): Result<Vec<WasmBlockRow>, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            let Ok(offset) = usize::try_from(offset) else {
                return -1;
            };
            let placement = if above != 0 {
                BlockPlacement::Above
            } else {
                BlockPlacement::Below
            };
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                let doc = focused_doc(ed)?;
                let mut lines = Vec::with_capacity(rows.len());
                for row in rows {
                    let pieces = match row {
                        WasmBlockRow::Plain(text) => vec![ed.plugin_styled(&text, None).ok()?],
                        WasmBlockRow::Styled(pieces) => pieces
                            .iter()
                            .map(|p| ed.plugin_styled(&p.text, p.scope.as_deref()).ok())
                            .collect::<Option<Vec<_>>>()?,
                    };
                    lines.push(pieces);
                }
                ed.add_block(doc, owner, offset, placement, lines).ok()
            });
            match res {
                Some(Some(id)) => {
                    display_changed(&mut caller);
                    i64::try_from(id.0).unwrap_or(-1)
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "block_remove",
        |mut caller: Caller<'_, PluginStoreData>, id: i64| -> i32 {
            let Ok(id) = u64::try_from(id) else {
                return -1;
            };
            let owner = caller.data().owner;
            let removed = caller.data().editor_cell.with_editor(|ed| {
                let doc = focused_doc(ed)?;
                Some(ed.remove_block_of(doc, owner, BlockId(id)))
            });
            if removed == Some(Some(true)) {
                display_changed(&mut caller);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_buffer_language",
        |mut caller: Caller<'_, PluginStoreData>, lang_ptr: i32, lang_len: i32| -> i32 {
            let Some(lang) = read_str(&caller, lang_ptr, lang_len) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                let opt = if lang.is_empty() {
                    None
                } else {
                    Some(lang.as_str())
                };
                ed.set_language(doc, opt).ok()
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.requests = true;
                    caller.data_mut().effects.markers = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_working_dir",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let dir = caller.data().editor_cell.with_editor(|ed| {
                ed.working_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .or_else(|| {
                        std::env::current_dir()
                            .ok()
                            .map(|p| p.to_string_lossy().into_owned())
                    })
            });
            match dir {
                Some(Some(s)) => write_out(&mut caller, out_ptr, out_cap, s.as_bytes()),
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_line_count",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let doc = ed.view(view)?.doc();
                    Some(ed.document(doc)?.text().line_count() as i32)
                })
                .flatten()
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_global_var",
        |mut caller: Caller<'_, PluginStoreData>,
         key_ptr: i32,
         key_len: i32,
         val_ptr: i32,
         val_len: i32|
         -> i32 {
            let (Some(key), Some(val)) = (
                read_str(&caller, key_ptr, key_len),
                read_str(&caller, val_ptr, val_len),
            ) else {
                return -1;
            };
            let ok = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_global_var(&key, &val).is_ok())
                .unwrap_or(false);
            if ok {
                caller.data_mut().effects.message = true;
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "get_global_var",
        |mut caller: Caller<'_, PluginStoreData>,
         key_ptr: i32,
         key_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            let Some(key) = read_str(&caller, key_ptr, key_len) else {
                return -1;
            };
            let val = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.get_global_var(&key).map(str::to_owned));
            match val {
                Some(Some(s)) => write_out(&mut caller, out_ptr, out_cap, s.as_bytes()),
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "doc_text",
        |mut caller: Caller<'_, PluginStoreData>, doc_id: i64, out_ptr: i32, out_cap: i32| -> i32 {
            let doc = DocumentId::from(KeyData::from_ffi(doc_id as u64));
            let text = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.document(doc).map(|d| d.text().to_string()));
            match text {
                Some(Some(s)) => write_out(&mut caller, out_ptr, out_cap, s.as_bytes()),
                _ => -1,
            }
        },
    )?;

    // `claim_saves(doc)`: every save of `doc` (0: the focused buffer's)
    // writes what the plugin's `flash_on_save(doc)` returns.
    linker.func_wrap(
        "flash",
        "claim_saves",
        |caller: Caller<'_, PluginStoreData>, doc_id: i64| -> i64 {
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let doc = match doc_id {
                        0 => ed.focus().and_then(|v| ed.view(v)).map(|v| v.doc())?,
                        id => DocumentId::from(KeyData::from_ffi(id as u64)),
                    };
                    ed.claim_saves(doc, owner, move |ed, doc| {
                        invoke_save(&plugin_weak, &host_weak, ed, doc)
                    })
                    .ok()?;
                    Some(doc.data().as_ffi() as i64)
                })
                .flatten()
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "release_saves",
        |caller: Caller<'_, PluginStoreData>, doc_id: i64| -> i32 {
            let owner = caller.data().owner;
            let doc = DocumentId::from(KeyData::from_ffi(doc_id as u64));
            caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.release_saves(doc, owner))
                .map_or(-1, |()| 0)
        },
    )?;

    // ADR-019: typed services across runtimes.
    services::register(linker)?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct WasmRunProcessSpec {
    cmd: Vec<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    stdin: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
struct WasmRunOutput {
    code: Option<i32>,
    signal: Option<i32>,
    stdout: String,
    stderr: String,
    timed_out: bool,
    truncated: bool,
    ms: u64,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct WasmFsEntry {
    name: String,
    path: String,
    kind: String,
    size: u64,
}

#[derive(Debug, Serialize)]
struct WasmFsOutput {
    kind: String,
    text: Option<String>,
    entries: Vec<WasmFsEntry>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WasmTerminalSpec {
    title: String,
    cmd: Vec<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    env: Vec<(String, String)>,
    #[serde(default)]
    show_at: String,
    #[serde(default)]
    enter: bool,
}

/// One document's proposal (`propose`, `propose_batch`; ADR-016).
#[derive(Debug, Deserialize)]
struct WasmProposal {
    /// `0` (or absent): the focused buffer.
    #[serde(default)]
    doc: i64,
    revision: u64,
    /// `[start, end, text]`, sorted, not overlapping.
    edits: Vec<(usize, usize, String)>,
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WasmBatch {
    #[serde(default)]
    mode: Option<String>,
    docs: Vec<WasmProposal>,
}

/// One inlay of `inlay_set` (ADR-015).
#[derive(Debug, Deserialize)]
struct WasmInlay {
    offset: usize,
    text: String,
    /// `type`, `parameter`, `blame` or `custom` (the default).
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    scope: Option<String>,
}

/// One row of `block_add`: a string, or styled pieces.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum WasmBlockRow {
    Plain(String),
    Styled(Vec<WasmPiece>),
}

#[derive(Debug, Deserialize)]
struct WasmPiece {
    text: String,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WasmLineDecor {
    line: usize,
    #[serde(default)]
    sign: Option<(String, String)>,
    #[serde(default)]
    line_scope: Option<String>,
    #[serde(default)]
    text: Option<(String, String)>,
}

#[cfg(test)]
mod panel_spec_tests {
    use super::WasmPanelSpec;

    fn focus(json_focus: &str) -> Option<Option<usize>> {
        let json = format!(r#"{{"kind":"bottom","panes":[]{json_focus}}}"#);
        serde_json::from_str::<WasmPanelSpec>(&json).unwrap().focus
    }

    #[test]
    fn panel_focus_tells_null_from_absent() {
        assert_eq!(focus(""), None, "absent: the first pane, as in ABI v1");
        assert_eq!(focus(r#","focus":null"#), Some(None), "null: keep focus");
        assert_eq!(focus(r#","focus":1"#), Some(Some(1)));
    }
}

#[cfg(test)]
mod bind_batch_tests {
    use super::{PendingBinds, apply_binds, batch_layer};
    use flash_core::{Editor, parse_sequence};

    fn rows(r: &[(&str, &str)]) -> Vec<(String, String)> {
        r.iter().map(|&(k, c)| (k.to_owned(), c.to_owned())).collect()
    }

    #[test]
    fn unbind_takes_the_keys_out_of_the_batch() {
        let batch = rows(&[("h", "move-left"), ("l", "move-right"), ("h", "")]);
        assert_eq!(batch_layer(&batch), [("l", "move-right")]);
    }

    #[test]
    fn a_later_row_replaces_an_earlier_one_for_the_same_keys() {
        let batch = rows(&[("h", "move-left"), ("h", "move-right")]);
        assert_eq!(batch_layer(&batch), [("h", "move-right")]);
    }

    #[test]
    fn a_batch_with_an_unbind_is_applied_not_refused() {
        let mut ed = Editor::new_minimal(80, 24);
        let owner = ed.new_owner("wasm:test").unwrap();
        let normal = ed.modes().id("normal").unwrap();
        let keys = |k| parse_sequence(k).unwrap();

        let mut pending = PendingBinds::new();
        pending.insert("normal".into(), rows(&[("F5", "move-left"), ("F6", "move-right")]));
        assert!(apply_binds(&mut ed, owner, pending).is_empty());
        assert!(ed.keymap().lookup(normal, &keys("F6")).is_some());

        let mut pending = PendingBinds::new();
        pending.insert("normal".into(), rows(&[("F5", "move-left"), ("F6", "")]));
        assert!(apply_binds(&mut ed, owner, pending).is_empty());
        assert!(ed.keymap().lookup(normal, &keys("F5")).is_some());
        assert!(ed.keymap().lookup(normal, &keys("F6")).is_none());
    }

    #[test]
    fn refused_layers_and_unknown_modes_are_reported() {
        let mut ed = Editor::new_minimal(80, 24);
        let owner = ed.new_owner("wasm:test").unwrap();
        let mut pending = PendingBinds::new();
        pending.insert("normal".into(), rows(&[("F5", "no-such-command")]));
        pending.insert("no-such-mode".into(), rows(&[("F5", "move-left")]));
        let errors = apply_binds(&mut ed, owner, pending);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("(normal)") && e.contains("no-such-command")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("(no-such-mode)")), "{errors:?}");
    }
}

#[cfg(test)]
mod option_text_tests {
    use super::option_text;
    use flash_core::{Editor, Scope};

    #[test]
    fn options_read_as_set_option_writes_them() {
        let mut ed = Editor::new_minimal(80, 24);
        for (name, value) in [("soft-wrap", "true"), ("tab-width", "3"), ("cmdline-border", "heavy")] {
            ed.set_option_text(Scope::Global, name, value).unwrap();
            assert_eq!(option_text(&ed, name).as_deref(), Some(value), "{name}");
        }
        assert_eq!(option_text(&ed, "no-such-option"), None);
    }
}

#[cfg(test)]
mod terminal_owner_tests {
    use super::owns_terminal;
    use flash_core::Editor;

    /// `terminal_send` reaches only the plugin's own terminals: never
    /// another plugin's, nor the user's shell.
    #[test]
    fn a_plugin_types_only_into_its_own_terminals() {
        let mut ed = Editor::new_minimal(80, 24);
        let mine = ed.new_owner("wasm:mine").unwrap();
        let theirs = ed.new_owner("wasm:theirs").unwrap();
        let term = ed.open_terminal(mine, "t", (80, 24), true).unwrap();
        let other = ed.open_terminal(theirs, "u", (80, 24), true).unwrap();
        assert!(owns_terminal(&ed, mine, term));
        assert!(!owns_terminal(&ed, mine, other));
        assert!(!owns_terminal(&ed, theirs, term));
        // A scratch of its own that is not a terminal is not one either.
        let scratch = ed
            .open_scratch(
                mine,
                flash_core::ScratchSpec {
                    name: "s".into(),
                    text: flash_core::Text::from(""),
                    language: None,
                    read_only: true,
                    listed: false,
                },
            )
            .unwrap();
        assert!(!owns_terminal(&ed, mine, scratch));
    }
}

#[cfg(test)]
mod event_kind_tests {
    use super::{EventKinds, parse_event_kind};

    /// `view-focus` is the focused view changing, as for Luau; `focus`
    /// stays the terminal's.
    #[test]
    fn view_focus_is_its_own_event_kind() {
        assert_eq!(parse_event_kind("view-focus"), Some(EventKinds::VIEW_FOCUS));
        assert_eq!(parse_event_kind("focus"), Some(EventKinds::FOCUS));
        assert_eq!(parse_event_kind("view_focus"), None);
    }
}

/// ABI v2.1 (ADR-015): inlays, folds and blocks from a module, gone when
/// it unloads.
#[cfg(test)]
mod display_abi_tests {
    use super::{WasmHost, WasmLimits};
    use flash_core::{Editor, Text};

    const MODULE: &str = r#"
    (module
      (import "flash" "inlay_set" (func $inlay_set (param i32 i32) (result i32)))
      (import "flash" "fold_add" (func $fold_add (param i64 i64 i32 i32 i32) (result i64)))
      (import "flash" "fold_toggle_at" (func $fold_toggle_at (param i64) (result i32)))
      (import "flash" "fold_remove" (func $fold_remove (param i64) (result i32)))
      (import "flash" "block_add" (func $block_add (param i64 i32 i32 i32) (result i64)))
      (import "flash" "block_clear_owner" (func $block_clear_owner (result i32)))
      (memory (export "memory") 1)
      (global $result (export "result") (mut i32) (i32.const 0))
      (data (i32.const 0) "[{\"offset\":1,\"text\":\": T\",\"kind\":\"type\"}]")
      (data (i32.const 100) "...")
      (data (i32.const 200) "[\"plain\",[{\"text\":\"styled\",\"scope\":\"ui.selection\"}]]")
      (func (export "flash_alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "flash_dealloc") (param i32 i32))
      (func (export "flash_init") (result i32)
        (local $fold i64)
        ;; One inlay; a collapsed fold over lines 1..=2; a block.
        (if (i32.ne (call $inlay_set (i32.const 0) (i32.const 41)) (i32.const 1))
          (then (return (i32.const 1))))
        (local.set $fold (call $fold_add (i64.const 2) (i64.const 7) (i32.const 1) (i32.const 100) (i32.const 3)))
        (if (i64.lt_s (local.get $fold) (i64.const 0)) (then (return (i32.const 2))))
        (if (i64.lt_s (call $block_add (i64.const 0) (i32.const 0) (i32.const 200) (i32.const 52)) (i64.const 0))
          (then (return (i32.const 3))))
        ;; Toggled open (0), then closed (1); a removed id fails.
        (if (i32.ne (call $fold_toggle_at (i64.const 3)) (i32.const 0)) (then (return (i32.const 4))))
        (if (i32.ne (call $fold_toggle_at (i64.const 3)) (i32.const 1)) (then (return (i32.const 5))))
        (if (i32.ne (call $fold_remove (i64.const 999)) (i32.const -1)) (then (return (i32.const 6))))
        (i32.const 0))
    )"#;

    #[test]
    fn a_module_adds_inlays_folds_and_blocks_its_unload_removes() {
        let mut ed = Editor::new(40, 10);
        let doc = ed.open(Text::from("a\nb\nc\nd\n"), None);
        ed.open_view(doc).unwrap();
        let plugins = WasmHost::new(WasmLimits::default());
        let bytes = wat::parse_str(MODULE).unwrap();
        plugins
            .load_bytes(&mut ed, "display", &bytes, None)
            .unwrap();
        let d = ed.document(doc).unwrap().display();
        assert_eq!(d.inlays().len(), 1);
        assert_eq!(d.inlays()[0].text.text, ": T");
        assert_eq!(d.folds()[0].placeholder.text, "...");
        assert!(d.folds()[0].collapsed);
        assert_eq!(d.lines().hidden(), &[(2, 3)]);
        assert_eq!(d.blocks()[0].lines.len(), 2);
        plugins.unload(&mut ed, "display").unwrap();
        assert!(ed.document(doc).unwrap().display().is_empty());
    }
}

/// ABI v2.1 (ADR-018): a multibuffer from a module.
#[cfg(test)]
mod multibuffer_abi_tests {
    use super::{WasmHost, WasmLimits};
    use flash_core::{Editor, Text};

    const MODULE: &str = r##"
    (module
      (import "flash" "multibuffer_create" (func $create (param i32 i32) (result i64)))
      (import "flash" "multibuffer_push" (func $push (param i64 i64 i64 i64 i64) (result i64)))
      (import "flash" "multibuffer_show" (func $show (param i64) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) "[m]")
      (global $mb (mut i64) (i64.const 0))
      (func (export "flash_alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "flash_dealloc") (param i32 i32))
      (func (export "flash_init") (result i32)
        (global.set $mb (call $create (i32.const 0) (i32.const 3)))
        (if (i64.lt_s (global.get $mb) (i64.const 0)) (then (return (i32.const 1))))
        ;; Line 2 of the focused buffer.
        (if (i64.lt_s (call $push (global.get $mb) (i64.const 0) (i64.const 2) (i64.const 2) (i64.const 0)) (i64.const 1)) (then (return (i32.const 2))))
        ;; A line past the end is refused.
        (if (i64.ne (call $push (global.get $mb) (i64.const 0) (i64.const 9) (i64.const 9) (i64.const 0)) (i64.const -1)) (then (return (i32.const 3))))
        (if (i32.ne (call $show (global.get $mb)) (i32.const 0)) (then (return (i32.const 4))))
        (i32.const 0))
    )"##;

    #[test]
    fn a_module_builds_and_shows_a_multibuffer() {
        let mut ed = Editor::new(40, 10);
        let doc = ed.open(Text::from("a\nb\nc\n"), None);
        ed.open_view(doc).unwrap();
        let plugins = WasmHost::new(WasmLimits::default());
        let bytes = wat::parse_str(MODULE).unwrap();
        plugins
            .load_bytes(&mut ed, "excerpts", &bytes, None)
            .unwrap();
        let v = ed.focus().unwrap();
        let shown = ed.view(v).unwrap().doc();
        assert!(ed.multibuffer_of(shown).is_some());
        assert_eq!(ed.document(shown).unwrap().text().to_string(), "c\n");
    }
}

/// ABI v2.1 (ADR-016): proposals from a module.
#[cfg(test)]
mod propose_abi_tests {
    use super::{WasmHost, WasmLimits};
    use flash_core::{Editor, Text};

    const MODULE: &str = r##"
    (module
      (import "flash" "buffer_revision" (func $rev (result i64)))
      (import "flash" "propose" (func $propose (param i32 i32) (result i64)))
      (import "flash" "propose_batch" (func $batch (param i32 i32) (result i64)))
      (memory (export "memory") 1)
      (data (i32.const 0) "{\"revision\":0,\"edits\":[[0,0,\"x\"]]}")
      (data (i32.const 100) "{\"revision\":0,\"edits\":[[3,3,\"y\"]],\"mode\":\"map\"}")
      (data (i32.const 200) "{\"docs\":[{\"revision\":2,\"edits\":[[0,0,\"#\"]]}]}")
      (func (export "flash_alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "flash_dealloc") (param i32 i32))
      (func (export "flash_init") (result i32)
        (if (i64.ne (call $rev) (i64.const 0)) (then (return (i32.const 1))))
        ;; At revision 0: commits (revision 1); again, strict: stale (-2).
        (if (i64.ne (call $propose (i32.const 0) (i32.const 34)) (i64.const 1)) (then (return (i32.const 2))))
        (if (i64.ne (call $propose (i32.const 0) (i32.const 34)) (i64.const -2)) (then (return (i32.const 3))))
        ;; Mapped over the insertion before it: commits (revision 2).
        (if (i64.ne (call $propose (i32.const 100) (i32.const 47)) (i64.const 2)) (then (return (i32.const 4))))
        ;; A batch of one: group 1.
        (if (i64.ne (call $batch (i32.const 200) (i32.const 45)) (i64.const 1)) (then (return (i32.const 5))))
        (i32.const 0))
    )"##;

    #[test]
    fn a_module_proposes_strict_mapped_and_batched() {
        let mut ed = Editor::new(40, 10);
        let doc = ed.open(Text::from("abc"), None);
        ed.open_view(doc).unwrap();
        let plugins = WasmHost::new(WasmLimits::default());
        let bytes = wat::parse_str(MODULE).unwrap();
        plugins
            .load_bytes(&mut ed, "propose", &bytes, None)
            .unwrap();
        assert_eq!(ed.document(doc).unwrap().text().to_string(), "#xabcy");
    }
}

/// ADR-019: files and programs pass the core's capability gate before
/// any frontend sees them.
#[cfg(test)]
mod io_gate_tests {
    use super::{WasmHost, WasmLimits};
    use flash_core::fsjob::FsResult;
    use flash_core::grant::PluginPlaces;
    use flash_core::{Editor, IoAnswer, Request};
    use std::path::PathBuf;

    const MODULE: &str = r##"
    (module
      (import "flash" "fs_read" (func $read (param i32 i32) (result i32)))
      (import "flash" "run_process" (func $run (param i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) "/etc/passwd")
      (data (i32.const 100) "{\"cmd\":[\"sh\",\"-c\",\"true\"]}")
      (data (i32.const 200) "{\"cmd\":[\"true\"]}")
      (func (export "flash_alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "flash_dealloc") (param i32 i32))
      (func (export "flash_init") (result i32)
        (drop (call $read (i32.const 0) (i32.const 11)))
        (drop (call $run (i32.const 100) (i32.const 26)))
        (drop (call $run (i32.const 200) (i32.const 16)))
        (i32.const 0))
    )"##;

    #[test]
    fn an_ungranted_file_or_program_is_refused_in_the_core() {
        let mut ed = Editor::new(40, 10);
        ed.set_plugin_places(PluginPlaces {
            home: PathBuf::from("/nonexistent/home"),
            start: PathBuf::from("/nonexistent/home"),
            data: PathBuf::from("/nonexistent/data"),
        });
        ed.load_config(
            "test",
            Some("[plugins.\"wasm:g\"]\npath = \"/cfg/g.wasm\"\nallow = [\"run:true\"]\n"),
        );
        let plugins = WasmHost::new(WasmLimits::default());
        let bytes = wat::parse_str(MODULE).unwrap();
        plugins
            .load_bytes(&mut ed, "g", &bytes, Some(PathBuf::from("/cfg/g.wasm")))
            .unwrap();
        // Only the granted program reaches the frontend.
        let asked: Vec<u64> = ed
            .take_requests()
            .into_iter()
            .filter_map(|r| match r {
                Request::PluginIo { ticket, .. } => Some(ticket),
                _ => None,
            })
            .collect();
        assert_eq!(asked.len(), 1, "{asked:?}");
        // The other two are answered with the refusal, as a frontend would.
        let answers = ed.take_plugin_answers_where(|_| true);
        assert_eq!(answers.len(), 2);
        let mut said = Vec::new();
        for (_, ticket, answer) in answers {
            assert!(!asked.contains(&ticket));
            match answer {
                IoAnswer::Fs(FsResult::Err(e)) => said.push(e),
                IoAnswer::Run(Err(e)) => said.push(e),
                other => panic!("not a refusal: {other:?}"),
            }
        }
        assert!(said[0].contains("may not read /etc/passwd"), "{said:?}");
        assert!(said[1].contains("may not run sh"), "{said:?}");
    }
}
