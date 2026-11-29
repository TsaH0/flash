# Stage 12c — The script API, the init script, the `lines` mode

Status: **done, awaiting the owner's approval** (2026-11-29). Approving
12c closes Stage 12. Branch `stage-12`, local commits, nothing pushed.

- Plan: `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`,
  approved by the owner 2026-11-29 ("continue"). Its decisions Q1–Q12 are
  DECISIONS 137–148; how it was built is DECISIONS 149.
- Executed inline (superpowers:executing-plans). The ledger, with every
  ruling, is
  `.superpowers/sdd/2026-11-29-stage-12c-script-api/progress.md`
  (git-ignored).

## Commits

| Task | Commit | What |
|---|---|---|
| T1 | `df3109b` | Command overrides (core) |
| T2 | `45ea9f2` | Plugin lifecycle: `Request::Plugin`, the four commands, `Host` by name, the authority check |
| T3 | `409652b` | The script API (`api.rs`) |
| T4 | `c45a2c1` | The app: the init script, plugin requests, the limit options, the collector step |
| T5 | `f550618` | Traces record the init script; `--replay --init` |
| T6 | `0ed60da` | `plugins/lines.luau`; `bind_keys` takes an argument |
| T7 | `1a54ce4` | Measurements, the API reference, the out-of-process note, this report |
| Review | `9c63384` | The final review's two fixes |

## What 12c built

- **The script API** (`crates/flash-plugin/src/api.rs`, documented for
  authors in `docs/reference/plugins.md`):
  - bulk reads of text, lines and line spans;
  - selections with a primary;
  - revision-checked proposals;
  - per-view state;
  - commands, and overrides with `run_beneath`;
  - modes with flags, key layers with arguments;
  - plugin options of four kinds;
  - markers in the plugin's namespace;
  - hooks with one table per event;
  - self-unload, and `load_plugin` for the init script.

  Every method is bounded: at most 1 MiB of text, and at most 1,048,576
  array entries in or out.
- **Command overrides** (core): an override runs wherever the name runs.
  Overrides stack, and removing one splices it out.
- **The plugin lifecycle**:
  - `:plugin-load`, `:plugin-unload`, `:plugin-reload` and `:plugin-list`
    queue `Request::Plugin` with the acting owner;
  - the app's `Host` serves them, and lets only the user, the init script,
    or a plugin unloading itself act;
  - reload compiles first.
- **The init script** replaces `--plugin`: `--init`, else `init.luau`
  beside `config.toml`. The VM is made only when something loads.
- **The limits are options**: `plugin-memory-mib`, `plugin-command-ms` and
  `plugin-hook-ms`, applied at start and after `:config-reload`.
- **The collector** steps after every drawn frame. `FLASH_PLUGIN_GC` is
  gone.
- **Traces** record the init script's hash. `--replay` takes `--init` and
  serves its plugin requests.
- **The demonstration**: `plugins/lines.luau`, about 250 lines of Luau, a
  line-wise editing mode built only from the API.
- **The out-of-process design note**:
  `docs/reference/out-of-process-extensions.md`.

## PLAN Stage 12's test list

| Item | Tests |
|---|---|
| register | `a_script_command_runs_and_edits_through_a_proposal`, `api_tests::*`, `an_init_script_loads_a_plugin_whose_command_runs` (pty) |
| override | `override_tests::*` (core, 11 tests); `an_override_from_a_script_wraps_the_native_command` |
| unload | `unload_removes_everything_and_frees_the_vm_memory`, `unloading_in_use_restores_mode_keys_overrides_and_markers`, `unloading_lines_mid_use`, `plugin_unload_from_the_prompt_redraws` (pty) |
| reload repeatedly | `a_thousand_reloads_keep_memory_and_slots`, `reload_with_a_syntax_error_keeps_the_old_version`, `reload_with_a_runtime_error_leaves_it_unloaded_and_says_so`, `plugin_reload_picks_up_an_edited_file` (pty) |
| plugin error | `a_load_error_is_reported_and_registers_nothing`, `a_broken_init_script_is_reported` (app), `a_broken_init_script_is_reported_and_config_still_applies` (pty) |
| runaway loop interrupted | `a_runaway_command_is_interrupted_at_its_budget`, the `while true do end` init case (app and pty) |
| stale proposed edit rejected | `a_script_command_runs_and_edits_through_a_proposal` (the second proposal at the old revision is `stale` and changes nothing) |
| state cleanup | `unload_removes_everything_and_frees_the_vm_memory` (view state gone), `closing_a_document_drops_its_views_state` (12a), `clear_state_forgets_the_key` |
| standing benchmark with plugins enabled | below |

Authority and sandbox: `a_plugin_cannot_load_through_a_user_command`,
`a_plugin_cannot_unload_another`,
`a_file_named_init_loaded_by_the_user_is_not_the_init_script`,
`load_plugin_is_the_init_scripts_alone`, `the_sandbox_has_no_io`.

## Measurements

All on 2026-11-29, this machine, release builds. The raw output is in the
ledger directory (`t7-vm.txt`, `t7-pty.jsonl`).

### In-process (`cargo bench -p flash-plugin --bench vm`), ns

| Group | 12b p50 / p99 | 12c p50 / p99 |
|---|---|---|
| A script entry (`run_named` of a no-op) | 538 / 2006 | 438 / 1731 |
| A host call (`ed:revision`) | 155 / 162 | 150 / 172 |
| Selection change + flush, a no-op script hook | 1167 / 2821 | **1907 / 4904** |
| The same, a hook that reads `e.kind` and `e.view` | — | 2178 / 5106 |
| An idle collector step (nothing to collect) | — | 282 / 755 |
| A typed key, 25,000-line document, no plugin | 1929 / 2077 | 1930 / 2243 |
| The same, with `standing.luau` | 3093 / 10420 | **4499 / 7404** |
| The same, with `churn.luau` | 4055 / 7298 | 5567 / 10745 |
| A reload plus a run (M6), each | 16 µs | 22 µs |

Memory after 1,000 reloads was unchanged (368,728 bytes), and so were the
registry slots.

**Where the hook cost went.** Q9's payload is one table per event
(DECISIONS 145), replacing 12b's array of kind names. An experiment with
the selection event's `view` field left out measured the no-op hook at
1545 / 4020 ns. So:
- the `View` object in each event costs about 360 ns hot;
- the event table and its field names cost about 380 ns hot.

### The standing benchmark through the pty

`bench/pty_burst.py target/release/flash … spaced burst`, three runs per
configuration, the latency log's `command` stage, in µs:

| | `command` p50 | `command` p99 | `command` p99.9 |
|---|---|---|---|
| spaced, no plugin | 19.9–31.6 | 56.7–84.9 | 111.2–127.7 |
| spaced, `standing.luau` | 37.5–47.5 | 105.1–195.4 | 198.7–300.0 |
| spaced, `standing.luau` + `lines.luau` | 46.4–60.9 | 107.0–151.9 | 294.1–546.8 |
| burst, no plugin | 5.4–5.6 | 36.2–40.6 | 80.8–129.1 |
| burst, `standing.luau` | 9.7–10.4 | 67.2–83.6 | 133.9–238.7 |
| burst, `standing.luau` + `lines.luau` | 14.3–23.5 | 91.2–105.0 | 262.1–286.6 |

No run had a timeout.

**The plan's acceptance did not hold.** It expected the `command` p99
with `standing.luau` to be within 10 µs of 12b's M7: 68.8–75.1 µs spaced,
and 51.3–58.7 µs burst.
- **Spaced:** 105.1–195.4 µs. The no-plugin baseline was also noisier
  than in 12b (56.7–84.9 µs, against 45.6–55.6 µs). Even so, the
  plugin's increment over its own baseline is about +18 µs at p50 and
  +50 µs at p99, about twice 12b's +10 and +20.
- **Burst:** 67.2–83.6 µs, 9–25 µs above 12b, and about +4.5 µs at p50
  over its own baseline.
- **`lines.luau`** adds its own hook (selection and mode, on every key):
  about +9 µs at p50, spaced.

The cause is the per-event tables. The in-process numbers above show it,
and it is a cost of an approved decision (Q9), not a defect. The owner's
options:
1. **Keep it.** Hooks stay at about 2 µs hot and tens of µs in use, which
   the API reference already tells authors.
2. **Cache each view's object** across calls (about −360 ns per event
   with a view), and reuse the field-name strings (part of the other 380
   ns).
3. **Let a hook ask for kinds only**, as in 12b (`ed:on(kinds, fn, {
   payload = false })`), for hooks that only count or clear.

The report recommends option 2 as a small follow-up. It keeps Q9's API
and costs no new surface.

### Follow-up: option 2 built (DECISIONS 152)

Built on 2026-11-29 in `d781875`: each view's object is made once and kept,
and the event field names are made once per VM. Release builds, this
machine; raw output in the ledger (`followup-vm.txt`, `followup-pty.jsonl`).

| In process, ns (p50 / p99) | 12b | 12c before | 12c after |
|---|---|---|---|
| Selection change + flush, a no-op script hook | 1167 / 2821 | 1907 / 4904 | **1565–1662 / 4610–4709** |
| The same, a hook that reads `e.kind` and `e.view` | — | 2178 / 5106 | **1788–1897 / 4117–4337** |
| A typed key, 25,000-line document, `standing.luau` | 3093 / 10420 | 4499 / 7404 | **3840–3865 / 6472–6532** |

Memory after 1,000 reloads is unchanged (368,728 bytes).

Through the pty, three interleaved rounds of the three binaries, `command`
p99 in µs:

| | 12b (`0529ef4`) | 12c before (`9a8ff4a`) | 12c after |
|---|---|---|---|
| spaced, no plugin | 45.7–59.7 | 42.3–63.2 | 42.0–55.5 |
| spaced, `standing.luau` | 74.2–81.9 | 86.6–152.7 | **75.5–94.1** |
| burst, no plugin | 38.8–39.9 | 38.3–39.8 | 36.4–42.6 |
| burst, `standing.luau` | 59.8–69.5 | 71.3–78.4 | **53.5–69.1** |

No run had a timeout. Against the plan's acceptance (within 10 µs of
12b): burst holds; spaced holds in two rounds of three, and the third is
12 µs over 12b's worst. What remains in process is the event table
itself, which Q9's API needs. The after runs are verified to have loaded
`standing.luau` (`plugins_verified`: the benchmark now checks); the older
binaries cannot report it.

## Review

A self-review of the whole branch, against the reviewer checklist, as the
owner asked (no paid agent); it is weaker than a fresh reviewer. Two
Important findings, both fixed in `9c63384`, each with a test that failed
first (DECISIONS 150):

1. **Plugins could reach files through Flash's commands.**
   `ed:run("save", path)` wrote a buffer the plugin controls to any path,
   and `ed:run("open", path)` followed by `ed:text` read any file. A
   plugin key layer's `Q = "open x"` ran as the user.

   Now, while a plugin acts, Flash refuses:
   - saving anywhere but the document's own path;
   - opening a file (the picker's open included);
   - the system clipboard.

   A plugin binding with an argument runs as the plugin. This amends 12a's
   DECISIONS 127: plugins can no longer queue a save elsewhere, or an
   open.
2. **Keys bound during an override died with it.** A key bound while a
   command was overridden held the override's ID, through
   `:config-reload` or another plugin's `bind_keys`. Bindings now hold the
   bottom of the name's stack.

The suite after the fixes: 1,460 passed, 0 failed, 4 ignored. fmt and
clippy are clean.

## Deferred minors

- A plugin mode with no bindings leaves the user no key out of it.
  `lines` binds `esc` and `:`, but nothing stops a plugin from omitting
  them.
- If a reload's new version compiles but fails while running, the plugin
  is left unloaded (Q4, by design). The old version can't be restored
  without two copies of its commands under one name.
- Host errors reach scripts as error objects, whose `tostring` carries a
  `runtime error:` prefix and a traceback. Plain strings would need a
  Lua-side wrapper per method, a cost on every call.
- The interrupt still makes a tight pure-Luau loop about 5× slower (12b
  M3). Not in 12c, per the plan.
- A message set by a refusal inside `Editor::request` carries no
  `Effects`. A plugin entry doesn't report a message change it didn't
  note, so the refusal can wait for the next redraw to show.
- The limit options apply at startup and after `:config-reload`, not
  after `:set`.
- If a plugin overrides another plugin's command and the bottom plugin
  then unloads, keys bound to that name point at the removed command
  until they are bound again. The common case, overriding a built-in, is
  covered: built-ins are never removed.
- `:plugin-load` of a path with no file stem gives the plugin an empty
  name, which `new_owner` accepts.
- 12b's minor "the host keeps one empty slot per load" and "effects noted
  while a plugin loads stay in the shared cell" are fixed (T2).
