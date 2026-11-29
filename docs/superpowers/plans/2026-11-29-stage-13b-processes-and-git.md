# Stage 13b — Processes, libraries, git and CP: Implementation Plan

> Executed inline (superpowers:executing-plans). The owner asked on
> 2026-11-29 for the work to continue through 13b and the stages after it
> without stopping at each gate: each half still ends in a stage report
> and a DECISIONS entry, for review afterwards.

**Goal:** plugins run granted programs (one-shot and long-lived), read and
write JSON, and hash. On that, ship a git plugin on `space g` (status,
stage and unstage, diffs, branches, the log, commits). Then ship a CP
plugin (problems, tests, compile and run against the samples, verdicts
in a dock).

**Spec:** `docs/superpowers/specs/2026-11-29-plugin-platform-design.md`
§14, "Git (13b)", "CP (13b)", and §2 (`run:<program>`).

**Gates (as 13a):**
- **13b-1, processes and git:** Tasks 1–3, branch `stage-13b`.
- **13b-2, jobs and CP:** Tasks 4–5, same branch.

DECISIONS continue at **156**.

## Global constraints (as 13a, plus)

- No shell. `cmd` is a program and its arguments.
- The program must be granted:
  - `run:git` grants the program named `git`, found on `PATH` (looked up
    once, at the first run);
  - `run:/abs/path` grants that exact file.
- `cwd` must lie under one of the plugin's `fs.read` grants. It defaults
  to the directory Flash started in (also checked).
- Every run is its own process group, killed whole at its timeout or
  when the plugin unloads.
- Caps:
  - output: 16 MiB per run, stdout and stderr each (default), at most
    64 MiB;
  - timeout: 30 s by default, at most 10 min;
  - stdin: at most 16 MiB;
  - at most 8 live jobs per plugin, the one-shot runs of its tasks
    included *(call)*;
  - at most 32 runs at once in the whole editor.
- New dependency: `serde_json` for `flash-plugin`. It is already
  `flash-core`'s, so no new crate is added. SHA-256 is written out
  (about 80 lines, checked against FIPS 180-2 vectors), not taken from a
  crate.

## Part 13b-1

### Task 1: `ed:run` through `run:` grants, on process threads

- Core:
  - `PluginIoOp::Run(RunJob { cmd: Vec<String>, cwd: Option<PathBuf>,
    stdin: Option<String>, timeout_ms, max_output })`;
  - `IoAnswer::Run(RunResult { code: Option<i32>, signal: Option<i32>,
    stdout, stderr, timed_out, truncated })`, both strings lossy;
  - a check of `run:` against the program (`Capability::Run`).
- App (`apps/flash/src/procs.rs`):
  - check the grant and the `cwd`;
  - start the process in a new process group, with stdin written on a
    thread and stdout and stderr read under their caps;
  - wait with the timeout, then kill the group;
  - deliver through `Msg::Procs`, as files are.
  - A replay runs them at once, inline.
- Luau: `ed:run{cmd = {...}, cwd?, stdin?, timeout_ms?, max_output?}` in
  a task. It returns `{code, stdout, stderr, timed_out, truncated}`, or
  `nil` and why (not granted, not found, a bad `cwd`).
- Tests:
  - granted and refused programs (a bare name and an absolute one);
  - a `cwd` outside the `fs.read` grants;
  - stdin piped through;
  - the output cap (`truncated`);
  - the timeout killing the group, a grandchild included;
  - unload while a run is out (the answer is dropped);
  - a replay running the same command inline.

### Task 2: `json` and `hash`

- `json.encode(value)` and `json.decode(text)`:
  - tables with only 1..n keys are arrays, others are objects with
    string keys;
  - `json.null` stands for null;
  - depth at most 128, 16 MiB at most, NaN and infinities refused.
- `hash.sha256(text)` returns lowercase hex.
- Neither needs a grant, and neither does I/O.
- Tests:
  - round trips, nesting, unicode escapes;
  - refusals (cycles, depth, a function value);
  - the FIPS vectors (`""`, `"abc"`, the 448-bit message, a million
    `a`s).

### Task 3: git on `space g`

`plugins/git/` (manifest, `init.luau`, `model.luau`, `view.luau`), with
default grants `run:git`, `fs.read:.` and `open:.`.

- **The panel:** a float of two panes:
  - the left one lists the status in sections (Staged, Unstaged,
    Untracked) from `git status --porcelain=v1 -z`, with the branch and
    its ahead/behind in the header;
  - the right one shows the selected file's diff (`git diff` for
    unstaged, `git diff --cached` for staged), read-only.
- **Keys:**
  - `s` stages the file and `u` unstages it;
  - `X` discards a file's unstaged changes, asking first;
  - `c` opens a commit message buffer (a scratch buffer, writable).
    `C-c C-c` in it commits through `git commit -F -` with the message on
    stdin; `C-c C-k` abandons it;
  - `b` switches to the branch list, which checks out with `ret` and
    creates with `n`;
  - `l` switches to the log (`git log --oneline -n 200`); its `ret`
    shows the commit's files and diff (`git show --stat --patch`);
  - `R` refreshes;
  - `ret` on a file opens it; `q` and `esc` close.
- **Destructive actions ask first:** discard, checkout with changes.
- Tests: a temporary repository driven through the app's `Plugins`:
  - status sections;
  - stage and unstage;
  - a diff shown;
  - a commit made with a message;
  - a branch created and checked out;
  - the log;
  - a revoked `run:git`.

  Plus a pty test: `space g` in a repository shows the frame and a
  staged file.

**Then:** the 13b-1 report, `docs/stages/stage-13b-1.md`, and
DECISIONS 156.

## Part 13b-2

### Task 4: `ed:spawn` jobs

- `ed:spawn{cmd, cwd?, on_stdout?, on_stderr?, on_exit?}` returns a `Job`
  with `write(text)`, `close_stdin()` and `kill()`.
- Output arrives as chunks, in order. Each callback is an entry with the
  hook budget.
- At most 8 live jobs per plugin; unload kills them.
- Jobs have no task and are never part of a replay: a replay refuses
  `spawn` with a message.

### Task 5: CP (a free leader key, chosen in 13b-2: `space c` toggles comments)

`plugins/cp/`, with default grants `run:g++`, `run:python3`, `fs.read:.`,
`fs.write:.` and `open:.`.

- **The layout:** problems in `./problems/<name>/`, holding `main.cpp`
  (or `main.py`) and `tests/<n>.in` / `<n>.out`.
- **Commands:**
  - `cp-new` asks for a name, makes the layout and opens `main.cpp` from
    a template;
  - `cp-test` compiles the focused problem, runs every
    test under a time limit and shows the verdicts (AC, WA, TLE, RE,
    CE) in a bottom dock, each WA with a diff of the expected and actual
    output;
  - `cp-add-test` adds a test from two inputs.
- The Competitive Companion receiver (network) stays in 13d.
- Tests: a temporary problem directory with a Python solution (so the
  test does not need a C++ compiler): AC, WA, TLE, RE.

**Then:** the 13b-2 report and DECISIONS 157.
