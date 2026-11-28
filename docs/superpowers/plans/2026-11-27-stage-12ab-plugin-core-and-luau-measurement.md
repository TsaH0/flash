# Stage 12a–12b: plugin-ready core, and the Luau measurement — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** approved by the owner 2026-11-28 ("start with next stage");
P1–P10 are DECISIONS 122–131. Executing inline; ledger in
`.superpowers/sdd/2026-11-27-stage-12ab-plugin-core-and-luau-measurement/`.

**Goal:** make `flash-core` safe to extend at run time (owners, registries
that reuse their slots, owned option kinds, revision-checked proposals,
per-view plugin state, owned pending work), then embed Luau and measure
it against the real editor before the plugin API is designed, ending in
a written gate for Stage 13's operator-pending and `.` repeat.

**Architecture:**
- **12a is Rust only.** `flash-core` gains no dependency on the VM: every
  addition is a plain API (`new_owner`, `propose`, `set_view_state`,
  `acting_as`) that a Rust test can drive, and that Luau will reach
  through an adapter.
- **12b adds `crates/flash-plugin`**, the only crate that links `mlua`.
  It owns the VM (`Host`); registrations it makes in the core are
  ordinary `Arc<dyn Fn(&mut Editor, ...)>` closures that hold a cheap
  `mlua::Lua` handle and a `RegistryKey`. Each entry into a script lends
  the `&mut Editor` the closure was called with, for that call only,
  through `mlua::Scope` (P8). The binary loads one plugin file behind an
  experimental flag so the pty benchmarks can measure it.
- **12c (API, sandbox policy, budgets, init script, the demonstration
  mode) is planned after 12b's report**, as PLAN Stage 12 requires
  ("report the numbers before building the full API"). Its outline is
  at the end; it is not part of this approval.

**Tech Stack:** Rust 1.89 floor (unchanged). New in 12b only:
`mlua =0.12.1` (`default-features = false, features = ["luau"]`),
bringing `mlua-sys 0.12.0`, `luau0-src 0.21.0+luau736` (Luau 0.736,
vendored C++ built by `cc` with `-std=c++17`), and, in the spike's lock
file, `cc 1.11.2`, `jobserver 0.1.35`, `pkg-config 0.3.34`, `rustc-hash
2.1.3` that Flash's lock does not have yet (Task 5 records the
workspace's actual lockfile diff); all in the offline cache, all
declaring Rust ≤ 1.88. 12a adds no dependency.

**Spec:**
- `docs/PLAN.md` §2.10 (three tiers, D4, the hot-path rule), §2.11
  (registrations, option scopes, the Luau init script), §6 (quality bar:
  no dangling registration, no per-key cost growing with session length,
  no `Rc<RefCell>` state graph, no global mutable state), Stage 12 and
  Stage 13;
- the owner's request of 2026-11-27 (12a contents, the measurement
  subtask's three questions, the Stage 13 gate);
- DECISIONS 044 (grid trade-off, deferred again), 053/091 (Rust floor).

**Evidence already gathered (scratchpad spike, not in the repo; 12b
repeats it in the workspace):** `mlua 0.12.1` + `luau` resolves and builds
offline with GCC 16.2.1: clean release build of a one-file crate 39 s wall,
87 s CPU, binary 2.4 MB. `Lua::scope` +
`Scope::create_any_userdata_ref_mut(&mut T)` with
`Lua::register_userdata_type::<T>` lends a foreign type to scripts with
no trait impl and no `unsafe`; a re-entrant primitive must be an
`add_function` using `AnyUserData::borrow_mut_scoped` (an `add_method_mut`
refuses a second level: "mutable callback called recursively"); an inner
script touching the outer handle gets "error mutably borrowing
userdata"; a handle kept past its scope gets "userdata has been
destructed". Hot loop, release, 200 000 samples: an entry with a scoped
handle p50 205–674 ns, p99 365–966 ns, one 112 µs outlier; script→host
call 71 ns; interrupt stopped `while true do end` 1 ms after a 20 ms
budget.

## Proposed decisions (for approval)

- **P1 — Owners are allocated, never reused.** `Editor::new_owner(name)`
  hands out `Owner(3..)`; a removed owner stays retired, and registering
  anything under a retired owner is refused (`OwnerError::Retired`), so a
  plugin's closure still running after its own unload cannot leak a
  registration. `u32` owners; exhaustion is an error, not a wrap.
- **P2 — Registries reuse slots behind generations.** One crate-private
  `Slots<T>` (vector of `{generation, Option<T>}` plus a free list) backs
  commands, hooks, modes, options, marker namespaces and languages. IDs
  become `{index: u32, generation: u32}`; the built-in constants
  (`ModeId::NORMAL`, `OptionId::TAB_WIDTH`, …) keep their indices at
  generation 0 (built-ins are never removed). A stale ID resolves to
  nothing. A slot whose generation reaches `u32::MAX` is retired, not
  reused. Iteration is by index (no caller depends on registration order
  today: checked in Task 1); hook delivery keeps subscription order
  through an ordered list of live IDs.
- **P3 — Option kinds own their data.** `OptionKind::Choice(Arc<[Box<str>]>)`,
  new `OptionKind::Str { max_len: usize }` and `OptionValue::Str(Arc<str>)`;
  both enums become `Clone`, not `Copy`. Hot-path reads stay field reads
  of the resolved `ViewOptions`. `Scope::Language` (§2.11) stays out of
  Stage 12: nothing in 12 needs it.
- **P4 — Proposals are checked against one revision, not mapped.**
  `Editor::propose(view, expected, txn)` commits only if the document is
  still at `expected`; otherwise `ProposeError::Stale { expected,
  current }` and nothing changes. Mapping a stale proposal through the
  revision log is not offered: a plugin re-reads and retries.
- **P5 — Per-view plugin state is owned by the core, opaque to it.**
  `(view, owner, key) → Arc<dyn Any>`, at most 256 keys per (view, owner);
  dropped when the view closes or the owner is removed. `Arc`, not `Box`,
  because `Editor` is `Clone`; values are replaced, not mutated in place.
- **P6 — Pending work is owned by whoever was acting.**
  `Editor::acting_as(owner, f)` sets the acting owner for `f` (nested
  calls restore it). Work started while a plugin acts is recorded under
  it: runs (`RunId`), language-server calls (`Call::id`), the picker
  (`PickerId`), deadlines. `remove_owner` stops its runs (queues
  `StopRun`), forgets its calls (late replies are dropped), closes its
  picker and clears its deadlines. Queued `Save`/`Open` requests are left
  to finish: they change only core state, and dropping a save loses data.
  `Request` and the frontends do not change.
- **P7 — Custom motions and text objects are in Stage 12 as bulk
  selection commands; a motion/object registry is out.** A Luau motion is
  a command that reads every range of the selection at once and sets the
  new selection at once (`Editor::selection`, `Editor::set_selection`,
  both existing and validated). No per-range or per-character host call.
  A registry of operator targets (what `d` composes with) is a Stage 13
  question, decided by the gate in P10.
- **P8 — The Rust↔Luau boundary.** `flash-core` never links `mlua`. The
  VM lives in `flash-plugin::Host`, owned by the binary's main thread.
  An entry into a script is `lua.scope(|s| { let ed =
  s.create_any_userdata_ref_mut(editor)?; f.call(ed) })`, `Editor`
  registered once with `register_userdata_type::<Editor>`. Leaf
  primitives are methods; a primitive that can re-enter the VM (running a
  command, delivering hooks) is an `add_function` that takes the handle
  as `AnyUserData` and works inside `borrow_mut_scoped`, lending a
  reborrow to the nested scope. Nesting is bounded at 64 (refused past
  it, as `command nesting over 64`). No `unsafe` in `flash-plugin`
  (`#![forbid(unsafe_code)]`); no `Rc<RefCell>` in our code (mlua's own
  internals are a dependency's, as frizbee's SIMD `unsafe` is). Rejected:
  plugin commands as deferred `Request`s (macro replay would run them out
  of order); the VM inside `Editor` (aliasing on re-entry, and C++ in
  every core test); mlua's `send` feature (a lock per call for no use:
  the VM never leaves the main thread).
- **P9 — The VM's build.** `mlua =0.12.1`, `luau` only: no `luau-jit`
  (native code generation: measure later if the gate asks), no `send`,
  `async`, `serialize` or `macros`. Building now needs a C++17 compiler
  (`c++`/`g++`/`clang++` on `PATH`, or `CXX`); README's requirements say
  so. The Rust floor stays 1.89.
- **P10 — The Stage 13 gate (written in 12b's report, decided by the
  owner).** Operator-pending composition (`dw`, `ci"`) and `.` repeat may
  live in Luau only if every check G1–G5 in Task 7 passes, and then only
  with the owner's written amendment of §2.10's hot-path rule ("ordinary
  editing never enters the VM"), recorded as a DECISIONS entry. If any
  check fails, they are native primitives in `flash-core` (Stage 13
  adds a target registry and a repeat record there) and §2.10 stands.

## Global Constraints

- Rust floor **1.89**; `cargo build --offline --locked` must pass; no
  dependency beyond those named in Tech Stack.
- `flash-core`: `#![forbid(unsafe_code)]` stays; it gains no `mlua`, no
  C++ build; no `Rc<RefCell>` state graph, no global mutable state (§6).
- `flash-plugin`: `#![forbid(unsafe_code)]`.
- Every registry operation stays O(1) or O(live entries), never
  O(entries ever registered) (§6: no per-key cost growing with session
  length).
- Hot path: typing, deleting, built-in motions and rendering never enter
  the VM (§2.10), in 12a and 12b alike.
- One local commit per task on branch `stage-12` (from `main` at
  `7c6ab04`), never pushed; DECISIONS and STATUS updated per PLAN §3.
- Stage gate per PLAN §3 after Task 4 (12a) and after Task 7 (12b), each
  with its `docs/stages/stage-12a.md` / `stage-12b.md`; stop for the
  owner's approval after each.

## Review Focus

1. **A plugin that removes its own owner from inside its own command or
   hook**: the running body finishes, later registrations by it are
   refused, nothing it registered stays reachable. (Task 1 and Task 4
   tests.)
2. **An ID kept across a reload** (a key binding resolved to a
   `CommandId`, a document's `LanguageId`, a view's `ModeId`): after the
   slot is reused it must resolve to nothing, never to the new occupant.
   (Task 1 test `a_stale_id_never_reaches_a_reused_slot`.)
3. **A hook that subscribes or unsubscribes hooks while a batch is
   delivered**: each live subscriber gets the batch once, in
   subscription order; a removed one gets nothing more. (Task 1 test.)
4. **A proposal after undo returned the text to what the plugin read**:
   revisions are monotonic, so it is still stale and refused. (Task 3
   test.)
5. **A script that never returns while calling host primitives in a
   loop**, and one that hits the memory limit mid-command: interrupted
   or refused, the editor unchanged except for transactions already
   committed whole. (Task 5 tests.)

## File structure

| File | Task | Responsibility |
|---|---|---|
| `crates/flash-core/src/editor/slots.rs` (new) | 1 | `Slots<T>`, generational keys |
| `crates/flash-core/src/editor/owner.rs` | 1 | owner records, `new_owner`, retirement |
| `editor/{command,hooks,mode,options,markers,syntax}.rs` | 1 | registries on `Slots` |
| `editor/options.rs`, `editor/config.rs` | 2 | owned `Choice`, `Str` |
| `crates/flash-core/src/editor/propose.rs` (new) | 3 | `propose`, `ProposeError` |
| `crates/flash-core/src/editor/plugin_state.rs` (new) | 4 | view state, acting owner, owned work |
| `crates/flash-plugin/` (new crate) | 5–6 | `Host`, the boundary, benches |
| `apps/flash/src/main.rs` | 6 | `--plugin <file>` (experimental) |
| `bench/plugins/*.luau` (new) | 6–7 | measurement plugins |
| `docs/stages/stage-12a.md`, `stage-12b.md` | 4, 7 | reports and gates |

---

## 12a — the plugin-ready core

### Task 1: Owners, and registries that reuse their slots

**Files:**
- Create: `crates/flash-core/src/editor/slots.rs` (+ `slots_tests.rs`)
- Modify: `editor/owner.rs`, `editor/command.rs`, `editor/hooks.rs`,
  `editor/mode.rs`, `editor/options.rs`, `editor/markers.rs`,
  `editor/syntax.rs`, `syntax/mod.rs` (`LanguageId`), `editor/mod.rs`
  (fields `namespaces`, `languages`, `remove_owner`)
- Test: `crates/flash-core/src/editor/owner_tests.rs` (new)

**Interfaces:**
- Produces:
  - `pub(crate) struct Slots<T>`; `insert(&mut self, T) -> SlotKey`,
    `remove(&mut self, SlotKey) -> Option<T>`, `get(&self, SlotKey) ->
    Option<&T>`, `get_mut`, `iter(&self) -> impl Iterator<Item =
    (SlotKey, &T)>` (by index), `len()` (live), `capacity()` (slots).
  - `pub(crate) struct SlotKey { index: u32, generation: u32 }`; IDs
    `CommandId`, `HookId`, `ModeId`, `OptionId`, `NamespaceId`,
    `LanguageId` wrap it; built-in constants are `const` at generation 0.
  - `Editor::new_owner(&mut self, name: &str) -> Result<Owner, OwnerError>`;
    `Editor::owner_name(&self, Owner) -> Option<&str>`;
    `pub enum OwnerError { Retired(Owner), Exhausted }`; every
    `register_*` returns its error type with a `Retired` case (or wraps
    `OwnerError`) for a retired owner.

- [ ] **Step 1: Check iteration-order callers.** `grep -rn
  "commands().iter()\|modes().iter()\|options().iter()" crates apps`:
  every caller either counts or sorts; if one relies on registration
  order, sort it by name there and say so in the commit.
- [ ] **Step 2: Write the failing tests** in `slots_tests.rs` and
  `owner_tests.rs`:
  - `slots_reuse_freed_slots_with_a_new_generation`: insert a, remove a,
    insert b → same index, generation + 1; `get(old key) == None`.
  - `a_slot_at_the_last_generation_is_retired`.
  - `reloading_a_plugin_a_thousand_times_keeps_capacity_bounded`: per
    cycle `new_owner`, register 3 commands, 2 hooks, 1 mode, 1 option, 1
    namespace, 1 language, then `remove_owner`; after 1 000 cycles each
    registry's `capacity()` ≤ its built-in count + the per-cycle count.
  - `a_stale_id_never_reaches_a_reused_slot`: keep `CommandId` of command
    `x` (owner A), remove A, register `y` (owner B) in the reused slot;
    `commands().info(old_id) == None`, running a binding resolved to
    `old_id` does nothing and says `no command`.
  - `hooks_deliver_in_subscription_order_across_slot_reuse`: subscribe
    h1, h2, h3; unsubscribe h1; subscribe h4 (reuses h1's slot); one
    event → order h2, h3, h4.
  - `a_hook_changing_subscriptions_mid_batch_is_delivered_once`: h1
    unsubscribes h2 and subscribes h5 when called; one batch → h1 once,
    h2 never, h5 not in this batch, in the next.
  - `a_retired_owner_cannot_register`: `remove_owner(o)` then
    `register_command(.., o, ..)` → `Err(.. Retired(o))`.
  - `removing_its_own_owner_inside_its_command_finishes_cleanly`: command
    `c` of owner o calls `ed.remove_owner(o)` then tries to register;
    the run returns, the registration is refused, `commands().id("c")
    == None`.
  - `delivery_cost_does_not_grow_with_removed_hooks`: after 10 000
    subscribe/unsubscribe cycles, `Hooks` scans only live subscribers
    (assert on a crate-private `scanned` counter for one delivery: equal
    to the live count).
- [ ] **Step 3: Run them:** `cargo test -p flash-core --lib slots owner`
  → FAIL (types missing).
- [ ] **Step 4: Implement** `Slots<T>` and the owner records; move the six
  registries onto `Slots` (free list LIFO; hooks also keep `order:
  Vec<HookId>`, and delivery iterates a reused scratch copy of it, so a
  batch allocates nothing after warm-up).
- [ ] **Step 5: Run** `cargo test -p flash-core` and `cargo test
  --workspace` → PASS (existing ID-constant tests unchanged).
- [ ] **Step 6: Commit** `Stage 12a T1: owners and slot-reusing
  registries` (DECISIONS 122–131 for P1–P10 in this commit, marked
  approved).

### Task 2: Option kinds that own their data

**Files:**
- Modify: `crates/flash-core/src/editor/options.rs`,
  `editor/config.rs` (parsing `Str` values from TOML strings),
  built-in option registrations using `Choice`
- Test: `crates/flash-core/src/editor/options_tests.rs` (or the
  existing options test module)

**Interfaces:**
- Consumes: Task 1's `Owner`, `OptionId`.
- Produces: `OptionKind::{Bool, Int { min, max }, Choice(Arc<[Box<str>]>),
  Str { max_len: usize }}` (`Clone`, `PartialEq`); `OptionKind::choice(&[&str])
  -> OptionKind`; `OptionValue::{Bool, Int, Choice(u16), Str(Arc<str>)}`
  (`Clone`).

- [ ] **Step 1: Write the failing tests:**
  - `a_runtime_choice_option_owns_its_names`: names built from a `String`
    that is dropped before the option is read; set by name, read back.
  - `a_string_option_takes_strings_up_to_its_max`: `max_len: 8`;
    `"abcdefgh"` ok, `"abcdefghi"` → `OptionError::Invalid`.
  - `a_string_option_is_set_from_config`: `[options] my-str = "x"` for a
    registered `Str` option; a number there is a config error, startup
    continues.
  - `removing_the_owner_drops_its_choice_names` (an `Arc` count back to 1).
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement** (callers that matched
  `OptionValue` by `Copy` take a reference or clone; `ViewOptions`
  unchanged). **Step 4: Run** `cargo test --workspace` and `cargo bench
  -p flash-core --bench latency -- --quick` key resolution unchanged
  within noise → PASS.
- [ ] **Step 5: Commit** `Stage 12a T2: owned option kinds and string options`.

### Task 3: Revision-checked proposals

**Files:**
- Create: `crates/flash-core/src/editor/propose.rs` (+ tests file)
- Modify: `editor/mod.rs` (module, re-export), `lib.rs` (export
  `ProposeError`)

**Interfaces:**
- Produces: `Editor::propose(&mut self, view: ViewId, expected: Revision,
  txn: Transaction) -> Result<Revision, ProposeError>`;
  `pub enum ProposeError { Stale { expected: Revision, current: Revision },
  Editor(EditorError) }` (`Debug, Clone, PartialEq, Eq, Display, Error`).
  Same commit path as `commit` (one undo step, events emitted).

- [ ] **Step 1: Write the failing tests:**
  - `a_proposal_at_the_current_revision_commits`.
  - `a_stale_proposal_is_refused_and_changes_nothing`: text, selection,
    revision, history length all unchanged; error carries both revisions.
  - `a_proposal_after_undo_to_the_same_text_is_stale`: read at r1, edit,
    undo (text equals r1's) → `Stale`.
  - `an_invalid_proposal_is_an_editor_error_not_a_partial_commit`
    (changeset length mismatch).
  - proptest `proposals_commit_only_at_their_revision` (random edits,
    random expected revisions; at most the matching ones commit).
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run**
  `cargo test -p flash-core` with `PROPTEST_CASES=2000` for the new
  property → PASS.
- [ ] **Step 5: Commit** `Stage 12a T3: revision-checked proposals`.

### Task 4: Per-view plugin state, the acting owner, owned pending work; 12a gate

**Files:**
- Create: `crates/flash-core/src/editor/plugin_state.rs` (+ tests file)
- Modify: `editor/mod.rs` (`remove_owner`, view close path in
  `commands.rs::close_view_now`), `editor/compile.rs` (runs),
  `editor/lsp.rs` (calls), `editor/picker.rs` (picker), deadline owners
  in `auto_completion.rs`/wherever deadlines are set
- Create: `docs/stages/stage-12a.md`; Modify: `docs/STATUS.md`

**Interfaces:**
- Consumes: Task 1's `Owner`, retirement.
- Produces:
  - `Editor::set_view_state(&mut self, view: ViewId, owner: Owner, key:
    &str, value: Arc<dyn Any>) -> Result<Option<Arc<dyn Any>>,
    ViewStateError>`; `view_state(&self, view, owner, key) ->
    Option<&Arc<dyn Any>>`; `remove_view_state(&mut self, view, owner,
    key) -> Option<Arc<dyn Any>>`; `pub enum ViewStateError { NoView,
    Retired(Owner), TooMany }` (cap 256 keys per view and owner).
  - `Editor::acting_as<R>(&mut self, owner: Owner, f: impl FnOnce(&mut
    Editor) -> R) -> R`; `Editor::acting(&self) -> Owner` (`BUILTIN`
    unless inside `acting_as`; only work started while a non-built-in
    owner acts is recorded).
  - `remove_owner(owner)` additionally: drops its view state, queues
    `StopRun` for its runs, forgets its call IDs, closes its picker,
    clears its deadlines.

- [ ] **Step 1: Write the failing tests:**
  - `view_state_goes_with_its_view_and_its_owner`: set on v1 and v2 by o;
    close v1 → gone there; `remove_owner(o)` → gone on v2; `Arc` strong
    counts back to 1.
  - `view_state_is_capped_per_owner`: 257th key → `TooMany`.
  - `acting_as_nests_and_restores`.
  - `a_plugins_compile_is_stopped_when_it_is_removed`: inside
    `acting_as(o)` run `compile` with a command; `remove_owner(o)` →
    `take_requests` holds `StopRun(id)` for that run.
  - `a_reply_to_a_removed_plugins_call_is_dropped`: an LSP call made while
    acting as o; remove o; feeding its reply changes nothing (no popup,
    no jump).
  - `a_plugins_picker_closes_with_it`; `a_plugins_deadline_goes_with_it`.
  - `a_save_started_by_a_plugin_still_completes`: `write` while acting as
    o; remove o; `Editor::saved` for it still clears the modified flag.
  - `a_cloned_editor_shares_view_state_values` (Arc identity).
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** the
  stage gate (PLAN §3): `cargo fmt --all -- --check`, `cargo clippy
  --workspace --all-targets -- -D warnings`, `cargo test --workspace`,
  the T3 property at 10 000 cases, `cargo bench -p flash-core --bench
  latency` and `python3 bench/pty_burst.py target/release/flash burst
  spaced` against `main`: key p99 and request stage within noise (no
  per-key cost added) → PASS, numbers in `stage-12a.md`.
- [ ] **Step 5: Commit** `Stage 12a T4: view state, acting owner, owned
  work; gate`; then the independent review (PLAN §3 step 3), fixes,
  report, **stop for the owner's approval of 12a**.

---

## 12b — the Luau measurement

### Task 5: `flash-plugin`: the VM and the boundary

**Files:**
- Create: `crates/flash-plugin/{Cargo.toml, src/lib.rs, src/boundary.rs,
  src/tests.rs}`; Modify: `Cargo.toml` (workspace member, `mlua` in
  `[workspace.dependencies]` pinned `=0.12.1`), `README.md`
  (requirements: a C++17 compiler)

**Interfaces:**
- Consumes: Tasks 1–4 (`new_owner`, `remove_owner`, `register_command`,
  `subscribe`, `propose`, `set_view_state`, `acting_as`).
- Produces:
  - `pub struct Host` with `Host::new(limits: Limits) -> Result<Host,
    PluginError>`; `Host::load(&mut self, editor: &mut Editor, name:
    &str, source: &str) -> Result<PluginId, PluginError>`;
    `Host::unload(&mut self, editor: &mut Editor, id: PluginId)`;
    `Host::reload(..)` = unload + load under a new owner.
  - `pub struct Limits { memory: usize, command_budget: Duration,
    hook_budget: Duration }` (12b defaults: 16 MiB, 50 ms, 1 ms; 12c
    decides the shipped values).
  - The measurement API exposed to scripts (only what 12b measures; 12c
    designs the real one): `flash.command(name, fn(ed, arg))`,
    `flash.on(kind, fn(ed, events))`, handle methods `ed:ranges(view)` (all
    ranges as one array), `ed:set_ranges(view, ranges)`, `ed:text(view,
    from, to)` (at most 1 MiB per call, else an error), `ed:revision(view)`,
    `ed:propose(view, rev, edits)`, `ed:run(name, arg)` (re-entrant),
    `ed:state(view, key[, value])`.
  - `pub enum PluginError { Build(String), Load(String), Runtime(String),
    Interrupted, Memory }`.

- [ ] **Step 1: Write the failing tests** (`src/tests.rs`, all on a real
  `Editor`):
  - `a_script_command_runs_and_edits_through_a_proposal`.
  - `script_commands_nest_through_run_up_to_64`: `a` runs `b` runs `a`… →
    error `command nesting over 64` at depth 65, editor usable.
  - `an_inner_script_cannot_use_the_outer_handle` and
    `a_handle_kept_past_its_call_is_dead` (the spike's two errors).
  - `a_runaway_command_is_interrupted_at_its_budget` (`while true do
    end`, and a loop calling `ed:revision` forever): `Interrupted`
    within budget + 10 ms; editor unchanged.
  - `the_memory_limit_refuses_and_keeps_the_editor`: a script growing a
    table past 16 MiB → `Memory`; a proposal made before it stays, none
    is half-applied.
  - `unload_removes_everything_and_frees_the_vm_memory`: after 100
    load/unload cycles of a plugin with commands, hooks and view state,
    `editor` registries back to baseline capacity (Task 1's bound) and
    `Lua::used_memory()` after a full collect within 64 KiB of the first.
  - `a_plugin_unloading_itself_from_its_command_is_safe`.
  - `the_sandbox_has_no_io`: `io`, `os.execute`, `require`, `loadstring`
    absent; `os.time`/`math.random` absent or deterministic (trace
    replay, Task 7 G4).
- [ ] **Step 2: Run** `cargo test -p flash-plugin` → FAIL.
- [ ] **Step 3: Implement** per P8 (the spike's shape: `call_with_editor`,
  `register_userdata_type::<Editor>`, re-entrant `run` as `add_function`
  + `borrow_mut_scoped`); interrupt via `Lua::set_interrupt` with a
  per-entry deadline; memory via `Lua::set_memory_limit`; every entry
  wrapped in `editor.acting_as(owner, ..)`.
- [ ] **Step 4: Run** `cargo test --workspace` and `cargo build --offline
  --locked --release` → PASS; record the lockfile diff (exactly the
  crates in Tech Stack).
- [ ] **Step 5: Commit** `Stage 12b T5: flash-plugin and the Rust↔Luau boundary`.

### Task 6: The measurements

**Files:**
- Create: `crates/flash-plugin/benches/vm.rs` (criterion),
  `bench/plugins/standing.luau`, `bench/plugins/churn.luau`
- Modify: `apps/flash/src/main.rs` (`--plugin <file>`, experimental,
  loads one file through `Host` after the config; documented in `--help`
  as experimental, replaced in 12c by the init script),
  `apps/flash/Cargo.toml`

**Interfaces:**
- Consumes: Task 5's `Host`, `Limits`, the measurement API.
- Produces: numbers M1–M7 for `stage-12b.md` (nothing later depends on
  code here except `--plugin`, which Task 7 uses).

- [ ] **Step 1: Write the benches and plugins.** `vm.rs` groups:
  `script_to_host` (a leaf method), `entry_with_scope` (host→script with
  the real `Editor` lent), `ranges_bulk/10_000`, `propose_one_edit`,
  `interrupt_overhead` (same loop with and without an interrupt
  callback). `standing.luau`: a hook on every key event and a command
  bound to a key. `churn.luau`: allocates a few tables per key.
- [ ] **Step 2: Measure and record** (release, this machine, three runs
  each; the commands go in the report):
  - **M1 build:** clean `cargo build --release --offline --locked` wall
    and CPU time on `main` and on the branch; touch `flash-core` and
    rebuild (Luau must not recompile); `target/release/flash` size delta;
    `cargo test --workspace` wall delta; the error a build without a C++
    compiler gives (`CXX=/bin/false cargo build -p flash-plugin`).
  - **M2 calls:** the `vm.rs` groups, p50 and p99.
  - **M3 interrupt:** overhead per call with the callback set; latency
    from budget expiry to return, for a pure loop and a host-calling loop.
  - **M4 memory:** limit enforcement (Task 5 test) and `used_memory` per
    loaded plugin.
  - **M5 collector:** 10 000 keys with `churn.luau` through `--plugin`
    in `bench/pty_burst.py`; the latency log's `command` stage p50, p99,
    p99.9, max, against the same run without the plugin; then with an
    explicit `gc_step` at frame end, if the max exceeds 250 µs.
  - **M6 live redefinition:** re-register a bound command 1 000 times; the
    key runs the newest body; `used_memory` after
    `expire_registry_values` + collect returns to baseline.
  - **M7 standing benchmark:** `pty_burst.py burst spaced` with and
    without `--plugin bench/plugins/standing.luau`: key p99 and
    `command` stage p99 deltas.
- [ ] **Step 3: Run** `cargo bench -p flash-plugin --bench vm` and the pty
  runs → numbers written into `stage-12b.md` (draft).
- [ ] **Step 4: Commit** `Stage 12b T6: VM measurements`.

### Task 7: The Stage 13 gate, and the 12b report

**Files:**
- Create: `bench/plugins/operator.luau`,
  `crates/flash-plugin/src/operator_tests.rs`, `docs/stages/stage-12b.md`
- Modify: `docs/DECISIONS.md`, `docs/STATUS.md`

**Interfaces:**
- Consumes: Tasks 5–6.
- Produces: the gate result (G1–G5) and the recommendation for P10.

- [ ] **Step 1: Write the prototype.** `operator.luau`: an
  operator-pending mode in Luau for `d`, `c`, `y` with motions `w`, `e`,
  `b`, a count, and `.` repeating the last operator with its motion and
  count, bound under a `[keys]` layer the plugin registers. Its native
  comparison is Flash's own `w d` (select, then delete).
- [ ] **Step 2: Write the failing tests** (`operator_tests.rs`):
  - `luau_dw_matches_native_w_then_d` on fixed cases (words, punctuation,
    end of line, end of file, CRLF, a count).
  - proptest `dot_repeats_the_last_operator_exactly` (200 cases, 1 000 at
    the gate): `dw.` gives what `dw dw` gives.
  - `a_trace_recorded_with_the_plugin_replays_identically` (G4).
- [ ] **Step 3: Run** → FAIL. **Step 4: Implement** the prototype until
  they pass.
- [ ] **Step 5: Measure G1–G3** with `--plugin bench/plugins/operator.luau`
  (10 000 operator keys, release, the latency log's `command` stage,
  three runs), and write the gate table into `stage-12b.md`:

  | Check | Passes when |
  |---|---|
  | G1 cost | `command` stage p99 for an operator key ≤ native `w d`'s + 20 µs, and the vm.rs `entry_with_scope` + one `propose` p99 ≤ 10 µs |
  | G2 pauses | over the 10 000 keys with `churn.luau` also loaded: max `command` stage ≤ 250 µs, p99.9 ≤ 25 µs |
  | G3 memory | `used_memory` after the run and a full collect within 64 KiB of its start |
  | G4 replay | the trace test passes (byte-identical documents and selections) |
  | G5 repeat | the `.` property passes at 1 000 cases |

  Decision rule (P10): all pass → the report recommends Luau for
  operator-pending and `.` **and** drafts the §2.10 amendment for the
  owner; any fail → the report records Stage 13's operators and `.` as
  native `flash-core` primitives, §2.10 unchanged.
- [ ] **Step 6: Gate** (PLAN §3 steps 1–6 for 12b: fmt, clippy, tests,
  benches, independent review delivering failing tests, fixes, the
  report with M1–M7 and G1–G5, DECISIONS for what was measured and
  decided, STATUS). **Commit** `Stage 12b T7: Stage 13 gate and report`.
  **Stop for the owner's approval of 12b and the P10 decision.**

---

## 12c outline (planned after 12b's report; not for approval now)

The script API as thin adapters (commands, keymaps, modes, bulk motions
and text objects per P7, markers, events, view state, proposals), its
sandbox (no ambient file system, process or network access unless
granted), budgets from M3/M5 (small for keystroke-path hooks, larger for
commands), `load`/`unload`/`reload` commands, the Luau init script of
§2.11 replacing `--plugin`, the demonstration editing mode written
entirely as a plugin, the out-of-process design note, and PLAN Stage
12's test list (register, override, unload, reload repeatedly, plugin
error, runaway loop, stale proposal, state cleanup, standing benchmark
with plugins).

## Not in Stage 12

The grid refactor (DECISIONS 044: deferred by the owner 2026-11-27,
frame latency within budget); `Scope::Language` (P3); `luau-jit` (P9);
a motion/text-object registry (P7, unless P10 says native operators,
then it is Stage 13's).
