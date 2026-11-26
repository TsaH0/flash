# Stage 11c-1 — The shell runner

Status: **approved by the owner** (2026-11-27) at `c6b62e9` (done
2026-11-22; the owner's review fixes 2026-11-24, DECISIONS 098; the
audit and review commits after them on the same branch). Branch
`stage-11c`, local commits.

- Plan: `docs/superpowers/plans/2026-11-22-stage-11c-1-runner.md`, with
  the owner's decisions (DECISIONS 091, 092).
- Manifest: `docs/reference/helix-25.07.1/parity.tsv`, gate column
  `11c-1`, 16 S/E/P/F rows.

## Commits

| Task | Commit | What |
|---|---|---|
| T1 | `e7ffd36` | Run types, the error-line parser, read-only documents |
| T2 | `a5ecbdb` | The runner: process groups, capped output, one wake |
| T2 fix | `ee25f71` | A strict one-wake bound; the drop test waits for the reap |
| T3 | `ebb1558` | `space x`, the output pane, recompile and stop (DECISIONS 093) |
| T4 | `ad9574e` | Error lines, `ret`, next and previous error (DECISIONS 094) |
| T5 | `afb0274` | Selection filters with the stale-edit rule (DECISIONS 095) |
| T6 fix | `d0668be` | A flood's takes stay off key frames (DECISIONS 096) |
| T6 | `db14e97` | pty tests, latency, the gate (DECISIONS 096) |
| T6 fix 1 | `d5f36fe` | The measured keys overlap the flood, counted in the log |
| Final review | `4074a22` | SIGCONT on stop, a redraw when a run ends, closed documents stop their filter, failures before the stale check, the run directory in spawn errors, shared error paths, wakes counted (DECISIONS 097) |
| Final review docs | `7d6f914` | The limits, ruling T4-c, DECISIONS 096's figure and 097 (this table's last row is added by the commit after it) |
| Final review table | `c22e437` | The docs commit in this table |
| Owner review | `6d5d216` | One output for many selections is capped in total |
| Owner review | `cbcaed5` | One take under one lock; a wake's flag clears only after its receipt |
| Owner review | `25e0b69` | Small compile output is coalesced; output wait and CPU measured |
| Owner review | `51d7a56` | 64 KiB takes, the bench results, these docs and DECISIONS 098 |
| Owner review 2 | `d9a90b7` | Owed wakes survive a closed pipe and a split character |
| Owner review 2 | `6bf421e` | A recompile waits for the old run to stop |
| Owner review 2 | `09d4d46` | A late load for an older error visit is dropped |
| Owner review 2 | `38410da` | A filter's failure is reported before its cut |
| Owner review 2 | `e7f1e73` | A multiline paste into a shell prompt is refused |
| Owner review 2 | `ba1cabe` | A number cut by the error scan cap is not read |
| Owner review 2 | `d0e824f` | One take per frame, and a bounded wait behind input |
| Owner review 3 | `d2549f0` | Error paths are shared across the run |
| Owner review 3 | `8f554ed` | One queued compile and one thread waiting |
| Owner review 3 | `120fc88` | Saving the output exports it |
| Owner review 3 | `6248f25` | Pipe-to discards the output it never uses |
| Owner review 3 | `fa5b42b` | The compile cap bounds the decoded text |
| Owner review 3 | `52186fc` | A newline in the run directory keeps error lines in place |
| Owner review 3 | `c9e068e` | A line cut by the output cap is not an error |
| Owner reviews 2–3 | `aa9663f` | These docs and DECISIONS 099 |
| Owner review 4 | `de528f6` | :wq quits only after its own save |
| Owner review 4 | `05e557b` | A late g f opens in the pane that asked |
| Owner review 4 | `7e3b12c` | One file under two spellings is one document |
| Owner review 4 | `fc10cef` | The trace writer refuses a line it could not read |
| Owner review 4 | `bb4789f` | A number cut from the letter after it is not read |
| Owner review 4 | `5a0d904` | An offset inside a deleted character is rejected |
| Owner review 5 | `073114b` | An older definition load does not take the focus back |
| Owner review 5 | `01b8c42` | A lone CR ends a line for the language server |
| Owner review 5 | `a4c5ff0` | Exit waits for the shutdown answer |
| Owner review 6 | `8c3be51` | :wq waits for its overwrite answer |
| Owner review 5 | `dd8a298` | A match over a line break is underlined on both lines |
| Owner review 5 | `46dff84` | A grapheme wider than two cells is repaired whole |
| Owner review 5 | `0cca9a2` | The syntax request covers every visible row |
| Owner syntax review | `59fe026` | A result replaces spans in its windows only |
| Owner syntax review | `4cbc373` | Clippy on the span cache test |
| Owner syntax review | `319b701` | A cancel stops the highlight and object queries |
| Owner syntax review | `f6635c6` | Clippy on the query cancel test |
| Owner syntax review | `21a6f29` | A prompt drops a pending object answer |
| Owner syntax review | `399e35b` | A result too costly to map is skipped |
| Owner syntax review | `f03f68f` | Edit points come from the line index |
| Owner review 6 | `d148986` | R replaces a grapheme two selections share once |
| Owner review 6 | `d183fb5` | & that cannot align changes nothing and says why |
| Owner review 6 | `fb5d2df` | A replayed Q leaves the recording alone |
| Owner review 6 | `ac142ae` | A negative number's minus sign is not a digit |
| Owner reviews 4–6 | the commit after `ac142ae` | These docs and DECISIONS 100 |

## What changed for the user

- **`space x`** asks `compile: ` (prefilled with the last command) and
  runs it with `sh -c`.
  - It runs in the focused document's directory, else Flash's working
    directory.
  - Output and stderr go into `*compilation*`, a read-only document in
    a pane split below. Focus stays where it was.
  - The run ends with a finish line: `finished in 3.2s`, `exited with
    status 2 in 0.1s`, `stopped in 2.0s`, `killed by signal 9 in …` or
    `could not start sh in /the/dir: …`. The status line repeats it.
  - A run keeps 16 MiB of output text. Past that it says `output cut at
    16 MiB: N bytes not shown`.
  - Saving `*compilation*` (`:w path`) writes a copy (`wrote path, N
    bytes`); the output pane stays the live output.
- **In the output pane:** `ret` opens the error on the cursor's line,
  `R` runs the command again (no prompt), and `C-c` stops the run
  (SIGTERM and SIGCONT to its process group, then SIGKILL after 2 s).
  Elsewhere `C-c` still toggles comments.
- **`] q` / `[ q`** (normal and select, from any pane) go to the next
  or previous error.
  - The error's file opens at its line and column in the source pane,
    which takes the focus.
  - The formats are `path:line[:col]`, rustc's `-->` and Python's
    `File "…", line N`. A relative path is relative to the run's
    directory.
- **A run while one is going** asks `a command is running; stop it?
  (y/n)`. A recompile starts once the old run has stopped (about 2 s
  after a stop).
- **A shell prompt takes one line.** A pasted line's final line break
  is dropped; a paste of more lines is refused (`a shell command is one
  line; the paste has N, nothing pasted`).
- **Selection filters** (normal and select):
  - `|` replaces each selection with the command's output; `A-|` runs it
    on each selection, discards its output and changes nothing.
  - `!` and `A-!` insert one output before or after every selection.
  - `$` keeps the selections whose run exits 0.
  - Each filter edit is one undo step. A result whose document changed
    meanwhile applies nothing. A failure says why (`… exited with
    status 1: …`, `… could not start sh in /the/dir: …`), even if the
    document changed meanwhile.
  - Closing a document stops its filter, and its result is discarded.
  - `esc` in normal mode, or `:filter-stop`, stops the focused
    document's filter.
- **Named commands:** `compile`, `recompile`, `compile-stop`,
  `compile-goto-error`, `next-error`, `previous-error`, `filter-stop`,
  `shell-pipe`, `shell-pipe-to`, `shell-insert-output`,
  `shell-append-output` and `shell-keep-pipe`.

## Key → test table

Every S, E, P and F row of gate `11c-1` (16 rows), with the tests that
claim them. Generated by
`python3 -I docs/reference/helix-25.07.1/keytable.py . 11c-1`;
`editor::parity_tests` holds all three gates (`11b-1`, `11b-2`, `11c-1`).

<!-- generated: 16 rows, 0 unclaimed -->
| mode | keys | class | target | claimed by |
|---|---|---|---|---|
| normal | `esc` | P | filter-stop | filter_tests::stop_applies_nothing, selections_tests::kept_mode_and_selection_keys |
| normal | `\|` | P | shell-pipe | filter_tests::pipe_replaces_each_selection_in_one_undo_step |
| normal | `A-\|` | P | shell-pipe-to | filter_tests::pipe_to_changes_nothing |
| normal | `!` | P | shell-insert-output | filter_tests::insert_and_append_use_one_output |
| normal | `A-!` | P | shell-append-output | filter_tests::insert_and_append_use_one_output |
| normal | `$` | P | shell-keep-pipe | filter_tests::keep_pipe_keeps_successes |
| select | `\|` | P | shell-pipe | filter_tests::select_mode_has_the_same_filters |
| select | `A-\|` | P | shell-pipe-to | filter_tests::select_mode_has_the_same_filters |
| select | `!` | P | shell-insert-output | filter_tests::select_mode_has_the_same_filters |
| select | `A-!` | P | shell-append-output | filter_tests::select_mode_has_the_same_filters |
| select | `$` | P | shell-keep-pipe | filter_tests::select_mode_has_the_same_filters |
| normal | `space x` | F | compile | compile_tests::space_x_prompts_and_requests_a_compile |
| normal | `] q` | F | next-error | compile_tests::next_and_previous_error_across_files |
| normal | `[ q` | F | previous-error | compile_tests::next_and_previous_error_across_files |
| select | `] q` | F | next-error | compile_tests::next_and_previous_error_across_files |
| select | `[ q` | F | previous-error | compile_tests::next_and_previous_error_across_files |

## Acceptance (PLAN "Accept when (11c, runner)")

| Requirement | Tests |
|---|---|
| Output and exit status | runner `output_and_exit_status`, `stderr_is_merged`, `a_signal_is_reported`, `a_spawn_error_is_an_end`; compile `output_appends_and_the_finish_line_ends_it`; pty `space_x_shows_output_and_the_finish_line` |
| Stop | runner `stop_ends_a_run_and_its_children`, `stop_continues_a_stopped_group_so_it_acts_on_sigterm`, `a_term_ignoring_command_is_killed`, `stop_kills_a_descendant_the_shell_leaves_behind`, `escalation_never_signals_after_the_leader_is_reaped`, `dropping_the_runner_kills_the_group`; compile `the_stop_first_question_both_ways`, `c_c_in_the_output_pane_stops_and_elsewhere_toggles_comments`; pty `a_flooding_command_keeps_typing_responsive` (`C-c` in the pane) and `a_hung_command_keeps_typing_responsive` (`:q!` kills the sleep) |
| The output cap | runner `the_output_is_capped`, `a_character_cut_by_the_cap_is_dropped`; pty `a_flooding_command_keeps_typing_responsive` (the cut note) |
| `ret` on an error line | compile `ret_on_an_error_line_opens_it`, `ret_in_the_output_pane_looks_for_an_error` |
| Next/previous error across files, past the last, the formats, relative paths | errors `parses_each_format`, `rejects_lookalikes`; compile `next_and_previous_error_across_files`, `each_format_is_found_and_styled`, `error_places_are_resolved_and_clamped`, `an_open_file_is_found_by_its_relative_path_and_keeps_its_pane`; pty `space_x_shows_output_and_the_finish_line` (`] q`) |
| Recompile without a prompt; stop-first both ways; a finish line per end | compile `recompile_reruns_without_a_prompt`, `the_stop_first_question_both_ways`, `output_appends_and_the_finish_line_ends_it` |
| Filter: stale revision rejected | filter `a_stale_revision_applies_nothing` |
| Filter: closed document | filter `a_filter_on_a_closed_document_applies_nothing` (closing stops the filter) |
| Filter: one undo step | filter `pipe_replaces_each_selection_in_one_undo_step`; pty `a_pipe_filter_replaces_the_selection` |
| Filter: one failing selection | filter `one_failing_selection_applies_nothing` |
| Filter: stop | filter `stop_applies_nothing`, `a_stopped_filter_ignores_a_success_already_queued`; runner `filter_stop` |
| Filter: truncation | filter `a_truncated_result_applies_nothing`; runner `filter_truncated` |
| Filter: a second filter on the same document | filter `a_second_filter_on_the_same_document_stops_the_first` |
| A command that hangs or floods stays responsive while typing | pty `a_hung_command_keeps_typing_responsive`, `a_flooding_command_keeps_typing_responsive` (26 keys, each drawn within 2 s, debug and release); runner `one_wake_while_output_waits` |
| Queued messages within bound | runner `one_wake_while_output_waits`, `at_most_one_wake_is_queued`, `a_new_compile_over_untaken_output_keeps_one_wake`; the real main loop: pty `a_flooding_command_keeps_typing_responsive` (`most_wakes_queued` is 1 in the app's log) |
| p99 under 2 ms from the app's log; write-to-output p99 reported | the latency table below |

## Interactive latency

This is the PLAN's real-pty check. Each run uses release, the 1 MB
fixture as Rust (`FLASH_PTY_EXT=rs`), an 80×24 terminal, the `cells`
renderer, and 500 keys sent 5 ms apart in insert mode.

- **The runs:** three runs each of:
  - no command;
  - the brief's flood (`FLASH_PTY_RUN=flood`: `while :; do echo
    'a.rs:1:1: flood'; done`);
  - a faster flood (`FLASH_PTY_RUN=yes`: `yes 'a.rs:1:1: flood'`);
  - a hang (`FLASH_PTY_RUN=hang`: `sleep 600`).
- **The command** is started with `space x` before the keys, and focus
  stays in the source pane.
- **The log** is the app's own: from reading a key to flushing its
  frame.
- **The pty side** is the delay from writing each key to the pty to the
  first output byte after it.
- **Results** are in `bench/results/stage-11c-1-interactive.jsonl`. Each
  run writes the app's line, its LSP line, and a `pty-side` line that
  repeats the log's p99. The flood and yes runs also write the app's
  `"source":"run"` line (fix 1), whose counts the pty-side line repeats:
  - `takes`: frames that took from the runner;
  - `bytes_taken`;
  - `backlogged_takes`: takes that left output behind, because it came
    faster than one take per frame;
  - `events_while_waiting`: input events handled while output waited to
    be taken;
  - `events_while_backlogged`: input events handled in frames that began
    with such a backlog;
  - `most_wakes_queued` (final review): the most runner wakes queued at
    once, counted as sent minus received in the real main loop. The
    one-wake bound holds while it is at most 1. The bench runs above
    predate it.

  These events are the measured keys plus the `i` before them.

| run | log key p50 / p99 / max (µs) | pty-side first byte p50 / p99 (µs) | frame cells p50 / p99 | layout p99 (µs) |
|---|---|---|---|---|
| none 1 | 243 / 400 / 459 | 561 / 839 | 5 / 292 | 281 |
| none 2 | 181 / 410 / 551 | 535 / 779 | 5 / 292 | 313 |
| none 3 | 227 / 381 / 547 | 541 / 784 | 5 / 290 | 277 |
| flood 1 | 236 / 375 / 1892 | 378 / 2944 | 0 / 161 | 241 |
| flood 2 | 230 / 354 / 767 | 383 / 652 | 0 / 237 | 267 |
| flood 3 | 239 / 342 / 1221 | 421 / 703 | 0 / 258 | 267 |
| yes 1 | 274 / 414 / 864 | 506 / 5043 | 5 / 262 | 282 |
| yes 2 | 258 / 426 / 776 | 511 / 4662 | 5 / 263 | 277 |
| yes 3 | 267 / 431 / 1075 | 496 / 4876 | 5 / 263 | 307 |
| hang 1 | 177 / 387 / 998 | 522 / 800 | 5 / 262 | 206 |
| hang 2 | 233 / 579 / 1630 | 531 / 844 | 5 / 262 | 398 |
| hang 3 | 195 / 333 / 856 | 548 / 739 | 5 / 262 | 213 |

How much the measured keys overlapped the output, from the app's
`run` line:

| run | takes | bytes taken | backlogged takes | events while output waited | events during a backlog | keys drawn on their own |
|---|---|---|---|---|---|---|
| flood 1 | 151 478 | 8 996 704 | 1 910 | 497 | 261 | 500 |
| flood 2 | 164 470 | 15 848 144 | 1 322 | 505 | 369 | 500 |
| flood 3 | 99 964 | 16 777 216 | 1 057 | 504 | 407 | 500 |
| yes 1 | 65 | 16 777 216 | 64 | 108 | 106 | 456 |
| yes 2 | 66 | 16 777 216 | 64 | 155 | 155 | 407 |
| yes 3 | 65 | 16 777 216 | 63 | 109 | 109 | 454 |

- **The target holds in every run:** the log's key p99 is under 2 ms.
- **The brief's flood overlaps the whole typing window.**
  - It writes in bursts: output waited to be taken for 497–505 of the
    events.
  - Its output came faster than one take per frame 1 057–1 910 times,
    and 261–407 events were typed during such a backlog.
  - Its output stays under the 16 MiB cap for most of the window:
    runs 1 and 2 took 9.0 and 15.8 MB and never reached it.
- **`yes` floods far faster than a take per frame.**
  - It reaches the cap at once.
  - Its backlog then drains in about 64 full 256 KiB takes. The bounds
    allow no more: 64 × 256 KiB = 16 MiB.
  - 106–155 of the measured keys were typed during that backlog. The
    rest came after it, when the run had nothing left to take.
  - Those keys waited in the kernel for the take under way (at most
    one; a take cost 7–11 ms when T6 measured it, not in this data). That is why the pty side's p99 is 4.7–5.0 ms and
    some keys shared a frame (407–456 drawn on their own). The log,
    which starts when a key is read, stays at 414–431 µs.
- **Both floods are the evidence for the take rule:** keys stay off the
  frames that take, and the deferred takes still happen.
- **The no-run baseline is higher than 11b-2's** recorded 87–99 / 191–243
  µs. The same bench at pre-11c (`e6a2500`, built from `git archive` in
  a temporary directory) measured 176–247 / 362–420 µs the same hour. So
  the machine is slower today, not 11c.

**Before the T6 fix (DECISIONS 096):**
- The flood runs (before fix 1's counts existed) gave a log key p99 of
  51–69 ms (p50 4–16 ms).
- On the pty side, only 88–154 of the 500 keys were drawn on their own,
  with a first-byte p99 of 5–42 ms.
- In debug the flood pty test drew one key in 2.37 s.

**The causes:** a take ran in the frame of the key before it, and a
take of error lines cost 17–49 ms in release (0.7–1 s in debug), rising
with every marker the run had made.

**The fix:**
- A frame that handled keys leaves the take to the next frame.
- `Markers::add_all` appends a batch that sorts after every marker.
- Each error line costs less.

**After the fix:** a take costs 7–11 ms in release (80–145 ms in debug),
and the slowest key in the debug flood test takes 0.15–0.35 s, also
under 12 CPU hogs.

**After the owner's review (2026-11-24, DECISIONS 098).** The same
bench, three runs each, at `c22e437` (built from `git archive` in a
temporary directory, with this commit's bench), with coalescing alone
(256 KiB takes), and with coalescing and 64 KiB takes. The results are
in `bench/results/stage-11c-1-review-base.jsonl`,
`-coalesce-256k.jsonl` and `-interactive.jsonl`. "Waited" is how long
the oldest output each take took had waited since it arrived; "CPU" is
Flash's user and system time over the keys and the 300 ms after them.

| run | log key p99 (µs) | pty first byte p99 (µs) | takes | waited mean / max (ms) | CPU (s) |
|---|---|---|---|---|---|
| flood, `c22e437` | 224–255 | 455–524 | 92 632–269 143 | — | 5.94–7.19 |
| flood, coalesced, 256 KiB | 213–303 | 632–1 208 | 422–435 | 4.1 / 4.3 | 5.32–5.38 |
| flood, coalesced, 64 KiB | 231–268 | 775–1 222 | 414–419 | 4.1 / 8.3 | 5.33–5.40 |
| yes, `c22e437` | 226–247 | 4 121–4 843 | 65–66 | — | 5.90–5.97 |
| yes, coalesced, 256 KiB | 212–228 | 3 166–4 846 | 64 | 105–189 / 209–384 | 5.86–6.00 |
| yes, coalesced, 64 KiB | 202–233 | 1 890–1 917 | 256 | 215–219 / 436–438 | 5.98–6.04 |
| none, 64 KiB | 234–247 | 624–657 | 0 | — | 2.71–2.77 |
| hang, 64 KiB | 203–221 | 618–652 | 0 | — | 2.74–2.76 |

- **Coalescing** cuts the line-by-line flood's takes 200–600-fold and
  its CPU above the no-run window (2.7 s) from 3.2–4.4 s to 2.6 s.
  Output then shows about 4 ms after it is written. The pty side's
  p99 rises to 0.8–1.2 ms, since a key that lands on a take frame waits
  for a larger take.
- **64 KiB takes** halve the pty side's p99 under `yes` (1.9 ms). The cap's
  16 MiB backlog drains over 256 frames instead of 64, so its oldest
  output waits up to 0.44 s.
- **The no-run CPU is syntax work.** The same run with the fixture as
  `.txt` used 0.11 s; the 2.7 s is the 1 MB Rust fixture's highlighting
  per key (Stage 9), not the runner.

**How the bench types its setup:** the `space x` command is typed one
key every 5 ms, as the measured keys are. Sent in one write, its 40-odd
keys were one batch, whose wait for each other was 1–1.6 ms. That set
the log's p99 for those runs while saying nothing about typing.

## Deviations

- **Filters read stdout only** (decision 3). A non-zero exit fails,
  applies nothing, and shows stderr's first line. Helix uses stderr as
  the output when it is non-empty. The ten filter rows are class P for
  this.
- **Stopping a filter** (decision 8): `esc` in normal mode and
  `:filter-stop`. Helix runs filters synchronously, so it has no stop.
  Once a stop is accepted, the run's result is discarded, even a
  success the runner had already queued.
- **The Emacs defaults** (kept by the owner):
  - the output document is `*compilation*`;
  - its view stays where it is while output arrives
    (`compilation-scroll-output` nil);
  - `next-error` moves the focus to the source pane;
  - the finish line shows the elapsed time, not the clock time.
- **Macros:** shell commands are refused during a macro replay (`shell
  commands do not run in macros`), as tree-sitter objects are.
- **`ui.compile.error` and `ui.compile.current`** are theme scopes drawn
  as marker decorations, not `UiStyles` fields (DECISIONS 094, ruling
  T4-a).
- **The bench types its setup** key by key (DECISIONS 096, above).
- **Error visits do not use the jumplist** (ruling T4-c). `] q`, `[ q`
  and `ret` in the output pane move the cursor without a jump, so `C-o`
  does not return from them. `[ q` with no current error says `no
  earlier errors`. The owner may revise either.

## Limits

- **After a normal end, descendants are left alone.** Once a run's shell
  is reaped, only the bytes already available are read. Later output
  from descendants (a `cmd &` left behind) is lost, and those
  descendants are not signalled. A stop does signal the whole group.
- **A stop always takes `STOP_GRACE` (2 s)** before `stopped` is shown.
  The shell is held unreaped (a zombie) until SIGKILL, so its process
  group stays the run's and no signal can reach a reused group ID. The
  escalation therefore always runs.
- **A filter's stdin writer thread may block forever** if a descendant
  never reads its input and is never stopped.
- **An error's file is matched to an open document by path text only.**
  There is no symlink or `..` resolution; the core reads no files. An
  odd spelling of an open file may open a duplicate document.
- **Trace replay diverges after a recorded `space x`.** A replay runs no
  commands, so the compile never ends there.
- **The shell is fixed to `sh -c`** (decision 2).
- **A run shares Flash's terminal** (final review I-1). Each run is a
  background process group in Flash's session, whose controlling
  terminal is the user's tty.
  - A command that opens `/dev/tty` (an ssh passphrase prompt in `git
    push`, `sudo`, `gpg` with pinentry-tty, `git commit` opening an
    editor) can write over the screen at once: raw mode leaves `TOSTOP`
    off. Its first read from the terminal stops it (SIGTTIN), and the
    run then hangs with no explanation.
  - **Mitigations in 11c-1:** a stop sends SIGCONT right after SIGTERM,
    so a stopped group acts on the SIGTERM instead of waiting for the
    SIGKILL (`stopped` still shows after `STOP_GRACE`, as above). When
    a run ends (a compile's end or a filter's result), the next frame
    clears the screen and draws everything, so text the command wrote
    to the terminal goes.
  - **Workaround:** stop such a run with `C-c` in the output pane (or
    `esc` / `:filter-stop` for a filter), and avoid commands that
    prompt.
  - **Accepted by the owner as a limitation** (2026-11-27, DECISIONS
    102). The fix would be a new session for the child (`setsid`), as
    Emacs's `M-x compile` gives its process a pty of its own.
    `CommandExt::setsid` is still unstable (rustc 1.99.1),
    `pre_exec` is `unsafe` (banned by `forbid(unsafe_code)`), and
    exec-ing through `setsid(1)` is Linux-only and forks when its caller
    leads a process group. A new session alone makes such commands fail
    with no terminal rather than prompt; answering prompts needs a pty
    per run.
- **A flood still costs CPU while it lasts** (final review M-2,
  reduced by DECISIONS 098). Small output is coalesced for 4 ms, so a
  line-by-line flood is at most one take per 4 ms and a frame (about 420
  in a 3 s bench run), not 30–45 k a second; each take parses its error
  lines and redraws while the output pane is shown.
- **A recompile after a stop waits for the old run** (DECISIONS 099):
  the new build starts once the old one is reaped, about `STOP_GRACE`
  (2 s) after the stop. The editor does not wait.
- **Output shows up to 4 ms late** (`RUN_COALESCE`) while it is less
  than a take; a cap's backlog drains at 64 KiB a frame, so its last
  bytes can wait about 0.4 s.
- **Error lines keep their markers until the next run.** A flood of
  error lines (`yes 'a.c:1:1: x'`) makes about 1 M errors within the
  16 MiB cap, each with a marker. Consecutive errors naming one file
  share one path (final review M-1), but the errors and markers still
  grow with the output, and they are freed only by the next run.
- **Limits added by owner reviews 4–6** (DECISIONS 100):
  - `:wq` relies on a frontend reporting one document's saves in the
    order asked (Flash's does; `Request::Save` says so).
  - A document that may hold a lone CR has its LSP positions counted
    from the start of the text (O(offset) per position); the flag is
    never cleared while it is attached.
  - A syntax result more than `STALE_MAP_BUDGET` span-revisions old is
    skipped; while typing outruns the worker, the provisional spans
    (mapped through each edit) are what shows. The span cache keeps at
    most 64 Ki spans from earlier results.
  - The revision log keeps each revision's text (an O(1) rope snapshot),
    which pins the nodes an edit copied: a few KB an entry under typing,
    up to its 1,024 entries.
  - A search match starting more than `OVERRUN` (1 KiB) before a line's
    window is not underlined there.
  - `&` refuses to align when tabs before the selections keep their
    columns apart (it does not convert tabs or align by characters).

## Tests

- **New in this task:**
  - pty `space_x_shows_output_and_the_finish_line`,
    `a_hung_command_keeps_typing_responsive`,
    `a_flooding_command_keeps_typing_responsive` and
    `a_pipe_filter_replaces_the_selection`;
  - `interactive_latency` gains `FLASH_PTY_RUN=flood|yes|hang` and its
    `pty-side` line, and the app's latency log gains a `run` line of the
    runner's counts (fix 1; `latency::tests::run_counts_json`);
  - for the fix, `marker::tests::a_batch_after_every_marker_is_appended`,
    `an_append_after_a_shift_keeps_both_positions` and
    `a_batch_not_after_every_marker_is_rebuilt`, the proptest
    `marker::proptests::appending_matches_rebuilding` (same ids,
    markers, queries and chunk bookkeeping as a rebuild, before and
    after an edit), and `text::proptests::line_ranges_match_line_range`.
- **Failing first:**
  - before the fix, the flood pty test failed in debug (`key b took
    2.37s`) and the flood latency run missed the target;
  - each of four mutations of the append path, and two of
    `line_ranges`, fails the new tests.
- **Final review fixes** (DECISIONS 097), each failing first:
  - runner `stop_continues_a_stopped_group_so_it_acts_on_sigterm` (the
    shell, stopped by `kill -STOP $$`, was still `T` 0.5 s after the
    stop); `stop_kills_a_descendant_the_shell_leaves_behind` now expects
    the SIGCONT in the group's log;
  - filter `a_failure_says_why_even_after_an_edit` (said `the document
    changed`), `a_filter_on_a_closed_document_applies_nothing` (now
    requires the `StopRun` and a discarded result) and
    `every_failure_says_why`, compile
    `output_appends_and_the_finish_line_ends_it` (the run directory in
    `could not start sh in …`);
  - compile `consecutive_errors_share_one_path` (two allocations
    before);
  - `latency::tests::wake_count_keeps_the_most_queued` and
    `run_counts_json`; pty `a_flooding_command_keeps_typing_responsive`
    asserts `"most_wakes_queued":1` (it was 0 before the main loop
    counted);
  - pty `a_run_that_wrote_to_the_terminal_is_cleared_when_it_ends`, with
    the pty as the editor's controlling terminal (no screen clear after
    the command's `/dev/tty` write before).
- **Owner review fixes** (DECISIONS 098), each failing first: filter
  `review_one_output_for_many_selections_is_capped_in_total`; runner
  `review_a_take_before_its_wake_is_received_keeps_the_flag`,
  `small_output_waits_for_the_coalesce_delay`,
  `a_flood_of_small_writes_is_taken_in_batches`,
  `a_passed_deadline_is_met_while_data_never_pauses` and
  `a_take_says_how_long_its_oldest_output_waited`;
  `latency::tests::run_counts_json`. `a_full_take_and_the_end_wake_at_once`
  guards the bypasses. The runner tests that model the main loop now
  call `Runner::received` as it does.
- **Owner reviews 2 and 3** (DECISIONS 099), each failing first:
  - runner `review_owed_output_wakes_before_the_exit_when_the_pipe_closes`,
    `review_a_split_character_keeps_the_wake_owed_for_earlier_text`,
    `review_a_recompile_starts_once_the_old_run_has_stopped`,
    `review_a_queued_compile_that_is_stopped_or_dropped_never_starts`,
    `review_queued_compiles_share_one_waiting_thread`,
    `review_a_failing_filter_over_the_cap_reports_its_failure`,
    `review_pipe_to_discards_stdout_and_runs_every_input`,
    `pipe_to_keeps_no_output_and_stops_at_a_failure`,
    `review_the_cap_bounds_the_decoded_text` and
    `a_character_cut_short_at_the_end_still_fits_the_cap`;
  - `schedule::tests` `review_a_second_wake_in_a_frame_waits_for_the_next`,
    `review_a_due_take_waits_at_most_its_bound_behind_input`,
    `a_wake_with_nothing_else_is_taken_at_once`,
    `a_wake_in_a_frame_of_keys_waits_for_a_frame_without_input` and
    `a_backlog_is_due_again_and_bounded_from_its_take`;
  - compile `review_a_late_load_for_an_older_run_or_visit_is_dropped`,
    `review_a_multiline_paste_into_a_shell_prompt_is_refused`,
    `review_a_column_cut_by_the_scan_cap_is_not_read`,
    `review_alternating_errors_share_their_paths`,
    `review_saving_the_output_exports_it`,
    `review_a_newline_in_the_run_dir_keeps_error_lines_in_place` and
    `review_a_line_cut_by_the_output_cap_is_not_an_error`;
    `run::errors_tests::review_a_number_cut_by_the_scan_cap_is_not_read`;
  - filter `pipe_to_changes_nothing` and
    `select_mode_has_the_same_filters` check `FilterUse`.
- **Owner reviews 4–6 and the syntax review** (DECISIONS 100), each
  failing first:
  - commands `review_wq_does_not_quit_on_an_earlier_save`,
    `review_wq_waits_for_its_overwrite_answer`; windows
    `review_a_late_g_f_opens_in_the_pane_that_asked`,
    `review_one_file_by_two_spellings_is_one_document`; LSP calls
    `review_an_older_definition_load_does_not_take_the_focus_back`;
  - LSP: `sync::tests::review_a_lone_cr_ends_a_line_for_the_server` and
    the sync proptest with lone CRs, `encoding::tests::a_lone_cr_ends_a_line`,
    fake `review_exit_waits_for_the_shutdown_reply` (and the fake runs
    with `\r` pieces);
  - terminal `review_a_match_over_a_line_break_is_underlined_on_both_lines`,
    `grid::tests::writing_over_any_cell_of_a_wider_grapheme_blanks_all_of_it`,
    `a_disputed_three_cell_grapheme_is_blanked_whole`;
  - syntax `review_every_visible_wrapped_row_is_requested`,
    `review_a_result_for_other_windows_keeps_the_spans_outside_them`,
    `syntax::tests::an_install_replaces_spans_inside_its_windows_only`,
    flash-syntax `review_a_cancel_stops_the_queries_too`, objects
    `review_a_prompt_drops_a_pending_object_answer`,
    `review_a_result_too_costly_to_map_is_skipped`,
    `syntax::tests::review_edit_points_do_not_scan_the_deleted_bytes`;
  - `trace::tests::review_the_writer_refuses_a_line_the_reader_would_refuse`,
    `run::errors::tests::review_a_number_cut_from_what_follows_it_is_not_read`,
    compile `review_a_line_number_cut_from_its_letter_is_not_read`,
    `document::tests::review_an_offset_inside_a_deleted_character_is_rejected`,
    backlog `review_replace_with_two_selections_in_one_grapheme`,
    `review_align_that_cannot_settle_changes_nothing`, macros
    `review_a_replayed_q_leaves_the_recording_alone`, and the
    `-99_999` cases of `increment::test::test_increment_with_separators`.
- **Tasks 1–5:** see their commits and DECISIONS 093–095:
  `run::errors_tests`, `runner_tests`, `editor::compile_tests` and
  `editor::filter_tests`, plus `document::tests` for read-only
  documents and the untracked append.

## Commands and results (2026-11-22)

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets
  --offline -- -D warnings` and `cargo test --workspace --offline`: pass
  (`flash-core` lib 857 of 857; pty 32 of 32, 2 ignored).
- `PROPTEST_CASES=4096 cargo test --workspace --offline --release --no-fail-fast`: pass at `d0668be` plus this task's tree (`flash-core` lib 857 of 857; flash-syntax 21; pty 29 passed, 5 ignored: the 3 debug-only hooks and the 2 benches; the four new pty tests pass in release).
- `python3 -I docs/reference/helix-25.07.1/keytable.py . 11c-1`: 16
  rows, 0 unclaimed.
- **After the final review fixes (2026-11-23, at `4074a22`):** `cargo
  fmt --all -- --check`, `cargo clippy --workspace --all-targets
  --offline -- -D warnings` and `cargo test --workspace --offline`: pass
  (`flash_app` lib 50, `flash-core` lib 859 of 859; pty 33 of 33, 2
  ignored). The release proptest suite and the latency bench were not
  run again.
- **After the owner's review fixes (2026-11-24):** `cargo fmt --all --
  --check`, `cargo clippy --workspace --all-targets --offline -- -D
  warnings` and `cargo test --workspace --offline`: pass (`flash_app`
  lib 56, `flash-core` lib 860, pty 33 of 33, 2 ignored). The latency
  bench above was run at `c22e437`, `25e0b69` (256 KiB) and the 64 KiB
  tree.
- **After the owner's second and third reviews (2026-11-24, at
  `c9e068e`):** `cargo fmt --all -- --check` and `cargo clippy
  --workspace --all-targets --offline -- -D warnings`: pass. `cargo test
  --workspace --offline --no-fail-fast -- --skip parity_tests`: pass
  (`flash_app` lib 71, `flash-core` lib 861 with the 7 parity tests
  skipped, pty 33 of 33, 2 ignored). The parity tests were run apart, on
  a `git archive` of `c9e068e`: 7 of 7 (the working tree held an
  uncommitted edit to `parity.tsv` that was not part of this work). The
  release proptest suite and the latency bench were not run again.
- **After the owner's fourth to sixth reviews and the syntax review
  (2026-11-24, at `ac142ae`):** `cargo fmt --all -- --check`, `cargo
  clippy --workspace --all-targets --offline -- -D warnings` and `cargo
  test --workspace --offline --no-fail-fast`: pass (`flash_app` lib 71,
  `flash-core` lib 886, alloc 1, `flash-lsp` lib 16 and fake 28,
  `flash-syntax` 22, `flash-term` 73, cli 7, pty 33 of 33 with 2
  ignored). The release proptest suite and the latency bench were not
  run again.

## pty test reliability

- **`ctrl_z_suspends_and_continuing_resumes`** flaked once under
  full-workspace load during Task 5. It did not fail in any of 279 runs
  at pre-11c (`e6a2500`, built from `git archive` in a temporary
  directory) or at HEAD:
  - 30 + 30 runs alone;
  - 80 + 80 runs, 8 at a time, under 12 CPU hogs;
  - 15 + 15 runs of the whole pty suite through cargo, under 8 CPU hogs;
  - 29 more runs in loops whose LSP tests could not build their server.

  11c does not touch the suspend path. It is not a regression; it is
  recorded as a timing flake that has not been reproduced.
- **Two flakes happen at both commits** under load in the whole-suite
  runs, so they are pre-existing:
  - `a_signal_is_served_while_keys_keep_arriving` (known,
    stage-10b.md): once in 15 at pre-11c and once in 15 at HEAD.
  - `a_terminal_that_hangs_up_ends_the_editor` (new to the record):
    once at HEAD in those runs; in the earlier loops, twice at HEAD and
    once at pre-11c.

## Review

- **Implementer review of Task 6.** The fix keeps the take rule:
  - A `Msg::Run` that arrives in a frame of keys sets `run_due`, and the
    next frame without a key takes.
  - `run_due` changes only after a take, so a deferred take is never
    dropped. The runner queues no new wake until a take clears its flag.
  - The append path is used only when every new marker's `(start, end,
    id)` is after the last chunk's last key. Otherwise it is today's
    rebuild.
  - `line_ranges` is checked against `line_range` by a proptest. The
    compile tests and every other test pass unchanged.
- The independent review is for the owner to ask for (plan Step 4).
- **Final whole-branch review** (2026-11-23,
  `.superpowers/sdd/2026-11-22-stage-11c-1-runner/final-review-report.md`):
  ready to merge with fixes. I-1 and M-1–M-8 are addressed in
  `4074a22` and the docs that follow it: fixed in code (I-1's
  mitigations, M-1, M-3–M-6) or recorded here (I-1's limit, M-2, M-7,
  M-8). DECISIONS 097.
- **The owner's review** (2026-11-24, at `c22e437`, with reproducers):
  approval held for a filter edit that multiplied a capped result and a
  race in the one-wake bound; it also asked for 64 KiB takes and
  coalesced small writes. All four are in DECISIONS 098. Its choice for
  I-1 then was `process-wrap`'s session wrapper (option 3), never built
  (the crate is not in the offline cache); on 2026-11-27 the owner
  accepted I-1 as a limitation instead (DECISIONS 102).
- **The owner's second and third reviews** (2026-11-24, with
  reproducers): sixteen findings (restart order, lost wakes, the frame
  budget, stale or wrong error places, memory, filters, prompts and
  saving the output), all fixed in the commits above; DECISIONS 099.
  The owner's reproducers have not been run again against the fixes.
- **The owner's fourth to sixth reviews and the syntax review**
  (2026-11-24): twenty-two findings (quitting, opening files, LSP lines
  and shutdown, rendering, syntax scheduling and cost, traces, the scan
  cap, history offsets, `r`, `&`, macros, increments), all fixed in the
  commits above; DECISIONS 100. The syntax fixes keep the architecture
  (incremental parse on the worker, cached spans for the renderer), as
  the owner asked. The reproducers have not been run again against the
  fixes.

## Known limitations

- `parity.tsv`'s `today` column is still the pre-11b snapshot (as in
  11b-2).
- `apps/flash/tests/pty.rs` is about 1 780 lines. The runner tests could
  move to a module of their own before 11c-2 adds the pickers'.

## Next stage

11c-2 (the picker component and the pickers), after the owner approves
11c-1.
