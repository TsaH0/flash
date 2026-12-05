# Dragon Architectural Decisions

## ADR-001: Microkernel Core with Zero Hardcoded Editing Paradigm
**Decision:** `dragon-core` implements only minimal insert-mode typing, rope
transactions, selections, layout/panels, and owner-scoped registries. All modal
keymap policies, picker commands, quickfix UI, statusline, and command-line
appearance are supplied by WebAssembly plugins.
**Rationale:** Separating mechanism from policy lets users replace editing
workflows without forking the binary. Owner-scoped registrations let Dragon
remove a plugin's contributions when it unloads.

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
**Rationale:** Reusing an instance avoids compilation on every callback.
Fuel bounds guest instructions, not time spent in host calls. See the
[recorded benchmarks](../bench/results/README.md) for measured costs.

## ADR-004: Plugin-Owned Statusline & Command Line Providers
**Decision:** Expose `Editor::set_statusline_provider` (3-zone styled
`StatuslineLayout`) and `Editor::set_cmdline_provider` (`CmdlineAppearance`) in
`dragon-core`, rendered natively by `dragon-term` and `dragon-gui`.
**Rationale:** A WASM provider can describe chrome without managing terminal
escape codes or GPU drawing. Luau plugins can contribute statusline segments
without replacing the layout provider.

## ADR-005: Off-Thread Heavy Work
**Decision:** Tree-sitter parsing (`dragon-syntax`), LSP (`dragon-lsp`), SIMD
fuzzy matching (`dragon-pick`), file walking, and shell/compile runners stay on
workers that deliver results back to the frontend's event loop.
**Rationale:** The frontend can continue handling input while those tasks run.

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
parsing runs on the syntax worker, so loading more grammars primarily
increases build time and binary size rather than adding synchronous startup
work.

## ADR-008: WASM ABI v2 — Async Answers, Memoized Chrome (2026-12-05)
**Decision:** ABI v2 adds imports to v1 (buffer text and edits, selections,
buffers/views, buffer-local keymaps and variables, range overlays, registers,
options, prompts, confirmations, timers) and removes none.
`open_custom_picker`, `ask_input`, and `ask_confirm` return a ticket; the
answer, and every fired timer, reaches the plugin through
`WasmHost::pump()`, which both frontends call in their event loops **before**
the Luau host: WASM takes only its own owners' work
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

## ADR-009: Exported WASM Plugin Sources, Not Binaries (2026-12-05)
**Decision:** `dragon --export-plugins` writes, besides the Luau plugins,
the bundled WASM plugins' **sources** to `~/.config/dragon/wasm-src/`: a
standalone cargo workspace (each plugin crate, `dragon-wasm-sdk` without
workspace inheritance, the lock file, `build.sh`, a README). It installs no
`.wasm`. `build.sh <plugin>` builds the named plugins and copies each to
`~/.config/dragon/wasm/<plugin>.wasm`, the existing override path, so
`:wasm-reload <plugin>` picks it up without rebuilding Dragon. Like the Luau
export, a folder or file already there is kept.
**Rationale:** A user changes a plugin by editing source, which a `.wasm`
cannot offer. Copying every compiled module into the override folder would
make each one shadow its embedded copy forever, freezing all plugins at the
exported version after any Dragon update, and would cost the embedded
`quickfix` its key delegation. Only the plugins a user builds become
overrides.

## ADR-010: Labeled Char Finds, flash.nvim Style (2026-12-05)
**Decision:** The core adds `find-next-char-labeled`, `find-till-char-labeled`,
`find-prev-char-labeled` and `till-prev-char-labeled`, and helix-mode binds
them to `A-f A-t A-F A-T` (its `f t F T` stay the plain finds). Each jumps exactly as its plain find (count, `t`'s
adjacent-match skip, every cursor), then puts one letter on each further
match of the char on screen in its direction. A letter selects as the find
would have to that match, from the cursor before the find; Esc drops the
labels; any other key drops them and acts as usual, so `f x d` still
deletes. The letters are flash.nvim's order without `h j k l i a r d c y f
t` (14 left), which keep their meaning after a find. The plain finds are
unchanged for other keymaps.
**Amended (2026-12-05):** helix-mode first bound the labeled finds to `f t
F T`. A label letter takes the next key, and most of the 14 letters are
everyday helix keys (`g` goto, `w e b` words, `u` undo, `p` paste, `x`, `v`,
`n`), so `f x g r` jumped to a label instead of listing references. Labels
are opt-in on their own keys instead, as flash.nvim's char mode ships with
jump labels off. `g f` was not used: it is `goto-file`.
**Rationale:** The labels reuse the core's jump-label wait and drawing
(`goto-word`), which both frontends render, so no plugin ABI is needed. The
scan for matches is bounded to the lines on screen and skips text hidden
sideways, so a find costs no more than before on a large file.
