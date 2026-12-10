# Flash Status

## Implemented

- **Core Microkernel (`flash-core`)**: Minimal default config (`MINIMAL_CONFIG`),
  rope/transaction algebra, multi-selection, branching undo, tile & panel layout
  (floats & docks), owner-scoped registries, owner-isolated async plugin I/O
  (`take_plugin_answers_where`, `take_fired_timers_where`), and memoized
  `StatuslineProvider` / `CmdlineProvider`.
- **WASM Runtime (`flash-wasm` + `flash-wasm-sdk`)**: Fuel-metered `wasmi`
  host with Flash WASM ABI v2 (v2.1 adds display layers) supporting modes, keymaps (global and
  buffer/view-local), commands, command overrides, event hooks, buffer text
  reads and edits, selections, buffers/views, buffer variables, styled range
  overlays, registers, options, panes, scratch buffers, panels (float/dock),
  pickers, minibuffer prompts and confirmations, timers, quickfix, statusline
  and command-line rendering, and toasts. `WasmHost::pump()` delivers picker,
  prompt, confirmation, and timer callbacks in both frontends' event loops,
  before Luau callbacks.
- **Typed Services (`flash-core/src/service/`)**: One registry for the
  core's (`core.buffer`, `core.fs`, `core.proc`, `core.ui`, `core.language`), Luau and WASM plugins'
  services, with versioned, typed methods; every call is checked in the
  core against the caller's grants, then runs as the provider. Luau
  `ed:provide`/`ed:service` reach it; WASM ABI v2.1 `service_*` imports
  and `flash_service_invoke`; modules' file and process requests pass
  the core's capability gate in both frontends (ADR-019).
- **Declarative UI Surfaces (`flash-core/src/ui/`)**: Plugins send a
  tree of widgets (rows, columns, text, lists, tables, badges, dividers,
  progress bars, inputs, spacers) through `core.ui`; the core lays it out
  (pure, memoized on rectangle and revision), draws it in a float or
  dock with theme styles in both frontends, answers keys on it in the
  `surface` mode, and tells the owner alone what happened (`core.ui`
  plugin events; WASM `flash_on_ui`). Luau tasks await pending service
  answers (ADR-020).
- **Semantic Highlights, Folding Ranges, Linked Editing
  (`flash-core/src/semantic.rs`)**: The language-server client asks for
  semantic tokens (with deltas), folding ranges and linked ranges off the
  editor thread. The core keeps them per document and source, mapped
  forward through every edit and the revision log. Semantic spans are
  drawn over the Tree-sitter highlights in `syntax.<scope>` styles, with
  prefix fallback. Folding ranges become folds on `fold-close`/`-open`/
  `-toggle`/`-close-all`/`-open-all`/`-toggle-all` (`z` keys in
  `helix-mode` and `neovim-mode`), showing a server's `collapsedText`.
  Typing in a linked range mirrors it through mapped proposals, refusing
  stale answers. Plugins push the same data through `core.language`
  (ADR-021).
- **Multibuffers**: Editable excerpts of several files in one buffer,
  edits committed to the sources as one undo group, `A-e` in pickers,
  `ret` to the source (ADR-018).
- **Per-Tile History**: Each tile's jumplist and buffer history (`g a`,
  `goto-last-accessed`); a split starts with copies of both (ADR-017).
- **Proposals & Undo Groups**: Revision-checked proposals, strict or
  mapped over edits that did not touch them, and multi-buffer batches
  committed all-or-nothing and undone together (`undo-local` for one
  buffer); durable anchors (ADR-016).
- **Display Layers (`flash-core/src/display/`)**: Owner-scoped inlays,
  line folds and virtual block rows per document (ADR-015), drawn by both
  frontends and laid out with wrapping; motions, scrolling and jump labels
  work in display rows. Fold commands (`fold-toggle`, `fold-selection`, …, and
  from ADR-021 folding ranges),
  WASM ABI v2.1 imports (`inlay_*`, `fold_*`, `block_*`) and Luau methods.
- **GUI (`apps/flash-gui`)**: `winit`, `wgpu`, and `cosmic-text` frontend
  booting `Editor::new_minimal` and the same WASM plugin suite as the terminal,
  with floating pickers and hints derived from the current key bindings.
- **Bundled WASM Plugins (`wasm-plugins/`)**:
  - `helix-mode` (default) — selection-first modal keymap
  - `neovim-mode` (optional) — operator-first modal keymap with a visual mode (`v`: motions extend; `d`/`x`, `y`, `c`, `>`/`<`; `esc` or `v` leaves)
  - `chord-mode` (optional) — chorded keymap for navigation and editing
  - `workbench` (default) — TODO overlays, buffer menu, header prompt, and buffer-local keys
  - `quickfix` (default) — compile prompt, error navigation, and quickfix dock
  - `pickers` (default) — file, text, buffer, command, jump, diagnostic, and symbol pickers
  - `statusline` (default) — three-zone statusline with selectable themes
  - `cmdline` (default) — customizes the command line's one Helix-style look (ADR-011); as shipped it changes nothing
- **Luau Runtime (`flash-plugin`)**: Retained in full for `init.luau` and
  quick plugins (`explorer`, `git`, `which-key`, `terminal`, `format`, `notes`,
  `todo`, `trouble`, `agent`, `rainbow`, etc.), running side-by-side with WASM.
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
- `cargo test --locked -p flash --test budgets --release` fails when boot,
  keystroke, large-file, many-buffer, re-highlight, service-dispatch,
  UI-surface, semantic-layer or leak budgets are exceeded (ADR-014); `FLASH_BUDGETS=report` prints every measurement.
- [Recorded benchmark results](../bench/results/README.md) describe the
  timing setup and baseline measurements; they are not release guarantees.
