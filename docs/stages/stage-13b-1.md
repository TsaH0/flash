# Stage 13b-1 — Processes, libraries and git

Status: **done** (2026-11-29). Built on the owner's instruction to carry
on through the stages without stopping at each gate; this report is for
review afterwards. Branch `stage-13b` (from `stage-13a-2`), local
commits, nothing pushed.

- Plan: `docs/superpowers/plans/2026-11-29-stage-13b-processes-and-git.md`
  (`c27e9b6`), Tasks 1–3. How it was built: DECISIONS 156.

## Commits

| Task | Commit | What |
|---|---|---|
| plan | `c27e9b6` | The 13b plan, in two halves |
| T1 | `51d590a` | `ed:run{cmd}` through `run:` grants, in process groups |
| T2 | `34ed67b` | `json` and `hash.sha256` |
| T3 | `bbcf4d4` | Git on `space g` |

## What was built

- **Programs** (T1): `ed:run{cmd, cwd?, stdin?, timeout_ms?, max_output?}`
  in a task.
  - No shell.
  - The program is granted by name (found on `PATH` once) or by
    absolute path.
  - Its working directory must be under an `fs.read` grant.
  - Each run gets a thread and a process group of its own.
  - Caps:
    - output capped per stream (`truncated`);
    - the timeout kills the whole group, children included (`timed_out`);
    - at most 8 runs per plugin and 32 in all, counted from submit.
  - An unload kills the plugin's runs.
  - A replay runs them inline.

  `ed:run(name)` with a string still runs an editor command.
- **Libraries** (T2):
  - `json.encode` and `json.decode` (arrays vs objects, `json.null`,
    depth and size caps);
  - `hash.sha256`, written out and checked against the FIPS vectors.
- **Git** (T3): about 550 lines of Luau.
  - The status in sections beside the selected file's diff.
  - Stage and unstage a file or a section; discard after asking.
  - A commit message written in a dock, committed through stdin.
  - Branches: check out (asking if there are changes) and create.
  - The log, with each commit's stat and patch.

## Where it differs from the plan or the spec

- `ed:run` is overloaded rather than renamed. A table runs a program and
  waits; a string runs a command at once. The task handle yields only
  for the table form.
- Program output is lossy UTF-8. A program that prints non-UTF-8 bytes
  gets U+FFFD, and git's `-z` paths are read lossily. Exact paths, as
  in 13a's files, are deferred.
- Git commands run where Flash started and use top-level pathspecs
  (`:/path`). A repository whose root lies above that directory works,
  but its files open only under the `open:.` grant.
- **The commit flow closes the status float while the message dock is
  open.** A float covers the whole text area, the docks included; it
  reopens after the commit.
- Diffs are plain text: Flash has no diff grammar (deferred).

## Verification

- `cargo test --workspace --offline --locked`: 1,616 passed, 0 failed,
  5 ignored.
- clippy (`-D warnings`) and fmt: clean.
- New tests:
  - `procs_tests` (grants, `cwd`, stdin, the output cap, the timeout
    killing a grandchild, unload killing, the caps);
  - `json_round_trips_and_refuses_what_has_no_json`;
  - `sha256_meets_the_fips_vectors`;
  - `a_task_runs_a_granted_program_and_a_command_still_runs`;
  - three git tests on a temporary repository through the app;
  - pty `space_g_shows_the_status_and_stages`.
- Not measured: git's first frame. In the tests it takes under 20 ms on
  a small repository, because `git status` dominates.

## Deferred minors

- Diff highlighting (a diff grammar, or markers by line).
- Exact (non-UTF-8) program output and paths.
- `git push` and `pull`, stash, blame and hunks: 13c brings signs and
  hunks.
