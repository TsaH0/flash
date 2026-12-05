# Dragon Architecture & Design Plan

Dragon is built from the ground up as a **plugin-first microkernel text editor**:
a minimal, deterministic Rust core hosting two complementary plugin runtimes —
**WebAssembly (`dragon-wasm`)** for first-class editor features and **Luau
(`dragon-plugin`)** for quick scripting.

## 1. Core Philosophy

Traditional editors bake modal editing, status bars, command palettes, pickers,
and quickfix lists directly into the executable. Dragon separates **mechanism**
(fast, safe core primitives) from **policy** (everything the user sees and
interacts with):

- **Core provides mechanism:**
  - O(log n) rope text storage (`crop`), composable `ChangeSet` and `Transaction`
    algebra, multi-selection editing, and branching undo history.
  - Owner-scoped registries for **Modes**, **Keymap Layers**, **Commands** (with
    override stacking), **Options**, **Events/Hooks**, **Panels** (floats and
    left/right/bottom docks), **Scratch Buffers**, **Statusline Providers**, and
    **Command-Line Providers**.
  - Off-thread workers for Tree-sitter syntax highlighting (`dragon-syntax`),
    LSP (`dragon-lsp`), SIMD fuzzy ranking (`dragon-pick` / `frizbee`), file
    walking, and shell process runners.
  - Diffing terminal (`dragon-term`) and GPU (`dragon-gui`) renderers.
  - Minimal built-in keymap (`minimal-config.toml`): insert-mode typing, arrow
    navigation, low-level prompt/picker navigation, `:`, and `Ctrl-Q`.

- **WASM plugins provide policy:**
  - Modal paradigms (`helix-mode.wasm`, `neovim-mode.wasm`, or any custom mode)
  - Pickers (`pickers.wasm`: file finder, global grep, buffers, commands, jumps,
    diagnostics, symbols)
  - Quickfix & compilation (`quickfix.wasm`: compile runner, error jumping,
    quickfix dock panel)
  - Statusline chrome (`statusline.wasm`: full 3-zone styled layout and themes)
  - Command-line chrome (`cmdline.wasm`: layout, borders, prefix, title, footer,
    accent color, suggestion count)

- **Luau plugins provide instant extensibility:**
  - Zero-compile `init.luau` configuration and quick scripts (`explorer`, `git`,
    `which-key`, `terminal`, `format`, `notes`, `todo`, `trouble`, etc.) sharing
    the exact same owner-scoped registries in `dragon-core`.

## 2. Crate Map

| Crate | Responsibility |
| --- | --- |
| `crates/dragon-core` | Headless editing microkernel. Never links any plugin VM or UI toolkit. `#![forbid(unsafe_code)]`. |
| `crates/dragon-wasm` | Fuel-metered WebAssembly runtime (`wasmi`) implementing Dragon WASM ABI v1. |
| `crates/dragon-wasm-sdk` | Ergonomic Rust SDK for authoring `.wasm` plugins targeting `wasm32-unknown-unknown`. |
| `crates/dragon-plugin` | Sandboxed Luau VM (`mlua`) for quick scripting and `init.luau`. |
| `crates/dragon-term` | Terminal frontend (crossterm) rendering plugin statuslines, command lines, panels, and tiles. |
| `crates/dragon-syntax` | Off-thread Tree-sitter parser and highlight worker (14 grammars; Dragon-owned queries in `queries/`, ADR-006/007). |
| `crates/dragon-lsp` | Off-thread Language Server Protocol client. |
| `crates/dragon-pick` | Cancellable SIMD fuzzy matcher (`frizbee`). |
| `apps/dragon` | Terminal editor binary booting `Editor::new_minimal()` + `WasmPlugins` + `Plugins` (Luau). |
| `apps/dragon-gui` | Hardware-accelerated GPU frontend (`wgpu` + `winit`). |
| `wasm-plugins/` | Standalone Cargo workspace producing all bundled `.wasm` plugins. |
| `plugins/` | Bundled Luau quick plugins. |

## 3. Performance Guarantees

1. **Zero VM Coupling in Core.** `dragon-core` never depends on `wasmi` or
   `mlua`. Plugins register plain closures tied to an `Owner`; unloading an
   `Owner` atomically cleans up every mode, binding, command, panel, and UI
   provider.
2. **Persistent Compiled Instances.** Each WASM plugin is compiled and
   instantiated once at boot. Per-event invocations reuse the live instance and
   reset its fuel meter — eliminating cold-start and JIT compilation jitter.
3. **Host-Accelerated Heavy Paths.** Fuzzy ranking (`frizbee`), rope edits,
   regex search, file walking, Tree-sitter, and LSP run in native Rust off the
   input thread while WASM plugins orchestrate UI and behavior in microseconds.
4. **Deterministic Resource Budgets.** Both runtimes enforce strict execution
   budgets (fuel metering for WASM; time/memory limits for Luau) so a buggy
   plugin can never freeze the editor.
