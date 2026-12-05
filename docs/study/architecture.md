# Dragon Architecture Deep Dive

Dragon's Rust core owns editor state. WebAssembly plugins supply the bundled
editing policy and chrome, Luau supplies a scripting layer, and the frontends
handle rendering and I/O. See the [crate map](../PLAN.md#crate-map) for where
these pieces live.

## 1. Editing kernel

Both frontends start with `Editor::new_minimal(cols, rows)`, which adds
[minimal key bindings](../../crates/dragon-core/src/editor/minimal-config.toml)
to the core's editing primitives. It does not install a modal plugin or
plugin-provided statusline or command-line styling.

- **Text and edits:** `Text` uses a structurally shared rope. Workers can read
  snapshots of specific revisions while the main thread continues editing.
  `ChangeSet` and `Transaction` describe byte-range changes and selection
  updates. Commits map the affected views and markers through the changes.
- **Undo:** `History` preserves branches when a new edit follows an undo.
- **Ownership:** Modes, bindings, hooks, commands, overlays, and providers
  belong to an `Owner`. The same removal path is used by both runtimes to
  clean up registrations when a plugin unloads.
- **Effects:** The core describes work such as opening files, running programs,
  and issuing syntax jobs. The application performs that work and delivers
  results back to the editor.

## 2. WebAssembly host

The [WASM host](../../crates/dragon-wasm/src/lib.rs) compiles and instantiates a
module at load time and reuses its `wasmi` store and instance for subsequent
calls. The default fuel budgets are 50 million for initialization and command
callbacks and 2 million for each UI provider call. Fuel limits guest execution;
they do not enforce a wall-clock deadline on work done by a host import.

The [ABI v2 guide](../reference/wasm-plugins.md) lists imports for editor state,
commands, panels, overlays, and interaction. When a plugin asks for text or a
picker selection, the editor queues the answer with that plugin's owner.
`WasmHost::pump()` delivers the answers and timers for WASM owners; the Luau
host then handles its own callbacks. The frontends call both in that order in
their main loops.

Keymap swaps and reloads resolve and read the replacement before unloading
anything. An unresolved target leaves the old module running. A readable
replacement that fails compilation or initialization can still leave the old
module unloaded.

## 3. Luau scripting

The [Luau host](../reference/plugins.md) shares the core's owner-scoped
registries with WASM. It runs the user's `init.luau` and supports plugin packages
with manifests, lazy loading, and grants for filesystem, process, and network
operations. A bundled Luau plugin can contribute statusline segments while a
WASM plugin supplies the overall layout.

## 4. Frontends and caching

The terminal frontend renders with `dragon-term`; the desktop frontend uses
`winit`, `wgpu`, and `cosmic-text`. Both render the editor's tiles, panels, and
prompts and consume plugin-provided statusline and command-line layouts when
available. The GUI draws floating picker cards and derives picker key hints
from the current bindings.

`UiProviders` caches a successful statusline layout by its context and a
successful command-line appearance by prompt kind and input. A redraw with
unchanged inputs can reuse those results without calling WASM. WASM commands
and `mark_statusline_dirty()` invalidate both caches. See the
[benchmark results](../../bench/results/README.md) for measured costs of cached
and uncached calls.
