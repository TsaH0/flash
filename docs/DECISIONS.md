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

## ADR-014: Performance Budgets as Release-Mode Tests (2026-12-09)
**Status:** Accepted
**Decision:** `apps/flash/tests/budgets.rs` turns the guardrails into six
tests that fail when a limit is exceeded. They measure process CPU time
(`CLOCK_PROCESS_CPUTIME_ID` through rustix; wall-clock time where there is
none) and the test thread's live heap bytes (a counting global allocator),
and hold one lock so no other test's work lands in a sample. Limits are
release-build limits: a debug build skips the tests.

| Test | Limit |
| --- | --- |
| `budget_cold_boot_default_wasm` | minimal core + default WASM plugins + first frame, empty buffer and a 10,000-line Rust file: 15 ms each (target 10 ms) |
| `budget_large_file_1m_lines` | 500 motions and 100 typed characters in a 1,000,000-line buffer, each handled and drawn: p99 200 µs; heap growth 4 MB |
| `budget_large_file_100mb` | a 100 MB file: jumps to its middle and end, and 200 edits there: 1 ms each |
| `budget_500_open_buffers` | switching buffers among 500: p99 200 µs; ranking the buffer picker per typed character: 5 ms |
| `budget_session_leak_cycle` | 200 rounds of owner register → open → edit → undo/redo → split → close → `remove_owner`: 4 KB retained per round after warm-up |
| `budget_highlight_20k_reparse` | an edit in a 20,000-line Rust file, re-parsed incrementally and its window re-highlighted: p95 8 ms |

`FLASH_BUDGETS=report` prints every measurement against its limit; a
failing test prints its table either way.
**Rationale:** The benchmarks in `bench/` record what things cost but
fail nothing, so a regression shows only when someone reads a table.
Process CPU time does not grow when the machine is busy the way wall-clock
time does, which keeps the limits tight without making the tests flaky.
A keystroke here includes drawing its frame, because that is what the
user waits for. The leak budget counts the bytes a round leaves allocated
rather than RSS, which an allocator keeps after a free; what it finds
today (about 20 B a round) is the owner table, whose numbers are never
reused by design.

## ADR-015: Display Layers: Inlays, Folds and Blocks (2026-12-09)
**Status:** Accepted
**Decision:** A document carries `DisplayLayers` (`flash-core/src/display/`):
inlays (virtual text before the grapheme at an offset, with a kind:
`type`, `parameter`, `blame`, `custom`), folds (a byte range whose lines
after the first hide while it is collapsed, with a placeholder after the
first) and blocks (rows of styled virtual text above or below a line).
Each item has an owner; `Editor::remove_owner` removes an owner's items
from every document. Positions follow each commit as markers do: inlays by
their kind's gravity (a parameter name moves with text typed at its
offset), folds by both ends (one whose text is deleted goes), blocks to
their line's start. From them a document derives `DisplayLines`, which
lines are hidden, where fold placeholders go and how many block rows a
line has, rebuilt when the folds or blocks change.

The view's `Layout` (tab expansion, wrapping, the per-line cache) reads
inlays and `DisplayLines` at each sync. Inlays take columns and wrap with
their row; a row cut at an inlay ends before it. When a document has no
hidden line and no block, display rows are text rows and every existing
path runs as before, without allocating. Otherwise view positions (`top`,
`top_row`) count display rows, and scrolling, `j`/`k` (in display space:
over a collapsed fold and past block rows), paging, `z` alignment, jump
labels, the syntax window and the renderer (both wrapped and unwrapped)
skip hidden lines and count block rows. `Layout::to_display` and
`to_buffer` map offsets to (line, display row, column) and back. A cursor
that lands on a hidden line opens the folds hiding it; collapsing a fold
moves cursors on its hidden lines to its first line.

Commands: `fold-toggle`, `fold-close`, `fold-open`, `fold-close-all`,
`fold-open-all`, `fold-selection`, `fold-remove`. Plugins: WASM ABI v2.1
adds `inlay_set`, `inlay_clear_owner`, `fold_add`, `fold_remove`,
`fold_toggle_at`, `fold_clear_owner`, `block_add`, `block_remove`,
`block_clear_owner` (additive: v2 modules load unchanged), wrapped in the
SDK; Luau gets `inlays`, `fold`, `unfold`, `toggle_fold`, `block`,
`unblock`, `clear_display`. Virtual text is one line of at most 512
bytes (control characters drawn as spaces), a block at most 64 rows, a
document at most 100,000 items of a kind.
**Rationale:** The plan this implements described a chain of separate
maps (inlay → fold → tab → wrap → block) synced lazily through the
revision log. Flash already had the tab and wrap stages as `Layout`, with
a cache tuned for long lines and covered by the alloc and budget tests,
so the layers feed that layout instead of replacing it. Items are mapped
eagerly on commit, the way markers are, which keeps their positions valid
for any reader without a sync step. Folds hide whole lines (a fold's
first line shows; its end's line hides): a fold inside a line would put
two buffer lines on one display line, which no current user needs and
every line-indexed path (gutter, diagnostics, decorations) would have to
learn. The property tests (`display/proptests.rs`) check that offset →
display is monotone, that display → offset lands on a char boundary and
returns a shown grapheme to itself, and that random edits keep every item
valid.

## ADR-016: Anchors, Mapped Proposals and Multi-Buffer Undo Groups (2026-12-09)
**Status:** Accepted
**Decision:** Proposals (Stage 12a, DECISIONS 125) gain a mode.
`ProposalMode::Strict`, the default, is unchanged: a proposal commits only
at the revision it was built at. `ProposalMode::MapNonOverlapping` moves a
proposal built at an older revision to the current text when no change
since touched any of its edits (`RevisionLog::map_non_overlapping`, over
`ChangeSet::map_untouched`: nothing deleted over or next to an edit,
nothing inserted at its start or inside it); text inserted or deleted
elsewhere only shifts it. One a change touched is
`ProposeError::Conflict` and changes nothing; one older than the revision
log is `Stale`. A mapped proposal's own selection is dropped (the view's
is mapped through it).

`Editor::propose_batch` takes proposals to several documents and checks
every one (revision or mapping, read-only text and ranges, fit) before
committing any, so it commits all or none. Each commit is one undo step
tagged with an `UndoGroupId` (`history::Node::batch`). `undo` and `redo`
on a step in a group move that step in every document of the group,
refusing while another of them has moved past it; `undo-local` and
`redo-local` move one document alone. The newest 256 groups are
remembered; an older group's steps undo one document at a time.
`Anchor` and `AnchorRange` name a position or range at a revision;
`Document::resolve_anchor` and `resolve_range` map them to the current
text. Plugins: Luau `propose(v, rev, edits, "map")` and `propose_batch`;
WASM ABI v2.1 `buffer_revision`, `propose`, `propose_batch`.
**Rationale:** A formatter or language server that answers a moment
later used to lose its whole result to one typed character anywhere in
the file. Mapping only edits nothing touched keeps the guarantee that a
proposal never overwrites text its author did not see; touching (an
insert right at an edit's edge) counts as a conflict, because which side
the typed text belongs on cannot be known. A rename across files is one
change to the user, so it undoes as one; refusing a group step after
another file moved on keeps undo from discarding work there. The
document's modified flag already follows the history node it was saved
at, so undoing a group back to a saved state clears it without new code.

## ADR-017: Per-Tile Buffer History and One Keymap for Components (2026-12-09)
**Status:** Accepted
**Decision:** Each tile keeps, with its jumplist (Stage 11b-1), the
documents it showed before its current one, newest last, at most 32: a
tile that switches documents remembers the one it left, a closed
document is forgotten. `goto-last-accessed` (`g a` in the default
keymap and `helix-mode`, normal and select) shows the most recent other
one, so pressing it again returns. A split starts with a copy of its
tile's jumplist (new markers for each entry, same position) and buffer
history; after that the two tiles' lists change on their own.

Pickers, prompts, completion, questions, compilation and terminal panes
already resolve keys through the one keymap as modes (`picker`,
`prompt`, …), with the same tries, pending sequences, owner layers and
`remove_owner` cleanup as the editing modes; panels and floats take
view-local layers (`set_local_keymap`, `bind_local`). So plugins rebind
picker and prompt navigation with `bind_key`/`bind` today, and a test now
pins that their bindings leave with them. No separate `KeyScope` type
was added.
**Rationale:** The plan this follows asked to move the jumplist into
each view, but it was already per tile; what was missing was a split
inheriting it and a per-tile "previous buffer". The scoped-keymap
refactor it described exists in substance as modes plus local layers;
renaming that to scopes would churn every config and plugin without
adding a capability.

## ADR-018: Multibuffers as Projected Scratch Buffers (2026-12-09)
**Status:** Accepted
**Decision:** A multibuffer is a scratch document whose text is its
excerpts' contents, each followed by one separator line break
(`crate::multibuffer`: `route`, `join`, `diff`). Views do not gain a
second kind of target: every view, motion, selection, search, renderer
and plugin API keeps working on it unchanged. Each excerpt is whole lines
of a source document, mapped through that document's revision log
(start inclusive, end exclusive unless it reaches a text without a final
line break); a span touching one of the same document's widens it.

- Each separator is covered by a read-only marker (namespace
  `multibuffer`), so the document's own commit check refuses any edit
  that would join or cross excerpts, by any path (`ReadOnlyRange`).
- At the end of every operation (`flush_events`, before and after
  subscribers) the multibuffer's change sets since it was last in step
  are routed to their excerpts and committed to the sources through
  `propose_batch` (strict): one undo group, so undo in any source undoes
  every file, and the multibuffer follows. Undo in the multibuffer
  commits the inverse to the sources the same way.
- A source edited elsewhere, an edit past the last separator, a failed
  proposal (a read-only source) or a changed excerpt list sets the
  multibuffer's text from its sources (smallest replacement; sources
  win), then its separators and its header blocks (`file:line`, ADR-015
  blocks) anew.
- `ExcerptSource::Path` loads a file not open in the background
  (`Place::Background`: a view off screen); the excerpt shows once it is.
  Plugins excerpt open buffers only, as they may not open files that way.
- `picker-multibuffer` (`A-e` in pickers; the `pickers` plugin binds it
  too) turns the rows' places (search matches, references, diagnostics)
  into excerpts with a line of context; `multibuffer-goto-source` (`ret`
  in a multibuffer, a local binding its owner may override) shows a
  line's source.
- Luau `multibuffer`, `excerpt`, `clear_multibuffer`, `show_multibuffer`;
  WASM ABI v2.1 `multibuffer_create`, `multibuffer_push`,
  `multibuffer_clear`, `multibuffer_show`. A multibuffer goes with its
  owner, or when its buffer closes; excerpts of a closed document go.
**Rationale:** Routing through a projected document reuses the whole
editing core instead of teaching every view path a second buffer kind,
and the read-only separators give the plan's refusal of a
boundary-crossing edit at commit time for free. Edits in the multibuffer
are recorded in its own history as well as the sources' (each source step
is one keystroke's); a change made elsewhere and shown there is too, so
undo in the multibuffer undoes what it last showed. Each source is saved
on its own; the multibuffer itself has no file.

## ADR-019: One Typed Service Registry and Capability Gate for Every Runtime (2026-12-09)
**Status:** Accepted
**Decision:** Services between plugins live in one registry in the core
(`crates/flash-core/src/service/`), whatever runtime provides or calls
them. A service is a name, a `(major, minor)` version, its provider's
owner and typed methods (`MethodSchema`: parameter and result
`ValueType`s, how many are required, variadic, asynchronous, an optional
`Capability`). A provider is a `ServiceHandler` (`Send + Sync`); values
are `ServiceValue`s (null, bool, int, float, bytes, string, list, map,
and view, document, panel, marker and revision handles).

- `Editor::call_service(service, major, method, args)` is the one way
  in. In order: the service and method exist and the major version
  matches; the arguments fit the method's types and are at most 32 deep;
  at most 16 calls are in progress (a guard restores the count, also on
  a panic); the method's static capability, and the provider's dynamic
  one for these arguments, are checked against the **caller's** grants
  (the owner acting), refusing with the same message a frontend gives;
  then the provider runs as itself (`acting_as`, panic-safe). The result
  is checked too: its depth, its type, and that only an asynchronous
  method answers later (`ServiceOutcome::Pending(IoTicket)`).
- The registry holds at most 512 services; names of 1 to 64 bytes;
  `core.` is reserved to the core; a name is its provider's until the
  provider withdraws it or its owner is removed (`remove_owner`), so an
  unload withdraws every service of the plugin. Handles are generational
  IDs: one kept past its document resolves to nothing.
- The core provides `core.buffer` (`focused`, `text`, `revision`, `len`,
  `path`, `propose`, `propose_batch`: ADR-016's proposals), `core.fs`
  (`read`, `write`, `list`) and `core.proc` (`run`). The last two queue
  the request the runtimes' own file and process calls queue and answer
  `Pending`; the answer comes as those calls' answers do.
- The grant checks behind `fs.*:`/`run:` (canonical paths, symlinks
  resolved; program names, paths and `run:<dir>/`) moved from the
  terminal app to `flash_core::grant`, and the frontends hand the core
  their places (`Editor::set_plugin_places`). `Editor::gate_plugin_io`
  then checks a module's `fs_read`, `fs_write`, `fs_list` and
  `run_process` before they reach any frontend, answering a refusal
  itself, so both frontends refuse the same requests. The frontends'
  workers keep their own checks.
- Luau: `ed:provide` also registers a `LuauServiceBridge` (methods
  variadic, untyped; an optional version argument). `ed:service` returns
  the Luau table for a Luau provider, as before (copying wrappers, any
  key types, several results), and otherwise a frozen table of proxies
  calling `call_service` as the calling plugin. A name another runtime
  holds cannot be provided; one the registry refuses stays among Luau
  plugins, as it was.
- WASM ABI v2.1, additive: `service_register`, `service_discover`,
  `service_list`, `service_call`, and the guest export
  `flash_service_invoke`, served by a `WasmServiceBridge` on the
  module's persistent instance under the command fuel budget. Values
  are JSON with tags for what JSON lacks (`$bytes`, `$view`, `$doc`,
  `$rev`, `$map`). The SDK's `service` module wraps them.
- A provider's effects (a changed buffer, a request queued) reach the
  caller through `note_service_effects` / `take_service_effects`.
**Rationale:** A service is the narrowest cross-plugin contract: the
core checks it once, the same way for every runtime, instead of each
runtime re-deriving types and grants. Checking the caller's grants
before running the provider as itself keeps grants from being lent or
borrowed: a provider with `fs.read` cannot read for a caller without
it unless it chooses to, by declaring no capability for that method.
Bridges hold only an ID; the runtimes' objects (a Luau VM, a module
instance) stay in thread-local tables keyed by it, so a handler is
`Send + Sync` and a withdrawn provider is a missed lookup, not a
dangling reference. `service_dispatch` in `apps/flash/tests/budgets.rs`
bounds a call's cost: p99 under 10 µs for a core service and under
50 µs through a Luau or WASM provider (about 1.5, 5 and 3.5 µs measured).
Asynchronous answers to a Luau caller are not yet awaited in a task:
the proxy returns `{ticket = n}` and Luau plugins keep their own file
and process calls.

## ADR-020: Declarative Plugin UI Surfaces (2026-12-09)
**Status:** Accepted
**Decision:** A plugin can describe what a panel shows as a tree of
widgets, and the core lays it out, draws it and answers keys on it; the
plugin hears what happened as events. Panels of panes stay as they were.

- `crates/flash-core/src/ui/`: `UiNode` is `Row`/`Column` (`gap`,
  children), `Text` (`StatusSpan`s, `wrap`), `List` (`id`, `ListItem`s
  with a plugin `key`, spans and an optional `action_id`; `selected`,
  `scroll`), `Table` (`id`, headers, `TableRow`s, `selected`), `Badge`
  (label, theme scope), `Divider` (title), `Progress` (fraction, label),
  `Input` (`id`, value, placeholder, `focused`) and `Spacer` (`flex`). A
  tree nests at most 32 levels and holds at most 4,096 nodes, items and
  rows (64 spans a text, 1 MiB of text), checked without recursion;
  `UiNode::from_value` parses a service value and stops as soon as a
  bound is passed.
- `ui::layout(tree, rect, focused)` is pure: fixed children take their
  natural size, flexible ones (spacers by weight; lists, tables and
  flexible containers; dividers, progress bars and inputs across a row)
  share the rest; arithmetic saturates and every draw operation lies in
  the rectangle, whatever its size. It returns `DrawOp`s (`Fill`, `Text`,
  `Repeat`) in symbolic `Role`s plus a span's own style, and the cursor
  of the focused input. A list or table scrolls as little as keeps its
  selection in view.
- A panel holds either views (as before) or a `UiSurface` (owner, tree,
  revision, focused widget). A surface panel has one view-less pane, the
  content rectangle, laid out as any float or dock. Its layout is
  memoized on `(rectangle, revision)`: a frame of an unchanged surface
  costs a comparison. `PanelShown` gained `surface: Option<&UiLayout>`;
  `remove_owner` closes the owner's surfaces with its other panels.
- Keys: a focused surface (`Editor::focus_surface`) puts input in the new
  built-in `surface` mode (`ModeId::SURFACE`, index 9), bound in
  `[keys.surface]` to `ui-*` commands (select next/previous/first/last,
  page, activate, focus next/previous widget, backspace, escape). The
  core moves a selection and edits an input itself; an unbound printable
  key types into a focused input, any other goes to the owner as a `key`
  event; `esc` closes a float (`closed`) and gives a dock's keys back. A
  view taking the focus takes the keys back too.
- Events: `UiEvent` (`Select`, `Activate`, `InputChanged`,
  `InputSubmit`, `Key`, `Closed`) is sent as the plugin event `core.ui`
  (JSON `{panel, type, widget?, key?, index?, value?, action?}`, `panel`
  the panel's number) through the existing hooks, scoped to the owner
  (`emit_plugin_event_to`): delivery skips every other owner's hooks.
  Plugins cannot spoof it: their own events are named `<plugin>:<name>`.
  Luau hooks get the panel as its handle; panels now compare with `==`
  and give `p.id`. A module's optional export `flash_on_ui(ptr, len)`
  gets each event's JSON, under the command fuel budget.
- `core.ui` (in the ADR-019 registry): `open_surface(spec) -> panel`,
  `update_surface(panel, tree) -> bool`, `close_surface(panel) -> bool`,
  `focus_surface(panel) -> bool`, the surface the caller's. A panel
  crosses into modules as `{"$panel": n}`, and an integer is taken where
  a panel is expected (as for revisions). The SDK adds `Value::Panel`
  and a `ui` module (wrappers, builders, `event`).
- Rendering is `flash-term`'s `draw_surface`, which the GUI's grid
  shares: the surface over the float's `ui.popup` (a dock's `ui.text`),
  roles in `ui.popup.selected`, `ui.panel.title`, `ui.panel.border`,
  `ui.panel.footer`, `ui.input`/`ui.progress` if the theme has them, and
  a badge in its scope's style, reversed when that sets no background.
  The frame and title are the panel's, as for every float and dock.
- Luau tasks await pending service answers (closing ADR-019's gap): a
  proxy method that answers `Pending(ticket)` inside a task yields the
  task on the core's ticket and resumes it with the answer.
**Rationale:** Sending a tree and getting events back keeps layout,
clipping, scrolling and theming in one place, the same for every
runtime and frontend, and keeps a plugin's code to what it shows and
what it does on a choice. Layout is pure and memoized, so a frame costs
nothing until the tree or the panel changes. Keys stay keymap-driven
(PLAN 2.11): `[keys.surface]` is rebindable like any mode. Scoped
delivery through the existing hooks needed no new queue and keeps one
plugin's choices from another. `budget_ui_surface_render` bounds it: a
100-row list's layout p99 under 250 µs, an update laid out and drawn into
a 120×40 frame under 1 ms, an unchanged surface's layout under 5 µs
(about 44 µs, 280 µs and 0.2 µs measured).
A tree through a call nests at most 15 levels, as a value nests at most
32 and each level is a map and a list; floats do not take a size yet.

## ADR-021: Semantic Tokens, Folding Ranges, Linked Editing and Plugin Language Data (2026-12-10)
**Status:** Accepted
**Decision:** What a language server knows about a document beyond its
grammar (what each name means, where the text folds, which ranges are
the same name) is asked for off the editor thread and kept in the
document as layers that follow every edit. A plugin can supply the
same data through the `core.language` service.

- **Client (`flash-lsp`).** The client advertises `semanticTokens`
  (full, with delta; the standard types and modifiers; `relative`
  format), `foldingRange` (`lineFoldingOnly: false`, `collapsedText`) and
  `linkedEditingRange`. What a server offers arrives as
  `LspEvent::Features` (`ServerFeatures`: the token legend, delta
  support, folding, linked editing). Token answers are decoded on the
  manager thread from the last full answer plus each delta's edits (the
  manager keeps the `resultId` and the data per document; an error
  clears them, so the next request is full). Each reply carries the
  revision its request was made at. At most 500,000 tokens and 20,000
  ranges are kept per answer. A background call (tokens, folds, linked
  ranges) replaces only a queued call of the same kind for the same
  document.
- **Requests (core).** After the server offers them, the editor asks for
  tokens and folding ranges, and asks again 150 ms after typing pauses
  (`REFRESH_DELAY`, driven by `Editor::deadline`/`tick_at`, since the
  core has no clock). Linked ranges are asked for after each key typed in
  insert mode with one cursor.
- **Semantic layer (`flash-core/src/semantic.rs`).** A document keeps
  semantic spans per source: the server's, then each plugin's in the
  order they first pushed. A later source is drawn over an earlier one,
  and all of them over the Tree-sitter captures (whose own precedence,
  ADR-006, is unchanged). Every commit maps the spans through its change
  set, as markers are mapped:
  - A span never grows at its edges, and one whose text went goes.
  - An answer for an older revision is mapped forward through the
    revision log before it is installed, and refused once the log no
    longer reaches it.
  - So highlights stay put while a newer answer is on its way, with no
    flicker.
  - Spans are stored in chunks of 256, each with a shift applied lazily:
    a keystroke rewrites the chunks it touches and adds a delta to the
    rest. With one source, no merged copy is kept.
- **Scopes.** A token type becomes a theme scope under `syntax.`, on
  the hierarchy the Tree-sitter captures use:
  - `method` → `syntax.function.method`, `parameter` →
    `syntax.variable.parameter`, `struct` → `syntax.type.struct`; any
    other type `t` → `syntax.t`.
  - `defaultLibrary`, `readonly`, `mutable` and `async` refine the scope
    (`.builtin`, `.readonly`, …), which falls back to its nearest prefix
    the theme styles.
  - `deprecated` and `unsafe` are drawn over the token's style in
    `syntax.deprecated` (strike by default) and `syntax.unsafe`
    (underline).
  - The renderer patches a span's style over the Tree-sitter one, so what
    a semantic scope leaves unset keeps the grammar's colour.
- **Folding ranges** are kept per source, with their collapsed text,
  and follow commits (sorted by start: those after an edit only shift).
  They are candidates, not folds (ADR-015). The fold commands turn them
  into folds of the display:
  - `fold-close`, `fold-open` and `fold-toggle` act on the innermost
    fold or range over the cursor line.
  - `fold-close-all`, `fold-open-all` and the new `fold-toggle-all` act
    on every one; `fold-selection` is as before.
  - A fold made from a range belongs to a core owner (`folding-ranges`)
    and goes when opened; a user's own fold is opened, not removed.
  - A closed fold shows the range's text as ` {text} `, or the default
    placeholder.
  - Keys: `helix-mode` binds `z c`/`z o`/`z a`/`z f`/`z C`/`z O`/`z A`
    (`z z` still centres); `neovim-mode` binds `z c`/`z o`/`z a`/`z f`/
    `z M`/`z R`, and `z f` in visual mode.
- **Linked editing.** An answer is checked before anything is written:
  - The range holding the cursor is mapped forward and must still
    match the server's word pattern (a space typed ends it). The other
    ranges whose text differs are then replaced with it, through
    `Editor::propose` in `MapNonOverlapping` mode (ADR-016) against the
    answer's revision.
  - An answer whose other ranges changed since is refused whole, so a
    late answer never writes over newer text.
  - The mirror is one more edit, undone on its own.
- **`core.language`** (in the ADR-019 registry, callable from Luau and
  WASM):
  - `set_semantic(doc, [[start, end, type, modifiers?]], revision?)`,
    `set_folds(doc, [[start, end, text?]], revision?)` and
    `set_inlays(doc, [[offset, text, kind?]], revision?)` replace the
    caller's own data in that buffer and return how many were kept.
  - `clear_semantic`, `clear_folds`, `clear_inlays` and `clear` remove
    it.
  - Offsets at an older revision are mapped forward. Everything is the
    caller's, and goes when it unloads (`remove_owner`).
**Rationale:**
- Layers that are mapped on commit, like markers, make a slow or late
  server harmless: what is drawn is always consistent with the text, and
  a stale answer is either moved forward exactly or refused.
- Keeping them beside the Tree-sitter highlights, rather than merged
  into them, leaves ADR-006's precedence and the syntax worker alone.
- Ranges as candidates, folded only on request, keep the display's folds
  (ADR-015) the user's.
- Routing mirrored edits through mapped proposals gives linked editing
  ADR-016's guarantee for free.
- One service for plugins means a Tree-sitter-based folding plugin, a
  linter's highlights and a server's look and behave the same.

`budget_semantic_layer` measures 52,000 spans and 4,000 folding ranges
on a 20,000-line file that Tree-sitter has highlighted:

| Measurement | Measured | Limit |
| --- | ---: | ---: |
| Frame p99 | about 110–140 µs | the Tree-sitter-only frame's p99 × 1.25 + 100 µs |
| Frame p50 | 72–89 µs (68–86 µs without spans) | — |
| Keystroke commit p95 | about 7 µs (3 µs without) | twice the baseline + 20 µs |
| Applying the 52,000 spans | about 4 ms | 40 ms |

The first, unchunked layer cost 160 µs per keystroke here; the budget is
what caught it.
