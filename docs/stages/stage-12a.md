# Stage 12a — The plugin-ready core

Status: **done, awaiting the owner's approval** (2026-11-28). Branch
`stage-12`, local commits, nothing pushed. 12b (the Luau measurement)
starts only after this gate is approved.

- Plan: `docs/superpowers/plans/2026-11-27-stage-12ab-plugin-core-and-luau-measurement.md`,
  approved by the owner 2026-11-28 ("start with next stage"). Its
  decisions P1–P10 are DECISIONS 122–131. The gate review is DECISIONS 132.
- Executed inline (superpowers:executing-plans). The ledger is in
  `.superpowers/sdd/2026-11-27-stage-12ab-plugin-core-and-luau-measurement/progress.md`
  (git-ignored).

12a is Rust only and adds no dependency. `flash-core` gains plain APIs
that Rust tests can drive and that 12b's Luau adapter will call.

## Commits

| Task | Commit | What |
|---|---|---|
| T1 | `b78df58` | Owners, and registries that reuse their slots (DECISIONS 122–123; 122–131 record P1–P10) |
| T2 | `8f7ba20` | Owned option kinds and string options (DECISIONS 124) |
| T3 | `fef663b` | Revision-checked proposals (DECISIONS 125) |
| T4 | `1a3de7a` | View state, the acting owner, owned pending work (DECISIONS 126–127) |
| Gate | this commit | Review fixes (DECISIONS 132), this report, STATUS |

## What changed

What a plugin, and later the Luau adapter, can rely on:

- **Owners** (`Editor::new_owner`). They are never reused. Removing one
  retires it: nothing more registers under it, even from its own running
  command or hook. That covers commands, modes, options, namespaces,
  languages, hooks, key layers through `apply_config`, and view state.
- **Registries reuse freed slots under a generation.** A plugin reloaded
  1,000 times uses one load's slots. A stale `CommandId`, `ModeId` or
  `LanguageId` reaches nothing, never the slot's new occupant; a bound key
  says `no command`. Hooks are called in subscription order. Delivery
  scans only live subscribers, and a batch goes only to those live when it
  starts.
- **Options own their data.** A choice option can be registered at run
  time from strings that are later dropped. String options
  (`OptionKind::Str { max_len }`) exist and are set from the config with
  TOML strings only.
- **`Editor::propose(view, revision, txn)`.** It commits only at the
  revision the plugin read. Otherwise it refuses with `ProposeError::Stale`
  and changes nothing. A read from before an undo is stale even if the
  text is back to what it was.
- **Per-view state** (`set_view_state`, `view_state`,
  `remove_view_state`). Values are `Arc<dyn Any>`, at most 256 keys per
  view and owner, and are dropped with the view, its document or the
  owner.
- **`acting_as(owner, f)`.** Work started inside it belongs to that owner:
  compiles and filters, the outstanding language-server call, the picker,
  and the automatic-completion and yank-flash deadlines. Removing the
  owner stops or forgets that work. Saves and opens still finish.

Nothing changes for someone using Flash without plugins.

## Acceptance (the plan's tests)

| Plan test | Where | Result |
|---|---|---|
| T1 `slots_reuse_freed_slots_with_a_new_generation`, `a_slot_at_the_last_generation_is_retired` | `editor/slots_tests.rs` | pass |
| T1 `reloading_a_plugin_a_thousand_times_keeps_capacity_bounded` | `editor/owner_tests.rs` | pass |
| T1 `a_stale_id_never_reaches_a_reused_slot` (Review Focus 2) | same | pass |
| T1 `hooks_deliver_in_subscription_order_across_slot_reuse`, `a_hook_changing_subscriptions_mid_batch_is_delivered_once` (Focus 3) | same | pass |
| T1 `a_retired_owner_cannot_register`, `removing_its_own_owner_inside_its_command_finishes_cleanly` (Focus 1) | same | pass |
| T1 `delivery_cost_does_not_grow_with_removed_hooks` | same | pass |
| T2 the four owned-kind tests | `editor/options/tests.rs` | pass |
| T3 the four proposal tests, and `proposals_commit_only_at_their_revision` at 10,000 cases (Focus 4) | `editor/propose_tests.rs` | pass |
| T4 the nine plan tests, plus `a_compile_started_by_the_user_is_not_the_plugins` | `editor/plugin_state_tests.rs` | pass |

Review Focus 5 (a runaway script, the memory limit) is about the VM:
Task 5, in 12b.

## Gate (PLAN §3)

Measured on 2026-11-28, on this machine (12 threads, rustc 1.99.1):

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: 1,359 passed, 0 failed, 4 ignored (before the
  gate fixes; the final run is in Tests below).
- `PROPTEST_CASES=10000` on `proposals_commit_only_at_their_revision`:
  passes.

### Latency

Three runs per tree, release builds. The ranges are the lowest and
highest of the three runs.

**`cargo bench -p flash-core --features internals --bench latency`**
(the plan's `-- --quick` doesn't exist; this bench ignores its
arguments), `main` `7c6ab04` against the 12a head, in ns:

| Case | p50 `main` | p50 12a | p99 `main` | p99 12a |
|---|---|---|---|---|
| small: key resolve `l` | 72–77 | 72–79 | 90–186 | 91–318 |
| small: key resolve `g g` (2nd) | 51–56 | 50–57 | 69–150 | 74–241 |
| small: key resolve miss | 52–59 | 52–57 | 73–139 | 72–213 |
| small: editor handle key `x` | 1913–2006 | 1953–1961 | 2482–3529 | 2495–2530 |
| large: editor handle key `x` | 5643–5745 | 5593–5658 | 7308–10176 | 6721–6805 |
| large: key into open group | 2703–2936 | 3042–3279 | 4318–5937 | 4814–7011 |

Key resolution is unchanged at p50. The trie lookup now also compares a
generation; that is one integer compare. The 12a p99s for key resolution
have higher maxima, 160 ns at most, with p50 unchanged. This is a hot loop
of ~100 ns operations, where the p99 moves with interrupts and frequency
changes from run to run.

**`python3 bench/pty_burst.py target/release/flash burst spaced`**, the
`interactive` figures in µs. The first three pairs ran the branch first;
three more ran `main` first:

| | key p50 | key p99 | `command` p50 | `requests` p99 |
|---|---|---|---|---|
| `main`, branch-first pairs | 102–103 | 183–352 | 13.7–14.3 | 8–14 |
| 12a, branch-first pairs | 107–110 | 262–290 | 16.2–18.3 | 10–12 |
| `main`, main-first pairs | 111–113 | 264–327 | 17.7–21.1 | 12–13 |
| 12a, main-first pairs | 119–124 (one 194) | 272–333 | 20.6–31.0 | 13–16 |
| `2665bcd`, the branch before 12a | 111, 116 (one 193) | 300–348 | 18.6–33.1 | 12–16 |
| 12a, same pairs | 113, 113, 128 | 250–312 | 18.2–26.0 | 12–13 |

- **p99:** key p99 and the request stage stay within `main`'s own
  spread. That meets the gate's criterion.
- **p50 against `main`:** the branch's key p50 is 5–10 µs higher, mostly
  in the `command` stage. But `main` lacks the two commits that came
  before 12a (auto-pairs and the Insert-mode Backspace fix, DECISIONS
  120–121), and `layout`, which 12a does not touch, moved too.
- **Against `2665bcd`:** measured against the branch just before 12a, the
  12a head is level at p50, p99 and in every stage. So **12a adds no
  per-key cost.** The in-process bench agrees: `editor handle key 'x'`
  is level.
- The machine's noise grew during the evening: `main` moved from 102 to
  113 µs p50 between rounds.

## Deviations (each ruled in the ledger)

- **Raw owner numbers inside the crate.** Numbers made without
  `new_owner` (older tests use `Owner(10)`) are not tracked, so they are
  never refused. Outside the crate an `Owner` only comes from the
  constants or `new_owner`.
- **Language detection** keeps registration order through a list of live
  IDs. The plan said to iterate by slot and sort by name where a caller
  needs order, but sorting would have changed which language wins a
  shared extension.
- **The keymap** stores each compiled trie with its mode's generation, so
  a layer set for a removed mode never replaces a newer mode's trie. The
  plan didn't name this.
- **`OptionInfo`** lends its `kind` and `default` as references, so it
  stays `Copy`.
- **String options:** the config refuses non-strings for them (otherwise
  `5` would become `"5"`), and `max_len` counts bytes.
- **The plan's `NamespaceId`** is the existing `Namespace` type, under its
  old name.

## Limits

- **The command palette's unfiltered order** follows slot order: built-ins
  first, in registration order. A reloaded plugin's commands can change
  places among themselves.
- **Hooks delivered while a plugin acts** run with that plugin as the
  acting owner. 12b's `Host` sets the acting owner per entry into a
  script.
- **A definition jump waiting for its file.** If a removed plugin's call
  already started one, it still moves the cursor once the file loads.
- **Owner records:** 16 bytes stay per owner ever allocated (a thousand
  reloads cost 16 KB).
- **`Scope::Language`** is not in Stage 12 (P3).

## Tests

Tests added: `slots_tests` (3), `owner_tests` (8), owned option kinds (4),
`propose_tests` (5, one a property), and `plugin_state_tests` (13: ten
for Task 4, three from the review). With the gate fixes,
`cargo test --workspace` passes in full (see the ledger's final line for
the count).

A mutation check: with `remove_plugin_work` disabled, 5 of the 10 Task 4
tests fail.

## Review

The gate review was done in this session: the owner asked on 2026-11-27
for branch reviews without a paid agent. It checked the plan's Review
Focus 1–4 and how the pieces interact. Each of the three findings was
fixed with a test that failed first (DECISIONS 132):

1. **Reopening the last picker** didn't record who acted, so a plugin's
   picker that the user reopened closed when the plugin was removed.
2. **`close_document`** dropped its views without their plugin state, so
   the values stayed alive.
3. **`apply_config`** accepted a removed owner and set key layers under
   it.

Deferred minors:
- the definition jump above;
- the 16-byte owner records;
- `Hooks::scanned`, an always-on counter that only a test reads.

A self-review by the author is weaker than a fresh reviewer's. Whether
that is enough is the owner's call.

## Next

12b, plan Tasks 5–7: `crates/flash-plugin` with `mlua =0.12.1` (Luau),
then the measurements M1–M7, then the Stage 13 gate G1–G5. It starts
after the owner approves this gate.
