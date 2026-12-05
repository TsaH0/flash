# Dragon Architectural Decisions

## ADR-001: Microkernel Core with Zero Hardcoded Editing Paradigm
**Decision:** `dragon-core` implements only minimal insert-mode typing, rope
transactions, selections, layout/panels, and owner-scoped registries. All modal
editing paradigms (Helix, Neovim, etc.), pickers, quickfix, status line, and
command line are implemented as WebAssembly plugins.
**Rationale:** Separating mechanism from policy lets any user reshape Dragon
into a Helix-like, Neovim-like, Emacs-like, or bespoke agent-harness editor
without forking the core binary, while keeping unloading atomic via `Owner`.

## ADR-002: Dual Plugin Runtime — WebAssembly + Luau
**Decision:** Ship `dragon-wasm` (WebAssembly via `wasmi`) as the primary
feature runtime alongside `dragon-plugin` (Luau via `mlua`) for quick scripts.
**Rationale:**
- **WASM** gives language independence (Rust, Zig, C, Go, AssemblyScript),
  near-native deterministic performance, binary distribution, and strict memory
  sandboxing with fuel metering.
- **Luau** gives zero-compile instant iteration for `init.luau` and small
  personal workflows.
Both runtimes target the exact same `dragon-core` registries and interoperate
seamlessly.

## ADR-003: `wasmi` Register-Machine Bytecode Engine with Fuel Metering
**Decision:** Use `wasmi` with `consume_fuel(true)` and persistent per-plugin
instances on the main thread.
**Rationale:** Eliminates JIT startup latency (all 5 core WASM plugins boot in
~3.7 ms total), keeps the binary compact, executes UI/command callbacks in
9–72 µs, and guarantees deterministic interruption if a plugin loops infinitely.

## ADR-004: Plugin-Owned Statusline & Command Line Providers
**Decision:** Expose `Editor::set_statusline_provider` (3-zone styled
`StatuslineLayout`) and `Editor::set_cmdline_provider` (`CmdlineAppearance`) in
`dragon-core`, rendered natively by `dragon-term` and `dragon-gui`.
**Rationale:** Gives WASM and Luau plugins complete visual control over editor
chrome (colors, badges, powerline separators, floating/docked command palettes,
custom borders, prompt prefixes, titles, and footers) without plugins needing
to manage terminal escape codes.

## ADR-005: Off-Thread Heavy Work
**Decision:** Tree-sitter parsing (`dragon-syntax`), LSP (`dragon-lsp`), SIMD
fuzzy matching (`dragon-pick`), file walking, and shell/compile runners stay on
dedicated worker threads communicating with the main loop via a wake pipe.
**Rationale:** Preserves sub-millisecond input latency regardless of workspace
size or plugin complexity.

## ADR-006: Dragon-Owned Highlight Queries, Last Pattern Wins
**Decision:** Every grammar's highlight query lives in
`crates/dragon-syntax/queries/<language>/highlights.scm` and is written for
one precedence rule, the reference Tree-sitter highlighter's: when several
patterns capture the same node, the **last** pattern in the query wins (an
inner node's capture still wins over an outer one's). Queries for related
grammars compose by concatenation (C++ = C + C++ additions; TypeScript =
`ecma` + TypeScript; JavaScript and TSX append JSX). Captures that are not
highlights (`@_helper`, `@spell`, `injection.*`, `local.*`) are never drawn,
and a query may use only predicates the Rust binding evaluates (`#match?`,
`#eq?`, `#any-of?`, ...): a test rejects any other.
**Rationale:** The grammar crates' own queries disagree on precedence (C's
and Python's need the last pattern to win, JSON's the first; TOML's
captured whole pairs as properties, Rust's constant regex never matched).
A first-pattern-wins rule with "specificity tiers" fixed some and broke
others (Python constants as constructors, C method calls as properties,
TOML keys as types). Owning the queries makes highlighting consistent and
regression-tested per language (`dragon-syntax` tests).

## ADR-007: Grammar Set (2026-12-04)
**Decision:** Statically link Rust, TOML, JSON, C, C++ (its own grammar,
no longer C's), Python, JavaScript/JSX, TypeScript, TSX, Go, Bash, YAML,
and Luau (also used for `.lua`), each pinned exactly in the workspace
`Cargo.toml` on `tree-sitter-language` 0.1.7.
**Rationale:** Queries compile lazily on a document's first highlight and
all parsing runs on the syntax worker, so a grammar costs build time and
binary size, never interactive latency or startup time.

## ADR-008: WASM ABI v2 — Async Answers, Memoized Chrome (2026-12-05)
**Decision:** ABI v2 adds imports to v1 (buffer text and edits, selections,
buffers/views, buffer-local keymaps and variables, range overlays, registers,
options, prompts, confirmations, timers) and removes none.
`open_custom_picker`, `ask_input`, and `ask_confirm` return a ticket; the
answer, and every fired timer, reaches the plugin through
`WasmHost::pump()`, which both frontends call once a frame **before** the
Luau host: WASM takes only its own owners' work
(`take_plugin_answers_where`), Luau takes the rest, so neither runtime
loses the other's answers and nothing is left queued to spin the event loop.
`UiProviders` memoizes the statusline and command-line renders on their
exact inputs; every WASM command and `mark_statusline_dirty` clears both.
Host edits take byte offsets and fail on a split character instead of
panicking; `selection_get` reports the drawn cursor and its line's bounds so
per-keystroke plugin commands never copy the whole buffer.
**Rationale:** Interactive plugins (buffer menus, prompts, timers) need
callbacks without blocking the UI thread, and two runtimes share one answer
queue. Memoizing makes an unchanged frame cost ~0.1 µs instead of a WASM call
(~56 µs). `bind_keys` keeps one layer per owner per mode and refuses a layer
naming an unknown command, so a keymap that binds another plugin's command
falls back to a layer without it (`chord-mode`'s `C-x b`).
