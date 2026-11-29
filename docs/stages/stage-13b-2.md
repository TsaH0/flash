# Stage 13b-2 — Jobs and CP

Status: **done** (2026-11-29). Built on the owner's instruction to carry
on without stopping at each gate; this report is for review afterwards.
Branch `stage-13b`, local commits, nothing pushed. How it was built:
DECISIONS 157.

## Commits

| Task | Commit | What |
|---|---|---|
| T4 | `4b9dd05` | `ed:spawn` jobs: long-lived programs with output callbacks |
| T5 | `bdc34c3` | CP on `space t`; `run:<dir>/` grants; run times |

## What was built

- **Jobs** (T4): `ed:spawn{cmd, cwd?, on_stdout?, on_stderr?, on_exit?}`
  returns a `Job` at once, with `write`, `close_stdin`, `kill` and
  `running`. Grants are checked as for `ed:run`.
  - **Output** comes back in chunks cut on UTF-8 boundaries. The exit
    comes after both streams end.
  - **Callbacks** run in the frame's plugin budget, each under the hook
    budget.
  - **Stdin** is written on the job's own thread.
  - **Limits:** a job past 64 MiB of output is killed; at most 8 jobs per
    plugin; an unload kills them.
  - **A replay** starts none, and says so through `on_exit`.
- **CP** (T5, `space t`):
  - problems in `./problems/<name>/`;
  - compile (C++) or run directly (Python);
  - each test under 2 s;
  - verdicts AC, WA (with the first difference), TLE, RE and CE, in a
    bottom dock;
  - `cp-new`, `cp-add-test` and `cp-close`.
- **`run:<dir>/`** grants every program under a directory, so compiled
  solutions can be run. `ed:run`'s result now includes `ms`.

## Where it differs from the plan or the spec

- **CP ships without default grants.** The plan had given it some, but
  the owner's design gives defaults to the explorer and git only. Its
  manifest, the reference and the README name the `allow` line to add.
  Without it, CP says what is refused.
- **CP's key is `space t`**: `space c` toggles comments.
- **The test case** that the plan's `cp-add-test` takes "from two
  inputs" is made as two empty files, opened for editing. A one-line
  prompt cannot hold a multi-line test.
- **The jobs cap (8) is separate from the runs cap (8),** not shared as
  the plan said.
- **Not built:** the Competitive Companion receiver (it needs network,
  which is 13d).

## Verification

- `cargo test --workspace --offline --locked`: 1,625 passed, 0 failed,
  5 ignored. clippy (`-D warnings`) and fmt: clean.
- New tests:
  - **jobs:** `a_job_reads_its_stdin_and_sends_its_output_then_exits`,
    `a_job_is_killed_by_kill_and_by_unload_and_capped`,
    `without_a_job_runner_spawn_says_why`,
    `chunks_are_cut_on_utf8_boundaries`;
  - **CP:** `cp_judges_a_problem_ac_wa_tle_re`,
    `cp_compiles_cpp_and_reports_a_compile_error`,
    `cp_without_its_grants_says_what_to_allow`;
  - **grants:** `a_run_directory_grant_covers_the_programs_under_it`,
    `a_run_grant_names_a_program_or_a_directory_of_them`.
- A bug found and fixed while testing: ops on a job, made right after
  `ed:spawn`, were dropped if they were applied before the spawn
  request was served. They are now kept until the job starts.

## Deferred minors

- A per-test time limit option. It is fixed at 2 s.
- C++ compile flags as an option.
- A job's output flood is bounded only by its 64 MiB cap and the main
  loop's draining. There is no backpressure.
