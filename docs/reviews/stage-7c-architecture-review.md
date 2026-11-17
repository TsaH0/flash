# Review through Stage 7c: architecture, correctness, and simplification

Date: 2026-11-17  
Reviewed baseline: `main` at `006ee99d55ab7ff43e13137419cf538a8aa2adeb`, **including the existing uncommitted Stage 7c implementation, review fixes, tests, measurements, and reports**. Reviewing only committed `main` would miss substantial work. Line references below refer to this working tree.

This is a review, not a fix. No implementation changes, commits, or pushes were made. Existing user changes were left intact.

## 1. Verdict

**Keep the architecture; do not approve the implementation unconditionally yet.**

The three-crate split, single mutable editor owner, validated transaction boundary, revision-tagged worker results, and composed-grid/diff separation are good foundations for Stages 8–11. I found no evidence requiring a new rope, an async runtime, additional crates, or a replacement editing algebra.

There are, however, two issues I would fix before approving Stage 7c or building decorations on it:

1. An overwrite confirmation can authorize the **wrong save destination**, bypassing the original file's conflict check.
2. Shared-document edits do not refresh sibling splits. This produces blank/stale panes and a large long-line rendering regression.

The existing tests are valuable, but their success is not sufficient evidence for these cross-component cases: all 413 existing tests passed, while seven additional desired-behavior checks failed.

### Priority summary

P1 = fix before stage approval; P2 = important follow-up; P3 = lower-priority usability/build-contract cleanup. “Static” means the implementation supports the finding, not that a failure was reproduced on hardware.

| ID | Priority | Finding | Evidence |
|---|---|---|---|
| R1 | P1 | Save-as overwrite confirmation loses the requested path | Public-API failures **and real-PTY reproduction** |
| R2 | P1 | Sibling splits retain stale scroll/layout/cursor state after edits | Public-API failure and focused release benchmark |
| R3 | P2 | Differential rendering can corrupt unchanged neighbors after a disputed-width cluster | Emitter reproduction with a per-character terminal model |
| R4 | P2 | Frontend new-document paths ignore `default-line-ending` | Two public-API failures **and real-PTY reproduction** |
| R5 | P2 | Polled input can starve signals and worker completions | Real-PTY source probe and control-flow inspection |
| R6 | P2 | Full timing history grows without bound even with logging disabled | Runtime size/retention probe and main-loop inspection |
| R7 | P3 | Enter accepts an earlier valid search prefix after the prompt becomes invalid | Public-API failure |
| R8 | P3 | Declared MSRV does not describe supported test/bench toolchains | Live dependency metadata; no Rust 1.85 compilation |
| R9 | P2 | In-place backup durability is weaker than its reporting suggests | Static save-ordering review; no power-loss experiment |

## 2. Findings

### R1 — Preserve the save destination through overwrite confirmation

**Locations:** `crates/flash-core/src/editor/commands.rs:162–168,558–567`; `crates/flash-core/src/editor/prompt.rs:23–24`.

On a save conflict, `saved_node` constructs `PromptKind::Overwrite(doc)` and includes the attempted `path` only in the label. On confirmation, `answer` reconstructs a path from `Document::path()`, not from the failed request.

Consequences:

- Open `original.txt`, edit it, run `:w destination.txt` where the destination exists, and answer yes. The next request is a **forced save to `original.txt`**. The destination is untouched.
- For a scratch document, the same confirmation queues no save because the document has no path.
- If the original file changed externally, the mistaken forced save can overwrite it without an applicable confirmation.

**Observed in an actual PTY using temporary files:**

```text
Confirmed overwrite destination; original file: b'NEWoriginal\n'
Destination file: b'keep destination\n'
```

The separate public-API checks also reproduced both the wrong-path case and the scratch-document no-op.

**Recommended change:** carry the exact attempted destination in the pending confirmation, e.g. `Overwrite { doc, path }`. Preserve the intent through asynchronous completion instead of re-deriving it from mutable document state. Since a path is not `Copy`, it is reasonable for `PromptKind` to become `Clone` rather than inventing an indirect lookup to retain `Copy`.

**Required regression tests:** original-to-existing-other-path; scratch-to-existing-path; ordinary same-path conflict; asynchronous conflict followed by confirmation; cancellation. Assert the resulting request's path **and** `force`, not merely that a prompt appeared.

### R2 — Refresh every visible view of a changed document

**Locations:** `crates/flash-core/src/editor/mod.rs:597–640,825–879,1173–1177`; `crates/flash-term/src/render.rs:288–292,335–343`.

`Document::commit_step` correctly maps every view's selection, but the editor normally scrolls/synchronizes only the focused view. The other on-screen views retain their previous top line, layout revision, and cached cursor location.

**Correctness reproduction:** create a 100-line document, move to its end, split it, then select all and change the text to `visible` in the focused pane. The sibling retains `top = 98` while the document now has one line. The renderer's first `line_range` fails and that pane is blank. Selecting the pane repairs it, but normal redraw does not.

**Performance consequence:** when a sibling's layout revision is stale, `draw_view` falls back to `Layout::locate_from_start`; `start_before` also cannot use current marks. Typing near the end of a long shared line repeatedly walks that line in the sibling, despite the focused view's cache remaining efficient.

Focused release probe: 80×24, one 100,000-byte ASCII line, cursor at its end, 31 character insertions, timing only `Renderer::frame` after each event:

| Views | Median render | Largest of 31 samples |
|---|---:|---:|
| One view | 53 µs | 93 µs |
| Two side-by-side views of that document | 8,372 µs | 10,135 µs |

This approximately 158× median difference is a small local diagnostic, **not** a statistically controlled replacement for the project's benchmark suite. It nevertheless identifies a concrete uncached path, not just the already-documented grid-composition overhead.

**Recommended change:** centralize post-document-change maintenance. Mark all views of the changed document dirty; before composing a frame, synchronize visible ones and reconcile their scroll/cursor state. Hidden views can remain lazy. Cover edits, undo, redo, history jumps, and direct transaction API calls. Keep this work in the editor/view-preparation layer, not as mutable repair inside the renderer.

**Required regression tests:** delete most of a shared document; edit before another pane's viewport; undo/redo; wrapped and horizontally scrolled panes. Assert viewport validity and cache revisions in every visible view. Add a split long-line benchmark or deterministic walk-work bound.

### R3 — A cursor resync does not repair overwritten neighboring cells

**Locations:** `crates/flash-term/src/emit.rs:216–235,273–319`; `crates/flash-term/src/render.rs:499–531`.

For a disputed-width cluster, the emitter blanks the cells reserved by the grid, prints the original cluster, and marks the pen's position unknown. On a terminal that renders the cluster wider, subsequent cursor placement corrects the cursor, but does not restore neighboring content that the cluster overwrote.

This was less visible with full redraws. A cell-diff frame skips unchanged neighbors, so the damage can persist.

**Reproduction:** start with the grid text `abcd|RIGHT`. Change only cells 2–3 to `👩‍💻`, marked as a two-cell disputed cluster. A terminal model drawing the Unicode scalars independently places `💻` over the unchanged `|R`. A fresh full frame repairs those cells; an incremental frame does not. The reproduction uses the same per-character-width assumption already supported by the repository's renderer tests.

This matters especially at split separators and in the first cells of the neighboring pane. It is conditional on terminal width behavior; it is not a claim that every modern terminal renders this emoji incorrectly.

**Recommended change:** include potential overdraw in dirty-run expansion, or use a conservative replacement for a cluster whose worst-case width would cross the pane/screen boundary. Ensure repair runs really repaint affected neighbors. Moving the cursor alone is insufficient, and repainting after a real bottom-right autowrap may already be too late.

**Required regression test:** incremental and fresh-full results must agree outside the disputed cluster on both cluster-aware and per-character terminal models, including pane and right-screen edges. The current per-character model clips at the screen edge, so add explicit wrap/scroll coverage rather than assuming it models a real terminal completely.

### R4 — New-file creation bypasses the configured line-ending policy

**Locations:** `apps/flash/src/main.rs:174–188,205,238`; `crates/flash-core/src/editor/commands.rs:77–84,196–199`; contrast `crates/flash-core/src/editor/mod.rs:314–322`.

`Editor::open` applies `default-line-ending`, but the actual CLI constructs `Document::new` in `initial_document` and calls `open_document`. The missing-file branch of `Editor::opened` also constructs `Document::new` directly. Those paths default to LF independently of the configured option.

**Observed in a real PTY:** with `[options] default-line-ending = "crlf"`, start Flash on a missing file, type `X`, press Enter, and save. The bytes are `b'X\n'`, not `b'X\r\n'`. A headless check reproduces the scratch path; another reproduces opening a missing file after startup.

**Recommended change:** have one explicit new-document factory that takes the resolved default line ending, and use it for CLI scratch, CLI missing-file, and `:open` missing-file paths. Preserve detected line endings for existing loaded files. Do not silently change a loaded document's policy every time config reloads.

**Required regression tests:** all three creation paths with LF and CRLF, plus an existing LF/CRLF file opened under the opposite default. At least one test must drive the real binary; testing only `Editor::open` misses this bug.

### R5 — Bound input priority so workers and signals make progress

**Locations:** `apps/flash/src/source.rs:123–140`; `apps/flash/src/main.rs:456–511`.

`Polled::try_next` always consumes a crossterm event before checking the shared message channel. If terminal events remain available, it never receives a queued signal or worker completion. The 8 ms batch budget causes rendering between batches but does not change this priority on the next batch.

**Real-PTY source probe:** a control message was queued before reading began, then 1,000 characters were supplied to the terminal. The next 64 calls returned:

```text
input=64 queued-control=0
```

The probe demonstrates priority/starvation potential, not that normal human typing permanently starves the channel. Under a sustained input producer, the same branch can repeat indefinitely. Queued terminating signals, save completions, and newer search results need bounded service too.

**Recommended change:** alternate source preference, or consume at most a bounded number of input events before checking the channel. Keep keys fast without making their priority absolute. Preserve the drain-then-render budget.

**Required regression tests:** continuously readable input with a pending save/search completion and a terminating signal. Assert bounded message progress, not a fragile microsecond timing threshold. Test both input designs until the threaded fallback is retired.

### R6 — Make full telemetry collection opt-in or bounded

**Locations:** `apps/flash/src/main.rs:316,523,537–548`; `apps/flash/src/latency.rs:56–84`.

The interactive loop unconditionally appends a `Timing` for every converted input event. `Stages` retains a `Vec<Timing>` for the entire session, even when `FLASH_LATENCY_LOG` is unset and `status-latency` is false.

The runtime probe confirmed `size_of::<Timing>() == 64` and retention of all 1,000,000 submitted samples. That is at least 64 MB of sample payload at that count, before allocation slack. It is separate from undo history and is also incurred for ordinary non-editing input such as cursor movement. Vector growth can introduce occasional latency spikes; those spikes were not separately measured here.

**Recommended change:** keep the last timing in a fixed-size field for the optional status readout. Enable full samples only for explicit benchmarking/logging, with a stated cap or streaming/bounded-summary policy for long sessions. When instrumentation is off, avoid accumulating historical samples altogether.

**Required regression tests:** disabled instrumentation has bounded storage; status latency still works; enabled summary output retains its documented format; burst/batched events do not double-count frame samples when reporting frame-level statistics.

### R7 — Do not silently accept a different search from the prompt

**Locations:** `crates/flash-core/src/editor/find.rs:189–231`.

If a new incremental pattern fails to compile, the old matcher/pattern remains active. `search_closed(true)` accepts any existing matcher without checking that it corresponds to the current prompt text.

**Reproduction:** search for `a[` in `abc abc`. The error is reported while typing `[`, but Enter closes the prompt and leaves `search_pattern() == "a"`. The accepted search is not the expression shown in the prompt. This is a usability/acceptance-policy problem, not evidence of a regex-engine error; keeping the last valid match during editing can itself be useful.

**Recommended change:** track the draft's validity separately from the last valid matcher. On Enter, keep an invalid draft open with its error, or explicitly cancel it according to a documented policy. Preserve the useful last-valid preview without treating it as acceptance of the invalid draft.

**Required regression tests:** valid → invalid → Enter; valid → invalid → corrected → Enter; invalid → Esc restoring the prior search; invalid patterns while a background result is pending.

### R8 — Clarify and test the MSRV contract

**Locations:** `Cargo.toml:10,28–29`.

The workspace declares Rust 1.85. Live offline Cargo metadata for the current lockfile reports:

```text
criterion 0.8.2: rust-version 1.86
proptest 1.12.0: rust-version 1.88
```

These are development dependencies. This finding **does not establish that the application binary cannot build on 1.85**; it establishes that the declared version does not by itself describe the toolchain needed for the current test/bench targets. All commands in this review ran on Rust 1.99.1; Rust 1.85 is not installed and was not tested.

**Recommended change:** either pin compatible development dependencies and validate the promised MSRV, or document separate application and development toolchain minima. Add an MSRV CI job appropriate to that promise. Do not raise the application's minimum just to accommodate a benchmark dependency without deciding that trade-off.

### R9 — Synchronize the backup's directory before destructive in-place writes

**Locations:** `crates/flash-core/src/file/save.rs:367–410`.

The hard-link/ownership fallback creates a backup, copies the original into it, and `sync_all`s the backup file. It then truncates the original. There is no parent-directory sync between backup creation and truncation, yet the result unconditionally reports `dir_synced: true`.

**Static durability risk:** flushing file contents is not the same as persisting the directory entry that makes the backup discoverable. On filesystems where that entry is not durable yet, a crash during the in-place write can leave a damaged target without a durable backup name. The unconditional `dir_synced` value also reports work the function did not perform.

No power loss, filesystem fault injection, or crash-durability experiment was performed. The evidence here is the ordering and reporting in the code, not an observed lost file. Ordinary returned-error tests do not prove crash recovery.

**Recommended change:** flush the backup file and its parent directory before truncating the original. If the required backup durability cannot be established, do not begin the destructive step, or explicitly weaken/document that guarantee. After success/removing the backup, report directory-sync status truthfully. Consider syncing the final permissions update before atomic rename as part of the same durability audit.

**Required regression tests:** expose the backup-directory-sync phase to the existing failure hook; assert that failure happens before truncation and leaves the original intact. Use a controlled crash/filesystem harness before making stronger power-loss guarantees.

## 3. Architecture assessment and simplification opportunities

### Keep these decisions

- **One mutable owner, snapshots for workers.** This is simpler than putting editor state behind locks and is appropriate for the latency target. Search's replaceable pending slot is a good bounded-work pattern.
- **`Document` owns edits and revision history.** Validation/preparation precedes mutation; other views' selections are mapped before applying the change; undo and redo reuse the commit path. Keep the byte-coordinate model and the distinction between history nodes and revisions.
- **The three-crate workspace.** No current finding needs a new crate. Terminal protocol bytes stay in `flash-term`; command requests and the application wiring give useful test seams.
- **Composition separate from emission.** The grid allows splits and future decorations to compose without teaching each feature terminal escape sequences. R2 and R3 concern invalidation/overdraw correctness, not a reason to discard that separation.
- **Data-driven keymaps/options and ordinary native editing.** The registry approach is a suitable adapter surface for future scripting. Avoid introducing a VM or generic dynamic text interface on ordinary edit paths.
- **Property tests and reference models.** These are a real strength in the editing algebra and layout. Preserve them while adding cross-component tests; do not substitute snapshot-only tests for invariants.

### A. Centralize state transitions before adding more caches

The most important simplification is not reducing file count. It is removing multiple places that each reconstruct related state differently:

- One new-document policy/factory: R4.
- One typed save intent and confirmation state carrying its destination: R1.
- One document-change/view-preparation path: R2.
- One instrumentation mode controlling last-sample versus full-history collection: R6.

These changes make invariants explicit and should reduce the number of future special-case repairs.

### B. Keep the cell-diff renderer, but optimize composition incrementally

The Stage 7c report already records a 2–3× CPU cost for lower terminal traffic. That trade-off is documented, rather than hidden. I would provisionally keep cell diffs, fix R2 first, and measure again before choosing a new cell representation.

`Grid::reset` currently clears/refills the whole cell array, and the emitter compares cells even when very little changed. For this project's latency-first mission, the next focused experiment should be **reuse/dirty rows with explicit render-input keys**, not a wholesale renderer rewrite:

- Key a row/view's composed result by document revision, selection/viewport, layout options, theme, and search/decorations generation.
- Invalidate when any relevant input changes; compare results against uncached composition in property tests.
- Reuse buffer/storage where measurable, without assuming `Copy` alone solves the cost. Long-grapheme side tables introduce their own complexity and should earn it in benchmarks.
- Retain full/row/cell strategies as diagnostic controls while fixing overdraw. Be explicit that the present `Full` strategy still suppresses an entirely unchanged grid.

R2's stale-cache path must not be mistaken for unavoidable grid overhead. Benchmark split views and long lines, not only the single-view happy path. The current numbers alone do not justify promising that a dirty-row optimization will achieve a particular speedup.

### C. Bound work and make asynchronous intent explicit

`Io::spawn` uses an unbounded job channel; same-document saves accumulate in an unbounded deferred queue (`apps/flash/src/io.rs:76–116`). Completion messages also use the main loop's unbounded channel. Search has a latest-wins slot, but I/O does not share that guarantee.

This is a static architectural concern, not a reproduced OOM. Large/repeated opens plus delayed consumption can retain loaded texts, and repeated save requests can build a backlog.

Before adding more workers in Stages 9–10, establish queue/backpressure policies. Do **not** solve this by silently dropping saves. Coalesce only where semantics are explicit, bound pending opens, and test cancellation/shutdown behavior. A typed pending operation is also clearer than extending the editor-wide `quit_after_save: bool` for more asynchronous workflows.

`requests::execute` still duplicates synchronous save/open execution alongside `Io`; it is useful for tests today. Prefer a shared pure job-execution function or a small synchronous adapter rather than allowing two implementations of conflict/snapshot policy to diverge.

### D. Preserve input alternatives until the default is better covered

Do not remove `FLASH_INPUT=thread` solely because median hand-off latency improved. Add the R5 fairness tests and protocol-level cases: fragmented escape/kitty sequences, bracketed paste, resize-only wakeups, signal storms, disconnect/error paths, and suspend with pending completions. Then decide whether the maintenance cost of two designs still earns its keep.

Keep deadline semantics explicit. The lone ambiguous-prefix timeout waiting for the next key is already documented in `stage-7a.md:273–274`; I am **not** reporting it as a newly discovered defect. If true deadline firing is added later, it needs a timer event and replay semantics, not a clock read hidden in the core.

### E. Improve the review/build handoff

- Add a short root README: build/run/test commands, supported platform/toolchains, modal editing basics, config location, current stage, and links to status/decisions. There is no root README in the reviewed tree.
- Add CI for formatting, clippy, workspace tests, and the chosen MSRV contract. Run larger seeded/small-chunk property workloads separately so every small PR stays practical.
- Remove obsolete descriptions of temporary Stage 6 keys and full-redraw behavior from current module/status introductions. Keep historical stage reports historical rather than silently rewriting what was true then.
- Old stage reports/benchmark metadata contain pre-attribution-rewrite commit IDs. Preserve a portable mapping or refresh reproducibility references; a local `.git` backup is not available to a fresh clone.
- Commit the completed stage in reviewable units when the owner requests it. This review included the dirty tree; `main`'s commit ID alone does not identify the reviewed implementation.

## 4. Verification performed

### Existing project checks: passed

On Rust `1.99.1 (58cf8f9c3 2026-10-13)`:

```sh
cargo fmt --all -- --check
cargo clippy --offline --workspace --all-targets --all-features -- -D warnings
cargo test --offline --workspace --no-fail-fast
PROPTEST_CASES=256 cargo test --offline --release -p flash-core --features small-chunks --lib
```

Results:

- Formatting and all-feature clippy: clean.
- Workspace: **413 passed, 0 failed, 2 ignored**. The ignored cases are PTY measurements, not silently failed correctness checks.
- Release/small-chunks core: **346 passed, 0 failed**, with 256 configured property cases. This review did **not** rerun the report's 4,096-case gate.

### Additional review probes

These were isolated under `/tmp/flash-stage7c-review`, depending on the working-tree crates. No failing tests were inserted into the project's suite.

```sh
CARGO_TARGET_DIR="$PWD/target" cargo test --offline \
  --manifest-path /tmp/flash-stage7c-review/Cargo.toml --lib
CARGO_TARGET_DIR="$PWD/target" cargo run --offline --release \
  --manifest-path /tmp/flash-stage7c-review/Cargo.toml
python3 /tmp/flash-stage7c-review/pty_probes.py
```

- Desired-behavior probes: **7 failed as expected on the current implementation**: wrong save-as target, scratch save-as confirmation, stale sibling viewport, invalid-search acceptance, two new-document line-ending paths, and disputed-cluster differential rendering.
- Control/evidence probes: **2 passed**: unchanged frames emit no bytes, and timing storage retains all samples with a 64-byte `Timing`.
- Real binary PTY probes: confirmed R1's wrong file being written and R4's LF bytes under a CRLF default, using only disposable temporary files.
- Release render probe: the R2 timings above.
- Separate real-PTY source probe: the R5 `64` input messages / `0` queued control messages result.
- Cargo metadata: the R8 development-dependency version requirements.

Local raw logs: `/tmp/flash-review-tests.log`, `/tmp/flash-review-clippy.log`, `/tmp/flash-review-small-chunks.log`, `/tmp/flash-review-repro.log`, `/tmp/flash-review-split-perf.log`. These temporary paths are diagnostic artifacts, not durable repository assets; the finding descriptions above specify the setups needed to recreate them.

### Limits of this review

This was an independent pass over the current architecture and selected critical implementations, not a formal proof or a line-by-line audit of vendored Crop. Attention was concentrated on ownership/validation boundaries, commit/history flow, worker requests/results, save safety, search, split layout, grid emission, input lifecycle, and tests. No subagents were used.

Not performed: a new fuzz campaign, a full hardware-terminal compatibility matrix, crash/power-loss testing, a Rust 1.85 build, a 4,096-case property run, or a fresh full comparison against the Stage 7b benchmark baseline. Known limitations already acknowledged by the stage reports—long-line jumps, synchronous replace, highlight-window truncation, and simulated ownership preservation—remain separate from these new findings.

## 5. Recommended order of work

1. Fix R1 and R2 with focused failing regressions; do not accept Stage 7c first and defer save safety.
2. Fix R3–R6 before widening terminal/worker usage; add the missing cross-component tests.
3. Audit R9's backup durability and correct its reported status; complete R7/R8 as small isolated changes.
4. Re-run workspace checks and the larger property gate, then benchmark the corrected split and renderer paths.
5. Only then decide the next grid-composition optimization and approve the Stage 8 boundary.

**Bottom line:** the project needs targeted invariant and lifecycle fixes, not a new architecture. The strongest improvement is making shared state transitions explicit and testing the paths that cross crate/thread/view boundaries.
