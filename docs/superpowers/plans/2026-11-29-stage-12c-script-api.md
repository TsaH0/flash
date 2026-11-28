# Stage 12c: the script API, the init script and the demonstration mode — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** approved by the owner 2026-11-29 ("continue"); Q1–Q12 are
DECISIONS 137–148. Executed inline (ledger in
`.superpowers/sdd/2026-11-29-stage-12c-script-api/`); done 2026-11-29,
awaiting the owner's approval (`docs/stages/stage-12c.md`, DECISIONS 149).

**Goal:** finish PLAN Stage 12. This means:
- turn 12b's measurement API into the real script API, as thin adapters
  over the core;
- let plugins override commands;
- load, unload and reload plugins from the editor;
- replace `--plugin` with the Luau init script of §2.11;
- ship an alternative editing mode written entirely as a plugin;
- write the out-of-process design note;
- rerun the standing benchmark with plugins enabled.

**Architecture:**
- **The core (`flash-core`)** gains three things, none of which link the
  VM:
  - command overrides;
  - a `Request::Plugin` for the plugin lifecycle commands;
  - three built-in options for the plugin limits.
- **`flash-plugin`** splits the handle's methods out of `boundary.rs`
  into `api.rs`. Its `Host` keys plugins by name and serves the lifecycle
  requests, with an authority check.
- **The app** creates the `Host` only when a plugin is first loaded,
  runs the init script after `config.toml`, and serves plugin requests.
  It steps the collector after each frame, and it hashes the init script
  into traces so that replay loads the same plugins.
- **The demonstration** is `plugins/lines.luau`, a line-wise editing mode
  built from native primitives through the API.

**Tech Stack:** Rust 1.89 floor; `mlua =0.12.1` with `luau` only. No new
dependencies.

**Spec:**
- `docs/PLAN.md` §2.10 (the tiers, the hot-path rule, "plugins never touch
  document internals"), §2.11 (no privileged built-ins, every tunable an
  option, the Luau init script, "a bad config value is reported and
  skipped; it never prevents startup"), and Stage 12 (Build and Tests);
- DECISIONS 122–136, in particular:
  - 128 (P7: motions and objects are bulk selection commands);
  - 129 (P8: the boundary; plugin *commands* as deferred `Request`s were
    rejected);
  - 136 (operators and `.` are native in Stage 13; Luau stays off the
    ordinary editing path);
- `docs/stages/stage-12b.md`, for the numbers and the deferred minors.

## Global Constraints

- Rust floor 1.89, edition 2024. `mlua =0.12.1`, `default-features =
  false, features = ["luau"]`. No new crates (`Cargo.lock` unchanged except
  for path crates).
- `flash-core` never links `mlua`. `flash-plugin` keeps
  `#![forbid(unsafe_code)]`. No `Rc<RefCell>` in our code.
- §2.10 hot-path rule: typing, deleting, built-in motions and rendering
  run native code only. The VM runs only when a script command or hook is
  invoked, or when the user overrides a command.
- Every host function a script can call is bounded: at most
  `MAX_TEXT_BYTES` (1 MiB) of text, and at most `MAX_BULK` (1,048,576)
  entries in one bulk array, in or out.
- Sandbox: no ambient file system, process or network access. The only
  file access is plugin loading, which the app performs, only for the
  user and the init script (Q6).
- Gate commands: `cargo fmt --all -- --check`, `cargo clippy --workspace
  --all-targets --offline --locked -- -D warnings`, `cargo test --workspace
  --offline --locked`, and `cargo build --release --offline --locked -p
  flash`.
- Commits are local, one or more per task, on `stage-12`, and never
  pushed. Each ends with the `Co-Authored-By` line.

## Proposed decisions (for approval)

- **Q1 — The API stays a handle, extended.**
  - The chunk gets the editor handle as `...`. Every call takes it as
    `ed`, valid only for that call (12b's boundary, unchanged).
  - There is no global `flash` table, because registering needs the lent
    editor.
  - The methods are listed in Task 3's table. They are the API that
    `docs/reference/plugins.md` documents.
  - 12b's measurement methods keep their names where the table lists
    them. Commands gain a `doc` string (`ed:command(name, doc, fn)`).
  - The three bench plugins move to the new signatures.
- **Q2 — A plugin can override a command by name (PLAN's "override"
  test).**
  - The call is `ed:override(name, doc, fn)`. It needs a live command
    named `name` that the plugin doesn't own.
  - The new body runs wherever that name runs: existing key bindings, the
    palette, `:name`, and `ed:run`.
  - `ed:run_beneath(name, arg, count)` runs the command the caller's
    override hides, so an override can wrap the original.
  - Overrides stack. Removing one (its owner unloads) restores what was
    beneath it, even from the middle of a stack.
  - The palette and `Commands::iter` list each name once: the top entry.
  - Cost: one extra branch per command run (`above` is `None` unless the
    command is overridden).
  - This is the one way a plugin can put the VM on a key the user
    already uses. That is the user's choice of plugin, and §2.10 isn't
    amended for it.
- **Q3 — Plugins are named by file stem; lifecycle commands are core
  commands that issue a request.**
  - The commands are `plugin-load <path>`, `plugin-unload <name>`,
    `plugin-reload <name>` and `plugin-list`.
  - Each queues `Request::Plugin { by: Owner, op: PluginOp }`, with `by`
    set to `ed.acting()` when the command ran. The app serves it through
    `Host::serve`.
  - Loading a name that is already loaded is refused ("lines is already
    loaded; plugin-reload lines").
  - Why a request: the core does no file I/O, and the `Host` isn't the
    editor's. These are lifecycle operations, not command bodies, so
    P8's objection (macro replay running script bodies out of order)
    doesn't apply. A macro that records `:plugin-reload` replays it after
    the macro's other keys, as `:config-reload` already does.
- **Q4 — Reload compiles first.**
  - A new source that doesn't compile leaves the old version loaded and
    reports the error.
  - A new source that compiles but fails while running is undone, which
    leaves the plugin unloaded, and the message says so. Keeping the old
    version too would need two copies of its commands under one name.
  - This settles the 12b minor "reload leaves the plugin unloaded on any
    failure".
- **Q5 — The init script.**
  - Paths, checked in this order:
    - `--init <file>`;
    - `$XDG_CONFIG_HOME/flash/init.luau`;
    - `~/.config/flash/init.luau`.
  - It runs after `config.toml` and the first document, as a plugin named
    `init`.
  - Its key layers rank with plugins: below `config.toml`, above the
    defaults. So the TOML file wins any conflict.
  - A missing file is not an error. A failing one is reported, and the
    editor starts anyway (§2.11).
  - `ed:load_plugin(path)` is the init script's alone. Relative paths
    resolve against the init script's directory. Loads queue in call
    order and are served right after the init chunk.
  - `--plugin` and `FLASH_PLUGIN_GC` go. `bench/pty_burst.py --plugin`
    keeps working by writing a temporary init script that loads the
    files it names.
  - `:plugin-reload init` reloads the init script. `:config-reload` still
    reads only the TOML file.
- **Q6 — Who may load files: the authority check.**
  - `Host::serve` honours an op only when one of these holds:
    - `by` is `Owner::BUILTIN`: a key or command the user ran, where no
      plugin is acting;
    - `by` is the init script's owner;
    - the op is an unload of `by`'s own plugin (self-unload).
  - Anything else is refused with "plugin X may not load plugins". For
    example, a plugin command calling `ed:run("plugin-load", …)`.
  - This is the "unless granted" of PLAN Stage 12. 12c grants file access
    to no plugin, and adds no grant mechanism.
- **Q7 — The limits are built-in options.**
  - The options are global only:
    - `plugin-memory-mib`: Int 1..=1024, default 16;
    - `plugin-command-ms`: Int 1..=10000, default 50;
    - `plugin-hook-ms`: Int 1..=1000, default 1.
  - The defaults are 12b's, kept on its numbers:
    - a hook costs 1–2 µs hot and 10–25 µs in use, so 1 ms is 40× that;
    - the interrupt stops a runaway within 42 µs of its deadline (M3);
    - memory is 287 KB with no plugin, and 65 KB more per plugin (M4).
  - The app applies them when it creates the `Host`, and again after a
    config reload (`Host::set_limits`).
  - A load runs under the command budget.
- **Q8 — The collector steps after every frame while a plugin is
  loaded.**
  - This is the shipped form of 12b's `FLASH_PLUGIN_GC=frame`. In M5 it
    kept the max at 228 µs or less, where runs without it reached 298 µs,
    and it didn't move p50, p99 or p99.9.
  - Task 7 measures what an idle step costs.
- **Q9 — Hooks get one table per event.** The batch is an array of
  `{kind = "document", revision = n}`, `{kind = "selection", view = v}`,
  `{kind = "mode", view = v, mode = "insert"}`, and `{kind =
  "view-opened" | "view-closed", view = v}`.
  - Views get an `__eq` metamethod, so `v == ed:focus()` works.
  - Flat triples were rejected: their nils would leave holes in Lua
    arrays.
  - The cost is a small table per event per hook. Task 7 measures it
    against 12b's M7.
- **Q10 — Markers live in the plugin's own namespace.**
  - `ed:mark(v, ranges, scope)` adds one marker per range to the view's
    document, decorated with theme scope `scope`. The namespace is named
    after the plugin and registered on first use.
  - `ed:unmark(v)` removes the plugin's markers from that document.
  - Every marker goes when the plugin does, which is already true of
    `remove_owner`.
- **Q11 — The demonstration is a line-wise mode, `plugins/lines.luau`.**
  - `space l` (unbound in the defaults) enters a `lines` mode.
  - There, `j` and `k` move a whole-line selection by lines, with a count.
    `x` extends it one line down.
  - `J` and `K` move the selected lines down and up through `ed:propose`,
    as one undo step.
  - `d` and `y` run the native delete and copy. `esc` returns to normal
    mode, and `i` to insert.
  - The lines it just moved are highlighted with markers until the next
    move, unless the plugin's option `lines-highlight` (Bool, default
    true) is off.
  - It uses every kind of registration: mode, keys, commands, option,
    markers, hook and view state. All its text work goes through bulk
    line primitives (`ed:lines`, `ed:line_spans`), never a per-character
    call.
  - It isn't Vim's operator-pending mode, which is native in Stage 13
    (DECISIONS 136).
- **Q12 — The out-of-process note is a design only:
  `docs/reference/out-of-process-extensions.md`.** It covers:
  - the process boundary: JSON lines over a pipe, like the LSP client;
  - reads as revision-stamped snapshots;
  - writes as `propose` with an expected revision (P4: a stale one is
    rejected, and the extension re-reads);
  - an owner per process, removed when it exits;
  - a reply deadline in place of the interrupt.

  It includes no code.

## Review Focus

1. **A plugin reaching for files through the user's commands.**
   `ed:run("plugin-load", "/etc/passwd")` from inside a plugin command is
   refused, and nothing is read (Task 2,
   `a_plugin_cannot_load_through_a_user_command`).
2. **The last line without a newline, and CRLF, in `J`/`K`.**
   - Moving `bb` up in `"a\nbb"` gives `"bb\na"`.
   - Moving `a` down in `"a\nbb"` gives `"bb\na"`.
   - CRLF lines stay CRLF.

   (Task 6.)
3. **Unloading while in use.** A view in the plugin's mode returns to
   normal; its decorations, overrides and keys go; and the screen
   redraws (Task 2 in-process, Task 4 through the pty).
4. **A broken init script.** A syntax error, a runtime error, or
   `while true do end` at its top level is reported. The editor starts,
   and `config.toml` is still applied (Task 4).
5. **Reloading a broken version.** A syntax error keeps the old version.
   A runtime error leaves the plugin unloaded with a message. A thousand
   reloads leave memory and registry slots at their first values
   (Task 2).

---

### Task 1: Command overrides (core)

**Files:**
- Modify: `crates/flash-core/src/editor/command.rs` (`Entry`,
  `Commands::{register, remove, iter, id}`, `Editor::run`, a new
  `Editor::override_command` and `Editor::run_beneath`, and
  `CommandError`)
- Test: `crates/flash-core/src/editor/override_tests.rs` (new; added with
  `#[cfg(test)] #[path]` in `command.rs`, as the other `*_tests.rs` are)

**Interfaces:**
- Produces:
  - `Editor::override_command(&mut self, name: &str, owner: Owner, doc:
    &str, run: impl Fn(&mut Editor, &Context<'_>) -> Effects + 'static) ->
    Result<CommandId, CommandError>`;
  - `Editor::run_beneath(&mut self, owner: Owner, name: &str, cx:
    &Context<'_>) -> Effects`;
  - `CommandError::NothingToOverride(String)`, displayed as `no command
    "x" to override`;
  - `Commands::id(name)` now returns the top of the name's stack.

- [ ] **Step 1: Write the failing tests** in `override_tests.rs`. Each
  uses an owner from `Editor::new_owner("p")`, a command body that sets a
  marker string with `ed.notify`, and the default keymap.
  - `an_override_runs_where_the_command_is_bound`: override
    `delete-selection`; press `d` on `"abc"` with the selection at 0..1.
    The override's message is shown and the text is still `"abc"`
    (the body doesn't delete).
  - `removing_an_override_restores_the_command_beneath`: as above, then
    `remove_owner(p)`. Pressing `d` gives `"bc"` and no message.
  - `overrides_stack_and_one_removed_from_the_middle_is_spliced_out`:
    owners a, b and c override `delete-selection` in that order. Removing
    b makes `d` still run c, and removing c makes it run a.
  - `run_beneath_runs_what_the_owners_override_hides`: a's override
    calls `ed.run_beneath(a, "delete-selection", cx)`. `d` deletes and
    shows a's message.
  - `run_beneath_without_an_override_says_so`: the message is `owner p
    does not override "delete-selection"`, and nothing changes.
  - `overriding_an_unknown_command_is_refused`: the result is
    `Err(NothingToOverride("nope"))`.
  - `an_owner_cannot_override_its_own_command`: `Err(Duplicate(..))`.
  - `the_palette_lists_an_overridden_name_once`: `commands().iter()`
    yields `delete-selection` once, with the override's owner.
  - `a_retired_owner_cannot_override`: `Err(Retired(p))`.
- [ ] **Step 2: Run** `cargo test -p flash-core --lib override_tests`.
  Expected: FAIL to compile (`override_command` not found).
- [ ] **Step 3: Implement.**
  - `Entry` gains `above: Option<CommandId>` and `beneath:
    Option<CommandId>`.
  - `by_name` maps to the top.
  - `Editor::run(id)` follows `above` to the top before running.
  - `remove` splices the entry out: the entry beneath it gets the removed
    entry's `above`, and the entry above it gets its `beneath`. If the
    removed entry was the top, `by_name` moves to the entry beneath it.
  - `iter` skips entries whose `above` is `Some`.
  - `register_command` still refuses a live name (`Duplicate`).
  - `run_beneath` finds `owner`'s entry in `name`'s stack and runs its
    `beneath` directly, without following `above`.
- [ ] **Step 4: Run** `cargo test -p flash-core`. Expected: PASS,
  including the 12a slot-bound tests: the override entries reuse slots
  like any command.
- [ ] **Step 5: Commit** as `Stage 12c T1: command overrides`.

### Task 2: Plugin lifecycle — the request, the commands, `Host` by name

**Files:**
- Modify:
  - `crates/flash-core/src/editor/commands.rs` (`Request::Plugin`, `PluginOp`);
  - `crates/flash-core/src/editor/builtin.rs` (the four commands);
  - `crates/flash-core/src/lib.rs` (export `PluginOp`);
  - `crates/flash-plugin/src/lib.rs` (`Host`).
- Test:
  - `crates/flash-core/src/editor/commands_tests.rs` (requests);
  - `crates/flash-plugin/src/lifecycle_tests.rs` (new);
  - `crates/flash-plugin/src/tests.rs` (moved to the new `Host`
    signatures).

**Interfaces:**
- Consumes: Task 1's overrides, which `unload` must remove (they go with
  `remove_owner`).
- Produces:
  - In the core:
    - `pub enum PluginOp { Load { path: PathBuf }, Unload { name: String
      }, Reload { name: String }, List }`;
    - `Request::Plugin { by: Owner, op: PluginOp }`.
  - In `flash-plugin`:
    - `Host::load(&mut self, ed, name: &str, source: &str) ->
      Result<Effects, PluginError>`;
    - `Host::unload(&mut self, ed, name: &str) -> Option<Effects>`
      (`None` if not loaded);
    - `Host::reload(&mut self, ed, name: &str, source: &str) ->
      Result<Effects, PluginError>`;
    - `Host::owner(&self, name: &str) -> Option<Owner>`;
    - `Host::names(&self) -> impl Iterator<Item = &str>`;
    - `Host::serve(&mut self, ed, by: Owner, op: PluginOp, read: &dyn
      Fn(&Path) -> io::Result<String>) -> Effects`;
    - `Host::set_limits(&mut self, Limits)`;
    - `Host::set_init(&mut self, path: &Path)` (names the init script:
      its plugin is `init`, which may load plugins per Q6, and relative
      `load_plugin` paths resolve against its directory).

  `PluginId` goes. A plugin records the path it was loaded from, for
  reload.

- [ ] **Step 1: Write the failing tests.**
  - **Core:** `plugin_commands_queue_requests_with_the_acting_owner`.
    `:plugin-load a/b.luau` while nothing acts queues
    `Plugin { by: BUILTIN, op: Load { path: "a/b.luau" } }`. Run inside
    `acting_as(p, ..)`, the request has `by: p`. `plugin-unload`,
    `plugin-reload` and `plugin-list` queue their ops, and
    `plugin-unload` with no argument says `plugin-unload: a plugin name`.
  - **`lifecycle_tests.rs`**, with `read` a closure over a `HashMap` of
    fake files:
    - `loading_a_name_twice_is_refused`: the message is `lines is already
      loaded; plugin-reload lines`.
    - `reload_with_a_syntax_error_keeps_the_old_version`: the old
      command still runs, and the error is the message.
    - `reload_with_a_runtime_error_leaves_it_unloaded_and_says_so`.
    - `a_plugin_cannot_load_through_a_user_command`: a plugin command
      does `ed:run("plugin-load", "x.luau")`. `serve` with `by` as that
      plugin's owner refuses with `plugin p may not load plugins`, and
      `read` is never called (it counts its calls).
    - `the_init_plugin_may_load_and_a_plugin_may_unload_itself`.
    - `unloading_in_use_restores_mode_keys_overrides_and_markers`: a
      plugin with a mode, a key layer, an override of `delete-selection`
      and a marker, with the view in its mode. After unload, the view is
      in normal mode, `d` deletes, the document has no markers, and the
      returned `Effects` has `mode`, `markers` and `selection` set.
    - `a_thousand_reloads_keep_memory_and_slots` (moved from 12b's M6):
      `used_memory` is within 64 KiB of its value after the first
      reload, and `registry_slots()` is unchanged.
    - `effects_noted_while_loading_are_returned_by_load`: a chunk that
      calls `ed:notify` at load returns `Effects { message: true, .. }`,
      and the next command's effects don't carry it (the 12b minor).
    - `plugin_list_names_the_loaded_plugins`: the message is `plugins:
      init, lines`.
- [ ] **Step 2: Run** `cargo test -p flash-core commands_tests` and
  `cargo test -p flash-plugin`. Expected: FAIL to compile.
- [ ] **Step 3: Implement.**
  - The core commands parse their argument, and `push_request`.
  - `Host` keeps `Vec<Plugin>` with a name, owner, path and env. A
    plugin's entry is removed on unload, so no empty slots build up.
  - `reload` calls `lua.load(source).into_function()` before it unloads.
  - `unload` returns `Effects { mode, markers, selection, text, scroll,
    message: false, .. }`, so the frontend redraws everything it can
    hold stale.
  - `load` returns its `settle`d effects, `shared.fx` included.
- [ ] **Step 4: Run** `cargo test -p flash-core -p flash-plugin`.
  Expected: PASS.
- [ ] **Step 5: Commit** as `Stage 12c T2: plugin lifecycle and its
  authority check`.

### Task 3: The script API

**Files:**
- Create:
  - `crates/flash-plugin/src/api.rs`: the handle's methods, moved from
    `boundary.rs`'s `register_editor` and extended;
  - `crates/flash-plugin/src/api_tests.rs`.
- Modify:
  - `crates/flash-plugin/src/boundary.rs`, which keeps the VM, `enter`,
    `settle`, the command and hook bodies, and gains the `View` `__eq`
    and event tables;
  - `bench/plugins/{standing,churn,operator}.luau`, for the new
    signatures.

**Interfaces:**
- Consumes:
  - Task 1's `override_command` and `run_beneath`;
  - Task 2's `Request::Plugin` (for `ed:load_plugin` and `ed:unload`).
- Produces: the methods below, with `MAX_BULK: usize = 1 << 20`. Offsets
  are bytes and 0-based, lines are 0-based, and a view argument is a
  `View` (written `v` below). Every array in or out is a flat Lua
  sequence.

| Method | Returns | Bound / errors |
|---|---|---|
| `focus()` | View or nil | |
| `revision(v)`, `len(v)`, `line_count(v)` | integer | |
| `text(v, from, to)` | string | ≤ 1 MiB; char boundaries |
| `lines(v, offsets)` | line of each offset | ≤ `MAX_BULK` |
| `line_spans(v, lines)` | `start, end` per line, `end` past the terminator | ≤ `MAX_BULK` |
| `ranges(v)` / `set_ranges(v, flat, primary?)` | `anchor, head` pairs; primary 1-based, default 1 | ≤ `MAX_BULK` |
| `propose(v, revision, edits)` | new revision, or `nil, "stale"` | `from, to, text` triples, sorted; ≤ `MAX_BULK` |
| `state(v, key[, value])`, `clear_state(v, key)` | the value | 256 keys per view (P5) |
| `command(name, doc, fn)`, `override(name, doc, fn)` | | `fn(ed, arg, count)` |
| `run(name, arg?, count?)`, `run_beneath(name, arg?, count?)` | | nesting 64 |
| `mode(name, {insert?, extend?, cursor?})` | | cursor `"block"`, `"bar"` or `"underline"` |
| `mode_of(v)` / `set_mode(v, name)` | mode name | |
| `bind(mode, {keys = command, …})` | | replaces the plugin's layer for that mode |
| `option{name, doc, kind, default, min?, max?, choices?, max_len?}` | | kind `"bool"`, `"int"`, `"choice"` or `"string"` |
| `get(name, v?)` / `set(name, value, v?)` | the value | view scope with `v`, else global |
| `mark(v, ranges, scope)` / `unmark(v)` | count | ≤ `MAX_BULK` |
| `on(kinds, fn)` | | `fn(ed, events)` (Q9) |
| `notify(text)` | | |
| `load_plugin(path)` | | the init script only (Q5, Q6) |
| `unload()` | | queues the caller's own unload |

The flags map as follows: `insert` sets `insert_unbound`, and
`min_grapheme` is `not insert`. Integers must be whole: a fraction is
refused with `offsets are whole numbers` (the 12b minor).

- [ ] **Step 1: Write the failing tests** in `api_tests.rs`, one or more
  per row, each through a loaded chunk:
  - `bulk_lines_and_spans_match_the_text`: on `"a\nbb\r\nccc"`,
    `lines({0,2,4,7})` is `{0,1,1,2}`, `line_spans({0,1,2})` is
    `{0,2, 2,6, 6,9}`, and `line_count` is 3.
  - `a_bulk_call_over_max_bulk_is_refused` (a sequence of `MAX_BULK + 2`).
  - `a_fractional_offset_is_refused` (`propose` and `text`).
  - `set_ranges_with_a_primary`: the primary is 2 of 2.
  - `clear_state_forgets_the_key`.
  - `an_override_from_a_script_wraps_the_native_command`:
    `ed:override("delete-selection", "", function(ed) ed:notify("w");
    ed:run_beneath("delete-selection") end)`. `d` on `"abc"` gives `"bc"`
    and the message `w`.
  - `a_script_mode_with_flags`: an `insert = true` mode with a bar cursor
    takes typed text, and `mode_of(focus)` is its name.
  - `a_script_option_validates_and_reads_per_view`: `kind = "int", min =
    1, max = 9`. `set("o", 12)` fails with the option error, and `set("o",
    3, v)` then `get("o", v)` is 3 while `get("o")` is the default.
  - `marks_decorate_and_unmark_removes_them`: two ranges give two markers
    in namespace `p`, with the scope interned and `Effects.markers` set;
    `unmark` gives 0.
  - `hooks_get_one_table_per_event`: after a typed character, the batch
    contains `{kind="document", revision=…}` and `{kind="selection",
    view=…}`, and `events[2].view == ed:focus()` is true.
  - `load_plugin_is_the_init_scripts_alone`: from a plugin it errors with
    `load_plugin: only the init script loads plugins`; from `init` it
    queues `Load` with the path resolved against the directory of the
    path given to `Host::set_init`.
  - The 12b tests in `tests.rs` and `operator_tests.rs` still pass on the
    migrated plugins.
- [ ] **Step 2: Run** `cargo test -p flash-plugin`. Expected: FAIL.
- [ ] **Step 3: Implement the table.** Each method is a thin adapter over
  the existing core call, and errors cross as `mlua::Error::runtime` with
  the core error's text. Two methods need more:
  - `mark` registers the namespace on first use
    (`register_namespace(plugin name, owner)`), and builds
    `MarkerSpec::new(..)` with `decoration: Some(ed.scope(scope))`.
  - `load_plugin` needs the init script's directory, so the `Host` puts
    it in `Shared`.
- [ ] **Step 4: Run** `cargo test -p flash-plugin` and `cargo bench -p
  flash-plugin --bench vm --no-run` (the bench builds against the
  migrated plugins). Expected: PASS.
- [ ] **Step 5: Commit** as `Stage 12c T3: the script API`.

### Task 4: The app: the init script, plugin requests, limits, the collector

**Files:**
- Modify:
  - `crates/flash-core/src/editor/options.rs` and the built-in option
    list (the three `plugin-*` options of Q7, as `OptionId` constants);
  - `apps/flash/src/main.rs`:
    - `--init <file>` replaces `--plugin`;
    - `FLASH_PLUGIN_GC` goes;
    - the `Host` becomes an `Option`, created on the first plugin
      request;
    - the collector steps after each frame (Q8);
  - `apps/flash/src/requests.rs`: `Settings::init_path`, and serving
    `Request::Plugin` through `Host::serve` with `fs::read_to_string`;
  - `bench/pty_burst.py`: `--plugin` writes a temporary init script that
    calls `ed:load_plugin(abs)` per file, and `--init` passes one
    through.
- Test:
  - `apps/flash/src/requests_tests.rs` (paths);
  - `apps/flash/tests/pty.rs`, where the 12b `--plugin` tests are
    rewritten.

**Interfaces:**
- Consumes: Task 2's `Host::{serve, set_limits, set_init, load}`.
- Produces:
  - `Settings { init: Option<PathBuf>, .. }`;
  - `Settings::init_path(cli: Option<PathBuf>) -> Option<PathBuf>`, with
    the same rules as `config_path`, and the file name `init.luau`;
  - `limits_from(editor: &Editor) -> Limits` in `requests.rs`.

- [ ] **Step 1: Write the failing tests.**
  - `init_path_follows_xdg_then_home` and `init_path_prefers_the_cli`,
    mirroring the `config_path` tests.
  - **pty tests:**
    - `an_init_script_loads_a_plugin_whose_command_runs`: init calls
      `ed:load_plugin("p.luau")` next to it, and `:p-hello` shows its
      message.
    - `a_broken_init_script_is_reported_and_config_still_applies`: for
      each of a syntax error, `error("x")` and `while true do end`, the
      status shows `init:`, and a `config.toml` key binding still works.
    - `plugin_unload_from_the_prompt_redraws`: the plugin's mode is
      shown on the status line, then `:plugin-unload p` shows `NOR`.
    - `plugin_reload_picks_up_an_edited_file`.
    - `plugin_limits_follow_the_options`: with `plugin-command-ms = 5`
      in `config.toml`, a 1-second busy loop command is interrupted, and
      the status shows `interrupted` within 1 s.
  - The existing `config-reload` pty tests still pass.
- [ ] **Step 2: Run** `cargo test -p flash --lib` and `cargo test -p
  flash --test pty`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - The init script loads through `Host::load(editor, "init", source)`
    after `set_init`, then the requests it queued are served.
  - After `config-reload`, the app calls `host.set_limits(limits_from(ed))`.
  - An absent init file creates no VM.
- [ ] **Step 4: Run** the gate commands. Expected: PASS.
- [ ] **Step 5: Commit** as `Stage 12c T4: the init script and plugin
  requests in the app`.

### Task 5: Traces record the init script

**Files:**
- Modify:
  - `crates/flash-core/src/trace.rs` (`TraceHeader.init: Option<u64>`,
    `#[serde(default, skip_serializing_if = "Option::is_none")]`;
    `TRACE_VERSION` stays 1, because the field is additive);
  - `apps/flash/src/main.rs`:
    - recording (`FLASH_TRACE=<file>`) fills `init` with the init
      script's `content_hash`;
    - `--replay <trace>` takes `--init <file>` as it takes `--config`,
      loads that init script, serves `Request::Plugin`
      synchronously as it serves searches, and warns as it does for
      config: `the trace was recorded with init {recorded}, replaying
      with {given}`.
  - Struct literals of `TraceHeader` in tests gain `init: None`.
- Test: `crates/flash-core/src/trace_tests.rs` and `apps/flash/tests/pty.rs`.

- [ ] **Step 1: Write the failing tests.**
  - `a_header_without_init_reads_as_none`: a version 1 header from
    before this task parses.
  - **pty:** `a_trace_recorded_with_an_init_plugin_replays_identically`:
    record `space l j J esc` under `FLASH_TRACE` with `lines.luau`
    loaded from the init script, then `--replay` with the same `--init`:
    the same final text, and no warning. Replaying without `--init`
    warns.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** →
  PASS.
- [ ] **Step 5: Commit** as `Stage 12c T5: traces record the init script`.

### Task 6: The demonstration: `plugins/lines.luau`

**Files:**
- Create:
  - `plugins/lines.luau`, about 150 lines;
  - `crates/flash-plugin/src/lines_tests.rs` (loads it with
    `include_str!`).
- Test: also one pty test in `apps/flash/tests/pty.rs`.

**Interfaces:**
- Consumes: only Task 3's API. No Rust changes.
- Produces: the mode `lines`, these commands, and the option
  `lines-highlight`:
  - `lines-enter`
  - `lines-down`, `lines-up`
  - `lines-extend`
  - `lines-move-down`, `lines-move-up`
  - `lines-leave`

  The bindings are `space l` in normal mode, and in `lines` mode `j`,
  `k`, `x`, `J`, `K`, `d` (`delete-selection`), `y` (`copy`), `esc` and
  `i` (`insert-mode`).

- [ ] **Step 1: Write the failing tests** in `lines_tests.rs`. Ranges are
  written `(anchor, head)`, head exclusive. The text is `"a\nbb\nccc\n"`
  unless stated.
  - `entering_selects_the_line`: cursor at 3, then `space l`, gives mode
    `lines` and selection `(2,5)`.
  - `j_and_k_move_by_lines_with_a_count`: `j` gives `(5,9)`; `k k` from
    there gives `(0,2)`; `2 j` from line 0 gives `(5,9)`; `j` on the last
    line stays put.
  - `x_extends_down`: from line 0, `x` gives `(0,5)`.
  - `K_moves_a_line_up`: line 1 gives `"bb\na\nccc\n"` and `(0,3)`. Then
    `u` gives `"a\nbb\nccc\n"`, in one undo step.
  - `J_moves_a_line_down`: line 1 gives `"a\nccc\nbb\n"` and `(6,9)`.
  - `moving_past_either_end_does_nothing`: `K` on line 0 and `J` on line
    2 leave the text and revision unchanged.
  - `the_last_line_without_a_newline`: in `"a\nbb"`, `K` on line 1 gives
    `"bb\na"` with `(0,3)`, and `J` on line 0 gives `"bb\na"` with
    `(3,4)`.
  - `crlf_lines_stay_crlf`: in `"a\r\nbb\r\n"`, `K` on line 1 gives
    `"bb\r\na\r\n"`.
  - `several_ranges_move_as_blocks`: ranges on lines 0 and 1, then `J`,
    give `"ccc\na\nbb\n"` with `(4,6), (6,9)`.
  - `the_highlight_survives_its_move_and_goes_at_the_next`: after `K`,
    the document has 1 marker in namespace `lines`; after `j`, it has 0.
    With `:set lines-highlight false`, `K` adds none.
  - `esc_leaves_and_d_deletes_lines`: `d` on line 1 gives `"a\nccc\n"`,
    and `esc` gives normal mode.
  - `space_l_is_unbound_in_the_defaults`: with no plugin, the default
    keymap resolves no binding for `space l`.
  - `unloading_lines_mid_use`: unloading in `lines` mode with a highlight
    gives normal mode, 0 markers, and `space l` does nothing.
  - **pty:** `the_lines_mode_moves_a_line_up_in_the_terminal`, through an
    init script.
- [ ] **Step 2: Run** `cargo test -p flash-plugin lines_tests`. Expected:
  FAIL (the file doesn't exist).
- [ ] **Step 3: Write `plugins/lines.luau`.** It reads the selection once
  (`ranges`), maps the ends to lines once (`lines`), and merges the lines
  into contiguous blocks. For a move, it reads each block and its
  neighbour line (`line_spans`, then `text`) and proposes all the swaps
  in one `propose`, then sets the moved ranges.
  - **The missing final newline:** when the swap involves the last line
    and that line has no terminator, the moved text gains the document's
    line ending and the line that becomes last loses it. That is
    `"\r\n"` if the block's own terminator is `"\r\n"`, else `"\n"`.
  - **The highlight:** the hook on `selection,mode` clears marks only
    once the view state is `"shown"`. The move itself sets `"fresh"`,
    which the hook turns into `"shown"`, so the move's own events don't
    clear its highlight.
- [ ] **Step 4: Run** the tests. Expected: PASS.
- [ ] **Step 5: Commit** as `Stage 12c T6: the lines mode, written as a
  plugin`.

### Task 7: The standing benchmark with plugins, the docs, the report

**Files:**
- Modify:
  - `crates/flash-plugin/benches/vm.rs`, with two new groups:
    - `gc_step_idle`: a step with nothing to collect;
    - `hook_event_tables`: a selection change plus flush, with a hook
      receiving Q9's tables.
  - `README.md` (plugins and init in usage); `docs/STATUS.md`;
    `docs/DECISIONS.md` (the rulings);
  - the plan's status line.
- Create:
  - `docs/reference/plugins.md`: the API table from Task 3, with the
    sandbox, the limits as options, the init script, the lifecycle
    commands, and the limitation that the interrupt can't pre-empt a host
    call, which is why every host call is bounded;
  - `docs/reference/out-of-process-extensions.md` (Q12);
  - `docs/stages/stage-12c.md`.

- [ ] **Step 1: Measure.** `cargo bench -p flash-plugin --bench vm`.
  Then `python3 bench/pty_burst.py target/release/flash burst spaced`,
  three runs each with:
  - no plugin;
  - `--plugin bench/plugins/standing.luau`;
  - `--plugin bench/plugins/standing.luau --plugin plugins/lines.luau`.

  Expected (report-only, but the report must say which held): the
  `command` stage p99 with `standing.luau` is within 10 µs of 12b's
  M7 (68.8–75.1 µs spaced, 51.3–58.7 µs burst). Loading `lines` adds
  one light hook to every key (its `selection,mode` hook reads one
  view-state entry and returns), so its cost should be within the
  run-to-run spread of `standing.luau` alone.
- [ ] **Step 2: Run the PLAN Stage 12 test list** and map each item to
  its test in the report:
  - register;
  - override;
  - unload;
  - reload repeatedly;
  - plugin error;
  - runaway loop interrupted;
  - stale proposed edit rejected;
  - state cleanup;
  - standing benchmark with plugins enabled.
- [ ] **Step 3: Write the docs** listed above. Then run the gate commands
  and `PROPTEST_CASES=1000 cargo test -p flash-plugin`. Expected: PASS.
- [ ] **Step 4: Commit** as `Stage 12c T7: measurements, API reference,
  out-of-process note, report`.
- [ ] **Step 5: Review.** Do the branch review without a paid agent (the
  owner's instruction of 2026-11-27), apply the fixes, each with a test
  that fails first, and write the report. Then **stop for the owner's
  approval of 12c**, which closes Stage 12.

## Not in 12c

- Grants of file, process or network access to plugins.
- `Scope::Language` (P3).
- `luau-jit` (P9).
- Checking the clock less often in the interrupt (12b's 5.3× tight-loop
  cost; the boundary has no tight-loop consumer yet).
- An operator-target registry and `.` repeat: native, in Stage 13
  (DECISIONS 136).
- Plugin package management.
- Plugin hot reload on file change.
