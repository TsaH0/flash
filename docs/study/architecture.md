# Dragon Architecture Deep Dive

Dragon is designed from day one around a strict **microkernel + WebAssembly**
split: keep the core small, deterministic, and blazingly fast, and push every
editing paradigm, picker, panel, and piece of UI chrome into replaceable
WebAssembly modules.

## 1. Microkernel Boundaries (`dragon-core`)

`dragon-core` links **no** plugin VM, no GPU stack, and no terminal I/O. It
boots via `Editor::new_minimal(cols, rows)` with only insert-mode typing and
foundational editing primitives:

- **Rope & Transactions (`Text`, `Changeset`, `Transaction`)**: Immutable
  structural-sharing rope snapshots (`crop`) allow off-thread Tree-sitter,
  LSP, and fuzzy workers to read consistent document revisions without locking
  the main thread. Every mutation is an atomic, invertible `Transaction` that
  maps all cursors, markers, and sibling view selections in a single pass.
- **Branching Undo (`History`)**: Edits form a persistent tree so undoing and
  typing never destroys prior branches. Typing runs group automatically by
  pause/boundary limits.
- **Owner-Scoped Registries (`Owner`)**: Every plugin (WASM or Luau) receives
  a unique generational `Owner` handle. Commands, command overrides, keymap
  layers, modes, event hooks, scratch buffers, panels, range overlays, timers,
  and UI providers all carry their `Owner`. Unloading a plugin atomically
  reclaims every resource it registered with zero leaks.
- **Owner-Isolated Async I/O (`plugin_io.rs`)**: Interactive pickers,
  minibuffer text prompts, yes/no confirmations, and timers are drained via
  owner-filtered queues (`take_plugin_answers_where`, `take_fired_timers_where`)
  so the WASM and Luau runtimes run side-by-side without ever stealing each
  other's callbacks.

## 2. Dragon WASM ABI v2 (`dragon-wasm` + `dragon-wasm-sdk`)

All 8 bundled features compile to standard `wasm32-unknown-unknown` modules
and run inside a persistent fuel-metered `wasmi` engine:

- **Deterministic Fuel Budgets**: Commands and initialization get a generous
  instruction budget (`50M` fuel), while per-frame UI providers (`statusline`,
  `cmdline`) run under a strict `2M` fuel cap so a buggy plugin can never hang
  the editor.
- **Deep Extensibility Surface**: ABI v2 exposes full programmatic control over
  the editor:
  - *Buffer & Rope Access*: dynamic-sized chunked `buffer_text`, direct rope
    slicing (`buffer_slice`, `buffer_line`), atomic `buffer_replace`,
    `buffer_insert_at_cursor`, `buffer_undo`, `buffer_redo`.
  - *Cursors, Buffers & Views*: `selection_get`/`selection_set`, `list_buffers`,
    `open_file`, `switch_buffer`, `list_views`, `focus_view`, `split_pane`,
    `close_pane`, `focus_pane`.
  - *Local State & Keymaps*: buffer-local variables (`set_buffer_var`,
    `get_buffer_var`), buffer/view-local keymap layers (`set_local_keymap`),
    registers (`get_register`, `set_register`), and buffer-local options
    (`get_option`, `set_buffer_option`).
  - *Visual Overlays & Panels*: styled range overlays (`overlay_add`,
    `overlay_clear`), scratch buffers, and floating or docked multi-pane panels.
  - *Interactive Async Callbacks (`WasmHost::pump`)*: custom fuzzy pickers
    (`open_custom_picker` -> `dragon_on_pick`), minibuffer prompts (`ask_input`
    -> `dragon_on_input`), confirmations (`ask_confirm` -> `dragon_on_confirm`),
    and timers (`add_timer`/`cancel_timer` -> `dragon_on_timer`), all tracked
    with monotonic per-plugin ticket IDs.
- **Safe Hot-Swap & Reload**: `:wasm-switch-keymap <helix-mode|neovim-mode|chord-mode>`
  unloads the active keymap module and loads the target live. `:wasm-reload`
  resolves and validates the replacement `.wasm` bytes before unloading the
  running instance so a missing file never leaves the editor without a plugin.

## 3. Dual-Runtime Model: WASM + Luau

WASM is ideal for compiled, typed, language-agnostic plugins (Rust, Zig, C,
Go, AssemblyScript) that power core editor subsystems. Luau (`dragon-plugin`)
remains embedded alongside WASM for zero-compile personal scripting
(`~/.config/dragon/init.luau` and `plugins/*.luau`). Both runtimes target the
exact same `dragon-core` registries, so Luau statusline segments render
automatically inside `statusline.wasm` and both can bind keys or open panels.

## 4. GPUI-Component GUI Layer (`apps/dragon-gui`)

`dragon-gui` renders on `wgpu` + `cosmic-text` using `Editor::new_minimal` +
`WasmPlugins::boot()` + `wasm_plugins.pump()` on every event tick. Its
floating command palette (the `zed` and `minimal` command-line styles, e.g.
`:cmdline-theme zed`) and fuzzy pickers follow a clean component visual
language:

- Elevated `8px` rounded cards with `1px` hairline borders and soft shadows
  over a light `0.18` backdrop scrim.
- Inset search wells with crisp focus indicators and `6px` rounded selection
  pills.
- Bordered `Kbd` keycap hint footers instead of raw text bars; the picker's
  hints are read from the keymap, so they follow the user's bindings.

## 5. Latency Budgets & Memoization Caching

To keep frame times well under 1 ms even with UI chrome written in WebAssembly:

- `UiProviders` in `dragon-core` memoizes both `render_statusline_layout` and
  `cmdline_appearance` in `RefCell` caches keyed by the exact input state.
- Any WASM command execution or `mark_statusline_dirty()` call invalidates
  both caches immediately, guaranteeing instant theme switches while unchanged
  redraw frames bypass WASM execution entirely.
- Verified release-mode measurements (`bench/results/wasm-latency.json`):
  - **6-plugin boot**: **3.3 ms** warm, **7.5 ms** first in process
  - **WASM modal command (`dd`)**: **12 µs**
  - **Statusline render (1k uncached avg)**: **56.10 µs**
  - **Statusline render (1k cached avg)**: **0.10 µs** (~550× faster)
  - **Cmdline render (1k cached avg)**: **0.04 µs**
