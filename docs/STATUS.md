# Dragon Status

## Implemented & Verified

- **Core Microkernel (`dragon-core`)**: Minimal default config (`MINIMAL_CONFIG`),
  rope/transaction algebra, multi-selection, branching undo, tile & panel layout
  (floats & docks), owner-scoped registries, owner-isolated async plugin I/O
  (`take_plugin_answers_where`, `take_fired_timers_where`), and memoized
  `StatuslineProvider` / `CmdlineProvider`.
- **WASM Runtime (`dragon-wasm` + `dragon-wasm-sdk`)**: Fuel-metered `wasmi`
  host with Dragon WASM ABI v2 supporting modes, keymaps (global and
  buffer/view-local), commands, command overrides, event hooks, buffer text
  reads and edits, selections, buffers/views, buffer variables, styled range
  overlays, registers, options, panes, scratch buffers, panels (float/dock),
  pickers, minibuffer prompts and confirmations, timers, quickfix, statusline
  and command-line rendering, and toasts. `WasmHost::pump()` delivers picker,
  prompt, confirmation, and timer callbacks once a frame in both
  `apps/dragon` and `apps/dragon-gui`.
- **GUI (`apps/dragon-gui`)**: `wgpu` + `cosmic-text` frontend booting
  `Editor::new_minimal` plus the same WASM plugin suite as the terminal, with
  floating command palette and pickers (rounded cards, hairline borders,
  `Kbd` hint pills that follow the user's picker bindings).
- **Bundled WASM Plugins (`wasm-plugins/`)**:
  - `helix-mode.wasm` (19 KiB, default) — Helix selection-first modal keymap
  - `neovim-mode.wasm` (16 KiB, optional) — swappable Neovim-style modal keymap
  - `chord-mode.wasm` (58 KiB, optional) — swappable chorded keymap (kill/yank, line ends, splits, buffer menu)
  - `workbench.wasm` (68 KiB, default) — ABI v2 toolkit: TODO overlays, buffer menu picker, header prompt, buffer-local keys
  - `quickfix.wasm` (20 KiB, default) — compile runner, error jumping, quickfix dock panel
  - `pickers.wasm` (15 KiB, default) — file, text/grep, buffer, command, jump, diagnostic, and symbol pickers
  - `statusline.wasm` (80 KiB, default) — 3-zone styled statusline with `dragon`, `minimal`, and `powerline` themes
  - `cmdline.wasm` (23 KiB, default) — customizable command-line overlay with `dragon` (default), `zed`, `noice`, `minimal`, and `classic` themes
- **Luau Runtime (`dragon-plugin`)**: Retained in full for `init.luau` and
  quick plugins (`explorer`, `git`, `which-key`, `terminal`, `format`, `notes`,
  `todo`, `trouble`, `agent`, `rainbow`, etc.), running side-by-side with WASM.
- **Syntax Highlighting (`dragon-syntax`)**: Off-thread Tree-sitter for Rust,
  TOML, JSON/JSONC, C, C++, Python, JavaScript/JSX, TypeScript, TSX, Go,
  Bash, YAML, Luau, and Lua, with Dragon-owned queries under
  `crates/dragon-syntax/queries/` (last pattern wins; ADR-006) and a
  per-language capture regression table in `src/tests.rs`.
- **Verified Benchmarks (`bench/results/wasm-latency.json`)**:
  - 6-plugin WASM boot: **3.3 ms** warm, **7.5 ms** first in process
  - WASM command (`dd`): **12 µs**
  - WASM statusline render (1k avg): **56.10 µs** changing frame, **0.10 µs** memoized
  - WASM cmdline render (1k avg, memoized): **0.04 µs**
