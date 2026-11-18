# Stage 9 — Background services, Tree-sitter, highlighting

Status: **complete; awaiting owner approval.** The owner reproduced
four highlighting bugs and authorized an independent review (2026-11-18);
both are in section G.2 and fixed. The implementer's review is section
G.1. Branch `stage-9`, from `stage-8` at `c39ae35` (Stage 8 plus its
review fix G.7). Design: `docs/superpowers/specs/2026-11-18-stage-9-design.md`
(approved 2026-11-18); plan: `docs/superpowers/plans/2026-11-18-stage-9-syntax.md`.

## A. Status

| Requirement (PLAN Stage 9) | State |
|---|---|
| Worker infrastructure: bounded latest-wins slot per document; results carry their revision; older results dropped | Done (`flash_syntax::SyntaxWorker`; `Editor::syntax_done`; DECISIONS 057, 058) |
| A small set of statically linked grammars; detection by extension and first line | Done: Rust, TOML, JSON, C, Python (`flash_syntax::languages`, `Editor::detect_language`) |
| `InputEdit`s computed on the main thread at commit time | Done (`syntax::edits_for`, recorded in `Document::commit`) |
| Parsing in a worker from rope chunks (`chunk_at_byte`), cancellation flag, old tree reused | Done (`Text::chunk_containing`; progress-callback cancel on close and shutdown) |
| Highlighting: visible range plus a margin; queries in the worker; main thread only reads the cache and shifts spans; unstyled until cached | Done (windows clamped around the first visible byte; `SpanCache` mapped per commit) |
| Stress: edit while `large` reparses; several revisions before one parse finishes; saturated queues | Done (section F; `typing_while_a_large_document_parses`, `jobs_before_a_parse_finishes_are_coalesced`) |
| Accept: source highlighted; stale parses never applied; p99 edit latency during background parsing recorded and within budget | Done: pty p99 240–270 µs with highlighting; hot loop p99 ≤ 403 µs in every case, including uncapped `large` |

Not in the PLAN, added from measurement: the `syntax-max-bytes` cap
(DECISIONS 059).

## B. Commits

| Commit | Subtask |
|---|---|
| `c39ae35` (on `stage-8`) | Stage 8 review finding G.7: decorations queried over the visible bytes only |
| `c67a15b` | Design |
| `109b339` | Plan |
| `3a1ff80` | 9.1 Languages, detection, edit points recorded at commit |
| `e170fb3` | 9.2 Span cache, syntax requests and results, scope style table |
| `9f742d0` | 9.3 `flash-syntax`: grammars, incremental parse from rope chunks, highlight spans, worker |
| `2c3b9d8` | 9.4 Highlights drawn, worker wired into the main loop, default syntax theme |
| `1b879c4` | `syntax-max-bytes`; edit points without slices; stress test and benchmarks |
| (this report) | 9.5 Report, decisions, status |

New dependencies (all pinned with `=`, all in the local cache, built
offline): tree-sitter 0.26.8, tree-sitter-language 0.1.7,
tree-sitter-rust 0.24.2, tree-sitter-toml-ng 0.7.0, tree-sitter-json
0.24.8, tree-sitter-c 0.24.2, tree-sitter-python 0.25.0,
streaming-iterator 0.1.9 (and, through them, `cc` 1.11 at build time and
`regex` 1.13, already in the tree). Reason: Tree-sitter parsing; versions
chosen because every newer tree-sitter or tree-sitter-language release
declares Rust 1.90, above the 1.85 build minimum (DECISIONS 053, 057).
Only `flash-syntax` and the app depend on them.

## C. Design

### C.1 Shape (DECISIONS 057)

```text
commit (main) ── edit points, span cache mapped
     │
take_requests ── SyntaxJob {doc, revision, language, edits, text snapshot, windows}
     │                                   │
main loop ── submit ──> flash-syntax worker: tree.edit + reparse from rope chunks,
     ^                                   highlight query per window, flatten
     └── Msg::Syntax(SyntaxDone) <───────┘
syntax_done: drop if stale, else map forward through the revision log, install
renderer: cached spans per drawn line, under decorations, search, selection
```

### C.2 Edit points (algorithm)

*Problem.* Tree-sitter applies a change's edits one after another, each
with byte offsets and `(row, column)` points before and after. Only the
committing thread has the old and new text cheaply.

*Method.* For group *i* of the change (old offset, bytes deleted, new
offset, bytes inserted): `start_byte` is the group's *new* offset (groups
before it are applied); the start point is two descents into the new
text (`line_of_offset`, `line_start`); the old end is the start advanced
over the deleted bytes of the old text, and the new end the start
advanced over the inserted bytes of the new text (one chunk lookup per
chunk; rows += `\n` count, column = bytes after the last `\n`).

*Why it is correct.* After groups `0..i`, every byte before group *i*
is new text and every byte from its old offset on is old text shifted
by the net change before it, so the group starts at its new offset, its
old extent is its deleted bytes, and the text before the start is the
new text's prefix. Checked against a naive model that applies groups to
a `String` one at a time (`edit_points_match_a_naive_model`, Unicode and
CRLF strategies, 4,096 cases).

*Complexity.* O(groups · log n + bytes deleted and inserted) per commit,
nothing without a language; a commit that would push the pending list
past 4,096 computes nothing and makes the next job a full parse.

*Corner cases.* CRLF (a lone `\r` is a column byte, as in the line
model); an offset between `\r` and `\n`; the text's end; empty inserts
and deletes; multi-byte text (columns are bytes).

### C.3 Span cache and stale results

Spans are sorted and disjoint, so mapping each start `After` and end
`Before` keeps them sorted and disjoint and never grows one at its
edges; a span whose bytes are deleted collapses and is dropped. A result
computed at revision R is installed only if R is newer than the
installed result's; when the document is at C > R, the starts and ends
are mapped through the revision log from R (two `map_from` calls, sorted
inputs), and the result is dropped if R left the log. This is "transform
stale results when safe" (PLAN 2.7): highlights are positions only.
Results for a closed document or another language are dropped.

### C.4 Highlight spans (algorithm)

Captures `(start, end, pattern, capture)` from one window are sorted by
start, then longest first, then pattern; a later capture of the same
node is dropped (first pattern wins); a stack of open captures assigns
each byte the innermost one, merging adjacent equal spans. O(c log c).
Tree nodes nest, so the stack is enough; a capture that would outlive
its parent is clamped (`flatten_innermost_wins_and_first_pattern_wins`).

### C.5 Worker

One thread; a map of unstarted jobs by document and an order queue.
`submit` merges into an unstarted job (`worker::merge`: edits
concatenated when the new job starts at the old one's revision, else a
full parse). `close` drops the job and the tree, and cancels the parse if
it is running. A parse is not cancelled for a newer revision: in the
stress run the first parse of a 2 MB file took longer than 2,000 commits,
and cancelling it each time would never have produced a result.

## D. Tests

New: core 9 (`syntax/tests.rs`) + 1 property test
(`syntax/proptests.rs`) + 15 editor cases (`editor/syntax_tests.rs`);
`flash-syntax` 10 (one property test: random edits, incremental tree
equal to a fresh parse, every node's bytes and points); renderer 3; pty 1
(`rust_files_open_highlighted`); option tests updated for `syntax` and
`syntax-max-bytes`.

Mutation checks: disabling the parse cancel fails
`close_cancels_and_forgets` (the small job waited 3.3 s behind a full
parse); dropping merged edits fails `merged_jobs_keep_every_edit`;
removing the language registration fails the pty test. Two mutants
survived and changed the tests: dropping merged edits passed the
coalescing test (it only turns an incremental parse into a full one, so
`merge` is now tested directly), and wrong `start`/`old_end` points left
the reparsed tree equal, positions included (Tree-sitter re-derives
positions while reparsing), so the naive-model property test in the core
is what guards the points.

Workspace: 523 passed, 0 failed, 2 ignored (the pty measurements).

## E. Commands run

On the final tree:

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --offline --workspace --all-targets --all-features -- -D warnings`: clean.
- `cargo test --offline --workspace --no-fail-fast`: 523 passed, 0 failed, 2 ignored.
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --lib`: 422 of 422.
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --features small-chunks --lib syntax`: 25 of 25.
- `PROPTEST_CASES=1024 cargo test --offline --release -p flash-syntax`: 10 of 10.
- `cargo +1.90.0 test --offline --workspace --no-run`: every target builds.
- `FLASH_BENCH_ONLY=syntax cargo bench --offline -p flash --bench editor`, hot and with `FLASH_BENCH_IDLE_US=5000`.
- `FLASH_PTY_EXT={txt,rs} cargo test --offline --release -p flash --test pty interactive_latency -- --ignored`, three times each, alternating.

## F. Benchmarks

Machine: 13th Gen Intel Core i7-1355U, release, same day. Results:
`bench/results/stage-9-editor.jsonl` (hot), `stage-9-editor-idle.jsonl`
(5 ms idle between keys), `stage-9-interactive.jsonl` (pty).

**Interactive, real pty** (1 MB, 80×24, 500 keys 5 ms apart), µs:

| file | total p50 / p99 / max | commit p50 / p99 | render p50 / p99 | frame bytes p50 / p99 |
|---|---|---|---|---|
| `.txt` (no syntax), 3 runs | 312 / 641 / 730; 347 / 569 / 690; 313 / 562 / 735 | 15–16 / 48–50 | 238–268 / 451–551 | 65 / 397 |
| `.rs` (highlighted), 3 runs | 150 / 270 / 411; 137 / 261 / 293; 131 / 240 / 346 | 10–12 / 25–29 | 90–105 / 196–225 | 65 / 551 |

The highlighted runs are *faster*, which highlighting cannot cause: the
worker keeps a core busy, so the CPU does not drop into the deep idle
states it reaches during the 5 ms between keys of the plain runs (the
idle-mode bench shows the same inversion). No root here to pin the
governor, so the comparison is confounded; what holds is that with
highlighting every key stays far inside the 2 ms target. Highlighted
frames write more bytes at p99 (color escapes).

**Hot loop** (editor bench: key pattern typed in the middle from the
open, then a second run once a result is in; event + requests + frame;
µs p50 / p99 / max):

| fixture | mode | from open | 2nd run | first result | catch-up | RSS |
|---|---|---|---|---|---|---|
| rust-src (1.3 MB real Rust) | no syntax | 77 / 174 / 255 | 121 / 327 / 514 | — | — | +20 MiB |
| rust-src | syntax | 83 / 172 / 201 | 162 / 339 / 425 | 248 ms | 45 ms | +63 MiB |
| medium (1 MB token soup) | no syntax | 71 / 163 / 275 | 117 / 332 / 392 | — | — | 0 |
| medium | syntax | 74 / 160 / 1,136 | 150 / 340 / 1,325 | 13.3 s | 12.9 s | +68 MiB |
| large (100 MB) | syntax, default cap | 73 / 180 / 223 | 129 / 386 / 549 | not parsed | — | 0 |
| large | syntax, uncapped | 80 / 190 / 364 | 175 / 403 / 1,730 | 24.4 s | 30.8 s | +6,795 MiB |

The second run is slower in every mode because the pattern adds a cursor
per repeat (about 150 by then). Highlighting's share of the second run's
event cost: 99 µs against 67 µs p50 (`rust-src`), after the edit-point
change (128 µs before; DECISIONS 058). The token-soup fixtures are a
worst case for Tree-sitter's error recovery (a 1 MB reparse takes about
12 s; real code catches up in 45 ms); typing is unaffected, only
highlights lag. Idle mode (5 ms pauses): highlighted p99 0.36–0.94 ms,
unhighlighted 0.86–1.90 ms (the same power-state inversion); worst single
key 3.1 ms (uncapped `large`, second run).

**Tree memory** (real Rust, repeated; throwaway measurement): 1 MB
→ 50 MiB tree, 10 MB → 399 MiB, 51 MB → 1.6 GiB; parse 0.15 s, 1.26 s,
5.8 s. Basis of the 8 MiB default cap (DECISIONS 059).

## G. Review

### G.1 Implementer's review of the full Stage 9 diff

| # | Severity | Finding | Resolution |
|---|---|---|---|
| 1 | Major | An uncapped tree for 100 MB took 6.8 GB (about 35 bytes per byte for real code). | `syntax-max-bytes`, 8 MiB (DECISIONS 059); test `documents_over_the_size_cap_are_not_parsed`. |
| 2 | Major | Recording edit points cost about 0.4 µs per cursor per commit, and a commit that overflowed the pending limit computed all its points first (about 10 ms for 10,000 cursors). | Chunk walk instead of slices, groups shared with the cache, overflow checked first; 0.2 µs per cursor (section F). |
| 3 | Minor | The first document's syntax job waited for the first key (the loop took requests only after a message). | Requests routed before the first frame; the pty test checks highlighting with no key pressed. |
| 4 | Minor | Two tests could not see what they claimed (mutants survived, section D). | `merge` tested directly; the points' guard documented. |
| 5 | Note | A job allocates its language name (`Arc<str>`) per key. | Deferred: one small allocation per key on a highlighted document. |
| 6 | Note | On a horizontally scrolled long line, drawing walks the line's cached spans from the window start (bounded by the 96 KiB window). | Deferred: a binary search for the first visible span. |
| 7 | Note | Save-as under a new extension does not re-detect the language; `--replay` registers no languages, so replayed latency excludes syntax costs. | Deferred; `:language` sets it by hand. |

### G.2 Owner report and independent review (2026-11-18)

The owner reproduced four bugs; an independent fresh-context reviewer,
asked for failing tests around late results after a close or a language
change, found three of the same and one more (its tests: `5de959d`).

| # | Finding | Resolution (`5230c66`, `5de959d`; DECISIONS 058 amended) |
|---|---|---|
| 1 (owner; review F1) | Medium. A result for new windows at the same revision (a scroll, a split) was dropped as "not newer", and the new lines stayed plain until an edit. | Jobs carry an editor-wide number; a result is installed when its job is newer than the installed one's. `scrolling_past_the_highlights_installs_the_new_window`, `review_result_for_scrolled_windows_…`, `review_result_for_a_split_view_…`. |
| 2 (owner; review F3) | Medium. Crossing `syntax-max-bytes` cleared the language and nothing re-checked it, so an undo back under the cap stayed plain. | The language is kept apart from highlighting (the owner's Stage 10 decision); highlighting is a session started or ended at every job queueing. `highlighting_returns_when_undo_brings_a_file_under_the_cap`, `review_document_shrinking_below_the_cap_is_parsed_again` (adapted: the language stays). |
| 3 (owner) | Medium. A result from before `syntax` off and on was accepted. The reviewer judged it harmless (its spans are right for that text); the owner asked for it fixed. | A session accepts only jobs made since it started. `a_result_from_before_syntax_off_and_on_is_dropped`. |
| 4 (owner; review F2) | Low. Without wrapping, a long line used up the request window, so visible lines below it (or a long line scrolled right below a short top line) were never asked for. | Past the window budget, each visible line gets a piece around its first drawn byte (with wrapping: the bytes a screen of rows holds). `lines_after_a_long_line_are_requested`, `review_lines_below_a_long_top_line_…`, `review_horizontally_scrolled_long_line_…`. |
| review F4 | Minor. A job waiting behind a long parse merged edits without bound. | `Edits::then` resets past `MAX_PENDING_EDITS`. `review_merged_edits_stay_bounded`. |
| (found fixing 4) | An empty document lost its (empty) window and was never parsed. | Empty windows kept; `an_empty_document_gets_a_job`. |

Checked by the reviewer with no defect: results after close, language
changes, `syntax` off, the cap, `remove_owner`, re-registration,
generational document IDs, results past the log; mapping forward; the
worker's merging, close, cancel, FIFO, shutdown; edit points (CRLF,
multi-byte, undo, jumps); the span cache; drawing on tabs, wide
characters, horizontal scroll and wrap.

## H. Known limitations

- No injections: Markdown and languages embedded in others are not
  highlighted; no locals queries.
- Files over `syntax-max-bytes` (8 MiB) are not highlighted (the
  owner kept the default, 2026-11-18). They keep their language.
- Highlights of lines outside the requested windows appear only after
  the next result (they are drawn plain meanwhile).
- Token soup and badly broken files can take seconds to reparse; typing
  is unaffected, highlights lag.
- Power-state effects confound idle and pty comparisons on this machine.
- The Stage 7c and Stage 8 limitations stand.

## I. Questions for the owner

- Is 8 MiB the right default for `syntax-max-bytes`?
- Which further grammars are wanted (Markdown needs injections)?
- Run the independent fresh-context review (PLAN 3, step 3) for Stages 8
  and 9?

## J. Next stage

Stage 10: LSP (PLAN).
