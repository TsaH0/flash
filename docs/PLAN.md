# Dragon Architecture

Dragon separates editing mechanisms from user-facing policy. A small Rust
kernel provides text, transactions, selections, history, layout, and
owner-scoped registries. The terminal and GPU applications compose that kernel
with two plugin runtimes: WebAssembly for bundled editor features and Luau for
configuration and scripts.

## Boundaries

- **Core:** `Editor::new_minimal()` starts with basic editing, navigation, and
  prompt bindings, but no modal keymap plugin or plugin-provided chrome. The
  core owns primitives such as the picker state and compilation diagnostics;
  plugins decide which commands, bindings, and panels expose them.
- **WebAssembly:** Bundled modules supply modal keymaps, workbench commands,
  pickers, quickfix, the statusline, and the command line. The host and guest
  SDK share [Dragon WASM ABI v2](reference/wasm-plugins.md).
- **Luau:** The [scripting host](reference/plugins.md) runs `init.luau` and
  plugin packages on the same editor instance. It exposes a separate API with
  capability grants for external effects.
- **Frontends:** The terminal and GPU renderers consume editor state and
  plugin-provided layouts. They pump completed WASM callbacks before Luau and
  perform external work requested by the editor.

## Crate map

| Path | Responsibility |
| --- | --- |
| `crates/dragon-core` | Headless editor state, rope and transactions, selections, history, key layers, panes, panels, and effects. No plugin VM or renderer. |
| `crates/dragon-wasm` | Persistent `wasmi` instances, per-call fuel metering, and ABI v2 host imports. |
| `crates/dragon-wasm-sdk` | Rust wrappers for plugins targeting `wasm32-unknown-unknown`. |
| `crates/dragon-plugin` | Embedded Luau VM, script APIs, and scoped callbacks. |
| `crates/dragon-syntax` | Incremental Tree-sitter parsing, highlighting, and syntax queries on a worker. |
| `crates/dragon-lsp` | Asynchronous Language Server Protocol client. |
| `crates/dragon-pick` | Workspace walking and fuzzy matching. |
| `crates/dragon-term` | Terminal input and rendering primitives. |
| `apps/dragon` | Terminal application, WASM plugin manager, and shared application services. |
| `apps/dragon-gui` | GPU application using `winit`, `wgpu`, and `cosmic-text`. |
| `wasm-plugins/` | Standalone workspace for bundled WebAssembly modules and their prebuilts. |
| `plugins/` | Bundled and optional Luau scripts and packages. |

## Responsiveness and lifecycle

- Reuse a WASM instance between calls. Commands and rendering have separate
  fuel budgets; heavy host work such as parsing, language-server I/O, file
  walking, fuzzy matching, and build execution is dispatched off the input
  thread. Transaction commits still update editor state on the main thread.
- Tag plugin registrations with their owner so unloading removes the plugin's
  contributions. A missing WASM replacement does not trigger an unload, but
  a replacement that fails compilation or initialization can leave the old
  module unloaded.
- Keep statusline and command-line providers deterministic for their inputs.
  The editor caches successful layouts; WASM command dispatch and explicit
  invalidation allow the providers to refresh.
- Treat [recorded benchmarks](../bench/results/README.md) as measurements, not
  guarantees for all workspaces, machines, or host calls.

See [implementation status](STATUS.md), [decision records](DECISIONS.md), and
the [architecture walkthrough](study/architecture.md) for more detail.
