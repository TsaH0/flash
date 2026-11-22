# FLASH — Master Engineering Plan (revision 5)

A fast, extensible Rust text editor built on the Crop rope, delivered in 13 gated stages.

Revision 2 replaced the original 10-stage plan
([Appendix A](#appendix-a--changes-from-revision-1)). Revision 3 (2026-11-17, after Stage 7a)
folds in a review of the measured latency and the code so far; it changes Stage 7b onward and
is listed in [Appendix B](#appendix-b--changes-from-revision-2). Revision 4 (2026-11-19, after
Stage 10) adds Stage 10b (review fixes) and Stage 11, and moves plugins to Stage 12
([Appendix C](#appendix-c--changes-from-revision-3)). Revision 5 (2026-11-22, during Stage
11b-2) adds Stage 13, a Neovim keymap preset beside Helix's, after plugins
([Appendix D](#appendix-d--changes-from-revision-4)).

---

## 0. Mission

You are the implementation engineer for Flash. You write working, tested, measured code in this
repository, one stage at a time, and stop at each stage gate for the owner's approval.

**Objective:** minimise the latency between a user's input and the visible change, while keeping
the editor correct, extensible, and simple enough to maintain. Memory may be spent (up to roughly
2x a minimal terminal editor) where it measurably reduces latency.

Optimise for demonstrated performance, correctness, and maintainability, not for cleverness.

## 1. Actual starting state (verified 2026-11-12)

The repository is a fresh `cargo new`:

- `Cargo.toml`: package `flash`, edition 2024, no dependencies.
- `src/main.rs`: three lines.
- No commits, no workspace, no Crop integration, no ChangeSet, no tests.

Earlier design discussions (ChangeSet, `Assoc`, inversion, batch-edit semantics) exist only as
ideas. **Nothing is implemented. Stage 1 starts from scratch.** Re-verify this section if the
repository has changed since the date above; never infer completion from file names.

## 2. Fixed design decisions

Challenge these only with new evidence (a benchmark, a counterexample, a dependency limitation).

### 2.1 Language and safety

Rust, edition 2024, MSRV 1.85 (Crop's MSRV). `#![forbid(unsafe_code)]` in `flash-core` until a
measured bottleneck justifies lifting it for one module, with documented invariants and tests.

### 2.2 Workspace: three crates, not five

```text
flash/
├── Cargo.toml              # workspace
├── crates/
│   ├── flash-core/         # text, changeset, selection, transaction, document, history, editor
│   └── flash-term/         # crossterm input, layout, renderer
└── apps/flash/             # binary: wiring, CLI, main loop
```

`Text` and `ChangeSet` live in the **same crate** as `Document`. This is deliberate: the rule
"only transactions mutate the rope" is enforced by `pub(crate)` on `Text`'s mutators. With a
separate `flash-text` crate the mutators would have to be `pub` and the rule would be a
convention. Add crates later only for a concrete reason (e.g. `flash-lsp`, `flash-plugin` to keep
heavy dependencies out of core).

### 2.3 Text storage: Crop 0.4.3, pinned

```rust
pub struct Text { rope: crop::Rope }
```

Facts verified against the crop 0.4.3 source, which the wrapper must account for:

| Crop behaviour | Consequence for `Text` |
|---|---|
| `insert`/`delete`/`replace`/`byte_slice`/`line_of_byte`/`byte_of_line` **panic** on out-of-bounds offsets and on non-char-boundary offsets | Every public `Text` method validates and returns `Result`. No panic may be reachable from user input, a plugin, or an LSP message. |
| `line_len()`: `""`→0, `"a"`→1, `"a\n"`→1, `"a\nb"`→2 | Crop counts *lines of content*; an editor needs *cursor rows* (`"a\n"` has two: the cursor can sit after the newline). `Text` defines its own line model on top (see Stage 1) and never leaks `line_len` semantics. |
| No char-index metric; only bytes, lines, optional UTF-16 | Consistent with byte-offset coordinates. Char counts are derived by iterating a slice when needed. |
| No multi-edit API; each edit is an independent O(log n) descent | ChangeSet application strategy (descending per-op edits vs. rebuild with `RopeBuilder`) is a benchmark question in Stage 2, with a crossover expected at high edit counts. |
| `Rope::clone` is O(1) (shared tree); rope is `Send + Sync` | Snapshots for background workers are plain clones. No locking. |
| `chunks()` is double-ended; there is no "chunk containing byte N" accessor | The vendored crop adds `Rope::chunk_at_byte` (O(log n), no allocation; DECISIONS 008). Tree-sitter's read callback and any other seek-by-offset reader use it, not `byte_slice(n..).chunks()`, which allocates a traversal stack per seek. |
| Features: `graphemes` (unicode-segmentation), `utf16-metric`, `simd` (default) | Enable `graphemes` from Stage 1. Benchmark `utf16-metric` in Stage 1 (edit and build overhead) and record the result; enable it only when LSP lands if the overhead is acceptable, otherwise convert per line. |

Do not build a custom rope. No `dyn` text trait on the hot path.

### 2.4 Coordinates

UTF-8 byte offsets are canonical. Line/column, grapheme, display column, and UTF-16 positions are
derived. Every stored offset must be a char boundary; grapheme alignment is a property of cursor
motion, not a stored invariant.

### 2.5 Selection model

**Decided (D1, 2026-11-12): selection-first modal editing** in the Kakoune/Helix style. Motions
create or extend selections; operators act on the existing selections.

- Core storage: a range is `{ anchor, head }` in byte offsets **between** characters
  (gap-indexed). Core permits empty ranges.
- Normal mode: every range covers at least one grapheme, so the "cursor" is a one-grapheme
  selection and the block is drawn over it. The exception is an empty document or the end of the
  text, where the range is empty.
- Insert mode: text is inserted at the head; the range is kept and mapped through the edit.
- The one-grapheme minimum is enforced by the mode layer (Stage 7) when entering normal mode and
  after each normal-mode command. It is not a core invariant, so plugins can define modes with
  point cursors.
- Merge rule: overlapping ranges merge. Touching non-empty ranges stay separate (adjacent
  selections such as consecutive words or lines must remain distinct). An empty range touching
  or inside another range merges into it.

### 2.6 Editing

All text changes go through a `Transaction` holding a `ChangeSet` (Retain/Delete/Insert with
`len_before`/`len_after`). Structural validity is checked at construction; char-boundary validity
is checked against the document before commit. A failed transaction changes nothing.

### 2.7 History and revisions

Branching tree of committed transactions storing forward and inverse ChangeSets. History node IDs
and document revisions are distinct; the revision advances on every effective text change
including undo and redo.

The document also keeps a bounded **revision log**: the last N `(revision, ChangeSet)` pairs. This
is what lets a result computed against revision R be mapped forward to the current revision, or
rejected when R has fallen out of the log. Without it, "transform stale results when safe" has
nothing to transform with.

### 2.8 Concurrency and the main loop

One main thread owns all mutable editor state. Everything else talks to it through **one
channel**:

```text
input thread (crossterm read) ─┐
tree-sitter worker ────────────┤
LSP reader threads ────────────┼──> mpsc<Event> ──> main loop ──> render ──> terminal
file watcher / timers ─────────┘
```

Loop policy, fixed from Stage 6:

1. Block on the channel for one event.
2. **Drain every event already queued** (bounded by a time budget), applying each.
3. Render once.

This coalescing is the main defence against input bursts, held keys, and floods of worker results.
Plain threads and channels; no async runtime in `flash-core`. Workers receive `(revision, Text
clone)` and every result carries the revision it was computed against. Worker queues are bounded
and "latest wins".

Added in revision 3:

- **The input thread is under review.** The Stage 7a pty run puts the hand-off from the input
  thread to the main loop at 86 µs p50 of a 280 µs total: the largest stage after layout, and
  pure wake-up cost. Stage 7c prototypes the alternative (the main thread blocks in one `poll`
  over the terminal fd and a wake fd that workers and the signal handler write to, then drains
  the channel) and measures both in the pty harness. Crossterm cannot add fds to its poll, so
  the alternative replaces crossterm's input half; adopt it only if the measured gain repeats
  and the parser is covered by tests. The single-owner, one-channel, drain-then-render policy
  does not change either way.
- **An event's time is when it was read**, not when the main loop dequeued it. The frontend
  passes the read timestamp to `handle_at` and records it as the trace's `t_ns`, so a stall
  on the main thread cannot change undo grouping or key-sequence timeouts.
- **File I/O is not done on the main thread.** Save runs on a worker from an O(1) text
  snapshot and reports back through the channel with the revision it saved (DECISIONS 020
  already has this shape); opening a file loads on a worker. Measured cost of doing it inline:
  282 ms to save and 220 ms to load 100 MB.

### 2.9 Terminal

Crossterm. Custom renderer: cell grid, diff against previous frame, one buffered write per frame,
synchronised-update escapes when supported. Synchronous output until measurements justify a writer
thread. Bracketed paste is enabled and a paste is **one** transaction.

The kitty keyboard protocol's disambiguate-escape-codes flag is enabled where the terminal
supports it (pushed on enter, popped on restore, suspend, and panic). Without it an escape
sequence split across reads arrives as Esc followed by literal keys, which in a modal editor
leaves insert mode and runs commands. On terminals without it this stays a documented
limitation.

The grid composites more than one source from the start: several views (splits) and overlays
(prompt, popups) draw into regions of one grid, and the diff runs over the result. The
single-full-screen-view layout of Stages 3 to 7a is temporary.

### 2.10 Plugins

Three tiers:

| Tier | Written in | What lives there |
|---|---|---|
| Core and primitives | Rust | Text, transactions, history, markers, rendering, key resolution, and every primitive that works on whole selection sets (motions, text objects, edits, search) |
| Behaviour | Luau, plus data | Keymaps, modes, options, commands composed from native primitives; user config and most plugins |
| Isolated extensions (after the 12 stages) | WASM or separate process | Heavy or untrusted work off the main thread, submitting revision-tagged transactions |

**Scripting language (D4, decided 2026-11-12): Luau via `mlua`.** Chosen for latency: among the
embeddable options it has the fastest interpreter, optional native code generation, an
incremental garbage collector built for frame-rate-bound hosts, and byte strings that carry
UTF-8 text and byte offsets across the boundary without conversion. Alternatives considered and
rejected: QuickJS (slower; UTF-16 strings force text and offset conversion), Steel (slower;
interrupt and memory-cap support unverified), WASM as the primary system (sealed modules cannot
give live, redefine-anything extensibility; kept for the isolated tier).

The command registry, keymaps, option registry, and event hooks are still built natively in
Stage 7 with dynamic, owned registrations, so Luau is an adapter over them and nothing in Stages
1 to 10 depends on it.

**Hot-path rule:** ordinary editing never enters the VM. Typing,
deleting, built-in motions, and rendering run native code only. A script runs when a
script-defined command or hook is invoked, and then it calls native primitives that operate on
whole selection sets.

Plugins never touch document internals; they call validated commands and propose revision-tagged
transactions.

### 2.11 Configurability

**Everything above the core invariants is configurable, and the defaults are just configuration.**

- **No privileged built-ins.** The default keymap, the built-in modes (normal, insert, extend),
  and the default theme are defined as data through the same registration API that user config
  and plugins use. If the defaults can express something, so can the user. No key is hard-coded
  in Rust after Stage 7 (the Stage 3 skeleton and Stage 6 editor use temporary hard-coded keys
  that Stage 7 deletes).
- **Every bind is rebindable and unbindable**, per mode, including multi-key sequences, the
  pending-sequence timeout, and keys inside prompts and popups. Every user-visible action is a
  named command, so anything the editor can do can be bound.
- **Typed option registry.** Every tunable (tab width, wrap, scroll margin, undo-group pause,
  cursor shape per mode, line-ending default, search case rules, LSP and highlighting toggles,
  and so on) is a registered option with a name, type, default, validation, and owner. Options
  resolve through scopes: view → document → language → global → default. Plugins register their
  own options the same way.
- **Behavioural policies are options, not constants**: for example whether normal mode enforces
  the one-grapheme minimum, what counts as a word, and what ends an undo group.
- **Config sources**: a declarative file (TOML) from Stage 7 for options, keys, and themes,
  reloadable at runtime without restart; a Luau init script from Stage 12 for anything
  programmable. A bad config value is reported and skipped; it never prevents startup.
- **Reading an option on the hot path is a field read**, not a string lookup: options are
  resolved into a per-view struct when they change, not when they are used.

**Not configurable, by design:** the core invariants. Text changes only through validated
transactions; offsets are char boundaries; selections are sorted and normalised by the merge
rule in 2.5; revisions are monotonic; stale async results are never applied. These are what make
configuration and plugins safe.

### 2.12 Deferred

GUI frontend, separate server process, WASM/out-of-process plugins, file-backed large-file mode,
crash-recovery journal. Keep boundaries clean; build none of these in the 12 stages.

---

## 3. Development contract

1. **One stage at a time.** Finish, present evidence, stop. No silent work on later stages.
2. **3–6 subtasks per stage, one local commit each** on a `stage-N` branch. Commits make the
   diff reviewable and give the review packet real references. Never push, tag, publish, amend
   shared history, or run destructive Git commands without explicit approval. *(Owner decision
   D2: if local commits are not wanted, each subtask instead ends with a saved patch file.)*
3. **Tests are mandatory.** Unit tests for defined behaviour and error paths; property tests
   (proptest, regression files committed) for every transformation algorithm; a `cargo-fuzz`
   target for ChangeSet from Stage 2.
4. **Verify, don't assume.** Never claim a test passed, a number improved, or a dependency API
   exists without running or reading it in this workspace.
5. **Correct baseline first, then measure alternatives, keep the simplest one that meets the
   budget.**
6. **Explain substantial algorithms** in the stage report: problem, why it is correct,
   time and space complexity, corner cases, rejected alternatives. Skip this for boilerplate.
7. **Do not change dependency versions casually.** New dependencies are listed in the stage
   report with the reason.

### Stage gate, in order

1. `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo test --workspace`, the stage's property tests at an increased case count, relevant
   benchmarks in release mode.
2. Implementer review of the full stage diff.
3. **Independent adversarial review** by a fresh-context reviewer given only the stage document
   and the code. The reviewer's deliverable is **failing tests or concrete counterexamples**, not
   opinions. Agreement between agents is not evidence of correctness.
4. Fix or explicitly accept each finding, with severity.
5. Write **one** document, `docs/stages/stage-N.md`, which is both the completion report and the
   review packet: status, commits, design decisions and algorithm explanations, invariants and
   the tests that check them, exact commands and results, benchmark numbers with machine and
   build settings, review findings and resolutions, known limitations, next stage.
6. Update `docs/DECISIONS.md` (only for real decisions: decision, alternatives, evidence,
   trade-off, date, what would reopen it) and `docs/STATUS.md`.
7. Stop for owner approval.

---

## 4. Performance measurement

### Tools

| Question | Tool |
|---|---|
| Micro-benchmarks (rope ops, ChangeSet ops, key resolution) | Criterion |
| Latency distributions (p50/p95/p99/max) over a replayed trace | Custom harness recording per-event nanoseconds into an HDR histogram |
| Allocation counts and bytes on the hot path | Counting global allocator in bench and test builds |
| Peak memory | Peak RSS from the trace harness, plus the allocator's high-water mark |
| End-to-end terminal path | Trace replay with output written to a pty or sink, timed from event read to `flush` returning |
| Terminal-side cost of a frame | Bytes written per frame and cells changed per frame, recorded per event next to the timings |
| Cost after idle | The latency harness's idle mode: a pause (default 5 ms) between samples, so each one starts with the caches and CPU state a real keystroke finds |

True on-screen latency needs external hardware and is out of scope; do not report it.

Two rules added in revision 3, both from the Stage 7a numbers:

- **`flush` returning is not the end of a frame's cost.** It measures the kernel copy; the
  terminal still has to parse the bytes and repaint what they touch. Renderer alternatives are
  therefore compared on bytes and cells per frame first, and on CPU time second. A renderer
  that is faster to build but writes a full screen per key is not the winner.
- **The pty run is the reference; hot loops are for finding regressions.** A key costs 3.5 µs
  in the hot-loop harness and 45 µs in the pty run (commit: 3.3 µs against 16.6 µs). Stage
  reports quote the pty and idle-mode numbers against the targets below, and use hot-loop
  numbers only to compare one stage with the last.

### Fixtures (generated deterministically, created in Stage 1)

- `empty`, `small` (~4 KB source), `medium` (1 MB source, ~25k lines), `large` (100 MB).
- `one-line` (1 MB with no newline) and `unicode` (CJK, combining marks, ZWJ emoji, CRLF).

`one-line` exists because every line-based algorithm (layout, highlighting, line lookup) is
O(line length); it must be slow-but-bounded, never a hang.

### Targets (hypotheses, not guarantees)

- 1 MB buffer, single-character edit: core transaction commit well under 100 µs p99; event
  dequeue to terminal flush under 2 ms p99.
- Cursor-only motion does no text mutation, no allocation proportional to document size, and
  re-renders only what changed.
- 1,000 cursors: one edit stays inside a frame (under 16 ms); 10,000 cursors is measured and
  reported.
- No hot-path stall caused by parsing, LSP, plugins, or file I/O.
- A cursor-only move writes tens of bytes, not a screen; a single-character edit writes about
  one line's worth.
- The cost of a key does not grow with how long the session, the undo group, or the history
  has become.

Results are stored as JSON under `bench/results/` with machine, commit, and build settings, so
each stage can be compared with the last. Treat single runs as noise; a regression is real when it
repeats and exceeds the run-to-run spread.

---

## 5. Stages

### Stage 1 — Workspace, `Text`, test and benchmark foundations

**Build**

- Workspace as in 2.2; crop 0.4.3 with `graphemes`; proptest; Criterion.
- `Text`: byte length, line count, byte↔line, line slice, range slice, chunk iteration, char and
  grapheme boundary checks, O(1) snapshot; `pub(crate)` insert/delete/replace. All fallible
  operations return `Result<_, TextError>`.
- **Line model**, written down and tested: number of cursor rows (`""`→1, `"a"`→1, `"a\n"`→2);
  line start offsets; line content with and without terminator; `\n` and `\r\n` are terminators,
  lone `\r` is not; text is stored byte-for-byte as loaded, never normalised.
- `String`-backed reference model with the same API.
- Deterministic fixture generator (section 4) and the counting allocator.

**Tests**: random edit sequences against the reference model across empty, ASCII, multibyte,
combining marks, emoji, CRLF (including edits that split and join `\r\n`), long lines, many short
lines; every error path; no reachable panic for any offset in `0..=len+1`.

**Benchmarks**: insert, delete, replace, byte↔line lookup, snapshot, chunk iteration, build from
file, on `small`/`medium`/`large`/`one-line`. Also: overhead of the `utf16-metric` feature.

**Accept when**: workspace builds; randomised edits match the model; line model documented and
tested; benchmark baseline stored.

### Stage 2 — ChangeSet algebra *(high risk)*

**Build**

- Representation: `Vec<Op>` where inserts hold a small-string-optimised string. Baseline first;
  measure a shared insertion buffer only if 10k-insert ChangeSets show allocation cost.
- Builder: merges adjacent compatible ops, drops empty ops, canonical ordering of adjacent
  Delete/Insert, rejects length mismatches.
- `validate(&Text)`: lengths match and every op boundary is a char boundary.
- `apply`: baseline is descending-offset per-op edits. Benchmark against a `RopeBuilder` rebuild
  and pick by edit count if a crossover exists. Application to a clone, then swap, gives
  atomicity for free.
- `invert(&original)`, `compose(a, b)` (requires `a.len_after == b.len_before`).
- `map_pos(pos, Assoc)` and `map_sorted(&mut [pos])` in one pass over ops.

**Mapping policy to define explicitly**: position at an insertion point (`Before` stays left of
the inserted text, `After` moves right); position inside a deleted range (collapses to the
deletion point); replacement (delete+insert at one point); end of document.

**Known trap**: `compose(a, b).map_pos(p)` is **not** always equal to `b.map_pos(a.map_pos(p))`
(delete-then-reinsert loses the position). Composition is guaranteed for *text* only. Anything
that tracks positions (selections, markers, the revision log) maps through the original sequence,
never through a composed ChangeSet, unless that loss is acceptable and documented.

**Properties (proptest + fuzz)**

- `retained + deleted == len_before`, `retained + inserted == len_after`.
- `apply(invert(c, t), apply(c, t)) == t`; `invert(invert(c, t), apply(c, t)) == c`.
- `apply(compose(a, b), t) == apply(b, apply(a, t))`; associativity at the text level.
- `map_sorted` equals per-position `map_pos`; mapped positions are char boundaries in the new
  text and monotonic.
- A ChangeSet that fails validation leaves the text untouched.

**Benchmarks**: build, apply, invert, compose, map for 1 / 100 / 10k ops on `medium` and `large`.

### Stage 3 — Selections, transactions, multi-cursor, and a walking skeleton

**Build**

- `Range`, `Selection` (sorted, non-overlapping, primary index; `SmallVec` inline capacity 1).
  Normalisation follows the merge rule in 2.5; the primary survives merging.
- Motions come in two forms from the start: *move* (replace each range with the motion's result)
  and *extend* (keep the anchor, move the head). Both are needed for selection-first editing.
- Selection mapping through a ChangeSet: defined per endpoint (a cursor uses `After` so typing
  advances it; a non-empty range does not absorb text inserted at its edges).
- Grapheme-aware motions: left/right, word, line start/end, up/down with a remembered display
  column, document start/end. Motions take `&Text` and are O(distance moved), never O(document).
- `Transaction { changes, selection: Option<Selection> }` and constructors that turn a selection
  plus an intent into one ChangeSet: insert at every cursor, delete ranges, replace, backspace.
  Deterministic collision rules for same-position inserts and overlapping deletes.
- **Walking skeleton**: a deliberately crude `flash <file>` binary (raw mode, full redraw each
  frame, type/delete/move/quit, no save). It is throwaway-quality UI over real core APIs. Its
  purpose is to exercise the APIs for real and to record an end-to-end latency number from this
  stage onward instead of first measuring at Stage 6.

**Tests**: normalisation cases; Unicode motion (combining marks, ZWJ emoji, CRLF); randomised
multi-selection edits against a naive model that applies edits one at a time back to front;
selection validity after every transaction; failed transaction leaves state unchanged.

**Benchmarks**: 1 / 10 / 100 / 1k / 10k cursors, clustered and spread, full transaction (build +
validate + apply + map selections).

### Stage 4 — Documents, views, revisions, headless editor

**Build**

- `Document { text, revision, revision_log, path, line_ending, ... }`; `View { doc, selection,
  scroll, mode state }`; `Editor { documents, views }` with generational IDs (`slotmap`).
- `Document::commit(txn, origin_view)` is the only way to change text: validate, apply, bump
  revision, append to the revision log, map every other view's selection.
- Revision log (2.7) with `map_from(revision, positions) -> Option<...>`.
- Headless API: `Editor::handle(Event) -> Effects`. The walking skeleton is rewired onto it.
- **Trace record/replay** (moved here from Stage 6): a serialisable event stream that drives the
  headless editor. It is both the integration-test harness and the latency benchmark driver.

**Tests**: two views on one document stay valid under random edits from either; closing a view or
document cleans up; stale IDs rejected; revisions strictly monotonic; stale-position mapping
through the log matches direct mapping.

**Standing benchmark** starts here: N views, 10k selections, one edit, complete commit. Each later
subsystem (history, markers, highlighting, plugins) is added to it as it lands.

### Stage 5 — Undo, redo, branching history *(high risk)*

**Build**

- History tree: each node holds forward and inverse ChangeSets, parent, children, selection
  before and after, timestamp.
- Undo, redo, branch on edit-after-undo, move to an arbitrary node (earlier/later by time).
- Grouping: consecutive typing transactions merge into the current node by **composition**
  (forward = compose(old, new); inverse = compose(inverse_new, inverse_old)) until a boundary:
  motion, mode change, pause over a threshold, or an explicit checkpoint.
- The view that invokes undo gets the stored selection; other views are mapped through the
  inverse ChangeSet.
- Undo and redo go through `Document::commit`, so revisions, the revision log, and cross-view
  mapping behave exactly as for ordinary edits.
- Measure bytes per history node over a long typing trace; add a cap with oldest-leaf pruning
  only if the measurement asks for it.
- *(Revision 3, fixed in Stage 7b.)* Merging by composition rebuilds the whole group's change
  set on every key, so a key costs O(group size): measured 1.7 µs per key at 10,000 keys in
  one group, 41 µs at 640,000 with a 28.7 ms worst key, 26 s in total. A group therefore also
  ends at a size bound (an option, default 64 KB of inserted text), or the merge appends to
  the head node in place; either way a test bounds the per-key cost of one long unbroken run.

**Tests**: undo all / redo all returns exact text; Unicode replacements; multi-cursor; multiple
views; branch and return; random edit/undo/redo/branch walks against a model that stores full
snapshots; grouped typing undoes as one unit and matches the ungrouped result.

### Stage 6 — Minimal usable terminal editor

**Build**

- Main loop as in 2.8: input thread, single channel, drain-then-render.
- Terminal lifecycle: raw mode, alternate screen, bracketed paste; restored on normal exit,
  on error, **and from a panic hook**; suspend/resume (Ctrl-Z) handled.
- Rendering: visible lines, selections, cursor, status line, a one-line prompt (needed for
  save-as, errors, and later search). Resize. Horizontal scroll for long lines (soft wrap is
  Stage 7). Tabs expanded to a configurable width. Display width via `unicode-width`, per
  grapheme cluster; known terminal disagreements on emoji width documented as a limitation.
- Hard-coded keys: open, type, delete, move, undo/redo, save, quit, plus copy/paste to an
  internal register and the system clipboard via OSC 52.
- **Loading**: stream into `RopeBuilder`. Invalid UTF-8: refuse to open for editing with a clear
  message (no silent lossy conversion). Strip and remember a UTF-8 BOM. Detect and remember the
  dominant line ending; new lines use it. Record size, mtime, and a content hash at load.
- **Saving**: write to a temp file in the same directory, fsync, copy permissions, rename over
  the *resolved* target (symlinks followed), fsync the directory. If the target has multiple hard
  links, or ownership cannot be preserved, fall back to an in-place write protected by a backup
  copy, and say so. Before saving, compare size/mtime/hash; on mismatch refuse and ask. A failed
  save leaves the original intact and the buffer marked modified.
- Instrumentation: timestamps at event dequeue, command done, commit done, layout done, flush
  done, feeding the trace harness.

**Tests**: save paths (new file, existing, symlink, hard link, read-only directory, changed on
disk, simulated write failure) in temp directories; load/save round-trip is byte-identical for
LF, CRLF, mixed, BOM, no final newline; pty-driven smoke test for terminal restore.

This is atomic saving, not crash recovery.

### Stage 7 — Commands, keymaps, modes, events, fast rendering

Delivered in three gates (DECISIONS 026): 7a (commands, events, keymaps, options and config,
modes, multi-selection commands; complete), 7b, and 7c. The list under **Build** is the
original scope; the revision 3 additions to 7b and 7c follow it.

**Build**

- **Command registry**: `CommandId(u32)`, semantic names, each registration has an owner and can
  be removed. Commands take a context (editor, view, count, argument) and are invocable without a
  key.
- **Event hooks**: owned subscriptions for document-changed, selection-changed, mode-changed,
  view-opened/closed, with batch payloads. Built now, with a native consumer, so Stage 12 only
  adds a Luau adapter.
- **Keymaps**: layered (mode → user → plugin → default), multi-key sequences with a pending
  state and timeout policy, compiled trie, zero allocation per key. The default keymap is loaded
  through the same path as user config; all Stage 6 hard-coded keys are removed.
- **Option registry and config** per 2.11: typed, scoped, owned options; TOML config for
  options, keys, and themes; runtime reload that recompiles the keymap trie and re-resolves
  per-view options; invalid entries reported and skipped.
- **Modes**: built-in normal, insert, and extend (select) modes per 2.5; the mode layer enforces
  the one-grapheme minimum in normal mode; mode state lives on the view. Multi-selection
  commands: split selection on regex/lines, keep/remove matching, add cursor above/below,
  rotate primary, collapse to primary.
- **Editor essentials** that a usable editor still lacks: incremental search and replace
  (regex over rope chunks with `regex-cursor` or equivalent, run off the main thread for large
  buffers), soft wrap, and a config file for keys and options.
- **Renderer**: benchmark full-grid diff against dirty-line tracking and keep the winner; cache
  per-line layout keyed by line content revision; cursor-only moves emit only cursor movement;
  reuse output buffers; minimise style transitions; scroll regions if they measurably help.
- **Slow output**: measure against a throttled pty. Add a writer thread only if it shows a
  responsiveness gain; if added, it diffs against the last frame actually emitted.

**Stage 7b, revision 3.** Before search and soft wrap, in this order:

1. *Carried fixes*, one subtask, each with a regression test. **Done 2026-11-17**
   (DECISIONS 033–039), uncommitted pending review:
   - regex search missing matches that cross a rope chunk boundary (found by the gate's
     4,096-case run after revision 3 was written; DECISIONS 033);
   - the undo-group size bound (Stage 5 note; DECISIONS 034);
   - event time taken at read (2.8; DECISIONS 037);
   - hooks keep a mask of the kinds anyone subscribes to, and nothing is queued for a kind
     nobody wants (DECISIONS 035);
   - the kitty keyboard flag (2.9; DECISIONS 036);
   - save and open on a worker (2.8; DECISIONS 038). The pty test uses a 32 MiB file
     rather than 100 MB to keep the suite fast; the property it checks (keys typed after
     Ctrl+S are drawn before the save reports back) does not depend on the size;
   - the idle mode of the latency harness and the bytes-per-frame counter (section 4;
     DECISIONS 039). The cells-per-frame counter moves to 7c, which builds the cell grid
     it counts.
2. *Display-line layout cache*, before soft wrap is built on anything else: per visible line,
   keyed by the line's content revision, tab width, and wrap width, giving its display rows
   and the byte offset ↔ display column mapping. Soft wrap, horizontal scroll, vertical
   motion, the status column, and the renderer all read it. It replaces the `LineAnchor`
   checkpoints (DECISIONS 025), which answer the same question for the primary head only;
   the 1 MB single-line fixture must stay at or below its current per-key cost.
3. Search and replace, and soft wrap, as listed above.

**Stage 7c, revision 3.**

- The cells-per-frame counter (moved from 7b: it needs the grid).
- The renderer comparison is decided by bytes and cells per frame first (section 4). The
  status line's latency readout becomes an option, off by default, so an idle frame is empty.
- The grid composites views and overlays (2.9); a second view on screen is part of the
  renderer's tests even though split commands may come later.
- The input-thread experiment (2.8), reported with pty numbers for both designs.

**Accept when**: a test config rebinds and unbinds default keys in every mode and changes
options at runtime without restart; no key is hard-coded in Rust; commands run independently of
keys; modal keymaps work; key resolution is
allocation-free and benchmarked; renderer choices are backed by numbers; search works on
`medium` without blocking input. Revision 3 adds: one unbroken typing run of 1,000,000 keys
keeps a bounded per-key cost; a 100 MB save does not delay a key; a cursor-only move and a
single-character edit meet the byte targets in section 4; the input-thread decision is
recorded in DECISIONS with both sets of numbers.

### Stage 8 — Markers and decorations

**Build**

- Semantics: ID, start/end, per-end gravity, behaviour when the range is deleted (collapse or
  invalidate), namespace, owner, opaque metadata handle, bulk clear by namespace or owner.
- Phase A: sorted-vector store updated with `map_sorted` on every commit. Range-intersection
  queries for the viewport.
- Benchmark at 1k / 10k / 100k markers in the standing benchmark.
- Phase B, only if Phase A breaks the edit budget at the required scale: an indexed structure
  with relative offsets (candidates: a B-tree with offset deltas in the style of Neovim's
  marktree, or an interval tree). Same public semantics; the vector store becomes the test
  oracle.

Recomputable syntax highlights are render cache, not markers.

### Stage 9 — Background services, Tree-sitter, highlighting

**Build**

- Worker infrastructure: bounded latest-wins request slot per document per service; results carry
  their revision; the main loop drops results older than what it has already applied.
- Tree-sitter: a small set of statically linked grammars; language detection by extension and
  first line; `InputEdit`s computed on the main thread at commit time (they need both pre-edit
  and post-edit row/column, which only the committing thread has cheaply); parsing in a worker
  from rope chunks (`chunk_at_byte`, 2.3) with a cancellation flag; old tree reused.
- Highlighting: query only the visible range plus a margin; cache per (document revision,
  line range, theme). On edit, keep existing styles for unaffected lines, shift them for the
  edited line as provisional, replace when the up-to-date parse arrives. **The queries run in
  the worker too**, which returns style spans per line for the requested range; the main
  thread only reads the cache and shifts spans. It never runs a Tree-sitter query, at render
  time or otherwise. Scrolling to lines with no cached spans draws them unstyled and
  requests them.
- Stress: edit continuously while `large` reparses; several revisions land before one parse
  finishes; saturated queues.

**Accept when**: source is highlighted; stale parses are never applied; p99 edit latency during
background parsing is recorded and within budget.

### Stage 10 — LSP

**Build**

- Server process management over stdio with reader/writer threads; JSON-RPC framing;
  initialise/shutdown; capability handling; restart on crash with backoff.
- Document sync (incremental) driven by committed ChangeSets; position-encoding negotiation
  (UTF-8 preferred, UTF-16 fallback using the choice recorded in Stage 1).
- Diagnostics stored as markers (Stage 8), rendered inline and in the status line.
- Go to definition; hover and completion, which require a **popup UI component** built in this
  stage.
- Every response is checked against the document revision it was requested for: applied if
  current, mapped forward through the revision log if the operation is position-only and the
  revision is still in the log, otherwise dropped. Text edits from a stale revision are never
  applied.
- Stress: a fake server that floods diagnostics and answers late; a server that hangs.

### Stage 10b — Fixes from the code review of Stages 1–9 *(before Stage 11)*

A `/code-review high` of all code outside Stage 10, as it stands on `stage-10` (2026-11-19),
in five parts by stage area. It found 43 issues and fixed none. Five were reproduced with
scratch tests. The rest come from reading the code. No test suites ran in that review.

Only a summary reached this plan, with parts of several entries cut off. Text in *[brackets]*
was filled in from reading the cited code here. "Read here" means the defect was confirmed by
reading the code on `stage-10`, not by running it. Anything still missing comes from the
reviewer's full list. The reviewer's 10 findings on Stage 10 are not in the summary. They are
added to this stage when the full list is recorded.

**Rules.** One fix per commit, each with a regression test that fails before the fix
(section 3). An unconfirmed finding is first reproduced or disproved. One that does not hold
is recorded as such, not fixed. The stage gate (section 3) runs as for any stage. The report
is `docs/stages/stage-10b.md`, with one row per finding: fixed (commit and test), not a bug
(evidence), or deferred (reason).

**Group A: hangs, lost saves, a broken terminal, a broken common key. Fixed first.**

| # | Stages | Where | Problem | Checked |
|---|---|---|---|---|
| 1 | 6–7c | `apps/flash/src/source.rs` (`Polled`) | When the terminal closes or ssh drops, Flash spins at 100% CPU and never exits. The read loop retries a 0-byte or EIO read, so the SIGHUP that arrives is never handled and shutdown never runs. | Reviewer confirmed the read-loop behaviour |
| 2 | 6–7 | `editor/builtin.rs:682` (`select_lines`) | `x` fails when the selection ends in a non-ASCII character ("offset 1 is not on a UTF-8 character boundary" for `é`). *[`r.end() - 1` steps into the character instead of back to its start.]* | Reproduced; read here |
| 3 | 4–5 | `file/save.rs:327` (`atomic`) | A save fails when the file is writable but its directory is not, and for bind-mounted single files (Docker's `/etc/…`). There is no in-place fallback in these cases. *[Only the ownership check falls back to `in_place`.]* | Read here |
| 4 | 4–5 | `file/save.rs:251` (`sibling`) | A file whose name is near the 255-byte `NAME_MAX` cannot be saved at all. The temp and backup names add `.` and `.flash-<pid>-<nanos>-<i>.<ext>` (about 30 bytes) and go over the limit. | Read here |
| 5 | 6–7 | `editor/commands.rs:226` | A save conflict replaces whatever prompt is open by assigning `self.prompt` without the close path. The replaced prompt's intent stays in place, so the editor later quits unexpectedly. It also leaves a `/` search's state behind. | Read here (the assignment); the consequences are the reviewer's |
| 6 | 4–5 | `document/mod.rs:112` (`saving`) | Two overlapping saves overwrite each other's "saving" mark (one `Option<NodeId>`). The first to finish clears it while the second is still in flight, so the document is treated as unsaved, and its modified flag follows whichever save finished last. | Read here |
| 7 | 6–7c | `flash-term/src/terminal.rs:131` (panic hook) | A panic in a worker thread (LSP or syntax) restores the terminal. The main loop keeps running in cooked mode and draws over the shell's scrollback. | Read here (the hook is process-wide) |
| 9 | 4–5 | `file/mod.rs:126` (`load`) | `load` reads metadata by path before opening the file. If another program replaces the file in between, the next save's conflict check compares against the wrong file's state. A FIFO swapped in could block the open. | Read here |
| 10 | 6–7c | `apps/flash/src/main.rs:597` | A resize and a resize back to the same size within one batch leave stale or blank columns (`Emitter::resize` …, cut off in the summary). | Unconfirmed |

**Group B: wrong behaviour without data loss.**

| # | Stages | Where | Problem | Checked |
|---|---|---|---|---|
| 8 | 6–7 | `editor/config.rs:107` (`apply_config`) | Reloading the config drops global options set with `:set` (`soft-wrap`, for example): `unset_globals` clears them with the config's own values. | Read here |
| 11 | 6–7c | render | Secondary cursors are drawn one cell past their selection (or, in a case cut off in the summary, not at all). Multi-cursor edits then look as if they will act one character off. | Unconfirmed |
| 12 | 6–7c | `flash-term/src/input.rs` | The Super, Hyper and Meta modifiers are dropped. A kitty `Cmd`/`Super` chord arrives as the bare key, which runs a command or types the letter. | Unconfirmed |
| 13 | 6–7 | `editor/commands.rs:480` | Cut shows no status message, because a later step clears it. Yank does show "copied 1 selection". | Unconfirmed |
| 14 | 6–7 | `editor/find.rs` | In `:s` replacements, `\\` gives two backslashes instead of one. | Unconfirmed |
| 15 | 1–3 | `motion/` | `w` stops mid-word when the cursor sits inside a combining mark. A stale layout hint makes vertical motion return an error instead of falling back. | Unconfirmed (two defects; one commit each) |

**Group C: smaller behaviour issues.** Each is reproduced or disproved before it is fixed.
Entries marked "cut off" were truncated in the summary and need the full list.

- `is_modified` *(cut off)*: typing `x` and then Backspace leaves the file marked modified.
- Pressing Enter *(cut off)*: a prompt that should stay open reopens, so only Esc closes it.
- Quitting during *(cut off)*: the screen stays for up to 30 s with no message.
- A second view of a very long line goes unhighlighted for a while.
- The Tree-sitter match limit of 256 can silently drop highlights.
- Language detection reruns only on an option change or save-as. A file typed into stays
  undetected until an unrelated `:set`, which then switches the language.
- A highlight *(cut off; query or grammar)* failure silently disables that language, with no
  message.
- A search match *(cut off)* in the visible window isn't underlined.
- A CRLF trace *(cut off)* limit is rejected.
- The pty tests *(cut off)* leave child processes behind when they fail.
- Two latent issues with no trigger yet: an orphaned half of a wide character in the grid, and
  a kitty keyboard pop *(cut off)* after its push failed.

**Group D: performance and cleanup (about 15 items, 11 legible).** Hot-path items are
measured before and after the fix. Each cleanup lands as its own commit with no change in
behaviour, covered by the existing tests.

- Repeated work on hot paths:
  - Each commit *(cut off)* three times.
  - Every option change re-detects the language of every open document.
  - Every message reruns the syntax-window calculation for every document.
  - Each changed frame scans the full screen twice.
  - `goto` and `:t` *(cut off)* along the path.
- Duplicated code:
  - The step back to a character boundary is copied 4–5 times (`strategies.rs:33`,
    `editor/syntax.rs:506`, …). The `x` fix (#2) uses the shared helper.
  - The FNV hash is written out twice.
  - Line-ending *(cut off)*.
  - The change-set group parsing is hand-written three times.
  - Undo and redo repeat `goto`'s logic.
  - Code that redoes what the chunk API already provides *(cut off)*.

Housekeeping: the review left scratch build output in `target/tmp/probe` (untracked). The
owner may delete it.

**Accept when**: groups A and B are each fixed with a test that failed first, or recorded as
not a bug with evidence; groups C and D are fixed, disproved, or deferred with a reason in the
report; the cut-off entries and the Stage 10 findings are recovered from the full list and
handled the same way; the stage gate passes.

### Stage 11 — Helix keymap, line numbers, commands and pickers *(gated three times: 11a, 11b, 11c)*

Owner request, 2026-11-19: make the default keymap Helix's, with the owner's exceptions below;
add line numbers (relative, from the config); fix the keymap bugs a review reproduced on
`stage-10`; add a run-command (`space x`), a substitute shortcut (`space v`), macros, and the
pickers. The design for each gate is written and approved before it is built, as for every
stage; the decisions already made are recorded here.

**Owner decisions (2026-11-19)**

- **Default keymap: Helix's.** The reference is the default keymap of one Helix release,
  pinned in 11b's design. Every key there is bound to the same behaviour, or listed in a
  deviation table with its reason. The keymap stays data (`default-config.toml`), so every
  binding is rebindable.
- **Exceptions to Helix:**
  - `mi{char}` / `ma{char}` work like vim's `vi"`: inside a pair, the pair around the cursor;
    otherwise the next pair after the cursor on the same line (targets.vim's "seek"), never one
    before it. Helix needs the cursor inside.
  - `C-c` in insert mode returns to normal mode (DECISIONS 060).
  - `X` selects lines upward: the current line, and each repeat adds the line above. It is
    `x` mirrored.
  - `V` selects by lines the way `w` selects by words: the first press selects from the cursor
    through the end of the line, its newline included; each further press selects the whole
    next line instead (it moves, it does not extend).
  - `ret` in normal mode is go-to-word: Helix's `g w` jump labels.
  - `space x` runs a shell command, like Emacs's `compile` or vim's `:!` (11c).
  - `space v` substitutes: the prompt opens as `s/` on the selections when anything is selected
    ("selected" is defined under Open, below),
    else as `%s/` on the whole file. A leading `\v` is accepted and dropped: Flash's regex syntax
    already behaves like vim's very-magic, and in it `\v` means a vertical tab.
- **Line numbers:** relative numbering shows the cursor's own line as its real number (vim's
  `number` plus `relativenumber`, choice A of 2026-11-19).
- **Helix wins everywhere else** (2026-11-19), the CUA keys included: `C-s` saves to the
  jumplist, `C-o` jumps back, `C-c` in normal mode toggles comments, `C-x` decrements, and so on.
  Saving and quitting are `:w`, `:q` and their forms. Surround stays Helix's: `ms` add, `mr`
  replace, `md` delete.
- **Fuzzy matching: `frizbee`** (2026-11-19), not `nucleo`.

**11a — Keymap correctness and line numbers** *(approved by the owner 2026-11-21; branch
`stage-11a`, report `docs/stages/stage-11a.md`)*

- One grapheme-aware word engine, used by normal and extend mode alike, with explicit targets:
  next word start, previous word start, next word end (`w`, `b`, `e`, and the WORD forms `W`,
  `B`, `E`). Normal and extend mode differ only in how they build the selection from the target.
  The reference is Helix 25.07.1's word motion (owner, 2026-11-21; design
  `docs/superpowers/specs/2026-11-21-stage-11a-design.md`). Fixes from the review: `w` on a
  one-character word followed by a space (`a b`) skipped it, so `w d` deleted the space (Helix
  selects `a `); extend mode used a different motion; `e` did not exist. Not bugs, because Helix
  does the same (owner, 2026-11-21): `w` on the `a` of `a+b` selects `+`, and `b` from the first
  word of an indented line, or after a whitespace-only line, can select those spaces. Empty
  lines are never selected by `b`.
- A real focus change clears the pending key sequence and the count. Today `g` in one pane then
  `e` in another runs `g e` there.
- The completion layer honours the same fallback rules as the regular keymap. A chord in the
  layer (`tab down`) made `tab x` drop the pending accept. *(Fixed in Stage 10b, S8; 11a keeps
  its test.)*
- Line numbers: option `line-numbers` = `off` | `absolute` | `relative`, default `off`,
  resolved per view like every option. The column is as wide as the last line's number plus
  one space; the synthetic empty row after a final line ending is not numbered. It is shown
  only if the view is at least that width plus 8 columns (owner, 2026-11-21). Relative numbers count **file lines** from the primary cursor's line, whatever the
  vertical motions move by; wrapped continuation rows are blank. Numbers and motions are
  separate rules: today `j`/`k` move by file lines and `g j`/`g k` by rows (vim's convention);
  11b gives them Helix's meaning (`j`/`k` by visual rows, `g j`/`g k` by file lines). With wrap
  on, the line labelled *n* is then `n g j` away, not `n j`. With wrap off the two agree. The
  core lays text out in the view's width minus the column (wrapping, horizontal scroll, the
  cursor's column), so the renderer and the layout agree. Styles `ui.linenr` and
  `ui.linenr.selected`, as in Helix.
- A view too narrow for the column: when the view's width minus the column would leave less
  than a minimum text width (8 columns, owner 2026-11-21; at least one double-width grapheme), the column is not drawn in that view and the text gets the full width. The rule is
  per view and re-evaluated on resize and split. The text never gets zero or negative width.
- Tests: each review case checks both where the cursor is painted and what `d` deletes
  (one-character words, punctuation, blank lines, line ends, CRLF, wide and combining
  characters); the focus and completion-chord cases; line numbers with wrap on and off,
  horizontal scroll, splits, a resize, and a document that grows past 9, 99 or 999 lines;
  relative numbers on a wrapped line (the label counts file lines while row motion moves by
  rows); a split resized across the narrow-view threshold in both directions.

**11b — Helix's default keymap**

- **First deliverable: the parity table, which sets 11b's scope.** Before any 11b binding work,
  pin the reference: a Helix release tag and the commit of its default keymap source, both
  recorded in the table's header. Every key in that keymap gets one row and one class:
  - **same**: the same behaviour as Helix. Being bound to a command with the same name is not
    enough.
  - **owner exception**: listed above, with its rule.
  - **deferred**: with the missing feature named and the stage or decision that would add it.
    This covers bindings that need LSP methods the client does not send. Today it sends only
    definition, hover and completion (`flash-lsp` `client.rs`), so `=` (formatting), `g y`,
    `g i`, `space h`, `space r`, `space a` and signature help are deferred unless the owner adds
    them. It also covers bindings that need a subsystem no gate builds (DAP's `space g`).
  The table is reviewed with 11b's design. A key moves from deferred to same only with a
  behaviour test.
- `C-i` and `tab`: without the kitty keyboard protocol, a terminal sends `C-i` as Tab. Normal
  mode binds `tab` to the same command as `C-i` (jump forward), so `C-i` works on every
  terminal. Insert mode's `tab` stays `insert-tab` / `completion-accept`.
- Goto (`g`), match (`m`), view (`z`, `Z`), window (`C-w`) and space modes as Helix lays them
  out. Splits move from `space s` / `space v` to `C-w s` / `C-w v`. Vertical motions take
  Helix's meaning (11a): `j`/`k`/`down`/`up` by visual rows, `g j`/`g k` by file lines.
- Motions and edits Flash lacks: `f`/`t`/`F`/`T`, `r`, `~` and the case commands, `>`/`<`, `J`,
  `C-a`/`C-x`, `&`, `_`, `A-;`, comments, paging (`C-b`, `C-f`, `C-u`, `C-d`).
- Text objects for `mi`/`ma` (word, WORD, paragraph, the bracket and quote pairs, and the
  Tree-sitter objects for function, class, argument and comment where the language has them),
  with the seek rule above; `mm`; surround (`ms`, `mr`, `md`).
- Registers (`"`) and macros: `Q` records into a register, `q` replays (Helix's keys).
- The jumplist: `C-o`, `C-i`, `C-s`.
- Go-to-word labels on `ret` (and `g w`).
- The owner's exceptions: `X`, `V`, `space v`.
- Tests: a table test over the pinned reference, checking that every key resolves to the
  command its row names and that no key is missing a row. That only checks wiring, so
  behaviour tests carry the weight. One per new command, and one for each high-use binding
  that already existed and is kept (`w`/`b`/`e` and the WORD forms, `x`, `d`, `c`, `y`/`p`,
  `u`/`U`, `j`/`k` with wrap on and off, `/`, `n`/`N`, `s`, `;`, `,`), checked against
  selections as text and what `d` deletes. The list is fixed in 11b's design. Macro record and
  replay, undo of a replayed macro, and a macro that edits several cursors. The seek rule
  (inside, after on the line, no pair on the line, nested pairs, quotes with escapes).
  `space v`'s prefilled prompt text for each case in the open item below, as well as the
  substitution result. `C-i` sent as Tab.

**11c — Shell commands and pickers** *(two gates, owner 2026-11-22, DECISIONS 091: 11c-1 the
runner, compile features and selection filters; 11c-2 the picker component and the pickers)*

- `space x`: a prompt for a shell command (the last one prefilled), run off the main thread in
  the document's directory. Its output streams into a read-only output document shown in a
  split, with the exit status on the status line. Running again replaces the output; a running
  command can be stopped. Output is bounded (capped, with a note when it is cut). On a
  `path:line:col` line in the output, `ret` opens that place (a compile command's errors).
- **`space x` works like Emacs's `M-x compile`** (owner, 2026-11-21). On top of the above:
  - **Error navigation from anywhere.** A next-error and a previous-error command, like Emacs's
    `next-error` and `previous-error`, work from any pane. Each moves through the output's error
    lines in order, opens that place in a source pane (never in the output pane), and marks the
    current error line in the output. Their keys are named in 11c's design; Helix's `[ d` and
    `] d` stay the diagnostic jumps.
  - **Error formats** for the bundled languages:
    - `path:line:col` and `path:line` (gcc, clang, grep, many tools);
    - rustc and cargo's `--> path:line:col`;
    - Python's `File "path", line N`.
    Paths are taken relative to the directory the command ran in. Lines that match are styled
    (`ui.compile.error`; the scope is named in 11c's design), and other lines are plain.
  - **Recompile.** A command reruns the last command in the same directory without the prompt,
    like `g` in Emacs's compilation buffer, and a key in the output document runs it.
  - **One run at a time.** Starting a run while one is going asks first, as Emacs does
    ("a command is running; stop it?"). Yes stops it and starts the new one; no keeps the old
    one.
  - **The output records the run.** The first line holds the command and its directory. The last
    line is written when it ends: `finished` with exit status 0, `exited with status N`,
    `stopped`, or `killed by signal N`, with the time. The status line says the same.
  - Tests (with 11c's runner tests): next and previous error across files and past the last error,
    each error format, a relative path, recompile without a prompt, the stop-first question both
    ways, and the finish line for each way a run can end.
  Helix's `|`, `!`, `A-|`, `A-!` and `$` (pipe the selections through a command, insert or
  append its output, keep the selections it accepts) on the same runner. The stop key is named
  in 11c's design, because `C-c` in normal mode is Helix's comment toggle.
- **Selection filters finish late, so their edits follow Stage 10's stale-edit rule.** A
  filter captures its document, view, revision and ranges when it starts. When it finishes:
  - If the document is closed or its revision has moved, nothing is applied and the status line
    says so. The edit is never retargeted to the current selection.
  - Otherwise every selection's result is applied as one transaction (one undo step), and the
    originating view's selections are updated if that view still exists.
  - If one selection's command fails (spawn error, non-zero exit for `|`, `!`, `A-|`, `A-!`),
    nothing is applied and the status line names the failure. For `$`, an exit status is the
    answer, not a failure. Only a spawn error or a stop leaves the selections unchanged.
  - Stopping the command applies nothing.
  - Output past the cap is never applied. A truncated filter result is a failure, unlike the
    `space x` output document, which shows the cut with a note.
  - Starting a filter while one runs on the same document stops the old one first.
- A picker component: the popup grown into a filtered list with a preview, fuzzy matching with
  `frizbee` off the main thread for large sets, results bounded. Pickers: files (`space f`, honouring
  `.gitignore`), buffers (`space b`), document and workspace symbols (`space s`, `space S`,
  LSP), diagnostics (`space d`, `space D`), the jumplist (`space j`), global search
  (`space /`), the command palette (`space ?`), references (`g r`, LSP).
- **Bounds at every step, not just on what is shown.** The app's channel is an unbounded
  `mpsc::channel()` (`apps/flash/src/main.rs`), and a dropped stale message still costs a
  dequeue, so the runner and the pickers are bounded at the source:
  - Producer work: a picker's walk and match stop on cancellation, and the runner reads output
    into a capped buffer it owns.
  - Queued updates: each producer has at most one wake message in the channel at a time. Output
    chunks are coalesced in the runner's buffer, and picker results go in a latest-wins slot,
    like Stage 9's workers.
  - UI work per frame: the main thread takes at most a fixed amount of output and one result
    set per frame. The amounts are set in 11c's design.
  The flood tests check that the number of queued messages per producer stays within its
  bound.
- **Latency is measured from outside the app.** `Polled` (`apps/flash/src/source.rs`) stamps a
  key when it reads it, so bytes waiting unread in the pty are invisible to the app's own log.
  11c's stress test also times from the harness writing a key to the pty master until that
  key's effect appears in the output read back. Both numbers are reported.
- Tests: see the two acceptance lists below.

**Accept when (11a)**: the review's keymap cases pass in both modes; line numbers in all three
settings with wrap on and off, horizontal scroll, splits, and the narrow-view rule.

**Accept when (11b)**: the parity table covers every key in the pinned reference, each
classified as same, owner exception, or deferred with its reason; the table test passes; the
behaviour tests for new and kept high-use bindings pass; the owner's exceptions behave as
written.

**Accept when (11c, runner)**: output, exit status, stop, the output cap and `ret` on an error
line; each filter rule above (stale revision rejected, closed document, one undo step, one
failing selection, stop, truncation, a second filter on the same document); a command that hangs
or floods output while typing stays responsive. Real pty: p99 under 2 ms on the 1 MB fixture
from the app's log, with the write-to-output p99 reported next to it.

**Accept when (11c, pickers)**: matching and ranking; cancellation when the query changes; a
stale result dropped after the query changed; a 100,000-file tree listed without blocking
input; queued messages within bound. Real pty: the same two latency numbers with a picker open
and a command streaming output at once.

**Open**

- `space v`: **decided 2026-11-21, choice A** (owner): prefill `s/` when there is more than one
  range or any range longer than one grapheme, otherwise `%s/`. The scope is visible and editable
  in the prompt, and the prompt text at Enter decides. The ambiguous case is in 11b's parity
  table and tests: `x` on a blank line selects one newline, so it still prefills `%s/`. The
  analysis follows.
  Background: In normal mode every range is at
  least one grapheme (`min_grapheme`, `editor/mode.rs`), so length cannot tell a cursor from a
  deliberate one-grapheme selection. Counterexample: `x` on a blank line selects one grapheme
  (its newline), and a "longer than one grapheme" rule would open `%s/` on the whole file.
  Several one-grapheme cursors are ambiguous the same way. Whatever the rule, the scope is part
  of the prompt text and is read from it on Enter (`s/` on the selections, `%s/` on the whole
  file). The prefill is therefore visible and editable, and it is what the tests check.
  - (A, recommended) The owner's rule, defined exactly: `s/` when there is more than one range
    or any range longer than one grapheme, otherwise `%s/`. The cases it misreads show `%s/`
    before Enter, and the edit is one undo step.
  - (B, the review's) `s/` whenever it is ambiguous, so `%s/` is always typed. That reverses the
    owner's choice for the plain cursor, the common case.
  - (C) `s/` always. The whole file is `%` (Helix's select-all) then `space v`.
- `frizbee` and the Rust minimum: **decided 2026-11-22 (owner): the build minimum becomes
  1.89 and `frizbee` 0.13.0 is used** (DECISIONS 091). The analysis follows. 0.13.0 (the version in the
  local cache) declares Rust 1.89. Flash's libraries and binary build on 1.85 (DECISIONS 053).
  Older releases are not checked here, and one that declares no minimum is not shown to build
  on 1.85. Either:
  - the owner approves raising the build minimum to 1.89, as an amendment to DECISIONS 053; or
  - the chosen version passes `cargo +1.85 build --locked` for the libraries and the binary,
    and that becomes a gate. No 1.85 toolchain is installed here and the sandbox cannot
    install one (DECISIONS 053), so the owner runs this check or provides the toolchain.
  Its only runtime dependency is optional (`serde`); it uses `unsafe` for SIMD (allowed outside
  `flash-core`).
- The file picker's walk: **decided 2026-11-22 (owner): the `ignore` crate** (DECISIONS 091).
- LSP rename and code actions (Helix's `space r`, `space a`): **not in 11c** (owner
  2026-11-22, DECISIONS 091).

### Stage 12 — Luau scripting and plugins

**Build**

- **Measurement subtask first**: embed Luau through the installed `mlua` version against the
  real Stage 7 registries and record script→host and host→script call cost, the interrupt
  mechanism for runaway scripts, the memory limit, live redefinition, and collector pause
  behaviour under the standing benchmark. Report the numbers before building the full API.
- One VM on the main thread, sandboxed to the Flash API (no ambient filesystem, process, or
  network access unless granted).
- API as thin adapters over Stage 7: register commands, keymaps, modes, motions, text objects;
  read ranges in bulk; propose revision-tagged transactions; create markers; subscribe to events;
  per-view plugin state. No per-character host calls.
- Ownership: every registration, hook, marker, and pending request is tagged with the plugin;
  unload removes all of them; load/unload/reload is repeatable without leaks.
- Budgets: interrupt-based time limits, small for hooks on the keystroke path and larger for
  explicit commands. Documented limitation: the interrupt cannot pre-empt a host function, so
  every host function must itself be bounded.
- Demonstration: an alternative editing mode written entirely as a plugin.
- Design note only (no implementation): how an out-of-process extension would submit
  revision-tagged transactions.

**Tests**: register, override, unload, reload repeatedly, plugin error, runaway loop interrupted,
stale proposed edit rejected, state cleanup, standing benchmark with plugins enabled.

### Stage 13 — Neovim keymap preset beside Helix's *(owner request 2026-11-22; after Stage 12)*

The owner's request is in STATUS ("Feature requests: Native Neovim bindings"); the
[Neovim config audit](neovim-config-audit.md) lists their personal setup, which stays out of
the preset. Its design and parity table are written for the owner's approval before anything
is built, as Stage 11b's were.

**Build**

- Two presets of the default keymap: Helix's (Stages 11a–11c) and stock Neovim's
  (`nvim --clean`, version pinned when the stage starts), chosen by one global option. Both
  ship and are tested; neither is built from the other.
- Neovim's behaviour, not only its key names: Normal, Insert, Replace, Visual (character,
  line, block), Operator-pending and Command-line modes; operators with motions and text
  objects, counts, registers, `.` repeat, marks, and the multicursor commands of Neovim 0.13
  named in the request. Commands Flash lacks are rows in a parity table (same, deviation,
  deferred), as in 11b.
- Built on the Stage 7 registries and the Stage 12 scripting layer where a binding needs
  state the keymap cannot express (operator-pending composition, `.`), so each preset stays
  data plus commands.

**Tests**: a behaviour test claims each parity row (the 11b `covers` rule); switching presets
at runtime leaves no binding of the other; the latency gate with each preset.

**Open for the owner (before the design):** which preset is the default for new
installations (the request says Neovim's, with Helix's opt-in) and what an existing
`config.toml` without the option gets.

---

## 6. Quality bar (all stages)

- **Correctness**: no silent data loss; no stored offset off a char boundary; no partially
  applied transaction; no stale async result applied; no dangling registration; no reachable
  panic from external input.
- **Performance**: no full-document scan or copy on ordinary editing or cursor motion; no
  unbounded queue; no blocking call on the input path, file I/O included; no allocation in
  key resolution; no per-key cost that grows with session, group, or history length; no
  full-screen write for a change that touches a few cells.
- **Maintainability**: explicit ownership, no `Rc<RefCell>` state graph, no global mutable
  state, documented invariants, traits only where there are two real implementations.

## 7. After the 13 stages

Native GPU frontend; persistent server with reconnecting clients; WASM or out-of-process plugins;
file-backed large-file mode; crash-recovery journal; rope and marker-structure research. Replace
foundations only on reproducible evidence.

## 8. Decisions needed from the owner

| ID | Decision | Recommendation | Needed by |
|---|---|---|---|
| D1 | Editing model | **Decided 2026-11-12: selection-first modal.** See 2.5 | — |
| D2 | May the agent make local commits on a stage branch? | Yes: one commit per subtask, never pushed | Stage 1 |
| D3 | 11 stages (LSP split from Tree-sitter) | **Accepted with plan finalisation, 2026-11-12** | — |
| D4 | Scripting language | **Decided 2026-11-12: Luau via `mlua`.** See 2.10 | — |

---

## Appendix A — Changes from revision 1

1. **False premise removed.** Revision 1 said a Crop-based workspace with ChangeSet work already
   existed and told the agent to audit rather than rebuild. The repository is an empty
   `cargo new`. Section 1 now states the verified state.
2. **Crop specifics added** (2.3): panicking API requires a validating wrapper; `line_len`
   semantics differ from editor rows; no multi-edit API; feature flags; version pinned.
3. **Three crates instead of five**, with `Text` inside `flash-core`, so the "only transactions
   mutate text" rule is enforced by visibility. Revision 1 asked for public
   insert/delete/replace on `Text` and also forbade direct rope mutation.
4. **Selection model fixed early** (2.5, D1). Revision 1 never chose between gap-indexed and
   character-indexed ranges, which changes Stage 3 semantics.
5. **Revision log added** (2.7). Revision 1 required transforming stale async results but kept
   nothing to transform them with.
6. **Composition/position-mapping trap documented** (Stage 2).
7. **Main-loop architecture specified** (2.8): single event channel, drain-then-render,
   bracketed paste as one transaction. Revision 1 left this open until Stage 9.
8. **Walking skeleton in Stage 3 and trace replay in Stage 4.** Revision 1 produced nothing
   runnable and no end-to-end latency number until Stage 6, despite end-to-end latency being the
   project's stated objective.
9. **Stage 9 split.** Tree-sitter plus highlighting plus full LSP was three stages of work in
   one; LSP is now Stage 10 and plugins Stage 11. A popup component is listed because completion
   and hover need one.
10. **Missing editor features scheduled**: search/replace, clipboard, prompt and status line,
    soft wrap, tabs, config, panic-safe terminal restore, suspend/resume.
11. **Event hooks moved to Stage 7** so the plugin stage adapts an existing system instead of
    retrofitting one.
12. **File I/O policies decided** rather than listed as considerations: invalid UTF-8, BOM, line
    endings, symlinks, hard links, conflict detection.
13. **Measurement made concrete**: named tools, deterministic fixtures including a 1 MB single
    line, how percentiles and allocations are captured, where results are stored. Unmeasurable
    "visible presentation latency" dropped.
14. **Process trimmed.** Revision 1 repeated the same rules across four sections and required a
    ten-part report plus a separate review packet, decision log, and status file per stage. Now:
    one stage document, reviewer must deliver failing tests, local commits per subtask (revision
    1 demanded small reviewable patches while forbidding commits, which yields one large
    uncommitted diff per stage).
15. **Owner decisions folded in** (2026-11-12): selection-first modal editing (2.5);
    everything above the core invariants configurable, with defaults defined as configuration
    (2.11); three-tier extensibility with Luau as the scripting language, chosen on latency
    after comparing QuickJS, Steel, and WASM (2.10).

## Appendix B — Changes from revision 2

Made 2026-11-17 after Stage 7a, from a review of the code and the recorded numbers. Stages 1
to 7a are not reopened except for the carried fixes in Stage 7b.

1. **Undo-group merge is O(group size) per key** (Stage 5 note, fixed in 7b). Measured with
   one unbroken run of keys 1 ms apart: 1.7 µs per key at 10,000 keys, 41 µs at 640,000,
   worst key 28.7 ms. Reached by a paste through a terminal without bracketed paste, or by
   anything that types without pausing.
2. **The input thread is put to a measurement** (2.8, Stage 7c). Its hand-off is 86 µs p50 of
   280 µs in the 7a pty run. Not decided: replacing crossterm's input half has a real cost.
3. **Renderer choices are judged on bytes and cells per frame** (section 4, Stage 7c). Timing
   to `flush` returning cannot see what a full-screen write costs the terminal, and on CPU
   time alone a full redraw can beat a diff.
4. **The pty run and an idle-mode harness are the reference** (section 4). Hot-loop numbers
   were about ten times lower than the pty run for the same work.
5. **File I/O leaves the main thread** (2.8, Stage 7b): 282 ms to save and 220 ms to load
   100 MB were being spent inside the event loop.
6. **Event time is read time** (2.8). It was the dequeue time.
7. **Kitty keyboard protocol where supported** (2.9), against split escape sequences.
8. **Hooks filter by subscribed kinds** (Stage 7b). "Nothing is queued without subscribers"
   was defeated by the built-in subscriber.
9. **A display-line layout cache precedes soft wrap** (Stage 7b) and replaces the
   primary-head-only `LineAnchor` checkpoints.
10. **The cell grid composites views and overlays** (2.9, Stage 7c). The plan had no place
    where splits or popups met the renderer before Stage 10.
11. **Highlight queries run in the worker** (Stage 9), and Tree-sitter reads the rope through
    `chunk_at_byte` (2.3).
12. **New targets and quality-bar lines** (sections 4 and 6): bytes written per kind of
    change, and no per-key cost that grows with session length.

Not changed, and still open for the owner: the stage gate's independent review (section 3,
step 3) was waived for Stages 3 to 5 and has not run for 6 and 7a. Item 1 was found by a
fresh reading in minutes; running that review before 7b is recommended.

## Appendix C — Changes from revision 3

Made 2026-11-19 at the owner's request, after Stage 10.

1. **A new Stage 11: Helix's default keymap with the owner's exceptions, line numbers, the
   keymap fixes a review reproduced, shell commands, and pickers.** It is gated three times
   (11a, 11b, 11c), like Stage 7.
2. **Luau scripting and plugins move to Stage 12.** Nothing in them changes. A scripted
   keymap (Stage 12) builds on the Stage 11 commands.
3. **Stage 11 corrected after a review of the plan (2026-11-19).** The review's claims were
   checked against `stage-10`.
   - Relative numbers and vertical motions are separate rules, since Helix's `j`/`k` move by
     rows. There is a rule for views too narrow for the line-number column.
   - The parity table, with each key classed as same, owner exception or deferred, is 11b's
     first deliverable and scopes it. LSP-backed keys the client cannot send are deferred.
     Behaviour tests cover kept high-use bindings. There is a fallback for `C-i` arriving as
     Tab.
   - `space v`'s scope is shown in the prompt, with a counterexample to the length rule and
     options for the owner.
   - Selection filters follow the stale-edit rule: captured revision, one undo step, nothing
     applied on failure, stop or truncation.
   - Producers, queued messages and per-frame work are bounded separately. Latency is also
     measured from the pty master.
   - The `frizbee` version waits on a decision about the Rust minimum.
   - Each gate has its own acceptance list.
4. **Stage 10b: fixes from a code review of Stages 1–9, before Stage 11 (2026-11-19).** It
   has 43 findings in four groups, one commit and one regression test per fix. Several entries
   reached the plan cut off, and they and the reviewer's 10 Stage 10 findings come from the
   full list.

## Appendix D — Changes from revision 4

Made 2026-11-22 at the owner's request, during Stage 11b-2.

1. **A new Stage 13: a Neovim keymap preset beside Helix's**, after Stage 12 (owner: "after
   the plugin stage"). It turns STATUS's unscheduled feature request into a stage; its
   design, parity table and the default-preset decision come before it is built.
2. **Automatic LSP completion** (another STATUS request) was built during Stage 11b-2 at the
   owner's request (DECISIONS 085); it needs no stage of its own.
