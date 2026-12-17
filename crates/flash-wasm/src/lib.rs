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

use flash_core::fsjob::{FsResult, encode_path};
use flash_core::marker::{MarkerId, Namespace};
use flash_core::{DocumentId, Editor, Effects, IoAnswer, Owner, PanelId};
use wasmi::{CompilationMode, Config, Engine, Linker, Memory, Module, Store, TypedFunc};

use crate::guest::{free_guest, write_guest};
use crate::host::input::{PendingBinds, apply_binds_reporting};
use crate::host::system::{WasmFsEntry, WasmFsOutput, WasmRunOutput};

mod calls;
mod guest;
mod host;
mod modal;

/// The Flash WASM ABI version served by this runtime.
pub const WASM_ABI_VERSION: u32 = 2;

/// Default fuel budget for plugin initialization and commands (~125M Wasm
/// operators). wasmi 2 charges each Wasm operator (local and constant
/// moves included) where wasmi 0.40 charged its fused register
/// instructions: the same work costs about 2.5x the fuel, so the budgets
/// are 2.5x wasmi 0.40's (50M and 2M), the same headroom and time.
pub const DEFAULT_COMMAND_FUEL: u64 = 125_000_000;

/// What each byte of the focused document adds to a command's budget: one
/// over the whole text (`:%s`, sorting its lines) must finish on a large
/// file too.
const FUEL_PER_BYTE: u64 = 500;

/// The most the text and the selections add (over a second).
const MAX_MORE_FUEL: u64 = 4_000_000_000;

/// Default fuel budget for per-frame UI render callbacks (~5M Wasm
/// operators).
pub const DEFAULT_RENDER_FUEL: u64 = 5_000_000;

/// What each selection of the focused pane adds: a command acts at each.
const FUEL_PER_RANGE: u64 = 200_000;

/// The budget of a command run in `editor` now.
fn command_budget(limits: WasmLimits, editor: &Editor) -> u64 {
    let Some(view) = editor.focus() else {
        return limits.command_fuel;
    };
    let bytes = editor
        .view_document(view)
        .map_or(0, |(_, doc)| doc.text().byte_len() as u64);
    let ranges = editor
        .selection(view)
        .map_or(0, |s| s.ranges().len() as u64);
    let more = bytes
        .saturating_mul(FUEL_PER_BYTE)
        .saturating_add(ranges.saturating_mul(FUEL_PER_RANGE))
        .min(MAX_MORE_FUEL);
    limits.command_fuel.saturating_add(more)
}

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
    /// The running command's count.
    count: Option<std::num::NonZeroUsize>,
    /// The register selected for it.
    register: Option<char>,
    /// Commands to run once the current callback returns.
    deferred: Vec<modal::Deferred>,
    marks: Vec<modal::Mark>,
    /// The ranges `track_ranges` follows.
    tracked: Vec<(DocumentId, MarkerId)>,
}

struct WasmPlugin {
    name: String,
    owner: Owner,
    source: Option<PathBuf>,
    code: CompiledPlugin,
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
    on_command_line: Option<TypedFunc<(i32, i32), i32>>,
    search_pattern: Option<TypedFunc<(i32, i32), i64>>,
}

struct HostInner {
    engine: Engine,
    limits: WasmLimits,
    editor_cell: Rc<EditorCell>,
    plugins: Vec<Rc<RefCell<WasmPlugin>>>,
}

/// A plugin's code, translated; a clone shares it.
#[derive(Clone)]
pub struct CompiledPlugin {
    name: String,
    module: Module,
    bytes_len: usize,
}

impl CompiledPlugin {
    pub fn name(&self) -> &str {
        &self.name
    }

    fn new(engine: &Engine, name: &str, bytes: &[u8]) -> Result<CompiledPlugin, WasmError> {
        let module =
            Module::new(engine, bytes).map_err(|e| WasmError::Compile(format!("{name}: {e}")))?;
        Ok(CompiledPlugin {
            name: name.to_owned(),
            module,
            bytes_len: bytes.len(),
        })
    }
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
                    bytes: p.code.bytes_len,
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
            let owners: HashSet<Owner> = inner.plugins.iter().map(|p| p.borrow().owner).collect();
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

    /// Compiles each of `sources` (a plugin's name and bytes) for
    /// [`load_compiled`](Self::load_compiled), on a thread each:
    /// translation is most of the time plugins take to load.
    pub fn compile_all(&self, sources: &[(&str, &[u8])]) -> Vec<Result<CompiledPlugin, WasmError>> {
        let engine = &self.inner.borrow().engine;
        let compile = |&(name, bytes): &(&str, &[u8])| CompiledPlugin::new(engine, name, bytes);
        std::thread::scope(|threads| {
            let running: Vec<_> = sources
                .iter()
                .map(|source| {
                    let run = move || compile(source);
                    std::thread::Builder::new().spawn_scoped(threads, run)
                })
                .collect();
            running
                .into_iter()
                .zip(sources)
                .map(|(thread, source)| match thread {
                    Ok(thread) => thread.join().unwrap_or_else(|_| {
                        Err(WasmError::Compile(format!(
                            "{}: the compiler failed",
                            source.0
                        )))
                    }),
                    // No thread to be had: here.
                    Err(_) => compile(source),
                })
                .collect()
        })
    }

    /// Translates a plugin's code, running none of it.
    pub fn compile(&self, name: &str, wasm_bytes: &[u8]) -> Result<CompiledPlugin, WasmError> {
        CompiledPlugin::new(&self.inner.borrow().engine, name, wasm_bytes)
    }

    /// The code of the loaded plugin `name` and the file it came from, to
    /// load it again as it was.
    pub fn running(&self, name: &str) -> Option<(CompiledPlugin, Option<PathBuf>)> {
        let inner = self.inner.borrow();
        let plugin = inner.plugins.iter().find(|p| p.borrow().name == name)?;
        let plugin = plugin.borrow();
        Some((plugin.code.clone(), plugin.source.clone()))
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
        self.load_compiled(editor, self.compile(name, wasm_bytes)?, source)
    }

    /// [`load_bytes`](Self::load_bytes) for a plugin compiled already.
    pub fn load_compiled(
        &self,
        editor: &mut Editor,
        plugin: CompiledPlugin,
        source: Option<PathBuf>,
    ) -> Result<Effects, WasmError> {
        let name = plugin.name.as_str();
        if self.is_loaded(name) {
            return Err(WasmError::AlreadyLoaded(name.to_owned()));
        }
        let (engine, limits, editor_cell) = {
            let inner = self.inner.borrow();
            (
                inner.engine.clone(),
                inner.limits,
                Rc::clone(&inner.editor_cell),
            )
        };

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
                count: None,
                register: None,
                deferred: Vec::new(),
                marks: Vec::new(),
                tracked: Vec::new(),
            },
        );
        store
            .set_fuel(limits.command_fuel)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;

        let mut linker = Linker::<PluginStoreData>::new(&engine);
        host::register(&mut linker).map_err(|e| WasmError::Instantiate(e.to_string()))?;

        let instance = linker
            .instantiate_and_start(&mut store, &plugin.module)
            .map_err(|e| {
                editor.remove_owner(owner);
                WasmError::Instantiate(format!("{name}: {e}"))
            })?;

        let memory = instance.get_memory(&store, "memory").ok_or_else(|| {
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
        let on_command_line = instance
            .get_typed_func::<(i32, i32), i32>(&store, "flash_on_command_line")
            .ok();
        let search_pattern = instance
            .get_typed_func::<(i32, i32), i64>(&store, "flash_search_pattern")
            .ok();

        let running = Rc::new(RefCell::new(WasmPlugin {
            name: name.to_owned(),
            owner,
            source,
            code: plugin.clone(),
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
            on_command_line,
            search_pattern,
        }));

        running.borrow_mut().store.data_mut().self_weak = Rc::downgrade(&running);
        self.inner.borrow_mut().plugins.push(Rc::clone(&running));

        let init_res = {
            let _guard = match editor_cell.enter(editor) {
                Ok(guard) => guard,
                Err(e) => {
                    self.unload_internal(editor, owner);
                    return Err(e);
                }
            };
            let mut p = running.borrow_mut();
            let _ = p.store.set_fuel(limits.command_fuel);
            init_fn.call(&mut p.store, ())
        };

        // Flush any accumulated keybindings & collect effects.
        let (pending_binds, fx) = {
            let mut p = running.borrow_mut();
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
    deferred: Vec<modal::Deferred>,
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
        deferred: std::mem::take(&mut data.deferred),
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
        fx = fx.or(apply_binds_reporting(
            editor,
            done.owner,
            &done.name,
            done.pending,
        ));
    }
    if let Some(e) = done.error {
        fx = fx.or(editor.notify(format!("wasm:{}: {e}", done.name)));
    }
    fx.or(modal::run_deferred(editor, done.deferred))
}
