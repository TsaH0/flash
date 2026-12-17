# Flash Architectural Decisions

## ADR-001: Microkernel Core with Zero Hardcoded Editing Paradigm
**Decision:** `flash-core` implements only minimal insert-mode typing, rope
transactions, selections, layout/panels, and owner-scoped registries. All modal
keymap policies, picker commands, quickfix UI, statusline, and command-line
appearance are supplied by WebAssembly plugins.
**Rationale:** Separating mechanism from policy lets users replace editing
workflows without forking the binary. Owner-scoped registrations let Flash
remove a plugin's contributions when it unloads.

## ADR-002: Dual Plugin Runtime — WebAssembly + Luau
**Decision:** Ship `flash-wasm` (WebAssembly via `wasmi`) as the primary
feature runtime alongside `flash-plugin` (Luau via `mlua`) for quick scripts.
**Rationale:**
- **WASM** gives language independence (Rust, Zig, C, Go, AssemblyScript),
  near-native deterministic performance, binary distribution, and strict memory
  sandboxing with fuel metering.
- **Luau** gives zero-compile instant iteration for `init.luau` and small
  personal workflows.
Both runtimes target the exact same `flash-core` registries and interoperate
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
`flash-core`, rendered natively by `flash-term` and `flash-gui`.
**Rationale:** A WASM provider can describe chrome without managing terminal
escape codes or GPU drawing. Luau plugins can contribute statusline segments
without replacing the layout provider.

## ADR-005: Off-Thread Heavy Work
**Decision:** Tree-sitter parsing (`flash-syntax`), LSP (`flash-lsp`), SIMD
fuzzy matching (`flash-pick`), file walking, and shell/compile runners stay on
workers that deliver results back to the frontend's event loop.
**Rationale:** The frontend can continue handling input while those tasks run.

## ADR-006: Flash-Owned Highlight Queries, Last Pattern Wins
**Decision:** Every grammar's highlight query lives in
`crates/flash-syntax/queries/<language>/highlights.scm` and is written for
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
regression-tested per language (`flash-syntax` tests).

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
**Decision:** `flash --export-plugins` writes, besides the Luau plugins,
the bundled WASM plugins' **sources** to `~/.config/flash/wasm-src/`: a
standalone cargo workspace (each plugin crate, `flash-wasm-sdk` without
workspace inheritance, the lock file, `build.sh`, a README). It installs no
`.wasm`. `build.sh <plugin>` builds the named plugins and copies each to
`~/.config/flash/wasm/<plugin>.wasm`, the existing override path, so
`:wasm-reload <plugin>` picks it up without rebuilding Flash. Like the Luau
export, a folder or file already there is kept.
**Rationale:** A user changes a plugin by editing source, which a `.wasm`
cannot offer. Copying every compiled module into the override folder would
make each one shadow its embedded copy forever, freezing all plugins at the
exported version after any Flash update, and would cost the embedded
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

## ADR-011: One Look for the Picker and the Command Line (2026-12-05)
**Status:** Accepted
**Decision:** The picker and the command line have one look in every
frontend, Helix's: the picker is the bordered box with a `> ` query, its
results and a preview beside them. The command line is the prompt on the
bottom row with its suggestions in a menu right above it. The options
`cmdline-style` (auto, noice, flow, classic, zed, minimal),
`cmdline-position` and `picker-style` (classic, zed) are removed, with
`CmdlineStyle`, `CmdlinePosition`, `PickerStyle` and `PickerFrame::zed`. The
`cmdline` plugin's `:cmdline-theme` presets are removed too. A
`CmdlineProvider` plugin customizes the one look: the menu's border, title,
footer and accent, the prompt's prefix and placeholder, the rows shown.
Its `style` and `position` fields are gone, and old plugins that still send
them are not refused: unknown fields are ignored. `cmdline-border` stays and
now sets the menu's border.
The GUI no longer draws its own floating picker and command palette. It draws
the grid's, in its font, with box-drawing cells as solid lines so borders
have no gaps between its taller rows.
**Rationale:** Six command-line and two picker variants were drawn twice
(terminal and GUI), each with its own layout bugs to keep fixed, while
plugin-first design puts customization in plugins, not core option enums.
One look drawn once in `flash-term` keeps the frontends identical, and the
GUI does less per frame.

## ADR-012: Agent and Mail Bundled Plugins Off by Default (2026-12-06)
**Status:** Accepted
**Decision:** The bundled `agent` and `mail` plugins are not registered
unless the user's `config.toml` lists them in `[plugins] enabled = [...]`.
The list sits beside `[plugins] disabled = [...]`, only the user's config
may set it, and a name in both stays off. The app names these plugins
(`bundled::OFF_BY_DEFAULT`) and core answers `plugin_disabled` for both
lists, so startup registration and `:plugin-list` agree.
**Rationale:** Both reach outside the editor (an agent's program, mail
programs) and do nothing until granted. Left on, they only take `space a`,
`space i` and `space I` and their commands from users who never set them
up. Turning one on is one config line, next to the grants it needs anyway.

## ADR-013: Notebooks: Plugin-Written Saves, Off by Default, Own Terminals (2026-12-06)
**Status:** Accepted
**Decision:**
- *Save claims.* `Editor::claim_saves(doc, owner, filter)` lets a plugin
  write a document's saves: every save path (`:w`, `:wq`, save-all, a
  quit's save, the TUI's async save and the synchronous request) asks
  `save_text`, which runs the owner's filter as that owner and writes what
  it returns, or fails the save with its error, writing nothing. A claim
  is replaced by another owner's, released with `release_saves`, and gone
  when its owner is removed or the document closes. WASM reaches it with
  the `claim_saves` / `release_saves` imports and a `flash_on_save(doc_id)
  -> i64` export; Luau reads it with `ed:saves_claimed(v)`, and the format
  plugin neither formats such a buffer on save nor with `format`.
- *Off by default.* The `jupyter` and `colab` WASM plugins are bundled but
  boot only when `[plugins] enabled` names them (as ADR-012), or with
  `:wasm-load`. They boot after the keymaps and bind their own keys.
- *Own terminals only.* The WASM `terminal_send` import writes only to a
  terminal its plugin opened (`owns_terminal`), as Luau's terminals do.
- *Global variables reach the statusline in its context.*
  `StatuslineContext::vars` carries the editor's global plugin variables,
  which a provider cannot read with `get_global_var` while rendering.
**Rationale:** A notebook shown as `# %%` cells is not its file's form:
without a claim, any save (a quit's, save-all, another plugin's) would
write the cells over the JSON. One core hook, asked by every save path,
covers them all; a plugin-side `save` override would miss the ones that do
not go through the command. Format-on-save was first turned off per buffer
by jupyter, but the format plugin loads lazily, on the first save, so its
option did not exist yet and the first save ran ruff on the cells under
the `.ipynb` name; asking whether the saves are claimed needs no ordering.
With both notebook plugins on, the default WASM boot was 12-13 ms against
the 10 ms budget; lazy wasmi translation was tried and rejected, so they
stay off until asked for. `terminal_send` could otherwise type into the
user's own shell, past the plugin's `run:` grants. The statusline memo is
keyed on its context, so variables in the context keep an unchanged frame
free of WASM calls and make a changed one render again.

## ADR-014: The Flash 2.0 Look, Set by Plugins as Data (2026-12-12)
**Status:** Accepted
**Decision:** Flash's default look in the terminal and the GUI is the
Flash 2.0 look: a mode-line over an echo area, the command line and the
pickers as a minibuffer at the bottom of the screen, `space e` as a
full-screen three-column explorer, and its own colors. No menu bar or tool
bar. Every part comes from a bundled plugin, and the previous look is one
command away:
- *Mode-line and echo area.* The `statusline` plugin's default theme is
  `flash2` (`-UUU:**-  <N>  main.rs   L12 C4   (Rust Flymake[1 2])`, in the
  theme's `ui.statusline`). It turns the new `echo-area` option on, which
  gives the prompt and the editor's messages (else the diagnostic under the
  cursor) the last row, the status line the row above. `:statusline-theme
  flash` brings the previous status line back and the echo area off.
- *Minibuffer.* `CmdlineAppearance::layout = "minibuffer"` puts the prompt
  above its suggestions at the bottom; the `cmdline` plugin sets it with a
  prompt per kind (`:` for a command, `I-search: `, `Find file: `). `:cmdline-look
  menu` brings ADR-011's menu back.
- *Pickers.* A plugin sets the pickers' look with `set_picker_appearance`:
  plain data (layout `box` or `minibuffer`, the prompt per picker title,
  the row marker, where the count goes, the rows, the preview), read when
  a picker pages and draws, so neither calls a plugin. The `pickers`
  plugin sets the minibuffer (the count, then `Find file: `, the rows
  under it, the mode-line above them and the preview above that).
  `:picker-look box` brings ADR-011's box back.
- *Explorer.* A new panel kind, `full`, covers the text area with no
  frame: title and header on its first row, footer on its last. The
  explorer uses it with 1:4:3 columns and directories in
  `ui.directory`.
- *Colors.* The bundled `flash2-theme` plugin sets its colors as a plugin
  *base* layer (`set_base_theme`, Luau `ed:theme(t, {base = true})`), which
  ranks over Flash's defaults and under the `theme` preset, the other
  plugin layers and the user's `[theme]`. `:theme <preset>` still changes
  the colors; `:flash2-theme off` takes the layer away.
- *Plugin option defaults.* `set_option_default` (Luau `ed:set_default`)
  sets a plugin's default for an option: over the option's own, under the
  user's config and `:set`, the latest plugin's winning, removed with its
  plugin. Not for a user-only option.
- *GUI.* The GUI draws the same grid. Its flat status bar (no badge
  fills, a hairline above) applies only to the previous look's status
  line on the last row.

**Rationale:** One minimal look everywhere, as the default, with every part
a plugin. Plugins describe the look and the core draws it, as for the status line: a plugin drawing each cell
itself would call WASM on every picker key, against the rule that an
unchanged frame makes no WASM call. A base theme layer lets a look plugin
be on by default without hiding `:theme` and presets, which a plugin
layer would. A plugin default rather than `set_option` keeps the user's
`echo-area` in the config winning, since the config loads before the WASM
plugins boot. The extra bundled plugin adds about 0.8 ms to the default
WASM boot, which was already about 11 ms against the 10 ms budget
(measured 2026-12-12).

## ADR-015: Modal Keymaps as Plugins, on General Host Imports (2026-12-16)
**Status:** Accepted
**Decision:** `neovim-mode` carries its whole editing language in its WASM
module: counts, operators, motions, objects, registers, `.`, the `:`
language and Vim's patterns. The kernel gains no Vim command. What the
plugin could not do from outside became general:
- *Keys.* A command may take the next key (`read_key`) or a line
  (`read_line`) within the key that ends it, so macros replay them.
  A keymap can have its keys hide what other plugins bind under or before
  them (`whole_keys`): `space q` quits at once though another plugin binds
  `space q b`.
- *Text.* Several edits are one transaction with the selection after it
  (`buffer_edit`); a command can say what undoing it selects
  (`change_origin_set`).
- *Language.* A plugin may read `:` lines first and translate typed search
  patterns. Both are owned registrations that end with the plugin.
- *A cursor-only normal mode.* The `normal-selection` option.
- *Format.* What passes with every key is packed words, not JSON: parsing
  JSON in the interpreter cost more than the rest of a key.
- *Budget.* A command's fuel grows with the focused document's size and
  the number of selections, to a fixed cap. A flat budget either stopped
  `:%s` on a large file or let a runaway command hold a small one.
- *Boot.* The startup modules are compiled on a thread each, and loaded in
  order on the main one.

**Rationale:** Behavior is checked against Neovim itself: a script records
what it does with each case, and a test types the same keys into Flash. The
differences kept on purpose are listed there with reasons, and the test
fails when one stops being a difference.

Boot had grown past its 10 ms budget (14-16 ms for the default plugins,
nearly all translation to the interpreter's code); in parallel it is 8-9 ms.
Lazy translation halves the load too, but moves 4 ms into the first key.
`neovim-mode` is built for size like the other plugins: built for speed it is
half as large again and takes longer to load, for about the same time per key.

**Limits:** `:normal` over a range, and `:g` with it, cost more than linear
time in the number of lines (under a second for 4,000, over a minute for
50,000), as each replay joins one undo step. Folds, spelling and window
sizes need kernel features that do not exist yet; their keys say so.
