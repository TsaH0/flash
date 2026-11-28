Updated: 2026-11-28. Stages 1–6 and 7a approved by the owner (6 and 7a
on 2026-11-17). Stage 7 is gated three times (owner decision
2026-11-17): 7a done, 7b done, 7c done; 7b and 7c await approval.
Stage 8 done on branch `stage-8`, awaiting approval. Stage 9 done on
branch `stage-9` (from `stage-8`), awaiting approval. Stage 10 done on
branch `stage-10` (from `stage-9`), awaiting approval. Stage 10b (review
fixes) done on branch `stage-10b` (from `stage-10`), awaiting approval.
Stage 11a (keymap correctness, line numbers) approved by the owner
(2026-11-21), branch `stage-11a` (from `stage-10b`). Stage 11b-1 (the
engine and the plain keys) approved by the owner (2026-11-21) at
`9e07f22`, branch `stage-11b`. Stage 11b-2 (objects and overlays)
approved by the owner (2026-11-22) at `c97c46d`, branch `stage-11b`;
automatic LSP completion (a feature request) was built alongside it.
Stage 11c (shell commands and pickers) is two gates (DECISIONS 091):
11c-1 (the shell runner) approved by the owner (2026-11-27) at
`c6b62e9`, branch `stage-11c`, with the `/dev/tty` limitation accepted
(DECISIONS 102); 11c-2 (the pickers) approved by the owner
(2026-11-27) at `57245fe`, same branch (DECISIONS 114).

## Completed and tested

- **Workspace** (`Cargo.toml`, `crates/flash-core`, `apps/flash`): builds
  offline; fmt and clippy clean with `-D warnings`.
- **`Text`** (`crates/flash-core/src/text/mod.rs`): validated byte-offset API
  over crop 0.4.3 (vendored with `Rope::chunk_at_byte`, DECISIONS 008);
  cursor-row line model; O(log n) allocation-free grapheme-boundary check and
  counted grapheme motion (`move_graphemes`); O(1) snapshots; `pub(crate)`
  mutators.
- **Reference model and property tests** (`text/reference.rs`,
  `text/proptests.rs`): random Unicode edit sequences including invalid
  offsets, run with default and tiny (`small-chunks`) rope leaves.
- **`ChangeSet`** (`crates/flash-core/src/changeset/`): canonical builder,
  `from_edits`, validate, atomic `pub(crate)` apply, invert, compose,
  `map_pos`/`map_sorted` with a documented policy (DECISIONS 009, 010);
  property tests against a String model; fuzz target
  (`crates/flash-core/fuzz`, nightly); benchmarks (`benches/changeset.rs`).
- **Selections** (`crates/flash-core/src/selection/`): `Range`, `Selection`
  normalised by the PLAN 2.5 merge rule, primary survives, per-endpoint
  mapping through a ChangeSet (DECISIONS 011).
- **Motions** (`motion/`, `width.rs`): grapheme, word, line start/end,
  vertical with goal column, document start/end; move and extend;
  `Text::graphemes` replaces crop's buggy iterator (DECISIONS 012).
- **Transactions** (`transaction/`): insert, delete, replace, backspace,
  delete forward over every range with deterministic collision rules;
  validate-first atomic apply (DECISIONS 013); property-tested against a
  naive back-to-front model.
- **Walking skeleton** (`apps/flash`): `flash <file>`, raw-mode full-redraw
  frontend over the headless editor, multi-cursor, no save; in-process
  end-to-end latency bench driven by a trace.
- **Documents** (`crates/flash-core/src/document/`): `Document` with
  revision, bounded revision log (`map_from` for stale positions), path,
  line ending, and every view's selection; `Document::commit` is the only
  text mutator (DECISIONS 014, 015). `Transaction::apply` is crate-private.
- **Headless editor** (`editor/`): `Editor` with slotmap `DocumentId` /
  `ViewId`, views, focus, scrolling; `Editor::handle(Event) -> Effects` on
  raw input; temporary key map in `editor/keys.rs` (Stage 7 deletes it).
- **Traces** (`trace.rs`): JSON Lines record/replay of raw input
  (DECISIONS 016); `FLASH_TRACE=<file>` records, `flash --replay <trace>`
  replays headless and prints latency.
- **Standing benchmark** (`benches/document.rs`): N views × 10k
  selections, one edit, full commit (with history), and its undo.
- **History** (`document/history.rs`): branching undo tree per document;
  forward and inverse change sets, selections before and after, times;
  `undo`, `redo`, `goto` through the commit path; typing grouped by
  composition until a pause, motion, paste, undo, or checkpoint; time is
  an input (`Editor::handle_at`, trace `t_ns`) so replay groups exactly;
  chunked node storage; no cap (DECISIONS 017–019). Temporary keys
  Alt+Z / Alt+Y since Stage 6. Memory per node in `benches/history.rs`.
- **Benchmarks** (`benches/text.rs`, `benches/latency.rs`): Criterion suite
  plus per-operation p50/p95/p99/max and allocation counts on deterministic
  fixtures. Results in `bench/results/`. Interactive skeleton latency (real
  terminal, read → flush): p99 758 µs over 199 events.

- **Files** (`crates/flash-core/src/file/`): streaming load (invalid
  UTF-8 refused, BOM, dominant line ending, size/mtime/hash); atomic save
  over the resolved target, in place behind a backup for hard links or
  ownership, conflict check; failures leave the original (DECISIONS 021).
- **Terminal editor** (`crates/flash-term`, `apps/flash`): renderer with
  horizontal scroll, tabs, per-cluster width and re-sync, prompt and
  status line; terminal guard restored on exit, error, panic, signals,
  and around Ctrl+Z suspend; input and signal threads, one channel, 8 ms
  drain; save/open/quit prompts, register and OSC 52 clipboard; requests
  keep the core free of I/O (DECISIONS 020–024). Undo is Alt+Z, redo
  Alt+Y / Alt+Shift+Z (owner decision 2026-11-16). pty tests, including a
  `FLASH_TRACE` session recorded and replayed.
- **Column checkpoints** (`editor/column.rs`): the head's column without
  walking long lines (DECISIONS 025). Interactive latency through a pty:
  p99 475 µs.

- **Commands, keymaps, modes, options, config** (Stage 7a,
  `crates/flash-core/src/editor/`): named, owned commands run without
  keys; event hooks delivered in bounded batches; layered keymaps
  compiled into a trie per mode, allocation-free resolution; normal,
  insert, extend, prompt and question modes with a one-grapheme block
  cursor (PLAN 2.5); typed options resolved view → document → global →
  default; the default keymap is `default-config.toml`, applied like a
  user's `~/.config/flash/config.toml` (`--config`, `:config-reload`);
  regex selection commands over the rope (`crate::search`). No key is
  hard-coded (DECISIONS 026–032).

- **Stage 7b** (2026-11-17, [stage-7b.md](stages/stage-7b.md), DECISIONS
  033–043): carried fixes (search across chunk boundaries, undo groups
  bounded by size, hook kinds, kitty keyboard flag, read-time events,
  saves and opens on an I/O thread, idle-mode benches and frame bytes);
  the display-line layout cache (`flash_core::layout`, replacing the
  line anchor); soft wrap (`soft-wrap`, `g j`/`g k`); incremental search
  (`/ ? n N *`, `:noh`), replace (`:s`, `:%s`), large documents searched
  on a thread.

- **Stage 7c** (2026-11-17, [stage-7c.md](stages/stage-7c.md), DECISIONS
  044–048): the cell grid composing split views (`split`, `vsplit`,
  `only`, `next-tile`), separators and the status line, written cell by
  cell (`FLASH_RENDER=full|rows|cells`, default cells); themes; cells
  per frame counted; `status-latency` option (off); the main thread polls
  the terminal and a wake pipe instead of an input thread
  (`FLASH_INPUT=thread` keeps it). Interactive frames are 65 bytes p50
  (7b: 558). The twelve Stage 7 review findings are fixed, each with a
  regression test (stage-7c.md C.3). An independent architecture review
  ([reviews/stage-7c-architecture-review.md](reviews/stage-7c-architecture-review.md))
  found nine more (wrong save-as overwrite target, stale sibling splits,
  disputed-cluster overdraw, new-file line endings, input starvation,
  unbounded timings, invalid search accepted, toolchain minimums, backup
  durability); all fixed (stage-7c.md C.4, DECISIONS 049–053). A
  follow-up review ([reviews/stage-7c-follow-up-review.md](reviews/stage-7c-follow-up-review.md))
  found three remaining groups (views stale after named commands and
  hook edits, `:wq` after failed or cancelled saves, very long clusters
  past the wrap guard); fixed (stage-7c.md C.5, DECISIONS 054).

- **Stage 8** (2026-11-17, [stage-8.md](stages/stage-8.md), DECISIONS
  055–056, branch `stage-8`): markers (`crate::marker`) with per-end
  gravity, collapse or invalidate, namespaces, owners, opaque data, and
  bulk clear, mapped on every commit by a chunked store with per-chunk
  offsets (Phase B; 27 µs per commit at 100k markers, Phase A 1.7 ms);
  decorations drawn in a theme scope; `mark`, `mark-clear`. Review
  finding G.7 (decorations collected to a long line's end every frame)
  fixed on `stage-8` (`4eef5ff`).

- **Stage 9** (2026-11-18, [stage-9.md](stages/stage-9.md), DECISIONS
  057–059, branch `stage-9`): Tree-sitter highlighting off the main
  thread. `flash-syntax` (new crate; Rust, TOML, JSON, C, Python, pinned
  for Rust 1.85) parses from rope chunks incrementally and runs highlight
  queries per window on a worker with one latest-wins slot per
  document; edit points are recorded at commit; a per-document span
  cache is mapped through every commit; stale results are mapped
  forward through the revision log or dropped; detection by extension
  and first line, `syntax` and `syntax-max-bytes` (8 MiB) options,
  `:language`. pty p99 with highlighting 240–270 µs.

- **Stage 10** (2026-11-19, [stage-10.md](stages/stage-10.md), DECISIONS
  061–063, branch `stage-10`): an opt-in LSP client (`lsp = true`;
  rust-analyzer defined in the defaults). `flash-lsp` (new crate, no new
  dependency) runs servers on a manager thread with reader and writer
  threads per process: framing, JSON-RPC, UTF-8/UTF-16 converted per
  line off the main thread, each commit sent as `contentChanges` last
  first. After the owner's review (stage-10.md G.2) the manager owns
  backpressure and session state: the main thread never blocks (an
  inbox; syncs merge per document), anything that did not fit a writer
  is resent by itself, `initialize` is validated and has a deadline, a
  session's end reaches the editor at once, sync None/Full/Incremental
  is honoured, and replaced or timed-out calls are cancelled. Timeouts,
  restart with backoff as a new session, shutdown with a kill. In the
  core:
  diagnostics as markers (`diagnostic.<severity>`, the message on the
  status line), `g d` definition, `space k` hover and insert `C-space`
  completion in a popup (filtered by the typed word), every reply
  dropped unless its session, revision (and for hover and completion,
  focus and cursor) still match. pty p99 with a server attached
  0.26–0.36 ms; a rust-analyzer pty test (diagnostic, hover, definition,
  completion accepted and saved) runs here; on this workspace
  rust-analyzer answers in 0–76 ms.

- **Stage 10b** (2026-11-19 to 2026-11-21, [stage-10b.md](stages/stage-10b.md),
  DECISIONS 065–068, branch `stage-10b`): the 43 findings of the code
  review of Stages 1–9 and the 10 of Stage 10. Each was fixed with a
  regression test that failed first, or recorded as not a bug (C4) or as
  deferred (S2b lone CR, #9 FIFO race, C3 Ctrl+C during the exit wait,
  #12 binding Super). Includes hang-up exit, saves near `NAME_MAX` and in
  read-only directories, overlapping saves, worker panics, `:set` across
  reloads, LSP URI matching, CRLF edits, save-as and reload reattach,
  manager shutdown, writer backpressure, and failed servers. The owner's
  review of the branch (2026-11-21) found five more (R1–R5: an in-place
  save racing a replacement, syntax windows after a tab-width change, an
  owed didClose, a language change, sibling no-op branches); all fixed.
  Its second review found three more (R6: in-place save races; R7:
  replies across a same-session reattach; R8: calls ahead of owed
  closes); all fixed. Its third found two (R9: the atomic save's
  rename race; R10: a late publish across a same-URI reopen); fixed.
  Its fourth found two edge cases (R11: a symlink retargeted mid-save;
  R12: a stale publish swallowing a fresh one); fixed.

- **Stage 11a** (2026-11-21, [stage-11a.md](stages/stage-11a.md),
  DECISIONS 069–070, branch `stage-11a`): Helix 25.07.1's word keys
  (`w b e W B E`) in normal and extend mode from one grapheme-aware
  scanner ported from Helix (`motion/word.rs`, MPL-2.0; new dependency
  `unicode-general-category` 1.1.0); insert `C-left`/`C-right` on
  insertion points; focus changes drop pending keys and the count; the
  `line-numbers` option (off, absolute, relative) with one text width
  for layout, scrolling, syntax windows and rendering, hidden under 8
  text columns. Key p99 with relative numbers 0.25–0.27 ms.

- **Stage 11b-1** (2026-11-21, [stage-11b-1.md](stages/stage-11b-1.md),
  DECISIONS 072–078, branch `stage-11b`): Helix 25.07.1's plain keys, all
  499 S/E/P/F rows of gate `11b-1` bound and claimed by behaviour tests
  (`editor::parity_tests`): pending input (`f t F T r`), registers and
  Helix's paste, goto and visual rows, view mode `z` and sticky `Z`,
  edits and history, `space v`, windows and `g f`/`C-w f`, macros (`Q`,
  `q`; a replay is one undo step per document, unlike Helix), the
  jumplist (`C-o C-i tab C-s`). Daily-key removals: `C-s` save, `C-q`
  quit, `C-o` open, `A-z`/`A-y` undo (use `:w`, `:q`, `:o`, `u`/`U`).
  The 30-entry bug backlog is fixed (DECISIONS 077). Key p99 250–268 µs.

- **Stage 11b-2** (2026-11-21 to 2026-11-22, [stage-11b-2.md](stages/stage-11b-2.md),
  DECISIONS 079–084, branch `stage-11b`): all 61 rows of gate `11b-2`
  bound and claimed; the table test holds both gates. Text objects with
  the owner's seek rule (`m i`, `m a`), `m m`, `[ p`/`] p`; surround
  (`m s`, `m r`, `m d`); tree-sitter objects and `[`/`]` jumps through the
  syntax worker; jump labels (`g w`, `ret`); comment toggles (`C-c`,
  `space c`, `space A-c`; normal `C-c` no longer copies) with
  `[languages.<name>] comment-token`; diagnostic jumps (`] d [ d ] D
  [ D`); the owner's `X` and `V`. Review fixes: four jump-label bugs
  (paste, outside selection change, empty prefix, hidden words) and a
  comment-toggle panic on wide chars. The owner's review of the gate
  (`8fb3eda`) found seven more (two High: `m r` after a paste, a late
  completion in normal mode), a quadratic bracket seek and a pre-11b-2
  soft-wrap cache bug (CR becoming CRLF); all fixed with failing-first
  tests (DECISIONS 087). Its second review (`411cae1`) found five more
  (two High: a completion over the save question, `m r` after a
  definition jump); all fixed (DECISIONS 088). Its third (`c084354`)
  found four (select-mode `X`, counts past the end, two label cases); all
  fixed (DECISIONS 089). The independent fresh-context review
  (`879ec5b`) found five (two Medium: highlights lost under an object
  job, `g w` on long lines; one pre-existing grapheme-boundary bug at
  chunk starts); all fixed (DECISIONS 090). Approved by the owner
  (2026-11-22) at `c97c46d`.
- **Stage 11c-1** (2026-11-22, [stage-11c-1.md](stages/stage-11c-1.md),
  DECISIONS 092–096, branch `stage-11c`): all 16 rows of gate `11c-1`
  are bound and claimed, and the table test holds all three gates.
  - `space x` runs a command with `sh -c` into `*compilation*`, a
    read-only pane below. Output is capped at 16 MiB, and a finish line
    shows the elapsed time.
  - In that pane, `ret` opens the error on the cursor's line, `R` runs
    the command again and `C-c` stops the run (its process group, SIGKILL
    after 2 s).
  - `] q` / `[ q` go to the next or previous error across files.
  - The selection filters `| A-| ! A-! $` use the stale-edit rule; a
    filter edit is one undo step, and `esc` / `:filter-stop` stop the
    focused document's filter.
  - The gate's fix (DECISIONS 096): takes stay off key frames, error
    markers are appended, and each error line costs less. Before it a
    flood took the key p99 to 51–69 ms.
  - Real pty, 1 MB fixture as Rust: the log's key p99 is 333–579 µs with
    no command, a flood, a `yes` flood or a hang. The keys' overlap with
    the output is counted in the log.
  - Approved by the owner (2026-11-27) at `c6b62e9`, after the audit
    and review commits on the same branch; the shared-terminal
    limitation (a command that opens `/dev/tty`) accepted as is
    (DECISIONS 102).
- **Stage 11c-2** (2026-11-27, [stage-11c-2.md](stages/stage-11c-2.md),
  DECISIONS 103–113, branch `stage-11c`): all 24 rows of gate `11c-2`
  are bound and claimed, and the table test holds all four gates.
  - Pickers over the editor (query, list, preview at 74 columns):
    `space f`/`F` files (Helix's walk rules), `b` buffers, `j` jumps,
    `d`/`D` diagnostics, `?` commands, `'` the last picker, `s`/`S`
    symbols, `g r` references, `/` global search (regex, smart case,
    open documents from memory).
  - Ranking (frizbee), the walk, global search and previews run on one
    picker worker, off the main loop, with one wake queued at most and
    at most 8,192 items taken a frame.
  - `ret` never opens a row of an older query and is not lost before
    results arrive (DECISIONS 105, 108, 110).
  - Real pty, every measured answer while the 100,000-file walk was listing;
    command output measured across the run: the log's key p99 is 730–1 428 µs; write-to-screen
    p99 0.7–2.3 ms.
  - The owner reviewed each task; all findings fixed (DECISIONS 105,
    108, 110, 112). The final branch-wide pass corrected the benchmark
    (it had not overlapped most keys with the stream or a walk).
  - Approved by the owner (2026-11-27) at `57245fe` (DECISIONS 114).
    The benchmark bounds the file picker under compile load, not global
    search reading a very large file (a follow-up, below).
- **Automatic LSP completion** (2026-11-22, DECISIONS 085):
  `auto-completion = true` (and `auto-completion-delay-ms`, 250) asks
  after a typing pause in insert mode; the core takes time as an input
  (`Editor::deadline`, `tick_at`), so replays match.

**Highlighting follow-up:** Fixed C and Python function names appearing as
plain variables: the generic `@variable` capture now yields to a more
specific capture on the same bytes. Regression tests check both function
names and ordinary parameters. C++ source and header extensions now select `cpp` automatically
(including `.C`; `.c` and ambiguous `.h` remain C). For now `cpp` uses
the bundled C parser, so C++-specific syntax is only partially highlighted.

## Implemented but not fully verified

- Stage 3 had no independent fresh-context review; the owner approved it
  without one (2026-11-15). The implementer's adversarial pass is in
  [stage-3.md](stages/stage-3.md) section G.
- Stages 4 and 5 have no independent fresh-context review; the owner
  approved both without one (2026-11-16). The implementer's reviews are
  in [stage-4.md](stages/stage-4.md) and [stage-5.md](stages/stage-5.md)
  section G.
- Stages 6 and 7a have no independent fresh-context review; the
  implementer's reviews are in [stage-6.md](stages/stage-6.md) and
  [stage-7a.md](stages/stage-7a.md) section G. The owner approved both
  without one (2026-11-17).
- Interactive latency after 7a is higher than the Stage 6 run while the
  in-process benches are not; not explained (stage-7a.md F). Stage 7b
  (DECISIONS 039) attributes most of the gap to the idle pause between
  keys.
- Stage 7b has no independent fresh-context review of its own; the
  architecture review of the 7c tree covered the code it delivered.
  Implementer's reviews: [stage-7b.md](stages/stage-7b.md) and
  [stage-7c.md](stages/stage-7c.md) section G.
- Declared toolchain minimums (1.85 build, 1.88 tests) are not built
  here; 1.90.0 builds every target (DECISIONS 053). No CI.
- Stage 9's idle-mode and pty comparisons are confounded by CPU power
  states (a busy worker keeps the core awake, so highlighted runs measure
  faster); absolute numbers are within budget (stage-9.md F).
- Stage 10: the owner's review (stage-10.md G.2) is fixed; no
  fresh-context review has re-checked the fixes. Through the app, the
  pty tests cover a diagnostics flood, a hung server at quit, and
  completion; crashes, restarts and late answers are tested against
  the transport only (stage-10.md G.1 #8). On the 1 MB fixture
  rust-analyzer itself takes 30–100 s per hover and then exits; the
  editor's 10 s timeout fires first (stage-10.md F).
- The 1.85 build minimum is not compiled here: the let-chains that broke
  it (Stages 9 and 10) are removed, and no 1.85 toolchain or CI exists
  (DECISIONS 053, amended).
- Save durability is argued from operation order, not tested by crash
  or power-loss experiments (DECISIONS 052).
- File ownership preservation (`fchown`) is tested only by simulation
  (needs root).

## In progress


- Stages 7b and 7c: complete, awaiting the owner's approval; committed
  on `main` as `191ebb6`.
- Stages 8 and 9: independent reviews ran 2026-11-18 (owner-authorized);
  every finding is fixed with its failing test (stage-8.md G.2,
  stage-9.md G.2), as are four highlighting bugs the owner reproduced.
  The owner kept the 8 MiB cap and deferred new grammars. Fixes are on
  `stage-9`. Awaiting the owner's approval of Stages 8 and 9.
- Owner keymap change landed separately (`484aa35`, DECISIONS 060).
- Stage 10 (LSP): the owner's review (2026-11-19) held approval; all
  its findings are fixed on `stage-10` (stage-10.md G.2). Awaiting the
  owner's approval.
- Stage 10b: done, awaiting the owner's approval. Its independent
  adversarial review (gate step 3) has not run: it waits for the
  owner's explicit go-ahead.
- Owner decision requested (stage-7c.md I): the grid costs 2–3× the 7b
  renderer's CPU per frame (render stage p50 95–106 → 229–264 µs, same
  day) for 8.6× fewer bytes; keep it, or make the grid cheaper.

## Editing correctness and latency

Baseline: single local release samples of `Editor::run_named` on already-open
text at `7863e0b`. After the fixes below, medians of 31 release calls (fresh
editor per call, setup excluded) were 3.27 / 2.96 / 3.51 µs for unindent at
1k / 10k / 100k lines, and 0.78 µs for single-cursor alignment at both
100 KB and 1 MB. These are command timings, not PTY or key-to-photon p99.
Commits after the base: line count `6186183`, increment `54b8715`, layout
sync `4dda440`, option check `0be6b35`, indent/unindent `6cd0e74`, join
`da4a145`, align `9a6b18d`, completion edits and prefix `0e13262`,
highlight fallback `8ab5ab8`, C++ detection `ccfa543`, benches `52fbc3c`.

- [x] **Single-line unindent no longer scans unrelated lines.** Previously, in
  `crates/flash-core/src/editor/builtin/edit.rs`, `unindent` called
  `indent_unit` to detect tabs anywhere in the document, then discarded
  the unit and used only the configured width. Unindenting the first
  line of repeated `"    x\n"` took 0.25 ms at 1k lines, 3.1 ms at
  10k and 21 ms at 100k. `<` now reads the view's tab width directly.
- [x] `>` detects indent style by scanning line starts in borrowed rope
  chunks and skipping continuations of long lines via the line index. It
  still sees a leading tab anywhere in the current text. Indenting the first
  line of repeated `"    x\n"` at 10 / 1k / 100k lines fell from 5.36 µs /
  86.6 µs / 12.89 ms to 3.65 µs / 5.78 µs / 109 µs (local Criterion
  command timings, no render). Reproduce: `cargo bench -p flash-core
  --features internals --bench text -- indent_first_line`.
- [x] **Aligning one row skips line layout.** In the old code in the same
  file, `align` builds an `AlignRow` with an owned string per grapheme;
  `column` then walks from the start for each query. With one cursor at
  byte zero and nothing to align, `align-selections` took 14 ms on a
  100 KB ASCII line and 55 ms on a 1 MB line. Sorted selection endpoints
  now identify a single-row no-op before allocating an `AlignRow`.
- [x] Multi-row alignment borrows graphemes and stops at the cluster containing
  or ending at each row's last head. Aligning two `=` signs near line starts,
  with 64 / 100,000 trailing ASCII bytes per line, fell from 24.4 µs / 19.4 ms
  to 8.26 µs / 13.8 µs (local command benchmark, excluding rendering).
  Reproduce: `cargo bench -p flash-core --features internals --bench text -- align_two_rows`.
- [x] **Large unindent counts saturate.** `unindent` previously multiplied
  the accepted count by tab width without checking overflow. On the
  64-bit release build, count 2^63 with default width 4 changed
  `"    x"` to `"   x"`, not `"x"`. Regression: `unindent_with_a_huge_count_removes_all_leading_whitespace`.
- [x] **Increment no longer inserts an underscore immediately after the sign.**
  Reproduced in `crates/flash-core/src/increment.rs`:
  `increment("-1_000", 1)` returned `"-_999"`, not `"-999"`.
  Separator restoration now excludes the prefix even when shrinking;
  `test_increment_with_separators` covers growing and shrinking.
- [ ] **A stale search can delay the current result** (architecture
  risk, not timed). In `apps/flash/src/searcher.rs`, `submit` replaces
  a *queued* job, but the sole worker must finish the running search
  before taking the latest pattern. On a large document, refine a
  pattern during a full scan; measure last key to **correct result**,
  not just first redraw. Use that delay to decide whether running
  searches need cooperative cancellation.

## External audit reconciliation (base: `7863e0b`)

### Correctness

The following fixes **predate this reconciliation**. Commits include the
implementation and regression evidence; the review's line numbers are stale.

| Status | Finding | Fix |
|---|---|---|
| Done | Wake-pipe hangup spins instead of closing | `8f660ab` |
| Done | Deferred saves lost on exit | `4050c15` |
| Done | Syntax job merge carries stale windows or object offsets | `ac149dc` |
| Done | Symlink identity and `file://localhost` path handling | `81ab16d` |
| Done | LSP server-request replies lost under backpressure | `c7e330d` |
| Done | Invalid incoming diagnostic range destroys valid diagnostics | `c4c54d3` |
| Done | Untracked append desynchronizes history | `33f0f83` |
| Done | Background traffic starves completion; ambiguous prefix never fires | `e5894bc`, `36e5d28` |
| Done | Equal-range highlight tie; empty-range replacement mapping | `acfe9f6`, `f2bc6eb` |
| Done | Multi-step history jump maps sibling views/log inconsistently | `a7b0a92` |
| Done | Stale `:wq` on close; size stale after resume | `8b2e397`, `a1fe471`; failed saves also clear the latch in `Editor::saved_node`'s completion path |
| Done | Inverted search ranges; wrong column lookup while wrapped | `7377fa4`, `15fec99` |
| Done | Invisible empty diagnostics; oversized LSP position wraps | `b5673dd`, `19e3623` |

- **By design, not fixed:** objects ending at EOF are refused for Helix
  parity (DECISIONS, Stage 11b-2; `an_object_ending_at_the_text_end_is_refused`).
  Allowing the final function without a newline is a behavior change.
- **Not reproducible through the option API:** `syntax-max-bytes` has minimum
  zero; `values_parse_format_and_validate` checks that `-1` is rejected.
- [x] **Comment-aware multi-selection join:** the reported `InvalidEdit`
  did not reproduce with normalized selections. Disjoint byte selections
  can request the same newline when they start on the same line; `J` and
  `Alt-J` now combine those requests before generating edits rather than
  sorting and deduplicating them afterwards. Regression:
  `join_overlapping_line_requests_once_with_comment_context` (CRLF, mixed
  comment tokens, reverse selection, selected spaces and undo).

- [x] LSP completions with auto-import edits now apply the symbol and its import together; one undo restores both. Server trigger characters and large response processing remain [open follow-ups](reviews/lsp-completion-follow-ups.md).

### Performance: resolved and outstanding

- [x] Completion prefix lookup scans borrowed rope chunks backwards instead
  of copying the entire line up to the cursor. For a short identifier after
  64 B / 16 KiB / 1 MB of unrelated text, local Criterion estimates fell
  from 132 ns / 837 ns / 77.7 µs to 18 ns / 23 ns / 34 ns. These measure
  lookup only, not time to open a popup. Reproduce with
  `cargo bench -p flash-core --features internals --bench text -- completion_prefix`.

- [x] Syntax edit points use the line index (`f03f68f`); highlight and object
  queries honor cancellation (`319b701`).
- [x] Downward movement on a long wrapped line avoids laying out to EOF
  (`7863e0b`). Layout sync now skips rewriting every retained mark when
  its line start did not move. Shifted lines still need the loop.
- [x] Cursor-row count now reads LF count from crop's root summary, including
  the empty row after a trailing newline. See the indent and align fixes above.
- [x] Fat LTO and one release codegen unit already enabled (`4921d9f`).
  Unwinding is intentional for worker panic recovery. Alternative allocators
  and claimed percentage improvements need workload measurements.
- [x] **Typing/history:** merging one more ASCII byte into a contiguous insert
  of 1 / 64 / 1,024 / 16,384 bytes took 165 / 227 / 271 / 463 ns locally
  (one public `invert` plus forward and inverse `compose`; not whole-key latency).
  Reproduce: `cargo bench -p flash-core --features internals --bench changeset -- typing_merge`.
- [ ] Measure multi-cursor groups before considering deferred composition;
  the contiguous single-cursor measurements alone don't justify a rewrite.
  History-cap deferral remains open.
- [x] **Byte chunks seek once** (`9170915`): ranges with more than 4 KiB
  past the first chunk walk one slice iterator (whole large fixture
  5.43 -> 0.62 ms); short node reads keep a lookup per chunk.
- [ ] **Rope traversal:** `line_range` still makes three or four
  descents; grapheme iteration already reuses its chunk within a leaf.
- [ ] **Markers:** benchmark mapping, overlap queries, removal/rebuild and
  sparse chunk occupancy before changing the index.
- [ ] **UI loop:** measured per-message request handling under PTY
  bursts (`bench/pty_burst.py`, `bench/results/audit-pty-burst.jsonl`;
  the latency log's frames now record `requests`, `take_requests` and
  `frame_keys`). 25 000-line Rust file, release build, 32 keys per write:
  - Typing burst, one 32-key frame: `handle_requests` 90–230 µs, about
    half in `take_requests` (a syntax job built per key), against about
    160 µs of commands and 390–510 µs of layout. Spaced typing: about
    5 µs per key against a 20 µs command and 85 µs of layout.
  - Motion burst (`jk`, no edits): 15–22 µs per 32-key frame, about
    0.5 µs per drained message with nothing to find, against 160–240 µs
    of layout. Dirty-document tracking could save at most that.
  - So the cost that shows is the per-key syntax job in typing bursts,
    which dirty tracking would not remove. **Done (DECISIONS 117):** syntax
    jobs are built once a frame, before drawing; other requests still go
    out after each message. Same benchmark, three runs each, request
    handling per frame p99 128–230 µs → 17–40 µs (`take_requests` p99
    70–123 → 8–17 µs). Not measured yet: the 8 ms drain budget,
    readiness polls and the blocking flush.
- [x] **Shell runner, measured and left:** `sh -c` with a process group,
  piped and `current_dir` spawns in 0.11–0.19 ms p50, 0.36–0.43 ms p99
  (std's posix_spawn, the same with 1 GiB of parent memory); a thread
  start is 12 µs. That is the UI-thread cost of `space x`, once per
  command, and the longest a filter's control lock is held across a
  spawn. A recompile after a stop still starts `STOP_GRACE` (2 s) later:
  ruling T2-a holds the zombie shell so the group can still be killed,
  and while it is held `kill(-pgid, 0)` succeeds even if the group has
  no other member, so reaping early needs another emptiness test (a
  `/proc` scan, or a subreaper). The owner's call.
- [x] **LSP lone CRs** (`a54db70`): the client's flag latched on at any
  inserted CR (Enter in a CRLF file), after which each position of the
  document was converted from the start (0.22 µs vs 0.41 ms near the end
  of 30 000 lines). It now keeps an exact count, updated from each
  change's edited windows. A definition scans only to its line's end.
- [x] **LSP:** commits caught up together share didChange frames
  (`2b8eb7a`), split between commits at a 1 MiB encoded budget
  (`b31869e`, review: one unbounded frame of 72 MiB disconnected the
  server); a reader moves diagnostics into the shared map instead of
  deep-copying them under its lock. An auto-import column past its line
  clamps instead of dropping the item (`1034074`).
- [x] **LSP position metadata with the snapshot** (DECISIONS 101): the
  document keeps its exact lone-CR count (counted at load, updated per
  commit from edited bytes; nothing read for a text without CRs), and
  attach, sync and each change carry it. Definition jumps no longer scan
  on the UI thread; the manager no longer reconstructs the count.

**Audit pasted 2026-11-27 (branch `audit-2026-11-27`, DECISIONS 115–118):**

- [x] Picker previews refuse FIFOs, devices and sockets without opening
  them (`2d3cc0d`).
- [x] Global search reads are stoppable between 64 KiB reads, end at a
  NUL, skip hashing; a stat per walked file only while documents are
  open; a result copies at most 256 bytes of its line (`2d3cc0d`).
- [x] Picker and status line look (`e6b96a0`, DECISIONS 116).
- [x] Syntax jobs once a frame (`8ad3fe7`, DECISIONS 117).
- [x] Completion replies matched before decoding (DECISIONS 118).
- [x] Registries that reuse freed slots, and the other plugin-API gaps:
  Stage 12a (DECISIONS 122–127).
- [ ] Not done, need a plan or the owner's call: `Copy` grid cells (the
  7c trade-off above), a printable-ASCII layout fast path for long
  lines, LSP trigger characters, stopping an in-flight document search,
  syntax colors in previews, undercurl diagnostics.

**GUI proposals, not terminal bugs:** pixel metrics, pointer/IME/clipboard
events, per-view damage and alpha/underline themes are frontend-boundary work.
On-demand presentation and frame pacing, cached ASCII/full shaping, and an
instanced GPU renderer are design candidates; no GPU or key-to-photon targets
have been verified by the PTY measurements.

## Planned

- Stage 11 (owner request 2026-11-19, PLAN.md revision 4): Helix's
  default keymap with the owner's exceptions, line numbers, the keymap
  fixes a review reproduced on `stage-10`, shell commands and pickers;
  gated as 11a, 11b, 11c. 11a approved (2026-11-21); 11b next, its
  design and parity table approved before it is built.
- Follow-up from 11c-2 (DECISIONS 114): global search loads each file
  whole and cannot stop during that load, so a very large file holds
  the picker worker until it is read; a size cap, or searching in
  pieces with the stop flag between them.
- Stage 12 (was 11): Luau scripting and plugins, as in [PLAN.md](PLAN.md).
  Plan approved 2026-11-28 (DECISIONS 122–131). **12a (the plugin-ready
  core) approved by the owner (2026-11-28) at `1862fe7`** (DECISIONS 133)
  (`docs/stages/stage-12a.md`): owners, slot-reusing registries, owned
  option kinds, revision-checked proposals, per-view plugin state, owned
  pending work. **12b (`flash-plugin`, the Luau measurement, the Stage 13
  gate) approved by the owner (2026-11-29) at `95b4071`**
  (`docs/stages/stage-12b.md`; DECISIONS 134–136): the gate failed G1 and
  G2, and the owner accepted its recommendation, so Stage 13's operators
  and `.` are native. **12c (the script API, command overrides, the plugin
  lifecycle commands, the init script `init.luau`, the limits as options,
  the `lines` demonstration mode, the out-of-process note) done, awaiting
  the owner's approval** (`docs/stages/stage-12c.md`; DECISIONS 137–149;
  plan `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`). The
  standing benchmark's hook cost is about twice 12b's, because of the
  per-event tables (Q9); the report lists the options. The final review
  closed a sandbox hole (plugins reaching files through Flash's commands;
  DECISIONS 150). Approving 12c closes Stage 12.
- Stage 13 (owner request 2026-11-22, PLAN revision 5): a Neovim keymap
  preset beside Helix's, after Stage 12; design and parity table approved
  before it is built.

## Feature requests

- [ ] **Native Neovim bindings by default (scheduled: Stage 13, after
  plugins; owner 2026-11-22, PLAN revision 5).** Built as a preset beside
  Helix's; which preset is the default is decided before its design. Make the Vim
  preset the default for new installations and match stock Neovim
  (`nvim --clean`), including command behavior, not just key names.
  Cover Normal, Insert, Replace, Visual (character, line, and block),
  Operator-pending, and Command-line modes; track unsupported commands
  explicitly in a parity table. Keep the Helix preset opt-in. Keep personal
  overrides and plugin workflows separate from the default; see the
  [Neovim config audit](neovim-config-audit.md).
  Include native Neovim 0.13 multicursor parity in the Vim preset (see
  `:help multicursor`): Normal `Q` toggles a cursor, Visual `Q` adds one
  per selected line, `q=` toggles follow mode, and `zq{motion}` places
  cursors by motion (`zqgn` at every search match). Match the companion
  commands too: `gQ` restores cursors, `[C` / `]C` navigate them,
  `Ctrl-L` clears them, `g Ctrl-A` numbers them, and `Ctrl`+left-click
  toggles a cursor at the clicked position.
- [x] **Automatic LSP completion (done 2026-11-22, DECISIONS 085;
  trigger characters such as `.` not yet: flash-lsp does not keep them).** Add a global
  `[options]` setting such as `auto-completion = true` so users can opt in
  once and get the completion menu after a brief typing pause in insert
  mode whenever a language server is active. Keep automatic completion
  off unless enabled, and keep `Ctrl+Space` and `Ctrl+X` working either
  way. Debounce requests and discard stale replies when the text,
  cursor, or focused pane changes (see [DECISIONS 062](DECISIONS.md#062--lsp-replies-one-outstanding-call-session-revision-focus-and-cursor-must-still-match-nothing-is-remapped)).
- [ ] **Faster long-line navigation and redraws (unscheduled).** Start
  with a column lookup fast path for unwrapped printable ASCII lines;
  keep the existing layout path for tabs, Unicode, and wrapping. In
  a same-machine release PTY test, `End` after an edit near the start
  of a 100 KB line took 9.3 ms in Flash vs. 5.9 ms in Neovim; on a
  1 MB line it took 37.6 ms vs. 20.0 ms (median of three runs, to first
  output). Re-run both cases before and after the change. Next, measure
  key-driven frames separately from background redraws before trying to
  coalesce them; don't delay the first key-driven frame. Profile larger
  terminals and splits before trying to reuse unchanged grid rows
  (DECISIONS 040, 044).

## Deferred

- UTF-16 metric: decided in Stage 10, not enabled: positions are
  converted one line at a time on the LSP thread (DECISIONS 061).
- History cap: none until measurements or the Stage 7 option registry
  ask for one (DECISIONS 019).
- A jump along a huge single line (End after an edit split or shortened
  it) walks from the layout's last mark: O(distance), about 26 ms on
  1 MB (DECISIONS 040). Up/down on long lines use the layout's marks.
- A cheaper grid (`Copy` cells, composing only changed rows): pending
  the owner's answer (DECISIONS 044).

## Known bugs (audit 2026-11-18)

Found by a line-by-line audit of the committed tree; the full test suite and
clippy pass, so none is covered by a regression test. Two are fixed by
Stage 10b and one on 2026-11-22, as marked.

- **Fixed 2026-11-22 (`944f311`, DECISIONS 086) — false save conflict for an equivalent path spelling**
  (`editor/commands.rs:125`, `save_snapshot`). The expected disk state is
  chosen with exact `PathBuf` equality (`d.path() == Some(path)`), but
  `file::save::check` (`file/save.rs:214`) treats `expected = None` plus an
  existing file as a `Conflict`. Editing `foo.txt` and running `:w ./foo.txt`
  (or `dir/../foo.txt`, absolute vs. relative, a symlink) therefore asks to
  overwrite the file that was open; declining loses the save. Fix: compare
  resolved paths (`file::save::resolve`) rather than the literal strings.
- **Fixed in Stage 10b (#5, `7598f7f`) — a late save conflict can replace an open prompt**
  (`editor/commands.rs:195`, `saved_node`). On `SaveError::Conflict` the
  Overwrite question is installed unconditionally; a conflict reported by the
  I/O worker while the user has a command-line or search prompt open clobbers
  that prompt and discards the typed input. Fix: defer the question until no
  prompt is open.
- **Fixed in Stage 10b (C12, `8833914`) — kitty keyboard flag desync on a write error**
  (`flash-term/src/terminal.rs:65`, `set_kitty_keyboard`). `KITTY_PUSHED` is
  swapped before `execute!(...)?`, so a failed write records a push/pop that
  never happened and `restore()` later emits an unmatched pop. Cosmetic
  terminal state only. Fix: update the atomic only after the write succeeds.
- **Test reliability — time-based syntax tests** (`flash-syntax/src/tests.rs`):
  `close_cancels_and_forgets` and `jobs_before_a_parse_finishes_are_coalesced`
  assert on wall-clock durations and a 50 ms sleep. They can be flaky under
  load; not a bug in shipped code.
- **Test reliability — a pty resize test under a full parallel run**
  (2026-11-22): `a_resize_back_to_the_same_size_redraws_everything`
  timed out once during `cargo test --workspace` and passed in 5 runs
  alone and 2 full pty-suite runs; not reproduced, not fixed.
- **Test reliability — pty tests under load** (2026-11-22,
  stage-11c-1.md):
  - `a_terminal_that_hangs_up_ends_the_editor` fails now and then under
    CPU load, at pre-11c and at 11c-1 alike (pre-existing; not fixed).
  - `ctrl_z_suspends_and_continuing_resumes` failed once under a full
    workspace run during 11c-1. It did not fail again in 279 runs at
    either commit; it is not a regression.
  - `a_signal_is_served_while_keys_keep_arriving` is still flaky
    (stage-10b.md).
