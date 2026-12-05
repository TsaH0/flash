//! Dragon WebAssembly plugin runtime (`dragon-wasm`).
//!
//! `dragon-core` never links a plugin VM. [`WasmHost`] owns a single shared
//! `wasmi::Engine` with fuel metering enabled, and one persistent
//! `wasmi::Store`/`Instance` per loaded `.wasm` plugin on the main thread.
//!
//! Each call into a WASM plugin (`dragon_init`, `dragon_on_command`,
//! `dragon_on_event`, `dragon_render_statusline`, `dragon_render_cmdline`)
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

use dragon_core::marker::{MarkerSpec, Namespace};
use dragon_core::{
    ChangeSetBuilder, CmdlineAppearance, Context, CursorShape, DockSide, DocumentId, Editor,
    Effects, EventKinds, IoAnswer, LocalTarget, ModeFlags, Owner, PaneSpec, PanelId, PanelKind,
    PanelSpec, Place, Range, Scope, ScratchSpec, Selection, Size, StatuslineContext,
    StatuslineLayout, Text, ToastLevel, Transaction, ViewId,
};
use serde::Deserialize;
use slotmap::{Key, KeyData};
use wasmi::{Caller, Config, Engine, Linker, Memory, Module, Store, TypedFunc};

/// The Dragon WASM ABI version served by this runtime.
pub const WASM_ABI_VERSION: u32 = 2;

/// Default fuel budget for plugin initialization and commands (~50M instructions).
pub const DEFAULT_COMMAND_FUEL: u64 = 50_000_000;

/// Default fuel budget for per-frame UI render callbacks (~2M instructions).
pub const DEFAULT_RENDER_FUEL: u64 = 2_000_000;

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
    /// Keybindings accumulated per mode during `dragon_init` (flushed at end of init).
    pending_binds: HashMap<String, Vec<(String, String)>>,
    /// Accumulated effects during the current host call.
    effects: Effects,
    /// Open panels indexed by opaque guest handle.
    panels: HashMap<u64, PanelId>,
    next_panel: u64,
    /// Monotonic ticket counter for async interactive callbacks (pick/input/confirm).
    next_ticket: u64,
    /// Registered marker/overlay namespaces by name.
    namespaces: HashMap<String, Namespace>,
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
                match answer {
                    IoAnswer::Pick(chosen) => {
                        if let Some(cb) = p.on_pick {
                            let idx = chosen.map(|i| i as i32).unwrap_or(-1);
                            let _ = cb.call(&mut p.store, (ticket as i32, idx));
                        }
                    }
                    IoAnswer::Input(opt_text) => {
                        if let Some(cb) = p.on_input {
                            match opt_text {
                                Some(s) => {
                                    if let Ok((ptr, len)) = write_guest(&mut p, s.as_bytes()) {
                                        let _ = cb.call(&mut p.store, (ticket as i32, 1, ptr, len));
                                        free_guest(&mut p, ptr, len);
                                    }
                                }
                                None => {
                                    let _ = cb.call(&mut p.store, (ticket as i32, 0, 0, 0));
                                }
                            }
                        }
                    }
                    IoAnswer::Confirm(yes) => {
                        if let Some(cb) = p.on_confirm {
                            let val = if yes { 1 } else { 0 };
                            let _ = cb.call(&mut p.store, (ticket as i32, val));
                        }
                    }
                    _ => {}
                }
                std::mem::take(&mut p.store.data_mut().effects)
            };
            total_fx = total_fx.or(fx);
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
                if let Some(cb) = p.on_timer {
                    let _ = cb.call(&mut p.store, timer_id as i64);
                }
                std::mem::take(&mut p.store.data_mut().effects)
            };
            total_fx = total_fx.or(fx);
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

        let owner = editor
            .new_owner(&format!("wasm:{name}"))
            .map_err(|e| WasmError::Owner(e.to_string()))?;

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
            },
        );
        store
            .set_fuel(limits.command_fuel)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;

        let mut linker = Linker::<PluginStoreData>::new(&engine);
        register_host_functions(&mut linker)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;

        let instance = linker
            .instantiate(&mut store, &module)
            .and_then(|pre| pre.start(&mut store))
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
            .get_typed_func::<i32, i32>(&store, "dragon_alloc")
            .map_err(|e| {
                editor.remove_owner(owner);
                WasmError::Instantiate(format!("{name}: missing `dragon_alloc`: {e}"))
            })?;
        let dealloc = instance
            .get_typed_func::<(i32, i32), ()>(&store, "dragon_dealloc")
            .ok();
        let init_fn = instance
            .get_typed_func::<(), i32>(&store, "dragon_init")
            .map_err(|e| {
                editor.remove_owner(owner);
                WasmError::Instantiate(format!("{name}: missing `dragon_init`: {e}"))
            })?;
        let on_command = instance
            .get_typed_func::<(u32, i32, i32), i32>(&store, "dragon_on_command")
            .ok();
        let on_event = instance
            .get_typed_func::<(u32, i32, i32), i32>(&store, "dragon_on_event")
            .ok();
        let render_statusline = instance
            .get_typed_func::<(i32, i32), i64>(&store, "dragon_render_statusline")
            .ok();
        let render_cmdline = instance
            .get_typed_func::<(i32, i32, i32, i32), i64>(&store, "dragon_render_cmdline")
            .ok();
        let on_pick = instance
            .get_typed_func::<(i32, i32), i32>(&store, "dragon_on_pick")
            .ok();
        let on_input = instance
            .get_typed_func::<(i32, i32, i32, i32), i32>(&store, "dragon_on_input")
            .ok();
        let on_confirm = instance
            .get_typed_func::<(i32, i32), i32>(&store, "dragon_on_confirm")
            .ok();
        let on_timer = instance
            .get_typed_func::<i64, i32>(&store, "dragon_on_timer")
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
        }));

        plugin.borrow_mut().store.data_mut().self_weak = Rc::downgrade(&plugin);
        self.inner.borrow_mut().plugins.push(Rc::clone(&plugin));

        let init_res = {
            let _guard = editor_cell.enter(editor)?;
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
            Ok(0) => {
                for (mode_name, binds) in pending_binds {
                    if let Some(mode_id) = editor.modes().id(&mode_name) {
                        let pairs: Vec<(&str, &str)> = binds
                            .iter()
                            .map(|(k, v)| (k.as_str(), v.as_str()))
                            .collect();
                        if let Err(e) = editor.bind_keys(owner, mode_id, &pairs) {
                            let _ = editor.notify(format!(
                                "wasm:{name}: bind_keys({mode_name}) failed: {e}"
                            ));
                        }
                    }
                }
                Ok(fx)
            }
            Ok(code) => {
                self.unload_internal(editor, owner);
                Err(WasmError::Runtime(format!(
                    "{name}: dragon_init returned error code {code}"
                )))
            }
            Err(e) => {
                self.unload_internal(editor, owner);
                Err(WasmError::Runtime(format!("{name}: {e}")))
            }
        }
    }

    /// Unloads a loaded WASM plugin by name, cleaning up all its modes,
    /// keymaps, commands, hooks, panels, and UI providers in `dragon-core`.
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

/// Writes `bytes` into guest linear memory using `dragon_alloc`.
fn write_guest(plugin: &mut WasmPlugin, bytes: &[u8]) -> Result<(i32, i32), WasmError> {
    let len = i32::try_from(bytes.len()).map_err(|_| WasmError::Runtime("buffer too large".into()))?;
    if len == 0 {
        return Ok((0, 0));
    }
    let ptr = plugin
        .alloc
        .call(&mut plugin.store, len)
        .map_err(|e| WasmError::Runtime(format!("dragon_alloc failed: {e}")))?;
    plugin
        .memory
        .write(&mut plugin.store, ptr as usize, bytes)
        .map_err(|e| WasmError::Runtime(format!("guest memory write failed: {e}")))?;
    Ok((ptr, len))
}

/// Frees a guest buffer if `dragon_dealloc` is exported.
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
    for (mode_name, binds) in pending {
        if let Some(mode_id) = editor.modes().id(&mode_name) {
            let pairs: Vec<(&str, &str)> = binds
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let _ = editor.bind_keys(owner, mode_id, &pairs);
        }
    }
    if let Err(e) = res {
        fx = fx.or(editor.notify(format!("wasm:{name}: {e}")));
    }
    fx
}

/// Invokes an event hook callback on a loaded WASM plugin.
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
    let fx = std::mem::take(&mut plugin.store.data_mut().effects);
    drop(plugin);
    drop(_guard);
    for (mode_name, binds) in pending {
        if let Some(mode_id) = editor.modes().id(&mode_name) {
            let pairs: Vec<(&str, &str)> = binds
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let _ = editor.bind_keys(owner, mode_id, &pairs);
        }
    }
    fx
}

/// Invokes `dragon_render_statusline` on a loaded WASM plugin.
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
    let packed = func.call(&mut plugin.store, (ptr, len)).ok()?;
    free_guest(&mut plugin, ptr, len);
    if packed == 0 {
        return None;
    }
    let out_ptr = ((packed as u64) >> 32) as usize;
    let out_len = (packed as u64 & 0xFFFF_FFFF) as usize;
    if out_len == 0 || out_len > 65_536 {
        return None;
    }
    let mut buf = vec![0u8; out_len];
    plugin.memory.read(&plugin.store, out_ptr, &mut buf).ok()?;
    free_guest(&mut plugin, out_ptr as i32, out_len as i32);
    serde_json::from_slice(&buf).ok()
}

/// Invokes `dragon_render_cmdline` on a loaded WASM plugin.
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
    let (iptr, ilen) = write_guest(&mut plugin, input.as_bytes()).ok()?;
    let packed = func.call(&mut plugin.store, (kptr, klen, iptr, ilen)).ok()?;
    free_guest(&mut plugin, kptr, klen);
    free_guest(&mut plugin, iptr, ilen);
    if packed == 0 {
        return None;
    }
    let out_ptr = ((packed as u64) >> 32) as usize;
    let out_len = (packed as u64 & 0xFFFF_FFFF) as usize;
    if out_len == 0 || out_len > 32_768 {
        return None;
    }
    let mut buf = vec![0u8; out_len];
    plugin.memory.read(&plugin.store, out_ptr, &mut buf).ok()?;
    free_guest(&mut plugin, out_ptr as i32, out_len as i32);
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
        "resize" => Some(EventKinds::RESIZE),
        "diagnostics" => Some(EventKinds::DIAGNOSTICS),
        "pending" => Some(EventKinds::PENDING),
        "plugin" => Some(EventKinds::PLUGIN),
        _ => None,
    }
}

/// Registers the full Dragon WASM ABI v1 host import table under module `"dragon"`.
fn register_host_functions(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    // 1. Modes
    linker.func_wrap(
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
        "flush_keys",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            let owner = caller.data().owner;
            let pending = std::mem::take(&mut caller.data_mut().pending_binds);
            let mut ok = 0;
            caller.data().editor_cell.with_editor(|ed| {
                for (mode_name, binds) in pending {
                    if let Some(mode_id) = ed.modes().id(&mode_name) {
                        let pairs: Vec<(&str, &str)> = binds
                            .iter()
                            .map(|(k, v)| (k.as_str(), v.as_str()))
                            .collect();
                        if ed.bind_keys(owner, mode_id, &pairs).is_err() {
                            ok = -1;
                        }
                    }
                }
            });
            ok
        },
    )?;

    // 3. Commands & Events
    linker.func_wrap(
        "dragon",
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
        "dragon",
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
        "dragon",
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
            let fx = caller.data().editor_cell.with_editor(|ed| {
                let cx = Context {
                    arg: if arg.is_empty() { None } else { Some(&arg) },
                    ..Context::default()
                };
                ed.run_named(&name, &cx)
            });
            if let Some(fx) = fx {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "dragon",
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
                    let _ = ed.subscribe(kinds, owner, move |ed, _ev| {
                        invoke_event(&plugin_weak, &host_weak, cb_id, ed, &kind_name)
                    });
                    Ok::<i32, ()>(0)
                    .map(|_| 0)
                    .unwrap_or(-1)
                })
                .unwrap_or(-1)
        },
    )?;

    // 4. Statusline & Command Line UI Providers
    linker.func_wrap(
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
                "prev" => "next-tile",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
            let items: Vec<dragon_core::PickSpec> = raw_items
                .into_iter()
                .map(|i| dragon_core::PickSpec {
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
        "dragon",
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
                .with_editor(|ed| {
                    let id = ed.options().id(&name)?;
                    let view = ed.focus();
                    ed.option(id, view).map(|v| format!("{v:?}"))
                })
                .flatten();
            let Some(val) = val else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, val.as_bytes())
        },
    )?;

    linker.func_wrap(
        "dragon",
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

    Ok(())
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
