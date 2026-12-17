# Flash Status

## Implemented

- **Core Microkernel (`flash-core`)**: Minimal default config (`MINIMAL_CONFIG`),
  rope/transaction algebra, multi-selection, branching undo, tile & panel layout
  (floats, full-screen panels & docks), owner-scoped registries, owner-isolated async plugin I/O
  (`take_plugin_answers_where`, `take_fired_timers_where`), and memoized
  `StatuslineProvider` / `CmdlineProvider`, plugin-set picker look, the
  `echo-area` row, plugin option defaults and plugin base theme layers
  (the Flash 2.0 look, ADR-014).
- **WASM Runtime (`flash-wasm` + `flash-wasm-sdk`)**: Fuel-metered `wasmi`
  host with Flash WASM ABI v2 supporting modes, keymaps (global and
  buffer/view-local), commands, command overrides, event hooks, buffer text
  reads and edits, selections, buffers/views, buffer variables, styled range
  overlays, registers, options, panes, scratch buffers, panels (float/dock),
  pickers, minibuffer prompts and confirmations, timers, quickfix, statusline
  and command-line rendering, and toasts. `WasmHost::pump()` delivers picker,
  prompt, confirmation, and timer callbacks in both frontends' event loops,
  before Luau callbacks.
- **GUI (`apps/flash-gui`)**: `winit`, `wgpu`, and `cosmic-text` frontend
  booting `Editor::new_minimal` and the same WASM plugin suite as the terminal,
  with floating pickers and hints derived from the current key bindings.
- **Bundled WASM Plugins (`wasm-plugins/`)**:
  - `helix-mode` (default) — selection-first modal keymap
  - `neovim-mode` (optional) — operator-first modal keymap, checked against Neovim 0.13 case by case: operators with motions, text objects and surrounds; characterwise, linewise and blockwise visual mode; replace mode; registers, marks, macros and `.`; `:` ranges and commands (`:s` with `\v`, `:g`, `:normal`, `:sort`, …) with Vim's search patterns; multiple cursors (`Q`, `zq{motion}`, `zqn`). Folds, spelling, window resizing and the language-server features Flash lacks answer with a message
  - `chord-mode` (optional) — chorded keymap for navigation and editing
  - `workbench` (default) — TODO overlays, buffer menu, header prompt, and buffer-local keys
  - `quickfix` (default) — compile prompt, error navigation, and quickfix dock
  - `pickers` (default) — file, text, buffer, command, jump, diagnostic, and symbol pickers
  - `pickers` sets the pickers' look: the Flash 2.0 minibuffer (`:picker-look box` for the previous box)
  - `statusline` (default) — the Flash 2.0 mode-line over the echo area; `:statusline-theme flash|minimal|powerline` for the others
  - `cmdline` (default) — the command line's look: the Flash 2.0 minibuffer, or ADR-011's menu (`:cmdline-look menu`)
  - `flash2-theme` (default) — the Flash 2.0 colors as a base theme layer, under `:theme` presets (`:flash2-theme off`)
- **Luau Runtime (`flash-plugin`)**: Retained in full for `init.luau` and
  quick plugins (`explorer`, `git`, `which-key`, `terminal`, `format`, `notes`,
  `todo`, `trouble`, `agent`, `rainbow`, `flash-session`, etc.), running
  side-by-side with WASM.
- **Syntax Highlighting (`flash-syntax`)**: Off-thread Tree-sitter for Rust,
  TOML, JSON/JSONC, C, C++, Python, JavaScript/JSX, TypeScript, TSX, Go,
  Bash, YAML, Luau, and Lua, with Flash-owned queries under
  `crates/flash-syntax/queries/` (last pattern wins; ADR-006) and a
  [capture regression tests](../crates/flash-syntax/src/tests.rs).

## Verification

- `cargo test --locked -p flash --test wasm_plugins --release` exercises the
  bundled WASM modules, keymap switching, owner cleanup, and Luau coexistence.
- `cargo test --locked -p flash-syntax` checks grammars, query precedence,
  and highlight coverage.
- [Recorded benchmark results](../bench/results/README.md) describe the
  timing setup and baseline measurements; they are not release guarantees.
