# Stage 11c-1: the runner — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** approved by the owner on 2026-11-22, with two fixes now
written in:
- a stop covers the whole process group, and delayed escalation never
  signals a reused group ID (Task 2);
- a stopped filter's result never applies, even if it was already
  queued (Task 5).

Decisions 1–8 and the four defaults are approved. Execution:
subagent-driven, with a fresh implementer and reviewer per task.

**Goal:** `space x` works like Emacs's `M-x compile`: a read-only output
pane, error navigation from any pane, recompile, stop, and one run at a
time. Helix's selection filters `| A-| ! A-! $` run on the same runner
under Stage 10's stale-edit rule. Typing stays responsive while a command
hangs or floods its output.

**Architecture:**
- `flash-core` owns every decision and does no I/O. It builds the jobs,
  writes the output document, parses error lines, navigates, and applies
  filter results. The jobs and results are plain data in a new
  `flash-core/src/run.rs`, as `SearchJob` is.
- The binary owns the processes. A new `apps/flash/src/runner.rs` spawns
  `sh -c` in its own process group and reads output into a capped buffer
  it owns. It puts at most one wake message in the app channel at a time,
  following `flash-lsp`'s `ready_sent` flag (`client.rs:198`). The main
  loop takes at most 256 KiB of output per frame.
- The output-pane keys are a key layer resolved before the view's mode,
  as `[keys.completion]` is (`editor/mod.rs:1152`).

**Tech Stack:** Rust (build minimum still 1.85; DECISIONS 091 raises it to
1.89 only in 11c-2) and `rustix` 1.1.6, already a dependency, which gains
the `process` feature for `kill_process_group`. No new crates.

**Spec:**
- `docs/PLAN.md` Stage 11, section "11c — Shell commands and pickers":
  the `space x` text, "works like Emacs's `M-x compile`", the selection
  filters, "Bounds at every step", "Latency is measured from outside the
  app", and "Accept when (11c, runner)";
- DECISIONS 091 (two gates) and 092 (this plan's decisions);
- the manifest `docs/reference/helix-25.07.1/parity.tsv`, rows `| A-| !
  A-! $` (normal, select) and `space x`.

## Global Constraints

- Branch `stage-11c`, one local commit per task (D2). Never push.
- No key handling in Rust. Bindings change only in
  `crates/flash-core/src/editor/default-config.toml`.
- Every newly bound key has a manifest row (`classify.py`, in the same
  task) and a behaviour test ending in `covers(&ed, &[...])`.
- DECISIONS continue at 092: 092 holds this plan's decisions and is
  committed with the plan; each task that binds keys adds its own entry.
- `flash-core` spawns nothing, reads no files and starts no threads.
  `apps/flash/src/lib.rs` keeps `#![forbid(unsafe_code)]`; use `rustix`'s
  safe calls only.
- Build minimum 1.85: no standard-library API newer than 1.85
  (`std::io::pipe` is 1.87; use `rustix::pipe::pipe`). Clippy's
  `incompatible_msrv` enforces this.
- Every edit to a normal document is one transaction through
  `Document::commit`.
- Every task ends with these passing:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets --offline -- -D warnings`
    (no `#[allow]` added)
  - `cargo test --workspace --offline`
- Do not edit the owner's untracked files (`bench/pty_latency.py`,
  `bench/results/*-pty*.jsonl`, `docs/neovim-config-audit.md`).

## Owner decisions (DECISIONS 092)

Decisions 1–7 were approved as proposed on 2026-11-22.

1. **Keys.** `] q` / `[ q` go to the next or previous error, from any
   pane, in normal and select mode. Both keys are free in Helix 25.07.1.
   In the output pane (layer `[keys.compilation]`): `ret` opens the error
   on the cursor's line, `R` recompiles, and `C-c` stops the run. `C-c`
   stays the comment toggle everywhere else. Named commands: `compile`,
   `recompile`, `compile-stop`, `compile-goto-error`, `next-error`,
   `previous-error`.
2. **The shell is `sh -c`**, fixed in 11c-1 (Helix's default).
3. **Filters read stdout only.** A non-zero exit fails, applies nothing,
   and puts stderr's first line on the status line. `$` keeps the ranges
   whose run exits 0. This deviates from Helix, which replaces with stderr
   whenever stderr is non-empty; the manifest rows say so (class P).
4. **The finish line shows the elapsed time**, not the wall-clock time.
5. **Bounds:**
   - Output: a run keeps at most 16 MiB (`RUN_OUTPUT_CAP`), with a note
     when it is cut.
   - Per frame: the main loop takes at most 256 KiB (`RUN_TAKE_MAX`).
   - Wake messages: at most one queued per runner.
   - Filters: output capped at 16 MiB across a filter's selections; a cut
     result is a failure.
   - Stopping: SIGTERM to the process group, then SIGKILL after 2 s
     (`STOP_GRACE`).
   - `space x` merges stdout and stderr into one pipe.
6. **The output pane** is a horizontal split below the focused pane, and
   focus stays where it was. An error opens in the last focused pane that
   is not the output pane.
7. **Run directory:** the focused document's directory, else Flash's
   working directory. Recompile reuses the directory of the last run.
8. **Stopping a filter** (owner 2026-11-22). `esc` in normal mode and
   `:filter-stop` both stop the focused document's running filter. With
   no filter running, `esc` does what it does today (nothing; the keymap
   cancels a pending key sequence first). Once the editor accepts the
   stop, that run's result is discarded, even if the worker already
   queued a success.

Defaults set by this plan (the owner kept all four, 2026-11-22):
- The output document is named `*compilation*`.
- Its view stays where it is while output arrives, as Emacs's default
  (`compilation-scroll-output` nil).
- `next-error` moves focus to the source pane, as Emacs's `next-error`
  selects the window.
- During a macro replay, shell commands are refused with `shell commands
  do not run in macros`, as tree-sitter objects are (DECISIONS 079).

## Facts pinned from Helix 25.07.1 (`commands.rs.txt`)

| Topic | Helix | Where |
|---|---|---|
| Prompts | `pipe:`, `pipe-to:`, `insert-output:`, `append-output:`, `keep-pipe:`; Enter on empty input does nothing | 6172-6200, 6385-6400 |
| `\|` / `A-\|` | each range's text is the command's stdin, once per range; `\|` replaces the range with the output, `A-\|` changes nothing | 6304-6383 |
| `!` / `A-!` | run once with no input; the same output goes before (`!`) or after (`A-!`) every range | 6320-6340 |
| Trailing newline | if the input (the range's text; for `!`/`A-!`, the first range's) does not end in `\n`, one trailing `\n` (and a `\r` before it) is dropped from the output | 6326-6332 |
| New selection | each range becomes its inserted output, keeping its direction; primary index kept | 6350-6370 |
| `$` | ranges whose run succeeds are kept; the primary is the first kept range at or after the old primary, else the last; none kept: `No selections remaining`, selection unchanged | 6188-6231 |

## Review Focus

1. **Output split mid-character or mid-line.** A read can end inside a
   UTF-8 character, and a 256 KiB take can end inside an error line. The
   character is decoded once, whole. The line is parsed once, when its
   newline arrives. Tests in Task 2 (`a_split_character_is_decoded_once`)
   and Task 4 (`an_error_line_split_across_takes_is_found_once`).
2. **Closing the output pane during a run.** The run keeps going and
   the document stays (hidden). `space x`, `] q` and `R` show it again
   in a new split. Quitting never asks about `*compilation*`. Test in
   Task 3 (`closing_the_output_pane_keeps_the_run`).
3. **No orphan processes, and no stray signals.** Stopping kills the
   whole group, including a descendant that ignores SIGTERM after the
   shell has exited on it. Quitting, or dropping the runner, with `sh -c
   'sleep 600 & wait'` running leaves no `sleep` behind. No signal is ever
   sent to a group whose leader has been reaped, so a reused group ID
   cannot be hit. Tests in Task 2
   (`stop_kills_a_descendant_the_shell_leaves_behind`,
   `escalation_never_signals_after_the_leader_is_reaped`,
   `dropping_the_runner_kills_the_group`) and Task 6 (pty).
4. **Error places that do not fit.** A path relative to a run directory
   that is not Flash's working directory, a path that does not exist, a
   line past the end, and a column past the line's end. The place opens
   clamped to the last line or the line's end. A missing file is
   reported and nothing opens. Test in Task 4
   (`error_places_are_resolved_and_clamped`).
5. **A large filter input.** A 1 MiB selection through `cat` must not
   deadlock on a full pipe; stdin is written from its own thread.
   Neither may a filter whose document closes before it finishes. Tests
   in Task 2 (`a_filter_input_larger_than_the_pipe_does_not_block`) and
   Task 5 (`a_filter_on_a_closed_document_applies_nothing`).

---

### Task 1: Shared run types, error-line parser, read-only output document

**Files:**
- Create: `crates/flash-core/src/run.rs` (types; re-exported from `lib.rs`),
  `crates/flash-core/src/run/errors.rs`, `run/errors_tests.rs`
- Modify: `crates/flash-core/src/document/mod.rs`, `document/tests.rs`,
  `editor/commands.rs` (`quit_command`, `close_view_command`)

**Interfaces:**
- Produces:
  ```rust
  // run.rs
  pub const RUN_OUTPUT_CAP: usize = 16 << 20;
  pub const RUN_TAKE_MAX: usize = 256 << 10;
  pub const FILTER_OUTPUT_CAP: usize = 16 << 20;
  pub const STOP_GRACE: Duration = Duration::from_secs(2);
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)] pub struct RunId(pub u64);
  pub struct CompileJob { pub id: RunId, pub command: String, pub dir: PathBuf }
  pub enum FilterInput { Each(Vec<String>), Once }     // `| A-| $` / `! A-!`
  pub struct FilterJob { pub id: RunId, pub command: String, pub dir: PathBuf,
                         pub input: FilterInput, pub status_only: bool }   // `$`
  pub enum RunExit { Code(i32), Signal(i32), Stopped, SpawnFailed(String) }
  pub struct RunEnd { pub exit: RunExit, pub elapsed: Duration, pub dropped: u64 }
  pub struct RunUpdate { pub id: RunId, pub text: String, pub end: Option<RunEnd> }
  pub enum FilterOutput { Texts(Vec<String>), Statuses(Vec<bool>) }
  pub enum FilterError { Spawn(String), Exit { index: usize, exit: RunExit, stderr_line: String },
                         NotUtf8 { index: usize }, Truncated, Stopped }
  pub struct FilterDone { pub id: RunId, pub result: Result<FilterOutput, FilterError> }
  // run/errors.rs
  pub struct ErrorPlace<'a> { pub path: &'a str, pub line: u32, pub col: Option<u32> } // 1-based
  pub const ERROR_SCAN_MAX: usize = 4096;   // longer lines are scanned only this far
  pub fn parse_error_line(line: &str) -> Option<ErrorPlace<'_>>;
  pub fn format_elapsed(d: Duration) -> String;  // "3.2s" under 60 s, else "4m05s"
  // document/mod.rs
  pub fn is_read_only(&self) -> bool;
  pub(crate) fn set_read_only(&mut self, on: bool);
  pub(crate) fn set_name(&mut self, name: Option<String>);  pub fn name(&self) -> Option<&str>;
  /// Appends `piece` at the end without a view and without history; maps
  /// every view's selection and the markers; advances the revision.
  pub(crate) fn append_untracked(&mut self, piece: &str) -> Revision;
  /// Replaces the whole text with `text`; history reset to one root node.
  pub(crate) fn reset_untracked(&mut self, text: &str) -> Revision;
  // CommitError gains `ReadOnly`; commit, commit_with, undo, redo and goto
  // return it on a read-only document and change nothing.
  ```

- [ ] **Step 1: Write the failing tests** in `run/errors_tests.rs`:
  `parses_each_format` asserts that each line gives `Some((path, line,
  col))`:
  `src/a.c:3:5: error: x` → `("src/a.c",3,Some(5))`;
  `a.txt:12:match` (grep) → `("a.txt",12,None)`;
  `  --> crates/x/src/lib.rs:40:9` → `("crates/x/src/lib.rs",40,Some(9))`;
  `  File "/tmp/t.py", line 7, in <module>` → `("/tmp/t.py",7,None)`;
  `Makefile:3:` → `("Makefile",3,None)`.
  `rejects_lookalikes`: `None` for `12:30:45`, `error[E0308]: mismatched
  types`, `warning: unused`, `http://host:80/x`, `a.c:0:1` (line 0),
  `a.c:x:1`, an empty line, and a 10 000-byte line whose `:3:` lies past
  `ERROR_SCAN_MAX`.
  `format_elapsed`: 3 200 ms → `"3.2s"`, 59 940 ms → `"59.9s"`, 245 s →
  `"4m05s"`.
  In `document/tests.rs`:
  `a_read_only_document_refuses_commits`: `commit`, `undo`, `redo` → `Err(ReadOnly)`,
  text and revision unchanged.
  `append_untracked_maps_selections_and_leaves_no_history`: two views,
  each selection unchanged by an append at the end unless it touched the
  end; `history().len()` stays 1.
  In `editor/commands_tests.rs`:
  `quit_ignores_read_only_documents`: a modified read-only document,
  `quit` quits without asking.

- [ ] **Step 2:** Run `cargo test -p flash-core --offline run:: document::
  quit_ignores` and check that they fail to compile or fail.

- [ ] **Step 3: Implement.** `parse_error_line` is hand-written; no regex.
  It tries the formats in this order:
  - **rustc:** after leading whitespace, `--> ` and then `path:line:col`.
  - **Python:** after leading whitespace, `File "path", line N`.
  - **General:** at column 0, `path:line[:col]`, followed by `:`,
    whitespace, or the end of the line. The path is non-empty, contains
    no whitespace and no `:`, and is not all digits. Line ≥ 1;
    col ≥ 1 if present.

  The quit and close-view checks skip documents where `is_read_only()`
  is true.

- [ ] **Step 4:** Run the same tests; they pass. Then run the three
  global checks.

- [ ] **Step 5: Commit** `11c-1 T1: run types, error-line parser, read-only documents`.

### Task 2: The runner in the binary

**Files:**
- Create: `apps/flash/src/runner.rs`, `apps/flash/src/runner_tests.rs`
- Modify: `apps/flash/src/lib.rs` (`pub mod runner`), `apps/flash/Cargo.toml`
  (`rustix` features gain `"process"`)

**Interfaces:**
- Consumes: Task 1's `run.rs` types and constants.
- Produces:
  ```rust
  pub struct Runner { /* shared state behind Arc<Mutex<..>>, a wake flag */ }
  impl Runner {
      /// `wake` sends one wake message (returns false once the app is gone).
      /// It is called only when no wake is outstanding.
      pub fn new(wake: impl Fn() -> bool + Send + Sync + 'static) -> Runner;
      /// Starts a compile; a spawn failure arrives as an update whose end is
      /// `SpawnFailed`. A compile already running is stopped first.
      pub fn compile(&mut self, job: CompileJob);
      pub fn filter(&mut self, job: FilterJob);
      /// SIGTERM to the group; at STOP_GRACE, SIGKILL to the group unless it
      /// is empty; only then is the leader reaped and the end (`Stopped`)
      /// reported. Unknown or already-reaped ids send nothing.
      pub fn stop(&mut self, id: RunId);
      /// At most `max` bytes of the compile's text (never splitting a char)
      /// plus its end once all text is taken. Clears the wake flag only when
      /// nothing is left.
      pub fn take(&self, max: usize) -> Option<RunUpdate>;
      pub fn has_more(&self) -> bool;
      pub fn take_filters(&self) -> Vec<FilterDone>;
  }
  impl Drop for Runner { /* SIGKILL every running group, no wait */ }
  ```

- [ ] **Step 1: Write the failing tests** in `runner_tests.rs`. They use
  real `sh`, a test `wake` that counts calls, and a 10 s timeout on every
  wait. Each test name says what it checks:
  - `output_and_exit_status`: `printf 'a\nb\n'; exit 3` → text `"a\nb\n"`,
    end `Code(3)`.
  - `stderr_is_merged`: `echo out; echo err >&2` → both lines.
  - `a_signal_is_reported`: `kill -9 $$` → `Signal(9)`.
  - `stop_ends_a_run_and_its_children`: `sleep 600 & wait`, `stop` → end
    `Stopped` within `STOP_GRACE + 1 s`, and the `sleep` pid (echoed
    first) is gone (`rustix::process::test_kill_process`).
  - `a_term_ignoring_command_is_killed`: `trap '' TERM; sleep 600` →
    `Stopped` after ≥ `STOP_GRACE`.
  - `stop_kills_a_descendant_the_shell_leaves_behind`: `(trap '' TERM;
    exec sleep 600) & echo $!; wait`. The shell exits on SIGTERM at once
    and the `sleep` ignores it. Expected: the `sleep` (its pid read from
    the output) is gone within `STOP_GRACE + 1 s`, and the end is
    `Stopped`, reported only after the group's SIGKILL. While the grace
    runs, the shell's pid is still held as an unreaped zombie
    (`/proc/<pid>/stat` state `Z`).
  - `escalation_never_signals_after_the_leader_is_reaped`: with the
    runner's signal log (below) on, three cases:
    - a stopped run whose whole group exits on SIGTERM;
    - a run that finishes normally while a `stop` for it races in;
    - `stop` called after the end was reported.

    In every case, each logged `(pgid, signal)` is sent before that
    leader's reap, and the last case logs nothing.
  - `the_output_is_capped`: `head -c 20000000 /dev/zero | tr '\0' x` →
    taken text totals exactly `RUN_OUTPUT_CAP`, `dropped == 20000000 -
    RUN_OUTPUT_CAP`, end `Code(0)`.
  - `one_wake_while_output_waits`: `seq 1 200000`, no take until the end →
    `wake` called once; after `take` drains, the next output wakes again.
  - `take_respects_max`: each take's text ≤ `RUN_TAKE_MAX` bytes and is
    whole UTF-8.
  - `a_split_character_is_decoded_once`: `printf '\xc3'; sleep 0.2;
    printf '\xa9\n'` → `"é\n"`. Invalid bytes become U+FFFD.
  - `a_spawn_error_is_an_end`: dir that does not exist →
    `SpawnFailed(_)`.
  - `dropping_the_runner_kills_the_group`: as the stop test, drop → the
    `sleep` is gone within 1 s.
  - Filters:
    - `filters_pipe_each_input`: `tr a-z A-Z`, `Each(["ab","cd\n"])` →
      `Texts(["AB","CD\n"])`. The runner returns output as is; the
      trailing-newline rule belongs to the editor (Task 5).
    - `filter_once_runs_once`: `echo $$`, `Once` → one text.
    - `filter_nonzero_fails_with_stderr`: `echo bad >&2; exit 1` →
      `Exit{index:0, exit:Code(1), stderr_line:"bad"}`.
    - `status_only_reports_each`: `grep -q a`, `Each(["a","b"])` →
      `Statuses([true,false])`.
    - `filter_truncated`: output > `FILTER_OUTPUT_CAP` → `Truncated`.
    - `filter_not_utf8`: `printf '\xff'` → `NotUtf8{index:0}`.
    - `filter_stop`: `sleep 600` → `Stopped`.
  - `a_filter_input_larger_than_the_pipe_does_not_block`: `cat` with
    1 MiB in → the same text out.

- [ ] **Step 2:** Run `cargo test -p flash --offline runner`. They fail.

- [ ] **Step 3: Implement.**
  - Spawn: `Command::new("sh").arg("-c").arg(cmd)`, `.current_dir(dir)`
    and `.process_group(0)`.
  - Compile: stdin null; stdout and stderr both on the write end of one
    `rustix::pipe::pipe()` (the end cloned once).
  - Filters: piped stdin, written by its own thread; stdout piped;
    stderr piped and capped at 64 KiB.
  - One reader thread per run fills the shared buffer up to the cap and
    then keeps reading, counting what it drops, so the child never blocks
    on a full pipe.
  - A waiter thread records the exit and the elapsed time (`Instant` at
    spawn).
  - Reaping and signalling (fix 1, owner 2026-11-22):
    - The group ID is the shell's pid, and it is safe to signal only
      while the shell is unreaped.
    - The waiter thread observes the shell's exit with
      `rustix::process::waitid(WaitId::Pid(pid), EXITED | NOWAIT)`, which
      leaves it a zombie, and reaps it (`Child::wait`) only under the
      run's state lock.
    - Every group signal is sent under that same lock, and only while
      `reaped` is false.
    - Stop sends `Term` to the group and records the stop deadline (now
      + `STOP_GRACE`).
    - When the shell has exited and a stop is pending, the waiter holds
      it unreaped until the deadline. It then sends `Kill` to the group
      unless `test_kill_process_group` says the group is empty, and only
      then reaps. A stop timer does the same if the shell is still
      running at the deadline.
    - A run that was never stopped is reaped when it exits. Descendants
      it left running are not signalled: the group ID is no longer
      known to be ours. This is a recorded limit in the stage report.
    - A stopped run reports `Stopped`, whatever signal ended it.
    - All group signals go through one function,
      `fn signal_group(state: &RunState, sig: Signal)`. Under
      `#[cfg(test)]` it appends `(pgid, sig, reaped)` to a log the tests
      read.

- [ ] **Step 4:** Run the tests until they pass, then the global checks.

- [ ] **Step 5: Commit** `11c-1 T2: the runner (process groups, capped output, one wake)`.

### Task 3: `space x`, the output document, recompile, stop, the main loop

**Files:**
- Create: `crates/flash-core/src/editor/compile.rs`, `editor/compile_tests.rs`
- Modify: `editor/commands.rs` (`Request::{Compile, Filter, StopRun}`),
  `editor/prompt.rs` (`PromptKind::Shell(ShellAction)`,
  `PromptKind::StopRun`), `editor/mode.rs` (`ModeId::COMPILATION = 6`,
  mode `compilation`), `editor/mod.rs` (the layer, next to the completion
  layer; `set_working_dir`), `editor/builtin.rs` (commands),
  `editor/default-config.toml`, `apps/flash/src/main.rs` (`Msg::Run`,
  `Workers.runner`, routing, the per-frame take, `set_working_dir` from
  `env::current_dir()`), `crates/flash-term/src/render.rs` (status name
  `document.name()` before `[scratch]`), `docs/reference/helix-25.07.1/classify.py`
  and `parity.tsv` (`space x` moves from `FLASH_LATER` to `FLASH_ONLY`,
  target `compile`, gate `11c-1`), `editor/parity_tests.rs` (`GATE` gains
  `"11c-1"`), `docs/DECISIONS.md` (093)

**Interfaces:**
- Consumes: Task 1's types and document API.
- Produces:
  ```rust
  pub enum ShellAction { Compile, Pipe, PipeTo, Insert, Append, Keep }
  impl Editor {
      pub fn set_working_dir(&mut self, dir: Option<PathBuf>);
      pub fn run_output(&mut self, update: RunUpdate) -> Effects;   // stale ids ignored
      pub fn compilation_doc(&self) -> Option<DocumentId>;
      pub fn compile_running(&self) -> Option<RunId>;
  }
  // editor/compile.rs (crate-private state on Editor)
  pub(crate) struct Compilation { id: RunId, doc: DocumentId, command: String,
      dir: PathBuf, running: bool, pending_line: String,
      errors: Vec<OutputError>, current: Option<usize> }
  pub(crate) struct OutputError { line: usize /* output line */, path: PathBuf,
      line_no: u32, col: Option<u32>, marker: MarkerId }   // filled in Task 4
  ```
- Fixed text:
  - Prompt label: `compile: `, prefilled with the last command.
  - First line: `$ {command}  # in {dir}`, with the home directory shown
    as `~`.
  - Finish lines, written after a newline if the output did not end with
    one:
    - `finished in {t}`
    - `exited with status {n} in {t}`
    - `stopped in {t}`
    - `killed by signal {n} in {t}`
    - `could not start sh: {error}`
  - When output was dropped, a line before the finish line: `output cut
    at 16 MiB: {dropped} bytes not shown`.
  - The status line shows `{command}: ` followed by the finish text.
  - Messages:
    - the question `a command is running; stop it? (y/n) `
    - `no command is running`
    - `no command to run again`
    - `*compilation* is read-only`

- [ ] **Step 1: Write the failing tests** in `compile_tests.rs`. The tests
  drive the editor and answer its requests by hand: no processes, and
  `RunUpdate`s are built in the test.
  - `space_x_prompts_and_requests_a_compile`: `space x`, type `make`,
    `ret` → one `Request::Compile{command:"make", dir:<doc's dir>}`. The
    output pane opens below, focus stays, `*compilation*`'s first line is
    `$ make  # in <dir>`, and `covers(&ed, &[("normal","space x")])`.
  - `a_scratch_document_runs_in_the_working_dir`.
  - `the_prompt_is_prefilled_with_the_last_command`.
  - `output_appends_and_the_finish_line_ends_it`: each `RunExit` variant
    gives its finish line and status text. `dropped > 0` gives the cut
    note.
  - `running_again_replaces_the_output`: after a second run, only the
    second run's text remains, and the history root count is 1.
  - `the_stop_first_question_both_ways`: with a run going, `space x` +
    `ret` asks. `n` keeps the old run (no request, no change). `y` gives
    `StopRun(old)` then `Compile(new)`; a late update for the old id
    changes nothing.
  - `recompile_reruns_without_a_prompt`: `R` in the output pane and
    `:recompile` give `Compile` with the same command and dir. With no
    previous run: `no command to run again`.
  - `c_c_in_the_output_pane_stops_and_elsewhere_toggles_comments`.
  - `the_output_document_is_read_only`: `i x esc` in the output pane → text
    unchanged, `*compilation* is read-only`.
  - `closing_the_output_pane_keeps_the_run`: `space w q` on the output
    pane; updates still append; `space x` + `ret` (after the question)
    shows it again; `quit` does not ask.
  - `shell_commands_are_refused_in_a_macro`.

- [ ] **Step 2:** Run `cargo test -p flash-core --offline compile_tests`.
  They fail.

- [ ] **Step 3: Implement.**
  - The core keeps the compilation's document alive when its last view
    closes (`close_view_now` skips `close_document` for it).
  - `[keys.compilation]` resolves first when the focused view shows the
    compilation document and is in normal mode, with the same
    fallthrough as the completion layer. Bindings: `ret` →
    `compile-goto-error` (Task 4 fills it; here it reports `no error on
    this line`), `R` → `recompile`, `"C-c"` → `compile-stop`.
  - Main loop: `Request::{Compile, Filter, StopRun}` go to the runner.
    `Msg::Run` (the wake) takes `runner.take(RUN_TAKE_MAX)` and passes it
    to `run_output`, then passes every `take_filters()` result to
    `filter_done` (Task 5; here a stub that ignores it). If `has_more()`
    is true after the frame, the next `source.wait` gets `Some(now)`, so
    the next frame takes again without a new wake. The replay drops these
    requests as it drops others (`main.rs` `replay`).

- [ ] **Step 4:** Run the tests until they pass. Then run
  `python3 -I docs/reference/helix-25.07.1/classify.py` and check that the
  manifest is regenerated with no diff beyond the `space x` row. Then the
  global checks.

- [ ] **Step 5: Commit** `11c-1 T3: space x, the output pane, recompile and stop (DECISIONS 093)`.

### Task 4: Error lines, `ret`, next and previous error

**Files:**
- Modify: `editor/compile.rs`, `editor/compile_tests.rs`,
  `editor/commands.rs` (`OpenTarget` gains `at: Option<LineCol>`, below),
  `editor/mod.rs` (`opened_at` places the cursor), `theme.rs`
  (`ui.compile.error`, `ui.compile.current` in the scope list and
  `UiStyles`), `default-config.toml` (`] q`, `[ q` in normal and select;
  theme `"ui.compile.error" = "underline"`,
  `"ui.compile.current" = { modifiers = ["bold", "underline"] }`, so it does not look like a selection), `classify.py` / `parity.tsv` (four
  `FLASH_ONLY` rows, gate `11c-1`), `docs/DECISIONS.md` (094)

**Interfaces:**
- Consumes: `parse_error_line`, `Compilation`, `OutputError`.
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct LineCol { pub line: u32, pub col: Option<u32> }  // 1-based; col counts chars
  pub struct OpenTarget { pub origin: Option<ViewId>, pub place: Place, pub at: Option<LineCol> }
  // with `at: Some(_)`, a missing file reports "{path}: no such file" and opens nothing
  ```

- [ ] **Step 1: Write the failing tests** (in `compile_tests.rs`):
  - `each_format_is_found_and_styled`: output with a gcc line, a grep
    line, a rustc `-->` line, a Python line and two plain lines. The
    error lines carry a marker with `ui.compile.error`; the plain lines
    carry none.
  - `an_error_line_split_across_takes_is_found_once`.
  - `next_and_previous_error_across_files`: from a source pane, `] q`
    three times through errors in `a.c` and `b.c`. Each gives
    `Request::Open{path:<dir>/a.c, target:{origin:<source view>,
    at:Some(LineCol{3,Some(5)})}}`, or no request if `a.c` is already
    open in a document, where the source view switches to it. The output
    pane's cursor goes to that line, which carries `ui.compile.current`.
    Past the last error: `no more errors`, nothing moves. `[ q` before
    the first: `no earlier errors`. With no compilation: `no compilation
    output`. Ends with `covers` for the four rows.
  - `next_error_from_the_output_pane_opens_in_the_source_pane`: never in
    the output pane. If the output pane is the only pane, the file opens
    in a split above it.
  - `ret_on_an_error_line_opens_it`, and on a plain line reports `no
    error on this line`.
  - `error_places_are_resolved_and_clamped`: relative paths join the run
    dir, absolute paths stay as they are, line 999 lands on the last
    line, col 999 at the line's end, and a missing file gives `…: no
    such file` with no document opened.

- [ ] **Step 2:** Run the tests; they fail.

- [ ] **Step 3: Implement.**
  - `run_output` appends text and then parses each completed line once:
    `pending_line` carries a partial line, and a line is scanned only up
    to `ERROR_SCAN_MAX`. The first line and the finish lines are never
    parsed.
  - The source pane is the most recently focused view that is not
    showing `*compilation*`; track it in `focus_to`.

- [ ] **Step 4:** Run the tests until they pass, then the global checks.

- [ ] **Step 5: Commit** `11c-1 T4: error lines, ret, next and previous error (DECISIONS 094)`.

### Task 5: Selection filters

**Files:**
- Create: `crates/flash-core/src/editor/filter.rs`, `editor/filter_tests.rs`
- Modify: `editor/builtin.rs` (`shell-pipe`, `shell-pipe-to`,
  `shell-insert-output`, `shell-append-output`, `shell-keep-pipe`,
  `filter-stop`), `default-config.toml` (`|`, `A-|`, `!`, `A-!`, `$` in
  normal and select; normal `esc` → `filter-stop`, which runs
  `normal-mode` when no filter is running on the focused document; insert
  and select `esc` stay `normal-mode`), `classify.py` / `parity.tsv` (the ten rows become P,
  gate `11c-1`, note "stdout only; a non-zero exit fails (DECISIONS
  092)"; the `normal esc` row becomes P, target `filter-stop`, note
  "stops a running filter first, else `normal-mode` (DECISIONS 092)"), `docs/DECISIONS.md` (095)

**Interfaces:**
- Consumes: `FilterJob`, `FilterDone`, `ShellAction`, the Task 3 routing.
- Produces: `impl Editor { pub fn filter_done(&mut self, done: FilterDone) -> Effects }`;
  crate-private `struct FilterCapture { id: RunId, action: ShellAction,
  doc: DocumentId, view: ViewId, revision: Revision, ranges: Vec<Range>,
  primary: usize, first_input_ends_in_newline: bool }`, at most one per
  document.
- Messages:
  - `{command}: running` while it runs.
  - `{command}: the document changed; nothing applied`
  - `{command}: exited with status {n}: {stderr_line}` (or `killed by
    signal {n}`)
  - `{command}: output is not UTF-8`
  - `{command}: output over 16 MiB; nothing applied`
  - `{command}: stopped; nothing applied`
  - `{command}: could not start sh: {e}`
  - `no selections remaining`

- [ ] **Step 1: Write the failing tests** in `filter_tests.rs`. Results are
  built by hand. For each action, the prompt label, the job's input, and
  a `covers` row:
  - `pipe_replaces_each_selection_in_one_undo_step`: two ranges. One `u`
    restores both. The new ranges cover the outputs with direction kept.
    The trailing-newline rule applies to each.
  - `insert_and_append_use_one_output`: `!` before each range and `A-!`
    after.
  - `pipe_to_changes_nothing`.
  - `keep_pipe_keeps_successes`, covering the primary-index rule and
    `no selections remaining`.
  - `a_stale_revision_applies_nothing`: an edit after the start →
    nothing, with the message.
  - `a_filter_on_a_closed_document_applies_nothing`.
  - `the_view_closed_still_applies_to_the_document`: the edit lands, and
    no selection update is attempted.
  - `one_failing_selection_applies_nothing`, with the stderr line shown.
  - `stop_applies_nothing`: `esc` and `:filter-stop` each give
    `StopRun(id)` and `{command}: stopped; nothing applied`; the later
    `Stopped` result changes nothing.
  - `a_stopped_filter_ignores_a_success_already_queued` (fix 2): start
    `|`, then press `esc`. Then deliver a hand-built `FilterDone{id,
    Ok(Texts(..))}`, as if the worker had queued its success before the
    stop arrived. Expected: text, revision and selections unchanged, and
    no second message.
  - `esc_without_a_filter_does_what_it_did`: the same result as
    `normal-mode` (no request, selection unchanged), and `esc` in insert
    and select mode still returns to normal mode without stopping a
    filter that is running.
  - `a_truncated_result_applies_nothing`.
  - `a_second_filter_on_the_same_document_stops_the_first`: `StopRun(old)`
    then `Filter(new)`; the old result is ignored.
  - `a_filter_on_the_output_document_is_refused` (read-only).
  - `filters_are_refused_in_a_macro`.

- [ ] **Step 2:** Run the tests; they fail.

- [ ] **Step 3: Implement** with the pinned Helix facts.
  - The stale check compares the document id (still open) and
    `revision()`. It never maps or retargets the edit.
  - A spawn error and a stop leave the selections as they were.
  - Accepting a stop (`esc`, `:filter-stop`, or a second filter on the
    same document) removes the document's `FilterCapture` at that
    moment. `filter_done` applies a result only if a capture with its
    `id` exists, so a result queued before the stop is discarded.

- [ ] **Step 4:** Run the tests until they pass. Run `classify.py` and
  check the diff. Then the global checks.

- [ ] **Step 5: Commit** `11c-1 T5: selection filters with the stale-edit rule (DECISIONS 095)`.

### Task 6: Real-pty tests, latency, the 11c-1 gate

**Files:**
- Modify: `apps/flash/tests/pty.rs`
- Create: `docs/stages/stage-11c-1.md`,
  `bench/results/stage-11c-1-interactive.jsonl`
- Modify: `docs/STATUS.md`, `docs/DECISIONS.md` (096: the gate's
  numbers)

- [ ] **Step 1: Write the pty tests**, each through `Session` as the
  existing tests are:
  - `space_x_shows_output_and_the_finish_line`: `printf 'x.txt:2:1: bad\n';
    exit 2` → the pane shows the line and `exited with status 2 in`.
    Then `] q` opens `x.txt` (a fixture) on line 2.
  - `a_hung_command_keeps_typing_responsive`: `sleep 600`, then 26 keys
    in the source pane, each drawn within 2 s, as in
    `a_server_flooding_diagnostics_does_not_hold_up_typing`. Then `:q!`
    exits promptly; the `sleep` (its pid printed first) is gone and the
    terminal is restored.
  - `a_flooding_command_keeps_typing_responsive`: `yes 'a.c:1:1: flood'`.
    Same bounds. Afterwards the pane shows the cut note once the run is
    stopped (`C-c` in the pane).
  - `a_pipe_filter_replaces_the_selection`: `%`, `|`, `sort`, `ret` →
    sorted text on screen. `u` restores it.

- [ ] **Step 2: Latency.** `interactive_latency` gains
  `FLASH_PTY_RUN=flood|hang`. Before the 500 keys it runs, with `space x`, `while :; do echo
  'a.rs:1:1: flood'; done` (or `sleep 600`); focus stays in the source pane (decision 6). Next to the log's p99, it reports the write-to-output p99 from
  `key_delays` (both numbers, PLAN). Run in release on the 1 MB fixture
  as Rust, three runs each of none, flood and hang. Record the runs in
  `bench/results/stage-11c-1-interactive.jsonl`.
  Expected: the log's key p99 is under 2 ms in every run.

- [ ] **Step 3: Gate.**
  - Run `python3 -I docs/reference/helix-25.07.1/keytable.py . 11c-1`:
    0 unclaimed rows.
  - `editor::parity_tests` holds all three gates.
  - Run `PROPTEST_CASES=4096 cargo test --workspace --offline --release
    --no-fail-fast` and the global checks.
  - Write `docs/stages/stage-11c-1.md` in the 11b-2 report's layout: what
    was built, the acceptance list item by item with its tests, the
    latency table, and deviations and limits (decisions 3 and 8, the
    Emacs defaults, and descendants of a run that finished normally). Update STATUS, and add DECISIONS 096.

- [ ] **Step 4: Commit** `11c-1 T6: pty tests, latency, gate (DECISIONS 096)`.
  Then stop for the owner's approval, and for an independent review if
  they ask for one.

## Acceptance map (PLAN "Accept when (11c, runner)")

| Requirement | Tests |
|---|---|
| output, exit status, stop, cap | T2 runner tests; T3 `output_appends…`, `the_stop_first_question…`; T6 pty |
| `ret` on an error line | T4 `ret_on_an_error_line_opens_it` |
| next/previous error across files, past the last, formats, relative path | T1 `parses_each_format`; T4 |
| recompile without a prompt; stop-first both ways; finish line per end | T3 |
| filter rules: stale, closed, one undo step, one failing, stop, truncation, second filter | T5 |
| hang or flood while typing stays responsive | T6 pty; T2 `one_wake_while_output_waits` |
| queued messages within bound | T2 `one_wake_while_output_waits` |
| p99 < 2 ms from the app's log; write-to-output p99 reported | T6 Step 2 |
