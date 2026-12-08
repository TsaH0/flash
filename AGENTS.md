# AGENTS.md — Flash Text Editor Agent & Contributor Guide

This file provides architecture context, invariants, and working rules for AI coding agents and human contributors working on **Flash**.

---

## 1. Project Identity & Core Philosophy

**Flash** is a fast, microkernel terminal (and GUI) text editor built around a **plugin-first architecture**:

- **Minimal core (`flash-core`)**: Provides only foundational editing primitives — rope text storage, transactions, multi-cursor selections, undo/redo, basic insert-mode typing, pane/split/panel layout, the event loop, and off-thread Tree-sitter/LSP/fuzzy-matching/runner infrastructure.
- **WebAssembly (`.wasm`) as the primary feature layer (`flash-wasm` + `wasm-plugins/`)**: Every user-facing feature above raw text editing is a hot-swappable WASM plugin, including modal keymaps (`helix-mode`, `neovim-mode`), pickers (`pickers`), quickfix (`quickfix`), the statusline (`statusline`), and the command-line overlay (`cmdline`). Users can replace or remix any part of the editor to build their own editor without forking Rust core.
- **Embedded Luau retained for quick scripting (`flash-plugin` + `plugins/`)**: Luau runs alongside WASM on the same `Editor` instance for zero-compile personal config (`~/.config/flash/init.luau`) and lightweight scripts.
- **Native speed**: Plugin isolation must never compromise interactive latency. WASM plugins run as persistent, compiled-at-load `wasmi` instances with fuel metering. See the recorded dispatch measurements below.

> **Documentation voice rule**: Always write documentation, comments, and design notes natively from Flash's plugin-first philosophy. Never reference other project names or treat WASM modularity as an afterthought.

---

## 2. Repository Map

| Path | Responsibility |
| --- | --- |
| `crates/flash-core/` | Minimal editor kernel: rope/buffers, selections, transactions, undo, pane/panel layout, command registry, `Editor::new_minimal()`, `editor/minimal-config.toml`, and plugin UI providers (`editor/ui_providers.rs`, `editor/plugin_state.rs`). |
| `crates/flash-wasm/` | WebAssembly plugin host (`wasmi 2`, eager compilation, fuel metering, persistent instances, panic-safe RAII scoped `&mut Editor` lending, Flash WASM ABI v2 in `src/lib.rs`, `WasmHost::pump()` for async plugin callbacks). |
| `crates/flash-wasm-sdk/` | Ergonomic Rust SDK (`flash_wasm_sdk`) used by WASM plugins to import host functions and export plugin lifecycle/UI callbacks (`src/lib.rs`). |
| `crates/flash-plugin/` | Embedded Luau runtime and capability grants for quick scripts and `~/.config/flash/init.luau`. |
| `crates/flash-term/` | Terminal renderer (`render.rs`, `render/cmdline.rs`) consuming plugin-provided `StatuslineLayout` and `CmdlineAppearance`. |
| `crates/flash-syntax/` | Off-thread Tree-sitter highlighting, text objects, and syntax queries. Grammars in `src/grammars.rs`; Flash-owned highlight queries in `queries/<language>/highlights.scm`. |
| `crates/flash-lsp/` | Asynchronous Language Server Protocol client. |
| `crates/flash-pick/` | Fast fuzzy matcher used by file/grep/buffer/command pickers. |
| `apps/flash/` | Primary terminal binary: boots `Editor::new_minimal()`, loads bundled/user WASM plugins (`src/wasm_plugins.rs`), boots Luau (`src/plugins.rs`), and runs the event loop (`src/main.rs`). |
| `apps/flash-gui/` | Optional GPU GUI frontend. |
| `wasm-plugins/` | Standalone Rust workspace (`wasm32-unknown-unknown`) containing 8 bundled WASM plugins (`helix-mode`, `neovim-mode`, `chord-mode`, `workbench`, `quickfix`, `pickers`, `statusline`, `cmdline`), `build.sh`, and compiled modules in `wasm-plugins/prebuilt/`. |
| `plugins/` | Built-in Luau plugins (`agent`, `agent-files`, `cp`, `format`, `git`, `mail`, etc.). |
| `apps/flash/tests/wasm_plugins.rs` | End-to-end integration tests and release-mode latency benchmarks covering all 8 WASM plugins + concurrent Luau execution. |
| `docs/` | Architecture & reference docs (`PLAN.md`, `DECISIONS.md`, `STATUS.md`, `reference/wasm-plugins.md`, `reference/plugins.md`, `reference/out-of-process-extensions.md`). |
| `bench/results/` | Structured benchmark outputs (`wasm-latency.json`, `README.md`). |

---

## 3. Strict Architectural Boundaries (Must Follow)

1. **Keep `flash-core` minimal**:
   - Do **not** hardcode Helix/Vim/Emacs keymaps, picker bindings, quickfix UI, statusline layouts, or command-line themes inside `crates/flash-core` or `minimal-config.toml`.
   - `Editor::new_minimal(width, height)` must boot with zero modal keymaps and zero built-in UI chrome plugins.
   - If a feature needs a new capability from the kernel (e.g., a new pane primitive, panel slot, renderer hook, or buffer query), expose it as a **general host capability** in `flash-core` + `flash-wasm` ABI + `flash-wasm-sdk`, then implement the feature itself in a WASM plugin under `wasm-plugins/`.
2. **Keep WASM ABI and SDK strictly in sync**:
   - Every host import added to `crates/flash-wasm/src/lib.rs` must have a corresponding safe wrapper in `crates/flash-wasm-sdk/src/lib.rs` and documentation in `docs/reference/wasm-plugins.md`.
   - Never break existing ABI v2 imports without updating all 8 plugins in `wasm-plugins/` and rebuilding `wasm-plugins/prebuilt/*.wasm`.
3. **Owner-tagged cleanup**:
   - Every mode, keymap, command, event hook, override, panel, statusline provider, or cmdline provider registered by a plugin must be tagged with its plugin owner in `plugin_state.rs` so `:wasm-unload`, `:wasm-reload`, and `:wasm-switch-keymap` clean up completely with zero stale bindings or dangling UI providers.
4. **Preserve Luau compatibility**:
   - Never break `crates/flash-plugin` or `plugins/*.luau` when modifying `flash-core` or `apps/flash`. WASM and Luau must coexist cleanly on the same `Editor` instance.
5. **Preserve renderer decoupling**:
   - `crates/flash-term` renders `StatuslineLayout` (3-zone styled segments) and `CmdlineAppearance` (layout, border, prefix, title, footer, colors) produced by whichever WASM plugin currently owns those providers, falling back gracefully only if no provider is loaded.

---

## 4. Essential Commands

### Build & check the workspace
```bash
cargo check --workspace
cargo build --release -p flash
```

### Rebuild all WASM plugins (required after editing `wasm-plugins/*` or `flash-wasm-sdk`)
Requires the `wasm32-unknown-unknown` Rust target (`rustup target add wasm32-unknown-unknown`):
```bash
./wasm-plugins/build.sh
```
This compiles all 8 plugins in `--release` mode and copies the resulting `.wasm` binaries into `wasm-plugins/prebuilt/`, which `apps/flash/src/wasm_plugins.rs` embeds via `include_bytes!`.

### Run the WASM integration & latency benchmark suite
```bash
cargo test -p flash --test wasm_plugins --release -- --nocapture
```
> Tip: If linking with full LTO is slow in constrained environments, use `--config 'profile.release.lto="thin"'`.

### Run the performance budgets (release builds; ADR-014)
```bash
FLASH_BUDGETS=report cargo test -p flash --test budgets --release -- --nocapture
```
Process CPU-time and heap limits for boot, keystrokes on 1M-line and
100 MB files, 500 buffers, incremental re-highlighting, and owner/buffer
lifecycle leaks. A failing budget prints its table.

### Run unit tests across the workspace
```bash
cargo test -p flash-core
cargo test -p flash-wasm
cargo test -p flash-plugin
```

---

## 5. Performance Budgets & Verified Baselines

Do not regress Flash's interactive responsiveness. Verified release-mode baselines (see `bench/results/wasm-latency.json`):

| Metric | Baseline | Guardrail |
| --- | ---: | --- |
| Boot of 6 default WASM plugins | **7.5 ms** first in process (range 4.8–8.4 ms); **3.3 ms** warm | Keep under 10 ms; never re-compile modules on hot paths |
| Modal WASM command chain (Neovim `dd`) | **12 µs** | Keep well under 100 µs per keystroke |
| WASM statusline render (1,000-call avg, uncached) | **56.10 µs** | Keep well under 250 µs (60 fps frame = 16.6 ms) |
| WASM statusline render (1,000-call avg, memoized) | **0.10 µs** | An unchanged frame must not call WASM |
| WASM command-line render (1,000-call avg, memoized) | **0.04 µs** | Keep well under 100 µs |

**Hot-path rules**:
- Instantiate each `.wasm` module once on load and reuse its persistent `wasmi::Store` + `Instance`.
- Keep per-call fuel metering enabled so buggy plugins trap safely without freezing the editor.
- Keep Tree-sitter parsing, LSP I/O, filesystem walking, grep, and fuzzy matching off the UI thread.
- `UiProviders` memoizes statusline and cmdline renders on their exact inputs; `mark_statusline_dirty()` (and every WASM command) invalidates both. A provider must be a pure function of its inputs plus state its own commands change.
- WASM host calls that edit text work on byte ranges the plugin already knows (`selection_get` reports the cursor line's bounds); a per-keystroke command must not copy the whole buffer (`buffer_text`).

---

## 6. Key Implementation Gotchas for Agents

- **Exact core command names**: When binding or invoking core commands from WASM plugins, verify exact names in `crates/flash-core` (for example: `vsplit`, `split`, `only`, `next-tile`, `jump-view-left`, `jump-view-down`, `jump-view-up`, `jump-view-right`, `select-line`, `collapse`).
- **Highlight query precedence**: In `crates/flash-syntax/queries/*/highlights.scm`, when several patterns capture the same node the **last** pattern wins (the reference Tree-sitter rule; ADR-006). Put general rules (`(identifier) @variable`) before specific ones. Use only predicates the Rust binding evaluates (`#match?`, `#eq?`, `#any-of?` and their negations); any other (`#lua-match?`) silently always matches and a test rejects it. Every capture needs a `syntax.<capture>` style (or a prefix of it) in `default-config.toml`; add expected captures for new rules to the regression tables in `crates/flash-syntax/src/tests.rs`.
- **Selection collapse before linewise actions**: In Neovim-style linewise commands (`dd`, `yy`, `cc`), call `collapse` before `select-line` so multi-line or extended selections normalize to the active line.
- **Scoped `&mut Editor` lending**: `flash-wasm` lends `&mut Editor` into host callbacks via a panic-safe RAII guard; never store raw pointers to `Editor` beyond a single host call.
- **Self-reference during `flash_init`**: Plugins may register callbacks (commands, hooks, UI providers) inside `flash_init`; `PluginStoreData` stores `self_weak: Weak<RefCell<WasmPlugin>>` directly so host calls never attempt a conflicting `RefCell::borrow()` during initialization.
- **One key layer per owner per mode**: `bind_keys` replaces the owner's previous layer for that mode and refuses a layer whole if any command name is unknown. Bind a mode's keys in one flush; a binding to another plugin's command must fall back to a layer without it (see `chord-mode`).
- **Async plugin answers**: pickers (`open_custom_picker`), `ask_input`, `ask_confirm`, and timers answer through `WasmHost::pump()`, called in both frontends' event loops *before* the Luau host's `resume_due` (WASM takes only its own owners' answers; Luau takes the rest).
- **Exported WASM sources**: `flash --export-plugins` writes every bundled WASM plugin's source, the SDK, and `build.sh` to `~/.config/flash/wasm-src/` (`apps/flash/src/wasm_sources.rs`, which embeds them with `include_str!`). A new plugin crate needs a `plugin!` entry there (a test checks the workspace members); keep the exported SDK manifest free of workspace inheritance.
- **User WASM overrides**: At runtime, `apps/flash/src/wasm_plugins.rs` checks the user WASM directory (`$XDG_CONFIG_HOME/flash/wasm/`, else `~/.config/flash/wasm/`) before falling back to bundled modules, and supports live `:wasm-load`, `:wasm-unload`, `:wasm-reload`, `:wasm-list`, and `:wasm-switch-keymap`.

---

## 7. Authoritative Reference Docs

Read these before making large architectural changes:
- `README.md` — High-level overview, quick start, and default plugin bundle.
- `docs/PLAN.md` — Architecture blueprint and microkernel design.
- `docs/DECISIONS.md` — Recorded architectural trade-offs and ABI decisions.
- `docs/STATUS.md` — Current feature matrix and verification status.
- `docs/reference/wasm-plugins.md` — Complete Flash WASM ABI v2 & SDK specification.
- `docs/study/architecture.md` — Architecture deep dive (microkernel, ABI v2 host, dual runtime, GUI, latency).
- `docs/reference/plugins.md` — Embedded Luau plugin API reference.
- `docs/reference/out-of-process-extensions.md` — External process / ACP extension protocol.
- `docs/study/syntax-highlighting.md` — How highlighting flows from keystroke to screen, the precedence rule, and its guards.
- `bench/results/README.md` — Latest measured WASM latency benchmarks.
