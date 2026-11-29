# Stage 13a — Plugin core and the Yazi-style explorer: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give Luau plugins panels, local keys, scratch buffers, tasks, files and opening files under narrow grants, and ship a Yazi-style explorer on `space e` built only on that API.

**Architecture:** `flash-core` gains pure data and layout: scratch documents, buffer/pane-local key layers, panels (float groups and docks) laid out in Rust, hook filters, plugin I/O requests, scoped grants. `flash-plugin` gains the Luau surface: a sampled interrupt, a frozen shared event table, tasks as coroutines with a repointed handle, packages with `require` and manifests. `apps/flash` does the I/O (a file worker), bundles plugins compiled into the binary, and resumes tasks. `flash-term` draws panels.

**Tech Stack:** Rust (workspace edition and MSRV as `Cargo.toml`), mlua `=0.12.1` with Luau, crossterm, `toml` (already a `flash-core` dependency).

**Spec:** `docs/superpowers/specs/2026-11-29-plugin-platform-design.md` (approved 2026-11-29). Its section numbers are cited as §n.

**Gates:** two halves, each ending in a stage report and the owner's approval before the next (as 11b and 11c were split):
- **13a-1, the primitives:** Tasks 1–3, on branch `stage-13a-1`.
- **13a-2, I/O and the explorer:** Tasks 4–7, on branch `stage-13a-2`.

One local commit per task (PLAN §3, DECISIONS D2), no AI trailer (owner). DECISIONS entries continue at **154**.

## Global Constraints

- `#![forbid(unsafe_code)]` stays in every crate.
- No new dependency without a line in the stage report saying why (PLAN §3.7). None is expected; `toml` is used from `flash-plugin` only if added there with that line, otherwise manifests are parsed in `apps/flash`.
- `flash-core` does no I/O (no filesystem, no clock reads beyond the given `Timestamp`, no processes).
- No Luau on the per-key path of ordinary typing; a key in a view with no local layers costs what it does today.
- Every host function is bounded (12c rule): at most 1,048,576 array entries, 1 MiB of text per call, as today.
- Ownership: every new registration (panel, local layer, scratch buffer, task, timer, pending I/O) is tagged with its owner and removed by `Editor::remove_owner` / `Host::unload`.
- Limits (spec values, *(call)* where the spec marks them): task resumes ≤ **2 ms per frame** together; ≤ **64** live tasks and ≤ **32** outstanding requests per plugin; listing ≤ **100,000** entries; read ≤ **10 MiB**; copy ≤ **100,000** entries and **1 GiB**; interrupt reads the clock every **256** safepoints.
- Default grants (owner): bundled `explorer` gets `fs.read:~`, `fs.write:~`, `fs.trash:~`, `open:~`; never a user file that replaces a bundled plugin; a config `allow` replaces the default; `allow = []` revokes.
- Error text for a refused path: `plugin <name> may not <verb> <path>: add "<scope>:<dir>" to [plugins.<name>] allow`.
- The flat one-row status line is unchanged.

## Review Focus

1. **Non-UTF-8 file names.** A directory holding a file whose name is not UTF-8: listing shows it (with U+FFFD), and renaming, trashing or opening it acts on that exact file, not on a lossy re-encoding. Test in Task 6.
2. **The directory vanishes or changes under the explorer.** Its directory is deleted or renamed outside Flash, then `R` or a move: a placeholder and a message, no panic, no stale entries acted on. Test in Task 7.
3. **A tiny terminal with a panel open.** Resizing to 10×3 and back: no panic, the float collapses to its primary pane or hides, focus is kept. Property test in Task 3.
4. **Unload or reload while a task waits.** A plugin reloaded while its `fs_list` is in flight: the result is dropped, nothing resumes into the old code, no task, request or registry entry is left. Test in Task 5.
5. **Pasting a directory into itself.** `y` on `a/`, then `p` inside `a/b/`: refused with a message, never a recursive copy. Test in Task 6.

---

## Part 13a-1: the primitives

### Task 1: A cheaper interrupt, filtered hooks, one frozen event table per round

**Files:**
- Modify: `crates/flash-plugin/src/boundary.rs` (interrupt at `new_vm`, `hook_body`, `event_tables`)
- Modify: `crates/flash-core/src/editor/hooks.rs` (filters on subscriptions)
- Modify: `crates/flash-plugin/src/api.rs` (`ed:on` third form)
- Modify: `crates/flash-plugin/benches/vm.rs` (a tight-loop group)
- Test: `crates/flash-plugin/src/platform_tests.rs` (new; `#[cfg(test)] mod platform_tests;` in `lib.rs`), `crates/flash-core/src/editor/hooks/tests.rs`

**Interfaces:**
- Produces: `pub struct HookFilter { pub doc: Option<DocumentId>, pub view: Option<ViewId>, pub mode: Option<ModeId>, pub language: Option<String> }` (`Default` = matches all) in `hooks.rs`, re-exported from `flash_core`; `Editor::subscribe_filtered(kinds: EventKinds, filter: HookFilter, owner: Owner, run: impl Fn(&mut Editor, &[EditorEvent]) -> Effects + 'static) -> Result<HookId, OwnerError>`; `subscribe` stays and calls it with the default filter.
- Produces (Luau): `ed:on(kinds, fn)` as today, and `ed:on(kinds, {buffer = b?, pane = v?, mode = "name"?, language = "rust"?}, fn)`. `buffer` takes a `Buffer` (Task 2) or a `View`'s document; until Task 2 lands, `pane`/`mode`/`language` only.

- [ ] **Step 1: Write the failing tests**
  - `hooks/tests.rs::a_filtered_hook_sees_only_matching_events`: two documents, a subscriber filtered to doc A; edits in A and B; the subscriber's batches hold only A's `DocumentChanged`, and a batch with only B's events is not delivered at all (count calls = 1).
  - `hooks/tests.rs::a_mode_filter_matches_the_views_mode_at_dispatch`: filter `mode = INSERT`; a selection change in normal mode is not delivered, one in insert mode is.
  - `platform_tests.rs::hooks_of_one_round_share_one_frozen_table`: two plugins each `ed:on("selection", fn)` storing `events` in a global; after one key, `rawequal(a, b)` is true (exposed through a command that notifies), and `table.isfrozen(events)` is true; assigning `events.x = 1` inside the hook raises (caught with `pcall`, notified `"frozen"`).
  - `platform_tests.rs::a_runaway_loop_still_stops_near_its_budget`: `plugin-command-ms` 20; `while true do end` in a command returns `Interrupted` and the call takes < 20 ms + 1 ms on a release build, < 20 ms + 10 ms in debug (assert the debug bound).
- [ ] **Step 2: Run them to see them fail**
  Run: `cargo test -p flash-core --offline --locked a_filtered_hook a_mode_filter; cargo test -p flash-plugin --offline --locked hooks_of_one_round a_runaway_loop`
  Expected: compile errors for `subscribe_filtered`/the filter form, and `rawequal` false.
- [ ] **Step 3: Implement**
  - `Sub` gains `filter: HookFilter`; delivery passes a subscriber only the events its filter matches (an event's doc is its `doc` or its view's document; mode and language are read at dispatch) and skips it when none match. `wanted` stays the union of kinds.
  - `event_tables` is built once per `(dispatch_id, events slice)`: cache the frozen table in `Shared` keyed by `ed.dispatch_id()` and the batch's length; a hook whose filtered slice differs from the full batch gets its own frozen table (built once per distinct slice per round). Freeze with Luau's `table.freeze` (call the global from Rust).
  - Interrupt: a `Cell<u16>` countdown in the closure, reset to 256; read `Instant::now()` only when it reaches 0; set it to 0 on every `enter` so the first safepoint checks.
- [ ] **Step 4: Run the tests, then the bench**
  Run: `cargo test -p flash-core -p flash-plugin --offline --locked` → all pass.
  Run: `cargo bench --offline --locked -p flash-plugin --bench vm` with a new group `tight loop, 100k steps, interrupt set` beside `… no interrupt`. Expected: ratio ≤ 1.5 (spec §8). Record both numbers for the report.
- [ ] **Step 5: Commit**
  `git commit -m "Plugins: a sampled interrupt, hooks filtered in Rust, one frozen event table per round"`

### Task 2: Scratch buffers and buffer/pane-local key layers

**Files:**
- Modify: `crates/flash-core/src/editor/mod.rs` (scratch documents), `crates/flash-core/src/document/mod.rs` (a `scratch: Option<ScratchInfo>` field: owner, name)
- Create: `crates/flash-core/src/editor/local_keys.rs` (local layers and their cached tries)
- Modify: `crates/flash-core/src/editor/keymap.rs` (`feed` consults local tries first), `crates/flash-core/src/editor/picker.rs` (buffer picker hides scratch documents unless `listed`)
- Modify: `crates/flash-plugin/src/api.rs` (`ed:buffer`, `ed:set_text`, `ed:bind_local`), `crates/flash-plugin/src/boundary.rs` (`Buffer` userdata, cached like `View`)
- Test: `crates/flash-core/src/editor/local_keys_tests.rs`, `crates/flash-core/src/editor/scratch_tests.rs`, `crates/flash-plugin/src/platform_tests.rs`

**Interfaces:**
- Produces: `pub struct ScratchSpec { pub name: String, pub text: Text, pub language: Option<String>, pub read_only: bool, pub listed: bool }`; `Editor::open_scratch(owner: Owner, spec: ScratchSpec) -> Result<DocumentId, EditorError>`; `Editor::replace_scratch_text(owner: Owner, doc: DocumentId, text: Text) -> Result<Effects, EditorError>` (one change, outside undo history, allowed only to `owner`, even when read-only); `Document::scratch_name(&self) -> Option<&str>` (shown where the path would be).
- Produces: `pub enum LocalTarget { Doc(DocumentId), View(ViewId) }`; `Editor::bind_local(owner: Owner, target: LocalTarget, mode: ModeId, binds: &[(&str, &str)]) -> Result<(), BindError>` (same `"command [arg]"` parsing as `bind_keys`; an empty slice removes `owner`'s layer for that target and mode). Layers keyed by `(owner, target, mode)` (owner's note).
- Produces (Luau): `ed:buffer{name, text?, language?, read_only?, listed?}` → `Buffer`; `ed:set_text(buf, text)`; `ed:bind_local(buf_or_view, mode, {keys = command})`; `Buffer` compares with `==`, has `buf:view_count()`. A `View`'s `buffer()` method returns its `Buffer`.

- [ ] **Step 1: Write the failing tests**
  - `scratch_tests.rs::a_read_only_scratch_refuses_the_user_but_not_its_owner`: `open_scratch(p, read_only: true)`; typing `i x` in a view of it changes nothing and messages `read-only`; `replace_scratch_text(p, …)` succeeds; `replace_scratch_text(other, …)` is `Err`; `u` after it does not undo it.
  - `scratch_tests.rs::scratch_buffers_go_with_their_owner_and_hide_from_the_buffer_picker`: two scratch docs (one `listed`), the buffer picker lists only the listed one; `remove_owner(p)` closes both and their views.
  - `local_keys_tests.rs::local_layers_resolve_view_then_buffer_then_global`: global `Q = a`, buffer layer `Q = b`, view layer `Q = c` on view 1; view 1 runs `c`, view 2 of the same buffer runs `b`, a view of another buffer runs `a`.
  - `local_keys_tests.rs::two_owners_attach_local_keys_to_one_buffer`: owners p and q bind `X` and `Y` locally on the same buffer; both work; `remove_owner(p)` leaves `Y`.
  - `local_keys_tests.rs::local_layers_go_with_their_target`: closing the view drops its layer (no entry left in `local_keys`); closing the document drops the buffer's.
  - `platform_tests.rs::a_plugin_buffer_with_local_keys`: a plugin command makes `ed:buffer{name = "t", text = "a\nb\n"}` and binds it locally, `j = "move-line-down"`; the test finds the document by `scratch_name() == Some("t")`, opens a view of it with `Editor::open_view`, and globally binds `j` to a command that notifies `"global"`. `j` in the scratch view moves down a line; `j` in the first buffer's view notifies `"global"`.
- [ ] **Step 2: Run them to see them fail**
  Run: `cargo test -p flash-core --offline --locked scratch local_layers two_owners; cargo test -p flash-plugin --offline --locked a_plugin_buffer`
  Expected: compile errors (`open_scratch`, `bind_local` undefined).
- [ ] **Step 3: Implement**
  - Local layers: `local_keys: HashMap<(LocalTarget, ModeId), Vec<(Owner, Vec<(KeySeq, Bind)>)>>` with a compiled trie per key, built on first `feed` after a change (lazy) and dropped on change. `Keymap::feed` takes an optional pair of tries (view's, buffer's) ahead of the mode's own; owners rank as in global layers (`ranks`). Pending sequences work across levels as they do across global layers.
  - `Editor::close_view`, document close and `remove_owner` drop the matching layers; `Keymap::rebind_command` (from `694465c`) also walks local layers.
- [ ] **Step 4: Run the tests**
  Run: `cargo test --workspace --offline --locked` → all pass; `cargo bench -p flash --bench editor` "typed key" group within noise of before (local layers absent).
- [ ] **Step 5: Commit**
  `git commit -m "Scratch buffers and buffer- and pane-local key layers"`

### Task 3: Panels laid out in Rust, drawn over and beside the tiles

**Files:**
- Create: `crates/flash-core/src/editor/panels.rs` (specs, the layout functions, the editor's panel list), `crates/flash-core/src/editor/panels_tests.rs`, `crates/flash-core/src/editor/panels_proptests.rs`
- Modify: `crates/flash-core/src/editor/mod.rs` (`relayout` carves docks; focus return; `panels()`), `crates/flash-core/src/editor/options.rs` (`cursor-line`, Bool, default false, index 21), `crates/flash-core/src/theme.rs` (`ui.panel.border`, `ui.panel.title`, `ui.panel.footer`, `ui.cursor-line` in `UI_SCOPES`), `crates/flash-core/src/editor/default-config.toml`
- Modify: `crates/flash-term/src/render.rs` (draw docks with tiles; float frames, hairlines, header/footer after tiles, before popup and picker; cursor line)
- Modify: `crates/flash-plugin/src/api.rs` (`ed:panel` → `Panel` userdata)
- Test: as above, plus `crates/flash-term/src/render/tests.rs`

**Interfaces:**
- Produces: `pub enum Size { Cells(u16), Percent(u8) }`; `pub struct PaneSpec { pub doc: DocumentId, pub width: Option<Size>, pub primary: bool }`; `pub enum PanelKind { Float { collapse_below: u16 }, Dock { side: Side, size: Size } }`, `pub enum Side { Bottom, Left, Right }`; `pub struct PanelSpec { pub kind: PanelKind, pub title: String, pub header: String, pub footer: String, pub panes: Vec<PaneSpec> }`.
- Produces: `pub fn layout_float(area: Rect, spec: &PanelSpec) -> Option<FloatLayout>` and `pub fn layout_docks(area: Rect, docks: &[&PanelSpec]) -> (Rect, Vec<DockLayout>)` (pure; the first returns `None` when nothing fits); `pub struct FloatLayout { pub frame: Rect, pub panes: Vec<Option<Rect>>, pub hairlines: Vec<u16> }` (`None` for a collapsed pane; hairline x positions); `DockLayout { pub area: Rect, pub panes: Vec<Rect>, pub hairlines: Vec<u16> }`.
- Produces: `Editor::open_panel(owner: Owner, spec: PanelSpec, focus: Option<usize>) -> Result<PanelId, EditorError>` (makes one view per pane), `Editor::close_panel(owner, id)`, `Editor::panel_views(id) -> &[ViewId]`, `Editor::set_panel_text(owner, id, title: Option<String>, header: Option<String>, footer: Option<String>)`, `Editor::panels() -> impl Iterator<Item = PanelShown>` for the renderer (`PanelShown { kind, frame, panes: &[(ViewId, Option<Rect>)], hairlines, title, header, footer, focused }`).
- Produces (Luau): `ed:panel{kind = "float"|"dock", side?, size?, collapse_below? (default 85), title?, header?, footer?, panes = {{buffer = b, width = "22%"|n?, primary = bool?}, …}, focus = i?}` → `Panel` with `pane(i)` (a `View`), `set_title`, `set_header`, `set_footer`, `focus(i)`, `close()`.

- [ ] **Step 1: Write the failing tests**
  - `panels_proptests.rs::float_panes_tile_the_frame`: for widths 1..300, heights 1..100 and 1–4 panes with random sizes, `layout_float` either returns `None` or: frame inside the area and centred (±1), panes disjoint, inside the frame's inner area, with one hairline column between neighbours, and together with hairlines covering the inner width exactly.
  - `panels_proptests.rs::below_collapse_only_the_primary_shows`: width < `collapse_below` → exactly the primary pane is `Some`, the full inner width.
  - `panels_tests.rs::the_explorers_columns`: text area 120×40, panes 22% / 33% primary / rest, collapse 85 → frame `{x: 2, y: 1, width: 116, height: 38}`; inner width 114, minus 2 hairlines = 112; pane widths `[24, 36, 52]` (22% and 33% of 112 rounded down, the rest to the unsized pane), at x `3, 28, 65`; hairlines at x `27, 64`.
  - `panels_tests.rs::a_dock_takes_rows_from_the_tiles`: 80×24 with a bottom dock of 28% → tiles' area height `24 - 1 - 6`; views resized; closing the dock restores the height.
  - `panels_tests.rs::closing_a_focused_panel_returns_focus`: focus view A, open a float with focus, close it → focus is A again; unload of the owner closes its panels and their views.
  - `panels_tests.rs::a_tiny_screen_hides_a_float_without_panicking`: resize to 10×3 with a float open, then to 80×24: the float shows again; focus kept.
  - `render/tests.rs::a_float_panel_draws_one_frame_with_hairlines`: 60×12, a float with two panes, title `X`, header `~/a`, footer `[q] Close`; row 0 contains `╭─ X ─` and `~/a`, the inner rows have `│` at the hairline column, the last frame row contains `[q] Close`; the tile under the frame is not drawn inside it.
  - `render/tests.rs::cursor_line_draws_the_cursor_row`: `cursor-line` on in a view → the cursor's row uses `ui.cursor-line`'s bg in every cell of the view's width.
- [ ] **Step 2: Run them to see them fail**
  Run: `cargo test -p flash-core -p flash-term --offline --locked panels float_panes below_collapse a_dock a_float_panel cursor_line`
  Expected: compile errors (`panels` module missing).
- [ ] **Step 3: Implement** the layout functions (pure; a float's frame is the text area less 2 columns on each side and 1 row above and below, as the owner's `explorer.lua` *(call)*; `None` when that leaves under 3×3), `relayout` carving docks first (bottom, then left, then right) and laying out floats in the remaining text area; float views are not in `tiles()`; `Editor::focus_to` records the previous focus when a panel takes it. The renderer draws docks with the tiles and floats after the separators, each frame cleared to `ui.popup` before its panes are drawn.
- [ ] **Step 4: Run the tests**
  Run: `cargo test --workspace --offline --locked` → all pass. Run the render bench (`cargo bench -p flash-term`) with and without a float open on the 25,000-line fixture and record both for the report.
- [ ] **Step 5: Commit, then the 13a-1 report**
  `git commit -m "Panels: float groups in one frame and docks, laid out in Rust; cursor-line"`
  Then write `docs/stages/stage-13a-1.md` (what was built, the bench numbers from Tasks 1–3, deferred minors) and DECISIONS 154 (13a-1 as built), commit `docs: Stage 13a-1 report`, and **stop for the owner's approval**.

---

## Part 13a-2: I/O and the explorer

### Task 4: Packages, `require`, manifests, lazy loading, bundled plugins, scoped grants

**Files:**
- Modify: `crates/flash-plugin/src/lib.rs` (`Host::load_package`), `crates/flash-plugin/src/boundary.rs` (a per-package `require`)
- Modify: `crates/flash-core/src/editor/plugin_state.rs` (`Capability` gains scoped variants; default grants), `crates/flash-core/src/editor/config.rs` (`[plugins.<name>] allow` parses scopes; `path` optional for bundled names; `[plugins] disabled = [...]`)
- Create: `apps/flash/src/bundled.rs` (bundled packages, `include_str!` of `plugins/<name>/*`), `apps/flash/src/manifest.rs` (`plugin.toml` parsing)
- Modify: `apps/flash/src/plugins.rs` (load a directory; register lazy stubs at startup)
- Test: `crates/flash-plugin/src/platform_tests.rs`, `crates/flash-core/src/editor/plugin_state_tests.rs`, `crates/flash-core/src/editor/config/tests.rs`, `apps/flash/src/plugins_tests.rs`

**Interfaces:**
- Produces: `pub enum Capability { Save, Shell, Fs { op: FsOp, dir: GrantDir }, Open { dir: GrantDir }, Run { program: String }, Clipboard }`, `pub enum FsOp { Read, Write, Trash }`, `pub enum GrantDir { Home(PathBuf /* relative part */), Start(PathBuf), Absolute(PathBuf) }`; `Capability::from_name(&str) -> Option<Capability>` accepts `save`, `shell`, `clipboard`, `fs.read:<dir>`, `fs.write:<dir>`, `fs.trash:<dir>`, `open:<dir>`, `run:<program>` where `<dir>` is `~`, `~/x`, `.`, `./x` or absolute.
- Produces: `Editor::plugin_grants(owner) -> GrantSet` (`pub struct GrantSet { pub caps: Vec<Capability>, pub default: bool }`) resolving the config's grant, else the bundled default, else none; `Editor::set_bundled_defaults(name: &str, caps: Vec<Capability>)` (only the app calls it, only for compiled-in packages); a user file that shadows a bundled name gets no defaults.
- Produces: `pub struct Manifest { pub name: String, pub api: u32, pub capabilities: Vec<String>, pub commands: Vec<(String, String)>, pub keys: Vec<(String, String, String)> /* mode, keys, command */ }`; `manifest::parse(text: &str) -> Result<Manifest, String>`.
- Produces: `Host::load_package(editor, name: &str, files: &PackageFiles, source: PackageSource) -> Result<Effects, PluginError>` where `PackageFiles` maps relative paths to sources, `PackageSource::Bundled | PackageSource::Dir(PathBuf)`; `require("./x")` resolves `x.luau` in `files`, caches per package, refuses `..` and absolute names (`require: "<name>" is outside the plugin`).
- Produces: lazy stubs: an owner allocated per lazy package, named `<name>-stub`, registers one command per manifest `commands` entry (loading the package, then running the real command with the same context) and binds the manifest `keys`; the stub owner is removed when the package loads, before the package's own commands register.
- Produces: a plugin the init script loads with the name of a bundled one replaces it: the bundled stub (or the loaded bundled package) is unloaded first, and the replacement gets no default grants.

- [ ] **Step 1: Write the failing tests**
  - `config/tests.rs::scoped_grants_parse_and_bad_ones_are_named`: `[plugins.explorer] allow = ["fs.read:~", "fs.write:~/x", "open:.", "run:git"]` parses; `"fs.read:"`, `"fs.read:relative"`, `"run:"` each give an error naming the entry; `[plugins.explorer]` without `path` is accepted for a bundled name only (the error for a non-bundled name is unchanged).
  - `plugin_state_tests.rs::a_bundled_default_applies_until_the_config_replaces_it`: defaults for `explorer`; `plugin_grants` is them with `default: true`; config `allow = []` → empty, `default: false`; config with one scope → that scope only.
  - `plugin_state_tests.rs::a_user_file_shadowing_a_bundled_name_gets_no_defaults`: a plugin named `explorer` loaded from `Dir(..)` → `plugin_grants` empty.
  - `platform_tests.rs::require_loads_a_module_once_and_stays_inside`: package `{init.luau: "local a = require('./a'); local b = require('./a'); ed:notify(tostring(rawequal(a,b)))", a.luau: "return {}"}` → `"true"`; `require("../x")` and `require("/etc/x")` raise the outside error.
  - `plugins_tests.rs::a_lazy_package_loads_on_its_first_command`: a bundled test package with manifest `commands = [["hello", "Say hi"]]`; after startup `host().names()` has no `hello`-package; running `hello` loads it, runs its command (message `hi`), and the stub is gone (`commands().id("hello")` owned by the package).
  - `plugins_tests.rs::a_disabled_bundled_plugin_is_not_registered`: `[plugins] disabled = ["explorer"]` → no `explorer` command.
- [ ] **Step 2: Run them to see them fail**
  Run: `cargo test --workspace --offline --locked scoped_grants a_bundled_default a_user_file_shadowing require_loads a_lazy_package a_disabled_bundled`
  Expected: compile errors / failures.
- [ ] **Step 3: Implement** the parser, `GrantSet` resolution, `load_package` with `require` (a Luau function created per package env, reading from `files`), `bundled.rs` (start with the test package behind `#[cfg(test)]` and the explorer added in Task 7), `manifest.rs`, and the stub registration in `Plugins::load_init` before the init script runs.
- [ ] **Step 4: Run the tests**
  Run: `cargo test --workspace --offline --locked` → all pass.
- [ ] **Step 5: Commit**
  `git commit -m "Plugin packages: require, manifests, lazy loading, bundled plugins, scoped grants with defaults"`

### Task 5: Tasks, input and confirm, new events, timers

**Files:**
- Create: `crates/flash-plugin/src/tasks.rs` (tasks, the repointed handle, the per-frame queue)
- Modify: `crates/flash-plugin/src/api.rs` (`ed:task`, `ed:input`, `ed:confirm`, `ed:after`, `ed:every`), `crates/flash-plugin/src/lib.rs` (`Host::resume_due`, `Host::deliver`)
- Modify: `crates/flash-core/src/editor/commands.rs` (`Request::PluginIo { by: Owner, ticket: u64, op: PluginIoOp }`; `PluginIoOp::Input { prompt, default } | Confirm { text } | Fs(FsJob) | Open { path, target }` — `Fs`/`Open` filled in Task 6), `crates/flash-core/src/editor/prompt.rs` (`PromptKind::Plugin { by, ticket }`, `PromptKind::PluginConfirm { by, ticket }`)
- Modify: `crates/flash-core/src/editor/hooks.rs` (`EditorEvent::BufferOpened/BufferClosed/Saved/FocusGained/FocusLost/Resized`, `EventKinds::BUFFER`, `SAVE`, `FOCUS`, `RESIZE`), `crates/flash-core/src/editor/event.rs` (`Event::Focus { gained: bool }`), `crates/flash-term/src/input.rs` (convert crossterm focus events), `crates/flash-term/src/terminal.rs` (enable focus reporting `CSI ?1004h` on enter, disable on leave)
- Modify: `crates/flash-core/src/editor/auto_completion.rs` (`deadline` includes plugin timers), `crates/flash-core/src/editor/plugin_state.rs` (timers: `(owner, id, due, every)`)
- Modify: `apps/flash/src/main.rs` and `apps/flash/src/replay.rs` (route `PluginIo` answers; `Host::resume_due` once per frame before drawing)
- Test: `crates/flash-plugin/src/platform_tests.rs`, `crates/flash-core/src/editor/plugin_io_tests.rs`, `crates/flash-term/src/input.rs` tests, `apps/flash/tests/pty.rs`

**Interfaces:**
- Produces: `pub enum IoAnswer { Input(Option<String>), Confirm(bool), Fs(FsResult), Open(Result<(), String>) }`; `Editor::take_plugin_answers(&mut self) -> Vec<(Owner, u64, IoAnswer)>` (answers the editor produced itself: input, confirm); `Host::deliver(owner, ticket, answer)` queues a resume; `Host::resume_due(editor, budget: Duration) -> Effects` resumes queued tasks oldest first until `budget` (2 ms) is spent.
- Produces (Luau): `ed:task(fn)` runs `fn(ed)` as a coroutine; inside it `ed:input{prompt, default?}` → string|nil, `ed:confirm(text)` → bool, and (Task 6) the `fs_*` and `open` calls, yield. The `ed` a task receives is a **task handle**: a table whose methods forward to the live editor handle, repointed by `Host` before each resume and cleared after, so it stays valid across yields; outside a resume it raises `"task handle used outside its task"`. `ed:after(ms, fn)` / `ed:every(ms, fn)` → a `Timer` with `cancel()`. Event kinds `buffer`, `save`, `focus`, `resize` for `ed:on`.

- [ ] **Step 1: Write the failing tests**
  - `platform_tests.rs::a_task_waits_for_input_and_resumes_with_a_live_handle`: `ed:task(function(ed) local s = ed:input{prompt = "name: "}; ed:notify("got " .. s) end)`; the prompt opens; typing `x y ret` → message `got xy`; using a handle saved from before the yield outside the task raises the documented error.
  - `platform_tests.rs::confirm_answers_true_or_false`: `y` → true, `n` and `esc` → false.
  - `platform_tests.rs::resumes_in_one_frame_stop_at_the_budget`: 10 tasks each burning ~0.5 ms after a resume (a counted loop, calibrated in the test), all answered at once, `resume_due(2 ms)` resumes at most 5 of them (assert ≤ 5 and ≥ 1), the next call resumes the rest.
  - `platform_tests.rs::reload_drops_a_waiting_task` (Review Focus 4): a task waiting in `ed:input`; `Host::reload` of its plugin; answering the prompt resumes nothing (no message), and `host.live_tasks(owner)` is 0 for both the old and new owner; the prompt closes on unload.
  - `platform_tests.rs::caps_on_tasks_and_requests`: the 65th live task raises `at most 64 tasks`; the 33rd outstanding request raises `at most 32 requests`.
  - `plugin_io_tests.rs::timers_fire_through_the_deadline`: `after(100)` at t=0 → `deadline() == Some(100 ms)`; `tick_at(100 ms)` fires it once; `every(50)` fires at 50, 100, 150 ticks; `cancel()` and `remove_owner` stop them.
  - `input.rs::focus_events_convert`: crossterm `FocusGained`/`FocusLost` → `Event::Focus { gained: true/false }`; the editor emits `FocusGained`/`FocusLost` to `ed:on("focus", …)`.
  - pty `focus_reporting_is_enabled_and_restored`: the output contains `\x1b[?1004h` after start and `\x1b[?1004l` before exit.
- [ ] **Step 2: Run them to see them fail**
  Run: `cargo test --workspace --offline --locked a_task_waits confirm_answers resumes_in_one_frame reload_drops caps_on_tasks timers_fire focus_events focus_reporting`
- [ ] **Step 3: Implement** tasks with `Lua::create_thread` and `Thread::resume`; yielding calls are Luau wrappers in each plugin's env that call a host method returning a ticket and then `coroutine.yield(ticket)`; the host resumes with the answer. Tasks and tickets are owned; `Host::unload` and `reload` drop them and ask the editor to close the plugin's prompt. Trace: `Event::Focus` serialises as `{"kind":"focus","gained":true}` (an additive trace change; `TRACE_VERSION` unchanged, older traces still read).
- [ ] **Step 4: Run the tests**
  Run: `cargo test --workspace --offline --locked` → all pass.
- [ ] **Step 5: Commit**
  `git commit -m "Plugin tasks, input and confirm, buffer/save/focus/resize events, timers"`

### Task 6: Files and opening files, through grants, on a file worker

**Files:**
- Create: `apps/flash/src/files.rs` (the worker: one thread, a bounded queue of 256 jobs *(call)*, results delivered through a `Msg::Files` wake like `Msg::Picker`), `apps/flash/src/files_tests.rs`
- Create: `crates/flash-core/src/fsjob.rs` (`FsJob`, `FsOpKind`, `FsResult`, `Entry` — data only)
- Modify: `crates/flash-plugin/src/api.rs` (`fs_list`, `fs_stat`, `fs_read`, `fs_write`, `fs_mkdir`, `fs_create`, `fs_rename`, `fs_copy`, `fs_trash`, `fs_remove`, `open`), `apps/flash/src/main.rs` (route `PluginIo::Fs` to the worker and `Open` through `Editor::request` with the grant checked first)
- Test: `apps/flash/src/files_tests.rs`, `crates/flash-plugin/src/platform_tests.rs`, `apps/flash/tests/pty.rs`

**Interfaces:**
- Produces: `pub struct FsJob { pub op: FsOpKind, pub grants: Vec<(FsOp, PathBuf)> /* absolute, resolved by the app */, pub home: PathBuf, pub start: PathBuf }`; `pub enum FsOpKind { List { dir: PathBuf, hidden: bool }, Stat(PathBuf), Read { path: PathBuf, max: usize }, Write { path: PathBuf, text: String }, Mkdir(PathBuf), Create(PathBuf), Rename { from, to, overwrite: bool }, Copy { from, to, overwrite: bool }, Trash(PathBuf), Remove { path, recursive: bool } }`; `pub enum FsResult { Entries { entries: Vec<Entry>, truncated: bool }, Stat(Option<Entry>), Text(String), Binary, TooLarge, Done, Err(String) }`; `pub struct Entry { pub name: String /* lossy */, pub raw: Vec<u8> /* exact OS bytes */, pub kind: EntryKind, pub size: u64, pub mtime: i64, pub link_target: Option<String> }`.
- Produces (Luau): a `path` library in every plugin env, no grant: `path.join(a, b, …)`, `path.parent(p)`, `path.name(p)`, `path.ext(p)`, `path.home()`, `path.start()` (the directory Flash started in), all string-only, no I/O.
- Produces (Luau): the calls of spec §10 with paths as strings; an entry's `path` field carries an opaque exact form (`"\0raw:<hex>"` for a non-UTF-8 name *(call)*) that every `fs_*` and `open` accept, so Review Focus 1 holds.
- Produces: `files::check(op: FsOp, path: &Path, grants: &[(FsOp, PathBuf)]) -> Result<PathBuf, String>`: absolute-ise, resolve the existing ancestors through symlinks, then prefix-check against grants of that op; the error is the Global Constraints text.

- [ ] **Step 1: Write the failing tests**
  - `files_tests.rs::paths_outside_a_grant_are_refused`: grant `fs.write:<tmp>/a`; writing `<tmp>/a/x` passes; `<tmp>/b/x`, `<tmp>/a/../b/x`, and `<tmp>/a/link/x` where `link → <tmp>/b` are refused with the documented message.
  - `files_tests.rs::each_operation_does_what_it_says`: on a temp dir: `mkdir a/b` (parents), `create f` then `create f` again → `Err` "exists", `write f "x"` atomic (a crash-free check: no `f.tmp*` left), `rename f g` and onto an existing `g` without overwrite → `Err`, `copy` a directory tree, `trash` moves into `<data>/Trash/files` with a `.trashinfo` (with `XDG_DATA_HOME` set to the temp dir), `remove` non-recursive on a non-empty dir → `Err`.
  - `files_tests.rs::list_is_capped_and_sorted`: 100,005 entries → 100,000 returned and `truncated: true`; directories first, then names case-insensitively.
  - `files_tests.rs::a_non_utf8_name_is_listed_and_acted_on_exactly` (Review Focus 1, Linux only): a file named `b"a\xff"`; listed with name `"a\u{fffd}"` and `raw == b"a\xff"`; `trash` of its entry path removes that file and leaves a sibling `"a\u{fffd}"` (a real UTF-8 name) untouched.
  - `files_tests.rs::copying_a_directory_into_itself_is_refused` (Review Focus 5): `copy a → a/b/a` → `Err` "into itself", nothing created.
  - `platform_tests.rs::fs_calls_yield_and_need_a_task`: `ed:fs_list` outside a task raises `only in a task`; inside, with a fake worker in the test host that answers synchronously, it returns entries.
  - `platform_tests.rs::path_helpers`: `path.join("/a", "b", "c.rs") == "/a/b/c.rs"`, `path.parent("/a/b") == "/a"`, `path.parent("/") == "/"`, `path.name("/a/b.rs") == "b.rs"`, `path.ext("/a/b.rs") == "rs"`, `path.ext("/a/b") == nil`, `path.home()` equals the host's home.
  - `platform_tests.rs::open_needs_an_open_grant`: without `open:<dir>` → refusal message; with it → the file opens in the focused view (`target = "here"`), `split`, `vsplit`.
- [ ] **Step 2: Run them to see them fail**
  Run: `cargo test -p flash -p flash-plugin --offline --locked paths_outside each_operation list_is_capped a_non_utf8 copying_a_directory fs_calls_yield open_needs`
- [ ] **Step 3: Implement** the worker (blocking `std::fs` on its own thread; copy checks entry and byte caps as it goes and stops with `Err` "too large"; trash per the freedesktop spec, refusing across filesystems with a message rather than copying), the grant check before each op on the worker, and the API wrappers.
- [ ] **Step 4: Run the tests**
  Run: `cargo test --workspace --offline --locked` → all pass.
- [ ] **Step 5: Commit**
  `git commit -m "Plugin files and opening files, through scoped grants, on a file worker"`

### Task 7: `:plugin-panel` and the explorer on `space e`

**Files:**
- Create: `plugins/explorer/plugin.toml`, `plugins/explorer/init.luau`, `plugins/explorer/list.luau` (directory model: entries, marks, filter, hidden), `plugins/explorer/view.luau` (panel, rows, preview), `plugins/plugin-panel/plugin.toml`, `plugins/plugin-panel/init.luau`
- Modify: `apps/flash/src/bundled.rs` (both packages; explorer defaults `fs.read:~`, `fs.write:~`, `fs.trash:~`, `open:~`), `crates/flash-core/src/editor/default-config.toml` (`"space e" = "explorer"`), `crates/flash-plugin/src/api.rs` (`ed:plugins()` → `{name, state = "loaded"|"lazy", cost_us_per_key, grants = {{scope, default}}}` and `ed:vm_heap()`), `crates/flash-plugin/src/boundary.rs` (per-owner cost counters around `enter`)
- Modify: `docs/reference/plugins.md` (everything from Tasks 1–7), `README.md` (the explorer, its keys, the grants)
- Test: `apps/flash/tests/pty.rs`, `crates/flash-plugin/src/platform_tests.rs`

**Interfaces:**
- Consumes: everything above. Explorer keys and layout exactly as spec "Explorer (13a)" (the table and the frame sketch), bound with `ed:bind_local` on its panes in normal mode.
- Produces: commands `explorer` (toggle), `plugin-panel`; the explorer's `y`/`x` register is the plugin's own state (not the editor's registers); `Y` asks for `clipboard`, which is not a default.

- [ ] **Step 1: Write the failing tests**
  - pty `space_e_opens_the_explorer_at_the_buffers_directory`: open `<tmp>/d/f.rs`; `space e` → the frame's header shows `<tmp>/d` and `1/1`, the current pane shows `f.rs` selected, the parent pane lists `d/`; `space e` closes it and focus returns to `f.rs`.
  - pty `the_explorer_creates_renames_copies_pastes_trashes_and_deletes`: `a` `new.txt ret` → file exists; `a` `dir/sub/ ret` → directories exist; `r` → renamed; `space` on two entries, `y`, `l` into `dir`, `p` → copies; `x`/`p` → moved; `d` `y` → in the temp trash; `D` `y` → gone; each step checked on disk.
  - pty `the_explorer_opens_files_into_buffers`: `l` on a file → the explorer closes, the buffer shows it; `C-v` → a vsplit.
  - pty `the_directory_vanishing_under_the_explorer_is_survived` (Review Focus 2): open the explorer on `<tmp>/d`, `rm -r <tmp>/d` from the test, press `R` → a message naming the directory, the panel shows a placeholder, `h` still goes to `<tmp>`.
  - pty `a_revoked_default_grant_refuses`: config `[plugins.explorer] allow = []`; `space e` → the message names `fs.read` and the line to add.
  - `platform_tests.rs::plugin_panel_lists_cost_grants_and_the_heap`: two plugins, one lazy; `ed:plugins()` has both with states, the explorer's grants marked `default = true`; `ed:vm_heap()` > 0; `:plugin-panel` opens a float whose header contains the heap in KiB.
- [ ] **Step 2: Run them to see them fail**
  Run: `cargo test -p flash --test pty --offline --locked space_e_opens the_explorer_ the_directory_vanishing a_revoked_default; cargo test -p flash-plugin --offline --locked plugin_panel_lists`
- [ ] **Step 3: Implement** the two packages in Luau on the documented API only (no private calls), the cost counters (two clock reads per entry, already taken), and the docs.
- [ ] **Step 4: Verify and measure**
  Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets --offline --locked -- -D warnings && cargo test --workspace --offline --locked --no-fail-fast` → clean, all pass.
  Measure: the explorer's first frame on a 1,000-entry directory (release, pty, 10 runs) → record p50/p99; the bound becomes the number measured (spec "Performance"); the standing benchmark with bundled plugins lazy and idle → within noise of `3c46dd8`'s.
- [ ] **Step 5: Commit, then the 13a-2 report**
  `git commit -m "The explorer on space e and :plugin-panel, as bundled plugins"`
  Then `docs/stages/stage-13a-2.md` (built, measured, deferred) and DECISIONS 155, commit `docs: Stage 13a-2 report`, and **stop for the owner's approval**.
