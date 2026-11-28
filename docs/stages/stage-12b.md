# Stage 12b — The Luau measurement

Status: **approved by the owner** (2026-11-29, "continue" after the
gate report) at `95b4071`, with the P10 recommendation accepted: Stage
13's operators and `.` are native (DECISIONS 136). Branch `stage-12`,
local commits, nothing pushed.

**Verdict:** the gate fails on G1 (cost) and G2 (pauses), and passes G3
(memory), G4 (replay) and G5 (repeat). By the plan's rule (P10,
DECISIONS 131), Stage 13's operator-pending composition and `.` repeat
are native `flash-core` primitives, and §2.10's hot-path rule ("ordinary
editing never enters the VM") stands. The owner accepted this
(DECISIONS 136).

- Plan: `docs/superpowers/plans/2026-11-27-stage-12ab-plugin-core-and-luau-measurement.md`,
  Tasks 5–7. Decisions P8–P10 are DECISIONS 129–131.
- Ledger: `.superpowers/sdd/2026-11-27-stage-12ab-plugin-core-and-luau-measurement/progress.md`.

## Commits

| Task | Commit | What |
|---|---|---|
| T5 | `5e86fb3` | `flash-plugin` and the Rust↔Luau boundary |
| T6 | `d65cc48` | The measurements, `--plugin`, p99.9 in the latency log |
| T7 | `81ce37b` | The operator prototype, the gate, `bind_keys`, the effects of modes and messages |
| Fix | `7fd7c37` | `Cargo.lock`: `flash` → `flash-plugin`, missed in T6; `d65cc48` and `81ce37b` alone fail `--locked` |

## What 12b built

**`crates/flash-plugin`.** This is the only crate that links `mlua =0.12.1`
(Luau 0.736, feature `luau` only), and it forbids `unsafe`.

- **`Host`** owns one VM on the main thread.
- **Script registrations.** A plugin's commands and hooks are ordinary
  `flash-core` registrations under the plugin's owner. Each holds a weak
  VM handle and the script function's registry key.
- **Each entry into a script:**
  - lends the `&mut Editor` through `Lua::scope`, so a handle kept past
    its call is dead;
  - runs with the owner acting (`acting_as`);
  - runs under a deadline (50 ms for a command or a load, 1 ms for a hook)
    and the VM's memory limit (16 MiB);
  - nests at most 64 deep.
- **Re-entry.** `ed:run` borrows the handle with `borrow_mut_scoped` and
  re-enters, so an inner script that touches an outer handle gets a borrow
  error.
- **The sandbox:**
  - no `os`, `io`, `debug`, `require`, `load`, `loadstring`, `dofile`,
    `print`, `getfenv`, `setfenv`, `math.random` or `math.randomseed`;
  - the library is read-only;
  - each plugin has its own global table.
- **The measurement API** is the handle's methods: `focus`, `revision`,
  `ranges`, `set_ranges`, `text`, `propose`, `state`, `notify`, `command`,
  `on`, `run`, `unload`. 12c designs the real one.

**`flash --plugin <file>`** (experimental) loads one plugin after the
config. `FLASH_PLUGIN_GC=frame` steps the VM's collector after each frame.
`bench/pty_burst.py` gains `--plugin`, `--env` and `--keys`, and the
latency log's stages gain a `p999_ns`.

## Measurements

All on 2026-11-28/29, this machine (12 threads, GCC 16.2.1, rustc 1.99.1),
release builds. The raw output is in the ledger directory (`t6-*`).

### M1: build

| | `main` `7b92134` | branch |
|---|---|---|
| Clean `cargo build --release --offline --locked -p flash` | 134.6 s wall, 232 s CPU | 166.9 s wall, 343 s CPU |
| Rebuild after touching `flash-core` | — | 126.8 s wall: the fat-LTO relink. Luau is not recompiled |
| `target/release/flash` | 13,611,928 bytes | 15,918,120 bytes (+2.3 MB) |
| `cargo test --workspace`, already built | 89.1 s wall | 89.8 s wall |

With no C++ compiler (`CXX=/bin/false cargo build -p flash-plugin`), the
build fails in `cc-rs` compiling Luau. The message names the command that
failed (`"/bin/false" … "-std=c++17" … Lexer.cpp`). README now lists the
C++17 compiler as a requirement.

### M2: calls

From `cargo bench -p flash-plugin --bench vm`, in-process hot loops, ns.
Each row is one operation timed alone:

| Group | p50 | p99 |
|---|---|---|
| A native command (`run_named` of a Rust no-op) | 120 | 143 |
| `entry_with_scope` (`run_named` of a script no-op) | 538 | 2006 |
| `script_to_host` (`ed:revision`, per call) | 155 | 162 |
| Selection change + flush, no hook | 316 | 355 |
| Selection change + flush, a script hook (no-op) | 1167 | 2821 |
| `ranges_bulk/10_000` (`ed:ranges` + `ed:set_ranges`) | 2,335,054 | 2,459,010 |
| A native commit of a one-byte replace | 764 | 2881 |
| `propose_one_edit` (the same edit from a script) | 2080 | 5685 |
| A typed key in Insert mode, 25,000-line document, no plugin | 1929 | 2077 |
| The same, with `standing.luau` | 3093 | 10420 |
| The same, with `churn.luau` | 4055 | 7298 |

So a script entry costs about 0.4 µs above a native command, and a host
call 0.16 µs. A script hook on a key costs about 1–2 µs, hot. 10,000 ranges
cross the boundary in 2.3 ms each way and back, about 115 ns per range.

### M3: the interrupt

- **Overhead.** A 100,000-step pure Luau loop takes 2.61 ms with the
  interrupt callback set, and 0.50 ms without it. The callback (`Instant::now`
  at every safepoint, through mlua's wrapper) makes a tight loop 5.3×
  slower. Host-calling code pays it less: the call costs more than the check.
- **Stopping.** With a 20 ms budget, a runaway returns 5.9 µs p50 and
  41.5 µs max after its deadline (pure loop), or 5.5 µs p50 and 8.8 µs max
  (a loop calling the host), over 30 runs each. The Task 5 test holds
  within the deadline + 10 ms, 0 failures in 20 runs with six busy-loop
  jobs on the machine.

### M4: memory

- **The limit.** A script that fills a table past 16 MiB gets `Memory`.
  A proposal it made earlier stays whole, and the VM is usable after a
  collection (Task 5 test).
- **Use.** The VM with no plugin holds 286,928 bytes. After a full
  collection, each plugin adds 65,440 bytes: `standing.luau` and
  `churn.luau` alike. That equal figure looks like Luau's allocation
  granularity, not their size.

### M5: the collector

10,000 spaced keys typed into the 25,000-line Rust fixture, through
`--plugin` in `bench/pty_burst.py`. The `command` stage, in µs:

| Plugin | p50 | p99 | p99.9 | max |
|---|---|---|---|---|
| none, 3 runs | 20.1–20.4 | 41.6–45.5 | 52.4–55.9 | 117.5–154.4 |
| `churn.luau`, 3 runs | 37.4–40.9 | 65.8–88.2 | 75.0–147.7 | 222.7–297.9 |
| `churn.luau`, 3 more runs | 42.6–43.8 | 97.8–100.1 | 148.8–160.6 | 225.0–293.3 |
| `churn.luau` + `FLASH_PLUGIN_GC=frame`, 3 runs | 40.4–46.0 | 94.8–99.2 | 158.7–161.1 | 204.1–227.9 |

- **No step:** the max passed 250 µs in two of six runs (293.3, 297.9).
- **With a collection step after each frame** (outside the key's
  stages): the max stayed at 228 µs or less in every run. p50, p99 and
  p99.9 didn't change. The step moves the collector's longest pauses out
  of the keys; it doesn't make the plugin's work per key cheaper.

### M6: live redefinition

1,000 reloads of a plugin whose command `x` was redefined each time took
16 ms in all, 16 µs per reload plus run. After each reload, `x` ran the
newest body.

- **Memory:** after `expire_registry_values` and a full collection,
  `used_memory` was 368,728 bytes, the same as before the first reload.
- **Slots:** registry slot counts were unchanged (Task 1's bound).

### M7: the standing benchmark

`pty_burst.py burst spaced`, with and without
`--plugin bench/plugins/standing.luau` (a hook on every document and
selection event, and a command), 3 runs each, in µs:

| | key p50 | key p99 | `command` p50 | `command` p99 |
|---|---|---|---|---|
| spaced, none | 107–116 | 178–387 | 16.1–23.8 | 45.6–55.6 |
| spaced, `standing.luau` | 115–120 | 195–320 | 26.6–28.7 | 68.8–75.1 |
| burst, none | 215–284 | 1183–1524 | 5.1–5.8 | 36.4–37.7 |
| burst, `standing.luau` | 248–262 | 1407–1492 | 6.8–7.3 | 51.3–58.7 |

The key p99 deltas are within the run-to-run spread. The `command` stage
grows by about 10 µs at p50 and 15–20 µs at p99 for one hook per key.

### Why a pty key costs ten times the hot loop

- **The core, cold.** In-process, a typed key costs 1.9 µs (no plugin)
  and 3.1–4.1 µs (with a plugin). Through the pty, the `command` stage is
  16–24 µs, and 27–43 µs with a plugin.
- **The ratio is the same for both.** The pty's keys arrive 0.5 ms apart,
  so each one runs cold (caches and branch predictors); the hot loop
  repeats one key. That is how the latency bench's idle mode differs too.
- **So the plugin's ~1–2 µs, hot, is 10–25 µs per key in use.**

### Fixed while measuring

1. **Reported effects.** Entries first reported "text, selection and
   scroll changed" after every call. On every key that made the frontend
   redo work, and doubled `churn.luau`'s key p50 (243 µs against 139 µs
   once fixed). Entries now report what changed on the focused view,
   as a native command does (test `an_entry_reports_only_what_it_changed`,
   which failed first).
2. **The `propose` bench.** Its first version inserted at offset 0 with a
   mapped cursor. That pushed the cursor along one ever-longer line, and
   the editor's per-commit layout of that line (the known long-line cost,
   STATUS) dominated, at 80 µs and growing. A native commit with the same
   shape was just as slow. The bench now replaces a byte in place, script
   and native alike.

## The Stage 13 gate (Task 7)

### The prototype

`bench/plugins/operator.luau` (about 90 lines) implements Vim-style
operator-pending composition:

- In Normal mode, `d`, `c` and `y` (with an optional count before them)
  put the view into an `operator` mode the plugin registers.
- There, `w`, `e` or `b` runs the operator. The native motion selects
  (with the count) and the native delete, change or yank acts, exactly as
  Flash's own `w d` does.
- `esc` cancels.
- `.` repeats the last operator with its motion and count (a count
  before `.` replaces it).

It needed three things the measurement API lacked:
- a core `Editor::bind_keys(owner, mode, &[(keys, command)])`, refused
  for a removed owner, with layers ranked user config > plugins >
  defaults;
- the script methods `ed:mode`, `ed:set_mode` and `ed:bind`;
- counts for script commands and `ed:run`.

### Tests

| Test | Result |
|---|---|
| `luau_dw_matches_native_w_then_d`: `d w`, `d e`, `d b`, `2 d w`, `3 d e`, `y w` and `c w` against native `w d`, …, `w c`, on 9 texts (words, punctuation, end of line, end of file, CRLF, indentation, one-letter words). Compares text, selection, mode and the `"` register | pass; it fails when the plugin's `w` is mapped to the wrong native motion |
| `an_operator_waits_for_its_motion_and_esc_cancels_it` | pass |
| `dot_repeats_the_last_operator_exactly`, a property: `X .` equals `X X` for random text, cursor, operator (`d`, `y`), motion and count | pass at 200 cases, and at 1,000 at the gate |
| `a_trace_recorded_with_the_plugin_replays_identically`: keys recorded with `TraceWriter`, replayed through `TraceReader` into a fresh editor and VM | pass: identical text, selections, mode and register |

### Gate table

Measured with `bench/pty_burst.py … --seq dw --keys 10000 spaced-normal`
(and `--seq wd` with no plugin for the native comparison) on the
25,000-line Rust fixture, 3 runs each, the latency log's `command` stage
in µs. G3 comes from `vm.rs`, in process.

| Check | Passes when | Measured | Result |
|---|---|---|---|
| G1 cost | `command` p99 for an operator key ≤ native `w d`'s + 20 µs, **and** `entry_with_scope` + one `propose` p99 ≤ 10 µs | Native `w d` p99 52.0–60.0. `operator.luau` `d w` p99 92.8–97.6: +37–45 µs. Entry 2.0 + propose 5.7 = 7.7 µs | **fail** (first part) |
| G2 pauses | with `churn.luau` also loaded: `command` max ≤ 250, p99.9 ≤ 25 | max 250.5, 548.3, 267.0; p99.9 134.0–185.1 | **fail** |
| G3 memory | `used_memory` after the run and a full collection within 64 KiB of its start | 534,400 → 583,480 bytes (+49,080 bytes, after 10,000 operator keys with `churn.luau`) | pass |
| G4 replay | the trace test passes | identical | pass |
| G5 repeat | the `.` property passes at 1,000 cases | passes | pass |

More detail behind G1 and G2:

- **Native, for comparison:** native `w d` itself runs at `command` p50
  22.0–24.5, p99.9 66.7–94.9 and max 151.0–172.6. So G2's p99.9 bound of
  25 µs is below what the native path does with no plugin at all. As
  written, it could not pass. The max bound did: native stays under
  250 µs.
- **Each operator key** (`d`, then `w`) is one script entry. `w`'s entry
  runs two native commands through `ed:run`. In use that costs about
  20 µs at p50 and 40 µs at p99 per key over native. In a hot loop it is
  under 1 µs per entry (M2). The difference is the cold-cache effect
  described under M7.
- **Key latency** (read to frame) p50/p99: native 96–104 / 156–180,
  `operator.luau` 118–124 / 202–213, with `churn.luau` too 121–133 /
  220–245.

### Recommendation (for the owner's P10 decision)

- **Native operators and `.` in Stage 13.** Stage 13 adds a target
  registry and a repeat record in `flash-core`. §2.10's hot-path rule
  stands, as the plan's decision rule says.
- **Luau keeps the rest.** The measurements also show what Luau is fit
  for in 12c:
  - commands a user runs now and then;
  - bulk motions and objects as whole-selection commands (P7: 115 ns
    per range across the boundary);
  - hooks that do little per key (+10–20 µs per key, cold);
  - live reload (16 µs, memory back to baseline).
- **Not in a hook that runs on every key:** anything that allocates per
  key, unless the collector is stepped after each frame
  (`FLASH_PLUGIN_GC=frame` brought M5's max under 250 µs).

## Gate (PLAN §3)

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets
  -- -D warnings`: clean.
- `cargo test --workspace`: 1,381 passed, 0 failed, 4 ignored.
- `PROPTEST_CASES=1000` on `dot_repeats_the_last_operator_exactly`: pass.
- `cargo build --offline --locked --release --workspace`: passes. The
  lockfile diff is exactly the crates in the plan's Tech Stack; `cc` stays
  at the workspace's 1.11.1.
- Benchmarks: M1–M7 above, `cargo bench -p flash-plugin --bench vm`.

## Review

Done in this session, as for 12a: the owner asked for branch reviews
without a paid agent. It is weaker than a fresh reviewer's, and the owner
decides whether it is enough. It covered the plan's Review Focus 5 (a
runaway script, the memory limit: Task 5 tests) and the boundary's
re-entry, effects and sandbox.

**Bugs found while building, each fixed with a test that failed first:**
1. Entries reported "everything changed" (Task 6).
2. Entries did not report a mode change or a message made through a
   method, so a plugin's mode switch was not drawn until another key:
   18 of 40 operator writes drew nothing (`an_entry_reports_only_what_it_changed`).

**Deferred minors:**
- Effects noted while a plugin loads are kept until the next entry
  reports them, which costs one extra redraw.
- Fractional edit offsets in `ed:propose` are truncated, not refused.
- `Host::reload` leaves the plugin unloaded if the new source fails.
- `Host` keeps one empty slot per load ever made.
- The interrupt check makes a tight pure-Luau loop 5.3× slower (M3);
  12c can check the clock less often.

## Next

The owner's approval of 12b and the P10 decision. Then 12c is planned
from these numbers: the script API, sandbox policy, budgets, the init
script, the demonstration mode. With the recommendation, Stage 13's
operators and `.` are native.
