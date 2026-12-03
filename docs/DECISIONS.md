# Flash decision log

Only real decisions: something chosen over a credible alternative. Owner-level
product decisions (D1–D4) are recorded in [PLAN.md section 8](PLAN.md#8-decisions-needed-from-the-owner).

---

## 001 — Text lives in `flash-core`, mutators are `pub(crate)`

- **Date:** 2026-11-12 (Stage 1)
- **Decision:** `Text` is a module of `flash-core`, not a separate `flash-text`
  crate. `insert`/`delete`/`replace` are `pub(crate)`; benchmarks reach them
  through the `internals` feature.
- **Alternatives:** a separate `flash-text` crate with public mutators.
- **Why:** "only transactions mutate text" is then enforced by the compiler,
  not by convention.
- **Trade-off:** benchmarks need a feature flag; editor code must never enable it.
- **Reopen if:** another crate genuinely needs raw text storage without the
  rest of the core.

## 002 — crop pinned at `=0.4.3` with `graphemes`

- **Date:** 2026-11-12 (Stage 1)
- **Decision:** exact version pin.
- **Why:** `Text`'s line model and validation depend on documented details of
  this version (panic conditions, `line_len` and raw line metric semantics).
  An upgrade must re-run the reference-model property tests deliberately.
- **Reopen if:** a crop release fixes something we need (e.g. an O(log n)
  grapheme boundary or a chunk-at-offset accessor).
- **Amended by 008:** the pinned 0.4.3 is now a vendored copy with one added
  method; the version and every other line of source are unchanged.

## 003 — Line model: cursor rows

- **Date:** 2026-11-12 (Stage 1)
- **Decision:** `line_count = '\n' count + 1`; `"\n"` and `"\r\n"` are
  terminators; a lone `'\r'` is content; the last line never has a terminator;
  text is stored byte-for-byte, never normalised.
- **Alternatives:** crop's `line_len()` (`"a\n"` has 1 line), which has no row
  for a cursor after a final newline; treating lone CR as a terminator
  (classic Mac), which almost no current tooling does and which crop's line
  metric does not count.
- **Evidence:** unit tests of every case in `text/tests.rs`; reference-model
  property tests.
- **Reopen if:** LSP or Tree-sitter integration needs a different row
  definition (both use `\n`-based rows, so this is not expected).

## 004 — Own grapheme-boundary check instead of crop's

- **Date:** 2026-11-12 (Stage 1)
- **Decision:** `Text::is_grapheme_boundary` drives
  `unicode_segmentation::GraphemeCursor` over rope slices.
- **Evidence:** crop 0.4.3's `Rope::is_grapheme_boundary` iterates chunks
  backwards from the end of the rope to the offset (source:
  `crop-0.4.3/src/rope/utils.rs`, with a TODO acknowledging it), so its cost is
  proportional to the distance from the offset to the end of the document.
  See `grapheme_boundary_at_start` in the Stage 1 benchmarks.
- **Trade-off:** a direct dependency on `unicode-segmentation` (already in the
  tree through crop, same version).
- **Superseded in part by 008:** the cursor is now fed chunks from
  `Rope::chunk_at_byte` instead of slice iterators, which removed the ~4
  allocations per call the first version made.

## 005 — Every offset argument must be a char boundary

- **Date:** 2026-11-12 (Stage 1)
- **Decision:** all `Text` methods taking an offset, including pure queries
  such as `line_of_offset`, reject offsets that are out of bounds or inside a
  character, returning `TextError`. Boolean predicates (`is_char_boundary`,
  `is_grapheme_boundary`) return `false` instead.
- **Alternatives:** accept any in-bounds byte for queries.
- **Why:** one uniform rule catches offset bugs at the first call that sees
  them. The extra check is O(log n).

## 006 — Benchmark tooling

- **Date:** 2026-11-12 (Stage 1)
- **Decision:** Criterion for means with confidence intervals; a custom
  harness (`benches/latency.rs`) that times each operation individually for
  p50/p95/p99/max and counts allocations with a counting global allocator.
  Fixtures are generated in memory from fixed seeds.
- **Alternatives:** Divan (has allocation counting, but no per-sample
  percentiles); checked-in fixture files (100 MB in git).
- **Reopen if:** Stage 4's trace-replay harness subsumes the latency harness.

## 007 — crop's `utf16-metric` stays off

- **Date:** 2026-11-12 (Stage 1)
- **Decision:** do not enable the feature now. Stage 10 (LSP) decides between
  enabling it and converting positions per line on demand.
- **Evidence:** same machine, Criterion, compared against the saved `plain`
  baseline. Run-to-run noise on the plain build was within ±5% on edits and
  about ±10% on builds.

  | benchmark | change with `utf16-metric` |
  |---|---|
  | 1 MB edits (owned insert+delete, insert/delete/replace after snapshot) | +15% to +37% |
  | 100 MB edits | +9% to +22% |
  | build from `&str`, 4 KB / 1 MB / 1 MB one line | +55% / +44% / +42% |
  | build from `&str`, 100 MB | +11% |

- **Trade-off:** LSP servers that only speak UTF-16 will need a per-line
  conversion (cost proportional to the line length, not the document).
- **Reopen if:** most target language servers lack UTF-8 position encoding
  and per-line conversion shows up in Stage 10 latency measurements.

## 008 — Vendored crop with `Rope::chunk_at_byte`; counted grapheme motion

- **Date:** 2026-11-12 (Stage 1)
- **Decision:** `vendor/crop` is crop 0.4.3 from crates.io plus one public
  method, `Rope::chunk_at_byte(byte) -> Option<(&str, usize)>`, wired in with
  `[patch.crates-io]`. The complete diff is `vendor/crop-chunk-at-byte.patch`
  (22 added lines in `src/rope/rope.rs`; verified against the registry copy of
  0.4.3). `Text::is_grapheme_boundary` and the new `Text::move_graphemes`
  drive `GraphemeCursor` with chunks from it.
- **Why:** crop 0.4.3 has no way to borrow the chunk at an offset except
  through slice iterators, which allocate their traversal stack. The method
  is a single descent of the tree (`leaf_at_measure`), O(log n), no allocation.
- **Counted motion:** `move_graphemes(offset, count, direction)` reuses one
  cursor and chunk while the steps stay inside the chunk. When a step needs
  another chunk or earlier context, that step is redone from the last
  boundary with a fresh cursor, and the next step starts fresh. Carrying a
  cursor across chunks/context gives wrong offsets on regional-indicator
  runs: injecting that variant fails four tests, shrinking to `"a🇺🇸"`.
- **Evidence:** latency harness p50, same machine, before → after:

  | op | 4 KB | 1 MB | 100 MB | unicode 1 MB |
  |---|---|---|---|---|
  | `is_grapheme_boundary` | 246 → 42 ns | 643 → 101 ns | 1283 → 378 ns | 686 → 135 ns |
  | allocations per call | 0 → 0 | 3.9 → 0 | 4.0 → 0 | 3.9 → 0 |
  | `move_graphemes` ×16 forward / backward | 319 / 196 ns | 378 / 255 ns | 684 / 608 ns | 675 / 545 ns |

  One 16-step motion on 1 MB costs about three single-step calls (126 ns).
- **Alternatives:** keep crop's iterators (allocating); fork crop as a git
  dependency (network needed to build); bounded windows via `byte_slice`
  (still allocates).
- **Trade-off:** upgrading crop means re-applying the patch (or dropping it
  if upstream adds an equivalent) and re-running the reference-model tests.
- **Reopen if:** crop publishes a chunk-at-offset accessor.

## 009 — ChangeSet canonical form and position-mapping policy

- **Date:** 2026-11-14 (Stage 2; mapping rule revised after the adversarial
  review the same day)
- **Decision:** a `ChangeSet` is `Vec<Op>` (`Retain(usize)`, `Delete(usize)`,
  `Insert(CompactString)`) built only through `ChangeSetBuilder`, which keeps
  canonical form: no empty ops, no adjacent ops of one kind, and `Delete`
  before `Insert` within an edit group. Positions map by the policy in the
  `changeset` module docs: inside a `Retain` they shift. In the closed range
  `[o, o + d]` of an edit group, if `d > 0` the old edges map to the
  replacement's edges (`o` to its left edge, `o + d` to its right edge), and
  every other position (a pure insertion point, or strictly inside the
  deleted range) goes to the left edge with `Assoc::Before` and the right
  edge with `Assoc::After`.
- **Why:** canonical form makes structural equality meaningful
  (`invert(invert(c)) == c` is checked structurally) and gives apply and
  mapping one shape to handle. The edge rule keeps ranges whole: mapping a
  range with start `After` and end `Before` (PLAN Stage 3: a range does not
  absorb inserts at its edges) keeps a replacement that the range touches
  or covers, and never inverts the range.
- **Rejected:** the first version collapsed the whole closed range by
  `Assoc` alone. The adversarial review showed it drops a replacement from a
  range ending at it (`"abc"` over `abcd → aQd` became `"a"`) and inverts a
  range equal to the replaced range (`1..3` became `3..1`). Its stated reason
  for rejecting half-open groups (that a pure deletion would treat its two
  edges differently) was wrong: both edges map to the deletion point either
  way. Tests: `range_ending_at_replacement_end_keeps_the_replacement`,
  `range_equal_to_replaced_range_covers_the_replacement`.
- **Consequence (PLAN Stage 2 "Known trap"):** composition does not preserve
  positions. Example: on `"abc"`, `a` inserts `"Z"` at 1 and `b` deletes the
  old `"b"`; mapping 1 with `After` through `a` then `b` gives 2 (after `Z`),
  through `compose(a, b)` gives 1 (`compose_loses_positions_documented`).
  Position tracking maps through each change set in order.
- **Alternatives:** `Insert` before `Delete` in canonical form (equivalent,
  arbitrary).
- **Trade-off:** a cursor exactly at the start or end of a replaced range
  ignores its `Assoc`; Stage 3 cursors that should jump past a replacement
  must do so explicitly.
- **Reopen if:** Stage 3 selection mapping or Stage 8 markers need a
  different rule at replacement edges.

## 010 — ChangeSet application: per-op edits only

- **Date:** 2026-11-14 (Stage 2)
- **Decision:** `ChangeSet::apply` validates, then makes one rope edit per
  `(Delete, Insert)` group, back to front. The `RopeBuilder` rebuild strategy
  was implemented, measured, and removed.
- **Evidence:** Criterion `--quick`, spread edits replacing ≤16 bytes with
  `"x"`, applied to a snapshot-shared tree, same machine as Stage 1:

  | edits | 1 MB per-op | 1 MB rebuild | 100 MB per-op | 100 MB rebuild |
  |---|---|---|---|---|
  | 1 | 1.0 µs | 323 µs | 1.7 µs | 36 ms |
  | 100 | 77 µs | 201 µs | 80 µs | 22 ms |
  | 1,000 | 526 µs | 734 µs | 1.04 ms | 23 ms |
  | 3,000 | 845 µs | 1.14 ms | 3.8 ms | 23 ms |
  | 10,000 | 1.95 ms | 2.73 ms | 11.5 ms | 27 ms |
  | 30,000 | 3.9 ms | 5.6 ms | — | — |

  Per-op is faster at every count measured. Rebuilding costs a full
  traversal and re-chunking of the document (≥ 200 µs per MB), while
  per-op cost grows sub-linearly with edit count because nearby edits share
  copied tree paths.
- **Alternatives:** a size- and count-based switch to rebuild (PLAN Stage 2);
  apply to a clone and swap for atomicity (rejected: validation first gives
  atomicity without forcing path copies).
- **Trade-off:** none measured; one strategy less to test.
- **Reopen if:** a workload applies change sets with more than ~1 edit per
  30 bytes of document (e.g. whole-file reformatting) and per-op shows up in
  latency measurements; re-measure rebuild then.

## 011 — Selection normalisation and mapping

- **Date:** 2026-11-14 (Stage 3)
- **Decision:** `Selection` keeps its ranges sorted by `(start, end)` and
  merges by PLAN 2.5: overlapping ranges merge, touching non-empty ranges
  stay separate, an empty range touching or inside another merges into it.
  A merged range is the union of its group and takes its direction and goal
  column from the *kept* range: the primary if the group contains it,
  otherwise the group's first range in sorted order. The primary survives
  merging. `Selection::map` maps each range's start with `Assoc::After` and
  its end with `After` if the range is empty, `Before` otherwise, through
  the new `ChangeSet::map_sorted_with` (per-position `Assoc`, one pass). A
  range strictly inside a replaced span would come out inverted, so its
  endpoints are reordered and it covers the replacement. Mapping clears goal
  columns: after an edit, vertical motion starts from the current column.
- **Evidence:** `selection/tests.rs` (merge, direction, mapping cases),
  `selection/proptests.rs` (`normalise_invariants`, `map_matches_naive`
  against per-position `map_pos_naive`); mutating the endpoint `Assoc` rule
  makes three tests fail.
- **Alternatives:** the merged range always forward (loses a backward
  primary's orientation); direction from the last range in the group
  (Helix); mapping both endpoints with one `Assoc` (a cursor would either
  not advance when typing, or a selection would swallow text typed at its
  edge).
- **Trade-off:** none measured; the sort is skipped for already-sorted
  input, so normalising after a motion or edit is O(k).
- **Reopen if:** Stage 7 modes need a different merge direction, or markers
  (Stage 8) need different edge behaviour (they get their own `Assoc`).

## 012 — Display width, word classes, and grapheme iteration

- **Date:** 2026-11-14 (Stage 3)
- **Decision:**
  - *Width:* a grapheme takes `UnicodeWidthStr::width` cells (unicode-width
    0.2: CJK and ZWJ emoji 2, combining sequences 1, ZWSP 0, controls 1); a
    tab advances to the next multiple of the tab width. Renderers draw a
    control character as U+FFFD in its one cell, never raw.
  - *Word classes* by a grapheme's first char: whitespace (incl. `\n`,
    `\r\n`, `\t`), word (alphanumeric or `_`), punctuation. Forward word
    motion skips the head's run (unless whitespace) then whitespace;
    backward skips whitespace then the run before it.
  - *Vertical motion* keeps a goal display column on the range; on the
    target line it lands on the start of the first non-zero-width grapheme
    covering the goal, else the line's content end. Line index clamps.
  - *Grapheme iteration:* `Text::graphemes(offset, direction)` steps with
    the same cursor-reuse rule as `move_graphemes` (DECISIONS 008), which
    now uses it. crop's `RopeSlice::graphemes` is not used.
- **Evidence:** the motion property tests against a whole-string model
  found two bugs in crop 0.4.3's `Graphemes` iterator on texts whose leaf
  gap splits them into two chunks (default leaf size):
  1. Backward, after a `PrevChunk` request, it computes the new chunk's
     start as `cursor.cur_cursor() - chunk.len()`, but the cursor has not
     moved, so offsets drift: "attempt to subtract with overflow" in
     `iterators.rs`, e.g. iterating `..33` of
     `"aa老虎老虎老虎é😀\u{200d}👨\u{200d}👩\u{200d}👧a"` backward.
  2. Forward, it carries one `GraphemeCursor` across chunks for the whole
     walk, and splits a regional-indicator pair that straddles the chunk
     boundary (`0..27` of `"🇯\u{200d}é🇯\r🇯\r🇺🇸\né🇺🇸老虎\r\n"` yields
     `"🇺", "🇸"`): the failure class already recorded in 008.
  `text/tests.rs::graphemes_match_reference_boundaries` pins both texts.
- **Alternatives:** patch crop's iterator (bug 1 is one line; bug 2 is
  the cursor-reuse design, so a second fork of crop's logic); iterate via
  repeated `move_graphemes(_, 1, _)` (an O(log n) descent per grapheme);
  char-based word classes (split combining marks from their base);
  `unicode-segmentation` word bounds (no word/punctuation distinction).
- **Trade-off:** one more iterator to maintain in `Text`, sharing its core
  with `move_graphemes`.
- **Reopen if:** crop fixes `Graphemes` upstream, or Stage 7 makes the word
  definition an option (PLAN 2.11).

## 013 — Transaction collision rules and atomic apply

- **Date:** 2026-11-14 (Stage 3)
- **Decision:**
  - Constructors (`insert`, `delete`, `replace`, `backspace`,
    `delete_forward`) walk the ranges once, emitting edits through one
    `ChangeSetBuilder` and computing each result range directly.
  - *Same-position inserts* (two touching ranges sharing a head): each range
    inserts its own copy, in selection order, and each head lands right after
    its own copy.
  - *Overlapping deletes* (backspace / delete forward, when a cursor sits
    inside a cluster or a cursor's grapheme reaches into a neighbouring
    range): overlapping deletions merge into their union, and their ranges
    collapse to its start. Touching deletions stay separate edits.
  - `Transaction::apply` validates first and then mutates, like
    `ChangeSet::apply` (010): the change set against the text, then either
    the transaction's selection against the *post-change* text, checked in
    one pass over the ops without building that text, or the current
    selection against the text before mapping it. Nothing is cloned.
  - `Transaction::apply` is `pub` until `Document::commit` lands (Stage 4),
    so the walking skeleton can drive it; then it becomes `pub(crate)`.
- **Evidence:** `transaction/tests.rs` (collision, Unicode, error, and
  atomicity cases); `transaction/proptests.rs` checks every intent against a
  naive model that merges deletions pairwise and applies edits one at a time
  back to front (PLAN Stage 3), selection validity after random
  motion/edit sequences, and that a failed apply changes nothing. Mutating
  the backward-anchor formula or the grapheme span each fail two properties.
- **Alternatives:** one shared copy for same-position inserts (two cursors
  typing at one spot would produce one character); rejecting overlapping
  deletes (backspace would fail for a cursor inside a cluster); apply to a
  clone and swap (rejected in 010: forces path copies).
- **Trade-off:** the post-change selection check is a second small walk over
  the ops; constructor-made selections are valid by construction, so it
  only guards hand-built transactions.
- **Reopen when:** Stage 5 history needs grouped or merged transactions.

## 014 — Documents own per-view selections; commit is the only text mutator

- **Date:** 2026-11-15 (Stage 4)
- **Decision:** `Document` holds its text, revision, revision log, path,
  line ending, and a `SecondaryMap<ViewId, Selection>` with the selection
  of every view showing it. `View` holds the document ID, scroll, and size.
  `Document::commit(view, Transaction)` is the only way text changes: it
  validates the change set and the origin view's new selection
  (`Transaction::prepare`), maps every other view's selection, and only
  then applies the text, stores the selections, increments the revision
  (unless the change set is the identity), and moves the change set into
  the log. `Transaction::apply` becomes `pub(crate)` (benchmarks reach it
  through `internals`).
- **Why:** the document can keep "every view's selection is valid for my
  text" as a private invariant, and commit needs no access to the editor's
  view table, so the all-or-nothing rule (DECISIONS 010, 013) covers every
  view in one function. A selection-only (identity) commit does not map
  other views, so their goal columns survive.
- **Alternatives:** selections on `View` as PLAN Stage 4 sketched, with
  commit on `Editor` (atomicity then spans two tables and every caller of
  commit needs the editor); `Document::commit` taking `&mut` views (every
  caller must split borrows; the document cannot own the invariant).
- **Evidence:** `document/tests.rs` (`commit_maps_other_views`,
  `failed_commit_changes_nothing`, `identity_commit_keeps_revision`);
  `views_stay_valid_under_commits` (random commits from 1–3 views against a
  String model and per-view `Selection::map`). Making commit skip mapping
  other views fails the property.
- **Trade-off:** a view's selection is looked up through its document
  (`editor.selection(view)` does both lookups).
- **Reopen if:** Stage 7 per-view state or Stage 8 markers need selections
  outside the document.

## 015 — Revision log bounds and stale-position mapping

- **Date:** 2026-11-15 (Stage 4)
- **Decision:** the log keeps `(revision, change set)` for consecutive
  revisions, bounded by 1,024 entries and 2^20 ops in total, evicting the
  oldest first and always keeping the newest. `map_from(from, positions,
  assoc)` maps sorted positions through each entry after `from` in order
  (never a composed change set, DECISIONS 009); `from` older than the log
  is `Evicted`, newer than the document is `Future`.
  `Document::map_from` also checks every result against the current text,
  since a position that was not a char boundary at `from` cannot be
  detected from the change sets alone; on any error the input is
  unchanged.
- **Why:** an entry bound alone is not a memory bound: one 10,000-cursor
  edit holds about 20,000 ops, so 1,024 of them could keep hundreds of
  megabytes. 2^20 ops is tens of megabytes at most.
- **Alternatives:** compose old entries into one (loses positions,
  DECISIONS 009); keep text snapshots per revision and diff (O(n));
  unbounded log (memory grows with session length).
- **Evidence:** `log_bounds_and_eviction`, `map_from_matches_sequential_map_pos`,
  `map_from_validates_against_text`, and the end of
  `views_stay_valid_under_commits` (log mapping equals chained `map_pos`).
- **Trade-off:** mapping cost grows with the number of revisions behind;
  a worker more than 1,024 edits behind must recompute.
- **Reopen if:** Stage 9/10 measurements show background results falling
  out of the log, or the bounds become options (PLAN 2.11).

## 016 — Traces: raw input events as JSON Lines

- **Date:** 2026-11-15 (Stage 4; event level chosen by the owner)
- **Decision:** a trace records *raw input* (key with modifiers, bracketed
  paste, resize) in core-defined, terminal-independent types
  (`flash_core::Event`); the temporary key map lives in the core editor
  (`editor/keys.rs`, deleted in Stage 7). The file is JSON Lines via
  serde_json: a header (`flash_trace` version, document source as a path or
  fixture name, byte length, FNV-1a 64 content hash, screen size, starting
  cursor), then one `{"t_ns", "event"}` per line. Replaying the events into
  an editor started from the header (`trace::start`, which checks length,
  hash, and cursor) reproduces the session exactly. Reading bounds every
  line (default 16 MiB) before allocating past it, returns errors with
  1-based line numbers, and stops at the first error. `flash` records with
  `FLASH_TRACE=<file>` and replays with `flash --replay <trace>`.
- **Why raw input (owner, option A):** traces then measure the whole input
  path, including key resolution once Stage 7 adds keymaps, so the
  standing latency benchmark does not under-measure. The cost is that a
  trace means something different after keys are rebound.
- **Why JSON Lines:** human-readable and diffable, appendable while
  recording, and serde_json was already in the dependency tree (through
  criterion). The header references the document instead of embedding it,
  so a trace of a large or private file stays small and holds only what
  was typed.
- **Alternatives:** command-level events (stable across rebinding, but skip
  key resolution); a hand-written line format (more parser code to fuzz);
  bincode (not human-readable, a new dependency).
- **Evidence:** `trace_tests.rs` (`round_trip` and
  `replay_reproduces_session` properties, `read_rejects_malformed`,
  `read_bounds_line_length`, `replay_rejects_bad_header`, `event_json_shape`);
  `apps/flash/tests/cli.rs`. Removing the line bound or the hash check
  each fails a test.
- **Trade-off:** `t_ns` is recorded but not used by replay until Stage 6
  replays coalescing; a recorded trace includes everything typed or
  pasted, so it is as sensitive as the session.
- **Reopen if:** Stage 7 needs traces that survive rebinding (add a
  command-level event kind alongside), or trace parsing shows up in the
  latency budget.

## 017 — History: a tree of change sets inside the document, moved through commit

- **Date:** 2026-11-16 (Stage 5)
- **Decision:** each `Document` owns a `History`: nodes in creation order
  (`NodeId`, root = the text as opened), each with forward and inverse
  change sets, parent, `last_child`, depth, the committing view's
  selection before and after, and a time. `Document::commit_with` records
  every non-identity commit (the inverse is computed against the old text
  before anything changes). `undo`, `redo`, and `goto` build a transaction
  from the stored change set and selection and commit it through the same
  path as an edit, then move the head instead of recording a node; so they
  bump the revision, enter the revision log, and map every other view (the
  invoking view gets the stored selection). `goto` composes the path (up
  to the common ancestor, then down) into one change set and commits it
  once: a jump is atomic and one revision. Redo follows `last_child`, the
  branch last created or moved down into (Vim's rule); every ancestor of
  the head points toward it, so moving up needs no bookkeeping. Nodes are
  stored in 256-node chunks.
- **Why:** PLAN 2.7 and Stage 5 require forward and inverse change sets and
  undo through commit. Keeping history in the document keeps atomicity in
  one function (DECISIONS 010, 014). Composing a jump makes it all-or-
  nothing; mapping bystanders through a composed change set differs from
  mapping through each step (DECISIONS 009) but both are valid, and a jump
  is one edit. Chunked storage: a `Vec<Node>` doubling copied the whole
  history on one keystroke (measured max 2.17 ms at 65,536 nodes, linear
  in nodes); with chunks the worst event over 100,000 steps is 114 µs.
- **Alternatives:** text snapshots per node (O(1) undo with shared ropes,
  but no change set to log or map views through); linear undo/redo stacks
  (lose branches); a jump as one commit per step (not atomic, many
  revisions); storing children lists (nothing needs them yet; `children`
  scans).
- **Evidence:** `history_tests.rs` (17 cases plus chunk boundaries);
  `history_matches_snapshot_model` (random walks against full text
  snapshots per node; checks text, tree, stored selections, revisions, the
  log, and every view's selection after every step);
  `grouped_typing_matches_ungrouped`. Mutation checks in the Stage 5
  report.
- **Trade-off:** history memory grows with the session (DECISIONS 019).
- **Reopen if:** persistent undo, history pruning, or a history UI needs
  children or stable IDs across pruning.

## 018 — Undo grouping: time as input, typing merges by composition

- **Date:** 2026-11-16 (Stage 5)
- **Decision:** time is an input, `Timestamp` nanoseconds; the editor never
  reads a clock. `Editor::handle_at(event, now)` (and `handle`, which keeps
  the last time); the binary passes its session clock, which it also
  records as the trace's `t_ns`, and `trace::replay` passes each `t_ns`.
  A commit recorded with `Record { group: true }` merges into the head
  node when the open group is the same view's and the pause since the
  node's last edit is at most the group pause (default 1 s): `forward =
  compose(forward, c)`, `inverse = compose(c⁻¹, inverse)`, `after` and
  `time` replaced. The group closes on a commit without `group`, any
  selection change, `checkpoint`, undo, redo, a jump, or closing the
  view. Typing keys (characters, Enter, Tab, Backspace, Delete) group;
  paste and `Editor::commit` do not; every motion and Esc close the group
  even when nothing moves. Node times are clamped so they never decrease
  (`t_ns` is not monotonic), which makes `at_time` a binary search.
- **Why:** deterministic replay is what makes a trace a test (DECISIONS
  016); a wall clock inside the core would make grouping differ on replay.
  Composition keeps a group's change sets the size of its distinct edit
  positions, not its keystrokes.
- **Alternatives:** wall clock in `Document` (non-deterministic replay);
  grouping by keystroke count or word boundaries (not what PLAN names);
  putting time on `Event` (changes the trace event format; `t_ns` already
  carries it).
- **Evidence:** `typing_groups_into_one_node`, `each_boundary_ends_a_group`,
  `pause_exactly_at_the_limit_still_groups`, the editor key tests,
  `replay_reproduces_session` (now with session-like times; comparing
  history length and head). Making replay ignore `t_ns` fails it.
- **Trade-off:** a frontend that calls `handle` without ever calling
  `handle_at` never ends a group by pause. The group pause is not in the
  trace header, so replay assumes the default until Stage 7 options.
- **Reopen if:** Stage 7 options make the pause configurable (record it in
  the trace), or users want word-level undo steps.

## 019 — No history cap yet

- **Date:** 2026-11-16 (Stage 5)
- **Decision:** history is unbounded. PLAN Stage 5 asks for a cap with
  oldest-leaf pruning only if the measurement asks for one; for ordinary
  editing it does not.
- **Evidence** (`benches/history.rs`, medium fixture, chunked storage,
  `History::heap_bytes`): one cursor, typing grouped by sentence pauses:
  about 520–530 bytes per node, 31.7 MB after 1,000,000 keystrokes
  (≈ 32 bytes per keystroke). One cursor, every key its own step (keys
  2 s apart): 384 bytes per node, 36.8 MB per 100,000 keystrokes. 100
  cursors, every key a step: 18 KB per node. 10,000 cursors, every key a
  step: 2.0 MB per node (two change sets of about 20,000 ops and two
  10,000-range selections), so a few hundred separate 10,000-cursor edits
  reach hundreds of megabytes.
- **Why not now:** the single-cursor numbers are far inside the memory
  budget (PLAN 0); only many ungrouped huge multi-cursor edits are large,
  and grouped typing with any number of cursors stays one node per group
  (composition keeps one op pair per cursor). Oldest-leaf pruning would
  not help a linear history anyway (its only leaf is the head): a useful
  cap must trim from the root, which needs stable IDs across trimming.
- **Alternatives:** a node-count cap like Vim's `undolevels` (bounds
  count, not bytes: one 10k-cursor node is 4,000 single-cursor nodes); a
  byte budget with root trimming (the likely design when needed).
- **Trade-off:** a long session of large multi-cursor edits holds its
  whole history in memory.
- **Reopen if:** Stage 7's option registry adds an undo budget, a real
  session's history exceeds about 100 MB, or Stage 8 markers make nodes
  larger.

## 020 — The core performs no I/O: commands queue requests

- **Date:** 2026-11-16 (Stage 6)
- **Decision:** `Editor::handle` never touches the disk, the clipboard, or
  the terminal. Save, open, the system clipboard (OSC 52), and suspend
  queue a `Request`; `Effects::requests` flags them; the frontend runs
  them (`apps/flash/src/requests.rs`) and reports back with
  `Editor::saved` / `Editor::opened`. The load and save algorithms are in
  `flash_core::file` (std only, no terminal), called by the frontend. The
  prompt that asks for paths and confirmations is core state.
- **Why:** replay must be deterministic and harmless: a replayed trace
  drops requests, so it can never write a file; the core stays testable
  without a disk; the prompt is in traces like any other input.
- **Alternatives:** a storage trait with real and in-memory backends
  (replay would need a fake disk to be harmless, and `handle` would
  block on I/O); I/O directly in `handle` (replay could overwrite files).
- **Evidence:** `editor/commands_tests.rs`, `apps/flash/src/requests_tests.rs`,
  `replay_prints_latency_summary` (the document is unchanged after a
  replay), `a_recorded_session_replays` (pty).
- **Trade-off:** a save's outcome arrives as a separate call, so the
  editor holds no "saving" state; replays do not reproduce save outcomes.
- **Reopen if:** saving or loading moves off the main thread (Stage 9
  workers), which fits this shape.

## 021 — File policy: strict loading, checked atomic saving

- **Date:** 2026-11-16 (Stage 6)
- **Decision:** loading streams 64 KiB reads into `TextBuilder`,
  validating UTF-8 across read boundaries; invalid UTF-8 and non-regular
  files are refused with a message (no lossy conversion); a BOM is
  stripped and written back; line endings are counted while streaming; a
  missing file opens empty. Saving resolves symlinks, refuses on a
  conflict (size or mtime differ, else the content hash differs; a file
  that appeared or vanished also counts) unless forced, then writes a
  temp file in the target's directory, fsyncs it, copies permissions and
  ownership, renames it over the target, and fsyncs the directory (best
  effort). With more than one hard link, or ownership that cannot be
  kept, it writes in place behind a fsynced backup copy and says so. A
  read-only directory is an error, not a fallback. Every failure before
  the rename removes the temp file and leaves the original intact.
- **Why:** PLAN Stage 6; no silent data loss (PLAN 6).
- **Alternatives:** lossy loading (silent corruption on save); always in
  place (a crash mid-write loses the file); always atomic (splits hard
  links, changes ownership); falling back to in place for read-only
  directories (needs the backup in that directory too).
- **Evidence:** `file/tests.rs` (19 cases, including an injected failure
  at every phase); mutation checks in the Stage 6 report. Measured: load
  ≈ 450 MB/s; an atomic, checked save of 1 MB on ext4 ≈ 4 ms.
- **Trade-off:** the conflict check reads the old file when size and
  mtime match (O(n)); FNV-1a is a change detector, not a cryptographic
  hash. The ownership path itself (`fchown`) is not exercised by tests
  (needs root or a second group).
- **Reopen if:** large-file mode, file watching, or crash recovery
  (journal) arrive.

## 022 — Ctrl+Z suspends; undo moves to Alt+Z

- **Date:** 2026-11-16 (Stage 6; owner decision)
- **Decision:** Ctrl+Z suspends (and an external SIGTSTP does the same):
  restore the terminal, stop, re-enter and redraw on continue. Undo is
  Alt+Z, redo Alt+Y and Alt+Shift+Z. Supersedes the Stage 5 temporary
  Ctrl+Z / Ctrl+Y.
- **Why:** PLAN Stage 6 and terminal convention (vim, less, helix); the
  modal keymap of Stage 7 will put undo on its own keys anyway.
- **Reopen if:** Stage 7's default keymap changes either (both are
  rebindable then).

## 023 — Renderer: full redraw, synchronized, with re-sync and a line anchor

- **Date:** 2026-11-16 (Stage 6)
- **Decision:** each frame is a full redraw of the focused view into a
  reused buffer between synchronized-update escapes, written once.
  Graphemes are measured with `unicode-width` per cluster; after a
  cluster whose per-character width differs (ZWJ emoji), the cursor is
  re-positioned so later columns are right on terminals that do not join
  clusters. When a view scrolls, the editor records a `LineAnchor` (the
  head's column, and a grapheme boundary at or before the left column,
  found by walking back at most one view width) that the renderer reuses
  while revision, head, and tab width match, instead of walking the line
  again.
- **Why:** the full redraw is the simple baseline Stage 7 benchmarks
  against; the anchor took the 1 MB single-line fixture from 78 ms back
  to 26 ms per event (one walk instead of three).
- **Evidence:** `render/tests.rs` (a small terminal emulator in both
  cluster models), `random_events_render_cleanly` (300,000 events in a
  one-off run; frames with and without anchors identical; found two
  anchor bugs with zero-width graphemes, fixed),
  `anchors_match_walking_from_the_line_start`.
- **Trade-off:** a tab between the head and the left column disables
  the left-edge part of the anchor (the renderer then walks that line).
  The head's column no longer walks the line: see 025.
- **Reopen if:** Stage 7's renderer work (dirty lines, per-line layout
  cache) replaces it.
- **Superseded in part by 040:** the line anchor is gone; the layout
  cache's marks give where a line's visible part starts.

## 024 — Main loop: threads, one channel, 8 ms drain, signals

- **Date:** 2026-11-16 (Stage 6)
- **Decision:** an input thread (`crossterm::event::read`) and a signal
  thread (`signal-hook`: SIGTSTP, SIGCONT, SIGTERM, SIGHUP, SIGINT) send
  to one `mpsc` channel. The loop blocks for one message, drains queued
  messages for up to 8 ms, runs requests after each, and renders once.
  SIGTERM/SIGHUP/SIGINT restore the terminal and exit with 128 + signal
  (no save). The editor refuses to start unless stdin and stdout are
  terminals.
- **Why:** PLAN 2.8; the drain coalesces bursts (pastes, held keys)
  into one frame; refusing without a terminal keeps crossterm from
  grabbing `/dev/tty`.
- **Evidence:** `apps/flash/tests/pty.rs`; interactive latency through a
  pty (Stage 6 report F).
- **Trade-off:** a terminating signal loses unsaved changes (this is not
  crash recovery).
- **Reopen if:** worker results (Stage 9) need priority over input.

## 025 — The head's column from checkpoints, not from the line start

- **Date:** 2026-11-16 (Stage 6 review)
- **Decision:** the editor keeps the primary head's display column
  incrementally (`editor/column.rs`). Each view's `LineAnchor` holds up
  to three checkpoints (a grapheme boundary and its column): the head,
  the left edge of the visible part, and a *rear* checkpoint 1–2 KB
  behind the head on long lines. After any change, a checkpoint is
  reused only if it was a grapheme boundary when recorded and still is,
  it is on the head's line, and the revision log shows that no change
  since touched its line's prefix (`RevisionLog::map_untouched`: no
  insert at or inside it, no delete overlapping it or ending at its
  start). The column is a walk from the nearest valid checkpoint:
  forward, or backward over non-tab graphemes only. The left-edge
  checkpoint is the line start when the view is not scrolled sideways,
  else a forward walk from the previous one when the view scrolled by
  less than its width, else a walk back from the head.
- **Why:** the review found that Stage 6 walked the head's line from its
  start on every event: on the 1 MB `one-line` fixture a key took
  milliseconds in the core (Stage 5: about 2 µs), and the core latency
  bench (100,000 samples per operation) could not finish. PLAN 4 asks
  for `one-line` to be slow but bounded, not slow on every key.
- **Evidence:** `random_events_never_panic` now checks every current
  anchor against a walk from the line start, with `REAR` = 16 bytes in
  tests so short lines use the rear checkpoint; it found two bugs before
  this was committed: a head inside a cluster used as a checkpoint after
  an edit made it a boundary, and lines dense with tabs falling back to
  the line start on every Backspace. A scaled one-off run (300,000
  events) passed. `local_edits_on_a_long_line_do_not_walk_it` bounds the
  graphemes walked per key; `checkpoints_on_another_line_are_ignored`;
  `map_untouched` unit and property tests. Mutation checks: removing the
  boundary, tab, or same-line guards, or loosening either touch rule,
  fails a test.
- **Trade-off:** a jump along a long line (Home/End, a click, a search
  result, or the benchmark's setup) still walks from the nearest
  checkpoint or the line start: O(distance). An edit at least 1 KB
  behind the head, or one that touches every checkpoint (undoing a large
  group), walks from the line start once. The bookkeeping (line start,
  boundary checks, the log check) costs about 0.2–1 µs per key over
  Stage 5 on `small` and `medium` (stage report F).
- **Reopen if:** a per-line layout cache (Stage 7 or soft wrap) can
  answer columns directly.
- **Superseded by 040** (Stage 7b): `editor/column.rs` is deleted; the
  layout cache's marks answer the same questions for every line, with
  the same revision-log validity rule.


## 026 — Stage 7 is gated three times

- **Date:** 2026-11-17 (owner decision)
- **Decision:** Stage 7 is delivered as 7a (commands, events, keymaps,
  options and config, modes, multi-selection commands), 7b (search and
  replace, soft wrap), and 7c (renderer benchmarks, themes, slow
  output), each with its own report and approval. PLAN's Stage 7
  acceptance list is split the same way.
- **Why:** Stage 7 is about three normal stages of work; separate gates
  give review points hours apart instead of one at the end.
- **Reopen if:** the owner prefers to merge the remaining gates.

## 027 — Commands: named, owned, run without keys

- **Date:** 2026-11-17 (Stage 7a)
- **Decision:** every action is a command in a registry on the editor:
  `CommandId(u32)` never reused (a removed command leaves a tombstone),
  a unique whitespace-free name, an `Owner`, a doc line, and an
  `Arc<dyn Fn(&mut Editor, &Context) -> Effects>` body. `Context` is
  `{ view, count, arg }`; commands never see keys. `run`/`run_named`
  are the only ways in (keys, the `:` line, plugins). `remove_owner`
  removes an owner's modes, key layers, commands, options, and hooks;
  the built-in owner cannot be removed.
- **Why:** PLAN 2.10/2.11: no privileged built-ins; Luau (Stage 11) only
  adapts this API. Running a command clones an `Arc` (no allocation).
- **Evidence:** `editor/command/tests.rs` (every built-in runs by name on
  empty and non-empty documents, with and without a view).
- **Reopen if:** commands need typed arguments beyond one string.

## 028 — Keymaps: layers, a trie per mode, input-time sequences

- **Date:** 2026-11-17 (Stage 7a)
- **Decision:** Helix-style notation (`C-s`, `A-z`, `S-left`, `g g`);
  a character key never carries Shift (`z` with Shift is `Z`). Each mode
  has layers ranked user config > plugins (later owners higher) >
  default config; `false` unbinds a lower layer's binding. Any change
  recompiles that mode's trie (sorted children, binary search). The
  pending sequence lives in the keymap; a key that does not continue it
  starts over from the root; an ambiguous prefix's own action runs when
  the next key does not continue it or arrives after
  `sequence-timeout-ms` of input time (no timer events, so replay is
  exact). Unbound printable keys are typed in modes with
  `insert_unbound`; elsewhere an unbound key is reported on the status
  line. `Editor::handle` handles no key itself.
- **Why:** PLAN 2.11 (everything rebindable, no hard-coded keys) and the
  allocation-free resolution PLAN Stage 7 asks for.
- **Evidence:** `keymap/tests.rs` (a property test against a naive
  buffer resolver), `tests/alloc.rs` (zero allocations resolving keys
  and handling normal-mode motions), `mode/tests.rs`
  (`without_the_default_keymap_no_key_does_anything`).
- **Trade-off:** a lone ambiguous prefix waits for the next key (the
  default keymap has none).

## 029 — Modes and the block cursor

- **Date:** 2026-11-17 (Stage 7a)
- **Decision:** modes are data (`insert_unbound`, `min_grapheme`,
  `extend`, a `cursor-shape-<mode>` option) held per view; built-ins
  normal, insert, extend, prompt, and question. In a `min_grapheme` mode
  the cursor is a grapheme: the last of a forward range, the first of a
  backward one. Motions run from it: a move makes the range that
  grapheme, an extend keeps the anchor grapheme. After every command
  (and on entering such a mode, and when a view opens) every empty range
  is widened to the grapheme after it, except at the end of the text
  (PLAN 2.5). `w`/`b` select words with Kakoune's rule for progress.
  `Editor::cursor_position` (the block's grapheme) drives scrolling, the
  line anchor, the status column, and the terminal cursor. Insert mode
  keeps every Stage 6 key, so the Stage 3–6 suites run in insert mode.
  `O` is one edit (the new line and the cursor before it), so it undoes
  with what is typed after it.
- **Why:** PLAN 2.5 (D1, selection-first modal editing).
- **Evidence:** `mode/tests.rs`; `random_events_never_panic` checks the
  minimum after every event; the renderer's random test compares frames
  with and without the anchor.
- **Trade-off:** typing in normal mode via `insert-text` or `a`/`i`
  follows the head; a paste in normal mode inserts at the head (after
  the block).

## 030 — Options and config: scopes, layers, field reads

- **Date:** 2026-11-17 (Stage 7a)
- **Decision:** typed, owned options resolved view → document → global
  → default (PLAN's language scope arrives with languages in Stage 9).
  Each view keeps a resolved `ViewOptions` (tab width, sequence timeout,
  normal-mode minimum), recomputed whenever any value changes; the
  undo-group pause is pushed into each document's history. Config is
  TOML, walked by hand so every entry is checked alone and a bad one is
  reported and skipped. The default keymap is `default-config.toml`,
  embedded and applied through the same function into the default layer
  (its `[options]` set defaults); the user's file is the user layer (its
  `[options]` set globals) and a reload replaces that layer and the
  global values as a whole. The binary reads the file (DECISIONS 020)
  and re-applies `--tab-width` after each load. Traces record the
  config's hash; `--replay` warns on a mismatch.
- **Why:** PLAN 2.11.
- **Evidence:** `config/tests.rs` (the PLAN acceptance config: rebind and
  unbind in every mode, options at runtime; bad entries; reload
  layering), `pty.rs` `a_config_file_binds_keys_and_reloads_at_runtime`.
- **Trade-off:** a reload also clears global values set with `:set`.

## 031 — Hooks: batches at the outermost call, bounded rounds

- **Date:** 2026-11-17 (Stage 7a)
- **Decision:** document-changed, selection-changed, mode-changed,
  view-opened/closed events queue while the editor works and are
  delivered when the outermost `handle` or `run` returns (or on
  `flush_events`): each subscriber gets the whole batch once if it holds
  a kind it wants. While subscribers run, nested calls queue rather than
  deliver; events they raise go to at most 8 further rounds, then are
  dropped with a message. Nothing is queued when there are no
  subscribers. The built-in native consumer cancels a pending key
  sequence and count when a view closes.
- **Why:** PLAN Stage 7 (batch payloads, a native consumer so Stage 11
  only adds a Luau adapter).
- **Evidence:** `hooks/tests.rs`; the bound was missing in the first
  version (a subscriber that ran a command delivered recursively) and
  the round-limit test caught it.
- **Trade-off:** ending the undo group on a mode change is done directly
  in `set_mode`, not by a hook: a hook runs after the command, too late
  for `o` (mode change and edit in one command). A deferred hook that
  changed selections also ended other views' undo groups, so the
  one-grapheme minimum for new views is applied synchronously too.

## 032 — Regex over the rope for selection commands

- **Date:** 2026-11-17 (Stage 7a)
- **Decision:** `regex-cursor` 0.1.5 runs `regex-automata`'s meta engine
  over the rope's chunks (`crate::search`), only inside each selection.
  Select, split, keep, remove, split-lines, and rotate-primary; a
  command that would leave no selection changes nothing and says so.
- **Why:** PLAN Stage 7 names `regex-cursor`; matching stays linear in
  the bytes searched whatever the pattern, and chunks never split a code
  point, so Unicode classes and word boundaries work.
- **Evidence:** `search.rs` (agrees with the `regex` crate on random
  Unicode text), `select/tests.rs`.

## 033 — Regex search: one cursor per search, not `find_iter`

- **Date:** 2026-11-17 (Stage 7b carried fixes; found by the 4,096-case
  property run with small rope leaves)
- **Decision:** `Matcher::find_in` runs each search from a fresh cursor
  placed on the chunk holding the search start (binary search over chunk
  offsets), instead of regex-cursor's `find_iter`. After a non-empty
  match the next search starts at its end; after an empty one, at the
  next char, as `find_iter` does.
- **Why:** regex-cursor 0.1.5's literal strategy (a pattern that is an
  alternation of literals, e.g. `é|e\u{301}`) reads into the next chunk
  to confirm a match and never moves the cursor back (`Pre::search` and
  `literal::find` do not call `Input::move_to`, unlike the PikeVM and DFA
  paths; `set_span` only moves forward). `find_iter`'s next search then
  starts in the later chunk and misses a match that begins before it:
  `"ée\u{301}"` split as `["ée", "\u{301}"]` found `[0..2]`, not
  `[0..2, 2..5]`. Any file where such a match crosses a rope leaf
  boundary was affected (select, split, keep, remove).
- **Evidence:** `search.rs` `matches_across_every_chunk_split` (every
  split of six strings; fails on `find_iter`), the property
  `matches_regex_over_random_chunks` (fails on `find_iter` at 4,096
  cases), and the committed regression seeds in
  `proptest-regressions/search.txt`.
- **Trade-off:** O(log chunks) per match to place the cursor; one more
  `Vec` per call (chunk offsets).
- **Reopen if:** regex-cursor repositions the cursor at the start of every
  search (then `find_iter` is fine again; the tests above decide).

## 034 — Undo groups are bounded by size

- **Date:** 2026-11-17 (Stage 7b carried fixes; PLAN rev. 3 Appendix B 1)
- **Decision:** a typing commit merges into the open group only while
  the bytes the group's commits inserted and deleted stay within
  `undo-group-max-bytes` (an option, default 64 KiB; 0 turns grouping
  off). Past it, the commit starts a new node, which opens a new group.
- **Why:** merging composes the whole group's change sets on every key, so
  one unbroken run cost O(run) per key. Measured before, one run of keys
  1 ms apart: 1.7 µs per key at 10,000 keys, 41 µs at 640,000 with a
  28.7 ms worst key, 26 s in total. After: 1.7 / 2.4 / 2.7 / 2.7 µs per
  key at 10k / 160k / 640k / 1M keys, worst 59 / 100 / 147 / 256 µs,
  1.7 s for 640,000 keys.
- **Evidence:** `a_long_typing_run_splits_at_the_group_size_bound`
  (fails without the bound), `the_default_group_bound_keeps_ordinary_typing_in_one_node`,
  the options test for the new option.
- **Alternatives:** append to the head node's insert in place (no
  re-composition at all, but only for the single-cursor, same-position
  case, and a second code path for history); a key-count bound (does
  not bound bytes).
- **Trade-off:** typing more than 64 KiB without a pause undoes in
  several steps.
- **Reopen if:** an in-place merge for the common case shows a
  measurable gain.

## 035 — Hooks queue only kinds someone wants

- **Date:** 2026-11-17 (Stage 7b carried fixes; amends 031)
- **Decision:** the hook registry keeps the union of the live
  subscribers' kinds; `emit` queues an event only if its kind is in it
  (O(1); it used to scan the subscribers). A batch therefore holds only
  kinds some subscriber wants, not every event of the call.
- **Why:** the built-in view-closed consumer is always subscribed, so
  "nothing is queued without subscribers" never held: every edit queued
  and delivered a document and a selection event nobody wanted.
- **Evidence:** `only_wanted_kinds_are_queued` (fails on the old `emit`);
  `subscribers_get_only_batches_of_their_kinds` updated for the batch
  contents.

## 036 — Kitty keyboard flag, pushed without a query

- **Date:** 2026-11-17 (Stage 7b carried fixes; PLAN rev. 3 2.9)
- **Decision:** entering the terminal pushes the kitty protocol's
  disambiguate-escape-codes flag; every restore path (quit, error,
  panic, signals, suspend) pops it first, while still on the alternate
  screen. The `kitty-keyboard` option (default on) turns it off; a config
  reload pushes or pops at once.
- **Why:** without it an escape sequence split across reads arrives as
  Esc and literal keys, which in a modal editor leaves insert mode and
  runs commands. No support query: crossterm's blocks for up to 2 s on a
  terminal that does not answer.
- **Evidence:** `flash-term` `terminal` tests (sequence order); pty
  `the_keyboard_flag_is_pushed_and_a_config_turns_it_off`, and every pty
  test now checks the flag is popped after the last push.
- **Trade-off:** a terminal that misreads the private `CSI > 1 u` would
  show it; not observed, and not tested on real terminals beyond the pty.
- **Reopen if:** a terminal in use mishandles it (then query
  asynchronously instead).

## 037 — An event's time is when it was read

- **Date:** 2026-11-17 (Stage 7b carried fixes; amends 018)
- **Decision:** the frontend passes `handle_at` (and records as `t_ns`)
  the time the input thread read the event, measured from the session
  start, not the time the main loop dequeued it.
- **Why:** after a stall on the main thread, dequeue times bunch up, so
  undo grouping and key-sequence timeouts followed the stall, not the
  typing.
- **Evidence:** `latency::event_time_is_read_time_not_now`.

## 038 — Saves and opens run on an I/O thread

- **Date:** 2026-11-17 (Stage 7b carried fixes; amends 020)
- **Decision:** the binary runs `Request::Save` and `Request::Open` on one
  I/O worker thread (`apps/flash/src/io.rs`), in order; results return
  through the main channel and are applied on the main thread. A save
  writes an `Editor::save_snapshot` (O(1) text clone, BOM, expected disk
  state, and the history node), which also closes the open undo group;
  `Editor::saved_node` marks that node saved, so typing during the save
  stays modified. A second save of a document still being saved waits
  for the first. Quit treats a document whose head a running save is
  writing as about to be saved: it waits (as `:wq` does) instead of
  asking. On exit the loop waits up to 30 s for running jobs. If the
  worker is gone, a job runs inline.
- **Why:** 282 ms to save and 220 ms to load 100 MB were spent inside the
  event loop.
- **Evidence:** `io_tests.rs` (off-thread save, deferred second save
  without a false conflict, open, exit waits for a running save; making
  the second save start at once fails), `a_save_marks_its_snapshot_not_later_typing`
  (fails without the checkpoint), `quit_waits_for_a_save_of_the_current_text`,
  pty `a_large_save_does_not_block_typing` (32 MiB; keys typed after
  Ctrl+S are drawn before "saved"; fails with the inline path).
- **Trade-off:** a save's outcome arrives later; the status line says
  "saving …" meanwhile. Replay still drops requests.
- **Reopen if:** watching files or crash recovery need a different I/O
  owner.

## 039 — Measuring after idle, and bytes per frame

- **Date:** 2026-11-17 (Stage 7b carried fixes; PLAN rev. 3 section 4)
- **Decision:** `FLASH_BENCH_IDLE_US` makes the latency and editor
  benches pause before each timed sample (`benches/common::idle`), and
  their JSON says so (`idle_us`). The editor bench, the interactive log,
  and replay report bytes written per frame (`frame_bytes`). Cells
  changed per frame needs the cell grid of Stage 7c and is not measured
  yet.
- **Why:** the 7a pty run cost about ten times the hot loop for the same
  work, and timing to `flush` cannot see what a frame costs the terminal.
- **Evidence** (`apps/flash/benches/editor.rs`, release, same machine;
  `bench/results/stage-7b-editor{,-idle}.jsonl`), ns p50 / p99, and frame
  bytes p50:

  | fixture, viewport | hot | idle 5 ms | frame bytes |
  |---|---|---|---|
  | small 80×24 | 25,212 / 45,391 | 178,117 / 420,105 | 666 |
  | medium 80×24 | 41,692 / 103,668 | 256,663 / 665,793 | 823 |
  | medium 200×60 | 73,792 / 176,399 | 372,600 / 811,076 | 1,746 |
  | unicode 200×60 | 73,208 / 156,540 | 419,527 / 962,455 | 2,107 |

  The same event costs 5–7× more after a 5 ms pause, close to the 7a
  pty run's 280 µs p50: most of the gap between in-process benches and
  the interactive path is the pause between keys (caches, CPU idle
  states), not the input thread. The hot numbers match Stage 7a's.
  Every frame is a full redraw, so a one-character edit writes about a
  screen's worth of escapes and text; Stage 7c's renderer is judged
  against these sizes.

## 040 — A display-line layout cache replaces the line anchor

- **Date:** 2026-11-17 (Stage 7b; PLAN rev. 3 Stage 7b item 2; supersedes
  023's anchor and 025)
- **Decision:** `flash_core::layout::Layout`, one per view, answers where
  an offset is (logical column, wrapped row, row start), how many rows a
  line has, and where to start drawing a line or row. Lines of 2 KiB or
  more keep *marks* at least 512 bytes apart (row starts when wrapping,
  grapheme boundaries otherwise): offset, logical column, row, and `dep`,
  how far the layout read to place the mark (a row start depends on the
  grapheme that did not fit; a column only on the text before it). On a
  new revision a mark is kept only if `RevisionLog::map_untouched` shows
  its line untouched from the line start to `dep`, and is shifted with
  the line; the kept marks are a prefix (the property is monotone in
  `dep`, so a binary search finds it), and the last kept one is dropped
  if an edit right at it made it a non-boundary. Marks are extended
  lazily, as far as a query needs; a walk to the left column leaves a
  mark where it stopped (at least 16 bytes on). The last location found
  (the *hot point*, on any line) is kept by the same rule and is where
  the next query walks from, forward or backward over non-tab graphemes.
  At most 128 long lines are cached (LRU). Vertical motion takes
  optional column hints (`motion::Columns`) the layout provides.
- **Why:** soft wrap needs row starts for every visible line, and the
  Stage 6 checkpoints answered one question (the primary head's column)
  for one line. Marks generalise them: one mechanism for columns, rows,
  and the left edge, kept valid by the same revision-log rule.
- **Evidence:** `layout/tests.rs`: a property test against laying each
  line out from its start under random edits, tab widths, and wrap widths
  (locate, row counts, rows, the left-edge start, column extension,
  hinted against plain vertical motion, row motion cached against fresh);
  mutations that keep one extra mark or read one grapheme less are
  caught; `an_insert_joining_clusters_at_a_mark_drops_it` and
  `appending_a_combining_mark_at_the_end_drops_points_there` pin the
  boundary re-check (random edits did not find it in 2,000 cases);
  `queries_on_a_long_line_walk_near_the_offset`;
  `local_edits_on_a_long_line_do_not_walk_it`; the random editor test
  checks the cursor's location and visibility (soft wrap in half the
  runs); the random render test compares frames with and without the
  cache. The hinted-motion property found two bugs in the wiring before
  commit (the scan restarted at the line start; a swapped tuple). The
  latency bench found the first version 10–13× slower per key on the
  1 MB single line (walks of up to 1 KiB from a mark on every key) and
  slower on short lines (walked from their start): the hot point,
  prefix-only dependencies, stop marks, and skipping short visible lines
  by scanning for their newline brought it back (stage-7b.md F, G).
- **Trade-off:** a jump along a long line (End on a line just split, a
  search result) walks from the last mark: O(distance), about 26 ms on
  the 1 MB `one-line` fixture, as before. Marks after an edit are
  dropped, not shifted (shifting is valid only across tab-free text,
  which would need a per-mark flag).
- **Reopen if:** jumps along long lines matter (shift marks across
  tab-free text), or Stage 9 highlighting wants per-line layout caching.

## 041 — Soft wrap: greedy rows, logical vertical motion, g j / g k

- **Date:** 2026-11-17 (Stage 7b)
- **Decision:** the `soft-wrap` option (default off). A row holds at most
  the view's width; it ends after its last space or tab when the next
  grapheme does not fit, else before that grapheme; a grapheme wider
  than the row gets one of its own; the cursor cell after a line's last
  grapheme counts, so a full last row is followed by an empty row. Tabs
  expand on the logical column. The view scrolls by rows (`top_row`);
  there is no horizontal scroll. `j`/`k` and the arrows move by logical
  lines (as vim); `row-up`/`row-down` (`g k`/`g j`) move by rows with a
  goal column within the row, and are exactly up/down without wrapping.
- **Alternatives:** Unicode line breaking (UAX #14; a new dependency and
  lookahead past one row), wrap at graphemes only (breaks words), moving
  by rows on `j`/`k` (surprising with counts and in macros).
- **Evidence:** `rows_break_after_spaces_else_at_graphemes`,
  `row_motion_moves_by_wrapped_rows`, the emulator tests
  `soft_wrap_draws_rows_and_the_cursor_on_its_row` and
  `soft_wrap_scrolls_by_rows_inside_a_long_line`, the random tests.
- **Reopen if:** users want UAX #14 breaking or indented continuation
  rows.

## 042 — Search: incremental, off the main thread for large documents

- **Date:** 2026-11-17 (Stage 7b)
- **Decision:** `/` and `?` search as the pattern is typed, from where the
  search started, wrapping around; Enter keeps the match and pattern,
  Esc restores both. `n`/`N` repeat (in extend mode adding the match as a
  new selection), `*` searches for the selected text (escaped), `:noh`
  stops the underlining. Forward searches start after the primary
  selection (a match at the cursor is skipped, as in vim), backward ones
  before its start. The regex sees the whole text from any start (a
  cursor over rope chunks via `chunk_at_byte`). Documents of 256 KiB or
  more are searched by `Request::Search` (a snapshot, the revision, the
  pattern) on a search thread with a one-job latest-wins slot; only the
  latest search's result is applied, mapped forward through the revision
  log if the text changed, else dropped with a message. A replay runs
  searches inline.
- **Why:** PLAN Stage 7 (search off the main thread for large buffers,
  without blocking input); requests keep the core free of threads and
  replays exact (DECISIONS 020).
- **Evidence:** `search.rs` (against regex-automata on the whole string,
  also with tiny leaves), `editor/find/tests.rs` (including stale and
  superseded results; removing the id check or the mapping fails it),
  `searcher.rs`, pty `searching_a_large_file_finds_the_match` (1 MB).
- **Trade-off:** a search that has started cannot be cancelled
  (regex-cursor has none); its result is ignored if superseded. A
  backward search scans from the start of the text. Matches are
  underlined only within what each drawn line or row shows (at most
  4 KiB from where drawing starts): a match crossing a wrapped row break
  is not underlined (Stage 7c draws per line).

## 043 — Replace is `:s` and `:%s` over selections or the text

- **Date:** 2026-11-17 (Stage 7b)
- **Decision:** `:s/pattern/replacement/` replaces every match inside the
  selections, `:%s/…/…/` inside the whole text; the first character is
  the delimiter (a backslash escapes it), flag `i` ignores case (`g` is
  accepted and implied), `$1`/`${name}`/`$$` expand from captures read
  from the rope. One transaction, one undo step. Selection-first editing
  still has its own way: select matches (`s`), then change (`c`).
- **Why:** PLAN Stage 7 asks for replace; `:s` is what users of modal
  editors type, and doing it as one change set keeps undo whole.
- **Evidence:** `replace_in_selections_and_in_the_whole_text`,
  `substitution_specs_parse`, `replacements_expand_captures`.
- **Trade-off:** replacing runs on the main thread (a one-off command;
  `:%s` over 100 MB blocks while it runs).

## 044 — Frames are written cell by cell from a composed grid

- **Date:** 2026-11-17 (Stage 7c)
- **Decision:** every frame is composed into a cell grid (views,
  separators, the status or prompt line; `flash-term/src/grid.rs`) and
  compared with the grid the terminal shows; only changed cells are
  written, runs of changes within 4 cells joined (`Strategy::Cells`, the
  default). `FLASH_RENDER=full|rows` keep the alternatives for
  measurement. The status line's latency readout is an option
  (`status-latency`, off), so an idle frame writes nothing.
- **Alternatives:** a full redraw per frame (7b); rewriting each changed
  row (`Rows`).
- **Why:** PLAN section 4 judges renderers by bytes and cells first: a
  cursor-only move should write tens of bytes, a one-character edit about
  a line.
- **Evidence:** editor bench (`apps/flash/benches/editor.rs`, release,
  insert-mode key pattern), frame bytes p50 / p99 and cells p50:

  | fixture, viewport | full | rows | cells |
  |---|---|---|---|
  | small 80×24 | 595 / 975, 1,920 | 325 / 795, 240 | 113 / 669, 37 |
  | medium 200×60 | 1,678 / 2,374, 12,000 | 1,207 / 2,021, 3,000 | 761 / 1,683, 378 |
  | one-line 80×24 | 430 / 432, 1,920 | 128 / 224, 80 | 50 / 148, 1 |
  | unicode 200×60 | 2,270 / 5,252, 11,900 | 1,727 / 3,962, 2,729 | 1,007 / 3,602, 210 |

  pty, 1 MB, 400 keys, three runs (`bench/results/stage-7c-paths.jsonl`):
  37,852 bytes in all with cells, 80,247 with rows, 270,749 full. On a
  link read at 256 bytes per millisecond (about 256 KB/s), key to the
  frame's last byte p95 / p99: cells 2.2–2.3 / 2.5–2.7 ms, rows
  2.4–2.5 / 5.7–6.1 ms, full 7.2–7.3 / 7.6–8.0 ms. Interactive (500 keys
  5 ms apart): frame bytes p50 65, cells p50 5 (7b: 558 bytes, a whole
  screen). `small_changes_write_few_bytes`: a cursor move under 64 bytes,
  a typed character under 120.
- **Trade-off:** composing the grid costs CPU the 7b renderer did not
  spend. Same machine and day, interactive render stage p50 95–106 µs
  (7b) → 229–264 µs (7c); editor bench small 200×60 p50 91–104 µs →
  230–355 µs. A write per cell is about 24 ns (`CompactString` cells),
  reset and compare 8–15 ns per cell. Every target in section 4 is still
  met (event to flush p99 well under 2 ms). No writer thread: the slow
  link costs cells 2.7 ms p99, which does not justify one (PLAN Stage 7).
- **Reopen if:** frame CPU matters more than bytes (local terminals),
  or the grid is made cheaper: `Copy` cells with a side table for long
  graphemes, or composing only rows whose inputs changed.

## 045 — The main thread polls the terminal; no input thread

- **Date:** 2026-11-17 (Stage 7c)
- **Decision:** the main loop blocks in one `poll(2)` over the terminal
  and a wake pipe (`apps/flash/src/source.rs`, `Polled`); the search,
  I/O and signal threads send down the channel and write a byte to the
  pipe; `SIGWINCH` is forwarded as a wake-up, since crossterm reads
  resizes from its own pipe. When the terminal is readable, crossterm's
  own parser reads it on the main thread (`poll(0)` then `read`), so the
  parser is unchanged. `FLASH_INPUT=thread` restores the input thread.
- **Alternatives:** the Stage 6 input thread blocking in crossterm's
  `read` and sending each event down the channel; replacing crossterm's
  input half with our own parser (not needed: crossterm's `poll(0)` reads
  what the outer `poll` saw).
- **Why:** PLAN 2.8 revision 3 asks for the experiment, to be adopted
  only if the gain repeats and the parser is covered by tests. The
  hand-off is pure wake-up cost: 104–125 µs p50 in the interactive log
  this session (7a: 86 µs).
- **Evidence:** pty side, key written to its frame's first byte arriving
  (`input_and_output_paths`, release, 1 MB, 400 keys 5 ms apart, three
  runs), µs p50 / p99:

  | strategy | input thread | main thread |
  |---|---|---|
  | cells | 921 / 1,416; 963 / 1,366; 930 / 1,354 | 873 / 1,314; 816 / 1,211; 811 / 1,170 |
  | full | 858 / 1,270; 837 / 1,309; 868 / 1,121 | 777 / 1,204; 792 / 1,054; 705 / 1,242 |

  Lower in every run, by 50–150 µs at p50. Interactive log (event read
  → flush, three runs each; `stage-7c-interactive.jsonl`), µs p50 / p99:
  input thread 416 / 674, 437 / 739, 411 / 768; main thread 334 / 543,
  334 / 525, 318 / 589 (its queue stage is about 1 µs by construction:
  the read time is taken on the main thread, so only the pty-side
  numbers compare the designs fairly). Tests: the whole pty suite passes
  with either design; `the_polled_input_loop_types_resizes_and_saves`
  and `the_threaded_input_loop_types_resizes_and_saves` (keys, a
  resize, a save reported by the I/O thread, restore).
- **Trade-off:** a slow frame now delays reading the next key (it waits
  in the kernel's buffer, not our channel); events still carry their
  read time. The pty harness now waits for the master to drain after the
  child exits: the faster exit exposed a race (2 failures in about 18
  runs of the panic test, none in 25 after the fix).

## 046 — Search highlights: whole-text context, visible windows, kept between frames

- **Date:** 2026-11-17 (Stage 7 review fixes)
- **Decision:** the renderer underlines matches found by
  `Matcher::find_window`: non-empty matches starting inside a window, the
  regex reading the whole text as context and at most 1 KiB past the
  window (`render/highlight.rs`, `OVERRUN`). A window is what one drawn
  line shows (from the layout's mark before the left column to the last
  visible grapheme) or a run of wrapped rows. Matches are kept per
  (document, revision, window) and reused by the next frame; a pattern
  change drops them. `Renderer::highlight_bytes` counts the bytes a
  frame searched.
- **Alternatives:** searching each line's slice (anchors and word
  boundaries then differ from search navigation: `^foo` underlined after
  a newline); up to 64 KiB per line per frame (the 7b code); caching per
  line keyed by revision only (stale after horizontal scroll).
- **Why:** the Stage 7 review measured 80 ms to compose an unchanged
  80×24 frame of 24 lines × 70,000 `a` under `.`, and found the anchor
  mismatch.
- **Evidence:** `render/tests.rs` (`highlighting_keeps_the_whole_text_as_context`,
  `unchanged_frames_do_not_search_again`,
  `highlight_work_is_bounded_by_the_visible_text`),
  `search::tests::find_window_keeps_context_and_stops_at_the_window`.
  Editor bench, the review's case (release, 80×24, cells), ns
  p50 / p99 / max, before → after:

  | | before | after | after, no highlight |
  |---|---|---|---|
  | unchanged frame | 139,157,782 / 174,830,133 / 235,450,776 | 192,753 / 207,935 / 248,448 | 175,122 / 195,474 / 247,180 |
  | event (key pattern) | 123,739 / 134,449,371 / 169,064,559 | 105,356 / 481,431 / 70,952,789 | 79,694 / 216,197 / 71,380,226 |

  The 71 ms maximum is the same with highlighting off: End on a
  70,000-byte line (DECISIONS 040), not highlighting.
- **Trade-off:** a match longer than its window plus 1 KiB is underlined
  only that far; a match that starts before a window (left of the
  layout's mark) is not underlined in it. Both are display-only: search
  navigation is unaffected.

## 047 — Search results are checked, not trusted; `:s` delimiters stay literal

- **Date:** 2026-11-17 (Stage 7 review fixes; amends 042 and 043)
- **Decision:** every change of the pattern (`*`, `:s`, `:%s`, typing in
  the prompt) drops the pending background search. A result computed
  against an older revision is applied only if, after mapping its ends,
  the current matcher matches exactly that span with the whole text as
  context (`Matcher::matches_at`, an anchored search). Esc in the search
  prompt restores the highlight visibility with the pattern. In
  `:s/…/…/`, a backslash before the delimiter keeps the delimiter
  literal in each part: in the pattern it stays escaped when it is a regex
  meta character (`:%s|a\|b|X|` replaces the text `a|b`), in the
  replacement a `$` delimiter becomes `$$`. A backward search reads from
  the start only up to the first match at or after its origin, and to
  the end only when it wraps.
- **Alternatives:** checking the revision log for changes inside the
  span (needs per-revision change sets kept for this); stripping the
  backslash (the 7b behaviour, which turned a literal `|` into
  alternation).
- **Why:** Stage 7 review findings: a stale job selected `needle` after
  `*` changed the pattern; mapped ends selected `nQeedle` after an edit
  inside the match; backward search took 14 ms on 1 MiB for a match at
  byte 2.
- **Evidence:** `editor/find/tests.rs` (`star_drops_a_pending_search_for_the_old_pattern`,
  `replace_drops_a_pending_search`, `a_match_edited_during_the_search_is_dropped`,
  `a_match_edited_around_is_still_selected`, `esc_restores_highlight_visibility`,
  `an_escaped_meta_delimiter_stays_literal`); `search.rs`
  (`matches_at_checks_the_exact_span_with_context`,
  `previous_before_does_not_scan_the_suffix`,
  `previous_before_matches_the_reference`).
- **Trade-off:** revalidation costs one anchored search per stale
  result; a backward search still reads from the start of the text up to
  its origin (regexes search forward).

## 048 — After a prefix's own action, the next key starts over in the new mode; splits copy view options

- **Date:** 2026-11-17 (Stage 7 review fixes)
- **Decision:** when a pending prefix that is also bound (`g`, with
  `g g`) is not continued, its action runs; if that changes the input
  mode (or opens a prompt), the key is resolved again in the new mode.
  A split gives the new view a copy of the view-scoped option values of
  the view it splits (as vim copies window-local options), and option
  changes re-lay out every view on screen, not only the focused one.
  Key identifiers in the trie carry a tag above any `char` value, so
  characters, special keys and function keys never collide.
- **Alternatives:** dropping the key after a mode change (surprising:
  the user typed it); resolving split views from their own empty scope
  (loses a local tab width the user just set).
- **Why:** Stage 7 review: `g`→`insert-mode` then `x` ran normal-mode `x`;
  U+100000 typed as Enter; the second pane kept an unwrapped layout after
  `soft-wrap` was turned on.
- **Evidence:** `editor/tests.rs` (`a_key_after_a_mode_changing_prefix_uses_the_new_mode`,
  `a_key_after_a_prompt_opening_prefix_goes_to_the_prompt`,
  `supplementary_characters_insert_themselves`,
  `option_changes_reconfigure_every_visible_split`,
  `a_split_copies_view_scoped_options`,
  `many_splits_on_the_widest_screen_do_not_overflow`);
  `keymap/tests.rs` `every_key_has_its_own_sort_key`; `tiles.rs`
  `repeated_splits_at_the_largest_area_stay_inside`.

## 049 — Intent travels with the state it belongs to: save destinations, new documents, visible views, search drafts

- **Date:** 2026-11-17 (Stage 7c architecture review, R1, R2, R4, R7;
  `docs/reviews/stage-7c-architecture-review.md`)
- **Decision:** four state transitions are made explicit instead of
  being rebuilt from other state.
  - The overwrite question carries the destination that conflicted
    (`PromptKind::Overwrite { doc, path }`; `PromptKind` is `Clone`, not
    `Copy`, and `Prompt::kind` returns a reference). Yes forces a save to
    that path, never to the document's own.
  - Every new empty document comes from `Editor::new_document`, which
    applies `default-line-ending`: a scratch document, a file named on
    the command line that does not exist yet (made after the config is
    read), and a missing file opened later. Loaded files keep the line
    ending they have.
  - After every event and every public commit, undo, redo or goto, each
    view on screen whose layout is behind its document is re-scrolled
    (`Editor::sync_visible`): current layout, a top line inside the
    text, the cursor's location, the cursor shown. Views off screen are
    synchronized when shown. The check is O(views on screen) when
    nothing changed.
  - Enter in the search prompt on a pattern that does not compile keeps
    the prompt open with the error; the last valid pattern stays the
    preview, and Esc restores the search from before the prompt.
- **Alternatives:** looking the destination up again on confirmation
  (the bug); a dirty flag per view set by the document (the revision
  comparison already says it); synchronizing views inside the renderer
  (mutable repair in a read-only pass); accepting the last valid prefix
  or cancelling on Enter (silently does something other than what the
  prompt shows).
- **Why:** the review reproduced, in a real pty, `:w destination` + yes
  writing the original file; a sibling pane blank after its lines were
  deleted, and 8.4 ms frames typing at the end of a 100,000-byte line
  shown twice; a missing file saved with LF under a CRLF default; Enter
  on `a[` accepting `a`.
- **Evidence:** `commands_tests.rs`
  (`overwrite_confirmation_saves_to_the_path_that_conflicted`,
  `overwrite_confirmation_saves_a_scratch_document`,
  `a_snapshot_conflict_confirms_the_snapshot_path`,
  `a_missing_file_opened_later_takes_the_default_line_ending`,
  `new_documents_take_the_default_line_ending`,
  `a_loaded_file_keeps_its_line_ending`); `editor/tests.rs`
  (`deleting_most_of_a_shared_document_keeps_the_sibling_valid`,
  `typing_keeps_the_sibling_valid`, `undo_and_redo_keep_the_sibling_valid`,
  `a_horizontally_scrolled_sibling_follows_a_shortened_line`,
  `a_wrapped_sibling_follows_a_shortened_document`,
  `typing_on_a_long_line_shown_twice_walks_only_near_the_cursor`);
  `find/tests.rs` (`enter_on_an_invalid_pattern_keeps_the_prompt`,
  `esc_on_an_invalid_pattern_restores_the_previous_search`,
  `an_invalid_pattern_drops_a_pending_search`); pty
  (`confirming_an_overwrite_writes_the_file_asked_for`,
  `a_new_file_takes_the_configured_line_ending`). Editor bench `long-x`
  (100,000-byte line, 80×24, cells, a key plus its frame, ns, same
  day): one view p50 46,232 / p99 50,186; two views before 8,552,230 /
  8,939,484, after 47,975 / 53,039.

## 050 — A disputed cluster repaints what it may overdraw

- **Date:** 2026-11-17 (Stage 7c architecture review, R3)
- **Decision:** a grid cell holding a cluster terminals disagree on
  records `spill`: how many cells past its own a terminal that draws it
  per char may cover (per-char width minus cluster width). The cells
  emitter extends a changed run over those cells, so they are written
  again after the cluster (the cursor is placed explicitly there, as
  before). A cluster whose spill would cross the screen's right edge is
  drawn as U+FFFD padded with blanks (`Grid::put_disputed`): there a
  terminal would wrap, or scroll at the bottom right, which no later
  cursor move repairs. The renderer tests' per-char terminal now fails
  on any char that would wrap instead of clipping it.
- **Alternatives:** moving the cursor only (the 7c behaviour: the
  cursor is right, the overdrawn neighbours stay wrong); replacing every
  disputed cluster (loses emoji on terminals that draw them right);
  full rows whenever a row holds one (more bytes for every edit near an
  emoji).
- **Why:** the review showed `👩‍💻` written into `abcd|RIGHT` by a
  cell-diff frame leaving `|R` overdrawn on a per-char terminal, where a
  full frame repaired it; across a split that is the separator and the
  next pane.
- **Evidence:** `render/tests.rs`
  (`an_incremental_frame_repairs_what_a_disputed_cluster_overdraws`, all
  three strategies, both terminal models;
  `a_disputed_cluster_beside_a_separator_leaves_it_intact`;
  `a_disputed_cluster_never_wraps_at_the_right_edge`).
- **Trade-off:** a few more bytes in a frame that writes a disputed
  cluster; one at the last columns of the screen is shown as U+FFFD
  even on a terminal that would draw it right.

## 051 — Keys first, but not forever; telemetry kept only when reported

- **Date:** 2026-11-17 (Stage 7c architecture review, R5, R6)
- **Decision:** the polled source takes at most 16 terminal events in a
  row (`INPUT_RUN`) before it looks at the channel (signals, save, open
  and search results); otherwise keys keep priority. The threaded
  design is one FIFO channel: a message waits only behind the keys
  queued before it (bounded, but that backlog is not). Per-event timings are
  kept only with `FLASH_LATENCY_LOG` (and in replays), at most
  `MAX_SAMPLES` = 262,144 (16 MiB), the most recent; otherwise only the
  last timing is kept, for `status-latency`. Frame stages (layout,
  flush, frame bytes, frame cells) are summarised once per frame, not
  once per event of a batch; the JSON keys are unchanged.
- **Alternatives:** alternating sources on every call (costs a channel
  check per key with no benefit); a separate thread for telemetry;
  zeros for frame fields of the other events of a batch (pulls the
  percentiles down).
- **Why:** the review's probe took 64 input events and none of a queued
  control message; the interactive loop kept a 64-byte sample per event
  for the whole session with logging off.
- **Evidence:** `source.rs` `endless_input_does_not_starve_the_channel`
  (failed before: 18 inputs, no message); `latency.rs`
  (`disabled_stages_keep_only_the_last_timing`,
  `recording_keeps_at_most_its_cap`, `a_batch_frame_is_counted_once`).
  The pty guard `a_signal_is_served_while_keys_keep_arriving` (both
  designs, SIGTERM under a continuous key stream) passed before the fix
  too: a pty drains between the writer's bursts, so it checks bounded
  progress, not the starvation itself.

## 052 — An in-place save flushes its backup's name before truncating

- **Date:** 2026-11-17 (Stage 7c architecture review, R9)
- **Decision:** the in-place path (hard links, ownership) flushes the
  backup's directory entry (`Phase::BackupDir`) after flushing its
  content and before truncating the target; if that fails, the backup
  is removed and the save fails before anything is truncated. After the
  backup is removed the directory is flushed again, and `dir_synced`
  reports whether that worked (it was `true` unconditionally). The
  atomic path sets the temp file's permissions before flushing it, so
  the rename publishes flushed metadata.
- **Alternatives:** best effort for the backup's entry (a crash could
  leave a truncated target and no backup name); no in-place save on
  file systems that refuse directory flushes (the outcome now, with an
  error naming the phase, rather than a silent weaker guarantee).
- **Why:** the review found the backup's entry never flushed and the
  flush status reported without being done. Static finding: no crash
  or power-loss experiment was run, here or by the review.
- **Evidence:** `file/tests.rs` (`an_unflushed_backup_stops_the_in_place_write`,
  `an_in_place_save_reports_the_directory_flush`,
  `permissions_are_set_before_the_flush`).
- **Trade-off:** on a file system that refuses directory flushes, a
  file with hard links (or another owner) cannot be saved; the error
  says which phase failed.

## 053 — Two toolchain minimums: 1.85 to build, 1.88 to test

- **Date:** 2026-11-17 (Stage 7c architecture review, R8)
- **Decision:** `rust-version = "1.85"` stays and means the libraries
  and the binary. Tests and benchmarks need 1.88 (proptest 1.12; criterion
  0.8 needs 1.86). Both are written next to `rust-version` in the root
  `Cargo.toml`. No development dependency is pinned back.
- **Alternatives:** raising `rust-version` to 1.88 (raises the
  application's minimum for a test dependency); pinning older proptest
  and criterion (older property-test engine, for a toolchain nobody
  here uses).
- **Why:** the review found the declared 1.85 did not describe the
  test toolchain.
- **Evidence:** `cargo metadata`: the highest `rust-version` among normal
  dependencies is 1.85 (toml, indexmap, hashbrown, unicode-segmentation);
  among all, proptest 1.88 and criterion 1.86. The code has no
  let-chains (1.88), and clippy's `incompatible_msrv` checks standard
  library use against 1.85 on every clippy run.
  `cargo +1.90.0 test --offline --workspace --no-run` builds every target.
  Not verified: a build on 1.85 or 1.88 (neither is installed); no CI job
  exists.
- **Amended 2026-11-19 (owner's review of Stage 10, stage-10.md G.2):**
  "the code has no let-chains" stopped being true in Stage 9 (two) and
  Stage 10 (one): edition 2024 on a 1.88+ compiler accepts them, and
  clippy's `incompatible_msrv` checks library APIs, not syntax, so
  nothing here caught it. They are nested `if`s again (`0658658`). The
  guard remains a 1.85 compile, which is still not run here (no 1.85
  toolchain; the sandbox cannot install one). A CI job on 1.85 would
  be the guard.

## 054 — Follow-up review: one preparation boundary, a typed `:wq`, true cluster widths, frames counted apart

- **Date:** 2026-11-17 (Stage 7c follow-up review,
  `docs/reviews/stage-7c-follow-up-review.md`; amends 049–051)
- **Decision:**
  - Visible views are brought up to date at the end of
    `Editor::flush_events`, which every `handle` and `run` reaches at
    its outermost level after hook delivery has settled (and which a
    frontend calls after direct API use). A named command, a composed
    command, and a hook that edits after a key all leave every visible
    view current. One check per visible view, O(1) when current.
  - `:wq` is a typed intent, `QuitAfter::Save(doc)`, replacing the
    editor-wide `quit_after_save` flag; a quit waiting for saves in
    progress is `QuitAfter::Saves`. The quit happens only after a
    *successful* save of that document (then `quit` asks if anything is
    still unsaved, e.g. text typed during the save); a conflict keeps
    the intent while the overwrite question is open; a failure, a
    declined overwrite, or a cancelled or empty save-as cancels it.
    Another document's save never fires it.
  - A disputed cluster is judged by its full per-char width: the
    U+FFFD fallback is taken when that width would cross the right
    edge or exceeds what a cell records (spill > 255), never after
    saturating it. Text and prompt/status drawing share the path.
  - Frame statistics come from their own samples (`Frame`), one per
    frame written, including frames caused only by a worker's result;
    event statistics from `Timing`. Each 32 bytes; `MAX_SAMPLES` of each
    is 16 MiB together.
- **Alternatives:** adding a sync call to `run` as well (misses hook
  edits delivered after it); keeping a boolean and checking the save's
  result (still inherited by an unrelated save after a cancelled
  save-as); widening `Cell::spill` to `u16` (moves the limit, keeps the
  saturation bug class).
- **Why:** the follow-up review reproduced stale layouts after
  `run_named("insert-text")` and after a selection hook's edit; `:wq
  existing` on an unmodified file exiting without writing; a cancelled
  `:wq` save-as quitting at a later save; a 201-person ZWJ cluster (402
  cells per char) written raw on a 300-column screen.
- **Evidence:** `editor/tests.rs`
  (`a_named_edit_keeps_every_visible_view_current`,
  `a_composed_command_keeps_every_visible_view_current`,
  `a_hook_edit_after_a_key_keeps_every_visible_view_current`);
  `commands_tests.rs` (`wq_onto_an_existing_file_asks_before_quitting`,
  `wq_does_not_quit_after_a_failed_save`,
  `cancelling_wq_save_as_cancels_the_quit`,
  `wq_quits_after_its_own_save_succeeds`,
  `wq_asks_when_the_document_changed_during_the_save`,
  `a_quit_waiting_for_a_save_is_cancelled_by_a_declined_overwrite`);
  pty (`wq_onto_an_existing_file_asks_and_no_keeps_running`,
  `a_cancelled_wq_does_not_quit_after_a_later_save`, both failing with
  the old `commands.rs`/`mod.rs`); `render/tests.rs`
  (`a_very_long_cluster_is_judged_by_its_true_width`,
  `spill_beyond_a_cell_falls_back`); `latency.rs`
  (`frames_are_counted_once_each`). Every test failed before its fix,
  except the latency one (written with the new API).

## 055 — Markers: semantics, and a chunked store with per-chunk offsets (Phase B)

- **Date:** 2026-11-17 (Stage 8)
- **Decision:** a marker is `start..=end` (bytes, char boundaries) with
  a gravity per end, `OnDelete::Collapse` or `Invalidate`, a namespace,
  an owner, an opaque `u64`, and an optional decoration scope. Every
  commit (edits, undo, redo, jumps) maps a document's markers before it
  returns: each end as `map_pos` maps it with its gravity; crossed ends
  meet at the start's image; an invalidating marker goes when the change
  deletes all its text (inside one deleted run; an empty one strictly
  inside). Undo does not restore markers. Queries return markers
  touching a closed range, in order of start. A `MarkerId` carries its
  store's process-unique tag, so it resolves only in its own document.
  Storage (PLAN Phase B): markers sorted and cut into chunks of 256–512
  with a lazy offset each; an edit remaps the chunks its groups touch and
  shifts the others in O(1); out-of-order chunk boundaries (gravity
  inside an edit) rebuild the order.
- **Alternatives:** Phase A, one sorted vector mapped whole with an
  implicit interval tree (built and measured first, below); a B-tree with
  relative offsets in every node (Neovim's marktree: more code, same
  bound for the typing case); restoring markers on undo (needs history
  to carry marker state).
- **Why:** PLAN Stage 8: Phase B only if Phase A breaks the edit budget
  at the required scale, benchmarked at 1k / 10k / 100k. It did.
- **Evidence:** `crates/flash-core/benches/document.rs`
  `markers/medium` (1 MB, mean of Criterion runs, same machine and day):

  | markers | commit, Phase A | commit, Phase B | undo, Phase A | undo, Phase B | 60-line query, B |
  |---|---|---|---|---|---|
  | 0 | 3.1 µs | 3.0 µs | 2.0 µs | 2.1 µs | 3.5 ns |
  | 1k | 11.7 µs | 6.2 µs | 10.9 µs | 5.5 µs | 0.20 µs |
  | 10k | 104 µs | 8.8 µs | 114 µs | 7.7 µs | 0.18 µs |
  | 100k | 1,717 µs | 26.9 µs | 3,815 µs | 27.8 µs | 0.75 µs |

  A 10,000-cursor commit touches every chunk: 5.9 ms with no markers,
  14.6 ms with 100k (Phase A 14.3 ms). End to end (editor bench, 1 MB,
  80×24, key pattern, key plus frame, decorated markers): p50 / p99 113 /
  272 µs with none, 151 / 296 µs with 100k
  (`bench/results/stage-8-editor.jsonl`). Correctness: `marker/tests.rs`;
  `marker/proptests.rs` against a naive model (each marker mapped alone
  with `map_pos`, deletions found by walking the ops, queries by
  filtering), with chunks of 2–8, including a multi-step
  add/remove/edit/query sequence; five mutants of Phase A and five of
  Phase B, each caught.
- **Trade-off:** chunks are never merged: after many single removals a
  store can have small chunks (bounded by the splits it ever made;
  `remove_where` rebuilds them). A query scans chunk headers from the
  start of the text to the end of its range. A long marker keeps its
  chunk remapped on every edit inside it.
- **Reopen if:** many-cursor edits with many markers matter (both
  phases are O(markers) then), or a profile shows the chunk walk in
  frames.

- **Amended 2026-11-18 (independent review, stage-8.md G.2):** a
  history jump maps markers through each step's change set in order,
  not through their composition (text and history still take the
  composition: one revision); a `Collapse` marker whose whole text is
  deleted is empty at its start's image even when new text replaces it;
  a cloned store takes a new tag, so IDs never collide between a
  document and its copy (and the original's IDs do not resolve in the
  copy); the `mark` namespace is the built-ins' from startup.

## 056 — Decorations are markers with a theme scope, drawn under search and selection

- **Date:** 2026-11-17 (Stage 8)
- **Decision:** a decoration is a marker with `decoration: Some(scope)`,
  a theme scope name interned by the editor (`Editor::scope`); its style
  is looked up in the theme every frame, so theme reloads restyle it.
  The renderer queries each drawn line's (or wrapped run's) markers and
  patches text style with the decorations covering a grapheme in order
  of start, then the search highlight, then the selection or cursor.
  Empty markers draw nothing. `mark [scope]` decorates the selections
  (namespace `mark`, scope `ui.mark`, underline by default) and
  `mark-clear` removes them.
- **Alternatives:** a resolved `Style` in each marker (stale after a
  theme reload); a separate decoration store (a second structure to keep
  mapped); recomputable syntax highlights as markers (PLAN: render cache,
  Stage 9).
- **Evidence:** `render/tests.rs`
  (`decorations_are_drawn_in_their_scope_style`,
  `decorations_combine_under_selection_and_search`,
  `decorations_on_scrolled_and_wrapped_lines`,
  `decorations_follow_theme_reloads`); pty
  `mark_underlines_the_selection`; `editor/markers_tests.rs`.

## 057 — Tree-sitter in its own crate, pinned for Rust 1.85; queries over rope chunks; no cancel on newer revisions

- **Date:** 2026-11-18 (Stage 9)
- **Decision:** Tree-sitter and its C grammars (Rust, TOML, JSON, C,
  Python) live in a new crate, `flash-syntax`, with the worker thread.
  `flash-core` gains only plain data (`crate::syntax`): languages, edit
  points, jobs, results, a span cache. Pinned exactly: tree-sitter
  0.26.8 and tree-sitter-language 0.1.7 (both declare Rust 1.77; 0.27 and
  0.1.8 declare 1.90), tree-sitter-rust 0.24.2, -toml-ng 0.7.0, -json
  0.24.8, -c 0.24.2, -python 0.25.0, streaming-iterator 0.1.9. The parser
  reads the rope through `Text::chunk_containing` (made public); highlight
  queries run in the worker over each requested window with a
  `QueryCursor`, `set_byte_range`, and a `TextProvider` over rope chunks,
  and captures are flattened into disjoint spans (innermost node wins;
  for one node, the first pattern). Queries compile lazily in the worker
  (25 ms for Rust). One latest-wins slot per document: a newer job
  replaces an unstarted one and concatenates its edits. A running parse
  is cancelled (progress callback) only when its document closes or the
  worker stops.
- **Alternatives:** Tree-sitter in `flash-core` (C and FFI in the core;
  every core test builds grammars); `tree-sitter-highlight` (needs the
  whole source as one `&[u8]`: a copy of the document per query);
  cancelling the running parse for each newer revision (a document whose
  parse takes longer than the gap between keys would never be
  highlighted).
- **Evidence:** spike 2026-11-18 (offline resolution and build; parse
  1 MB of Rust 139 ms; 4 KB window query 0.5 ms); `flash-syntax` tests
  (`incremental_parse_equals_a_fresh_parse` comparing every node's
  bytes and points, `chunked_input_matches_contiguous`,
  `jobs_before_a_parse_finishes_are_coalesced`, `merged_jobs_keep_every_edit`,
  `close_cancels_and_forgets` timed against a full parse,
  `typing_while_a_large_document_parses`); `cargo +1.90.0 test --no-run`.
- **Trade-off:** grammars are compiled C (a C compiler is needed to
  build); no injections, so Markdown and embedded languages are not
  highlighted.
- **Reopen if:** a grammar needs a tree-sitter newer than 0.26 (then the
  build minimum moves to 1.90), or injections are wanted.

## 058 — Highlights: edit points at commit, a span cache mapped per commit, stale results mapped or dropped

- **Date:** 2026-11-18 (Stage 9)
- **Decision:** each commit of a document with a language records the
  change's edits as Tree-sitter applies them (group *i* at its new
  offset; rows count `\n`, columns are bytes), from the text before and
  after the commit (an O(1) snapshot), two rope descents per group plus a
  chunk walk over the deleted and inserted bytes. Above 4,096 pending
  edits, or with no tree yet, the next job parses from scratch (and a
  commit that would overflow computes nothing). The document keeps a span
  cache, mapped through every commit (start `After`, end `Before`;
  deleted spans dropped), so edited lines keep provisional styles. The
  editor queues a job from `take_requests` when a document's revision
  changed or a view shows bytes the last job did not ask for; windows are
  the visible lines from one view height above to two below, clamped to
  32 KiB before and 64 KiB after the first visible byte. A result is
  dropped if its document is gone or in another language, if one at least
  as new is installed, or if its revision left the revision log;
  otherwise its spans are mapped forward through the log and installed.
  Scope styles became a table by `ScopeId` with prefix fallback
  (`syntax.function.method` → `syntax.function` → plain), rebuilt on
  theme changes (decorations use it too; DECISIONS 056 looked styles up
  each frame). The renderer draws highlights under decorations, search,
  and selection. The app routes requests once before the first frame,
  so a file is highlighted before any key.
- **Alternatives:** computing edit points in the worker from change sets
  and its own text (the PLAN puts it at commit, where both texts are at
  hand); dropping every result older than the current revision (a large
  file being typed into would never show highlights); requesting whole
  lines (a 1 MB line would ask for 1 MB).
- **Evidence:** `syntax/proptests.rs` (points against a naive model);
  `editor/syntax_tests.rs` (14 cases: windows, coalescing, stale and
  mapped results, closed documents, other language, long lines, prefix
  fallback); renderer and pty tests. Per-key cost of recording at about
  150 cursors (`rust-src`, second run): event p50 128 µs before the
  chunk walk and shared groups, 99 µs after, against 67 µs without
  syntax.
- **Trade-off:** about 0.2 µs per cursor per commit on the main thread;
  highlights of off-window lines appear only after the next result.
- **Reopen if:** many-cursor edits on highlighted files measure over
  budget, or the revision log is shortened enough that results are
  routinely dropped.
- **Amended 2026-11-18 (owner report and independent review):** the
  "newer" rule compared revisions, so a scrolled-to window's result at
  the same revision was dropped. Jobs now carry an editor-wide number
  (`SyntaxJob::job`, echoed in `SyntaxDone::job`), and a result is
  installed when its job is newer than the installed one's and belongs
  to the current highlighting session. A document's language is kept
  apart from its highlighting: `syntax` off or the size cap end the
  session but keep the language (`Document::language`,
  `Document::is_highlighted`); the session is re-checked whenever jobs
  are queued, so coming back under the cap resumes it, and a new
  session accepts only jobs made since it started. When the lines
  around the screen span more than the window budget, each visible line
  gets its own piece. A merged job resets past `MAX_PENDING_EDITS`.

## 059 — `syntax-max-bytes`: documents over 8 MiB are not parsed

- **Date:** 2026-11-18 (Stage 9)
- **Decision:** an Int option `syntax-max-bytes`, default 8 MiB.
  A larger document is not parsed; one that grows past it stops being
  parsed (the worker forgets its tree). `:language` says why.
- **Alternatives:** no cap (PLAN Stage 5's rule: add a cap only if a
  measurement asks; this one does); a parse time budget (a slow parse is
  off the main thread and only delays highlights, while memory is the
  cost that hurts).
- **Evidence:** this repository's Rust sources, repeated: 1 MB parses in
  153 ms with a 50 MiB tree, 10 MB in 1.26 s with 399 MiB, 51 MB in
  5.8 s with 1.6 GiB (32–42 bytes of tree per byte). The generated
  `large` fixture (100 MB, token soup) uncapped: RSS +6.8 GB, first
  result after 24 s. Typing stayed in budget even then (p99 403 µs,
  max 1.7 ms, hot loop), so the cap is for memory, not latency.
- **Trade-off:** files over 8 MiB are plain text unless the user raises
  the option.
- **Reopen if:** trees become cheaper (a newer Tree-sitter), or users
  edit large generated sources and want them highlighted.

## 060 — Owner keymap: Ctrl+C leaves Insert mode; `H` and `L` are vim's `^` and `$`

- **Date:** 2026-11-18 (owner decision, landed apart from any stage)
- **Decision:** in the default keymap (`default-config.toml`), Ctrl+C in
  insert mode runs `normal-mode` instead of `copy`; Ctrl+C in normal
  (and extend) mode still copies, and `y` copies. In normal mode `H`
  runs `move-line-first-nonblank` (new motion `LineFirstNonblank`: the
  first character of the line that is not a space or a tab, the end of
  the content on a blank line) and `L` runs `move-line-last-char` (new
  motion `LineLastChar`: the start of the line's last grapheme, so the
  block sits on the last character as vim's `$` does; the line start
  when empty). Both motions also get `extend-…` commands. `Home`/`End`
  and `g h`/`g l` are unchanged (column 0, and the position before the
  terminator).
- **Alternatives:** `L` = `move-line-end` (the block would sit on the
  terminator, past the last character: not `$`); `H` = `move-line-start`
  (column 0: vim's `0`, not `^`); binding them in extend mode too (not
  asked for).
- **Evidence:** `motion/tests.rs` (`line_first_nonblank`,
  `line_last_char`), both motions in the motion property tests,
  `editor/tests.rs` (`h_l_and_ctrl_c_defaults`); three copy tests moved
  off insert-mode Ctrl+C.
- **Reopen if:** the owner wants copy on a Ctrl key in insert mode again.

## 061 — LSP: transport in `flash-lsp`, plain data in the core, a change log per document, positions converted per line off the main thread

- **Date:** 2026-11-19 (Stage 10; design approved by the owner 2026-11-18)
- **Decision:** a new crate, `flash-lsp`, owns server processes, the
  base protocol's framing (64 MiB cap), JSON-RPC, position encodings and
  sync: one manager thread, a reader and a writer thread per process,
  one server per (server, workspace root), the root being the outermost
  ancestor holding a root marker, below `$HOME` (a relative path is made
  absolute first). `flash-core` holds plain data only (`crate::lsp`):
  server configs, a per-document change log (each commit's revision,
  text before, change set; past 256 the next sync is whole), calls,
  replies, diagnostics, the popup. The main thread queues with
  `try_send` (1,024 requests; 1,024 messages per server's writer); a
  full queue makes the next sync whole. Positions are converted on the
  manager thread, one line at a time, from snapshots it keeps (8 per
  document), offering `["utf-8", "utf-16"]` and defaulting to UTF-16.
  Changes are sent last first, each range in the text before the change.
  The `lsp` option (off) and `[language-server.<name>]` /
  `[languages.<name>]` decide attachment; rust-analyzer is defined in
  the defaults. No configuration is read from the project.
- **Alternatives:** a UTF-16 metric in the rope (Stage 1 measured its
  overhead; converting one line per position on the LSP thread costs the
  main thread nothing, so the metric stays off: this closes the Stage 1
  deferral); the transport in the core (owner anti-goal); ascending
  changes with shifted ranges (correct only with the shifts; descending
  needs none); a thread per server without a manager (state shared by
  every thread).
- **Evidence:** `sync.rs` property test (4,096 and 100,000 cases, both
  encodings); `fake.rs` (sync equality after random multi-cursor edits,
  undo and redo in UTF-8, UTF-16, no encoding, and whole-text sync;
  restart; hang; shutdown; flood; unversioned diagnostics; replies);
  `a_relative_path_is_resolved_from_the_working_directory`; pty latency
  (stage-10.md F).
- **Trade-off:** each conversion walks one line (a position on a very
  long line costs that line's length, on the LSP thread); 8 snapshots
  per document bound how late a reply can be converted.
- **Reopen if:** servers that only speak UTF-16 become slow on long
  lines, or several servers per language are wanted.
- **Amended 2026-11-19 (owner's review, stage-10.md G.2):** the
  manager owns backpressure and session state. The main thread hands
  requests to an inbox under one short lock and never blocks: a
  document's syncs merge into one slot (consecutive incremental ones up
  to 256 commits, else whole text) and are never refused; attach,
  detach and calls keep their order, a document's sync applied before a
  call for it; only calls can be refused (`Handled::Busy`). Each document
  is `Closed`, `At(revision)` or `Behind` with its server's current
  session, apart from the editor's newest revision. What does not fit a
  server's writer is resent from the newest snapshot by a 20 ms retry.
  The editor is no longer asked to resync (`Handled::Full`,
  `LspEvent::Resync` and `Editor::lsp_resync` removed). `initialize` is
  validated: an error, or no capabilities, stops the server for good.
  A start has a deadline (`start_timeout`, 30 s; then a crash and a
  restart). A session's end is sent to the editor at once
  (`LspEvent::Stopped`). Servers stop on their own threads.
  `textDocumentSync` is None, Full or Incremental plus `openClose`.
  Evidence: `fake.rs` (writer overflow recovers without another edit,
  refused and silent starts, sync None, a crash ends the session, a
  slow stop holds up no other server).

## 062 — LSP replies: one outstanding call; session, revision, focus and cursor must still match; nothing is remapped

- **Date:** 2026-11-19 (Stage 10; the rules are the owner's)
- **Decision:** a call (`goto-definition`, `hover`, `complete`) carries
  an editor-wide id, the document, its revision, the view, the primary
  cursor and the server session; the document's pending sync is queued
  before it. One call is outstanding: a new one replaces it. A reply is
  used only if it answers the outstanding call, from the call's session,
  which is still the document's, with the document at the call's
  revision; hover and completion also need the call's view focused and
  the primary cursor where it was. The popup is shown only while the
  same holds (checked on every read). A definition into an open document
  moves its cursor (the line converted again if that document changed);
  into another file, once the file loads. Completion is refused with
  several cursors and is accepted as its own undo step, its range
  checked against the text. Keys: `g d`, `space k`, insert `C-space`;
  `[keys.completion]` (up/down, C-n/C-p, tab/enter, esc) resolves first
  while the list is open, any other key closes it and acts as usual.
- **Alternatives:** several outstanding calls (a hover and a definition
  racing each other's results); remapping a stale completion edit
  through the revision log (owner anti-goal); dismissing the popup only
  from key handling (an edit or focus change made through the API would
  leave it drawn).
- **Evidence:** `editor/lsp_calls_tests.rs` (one test per rule:
  cursor moved, text changed, another session, a superseded call, lost
  focus), mutation checks (stage-10.md D), renderer popup tests.
- **Trade-off:** a slow server's answer is lost if the user moves before
  it arrives; nothing retries.
- **Reopen if:** automatic completion is wanted (it would need filtering
  as the user types instead of closing).
- **Amended 2026-11-19 (owner's review, stage-10.md G.2):** cancellation
  is kept apart from validation. A new call cancels the calls it
  replaces (`$/cancelRequest`; they are never answered), and a call
  that times out is cancelled and answered `ReplyBody::TimedOut`.
  `Editor::lsp_reply_outcome` says what became of each reply (used,
  empty, stale, failed, timed out), and the app logs answer times by
  outcome. Completion lists are filtered by the word before the cursor
  (`lsp::matching`: exact-case prefix, any-case prefix, then the word's
  letters in order; `filterText`, else the label; the server's
  `sortText` order within each group), in the transport before its
  500-item cap and in the editor. Servers such as rust-analyzer send
  every candidate in scope and leave filtering to the client. Evidence:
  `a_replaced_call_is_cancelled_and_not_answered`,
  `completion_keeps_the_items_matching_the_word_before_the_cursor`, the
  rust-analyzer pty test (`matc` → `match`, accepted and saved),
  `real.rs`.

## 063 — Diagnostics: version-matched batches as markers in one built-in `lsp` namespace

- **Date:** 2026-11-19 (Stage 10)
- **Decision:** the transport keeps the newest batch per document
  (latest wins; at most 10,000 diagnostics, the rest counted) and drops
  unversioned ones (owner decision). The editor installs a batch only
  for the document's current session and revision, replacing the last
  as markers in the namespace `lsp`, which the built-ins register at
  startup like `mark`: start `After`, end `Before`, `Invalidate`,
  decorated `diagnostic.error|warning|info|hint` (theme defaults:
  underline, red/yellow/blue, and plain underline for hints); a range
  off a char boundary refuses the batch. A new session or a detach
  clears them. The status line shows the first line of the diagnostic
  under the primary cursor when no other message is shown.
- **Alternatives:** the design's `lsp.<server>` namespace per server (a
  document has at most one server in this stage, so it carried
  nothing); accepting unversioned diagnostics mapped from the last sync
  (a separate later choice, owner); dropping only the bad items of a
  batch (a server sending one bad range is likely wrong about the rest).
- **Evidence:** `editor/lsp_tests.rs` (installed, replaced, stale
  dropped, follow edits, cleared on detach or restart, capped,
  namespace reserved); renderer status-line test;
  `a_server_flooding_diagnostics_does_not_hold_up_typing` (1,000 batches
  per change; the newest is the one shown).
- **Trade-off:** while typing faster than the server answers, every
  batch arrives for an older revision and is dropped; the shown
  diagnostics are the last accepted batch, its markers following the
  edits since, until a batch for the current revision arrives.
- **Reopen if:** several servers per document arrive (then one namespace
  per server), or the lag while typing matters to users (then batches
  mapped from their revision, as Stage 9 maps highlights).

## 064 — The popup in a rounded border; its selected item reversed

- **Date:** 2026-11-19 (owner request, made during Stage 10b)
- **Decision:** the popup (hover, completion; Stage 10) is drawn inside
  a rounded border (`╭─╮`, `│`, `╰─╯`) in the new style
  `ui.popup.border` (else `ui.popup`), with a space each side of the
  text. The border now sets the box apart from the text, so the default
  `ui.popup` is plain and `ui.popup.selected` is reverse (it was the
  other way round: a reversed box with a bold, unreversed item). Without
  room for a border and one line (fewer than three rows on either side
  of the cursor, or fewer than five columns) the box is drawn as before,
  without one. Stage 11c's pickers grow out of this component and keep
  the border.
- **Alternatives:** a border inside the reversed box (two strong cues
  where one does); an option to turn the border off (nothing asks for
  it yet; a theme can already make it invisible).
- **Evidence:** `flash-term` renderer tests
  (`hover_is_drawn_below_the_cursor_in_a_rounded_box`,
  `the_popup_stays_inside_the_screen`,
  `a_popup_without_room_for_a_border_is_drawn_without_one`,
  `the_completion_list_keeps_its_selected_item_in_view`).
- **Trade-off:** the border takes two rows and two columns, so on a
  short screen one item fewer fits each side; box-drawing characters
  need a font that has them (every common terminal font does).
- **Reopen if:** a terminal or font draws the corners wrong, or users
  want borderless popups (then an option).

## 065 — A save falls back to in place when the directory cannot replace the file

- **Date:** 2026-11-19 (Stage 10b #3)
- **Decision:** an atomic save that cannot create its temp file next to
  the target (a directory that is not writable) or cannot rename over it
  (a bind-mounted single file: `EBUSY`, `EXDEV`) falls back to the in-place
  save, reported as `SaveMethod::InPlaceDirectory`. In place now opens the
  target for writing before it copies anything, so a file that cannot be
  written is refused untouched (`Phase::OpenInPlace`). When the file's
  directory takes no new file, its backup goes to the system temp
  directory, mode 0600.
- **Alternatives:** refuse such saves (the review's finding: a writable
  file that cannot be saved); write in place with no backup.
- **Evidence:** `file::tests::{save_into_a_read_only_directory_writes_in_place,
  save_of_a_read_only_file_in_a_read_only_directory_changes_nothing,
  a_refused_rename_falls_back_to_in_place}`.
- **Trade-off:** an in-place save is not atomic. A crash in the middle
  leaves a partly written file, with the backup in the temp directory
  (which a reboot may clear) when the file's directory takes no new file.
- **Reopen if:** a platform gives a better way to replace a bind-mounted
  file, or the temp-directory backup is lost in practice.
- **Amended 2026-11-21 (owner's review of 10b, P1):** the backup is
  copied through the same read-write handle the save writes. That handle
  must be the file the conflict check passed, and the path must still name
  it when the write is done. Otherwise the save is a `Conflict`, never a
  success.
- **Amended again 2026-11-21 (second review, R6):** before truncating, the
  open file must still match the conflict check's size, mtime and content
  hash (computed while the backup is copied), and the path must still name
  it. Otherwise it is a `Conflict` with nothing changed. After the write and
  the directory flush, a path that no longer names the file is an
  `InPlace` error that keeps the backup. The returned disk state is read
  from the handle. This narrows the races; an in-place write is still not
  atomic, and a change after the last check goes unseen.
- **Amended again 2026-11-21 (third review, R9):** the atomic path
  rechecks the destination just before the rename (unless forced): the
  same file with the same size and mtime, or still absent for a new
  file. Otherwise the temp file is removed and the save is a `Conflict`.
  The temp file's handle is kept through the rename, and the path must
  still name it after the directory flush, or the save is a `Conflict`.
  The state comes from the handle. The content is not hashed a second
  time; the check and the rename are still two steps.
- **Amended again 2026-11-21 (fourth review, R11):** the path the user
  named must also still resolve to the same destination at those two
  points (before publishing, before success), in both the atomic and
  in-place saves, so a symlink pointed elsewhere mid-save is not reported
  as saved.

## 066 — A config reload keeps `:set` values the config does not set

- **Date:** 2026-11-19 (Stage 10b #8)
- **Decision:** each global option value records whether the config set
  it. A reload clears only those values and applies the new config, so a
  value set with `:set` survives unless the new config sets that option,
  in which case the config's value wins (as vim's `:source` does).
- **Alternatives:** the old behaviour (a reload resets every global,
  dropping `:set` values); the `:set` value always winning (the edited
  config would then appear to do nothing).
- **Evidence:** `config::tests::reloading_keeps_set_values_the_config_does_not_set`.
- **Trade-off:** after a reload, a global may hold a value that is in
  neither the config nor the defaults. `:set` shows it.
- **Reopen if:** users expect a reload to reset the session's settings.

## 067 — LSP: an attach moves a document; room before whole texts; giving up is per document

- **Date:** 2026-11-19 to 2026-11-21 (Stage 10b S4, S6, S7)
- **Decision:**
  - An `LspAttach` for a document already attached moves it. On the same
    server (same configuration and root) it is closed and reopened
    (`didClose`, `didOpen`) and the server keeps running. On another server
    it is detached from the old one. The editor sends `LspDetach` only for a
    document that leaves its server.
  - Each server process counts the bodies queued for its writer.
    `catch_up` builds a `didOpen` or a whole-text `didChange` only when the
    writer has room. Every send goes through `Proc::try_send`.
  - A server that gives up for good (spawn failure, crash limit, refused
    `initialize`) sends `LspEvent::Failed { doc, why }` to each of its
    documents, including one attached later. The editor's requests then say
    `<server>: not running (<why>)` until a session attaches the document
    again.
- **Alternatives:** detach then attach (it restarted the server on a
  save-as); a reserved writer slot for whole texts (it changes the queue's
  order guarantees); polling the manager's state from the editor (the
  core does no I/O and holds no handle to the manager).
- **Evidence:** `fake::a_save_as_keeps_the_running_server`,
  `fake::a_full_writer_queue_does_not_rebuild_the_text_on_every_retry`,
  `fake::a_server_that_gives_up_says_so_for_each_document`,
  `lsp_calls_tests::a_server_that_gave_up_is_not_reported_as_starting`.
- **Trade-off:** two atomic operations per message sent; a server that
  gave up is tried again only when every document leaves it and one
  attaches again, or when its configuration changes.
- **Reopen if:** a "restart language server" command is added (it would
  clear `gave_up`).

## 068 — LSP: a server process and a document attachment are separate identities

- **Date:** 2026-11-21 (owner's review of Stage 10b)
- **Decision:** a server process is identified by its whole configuration
  and its workspace root: the manager's key, as in S3. A document's
  attachment is identified by its path (URI) and its language ID, recorded
  in the editor's `DocLsp`. A change to the attachment alone (a save-as, a
  language change) closes and reopens the document on the running process.
  Each server keeps the `didClose`s it owes. One that does not fit the
  writer is retried, and nothing else is sent for that server's documents
  until the owed closes are, so a close always comes before a later open,
  even for the same URI. A new session clears them.
- **Alternatives:** the language in the process key (a language change
  would start a second server for the same workspace); dropping a close
  that does not fit (the server keeps a stale document); one global
  ordered queue per server for every message (a larger change to the
  writer, with no case yet that needs more than closes before opens).
- **Evidence:** `lsp_tests::a_language_change_on_the_same_server_reattaches_with_the_new_language`,
  `fake::a_close_that_does_not_fit_the_writer_is_sent_later`,
  `fake::a_save_as_keeps_the_running_server`.
- **Trade-off:** while a close is owed, that server's other documents wait
  too (at most until its writer drains).
- **Reopen if:** documents on one server must sync independently while
  another's close is backed up.
- **Amended 2026-11-21 (second review, R7, R8):** each attachment also
  gets a number from the editor, never reused. It is sent in `LspAttach`,
  stamped on that document's diagnostics, and kept by a pending call. A
  reply or batch for another attachment is stale even on the same
  session, and a reattach drops the outstanding call and the document's
  popup. Calls are held behind owed closes too: no document traffic goes
  before them.
- **Amended 2026-11-21 (third review, R10):** wire versions are per
  attachment: `revision + offset`, with the offset chosen at attach so
  that the attachment's first version is above every version the
  manager has sent. A publish whose version is not this attachment's is
  dropped before it is converted. Versions stay increasing within an
  attachment, as the protocol requires.
- **Amended 2026-11-21 (fourth review, R12):** publishes waiting for the
  manager are kept per URI by highest version, with arrival order only
  breaking ties. Converted batches waiting for the editor keep the newer
  revision of the same attachment.

## 069 — Word keys are Helix 25.07.1's, from one scanner

- **Date:** 2026-11-21 (Stage 11a T2–T3; owner decisions of 2026-11-21)
- **Decision:** `w b e W B E` work as in Helix 25.07.1 (commit `a05c151`)
  in normal mode (`move-next-word-start`, `move-prev-word-start`,
  `move-next-word-end`, `move-next-long-word-start`,
  `move-prev-long-word-start`, `move-next-long-word-end`) and in extend
  mode (`extend-…`). The selection comes from one scanner,
  `motion/word.rs`, a port of Helix's `word_move` to grapheme clusters
  and byte offsets. Its categories come from `unicode-general-category`
  1.1.0, approved by the owner. Extend mode keeps the anchor (Helix's
  `put_cursor`). Insert mode's `C-left`/`C-right` move between insertion
  points, the positions where the same scanner's word-start test holds.
  The old names `select-next-word` and `select-previous-word` stay as
  aliases, so existing keymaps load. Helix's own behaviour is kept where
  an earlier review called it a bug: `w` on the `a` of `a+b` selects
  `+`, and `b` can select indentation or a whitespace-only line, though
  never empty lines (owner, 2026-11-21). `word.rs` and its test
  reference are MPL 2.0, with the notice and source line;
  `LICENSES/MPL-2.0.txt` holds the licence.
- **Alternatives:** keep Flash's Kakoune-style `select_word` and patch
  its cases (two engines drifting apart, the review's bugs); no new
  dependency, merging `Unknown` into `Punctuation` (a known deviation
  from Helix on symbols such as emoji).
- **Evidence:** `motion::word_tests` (the design's tables, a property
  test against a naive port at 4096 cases),
  `editor::word_keys_tests` (every table row by keys, checked by the
  selection and by what `d` deletes, in normal, extend and insert mode).
- **Trade-off:** `2 b` and some counts differ from Flash's old
  behaviour (they now match Helix). Line endings for the categories are
  `\n` and `\r` only (Flash's line model), so Helix's other Unicode line
  breaks count as whitespace. One more dependency.
- **Reopen if:** a later Helix release changes these motions (11b pins
  the reference), or the owner wants a deviation listed instead.

## 070 — Line numbers: one text width in the core, labels per visual row

- **Date:** 2026-11-21 (Stage 11a T4; owner decisions of 2026-11-19 and
  2026-11-21)
- **Decision:** the option `line-numbers` (`off` | `absolute` |
  `relative`, default `off`) is resolved per view.
  - **Gutter:** `digits(N) + 1` columns, where N is the number of file
    lines. The empty cursor row after a final `\n` is not counted or
    numbered; a lone final `\r` is content.
  - **Cutoff:** the gutter shows only if the view keeps
    `MIN_TEXT_WIDTH = 8` text columns; otherwise it is hidden and the text
    gets the full width.
  - **One width:** `View::geometry(doc)` gives the gutter and the text
    width, computed and never stored. Layout (the wrap width), scrolling,
    syntax windows, the syntax key (which hashes the geometry, since with
    wrap off the layout configuration does not hold the width), the
    terminal cursor and the renderer all use it.
  - **Labels:** given per visual row (`Editor::row_label(view, line,
    row)`), blank for wrapped continuations and the uncounted row.
    Relative numbers count file lines from the primary cursor's line,
    which shows its own number. Styles are `ui.linenr` and
    `ui.linenr.selected` (the primary cursor's line only; default bold).
- **Alternatives:** a gutter only the renderer knows about (the layout
  and the screen would disagree); a stored geometry (stale after an edit
  in a sibling pane); 2 or 20 as the cutoff (owner chose 8).
- **Evidence:** `editor::geometry_tests` (the cutoff both ways by resize
  and by split; the owner's 12-column 999 → 1,000 → undo test, 8 → 12 →
  8; sibling panes by edit and undo; wrap at the text width; wide
  graphemes at 8; tabs at 8; the syntax key on a gutter toggle with wrap
  off; the label rules), and the renderer tests in `flash-term`.
  Interactive pty on the 1 MB fixture, key p99: 0.20–0.27 ms off,
  0.25–0.27 ms relative (`bench/results/stage-11a-interactive.jsonl`).
- **Trade-off:** relative numbers repaint the gutter when the cursor's
  line changes (frame cells p50 35, against 5 with numbers off). The
  gutter is resolved once per view per frame (`Editor::gutter`; its
  `label` is O(1)); the owner's review of 2026-11-21 asked for this,
  which replaced a lookup per row.
- **Reopen if:** a view needs the gutter at under 8 text columns, or the
  label cost shows in the latency numbers.

## 071 — A late search result yields to the user's own selection changes

- **Date:** 2026-11-21 (review on `stage-11b`: the two P2 search findings)
- **Decision:** a background search (documents of `INLINE_MAX` = 256 KiB
  or more) applies its result only if its view's selection has not been
  changed by that view's own actions since the search started.
  - `Document::selection_version(view)` is bumped by `set_selection` with
    a different selection, and by a commit on behalf of the view that
    changes the text or its selection (edits, undo, redo). Mapping
    through another view's edit does not bump it.
  - The pending search records the version. A result whose version has
    moved is dropped, and the status line's "searching…" is cleared.
  - Edits from other views of the same document still map the match
    forward, and the match must still match exactly there (Stage 7).
  - An incremental search carries the selection from before the prompt,
    so Enter before a no-match result still restores it.
  - That selection is kept with its revision and mapped forward
    (`Document::map_selection_from`, as commits map other views'
    selections) whenever it is restored or searched from, by Esc or a
    no-match result. A later review found a sibling pane's edit made the
    unmapped offsets select other text. If the log no longer reaches
    back, the selection stays as it is and the status line says so.
- **Changed from Stage 7b:** a result used to be mapped through any edit
  made meanwhile, including typing in the same view. That redirected the
  user's next key: after `n` then `l`, `d` deleted the match; after `n`
  then `i`, typing went to the match.
- **Alternatives:**
  - Compare the current selection with the starting one mapped forward.
    This depends on the mapping policy matching the commit's own, and
    the revision log is bounded.
  - Drop any result once the revision moved. This loses the case where
    another pane edits the document while a search runs.
- **Evidence:** `editor::find::tests` (`a_late_result_does_not_replace_a_selection_the_user_moved`,
  `a_late_result_does_not_redirect_typing_in_the_same_view`,
  `a_match_edited_around_from_another_view_is_still_selected`,
  `enter_before_a_no_match_result_still_restores_the_selection`, both
  orders), and `document::tests::selection_version_counts_only_a_views_own_changes`.
- **Trade-off:** a search the user moved away from is lost without a
  match shown. Pressing `n` again repeats it.
- **Reopen if:** a command should apply a late result after the user
  moved, such as a jump the user asked to queue.

## 072 — Keys that read the next key: pending input, owned by its pane

- **Date:** 2026-11-21 (Stage 11b-1 T1; design §3 and §8)
- **Decision:** `f t F T` (`find-next-char`, `find-till-char`,
  `find-prev-char`, `till-prev-char`, and the `extend-…` forms in extend
  mode), `r` (`replace-char`) and `A-.` (`repeat-last-motion`) work as
  in Helix 25.07.1. They are built on one mechanism: a command records
  what it waits for, and the next key goes to it before any keymap
  lookup (`Editor::key`).
  - **Keys:** a character key is taken whatever its modifiers (Helix's
    `KeyCode::Char(ch), ..`). `ret` means a line ending: a find goes to
    the line's end (`find_char_line_ending`, CRLF as one grapheme), and
    `r ret` writes the document's line ending. `tab` is `\t`. Any other
    key, `esc` included, cancels.
  - **Ownership** (owner): the argument belongs to the pane, document and
    mode it was asked for in. A focus change (`focus_to`), a mode change
    (`set_mode`), or a closed view cancels it. A key arriving with a
    prompt open, or in another pane, document or mode, drops it, and the
    key then acts as usual. So `f` in one pane cannot be answered by a
    key meant for another.
  - **Finds** count chars over the whole document from the cursor, as
    Helix does. The move form selects from the cursor to the found char,
    and the extend form keeps the anchor (`put_cursor`).
  - **`r`** replaces every grapheme of every selection, line endings
    included (Helix's `replace`), as one undo step, and leaves extend
    mode.
  - **`A-.`** replays the last char find with its own count and extend
    flag, `count` times (Helix's `last_motion`). `f ret` is not
    repeatable, as in Helix.
  - The status line shows the waiting keys like a pending sequence
    (`Editor::awaiting_keys`).
  - Helix's `replace` is `replace-char` here. Flash's `replace` (the
    regex replace in the selections, `:replace /a/b/`) keeps its name;
    existing commands stay (owner).
- **Alternatives:** a binding per character (thousands of entries and no
  Unicode); a prompt (visible where Helix shows nothing); keeping line
  endings in `r` (the plan's first draft; Helix replaces them).
- **Evidence:** `editor::pending_input_tests` (finds in both directions
  and modes, counts, `ret` on LF and CRLF, `esc`, a modified key, `f i`,
  no match, `A-.` with a count and in extend mode, `r` with `ret`, a
  combining grapheme and extend mode, undo, and ownership across a
  focus change, an API mode change and a closed document). Also
  `render::tests::a_pending_argument_shows_on_the_status_line` and
  `editor::parity_tests`.
- **Reopen if:** a key needs a two-key argument (`m r` in 11b-2 extends
  `InputKind`), or Helix changes how modifiers are read.

## 073 — Registers; yank no longer writes the clipboard; Helix's paste

- **Date:** 2026-11-21 (Stage 11b-1 T2; owner confirmed the visible
  changes on reviewing the plan)
- **Decision:** registers as Helix 25.07.1 has them
  (`docs/reference/helix-25.07.1/view-register.rs.txt`):
  - `"` is the default. Any other char names a register.
  - `_` discards what is written and reads empty.
  - `.` (the selections' text), `#` (their indices from 1) and `%` (the
    document's name) are read-only.
  - `/` reads the search pattern, and writing it sets the pattern.
  - `+` and `*` write the system clipboard through `Request::Clipboard`
    (OSC 52). Reading them is an error until 11c, which needs an
    external command.
  - `"x` (`select-register`) selects `x` for the next command, which
    consumes it whatever it is (Helix's `selected_register`): `" a l y`
    yanks to `"`. It reaches the command through an editor slot
    (`take_register`), not a new `Context` field.
  - **Yank:** `y` writes the register only. The clipboard is
    `space y` (every selection) and `space Y` (the primary), as Helix
    does (visible change, owner). `y`, `d`, `p`, `P` and `R` leave select
    mode.
  - **Delete and change:** `d`/`c` yank unless the register is `_`;
    `A-d`/`A-c` do not yank. `c` on whole lines deletes them and opens a
    line in their place (Helix's `selection_is_linewise`), otherwise it
    enters insert mode. A delete that yanks says `cut N selection(s) to
    register X`, keeping Stage 10b #13; Helix says nothing.
  - **Paste** ports `paste_impl`. Piece *i* goes to range *i*, and the
    last piece is repeated for further ranges. A count repeats each
    piece. When any piece ends with a line ending, the paste is line-wise:
    at the line's start (`P`) or the next line's start (`p`, the text's
    end on the last line). Line endings become the document's. In normal
    mode the pasted text is selected. In insert mode (`C-r`), the paste is
    its own undo step.
  - **`R`** (`replace-with-yanked`) pairs pieces the same way, by count.
- **Changed from Stage 6/7:** a copy sent OSC 52 every time, and a paste
  with a different number of pieces put all of them, joined, at every
  range. Old tests are updated to the new rules.
- **Alternatives:** one register (today's), which cannot hold macros or
  named yanks; reading `+` through OSC 52 queries, which terminals mostly
  refuse.
- **Evidence:** `editor::registers_tests` (named, consumed by the next
  command, `_`, the read-only registers, special reads, `/` sets the
  search, the clipboard registers and messages, `y` without OSC 52,
  pairing and counts, line-wise in LF and CRLF documents, the no-yank
  forms, line-wise change, `R`, select mode leaving, insert `C-r` with
  `esc` and undo). The pairing, line-wise and consumption rules were each
  shown to fail a test when broken. Also the updated
  `editor::commands_tests` and `editor::mode::tests`.
- **Reopen if:** 11c reads the clipboard (then `+`, `*`, `space p`,
  `space P` and `space R` are bound), or the owner wants `y` to write the
  clipboard again.
- **Reopened:** DECISIONS 166 (2026-12-01): the GUI reads `+`/`*` and the
  `space p`/`P`/`R` keys are bound.

## 074 — Goto, visual-row motions, paging and view mode `z` as Helix

- **Date:** 2026-11-21 (Stage 11b-1 T3)
- **Decision:** the goto, paging and `z` keys follow Helix 25.07.1
  (`commands.rs.txt` `goto_*`, `scroll`, `page_*`; `view-lib.rs.txt`
  `align_view`; `core-history.rs.txt` `last_edit_pos`):
  - `j`/`k`/`down`/`up` move by visual rows (`move-visual-line-*`), and
    `g j`/`g k` by file lines (`move-line-*`); `extend-…` in select mode
    and the insert arrows too. With wrap off they agree (11a).
  - `G` goes to line *count* and does nothing without one; in select mode
    it moves, as Helix's `goto_line` does. `g g` goes to the start or
    line *count*; `g e` to the last line's start. Neither goes to the
    empty row after a final newline.
  - `g |` goes to grapheme column *count*, at most the line's end;
    `g s` to the first non-whitespace char, leaving a blank line alone.
  - `end` and `g l` put the cursor on the line's last char, Helix's
    `goto_line_end`. That is Flash's `move-line-last-char`, the owner's
    `L`; `move-line-end` (after it) stays for insert mode. Insert `end`
    goes after the last char (`goto-line-end-newline`).
  - `g t`/`g c`/`g b` go to the view's top (count rows down), middle or
    bottom (count up) row, limited by the text's end. `g .` goes to where
    the last edit ended.
  - `g n`/`g p` show the next or previous document, in open order, in
    the focused tile. Flash binds a view to one document, so this
    reuses a view of it that is off screen, or opens one.
  - `C-f`/`C-b`/`pagedown`/`pageup` scroll a page. The cursor moves only
    if it would leave the view, and then only the primary, to the first
    or last visible row. `C-d`/`C-u` scroll half a page and move every
    cursor with the view.
  - `z z`/`z c`, `z t`, `z b` align the cursor's row; `z m` centres its
    column (wrap off only); `z j`/`z k` scroll *count* rows; and `z`
    repeats the paging and search keys. Sticky `Z` comes with Task 5's
    sticky layers.
  - **Recorded difference:** Flash has no `scrolloff` option, so these
    keys behave as Helix's do with `scrolloff = 0` (Helix's default is
    5).
- **Changed:** `g e` went to the text's end and `g l`/`end` to the
  newline; `pageup`/`pagedown` moved the cursor a page; `j`/`k` were file
  lines. Old tests are updated.
- **Alternatives:** a `scrolloff` option (not asked for; it would change
  every scroll); `g n` cycling views instead of documents (Flash's
  `next-view` already does that).
- **Evidence:** `editor::goto_tests`: every key in normal, select and
  insert mode, with counts, wrap on and off, a scrolled view, a short
  text, two documents, select-mode anchors and the kept char and line
  keys. Also the updated `commands_tests`, `focus_tests` and
  `mode::tests`.
- **Reopen if:** the owner wants a `scrolloff`, or `g n` should cycle
  views.

## 075 — Edits, selections, history and `space v` as Helix (and the owner)

- **Date:** 2026-11-21 (Stage 11b-1 T4)
- **Decision:** these keys follow Helix 25.07.1 (`commands.rs.txt`),
  each test checking the text and selections:
  - **Case:** `~` switches case (char by char, `ß` → `SS`); `` ` `` and
    ``A-` `` lower- and uppercase.
  - **Indent:** `>`/`<` by *count* levels, skipping blank lines. Flash has
    no indent option, so the unit is a tab if any line starts with one,
    else `tab-width` spaces (recorded difference: Helix detects the style
    from the text with a language fallback).
  - **Join:** `J`/`A-J` join with one space (none for a line of blanks),
    and drop a joined line's repeated comment token. Helix's built-in
    tokens are used until 11b-2's `comment-token`: Rust `//` `///` `//!`,
    C `//`, Python and TOML `#`. `A-J` selects the spaces.
  - **`C-a`/`C-x`** (class P): the selection's whole text as an integer
    (Helix's `increment::integer`, ported verbatim with its tests): bases
    2, 8, 10 and 16, `_` separators, by *count*, one more per selection
    with register `#`. Dates and times are left alone with a message.
    The design draft's "the integer under or after the cursor" is not
    Helix's rule.
  - **Other edits:** `&` aligns, `_` trims, `[ space`/`] space` add lines.
  - **Insert mode:** `C-w`/`A-backspace` and `A-d`/`A-del` delete to
    where `C-left`/`C-right` go, 11a's insertion points for Flash's point
    cursor. `C-u`/`C-k` follow Helix's `kill_to_line_*`. `C-s` is an undo
    checkpoint, `C-x` completion; `C-h`, `C-d`, `C-j`, `S-tab` and
    `S-backspace` are Helix's aliases.
  - **Selections:** `A-;` flips, `A-:` points forward, `A-minus` merges
    all, `A-_` merges touching ones, `A-x` shrinks to whole lines, `A-,`
    removes the primary, `A-(`/`A-)` rotate contents (in groups of
    *count*), and `C`/`A-C` copy to the next or previous line at the same
    columns, skipping short lines.
  - **Search:** `*` searches the selections with `\b` where they start or
    end a word, `A-*` without; several selections are joined with `|`.
  - **History:** `A-u`/`A-U` step one state per count in creation order.
  - **Modes:** `I` goes to the first non-blank (`insert-at-line-start`),
    and `esc` in normal mode no longer collapses (owner confirmed).
  - **`space v`** (owner, choice A): the command line opens as `s/` when
    there is more than one range or any range is longer than one grapheme,
    else as `%s/`. The text at Enter decides the scope. A leading `\v` in
    the pattern is dropped, here and in `:s`; elsewhere it stays a
    vertical tab. One undo step. `space v` no longer splits (`C-w v`
    does, from Task 5).
- **The blank-line case:** with the cursor on a blank line that has a
  line after it, `x` takes that line too (Helix's `extend_line_below`), so
  `space v` opens `s/`. Only a final blank line keeps one grapheme and
  opens `%s/`, as the choice records.
- **Changed:** insert `C-s` no longer saves and insert `C-x` no longer
  cuts. The app's and the pty tests now save with `:w` (after insert
  `C-c`) and quit with `:q`. Old tests are updated.
- **Evidence:** `editor::edit_tests`, `editor::selections_tests`,
  `editor::substitute_tests`, `increment::test` (Helix's cases), the
  updated `commands_tests`, `find::tests`, app `requests_tests` and
  `tests/pty.rs`. Every row in this task is claimed by a test that
  pressed it (`editor::parity_tests`).
- **Reopen if:** 11b-2's `comment-token` lands (`J` reads it), or the
  owner wants an indent option or dates in `C-a`.

## 076 — Windows, sticky layers, and where an opened file goes

- **Date:** 2026-11-21 (Stage 11b-1 T5; owner decisions in the design's
  §8 and on reviewing the plan)
- **Decision:**
  - **Windows:** `C-w` and `space w` (identical, as Helix) hold `s v w q
    o` and their `C-` forms (split, split beside, rotate, close, only),
    `n s`/`n v` (a new scratch document in a split), and `h j k l`, the
    arrows and the `C-` letters (directional focus).
  - **Directional focus** ports Helix's `Tree::find_split_in_direction`.
    In the nearest enclosing split of the right orientation, it takes the
    sibling on that side. If that is a split, it takes its child closest
    to the focused view's top-left, repeatedly. Flash's binary splits are
    flattened by orientation into Helix's n-ary containers. The test is
    Helix's own layout with its expected views.
  - **`close-view`** keeps Flash's rule: it asks before closing the last
    view of a modified document (Helix closes the window and keeps the
    buffer; recorded difference).
  - **Sticky layers:** a binding `{ sticky = true }` (config) marks a
    prefix sticky (`Bind::Sticky`).
    - Inside it, a key it binds runs and the prefix stays pending, with no
      timeout.
    - `esc` leaves it (`Step::Cancelled`).
    - Any other key is swallowed: it neither leaves nor acts (owner,
      from Helix's source).
    - A higher layer's command or `false` on the prefix ends its
      stickiness.
    - `Z` is the default sticky layer, with `z`'s keys.
  - **Where an opened file goes:** `Request::Open` carries an
    `OpenTarget { origin, place }` through the load, and the frontend
    returns it to `Editor::opened_at`.
    - `Place::Focused` is the focused tile: a view of the document that
      is off screen, else a new one. This is `:open`, LSP jumps and `g f`.
    - `Place::Split` (`C-w f` stacked, `C-w F` side by side) splits the
      origin if it still exists and is shown, else the focused view. The
      new view gets the focus unless the user moved it away from a live
      origin while the file loaded.
    - A document already open needs no request.
    - `Editor::opened` stays, as the in-place form.
  - **`g f`, `C-w f`, `C-w F`** (class P): the path under a single cursor
    (the run of path chars around it), or each selection's trimmed text,
    taken relative to the document's directory. A URL is refused with a
    message (Helix opens it).
  - The old normal `C-w` (close-view) and `space w` (next-tile) bindings
    went, because they are prefixes now; their commands stay.
- **Alternatives:** a mode per sticky menu (modes are editing states);
  carrying the origin in editor state instead of the request (two loads
  would overwrite each other).
- **Evidence:** `editor::windows_tests` (every window key in normal and
  select mode, Helix's directional layout, sticky `Z` with an unbound
  key and past the sequence timeout, the config notation and its error,
  `g f` in place and a URL, `C-w f`/`F` layouts after the load, a focus
  change while loading, the origin closed while loading, an open file
  without a request), `builtin::windows::tests`, and the updated app
  `io_tests`/`requests_tests`.
- **Reopen if:** the owner wants `close-view` to keep the buffer as Helix
  does, or `g f` should open URLs (11c's runner could).

## 077 — The 11b-1 bug backlog: where Flash now differs from Helix

- **Date:** 2026-11-21 (Stage 11b-1, between Tasks 5 and 6; the 30
  entries of `docs/reviews/stage-11b-1-bug-backlog.md`, each fixed with a
  regression test that failed on `200097b`)
- **Decision:** most entries are plain bugs fixed to the backlog's
  stated behaviour. These choices are deliberate and worth recording:
  - **`c` and the typing after it are one undo step** (B02), as one
    Helix insert session is. `c` enters insert mode first (the mode
    change closes the undo group), then deletes as a typing commit, so
    the typed text merges into the deletion's node. Whole lines become
    one empty line each in the same commit (Helix runs `open_above`). The
    merge still follows Flash's group rules (DECISIONS 017–019): a pause
    longer than `undo-group-pause-ms` before typing starts a new step.
  - **Line-wise paste after an unterminated last line starts a line**
    (B07). Helix 25.07.1 inserts at the end, joining the piece to the
    last line; Flash prefixes the document's line ending once (and
    selects the piece without it). Helix documents nearly always end in a
    newline, so the difference rarely shows there.
  - **A lone `\r` is content in paste** (B20), as everywhere in `Text`:
    only `\n` and `\r\n` become the document's line ending, and only a
    trailing `\n` makes a piece line-wise.
  - **Integers** (B16, B17, B21, B24; `increment.rs` is Helix's
    `integer.rs` with these changes): the amount is an `i128`, so a count
    wider than `i64` keeps its sign; prefixed bases add and subtract as
    `u128` (saturating), so values above `i128::MAX` stay positive; the
    decimal width counts the separator-free digits once; adjacent
    separators add no extra separators (Helix underflows, then loops).
  - **`&`** (B18, B19) measures each column on the rows as padded so far,
    so a tab that absorbs earlier padding is accounted for (a tab that
    grows past the target raises it; at most 64 passes per column), and
    each entry carries its own row (Helix's offsets list is indexed by
    position in the column).
  - **`n`/`N` take a count and a register** (B27, B28) as Helix's
    `search_next_or_prev_impl`: `count` searches, each from the last
    match; a register selected with `"x` holds the pattern for this
    repeat only (the current search and its highlight stay); `/` or no
    register is the current search; a pattern that does not compile is
    reported and nothing moves. A counted repeat on a large document
    sends one background search per step, each started when the last
    result is applied; it stops early when a step lands where it was (a
    single match).
  - **`g f` expands `~`** (B23) to a home directory the frontend sets
    (`Editor::set_home_dir`; the app passes `$HOME`, a trace replay passes
    nothing): `~` and `~/…` only, not `~user`. The core still reads no
    environment.
  - **Prefixes belong to the pane and the sequence** (B10, B11, B15, B22,
    B26): a count and a selected register are both prefixes of the next
    command, in either order; a real focus change, an unbound key or
    `esc` leaving a sticky layer drops both; an ambiguous prefix whose
    own action waits for an argument (`f` beside `f z`) receives the key;
    a chord nested in a sticky prefix returns to that prefix when it
    completes or is not continued (`esc` inside it drops the chord only,
    as Helix keeps `Keymap::sticky`); `set_mode` on another pane keeps
    the focused pane's pending keys and argument.
  - **Graphemes** (B03, B12): `r` widens a range to whole graphemes
    before counting; `f t F T` that match a char inside a grapheme (a
    combining mark) land on the whole grapheme.
  - **Opening order** (B06, B29): documents carry an opening sequence
    number (slot keys are reused); a buffer cycle that comes back to the
    current document keeps the view.
  - **A second load of an open path** (B01) shows the open document; the
    loaded copy is dropped.
  - **The prompt shows the editor's message** (B30) right-aligned after
    the input, two cells clear of it; the input and cursor win the room.
  - **`classify.py`** (B14) reads sticky declarations apart from command
    bindings and checks each against keys.tsv's sticky column. The
    committed `parity.tsv` is unchanged: its `today` column records the
    bindings from before 11b-1, and only that column would differ.
- **Alternatives:** matching Helix's joins and wrap-arounds (B07, B16) for
  parity's sake; the owner's backlog asked for the fixes. Rejecting
  adjacent separators (B17) instead of formatting them: Helix accepts the
  text, so Flash still increments it.
- **Evidence:** `editor::backlog_tests` (one test per entry), the
  `increment` unit tests, `flash-term` `render::tests::the_prompt_shows_*`,
  and `python3 -I classify.py` exiting 0. Two older assertions that pinned
  Helix's B07 join were updated (`mode::tests`, `registers_tests`).
- **Reopen if:** the owner prefers Helix's paste join at an unterminated
  end, or wants `c` to stay one step across a pause.

## 078 — Macros (one undo step per document), the jumplist, removed bindings

- **Date:** 2026-11-21 (Stage 11b-1 T6; the plan's macro semantics,
  defined first at the owner's request, and design §8). The plan named
  this entry 077; 077 went to the bug backlog, which landed first.
- **Decision:**
  - **Macros** (`Q`, `q` in normal and select mode) follow Helix 25.07.1's
    `record_macro`/`replay_macro`: `Q` records into the selected register
    (`@`), every key the user presses is recorded before it is handled,
    and `Q` again stops, drops its own key and writes Helix's notation (a
    one-character key as itself, any other as `<name>`; `<lt>`/`<gt>` for
    the brackets, so the notation reads back). `q` replays `count` times
    through the ordinary key handling. A register already replaying is
    refused (`cannot replay [@]: already replaying it`); an empty register
    or a bad notation runs nothing; a command's error does not stop the
    replay. Pastes are not recorded (said once per recording). Keys a
    replay feeds are not recorded again. The status line shows `[@]`
    while recording.
  - **One undo step per document** (owner; Helix has no grouping): the
    outermost replay opens a merge in every document (and in any opened
    during it). The merge belongs to the history, beside the view-owned
    typing group: commits merge whatever the view, pause or size; a
    checkpoint, a selection change, a mode change or a pane closing do
    not end it. The node's first commit's view is its snapshot pane:
    `before` is that pane's selection just before that commit; `after` is
    its selection when the replay ends, or, if it closed, its selection
    after its last commit, mapped through each later commit (another
    pane's commit maps it, as a live pane's would be). Undo and redo then
    follow the existing rule (the pane that runs them gets the snapshot;
    other panes are mapped). An undo, redo or `A-u`/`A-U` inside the macro
    ends the step and later edits form another (recorded limit).
    Searches run inline during a replay, whatever the document's size;
    LSP calls and file opens queue as usual and are not part of the step.
  - **The jumplist** ports Helix's `JumpList` (capacity 30; a push drops
    the entries after the current one and skips a duplicate of the last;
    `C-o` at the end pushes the current selection first and skips an
    entry equal to it). Pushes: `G` with a count, `g g`, `g e`, `C-s`
    (`save-selection`) and LSP jumps (`g d`); searches do not push. Flash
    has no `:N` line command, so that Helix push has no counterpart yet.
    One list per tile, kept on the view the tile shows (`Editor::show` is
    the one place a tile changes views, and moves the list); a split
    starts empty, as in Helix. Entries are markers in namespace `jumps`
    that collapse when their text is deleted, so an entry follows edits
    and never points past the end; evicting or truncating an entry, or
    closing its view, removes its markers; closing a document drops its
    entries and keeps each list's place. `C-i` and `tab` go forward (a
    terminal sends `tab` for `C-i`).
  - **Bindings:** normal `C-s` (was save) is `save-selection`, `C-o` (was
    open) is `jump-backward`; `C-i`/`tab` are `jump-forward`; select mode
    gets the same. Removed (class R, commands kept): normal `C-left
    C-right C-home C-end space o space W space q A-z A-y A-Z C-q C-v
    C-pageup C-pagedown`; select `space o space W space q C-q`; insert
    `C-f A-up A-down A-z A-y A-Z C-o C-q C-v C-pageup C-pagedown C-z`.
    Unbound as deferred (class D): normal `A-up A-down`, normal and select
    `space s`. Save is `:w`, quit `:q`, open `:o`.
  - **The table test** now holds every S, E, P and F row of gate `11b-1`
    to be ready (bound to its target and claimed by a test that pressed
    it), no later gate's row to be claimed, and no D or R row to be bound;
    the per-task target list and the pending-removal allowance are gone.
  - **Older tests** written with the Stage 6 keys (`A-z` undo, `C-q`
    quit, insert `C-o` open, `A-down`, `C-v`, `C-home`/`C-end`) bind them
    through a test config layer (`editor::tests::LEGACY_KEYS`, and insert
    `C-o` in the renderer's tests), so they keep driving the same commands
    through the same key path; the pty tests quit with `:q`.
- **Alternatives:** Helix's ungrouped replay (rejected by the owner); a
    replay group owned by the starting view (a macro that edits through
    two splits would split the step); raw offsets for a closed snapshot
    pane's `after` (a later edit that shortens the text makes redo fail
    validation); jump entries as plain offsets (they would drift with
    edits and could point past the end).
- **Evidence:** `editor::macros_tests` (notation round trip, recording,
    named registers and select mode, one step over two lines, over two
    panes from either pane, over two documents, with the snapshot pane
    closed and the text shortened, an undo inside, several cursors,
    nested and refused replays, empty and invalid registers, inline
    search, pastes), `editor::jumps_tests`, `editor::parity_tests`,
    `flash-term` `render::tests::status_shows_a_recording_macro`; the merge
    and the mapping were each disabled once to see those tests fail.
- **Reopen if:** the owner wants macros ungrouped as in Helix, `:N` added
    (it would push a jump), or `apps/flash/benches/editor.rs`'s pattern
    changed: its insert-mode `A-down` (add a cursor) is now unbound, so
    that one event no longer adds a cursor.

## 079 — Text objects with the seek rule; `m m` by plain text; paragraphs

- **Date:** 2026-11-21 (Stage 11b-2 T1; owner decisions 1 and 3 on the
  plan)
- **Decision:**
  - `m i`/`m a` (normal and select) take the next character key as the
    object, as Helix 25.07.1's `select_textobject`: `w`/`W` word, `p`
    paragraph, `m` the closest bracket pair, any non-alphanumeric char a
    pair; `t f a c T e` are tree-sitter objects (Task 3); `g` (a diff
    hunk) reports `no diff for this document (no version control)`; any
    other letter leaves the selection; a non-char key cancels. Select mode
    stays select mode.
  - **The seek rule** (owner): a pair around the cursor wins (Helix's
    nesting search, `count` levels out, across lines); otherwise the next
    pair after the cursor on its line, never one before it. A char that
    pairs with itself (`" ' `` ` ``, any non-bracket) pairs left to right
    on the cursor's line, a delimiter after an odd run of backslashes not
    counting; a cursor on either delimiter belongs to that pair. No pair:
    the selection stays and the status line says `no "(" pair on the
    line`. `m i`/`m a` skip Helix's range check that refuses a cursor on
    the text's last char. Surround (`m s m r m d`) keeps Helix's rule.
  - **`m m` and the closest-pair object are plain text** (owner): Helix's
    own fallback (`find_matching_bracket_plaintext`, at most 10 000
    chars; `find_nth_closest_pairs_plain`, brackets only). Helix uses the
    syntax tree when it has one, so brackets inside strings and comments
    count in Flash; the `m m` rows are class P.
  - `[ p`/`] p` port Helix's paragraph moves (select mode extends).
  - The code is `crates/flash-core/src/textobject/` (MPL-2.0, ported from
    `textobject.rs`, `surround.rs`, `match_brackets.rs` and
    `movement.rs`, on byte offsets; words by grapheme). Helix's empty
    last row counts as a blank line, as its `rope_is_line_ending` does.
- **Alternatives:** Helix's pair search unchanged (needs the cursor
  inside; owner: no); `m m` as a worker request (asynchronous).
- **Evidence:** `textobject::tests` (Helix's word, paragraph, pair and
  paragraph-move tests translated, the seek cases marked; one Helix
  literal, `core-movement.rs.txt:2125`, changes its own text and is
  replaced by the hand-traced result), `editor::objects_tests`.

## 080 — Surround: `m s`, `m r`, `m d`

- **Date:** 2026-11-21 (Stage 11b-2 T2)
- **Decision:** Helix 25.07.1's surround in normal and select mode, by
  plain text (`get_surround_pos` over `find_nth_pairs_pos` and the
  closest-pair search):
  - `m s` puts the next key's pair (`(` or `)` both give `()`; a char in
    no pair doubles itself; `ret` the document's line ending) around every
    range, which grows over it; one undo step; select mode ends.
  - `m r` reads the pair (`m`: the closest), `count` levels out, shows its
    positions as the selection, then reads the new pair; each old
    delimiter is replaced by the new one's char. A key that is not a char
    (`esc` included) puts the selection back and changes nothing.
  - `m d` deletes the pair (`m`: the closest), `count` levels out.
  - Errors are Helix's messages; two ranges resolving to one pair are
    `Cursors overlap for a single surround pair range`; a cursor on a
    quote is `Cursor on ambiguous surround pair` (the seek rule is
    `m i`/`m a`'s only).
- **Evidence:** `editor::surround_tests`.

## 081 — Tree-sitter objects and `[`/`]` jumps through the syntax worker

- **Date:** 2026-11-21 (Stage 11b-2 T3; owner decisions 2 and 4)
- **Decision:**
  - `m i`/`m a` with `t f a c T e` (class, function, parameter, comment,
    test, entry) and the jumps `] f [ f ] t [ t ] a [ a ] c [ c ] e [ e
    ] T [ T` (normal and select) ask the syntax worker. The request rides
    on a `SyntaxJob` (`objects: Some(Box<ObjectQuery>)`, no windows when
    nothing else is due); a later highlight job merged into an unstarted
    one keeps it. The worker answers from its tree with Helix 25.07.1's
    `textobjects.scm` for Rust, C and Python, ported verbatim
    (`crates/flash-syntax/queries/`; MPL-2.0); TOML and JSON have none.
  - Helix's rules: a selection is the smallest `<object>.inside` /
    `.around` node containing the cursor; a jump takes the first of
    `.movement`, `.around`, `.inside` the query defines, the least start
    after the cursor (ties: the longer) or the greatest end before it,
    `count` times; a capture with several nodes in one match (a
    quantifier, or the parameter-and-comma group) is one range; a node
    ending at the text's end is refused. Normal mode selects the node
    (head at its end forward, at its start backward); select mode keeps
    the anchor.
  - **The stale rule** (design §8): the answer applies only to the latest
    request, and only if its pane is focused and still shows the same
    document, revision, mode and selection (its selection version);
    otherwise it is dropped quietly. A pane of the same document with an
    identical selection does not get another's answer.
  - Messages: `no syntax tree for <object> objects in this document` (no
    language, `syntax` off, past `syntax-max-bytes`); `no <object> object
    for <language>` (no query, or no such capture: the selection stays);
    no object found: the selection stays, quietly.
  - **Entry and test jumps** (owner): `[ e ] e [ T ] T` move from D to S
    in gate 11b-2 (the gate is 61 rows).
  - **In a macro replay** (owner): refused with `tree-sitter objects do
    not run in macros`, no worker request, and the replay goes on; no
    late answer can move the selection, since nothing waits.
- **Alternatives:** parsing on the main thread (against Stage 9); a
  separate request type and worker channel (the job already carries the
  text, the edits and the per-document ordering).
- **Evidence:** `editor::objects_tests` (answers by hand: the queries'
  shape, the stale cases, the messages, every jump key in both modes, the
  replay); `flash-syntax` `tests::textobject_queries_compile`,
  `rust_functions_parameters_comments`, `test_and_entry_jumps` (Rust,
  Python and C, the missing capture), `an_object_ending_at_the_text_end_is_refused`,
  `toml_has_no_objects`, `merge_keeps_an_object_query`, through the real
  worker code. Disabling the query made the jump tests fail.

## 082 — Jump labels: `g w`, select `g w`, `ret`

- **Date:** 2026-11-22 (Stage 11b-2 T4)
- **Decision:**
  - `goto-word` (normal `g w`, and the owner's `ret`) and
    `extend-to-word` (select `g w`) port Helix 25.07.1's `jump_to_word`:
    candidates alternate forward (next word end) and backward (previous
    word start) from the cursor, words of two word graphemes or more,
    the cursor's own word skipped, at most 26 × 26; label *i* is letters
    `i / 26`, `i % 26` from `a`–`z` over the word's first two graphemes.
    Select mode keeps the anchor side; normal mode selects the word; no
    jumplist push (Helix).
  - The labels are core state (`Editor::jump_labels`, `JumpLabels`); the
    renderer draws them in `ui.virtual.jump-label` over the pane that
    asked (a wide grapheme: its letter, then a blank). The two letters go
    through 11b-1's pending input (`InputKind::JumpLabel`).
  - **Where Flash differs from Helix** (a review of the T4 tree):
    - Only words drawn on screen get labels: a word scrolled away
      sideways, or on a wrapped row below the screen, gets none (Helix
      labels whole lines, so those took letters no one could see). The
      scan stops in a direction once a word is past the screen's first
      or last row (or edge, on that row's line), so `g w` on one long
      line does not walk it to the end.
    - Labels are current only while their pane is focused and its
      document's revision and primary selection are those they were laid
      out for. Otherwise they are not drawn, the wait ends at the end of
      the event that made them stale (a paste), and a key arriving while
      stale acts as usual (a selection moved outside `handle`), so an
      old jump never overwrites a new selection.
    - A first letter no label starts with ends the wait (Helix waits for
      one more key when the prefix equals the label count).
  - A key with modifiers or outside the alphabet cancels; a resize, an
    edit, and a focus or mode change drop the labels.
- **Alternatives:** labels as a renderer overlay (the core could not
  check the second key against what was drawn); Helix's line range
  (labels off screen).
- **Evidence:** `editor::labels_tests` (order, letters, the 676 limit,
  both select-mode sides, cancels, edits, focus, resize, and the four
  review cases: paste, external selection change, empty prefix, hidden
  words sideways and below a wrapped screen, each failing first);
  `flash-term` `render::tests::jump_labels_are_drawn_over_their_targets`
  (soft wrap, gutter, wide grapheme, one pane of two).

## 083 — Comment toggles and the diagnostic jumps

- **Date:** 2026-11-22 (Stage 11b-2 T5)
- **Decision:**
  - `toggle-comments` (normal and select `C-c`, `space c`; class P: line
    comments only, Helix can choose block comments) and
    `toggle-line-comments` (`space A-c`) port Helix 25.07.1's
    `toggle_line_comments`: if every non-blank selected line has the
    token at its first non-blank, each loses it with one following space
    (none if any line lacks the space); otherwise each gets `<token> ` at
    the lines' smallest indent. Blank lines stay; a line under several
    ranges counts once; one undo step; select mode ends.
  - **Where Flash differs from Helix:** uncommenting removes each line's
    token where that line has it (Helix removes at the smallest indent,
    which cuts into a deeper line's indent: `  // a` / `    // b` became
    `  a` / `  / b`); a language without a token gets
    `no comment token for <language>` (or `for this document`) and no
    change (Helix falls back to `#`; owner: no guessing).
  - The token is `[languages.<name>] comment-token` (a non-blank string),
    the user's over the defaults'. The defaults (`default-config.toml`):
    rust `//`, c `//`, python `#`, toml `#`; json has none. A
    `[languages.<name>]` entry now takes `language-servers` and/or
    `comment-token`, each checked on its own (an error names
    `languages.<name>.<key>`; an unknown key is an error). `J` uses the
    built-in token lists and also the configured token.
  - Normal `C-c` stops being `copy` (Flash, Stage 7) and toggles
    comments (Helix); `y` copies. Insert `C-c` still leaves insert mode
    (DECISIONS 060).
  - `] d` / `[ d` / `] D` / `[ D` (normal and select) select a diagnostic
    marker of the `lsp` namespace as Helix's `goto_*_diag`: the first
    starting after the primary cursor, the last starting before it
    (selected end to start), the first, the last; no wrap; none, no change
    and no message. Select mode replaces the selection as Helix does.
    Not repeatable with `A-.` (Flash's last motion is find-char only).
- **Alternatives:** Helix's removal at the smallest indent (corrupts
  mixed-indent blocks); the `#` fallback (comments JSON with `#`).
- **Evidence:** `editor::comments_tests` (indent, blank lines, mixed
  indents, the margin rule, ranges on one line, CRLF, each language, the
  config override and error, no token, select mode, one undo, `J`);
  `editor::diagnostics_tests` (every jump in both modes, none, no
  message); `editor::tests::h_l_and_ctrl_c_defaults` updated for normal
  `C-c`.

## 084 — `X`, `V`, and both gates in the table test

- **Date:** 2026-11-22 (Stage 11b-2 T6)
- **Decision:**
  - `select-line-upward` (normal and select `X`; owner: `x` mirrored) is
    Helix 25.07.1's `extend_line_above` (a command Helix leaves unbound):
    a range that is not whole lines becomes its whole lines facing
    backward (head at the first line's start) and `count - 1` more lines
    up; whole lines grow by `count` lines up; at the first line,
    unchanged. Select mode keeps the anchor (`put_cursor`): the head goes
    to its line's start, then up by lines.
  - `select-line-by-word-rule` (normal and select `V`; owner: lines like
    `w`): the cursor's grapheme through its line's end, the break
    included (to the text's end on an unterminated last line); a range
    already ending just after a line break with its head there, or whole
    lines, becomes the whole next line (it moves, it does not extend);
    `count` steps; no line after: unchanged. Select mode keeps the anchor
    and moves the head to the step's end.
  - **Where this differs from the plan's wording:** the plan made a
    "whole line" (starting at a line start) the only case that moves on,
    so `V V` from mid-line would have shrunk to the line break; a step is
    "taken" when it ends just after a break with its head there. A
    cursor on an empty line is the same range as that line selected, so
    `V` there takes the next line (otherwise `V` could never leave an
    empty line).
  - `GATE` in `editor::parity_tests` is `["11b-1", "11b-2"]`: every S, E,
    P and F row of both gates (61 in 11b-2) is bound to its target and
    claimed by a behaviour test that pressed it; a claim outside them
    fails `later_gates_are_not_claimed`.
- **Evidence:** `editor::line_keys_tests` (`X` mid-line, `X X`, `3 X`,
  `x 2 X`, the first line, CRLF, select mode; `V` mid-line, `V V`, an
  empty line, the unterminated and terminated last lines, `2 V`, `x V`,
  select mode); `editor::parity_tests::rows_report_their_state` with
  both gates.

## 085 — Automatic LSP completion: a deadline the frontend waits for

- **Date:** 2026-11-22 (owner request in STATUS "Feature requests",
  built alongside Stage 11b-2)
- **Decision:**
  - Two global options: `auto-completion` (bool, off) and
    `auto-completion-delay-ms` (0–60 000, default 250, Helix's
    `completion-timeout`). With it on, a key that changes the text in
    insert mode, in a document with a server session, with one cursor
    and at least two word graphemes before it (Helix's
    `completion-trigger-len`), (re)starts the pause; any other key or a
    paste ends it. When the pause ends, completion is asked at the cursor
    exactly as `C-space` does, if the view is still focused in insert
    mode, the document at the same revision, one cursor where it was, and
    no call outstanding. `C-space` and `C-x` work as before either way.
  - Replies go through DECISIONS 062's rule (session, revision, focus,
    cursor). An automatic ask is quiet: no message for an empty answer,
    a failure, a timeout, no server, or several cursors (a key the user
    pressed still reports them).
  - **Time stays an input** (DECISIONS 017): the core keeps no clock.
    `Editor::deadline()` says when it next needs time;
    `Editor::tick_at(t)` reports it; `handle_at(event, t)` first fires
    anything due by `t` (at its own deadline), so a trace replay makes the
    same requests at the same times without recording ticks. The app's
    `Source::wait` takes the deadline (`poll(2)` with a timeout, or
    `recv_timeout`) and ticks at the deadline's own time, not the wake-up's.
  - Not included: the server's trigger characters (`.`, `::`): flash-lsp
    does not keep `completionProvider.triggerCharacters` yet, so a pause
    right after `foo.` asks nothing until two word graphemes follow.
- **Alternatives:** a timer thread in the frontend sending ticks (time
  would not be an input, and replays would diverge); asking on every key
  (one request per keystroke, most dropped as stale).
- **Evidence:** `editor::auto_completion_tests` (off by default, one ask
  after the pause and not before, the deadline moving with typing and
  with the option, an overdue pause fired before the next event, what
  does not ask, quiet answers, stale answers dropped, `C-space`/`C-x`);
  `source::tests::a_threaded_wait_stops_at_its_deadline`; the pty test
  `auto_completion_shows_the_list_after_a_pause` through the app and the
  fake server (it fails with the main loop's tick removed).

## 086 — A save's conflict check names the open file by any spelling

- **Date:** 2026-11-22 (STATUS "Known bugs", audit 2026-11-18, Medium)
- **Decision:** the expected disk state was chosen by exact path
  equality, so `:w dir/../foo.txt` (or a symlink to the open file, or an
  absolute spelling of a relative path) on the open `foo.txt` was a
  `Conflict`, and declining lost the save. Now `SaveSnapshot` carries the
  document's own file and disk state (`own`), not a precomputed
  `expected`; `file::save_document` (used by the I/O thread and the
  synchronous path) compares against it if the save's path names the
  same file once both are resolved as a save resolves its target
  (`file::same_path_target`: symlinks followed, `.`/`..` gone), and
  otherwise requires that the path not exist yet. Resolving is I/O, so
  it happens on the I/O thread, never in the core. `save_snapshot` no
  longer takes the path.
- **Evidence:** `file::tests::a_document_saved_under_another_spelling_of_its_path_is_not_a_conflict`
  (`d/sub/../a` and a symlink saved without a conflict, a different
  existing file still a conflict, a change behind the editor still a
  conflict; it fails with the old exact comparison).

## 087 — The review of `8fb3eda`: stale waits, answers and reads

- **Date:** 2026-11-22 (owner's review of the 11b-2 gate; seven findings
  reproduced with tests, plus a quadratic seek and a layout bug)
- **Decision:**
  - **A pending argument records its document's revision** (High). An
    edit while a key is awaited (a paste during `m r`'s second key, or
    anything else) ends the wait at the end of that event, and a key
    arriving while it is stale acts as usual: no command edits offsets
    taken before the edit. Jump labels already followed this rule
    (DECISIONS 082); now every pending kind does.
  - **Hover and completion answers apply only in the mode they were asked
    in** (High). Calls and popups record the view's mode; a popup is
    current only in it. A completion answered after `esc` no longer opens
    in normal mode (where `ret` accepted it).
  - **A new automatic completion replaces an outstanding completion**
    (Medium), as a key's does (DECISIONS 062); only another kind of call
    holds it back. A slow answer no longer swallows the next pause.
  - **Tree-sitter object answers need the current syntax session**
    (Medium): the document still parsed, in the job's language, the job
    from this session (`Editor::syntax_session_has`, the highlight rule).
  - **A jump label needs both letters drawn** (Medium): the word's first
    two graphemes must both be on screen.
  - **`comment-token` may not start or end with a blank** (Low): it is
    matched at a line's first non-blank, so such a token could only be
    added. An error names `languages.<name>.comment-token`.
  - **A hard link to the open file is the same file** (Low; amends
    DECISIONS 086): `same_path_target` also compares device and inode on
    Unix.
  - **The bracket seek is one pass** (performance): a stack of unclosed
    openers finds the leftmost opener on the line that is closed, the
    same as searching from each opener (a proptest compares them).
    16 000 unmatched `(` on a line: 140 ms → 156 µs in release.
  - **A wrapped row's read reaches one byte into the next character**
    (pre-11b-2, found by the review's release proptests): what a grapheme
    is depends on the next character (`\r` then `\n`, a ZWJ sequence), so
    an insert right after the last grapheme a row ending measured now
    counts as touching it; a read past the text's end keeps no mark.
- **Evidence:** failing-first tests, each named `review_*`, in
  `editor::surround_tests`, `editor::auto_completion_tests` (two),
  `editor::objects_tests`, `editor::labels_tests`,
  `editor::comments_tests`, `file::tests`,
  `textobject::tests::seek_bracket_one_pass`, and
  `layout::tests::review_cached_wrap_matches_fresh_after_cr_becomes_crlf`
  with the proptest seed; the reviewer's seven tests also pass unchanged
  against the tree. Layout proptests at 100 000 release cases pass.

## 088 — The second review (`411cae1`): what a wait and a popup belong to

- **Date:** 2026-11-22 (owner's second review of 11b-2; five findings and
  two neighbouring cases, each reproduced by a failing test)
- **Decision:**
  - **A pending argument belongs to its document's revision and its
    view's selection** (High; extends DECISIONS 087). Both are stamped
    when the event that asked for it settles (after `enforce_min` and
    scrolling), so the command's own selection change is part of it
    (`m r` shows the pair's positions while it waits); any later change,
    from a key or from outside `handle` (a definition reply, a click),
    ends the wait, and the next key acts as usual.
  - **Hover and completion popups never sit under a prompt or question**
    (High): a reply that arrives while one is open is not shown, an open
    list is not current while one is open (so `ret` goes to the
    question), and the automatic pause does not ask behind one.
  - **Leaving a mode ends the view's hover and completion call**, its
    popup and a pending automatic ask: an answer does not come back after
    `esc i` with the cursor where it was.
  - **Accepting a completion starts no pause** (Medium): the accepted
    text is not typing, so `ret` after a pause starts a line. Typing after
    it asks as usual.
  - **`comment-token` has no line breaks or control characters** (Low).
  - **The closest-pair search shares its backward searches**
    (performance; `m i m`, `m d m`, `m r m`): a close matched by an
    earlier search is jumped over (its stretch is balanced for its pair),
    and a failed search ends later ones of the same pair that reach it.
    The outer stack's pops are not reused: a pop across pair kinds
    (`( [ ) ] )`) is not balanced for one kind. 32 000 unmatched `)`:
    1.6 s → 0.8 ms in release; proptests compare it with the old search
    (mixed brackets, and parens only at 200 000 cases).
- **Evidence:** `editor::surround_tests::review_a_new_selection_while_m_r_waits_drops_it`;
  `editor::auto_completion_tests::review_a_late_completion_does_not_open_over_a_question`,
  `review_the_pause_does_not_ask_behind_a_prompt`,
  `review_accepting_does_not_ask_again`,
  `review_leaving_the_mode_ends_its_ask`;
  `editor::comments_tests::review_a_token_with_a_line_break_is_refused`;
  `textobject::tests::closest_pairs_shared_searches`. The reviewer's 14
  tests from both rounds pass unchanged against the tree.

## 089 — The third review (`c084354`): heads, counts, and label cells

- **Date:** 2026-11-22 (owner's third review of 11b-2; four findings,
  each reproduced by a failing test, plus the same count bug in `A-.`)
- **Decision:**
  - **Select-mode `X` moves the head on the head's line** (Medium;
    amends DECISIONS 084): the head's cursor goes to its line's start,
    then up `count` lines; before, a forward selection used the range's
    start (the anchor's line).
  - **A count stops when a step changes nothing** (Medium): the
    paragraph object stops past the last line, and `A-.` stops when its
    find no longer moves the selection (11b-1 code, same class). Results
    are unchanged; `100000000 m i p` is 54 ms → 8 µs in release. The
    other counted loops (`V`, word motions, `[ p`/`] p`, vertical rows,
    grapheme steps, history by time) already stop.
  - **A jump letter needs a cell** (Low): both graphemes a label covers
    must have nonzero width (a zero-width word grapheme such as U+1160
    gets no letter drawn).
  - **Labels are not drawn under a prompt or question** (Low), which owns
    the keys; the question's key ends the label wait.
- **Evidence:** `editor::line_keys_tests::review_select_x_moves_the_head_on_its_own_line`;
  `textobject::tests::review_a_huge_paragraph_count_stops_at_the_end`
  and `editor::pending_input_tests::review_a_huge_alt_dot_count_stops_when_nothing_moves`
  (both ran past a 60 s timeout before the fix);
  `editor::labels_tests::review_a_zero_width_grapheme_takes_no_letter`,
  `review_labels_are_not_shown_under_a_question`. The reviewer's 18
  tests from the three rounds pass unchanged.

## 090 — The independent review (`879ec5b`): windows, hidden words, answers, boundaries

- **Date:** 2026-11-22 (gate step 3, a fresh-context reviewer given only
  the stage report and the code; owner: fix all, the faster way where
  there is a choice)
- **Decision:**
  - **An object job keeps the highlight windows it replaces** (Medium).
    The worker merges jobs per document; an object job has no windows,
    so merging it over an unstarted highlight job dropped the edit's
    highlights, and the editor, counting them as asked for, never asked
    again. The merge keeps the replaced job's windows when the later job
    asks for none (the same revision in practice; clamped to the text if
    not). No cost on the key path.
  - **`g w` skips what is hidden sideways** (Medium). The word scan
    restarts past hidden stretches instead of walking them: forward, at
    the next line once a word is right of the edge, or at the category
    boundary before the left edge; backward, at the line start once a
    word is left of the edge, or at the category boundary after the right
    edge (`Layout::offset_at_column` finds the edge from the marks). The
    restart points are word boundaries, so the labels are the
    word-by-word scan's (a proptest compares them, 60 000 release cases).
    A 3 MB line on screen: 1.3 s → 0.1 ms in release.
  - **An interrupted `m r` puts the selection back** (Low): a wait ended
    without its key (a question, a mode change) restores the selection it
    replaced, if the document and the view's selection are still as it
    left them; after an edit or a new selection, nothing is put back.
  - **Object answers sort once** (Low): the captured nodes are sorted
    once; gotos are binary searches per step, selects one sweep of the
    cursors with a heap keyed by (length, match order), which keeps the
    first-match tie-break. `99999 ] f` over 40 000 functions: 1.2 s → 87 ms
    on the worker (the query itself, as in Helix; restricting it to a byte
    range could cut grouped captures at the edge, so it is not done). A
    proptest compares it with the scans (200 000 cases).
  - **Grapheme boundaries at chunk starts follow UAX #29** (pre-existing):
    unicode-segmentation 1.13.3 applies GB9b before GB5 in
    `provide_context` (a Prepend before CR said "no break" at a chunk
    start), and its chunked `next_boundary` can stop inside a Prepend +
    regional-indicator cluster. `is_grapheme_boundary` asks over a stack
    window of the chars on both sides when the offset starts a chunk; a
    grapheme step landing on a chunk start (only a step that crossed
    chunks can) is confirmed and stepped past. Prepend pieces join the
    text strategies, which found the second case. No dependency change;
    key p99 unchanged (185–249 µs).
- **Evidence:** `flash-syntax` `tests::review_an_object_job_keeps_the_highlight_windows_it_replaces`,
  `resolve_equivalence`; `editor::labels_tests::skips` (the equivalence
  proptest, and a 3 MB line that took 61 s in debug without the skips);
  `editor::surround_tests::review_an_interrupted_m_r_puts_the_selection_back`;
  `text::tests::review_a_prepend_before_a_control_breaks_at_any_chunk_start`
  and the text proptests with `small-chunks`. The reviewer's five
  reproducers pass.

## 091 — Stage 11c: Rust 1.89, the `ignore` walker, two gates, no LSP extras

- **Date:** 2026-11-22 (owner, before 11c's plan)
- **Decision:**
  - **The build minimum becomes Rust 1.89** (amends DECISIONS 053), so
    the pickers can use `frizbee` 0.13.0 (the owner's matcher, DECISIONS
    in PLAN Stage 11; the only version cached; `rust-version = "1.89.0"`).
    `rust-version` changes with the dependency in 11c-2; tests keep their
    1.88 note, now below the build minimum. The let-chain question of
    DECISIONS 053 goes away (1.88+ accepts them in edition 2024).
  - **The file picker walks with the `ignore` crate** (ripgrep's walker:
    `.gitignore`, `.ignore`, global excludes, parallel walking), a new
    dependency in 11c-2 with `globset` and `walkdir`; 0.4.34 (cached,
    1.88).
  - **11c is two gates**: 11c-1, the runner (`space x` as Emacs's
    `M-x compile`, error navigation, recompile, the selection filters
    `| ! A-| A-! $`); 11c-2, the picker component and the pickers. Each
    has its own plan, gate and approval, as 11b-1 and 11b-2.
  - **LSP rename and code actions stay out of 11c** (`space r`, `space a`:
    workspace edits across files are a feature of their own).
- **Alternatives:** keeping 1.85 with a matcher written here, or with an
  older `frizbee` the owner verifies on a 1.85 toolchain (none installed
  here); a walker written here (misses `.gitignore` edge cases); one 11c
  gate; adding rename and code actions.
- **What would reopen it:** a user who must build on Rust older than
  1.89.

## 092 — Stage 11c-1: the runner's keys, shell, failure rule, bounds and panes

- **Date:** 2026-11-22 (owner, before 11c-1's plan; each as proposed)
- **Decision:**
  - **Keys:** `] q` / `[ q` next and previous error from any pane
    (normal and select; free in Helix 25.07.1). In the output pane
    (`[keys.compilation]`, resolved first): `ret` opens the error, `R`
    recompiles, `C-c` stops; `C-c` stays the comment toggle elsewhere.
    Named commands `compile`, `recompile`, `compile-stop`,
    `compile-goto-error`, `next-error`, `previous-error`.
  - **Shell:** `sh -c`, fixed in 11c-1 (Helix's default).
  - **Filters read stdout only;** a non-zero exit fails, applies nothing
    and shows stderr's first line; `$` keeps the ranges that exit 0.
    Helix substitutes stderr when it is non-empty; the manifest rows are
    class P for this.
  - **Finish line:** the elapsed time, not the wall-clock time.
  - **Bounds:** 16 MiB of output per run with a note when cut; at most
    256 KiB taken per frame; one wake message per runner; filter output
    capped at 16 MiB, a cut result a failure; stop = SIGTERM to the
    process group, SIGKILL after 2 s; `space x` merges stdout and stderr.
  - **Panes:** the output is a horizontal split below, focus stays; an
    error opens in the last focused pane that is not the output pane.
  - **Run directory:** the focused document's directory, else Flash's
    working directory; recompile reuses the last run's.
- **Alternatives:** `A-g n` / `A-g p`; `g` for recompile (Emacs); Helix's
  stderr rule; focusing the output; always the working directory;
  wall-clock time; 4 MiB caps.
  - **Stopping a filter** (owner's review of the plan, same day): normal
    `esc` (`filter-stop`, which falls back to `normal-mode`) and
    `:filter-stop`. An accepted stop discards that run's result, even
    one the worker queued already.
  - **A stop covers the whole process group** (same review). The shell
    stays unreaped until the escalation has run, so a delayed SIGKILL
    can never reach a reused group ID.
  - **Defaults kept:** `*compilation*`; the output view does not follow
    new output; `next-error` focuses the source pane; shell commands are
    refused during a macro replay.
- **What would reopen it:** a user who needs another shell, or a tool
  whose errors only reach stderr on success.

## 093 — Stage 11c-1 Task 3: `space x`, `*compilation*`, recompile and stop

- **Date:** 2026-11-22 (Task 3 of the 11c-1 plan, within DECISIONS 092)
- **Decision:**
  - **Keys:** normal `space x` runs `compile` (manifest row class F,
    gate `11c-1`). The output pane's layer `[keys.compilation]` (mode
    `compilation`, a key layer only, as `[keys.completion]`) resolves
    before normal mode while the focused view shows `*compilation*` in
    normal mode; any key it does not bind acts as usual, and a sequence
    already pending in normal mode goes on there. It binds `ret` →
    `compile-goto-error` (Task 4 finds the error; until then `no error on
    this line`), `R` → `recompile`, `C-c` → `compile-stop`. The layer
    keys have no manifest rows (the manifest covers normal, select and
    insert only); behaviour tests cover them.
  - **Named commands:** `compile` (the prompt), `recompile`,
    `compile-stop`, `compile-goto-error`.
  - **The prompt:** `compile: `, prefilled with the last command; Enter
    on an empty command runs nothing (Helix). The command runs in the
    focused document's directory (a relative path under Flash's working
    directory), else the working directory; from the output pane, in
    the last run's directory. `R` and `:recompile` rerun the last
    command in its directory, without a prompt, or say `no command to
    run again`.
  - **`*compilation*`:** a read-only document with no path, named
    `*compilation*` on the status and separator lines. A run replaces
    its text with `$ {command}  # in {dir}` (the home directory as `~`)
    and one history root; output is appended outside history, no view
    follows it (a cursor at the very end stays too), and every view of
    it starts at the top. The end adds, after a newline if the output
    did not end with one, `output cut at 16 MiB: {n} bytes not shown`
    when output was dropped, then one of `finished in {t}`, `exited with
    status {n} in {t}`, `stopped in {t}`, `killed by signal {n} in {t}`,
    `could not start sh: {error}`; the status line shows `{command}: `
    and that text. An edit, undo or paste in it says `*compilation* is
    read-only`.
  - **The pane:** shown by a run in a split below the focused pane, focus
    staying; a pane already showing it is reused. Closing its last view
    keeps the document and the run, hidden; the next run shows it again.
    Quitting never asks about it.
  - **One run at a time:** a run while one is going asks `a command is
    running; stop it? (y/n) `. No keeps the old run; yes queues
    `StopRun(old)` then `Compile(new)`, and later output of the old run
    is ignored by its id. `C-c` in the pane and `:compile-stop` stop the
    run, or say `no command is running`.
  - **Macros:** accepting the prompt and recompiling say `shell commands
    do not run in macros` during a replay and run nothing.
  - **The main loop** routes `Compile`, `Filter` and `StopRun` to the
    runner. It takes from the runner only on a `Msg::Run` (the wake), or
    while `has_more()` still holds after such a take: then the next wait
    returns at once (queued keys first) and that frame takes again. A
    take is `take(RUN_TAKE_MAX)` into `run_output`, then every
    `take_filters()` result into `filter_done` (a stub until Task 5).
    Quitting drops the runner, killing every run's process group, before
    waiting for saves. A replay drops the run requests.
- **Alternatives:** the decision-7 rule taken literally in the output
  pane (the working directory); a focusing split; a cursor at the end
  that follows output (`compilation-scroll-output` t); refusing at the
  prompt's opening in a macro (the rest of the macro's keys would then
  edit the document); taking on every frame (it breaks the one-wake
  bound).
- **What would reopen it:** a user who wants the pane focused or
  following its output, or a key the layer shadows that they need there.

## 094 — Stage 11c-1 Task 4: error lines, `ret`, next and previous error

- **Date:** 2026-11-22 (Task 4 of the 11c-1 plan, within DECISIONS 092)
- **Decision:**
  - **Keys:** `] q` → `next-error` and `[ q` → `previous-error` in normal
    and select mode (four manifest rows, class F, gate `11c-1`; both
    free in Helix 25.07.1). `ret` in the output pane (`[keys.compilation]`)
    runs `compile-goto-error` on the cursor's line, or says `no error on
    this line`.
  - **Error lines:** each line of a run's output is parsed once, when its
    line break arrives (or the run ends, which closes an open line), from
    its first `ERROR_SCAN_MAX` bytes (`parse_error_line`: rustc `-->`,
    Python `File "…", line N`, then `path:line[:col]` at column 0). The
    first line and the cut and finish lines are never parsed. A relative
    path is joined to the run's directory without `.` components; an
    absolute one is kept. Each error line carries a marker in namespace
    `compile` over the line's text (without its line break), decorated
    `ui.compile.error` (default: underline); the current error's marker
    is `ui.compile.current` (default: bold and underline, so it does not
    look like a selection). A new run drops the old markers. The two
    scopes are decorations, drawn through `Editor::scope_style` as
    `ui.mark` is; they join `UI_SCOPES` (so a theme may set them) but
    not `UiStyles`, which holds only styles the renderer reads directly
    (a deviation from the plan's wording, which named both).
  - **Going to an error:** `] q` goes to the error after the current one
    (the first if none), `[ q` to the one before; past the ends they say
    `no more errors` / `no earlier errors` and nothing moves; with no
    compilation, `no compilation output`. The error becomes current, every
    view of `*compilation*` puts its cursor at the start of its line (a
    hidden output pane is shown again, below the source pane), and its
    file is shown at its place in the source pane, which takes the focus
    (Emacs's `next-error` selects the window).
  - **The source pane** is the last focused pane not showing
    `*compilation*` (tracked in `focus_to`), if still on screen; else the
    first such pane on screen; else (the output pane alone) the file
    opens in a split above the output pane (`Place::Above`). The choice
    is made again when a loaded file arrives if the pane it was asked for
    is gone or shows the output, so an error never opens in the output
    pane.
  - **The file:** a document already open whose path names the same file
    (a relative path taken under Flash's working directory, `.`
    components dropped; links are not followed, the core reads no files)
    is shown in the source pane with no request: in its own view if that
    pane shows it, else as `g f` shows a document. Otherwise
    `Request::Open` carries `OpenTarget.at: Some(LineCol)`; with `at`,
    `opened_at` places the cursor, and a missing file says `{path}: no
    such file` and opens nothing (without `at` it still opens a new
    file).
  - **The place** (`LineCol`, 1-based, the column counting characters):
    a line past the last goes to the last line (not the empty one after a
    final line break), a column past the line's end to its last
    character, an empty line or no column to the line's start.
- **Alternatives:** parsing the whole output on each piece (quadratic);
  a separate current marker beside the error marker; following links
  with `canonicalize` in the core (it reads no files); opening a missing
  file as a new one (an error's file is never made up).
- **What would reopen it:** output whose errors the parser misses or
  misplaces, a user who wants the focus kept in the output pane, or
  duplicate documents of one file reached through a link.

## 095 — Stage 11c-1 Task 5: selection filters and the stale-edit rule

- **Date:** 2026-11-22 (Task 5 of the 11c-1 plan, within DECISIONS 092)
- **Decision:**
  - **Keys:** in normal and select mode, `|` → `shell-pipe`, `A-|` →
    `shell-pipe-to`, `!` → `shell-insert-output`, `A-!` →
    `shell-append-output`, `$` → `shell-keep-pipe` (ten manifest rows,
    class P, gate `11c-1`: stdout only, a non-zero exit fails). Normal
    `esc` → `filter-stop` (class P, gate `11c-1`); insert and select
    `esc` stay `normal-mode`.
  - **Prompts:** Helix's labels with Flash's space: `pipe: `,
    `pipe-to: `, `insert-output: `, `append-output: `, `keep-pipe: `.
    Enter on an empty (or blank) command runs nothing; the command runs
    trimmed, as `space x`'s does, in the same directory (decision 7).
  - **Runs:** `|`, `A-|` and `$` feed each range's text to one run of
    its own; `!` and `A-!` run once with no input and use the one output
    for every range (Helix). While it runs the status line says
    `{command}: running`.
  - **The stale-edit rule:** Enter captures the document, the view, the
    document's revision and the selection. The result applies only if
    the document is still open at that revision; otherwise nothing
    applies and the status line says `{command}: the document changed;
    nothing applied` (a closed document counts as changed). The edit is
    never mapped or retargeted. A selection change alone does not make a
    result stale: it applies to the captured ranges.
  - **Applying:** `|`, `!` and `A-!` are one transaction through
    `Document::commit` (one undo step). Each output loses one trailing
    `\n` (and a `\r` before it) when its input did not end in `\n` (for
    `!` and `A-!`, the first range's text). Each range becomes its
    inserted output in its direction, the primary kept; the mode stays
    (Helix). If the filter's view is gone, another view of the document
    commits the edit and no selection is set (that view's is mapped).
    `A-|` changes nothing. `$` keeps the ranges whose run exited 0, the
    primary the first kept at or after the old primary, else the last;
    none kept says `no selections remaining` and keeps the selection.
    Success clears the status line.
  - **Failures** apply nothing and leave the selection:
    `{command}: exited with status {n}: {stderr_line}` (`killed by signal
    {n}` for a signal; without `: {stderr_line}` when stderr is empty),
    `{command}: output is not UTF-8`, `{command}: output over 16 MiB;
    nothing applied`, `{command}: could not start sh: {e}`,
    `{command}: stopped; nothing applied`.
  - **One filter per document; stopping** (decision 8): normal `esc` and
    `:filter-stop` stop the focused document's filter (`StopRun`, then
    `{command}: stopped; nothing applied`); with none they run
    `normal-mode`. A second filter on the same document queues
    `StopRun(old)` then `Filter(new)`. Each stop removes the capture at
    once, and `filter_done` applies only a result whose capture exists,
    so a success the worker queued before the stop is discarded and the
    later `Stopped` result says nothing. Filters on other documents are
    untouched.
  - **Refusals:** `|`, `!` and `A-!` on a read-only document
    (`*compilation*`) say `*compilation* is read-only` before the prompt
    opens (and again at Enter); `A-|` and `$`, which change no text, run
    there. During a macro replay Enter says `shell commands do not run in
    macros` (as `space x`, DECISIONS 093), and `esc` / `:filter-stop`
    stop nothing (a replay starts no filter, so its `esc` must not stop
    the user's): they run `normal-mode`.
  - **Run numbers:** compiles and filters share one counter.
- **Alternatives:** mapping a stale result through the edits made
  meanwhile (Helix runs filters synchronously, so it never has to);
  asking before stopping a document's running filter, as `space x`
  asks; refusing `A-|` and `$` on read-only documents; applying a
  success queued before a stop (rejected by the owner, decision 8).
- **What would reopen it:** a user who wants a filter's result kept
  through typing, more than one filter per document, or Helix's stderr
  rule.

## 096 — Stage 11c-1 gate: flood takes stay off key frames; the gate's numbers

- **Date:** 2026-11-22 (Task 6 of the 11c-1 plan; the fix is ruling T6-a,
  the acceptance bounds being binding)
- **Problem:** in the gate's first runs a command flooding error lines
  missed both bounds. The app's log gave a key p99 of 51.2 ms (p50
  10 ms), and in debug `a_flooding_command_keeps_typing_responsive` drew
  one key in 2.37 s. There were two causes:
  - **A take in a key's frame.** Each time the main loop caught up with
    the output, the runner queued a new wake. The drain loop picked that
    `Msg::Run` up right after a key and took in the same frame, so the
    take's cost was added to the key's latency.
  - **A take of error lines was expensive.** 256 KiB holds about 16 400
    error lines. A take of them cost 17–49 ms in release and 0.7–1 s in
    debug, against 1.4 ms (release) for the same bytes with no errors.
    In release the cost rose with every marker the run had made, because
    `Markers::add_all` sorted the whole store again on each call. In
    debug most of it was `Text::line_range` once per line, at about
    37 µs each.
- **Decision:**
  - **A frame that handled keys does not take.** A `Msg::Run` drained
    after a key sets `run_due`, and the next frame takes; `run_due`
    stays set until a take happens, so a deferred take is never lost.
    The one-wake bound and the take rule hold: a take still follows a
    received wake (in its frame or the next) or a take after which
    `has_more()` held, and the runner queues no new wake until a take.
  - **`Markers::add_all` appends** when every new marker sorts after
    every marker already in the store. The new markers are sorted, the
    last chunk is filled up to the chunk maximum, and the rest go into
    new chunks of half that size: O(new log new + one chunk). Any other
    batch rebuilds the store as before.
  - **An error line costs less.**
    - The `compile` namespace and the `ui.compile.error` scope are
      looked up once per take, not once per line.
    - An error whose path text is the same as the previous error's
      reuses that resolved path.
    - A new `Text::line_ranges` gives the lines' ranges in one forward
      pass from the first line. It returns what `Text::line_range` gives
      for each line.
  - **Unchanged:** `RUN_TAKE_MAX` (256 KiB), `RUN_OUTPUT_CAP`, the
    one-wake bound, `STOP_GRACE`, every error line marked (no cap), and
    the tests' 2 ms and 2 s bounds.
- **Evidence:**
  - **Before and after:** one 256 KiB take of error lines went from
    17–49 ms to 7–11 ms in release and from 0.68–0.97 s to 80–145 ms in
    debug.
  - **The release flood bench** (`interactive_latency`,
    `FLASH_PTY_RUN=flood`, with its setup typed key by key): the log's
    key p99 was 55–69 ms before the fix (three runs) and is 0.34 ms
    after it. The first byte on the terminal's side went from a p99 of
    5–42 ms, with only 88–154 of the 500 keys drawn on their own, to
    0.65–2.94 ms (runs 1–3: 2.94, 0.65 and 0.70 ms), with all 500 drawn
    on their own.
  - **The debug flood pty test** failed before the fix. Now the slowest
    key takes 0.15–0.35 s, with or without 12 CPU hogs (bound 2 s).
  - **New tests:**
    - `marker::tests::a_batch_after_every_marker_is_appended`,
      `an_append_after_a_shift_keeps_both_positions` and
      `a_batch_not_after_every_marker_is_rebuilt`;
    - `marker::proptests::appending_matches_rebuilding`: the same ids,
      markers, queries and chunk bookkeeping as the rebuild, before and
      after an edit;
    - `text::proptests::line_ranges_match_line_range`.
  - **Mutation checks:** mutating the append path four ways, and
    `line_ranges` two ways, each fails these tests.
- **The gate** (Task 6, after the fix):
  - **The bench types its setup.** In `interactive_latency`, the
    `space x` command is typed one key every 5 ms, as the measured keys
    are. Sent in one write, its 40-odd keys were handled as one batch,
    and their wait for each other set the log's p95 and p99 (about
    1–1.6 ms) without telling us anything about typing during a flood.
    The 500 measured keys and the 2 ms target are unchanged.
  - **The numbers:** three release runs each of no command, the brief's
    flood, a `yes` flood and a hang. Each used the 1 MB fixture as Rust,
    `cells`, 500 keys 5 ms apart
    (`bench/results/stage-11c-1-interactive.jsonl`):
    - none: log key p99 381–410 µs;
    - flood: 342–375 µs;
    - yes: 414–431 µs;
    - hang: 333–579 µs;
    - the first byte on the terminal's side: p99 0.65–2.9 ms, and
      4.7–5.0 ms for yes, where a key waits in the kernel for the take
      under way.

    The target (under 2 ms) holds in every run. The no-run baseline is
    the same at pre-11c the same hour (362–420 µs).
  - **The overlap is measured (fix 1).** The app's latency log has a
    `"source":"run"` line with the runner's counts: takes, bytes taken,
    takes that left a backlog, and input events handled while output
    waited or during a backlog. The bench repeats them in its pty-side
    line.
    - **The brief's flood** (`while :; do echo …; done`): output waited
      for 497–505 events. 1 057–1 910 takes left a backlog, and 261–407
      events were typed during one. It took 9.0–16.8 MB, reaching the
      cap in one run (flood 3).
    - **`yes`** (`FLASH_PTY_RUN=yes`): it reaches the 16 MiB cap at once,
      and its backlog drains in 63–64 full takes. Since 64 × 256 KiB =
      16 MiB, no flood can overlap more full takes under the bounds.
      106–155 measured keys were typed during that backlog.
  - **Gate checks:** `keytable.py . 11c-1` gives 16 rows, 0 unclaimed,
    and `editor::parity_tests` holds `11b-1`, `11b-2` and `11c-1`. The
    pty tests `space_x_shows_output_and_the_finish_line`,
    `a_hung_command_keeps_typing_responsive`,
    `a_flooding_command_keeps_typing_responsive` and
    `a_pipe_filter_replaces_the_selection` pass in debug and release.
- **Alternatives:**
  - bounding each frame's work by error lines or by time (not needed
    once a take is cheap and no key waits for one);
  - a cap on error markers per run (it changes behaviour; for the owner);
  - an O(1) chunk append for every batch whatever its order.
- **What would reopen it:**
  - output whose error lines are not appended in order;
  - a take that again costs more than a frame's budget for keys.

## 097 — Stage 11c-1 final review fixes

- **Date:** 2026-11-23 (the final whole-branch review of 11c-1,
  `final-review-report.md`; the controller's rulings on I-1 and M-1–M-8)
- **Problem:** the review found one Important issue and eight Minor ones:
  - **I-1:** a run keeps Flash's controlling terminal. A command that
    opens `/dev/tty` writes over the screen, and its first read stops
    it (SIGTTIN). A stopped group does not act on SIGTERM, so its stop
    waited for the SIGKILL.
  - **M-1:** each error line owned a copy of its path.
  - **M-2:** a line-by-line flood keeps one core busy taking and
    drawing.
  - **M-3:** a filter on a closed document ran until it exited.
  - **M-4:** a filter's failure was reported as `the document changed`
    if the user had edited meanwhile.
  - **M-5:** a missing run directory read as a missing `sh`.
  - **M-6:** no test checked the one-wake bound in the real main loop.
  - **M-7, M-8:** two doc inaccuracies, and ruling T4-c unrecorded.
- **Decision (behaviour):**
  - **A stop sends SIGCONT right after SIGTERM**, through `signal_group`
    under the run's lock and only while the shell is unreaped (fix 1),
    so a group stopped by job control acts on the SIGTERM. The end is
    still `Stopped` at `STOP_GRACE` (ruling T2-a): the zombie shell
    keeps the group, which then gets the (harmless) SIGKILL.
  - **A run's end redraws everything.** A frame that takes a compile's
    end or a filter's result invalidates the renderer, as after a
    suspend, so the next frame clears the screen and text a command
    wrote to `/dev/tty` goes.
  - **Closing a document stops its filter:** `close_document` queues
    `Request::StopRun` for the document's filter and drops its capture,
    so a result on its way is discarded.
  - **A filter's failure comes before the stale check.** A spawn failure,
    a non-zero exit, a cut or non-UTF-8 output says its own reason even
    if the document changed; only an `Ok` result is checked against the
    captured revision.
  - **Spawn errors name the run directory:** `could not start sh in
    {dir}: …`, for compiles and filters (the core formats it from the
    run's directory).
  - **Consecutive error lines share one `Rc<Path>`** (the core starts no
    threads, so `Rc`). Behaviour is unchanged.
  - **The real main loop counts runner wakes:** the wake closure counts
    each send, the main loop each receipt of a `Msg::Run`, and the
    latency log's `"source":"run"` line gains `most_wakes_queued`, the
    most queued at once. The flood pty test asserts it is 1.
- **Decision (recorded, not changed):**
  - I-1's limit and its workaround (`C-c` in the pane; avoid commands
    that prompt). The real fix is a new session for the child
    (`setsid`), which needs an owner decision: `pre_exec` is `unsafe`
    and `CommandExt::setsid` is unstable. No `setsid`, `unsafe` or
    `GIT_TERMINAL_PROMPT` was added.
  - M-2's busy core, as a limit; take coalescing is unchanged.
  - The memory of a flood's errors and markers, as a limit (M-1 shrinks
    it but does not bound it).
  - Ruling T4-c, as a deviation: error visits (`] q`, `[ q`, `ret`) do
    not use the jumplist, and `[ q` with no current error says `no
    earlier errors`; the owner may revise both.
  - M-7: DECISIONS 096's first-byte figure is now the data's 0.65–2.94
    ms, and the stage report's commit table names `d5f36fe`.
- **Evidence:** each behaviour change has a test that failed first (the
  stage report's Tests section lists them with their failures). `cargo
  fmt --check`, `cargo clippy -D warnings` and `cargo test --workspace`
  pass at `4074a22`.
- **Alternatives:**
  - `GIT_TERMINAL_PROMPT=0` for every run (not done, by the
    controller's ruling for this wave; it would change what a user's
    command does);
  - checking the run directory before spawning (naming it in the error
    says the same with no extra file access);
  - a path table indexed by `u32` for the errors (more code for the same
    sharing).
- **What would reopen it:**
  - an owner decision on `setsid` (or a build minimum where it is
    stable);
  - a flood whose error memory matters in practice (a cap on error
    markers is the owner's call).

## 098 — Stage 11c-1 owner review: a capped filter edit, the wake race, coalescing and 64 KiB takes

- **Date:** 2026-11-24 (the owner's review of 11c-1 at `c22e437`, with
  reproducers; approval held)
- **Problem:**
  - **A capped filter result could be multiplied.** `!` and `A-!`
    insert one output at every range: a 16 MiB result on three
    selections inserted 48 MiB, about 1 s on the editor thread and a
    153 MiB peak in the owner's reproducer.
  - **The one-wake bound had a race.** The main loop drained compile
    output and filter results in two calls. A filter finishing between
    them queued a wake, and the second call took its result and cleared
    the flag while that wake was still queued; the owner reproduced two
    queued wakes. A frame taking while `has_more` held could do the same
    after any take that emptied the outbox.
  - **A line-by-line flood cost a take per write:** 92k–269k takes per
    bench run, and the busy core recorded as M-2.
  - **A 256 KiB take of dense error lines** cost a p99 of 4.1 ms on the
    editor thread (the owner's microbenchmark; 1.3 ms at 64 KiB, for the
    same total).
- **Decision:**
  - **The copies count toward `FILTER_OUTPUT_CAP` together.** For `!`
    and `A-!`, the trimmed output's length times the number of ranges
    is checked before any copy is made; over the cap nothing is applied,
    and the message says `{command}: N copies of the output are over 16
    MiB; nothing applied`.
  - **One take, under one lock:** `Runner::take` returns the compile
    update and every finished filter (`Taken`); `take_filters` is gone.
  - **A wake's flag clears only after its receipt.** The main loop calls
    `Runner::received` as it dequeues a `Msg::Run`; only a take after
    that, once nothing is left, clears the flag. So at most one wake is
    ever in the channel, whatever order takes and results come in.
  - **Small compile output is coalesced.** Output less than a take waits
    up to `RUN_COALESCE` (4 ms) before its wake; a take's worth of
    output, the end and a filter result wake at once. The compile reader
    keeps the deadline, and a passed deadline is met between reads too,
    so output that never pauses (a pipe that is always readable) still
    gets its wake.
  - **`has_more` holds only while a received wake's take left
    something.** Small output that arrives after an emptying take brings
    its own coalesced wake, not an immediate take in the next frame.
  - **`RUN_TAKE_MAX` is 64 KiB** (was 256 KiB), by the owner's
    suggestion. A 16 MiB backlog now drains in 256 takes.
  - **Measured:** `Taken::waited` (how long the oldest output taken had
    waited) feeds `output_wait_mean_ns` and `output_wait_max_ns` in the
    app's `run` line; the bench's `pty-side` line repeats them and adds
    `cpu_ms`, Flash's CPU time over the keys and the 300 ms after them.
- **Evidence:**
  - Each change has a test that failed first: filter
    `review_one_output_for_many_selections_is_capped_in_total` (48 MiB
    inserted), runner
    `review_a_take_before_its_wake_is_received_keeps_the_flag` (two wakes
    queued), `small_output_waits_for_the_coalesce_delay` (woken after 2
    ms), `a_flood_of_small_writes_is_taken_in_batches` (3 014 takes in
    0.5 s), `a_passed_deadline_is_met_while_data_never_pauses` (four reads,
    no deadline), `a_take_says_how_long_its_oldest_output_waited`, and
    `latency::tests::run_counts_json`. `a_full_take_and_the_end_wake_at_once`
    guards the bypasses.
  - The interactive bench (release, three runs each,
    `bench/results/stage-11c-1-review-*.jsonl`) at `c22e437`, with
    coalescing at 256 KiB, and with both:
    - the log's key p99 stays 0.19–0.30 ms in every run;
    - flood: takes 92 632–269 143 → 414–435; Flash's CPU 5.94–7.19 s →
      5.33–5.40 s (a no-run window costs 2.71–2.79 s); output waited 4.1
      ms on average, 8.3 ms at most; the pty side's first-byte p99 rose
      from 0.46–0.52 ms to 0.78–1.22 ms (fewer, larger takes);
    - yes: the pty side's first-byte p99 4.12–4.84 ms → 1.89–1.92 ms at
      64 KiB (3.17–4.85 ms with coalescing alone); CPU unchanged
      (5.90–6.04 s); the cap's backlog drains over 256 takes, so its
      oldest output waits up to 436–438 ms (208–384 ms at 256 KiB).
- **Alternatives:**
  - coalescing in the main loop (a deadline before taking): the wake
    itself would still be sent per write;
  - a longer delay (fewer takes, later output) or none for the first
    write after a pause (more takes); 4 ms is under a 60 Hz frame;
  - 32 KiB takes: the microbenchmark's p99 halves again, but the yes
    backlog would drain over 512 frames.
- **What would reopen it:** output that must show sooner than 4 ms, or
  a flood whose CPU matters in practice.

## 099 — Stage 11c-1 owner reviews 2 and 3: restart order, lost wakes, the frame budget and the caps

- **Date:** 2026-11-24 (the owner's second review at `51d7a56`, and a
  third while its fixes were under way, with reproducers; approval held)
- **Problem:** sixteen findings, each reproduced by the owner:
  - **Restart order:** a recompile started the new build while the old
    one's SIGTERM cleanup still ran; then each queued recompile kept its
    own waiting thread (64 cancelled recompiles left 65 threads).
  - **Lost wakes:** coalesced output stayed hidden until the command
    exited when it closed its pipes and slept (0.6 s), or when a read
    held only the first byte of a character.
  - **The frame budget:** two wakes in one drain took twice in a frame
    (128 KiB, with a key); with input queued without a pause, a finished
    command waited 178 ms for the first gap.
  - **Stale or wrong places:** a load for an error visited before a new
    run moved the source pane; a column cut at the 4096-byte scan cap
    was read as a shorter number; a directory with a newline shifted the
    error markers onto the header; a last line cut by the output cap
    (`x.c:1` of perhaps `x.c:12`) became an error.
  - **Memory:** output alternating two file names copied the joined path
    per error (74 MiB against 11 MiB); 16 MiB of bytes that are not
    UTF-8 kept 48 MiB of U+FFFD.
  - **Filters and prompts:** a filter past the cap that failed reported
    only the cut; `A-|` failed on stdout it never uses (not UTF-8), so
    later selections never ran; a multiline paste into a shell prompt
    joined the lines into one command.
  - **Saving the output** attached the path to the live document, so
    the saved file reopened as the next run's output.
- **Decision:**
  - **A recompile is queued** until every run it replaces is reaped. The
    runner keeps one queue: at most one job waits, behind one thread;
    a newer compile replaces the queued job; a stop of the queued job
    reports Stopped at once; dropping the runner closes the queue. A
    recompile after a stop therefore starts about `STOP_GRACE` (2 s)
    later (ruling T2-a).
  - **An owed wake is sent** as soon as the reader's loop ends (before
    waiting for the exit), and a read that decodes no new text leaves
    the owed deadline alone.
  - **`flash_app::schedule::RunSchedule`** owns the take rule: a wake is
    taken at once only in a frame that has handled no key and taken
    nothing; otherwise the take is due, taken at the next frame's start
    if no input waits, or once it has waited `RUN_DUE_MAX` (16 ms) even
    if input does. A take that leaves a backlog is due again.
  - **Error visits carry a tag** (`OpenTarget::visit`); a load whose
    visit is no longer the latest (another visit, or a new run) is
    dropped. Other opens carry none.
  - **A number that ends the scanned prefix is dropped** when the line
    went on with a digit; the output's line buffer records that when it
    cuts a line.
  - **The first output line is counted from the header's newlines**, and
    **the run's end does not parse an open line that the cap cut.**
  - **Each path text is resolved once per run** and shared by every
    error naming it.
  - **`RUN_OUTPUT_CAP` counts decoded text**, whole characters only;
    `dropped` still counts bytes read past it. A character cut short at
    the end shows as U+FFFD only if that fits.
  - **A filter's failure comes before its cut.** `FilterJob`'s
    `status_only` becomes `output: FilterUse` (`Text`, `Status`,
    `Discard`): `A-|` reads stdout and drops it, stops at the first
    failure as `|` does, and ends with `FilterOutput::Discarded`.
  - **A shell prompt** (`space x` and the filters) drops one final line
    break from a paste and refuses one with more lines: `a shell
    command is one line; the paste has N, nothing pasted`.
  - **A save of a read-only document is an export:** the file is
    written, the document keeps no path, and the message says `wrote`.
- **Evidence:** each fix has a test that failed first (listed in
  `docs/stages/stage-11c-1.md`, Tests); `RunSchedule`'s rules have unit
  tests of their own.
- **Alternatives:**
  - a recompile that kills the old run at once (SIGKILL): no cleanup
    for a build that traps SIGTERM;
  - escaping a newline in the shown directory: the header would no
    longer name the directory as it is;
  - keeping `A-|`'s output for a message: Helix shows none.
- **What would reopen it:** a build whose stop must not delay the next
  one, or a need to see `A-|`'s output.

## 100 — Stage 11c-1 owner reviews 4–6 and the syntax review: quitting, opening, LSP lines and shutdown, rendering, syntax scheduling, editing

- **Date:** 2026-11-24 (the owner's fourth review at `aa9663f`, the
  terminal/LSP/syntax review, the syntax-scheduling review, and the
  sixth review at `073114b`; each with reproducers; approval held)
- **Problem:** twenty-two findings, each reproduced by the owner:
  - **Quitting:** `:wq second.txt` quit when an earlier `:w first.txt`
    finished; `:wq keep.txt` quit while its overwrite question was open
    when a queued `:w other.txt` succeeded. Both exited 0 without the
    save asked for.
  - **Opening:** a delayed `g f` replaced the pane the focus had moved
    to; one file opened by an absolute and a relative path became two
    documents; an older Go to Definition that loaded a file took the
    focus back after a newer jump.
  - **Language servers:** positions after a lone `\r` were off (`(0, 4)`
    for `(1, 0)` in `foo\rbar`; Stage 10b's S2b); `exit` was sent before
    the `shutdown` answer.
  - **Rendering:** a search match over a line break was underlined on its
    first line only; a grapheme wider than two cells was left half drawn
    when overwritten.
  - **Syntax:** the request missed rows of a long wrapped line of emoji;
    a result for other lines blanked valid colors (scroll away and back);
    closing a file did not cancel its highlight or object query (about
    480 ms); a late text-object answer changed the selection under a
    prompt; installing a result 500 revisions old took about 11 ms; edit
    points scanned a 7.8 MB deletion (6–9 ms).
  - **Correctness elsewhere:** a trace could hold a line its reader
    refuses (a 3 MiB paste of NULs); `file.c:7x` cut after the `7` by the
    scan cap read as line 7; an offset inside a deleted character mapped
    to a valid-looking one; `r` refused two selections in one grapheme;
    `&` added 128 spaces a line and still did not align; a replayed `Q`
    stopped a live recording; `-99_999` decremented to `-_100_000`.
- **Decision:**
  - **`:wq` knows its own save.** The editor counts each document's
    saves asked and not yet reported; `:wq` records how many are ahead of
    it (a frontend reports one document's saves in order:
    `Request::Save` says so). A conflict moves it to `Asking`, where no
    save quits; yes re-arms it for the forced save.
  - **Loads go where they were asked.** A late `g f` opens in the pane
    that asked and leaves the focus alone; open documents are found by
    `document_at` (relative paths under the working directory, no `.`)
    for loads, `g f`, definitions and error visits; the error-visit
    count becomes a navigation count, so a newer jump drops an older
    definition's load and its pending cursor.
  - **LSP positions follow the protocol's lines** (DECISIONS 003 is
    unchanged for Flash's own lines). A document that may hold a lone CR
    (`has_lone_cr` at attach, kept by `may_add_lone_cr`, never cleared)
    has positions counted from the start; others are converted per line
    as before. **`exit` waits for the `shutdown` answer** within the
    same kill budget.
  - **Rendering:** a line's search window looks back up to `OVERRUN`
    bytes across line starts; the grid repairs a whole grapheme of any
    width, and the emitter counts all its cells.
  - **Syntax** keeps its architecture (incremental parse on the worker,
    the renderer reading cached spans): with long lines in view the
    request is the rows the view shows, laid out as the renderer does; a
    result replaces spans in its own windows only (64 Ki spans kept at
    most); the highlight and object queries stop on the worker's cancel
    flag (close and session change; not newer revisions); a prompt drops
    a pending object answer; a result over `STALE_MAP_BUDGET` (2^18
    span-revisions) is skipped; edit points come from the line index.
  - **Smaller fixes:** the trace writer refuses a line over its reader's
    limit (recording stops and says why); a number at the scan cap is
    read only if the next byte can end it (`ends_a_number`); the revision
    log keeps each revision's text (an O(1) rope snapshot) so mapping
    checks offsets at `from`; `r` merges ranges that widen into one
    grapheme; `&` that cannot settle applies nothing and says so; `Q` in
    a replay does nothing; a decimal's minus sign is not a digit.
- **Evidence:** each fix has a test that failed first (listed in
  `docs/stages/stage-11c-1.md`, Tests); the LSP fixes also run through
  the fake server, which now follows the protocol's line rule and can
  record the shutdown order.
- **Alternatives:**
  - per-save tickets on `Request::Save` for `:wq`: a frontend API change
    for what the order already tells;
  - escaping lone CRs out of the LSP text, or reopening DECISIONS 003
    (Flash's lines): both change what the user's file is or how it is
    drawn;
  - a regex check for patterns that can match a line break, to keep the
    old lookback: not sound (`[\x00-\x7f]` matches one);
  - `&` by character columns as Helix does: reopens B18;
  - cancelling the worker on every newer revision: starves a large file.
- **What would reopen it:** a frontend that reports saves out of order;
  LSP work on files with lone CRs that are large enough for the exact
  path to cost; a measured flicker past the 64 Ki-span cap.

## 101 — The document owns its lone-CR count; LSP snapshots carry it

- **Date:** 2026-11-27 (owner review of the audit commits, after
  `a54db70` and `1034074`)
- **Problem:** a lone CR (`"\r"` not before `"\n"`) ends a line for LSP
  but not for Flash, so positions in a text with one are counted from
  its start. `a54db70` made the language-server thread rebuild the
  count from the commits it was sent, and the editor's definition jump
  still scanned the target text up to the position's line on the UI
  thread.
- **Decision:**
  - `Document` keeps the exact lone-CR count of its text, and the count
    of all CRs. A load counts both while it streams (`EndingCount`,
    beside the line-ending count; `Loaded::{lone_crs, crs}`), and
    `Document::new` in its one detection pass. Every commit, history
    move and untracked change updates them: CRs from the inserted text
    and the deleted bytes, lone CRs from the edited windows
    (`lsp::lone_crs_after`). A text with no CR and a change inserting
    none read nothing from the rope.
  - The count travels with the snapshot: `Request::LspAttach` and
    `Request::LspSync` carry the text's, and each `lsp::Change` its text
    before's (`before_lone_crs`). The manager stores what it is given
    (newest text and each kept older text) and converts each reply,
    diagnostic and catch-up change with the count of the text it
    converts against. It no longer scans at attach or reconstructs.
  - A definition jump converts with the target document's count
    (`offset_of_position_checked` is gone).
- **Evidence:** `commit/medium` bench, against HEAD: one cursor
  1.72 → 1.68 µs, 10 000 cursors 2.65 → 2.73 ms (+3%; a first version
  without the CR fast path cost +23%). CRLF texts still take two short
  window reads per edit, measured afterwards (`commit/medium-crlf`, the
  parent and this commit built in separate target directories; a shared
  one ran the same binary for both): 10 000 cursors typing `x` 2.80 →
  3.39 ms (+21%), Enter 3.08 → 3.41 ms (+11%, noisy parent); one cursor
  1.85 → 1.95 µs and 2.06 → 2.14 µs. With the count stubbed out in the
  same tree: 2.66 vs 3.31 ms, so about 0.6 ms per 10 000-cursor commit.
  Left as is until a workload needs it; the edits come in order, so a
  chunk reused from one window to the next would remove most lookups.
  Tests: `the_lone_cr_count_follows_each_edit`,
  `the_updated_lone_cr_count_is_a_recount`,
  `the_lone_cr_count_follows_edits_at_a_chunk_boundary` (CR and LF on
  two sides of a rope chunk boundary, undo, redo, a jump),
  `the_cr_count_follows_inserts_and_deletions`, the document property
  test's count check, `loading_counts_lone_crs_across_reads`,
  `a_definition_uses_the_documents_lone_cr_count`,
  `a_late_reply_uses_the_lone_cr_count_of_its_snapshot` (fake server;
  fails if the newest text's count is used).
- **What would reopen it:** another per-text fact LSP needs (then one
  snapshot type rather than another field), or a CRLF multi-cursor
  workload where the window reads show up.

## 102 — Stage 11c-1 approved; a run keeps sharing Flash's terminal

- **Date:** 2026-11-27 (owner, at `c6b62e9`)
- **Decision:** Stage 11c-1 is approved. Its known limitation is
  accepted as is: a run is a background process group in Flash's
  session, so a command that opens `/dev/tty` (an ssh passphrase in
  `git push`, `sudo`, `gpg` with pinentry-tty, `git commit`'s editor)
  writes over the screen and stops on its first read (SIGTTIN). The
  mitigations stay (SIGCONT after SIGTERM on a stop, a full redraw when
  a run ends) and so does the workaround (`C-c` in the output pane,
  `esc` / `:filter-stop` for a filter).
- **Replaces:** the owner's 2026-11-24 choice of `process-wrap`'s
  session wrapper for this (final review I-1), which was never built:
  the crate is not in the offline cargo cache.
- **Why not now:** a new session per run needs `CommandExt::setsid`
  (still unstable on rustc 1.99.1), an `unsafe` `pre_exec` (against
  `forbid(unsafe_code)`), or `setsid(1)` (Linux-only, and it forks when
  its caller leads a process group, against the pid-is-the-group
  reaping of DECISIONS 092–100). Even then a prompting command would
  fail with no terminal, not prompt.
- **What would reopen it:** `setsid` stabilised, a decision to give a
  run a pty of its own (prompts answered in the output pane), or a
  command users need that prompts.

## 103 — Stage 11c-2: the pickers' keys, layout, matching, bounds and sources

- **Date:** 2026-11-27 (owner, approving the 11c-2 plan
  `docs/superpowers/plans/2026-11-27-stage-11c-2-pickers.md`; each as
  proposed, with three clarifications written into decision 4 and the
  plan's Tasks 2, 4, 6 and 7: a walk yields to matching, new items never
  cancel the current query's match; streamed batches carry their source
  generation and pending items are bounded; the pty gate checks the
  rendered picker)
- **Decision:**

  1. **Keys.** Bound in normal and select mode, as Helix 25.07.1:
     `space f` files from the workspace root, `space F` files from Flash's
     working directory, `space b` buffers, `space j` jumplist, `space s`
     document symbols, `space S` workspace symbols, `space d` document
     diagnostics, `space D` workspace diagnostics, `space /` global
     search, `space ?` command palette, `space '` last picker, `g r`
     references. In the picker (`[keys.picker]`, from `ui-picker.rs.txt`
     1053-1124): `up` `C-p` `S-tab` previous, `down` `C-n` `tab` next
     (both wrap), `pageup` `C-u` / `pagedown` `C-d` a page, `home` / `end`
     first / last, `ret` open and close, `A-ret` open and stay, `C-s` open
     in a horizontal split, `C-v` in a vertical split, `C-t` toggle the
     preview, `esc` `C-c` close. `backspace`, `del`, `left`, `right` edit
     the query as in the prompt; other printable keys are typed into it.
     Named commands: `picker-files`, `picker-files-here`, `picker-buffers`,
     `picker-jumps`, `picker-symbols`, `picker-workspace-symbols`,
     `picker-diagnostics`, `picker-workspace-diagnostics`,
     `picker-global-search`, `picker-commands`, `picker-last`,
     `goto-references`, and `picker-next`, `picker-previous`,
     `picker-page-down`, `picker-page-up`, `picker-first`, `picker-last-row`,
     `picker-accept`, `picker-accept-stay`, `picker-accept-split`,
     `picker-accept-vsplit`, `picker-toggle-preview`, `picker-close`.
  2. **Layout.** The picker overlays the whole editor area (all tiles),
     inset by one cell, with a border. The query line is at the top, with
     `matched/total` on its right; the list fills the left half, the
     preview the right half. Below 72 columns (Helix's
     `MIN_AREA_WIDTH_FOR_PREVIEW`) or with the preview toggled off, the
     list takes the whole width. Matched characters are drawn with
     `ui.picker.match` (new theme key, default `bold`), the current row
     with `ui.selection`.
  3. **Matching.** `frizbee` with its defaults, which are Helix's
     behaviour: no typos (`max_typos: Some(0)`), smart case, ties in item
     order. The query is parsed with `Matcher::from_query`: space-separated
     atoms, `'` substring, `^` prefix, `$` suffix, `!` negation. Helix's
     `%column` filters are deferred (class P on the rows that have
     columns). An empty query lists the items in their own order.
  4. **Bounds.**
     - A result set holds at most 2,000 rows (`PICKER_ROWS`), with
       highlights; the count shows every match (`2000+ of 123456` when
       cut). A match job checks its cancel flag every 8,192 items
       (`MATCH_CHUNK`).
     - Only a query change cancels a running match. New items do not: the
       running match finishes, its result over the items it saw is shown,
       and then the picker asks again over all of them. A result for the
       current query replaces the shown one only if it covers at least as
       many items.
     - The one worker interleaves: a walk or search hands over a batch of
       at most 1,024 items at a time, and a waiting match or preview runs
       before its next batch.
     - Pending items are bounded: the worker holds at most 65,536 untaken
       items (`PICKER_PENDING_ITEMS`); a walk or search waits while it is
       full. A batch carries the generation of the walk or search that
       made it, and the editor drops a batch whose generation is not the
       picker's current one.
     - Items: at most 1,000,000 per picker (`PICKER_ITEMS_MAX`); a walk
       that reaches it stops and the count says `listing stopped`.
     - Per frame the main loop takes at most one result set, 8,192 new
       items (`PICKER_TAKE_ITEMS`) and one preview.
     - Wake messages: at most one queued for the picker worker.
     - Previews: files up to 10 MiB (Helix's
       `MAX_FILE_SIZE_FOR_PREVIEW`); binary if the first 1 KiB has a NUL
       or the file is not UTF-8; at most 16 previews cached per picker.
  5. **Sources.**
     - **Files:** the `ignore` walker with Helix's defaults
       (`FilePickerConfig::default`, `view-editor.rs.txt:208`): hidden
       files skipped, links followed and deduplicated inside the root,
       `.gitignore`, `.ignore`, global and exclude files honoured, sorted
       by name, compressed archives and `.git .pijul .jj .hg .svn`
       skipped (`term-lib.rs.txt` `filter_picker_entry`). The workspace
       root is the nearest ancestor of Flash's working directory holding
       one of those VCS directories, else the working directory. Paths
       are shown relative to the root; the label is lossy UTF-8, the open
       uses the real path.
     - **Buffers:** every document with a view or a path, most recently
       focused first, marked `+` when modified.
     - **Jumplist:** the focused view's jumps, newest first, as
       `path:line  text of the line`.
     - **Diagnostics:** `space d` the focused document's, `space D` every
       open document's, by severity then position. Diagnostics for files
       that are not open are not kept by Flash (Stage 10), so `space D`
       lists open documents only: class P.
     - **Symbols:** `textDocument/documentSymbol` (flattened, with the
       container's name) and `workspace/symbol`, re-asked 275 ms after the
       query last changed. **References:** `textDocument/references`,
       declaration included, as Helix.
     - **Global search:** the query is a regex with smart case (as Helix's
       `search.smart_case` default: a pattern without an uppercase letter
       matches any case; global search only, `/` is unchanged), re-run 275 ms after it last changed (Helix's
       debounce), over the files the file walker would list. Open
       documents are searched in memory, so unsaved edits are found.
       Binary files (a NUL) are skipped. At most 100,000 results.
     - **Command palette:** every named command with its keys in the
       current mode and its doc string.
     - **Last picker:** reopens the last closed picker with its query and
       items (not re-run).
  6. **Accept.** Files and buffers open in the focused pane (or a split);
     a jump, diagnostic, symbol, reference or search result opens its
     place and selects its range (a search result: the whole line, as
     Helix), recorded in the jumplist. A command runs as if typed with no
     count. An item whose target is gone (a closed buffer, a deleted
     file) says so on the status line and the picker stays open.
  7. **Macros.** Pickers do not open during a macro replay (`pickers do
     not run in macros`), as shell commands (DECISIONS 092).

- **Also:** smart case is global search's only; `/` is unchanged.
  Ranking is `frizbee` 0.13.0 in `crates/flash-pick`, which knows no Flash
  types (its `unsafe` stays in `frizbee`; `flash-pick` forbids its own),
  and the build minimum is 1.89 (DECISIONS 091).
- **Alternatives:** Helix's nucleo matcher (not the owner's choice,
  DECISIONS 091); keeping every match row (unbounded memory per query);
  cancelling on every new batch (a long walk would show nothing until it
  ends).
- **What would reopen it:** a picker whose source cannot stream in
  generations; a workload that needs more than 2,000 rows browsed.

## 104 — Stage 11c-2 Task 2: the picker component and the pickers without I/O

- **Date:** 2026-11-27 (Stage 11c-2 Task 2; within DECISIONS 103)
- **Decision:**
  - **Keys:** `space b j d D ? '` in normal and select mode;
    `[keys.picker]` holds Helix's picker keys (decision 1) and
    `backspace del left right` (`picker-backspace`, `picker-delete`,
    `picker-left`, `picker-right`) for the query. The picker is an input
    mode (`ModeId::PICKER`, `insert_unbound`): while it is open every key
    goes to it, and an unbound printable key is typed into the query.
  - **Items:** each has a `label` (matched and shown) and a `detail`
    (shown only), as Helix matches a picker's first column by default.
    Buffers: the path relative to Flash's working directory, detail `+`
    when modified, most recently focused first (`focus_to` stamps the
    focused document). Jumps: `path:line`, detail the line's text,
    newest first, resolved when the picker opens (nothing edits while
    it is open). Diagnostics: the message, detail `line:col severity`
    (`path:line:col severity` for `space D`), errors first, then by
    document and position. Commands: the name, detail its keys in the
    focused view's mode and its doc string.
  - **Paging** moves by the screen's height less four rows (the
    border, the query line and its rule).
  - **Accept:** a document or jump opens in the focused view when it
    already shows that document, else as `place_document` places it; a
    place in an open document is mapped from its revision and pushes a
    jump; a command runs with the picker closed. A closed buffer says
    `that buffer is closed` and the picker stays open.
  - **Rows:** a new result keeps the cursor on its item if it is still
    listed, else on the first row.
- **What would reopen it:** Helix's `%column` filters (then a label per
  column).

## 105 — Stage 11c-2 Task 2 review: accepts, late file opens, live jumps

- **Date:** 2026-11-27 (fixes to Task 2 made outside the build session,
  reviewed and extended in it; within DECISIONS 103)
- **Decision:**
  - **Accept before the match:** `ret` (and the other accepts) while
    the shown rows are for an older query is remembered and runs when
    the current query's match arrives, so a fast `abc ret` is not lost
    and never opens a row of the older query. A query edit or closing
    the picker cancels it; a match with no rows does nothing.
  - **Files open late:** a file or a place in a file that is not open is
    loaded first; the picker closes (for `ret`, `C-s`, `C-v`) only once
    it opened. A missing file says `no such file`, is not made as a new
    file, and the picker stays open. A load finishing after the picker
    closed or another navigation started opens nothing. A place pushes
    its jump only once the file opened.
  - **Jumps** are resolved when accepted, from the jump's live markers
    (`space '` can reopen a jump picker after edits); a jump no longer
    in the list says `that jump is gone`. This replaces DECISIONS 104's
    "resolved when the picker opens".
  - **Places:** a place whose document's history no longer maps from
    its revision says `that location is stale`; one whose document
    closed says `that location is gone`.
  - **Input:** a paste while the picker is open goes into its query.
    In `*compilation*` an open picker owns `C-c` (closes it; the run
    keeps going).
  - **Diagnostics picker** counts columns from the previous diagnostic
    on the same line (linear per line, not per diagnostic).
- **What would reopen it:** Helix's synchronous matching (accepting
  whatever is shown) if the worker's round trip is ever measured to
  delay accepts noticeably.

## 106 — Stage 11c-2 Task 3: drawing the picker, and its worker

- **Date:** 2026-11-27 (Stage 11c-2 Task 3; within DECISIONS 103)
- **Decision:**
  - **Box:** over the views, inset one cell from the area above the
    status line (the status line stays), in `ui.popup` with a rounded
    `ui.popup.border`. Row one is `> ` and the query (scrolled to keep
    its cursor in view, where the terminal cursor goes) with
    `matched/total` right-aligned (`+` after a cut listing), then a rule,
    then the rows a page at a time (Helix's paging). The current row is
    in `ui.selection`; the bytes the matcher highlighted in the new
    `ui.picker.match` (default bold); an item's detail follows its label,
    dimmed. Without room the inset goes first (under 7 × 7), then the
    border (under 5 × 3): a 20 × 4 terminal still shows the query.
  - **Preview:** when the box is at least 72 wide and `C-t` has not hidden
    it, the right half (a `┬`/`│`/`┴` separator) shows an open
    document's text, plain, tabs expanded, with the target line centered
    but never scrolled above line one: a buffer at the cursor of the
    focused (else any) view showing it, a jump at its selection, a place
    at its start. Files not open preview nothing until Task 4 reads them.
  - **Paging** moves by the rows drawn: the screen's height less seven
    (status line, inset ×2, border ×2, query, rule); DECISIONS 104 said
    four.
  - **Worker:** one thread, a latest-wins job slot and result slot, at
    most one `Msg::Picker` wake queued (cleared by `take`), as the
    runner's. The main loop takes the result when the wake arrives (a
    result is one small set of rows, so it is not deferred like run
    output), and the requests it makes (an accept waiting for it) are
    handled in the same step. `--replay` ranks matches synchronously,
    at most four rounds per event.
- **What would reopen it:** a measured frame cost from taking results at
  once during a 100,000-file walk (then take in the frame's request step).

## 107 — Stage 11c-2 Task 4: the file pickers and file previews

- **Date:** 2026-11-27 (Stage 11c-2 Task 4; within DECISIONS 103)
- **Decision:**
  - **Keys:** `space f` (`picker-files`, from the workspace root) and
    `space F` (`picker-files-here`, from Flash's working directory) in
    normal and select mode. The root is found on the picker worker
    (`WalkJob.here`), since the core reads no files: the nearest of the
    working directory and its ancestors holding `.git .pijul .jj .hg
    .svn`, else the working directory.
  - **Walk:** `ignore` 0.4.34 with Helix 25.07.1's defaults (decision 5);
    Helix's extra ignore files (its config directory's `ignore`,
    `.helix/ignore`) have no Flash counterpart and are not read (class P
    with the `%column` filters). Labels are the path relative to the
    root, lossy; the target is the real path.
  - **Worker:** a new walk, then a waiting match, then a waiting
    preview, then the walk's next batch of at most 1,024 files, while
    fewer than 65,536 items wait untaken. A walk lists at most
    `PICKER_ITEMS_MAX + 1` files, so the picker sees the cut and its
    count says `listing stopped`. Closing the picker (or opening another,
    or a new walk) sets the walk's stop flag; batches of an old walk or
    picker are dropped by the editor.
  - **Takes:** picker results are now taken on the runner's schedule
    (`RunSchedule`, a second instance): a wake is taken in its frame
    unless that frame handled keys or already took, else at the next
    frame's start, and while items are left a take is due every frame.
    A take hands at most 8,192 items (whole batches), the match result
    and one preview; the wake flag clears only once nothing is left.
    This replaces DECISIONS 106's "taken when the wake arrives".
  - **Previews:** asked for by the editor for the current row's file
    (a path, or a place in a file not open) when the screen is at least
    72 wide and the preview is on; once per file until it arrives; 16
    kept per picker, the oldest dropped. Read on the worker: over 10 MiB
    `<File too large to preview>`, a NUL in the first KiB or not UTF-8
    `<Binary file>`, unreadable `<File not found>`, a directory
    `<Directory>`, centered in the preview. A file preview is the file on
    disk, not an open document's unsaved text.
- **What would reopen it:** a Flash ignore file of its own (then the walk
  adds it as Helix adds `.helix/ignore`).

## 108 — Stage 11c-2 owner review of Tasks 3–4: cursor, accepts, previews

- **Date:** 2026-11-27 (owner review, five findings reproduced in the
  binary; within DECISIONS 103)
- **Decision:**
  - **Cursor (finding 1):** a result for a new query puts the cursor on
    its first (best) row, as Helix resets it on every query change; only
    more results for the same query (more items listed) keep the cursor
    on its item. This narrows DECISIONS 104's "Rows" rule.
  - **Accept during a walk (finding 2):** an accept waiting for its match
    runs on the first current-query result that has a row. With no row
    it keeps waiting until the rows are final: the walk has said it is
    done (its last batch carries `done`; `Editor::picker_listed`) and the
    shown result covers every item. Then it does nothing. Task 5's and
    6's sources end the same way. The same holds for an accept pressed
    while 0/0 is already shown for the current query (owner's second
    review): it waits unless the rows are final. Closing the picker
    stops its walk for good, so a picker reopened with `space '` is not
    listing, and an accept there settles against the items it kept.
  - **Preview cost (finding 3):** a preview line is read grapheme by
    grapheme from its start and stops once the preview's columns are
    filled; no line is copied or expanded whole.
  - **Preview width (finding 5):** the box (`PickerFrame`, now in the
    core) is computed once for both the renderer and the editor: the
    editor asks for previews only when the drawn box is at least 72
    wide (74 columns with the inset), and a page is the box's list rows.
  - **Deleted file with an open buffer (finding 4): unchanged.** Picking
    a file whose document is open shows that document, even if the file
    is gone from disk: Helix's `Editor::open` uses the open document by
    path without reading the disk (`view-editor.rs.txt` 1794–1796), and
    the buffer may hold the only copy of the text (it can be saved
    again). Accept rule 6's "deleted file" is a file not open.
- **What would reopen it:** the owner choosing to refuse open buffers
  whose file is gone (then the check goes before the open-document
  lookup in `opened_at`).

## 109 — Stage 11c-2 Task 5: symbols, workspace symbols and references

- **Date:** 2026-11-27 (Stage 11c-2 Task 5; within DECISIONS 103)
- **Decision:**
  - **Keys:** `space s` (`picker-symbols`), `space S`
    (`picker-workspace-symbols`) and `g r` (`goto-references`) in normal
    and select mode; asked of the focused document's server. Without one
    the status line says why (`no language server for this document`,
    or the server's state) and nothing opens. Refused in a macro.
  - **Calls:** `CallKind` gains `References` (`includeDeclaration: true`,
    Helix's default), `DocumentSymbols` and `WorkspaceSymbols { query }`
    (so it is no longer `Copy`). Replies: `ReplyBody::Locations` and
    `ReplyBody::Symbols`. A `Location` now carries its range's end
    (`LocationEnd`); a definition still uses its start only.
  - **Conversion:** places in the call's own document are converted
    against its text and lone-CR state at the call's revision (the
    server answers in order) and tagged with that revision, so the
    editor maps them forward after edits; places in other open
    documents against their text now, as definitions are.
  - **Symbols:** a nested `DocumentSymbol` tree is flattened depth first
    without recursion, each child with its parent's name as container
    (Helix leaves it empty; the plan asked for it) and its name's range
    (`selectionRange`, as Helix); flat `SymbolInformation` keeps its
    `containerName`; a workspace symbol with only a URI is skipped.
    Rows: the name (matched), then kind (Helix's names), container and,
    for `space S`, the file.
  - **References:** none says `no references found`; one is gone to at
    once (Helix's `goto_impl`); more open a picker of `path:line` with
    the line's text when the document is open.
  - **Accept:** a place selects its range with the cursor at its start
    (Helix flips the range) and records a jump. A place in a file not
    open (new target `PickTarget::Lsp`) loads the file through the
    definition path, which converts the LSP column against the loaded
    text, and puts the cursor at the start; the jump is recorded once
    the file opens.
  - **Workspace symbols are dynamic:** the picker opens at once and asks
    for the empty query; a query change asks again 275 ms after the last
    change (`Editor::deadline`), and each answer replaces the items. The
    query is the server's: rows are not filtered locally (Helix's name
    column `without_filtering`). While an answer is due the shown rows
    belong to an older query, so an accept waits for the answer (unlike
    Helix, which accepts the old row; it follows DECISIONS 108's rule
    that `ret` never opens a row of an older query). A failed or timed
    out ask ends the wait.
- **What would reopen it:** several servers per document (Helix asks
  each and merges); Helix's `%column` filters.

## 110 — Stage 11c-2 owner review of Task 5: stale answers and mapped places

- **Date:** 2026-11-27 (owner review of `514236d`, four findings; within
  DECISIONS 103 and 109)
- **Decision:**
  - **Which query the items answer (findings 1, 2):** a workspace symbol
    picker records the query generation it asked for with each source
    and the one its items answer. A query edit starts a new source at
    once, so an answer still due for an older query is dropped when it
    lands. Its rows are stale whenever they answer another query: an
    accept waits while an ask for the current query is due, and once
    that ask fails or times out the waiting accept is spent and a new
    `ret` does nothing; rows answering an older query are never opened.
  - **Answers after an edit (finding 3):** a symbol or reference answer
    is used even if the document changed since the call (same server
    session and attachment): its places carry the call's revision and
    are mapped forward when used. Definition, hover and completion still
    need the call's revision.
  - **Mapping (finding 4):** a place in an open document is mapped from
    its revision through the document's history (its start after an
    insertion there, its end before one), so a picker reopened with
    `space '` after edits still selects the name. Only when the history
    no longer reaches that revision is its line and character read
    against the text now.
  - **Rankings of replaced items (owner's follow-up):** a ranking job
    and its result carry the picker's item-set generation, which changes
    when the items are replaced (a dynamic picker's new answer) and not
    when items are appended. A result for another item set is dropped
    even if it is for the current query, so a ranking of the old list
    that lands after the replacement cannot show `2/0` and block the
    correct empty ranking. Appended items keep incremental ranking as
    before. Task 6's global search, if it replaces its results, gets the
    same guard. The running ranking is unmarked only by its own result (same
    query and item-set generations), so a dropped old ranking cannot let
    appended items start a second ranking beside it.

## 111 — Stage 11c-2 Task 6: global search

- **Date:** 2026-11-27 (Stage 11c-2 Task 6; within DECISIONS 103)
- **Decision:**
  - **Key:** `space /` (`picker-global-search`) in normal and select
    mode. The picker opens empty; nothing is searched for the empty
    query (Helix).
  - **Query:** a regex (Flash's search engine) with smart case: a
    pattern with no uppercase letter of its own matches any case; the
    letters of escapes (`\W`, `\p{Lu}`, `\x{..}`) do not count
    (`search::smart_case`, as grep's `case_smart`). `/` is unchanged.
    It is searched 275 ms after it last changed; the query edit itself
    stops the old search and drops its late batches (a new source), and
    the search starts with the item list emptied (a new item set, so no
    ranking of the old results lands). A pattern that does not compile
    says `bad pattern: …` and ends the listing.
  - **Files:** the file walk's rules (DECISIONS 107) from Flash's
    working directory, as Helix searches its current directory (not the
    workspace root). A file is read as a document is loaded (UTF-8, else
    skipped); one holding a NUL anywhere is binary and skipped (Helix
    stops at the NUL and keeps the lines before it). Open documents are
    searched from memory, so unsaved edits are found and the file on
    disk is not read for them.
  - **Results:** one per matching line, `path:line` (the path relative
    to the root), the line's text (trimmed, at most 256 bytes) shown
    after it (Helix hides the contents column), in walk order, at most
    100,000 (then `listing stopped`). The query is the search's, not the
    matcher's: rows are not filtered locally. The worker searches
    between matches and previews like the walk, at most 1,024 results a
    batch, checking its stop flag between files and every 1,024 lines.
  - **Accept:** the whole line with its break is selected (Helix): in an
    open document, mapped from the revision searched; in a file not
    open, once it is loaded (`PickerOpen.whole_line`).
  - **Not built (class P):** the search history register `/`.
- **What would reopen it:** searching non-UTF-8 files lossily (grep's
  behaviour), or keeping the lines before a NUL as Helix does.

## 112 — Stage 11c-2 owner review of Task 6: line anchors, empty matches, cancel, links

- **Date:** 2026-11-27 (owner review of `ec0c3ef`, three findings;
  within DECISIONS 111)
- **Decision:**
  - **Line semantics (finding 1):** a global search pattern is compiled
    with `^` and `$` at line starts and ends, LF or CRLF
    (`search::line_pattern`: `(?mR)` before the smart-case pattern), as
    Helix's grep sees one line at a time; and a match may be empty, so
    `^$` lists blank lines. The empty line after a final line break is
    not a line of the file, and an empty file has none. The buffer's own
    search (`/`, `n`, `*`) is unchanged: it still skips empty matches and
    anchors `^`/`$` at the text's ends.
  - **Cancel (finding 2):** `matching_lines` searches in windows of
    1,024 lines, each read up to 4 KiB further so a match crossing into
    the next window is found (a longer one starting in a window's last
    line can be missed), and asks its stop flag between windows, so an
    obsolete scan of a large file without matches ends within one
    window.
  - **Links (finding 3):** an open document is searched from memory
    whether the walk reaches its file by its own path or through a link:
    the worker compares the file's device and inode (one `stat` per
    walked file without a path match, only while documents are open).
  - **Long lines (follow-up):** a window also ends after 256 KiB, mid
    line if need be, so a minified file's single line is searched in
    pieces with the stop flag asked between them. On a line longer than
    that, a match starting more than 4 KiB before the window it ends in
    can be missed.
  - **Saved places (follow-up):** a place in an open document (a search
    result's whole line, a diagnostic) is mapped with its start after
    and its end before text inserted there, so a reopened line result
    does not take text typed at the start of the next line.
- **What would reopen it:** multi-line matches longer than the overrun
  (then a pattern that can match a line break is searched whole).

## 113 — Stage 11c-2 gate: picker counts in the log, the measured run

- **Date:** 2026-11-27 (Stage 11c-2 Task 7; within DECISIONS 103)
- **Decision:**
  - **The log:** the app's latency log gains a `"source":"picker"` line:
    frames that took from the picker worker, items taken, takes that
    left items behind, and the most picker wakes ever queued at once
    (counted as the runner's, where the real main loop sends and
    receives them). The one-wake bound holds while it is 1.
  - **The gate's pty tests** run on a generated 100,000-file tree with
    the query typed while the walk streams: the screen shows the typed
    query and the target first; the log's total key p99 (`p99_ns`) is
    under 2 ms in a release build (10 ms in a debug one, where `cargo
    test` runs); and at most one picker wake was queued over 100,002
    items.
  - **The measured run** (`bench/pty_burst.py … picker`): a picker open
    over the walk while `yes | head -c 50M` streams; a key counts as
    answered only when the rendered screen (the pty output parsed into
    cells) shows its change, unanswered writes counted apart. Each of
    ten rounds opens `space f` anew, so every key overlaps a walk (the
    target sorts first); the stream is a steady flood (`picker`) or `yes
    | head -c 50M` (`picker-yes`), teed to a file so its total bytes during
    the measured window are known, not its activity per key. Results (final review, replacing a first run
    whose keys mostly did not overlap the stream or a walk): log key p99
    730–1 428 µs; write-to-screen p99 0.7–2.3 ms; every answer drawn
    while the walk listed; no write unanswered.
  - **Key table generator:** `keytable.py` takes a claiming test's name
    from a `fn` at a line's start, so `fn` inside a test's document text
    no longer names the test.
- **What would reopen it:** a measured frame cost from taking walk items
  (no take left items behind in these runs).

## 114 — Stage 11c-2 approved; global search's whole-file load is a follow-up

- **Date:** 2026-11-27 (owner, at `57245fe`)
- **Decision:** Stage 11c-2 is approved. The owner checked the committed
  report and diff (not re-running the benchmark or the workspace tests):
  in the corrected benchmark every measured key overlapped an active
  file walk, and the app's key p99 stayed under 2 ms in all six runs.
- **Scope of the measurement:** the benchmark bounds the file picker's
  latency under compile load. It does not bound latency while global
  search reads a very large file.
- **Follow-up, not a gate:** global search loads each file whole before
  searching it, and that load is not stoppable, so a very large file
  holds the shared picker worker (and the rankings and previews behind
  it) until its load ends. Options when it is taken up: a size cap, or
  reading and searching in pieces with the stop flag asked between them.

## 115 — Audit follow-ups: picker previews and global search file reads

- **Date:** 2026-11-27 (owner's pasted audit, branch `audit-2026-11-27`)
- **Decision:**
  - **Previews of special files:** a preview of a FIFO, device or socket
    is `<Not a regular file>`, checked by path before the open and on the
    opened file after it, as `file::load` does. Before, a FIFO reached
    the open and held the shared picker worker until a writer appeared.
    The walk lists regular files only, so the case arises from other
    pickers' paths (LSP locations, buffers, the jumplist) or from a file
    replaced after it was listed.
  - **Global search reads (DECISIONS 114's follow-up):** a file not open
    is read with `file::read_text`, which asks a check about each 64 KiB
    read: the stop flag ends a large file's read, and a NUL ends it as
    binary without reading the rest. It does not hash the bytes (search
    does not save). Results are unchanged; a file is still searched
    whole once read, so a single huge file costs its read, not its
    search, before a stop is seen.
  - **One stat per file only while documents are open:** a walked file
    is matched to an open document by its (device, inode) only if some
    open document has one; before, each walked file was stat'ed.
  - **Result text:** a result's line is copied up to its 256-byte cap
    after leading whitespace, not whole; trailing whitespace is trimmed
    also before a cut at the cap.
- **What would reopen it:** a measured cost from searching a huge file
  whole after its read (then search it in pieces as it is read).

## 116 — The picker's, status line's and frame's look

- **Date:** 2026-11-27 (owner's pasted audit, its UI suggestions)
- **Decision:**
  - **Picker:** its name in the top border (`PickerKind::title`), the
    previewed item's path (relative to the working directory) on the rule
    over the preview, `▸` before the current row (2 cells before every
    label), the `>` and the marker in `ui.picker.match`, the count
    dimmed, a scroll thumb (`┃`) on the list's right edge when the rows
    take more than a page (first page at the top, last at the bottom),
    and `Picker::empty_note` centered when there are no rows: `Searching…`
    while listing, `No matches` / `No items` once a match came back
    empty, nothing before the first answer or while a dynamic picker's
    query is unasked (no flicker on open, no stale note after a bad
    pattern). The target line is highlighted for every item naming a
    line: jumps, places (global search, compile errors) and language
    server locations, not only jumps.
  - **Status line:** a mode badge (` NORMAL ` in `ui.statusline.<mode>`,
    defaults blue / green / magenta on black, bold; a mode without one
    is the status line's style in bold; any `ui.statusline.<name>` is a
    valid scope), then what is typed so far, the document's name and the
    message on the left; right-aligned the error and warning counts
    (`E2 W1` in the diagnostics' colors, `Editor::diagnostic_counts`),
    cursors, `line:col` and the latency, two cells apart from the left.
    A left text that does not fit names the document by its file name
    when a message is shown. Paths under the working directory are shown
    relative (Helix), here and on split rules.
  - **Frame:** a horizontal split is a `─` rule naming the pane above,
    that name bold in the text's colors while the pane has focus. Default
    theme: split rules, popup borders and line numbers gray (bright
    black); `ui.picker.match` green bold. Selections, cursors and popup
    selections stay reversed so they show on any palette.
- **Not done (yet):** syntax colors in previews, undercurl and underline
  colors for diagnostics (the emitter writes plain underline only; an
  opt-in style is needed so terminals without `4:3` are not misread), a
  cursor-line tint (needs a background the 16-color defaults cannot
  promise), two-column completion items (the popup's lines are plain
  strings), a per-pane header.
- **What would reopen it:** the owner's taste; a terminal that misdraws
  `▸`, `┃` or the badges.

## 117 — Syntax jobs are built once a frame

- **Date:** 2026-11-27 (owner's pasted audit; STATUS "UI loop" left it
  as the owner's call, and the owner asked for it)
- **Decision:** the main loop takes requests after each message it drains
  with `Editor::take_requests_except_syntax` (saves, suspends, clipboard,
  language server syncs and calls, picker jobs: in order, as before), and
  once a frame, after the drain and before drawing, with `take_requests`,
  which also builds the syntax jobs. A typing burst of 32 keys in one
  read builds one job per changed document instead of 32; its edits are
  the same, merged.
- **Measured** (`bench/pty_burst.py … burst`, 25 000-line Rust file,
  release build, three runs before and after): request handling per frame
  p50 5–35 → 7.5 µs, p99 128–230 → 17–40 µs; `take_requests` p99 70–123
  → 8–17 µs. Whole-key latency moved within its noise (layout dominates).
- **Cost:** a syntax job starts up to one drain (≤ 8 ms budget) later
  within a frame; highlights still arrive after the frame as before.
- **What would reopen it:** a command that needs a syntax job queued
  between two messages of one frame.

## 118 — Completion replies are matched before they are decoded

- **Date:** 2026-11-27 (owner's pasted audit)
- **Decision:** a completion reply's raw items are matched against the
  word before the cursor on their filter text (`filterText`, else the
  label; `flash_core::lsp::match_rank`, the groups `matching` uses), then
  only those are sorted (by group, then `sortText` else the label, each
  key looked up once) and decoded in that order until 500 decode. The
  result is the same items in the same order (a test compares it with
  the old path over 5 000 items, some that fail to decode); decoding
  (position conversion, `additionalTextEdits`) is no longer done for
  items dropped by the match or the cap.
- **Measured** (release, 30 000-item reply, best of 15): 36–39 ms → 2.3–
  5.8 ms (empty word 5.8, `val` 5.4, a word that matches few 2.3–2.7).
  This runs on the language server's reader thread, so it shortens the
  time to the popup, not a key's frame.
- **Also measured and not kept:** ranking a picker's matches with a
  selection instead of a sort when pruning (200 000 paths, limit 2 000):
  +5 % / −3 %, inside what frizbee's matching costs.

## 119 — Opens never wait on a FIFO swapped in after the check

- **Date:** 2026-11-27 (owner, before merging `audit-2026-11-27`: "check
  that read_preview handles a TOCTOU swap to a FIFO")
- **Finding:** it did not. DECISIONS 115's preview, `file::read_text`
  and `file::load` all checked the path, then opened it blocking: a FIFO
  put there in between held the open until a writer came (the picker
  worker for a preview or a global search, the I/O thread for a load).
- **Decision:** one helper, `file::open_regular` (`load` and `read_text`
  through it, the preview too): the path checked; opened on Unix with
  `O_NONBLOCK | O_NOCTTY | O_CLOEXEC` (rustix, safe API; flash-core gains
  rustix as a Unix-only dependency, already in the workspace); then
  `fstat` on the opened file, refusing anything not regular. `O_NONBLOCK`
  does not change reads of a regular file. A test swaps the file for a
  FIFO between the check and the open: refused at once (with a blocking
  open, the same test waits out its 5 s bound).
- **Left:** a device swapped in is still opened (non-blocking, then
  refused); an open with side effects (a tape device) is not prevented.

## 120 — Auto-pairs (opt-in), and three cursor and preview fixes

- **Date:** 2026-11-28. Found uncommitted on `stage-12` (written
  2026-11-28 16:44–17:49, not by a recorded session); the owner chose to
  finish and commit it. Finishing meant updating two option-registry
  tests for the new built-in (16, not 15); the rest is as found.
- **Auto-pairs:** a new built-in `auto-pairs` (Bool, default false,
  `OptionId::AUTO_PAIRS` = 15). In Insert mode a typed `( [ { ' " `` ` ``
  inserts the pair with the head between; a typed closer (or quote)
  right before the same byte moves over it; Backspace between an empty
  ASCII pair deletes both. Quotes are not paired after a letter, digit or
  `_` (`don't`) or after an odd run of `\`, and an escaped quote is not
  skipped. Each head decides on its own. Pastes and other modes are
  untouched. `Editor::edit` now reports a selection-only commit (the
  skip-over) as a selection change.
- **Completion cursor shape:** `cursor-shape-completion` applies only
  while the completion list is open and no picker is; before, it
  depended on the input mode alone.
- **Thin caret:** when the focused view's cursor is a bar or an
  underline (Insert, or a configured Normal shape) and no prompt or
  picker has focus, the primary head's cell is not painted as selection,
  so no solid block shows under the terminal caret; the rest of the
  selection is still drawn.
- **Preview tab stops:** an open buffer's preview uses the `tab-width`
  of the view that shows it (focused first), and a file preview the
  global `tab-width`, not the built-in default of 4.
- **Left (owner to decide; the first two settled by DECISIONS 121):**
  - Pairing and skipping collapse each range to a point at the new
    head, where a plain typed character keeps the range's shape: with
    `abc` selected, `i (` loses the selection; `i x` keeps it. Keeping
    shapes needs the next item first, or Backspace after `i (` would
    delete the `)` instead of the pair.
  - Pre-existing, not from this change: Insert-mode Backspace and
    Delete remove a non-empty range's text (the Stage 3 constructors'
    rule) instead of the grapheme before or after the head. Since `i`
    and `a` keep the Normal-mode range, `i x backspace` on `abc` gives
    `xbc` and `w a x backspace` deletes the word and the `x`. Helix
    deletes before the cursor in both cases.
  - Brackets pair even before a word (`(` before `abc` gives `()abc`).

## 121 — Insert mode's Backspace and Delete act at the head

- **Date:** 2026-11-28 (owner: "go ahead" with DECISIONS 120's first two
  open items; then chose Helix's rule over keeping Shift-arrow
  selections deletable).
- **Finding:** `delete-backward` and `delete-forward` (bound only in
  Insert mode) used the Stage 3 constructors, which delete a non-empty
  range's text. `i` and `a` keep the Normal-mode range, so `i x
  backspace` on `abc` gave `xbc`, and `w a x backspace` deleted the word
  with the `x`.
- **Decision:** both commands delete the grapheme before (after) every
  head, whatever the range covers, as Helix's `delete_char_backward` and
  `delete_char_forward` do; with `auto-pairs`, Backspace also deletes the
  closer of an empty pair. Each range is then mapped through the
  deletions (`Selection::map`), so it keeps the rest of its text:
  `i x backspace` restores the range over `a`. New `pub(crate)`
  constructors `Transaction::delete_before_heads` and
  `delete_after_heads`; the public `backspace` and `delete_forward` are
  unchanged.
- **Auto-pairs keep shapes:** pairing, skipping and a plain typed
  delimiter now shape each range as `Transaction::insert` does, with the
  head after the typed byte, so a pair's closer sits inside a backward
  range. Typing `( f o o )` with auto-pairs gives the same text and
  selection as without it, in Insert and after Escape, and `( backspace`
  gives back the text and selection from before the `(`.
- **Changed test:** `editor::tests::shift_extends` (Stage 4) expected
  Shift-Right twice then Backspace on `abc` to delete `ab`; it now
  deletes `b` and leaves `a` selected. Insert mode's Shift-arrows (parity
  `F`) still extend; only what Backspace does with the result changed.
- **Alternatives:** delete a range only when Shift-arrows made it in this
  Insert session (needs the selection's origin tracked); collapse ranges
  on entering Insert (drops Helix's range-keeping `i`/`a`).
- **Evidence:** `editor::edit_tests::insert_backspace_and_delete_act_at_the_head_not_on_the_selection`,
  `auto_pairs_keep_selections_as_plain_typing_does`,
  `auto_pairs_erasing_a_pair_restores_the_selection` (each failed before
  the change).
- **Left:** brackets still pair before a word (DECISIONS 120).

## 122 — Owners are allocated, never reused (Stage 12a, P1)

- **Date:** 2026-11-28 (owner approved the Stage 12a–12b plan,
  `docs/superpowers/plans/2026-11-27-stage-12ab-plugin-core-and-luau-measurement.md`:
  "start with next stage"; P1–P10 become DECISIONS 122–131).
- **Decision:** `Editor::new_owner(name)` hands out `Owner(3..)`, `u32`,
  in order; exhaustion is `OwnerError::Exhausted`, not a wrap.
  `Editor::remove_owner` retires an allocated owner before tearing its
  registrations down, so a body of its own still running (its command,
  its hook) registers nothing again: `register_command`,
  `register_mode`, `register_option`, `register_namespace` refuse with
  their error type's new `Retired(owner)`, `subscribe` and
  `register_language` (now `Result`s) with `OwnerError::Retired`.
  `owner_name` gives the allocated name, `None` once retired.
- **Built in:** `BUILTIN` is never removed; `DEFAULTS` and `CONFIG` are
  emptied by `remove_owner` but not retired (a config reload reuses
  them). An owner number made inside the crate without `new_owner`
  (older tests use `Owner(10)`) is not tracked, so it is never refused;
  outside the crate an `Owner` can only come from the constants or
  `new_owner`.
- **Cost:** one `Option<Box<str>>` per owner ever allocated (16 bytes; a
  thousand reloads, 16 KB), O(1) to check. Registrations go; only that
  record stays.
- **Evidence:** `editor::owner_tests` (`a_retired_owner_cannot_register`,
  `removing_its_own_owner_inside_its_command_finishes_cleanly`,
  `owners_are_allocated_named_and_never_reused`).

## 123 — Registries reuse slots behind generations (Stage 12a, P2)

- **Date:** 2026-11-28 (plan P2, approved with 122).
- **Decision:** one crate-private `Slots<T>` (`editor/slots.rs`: slots of
  `{generation, Option<T>}`, a last-in-first-out free list, a live count)
  backs commands, hooks, modes, options, marker namespaces and languages.
  `CommandId`, `HookId`, `ModeId`, `OptionId`, `Namespace` and
  `LanguageId` wrap a `SlotKey {index, generation}`. Removing bumps the
  slot's generation, so an old ID resolves to nothing, never to the new
  occupant; a slot at `u32::MAX` is retired, not reused. Built-ins are
  registered first and never removed: they keep their constant indices
  at generation 0 (`ModeId::at`, `OptionId::at`). `Namespace::get` gives
  the slot index.
- **Order:** iteration is by slot. Callers checked (plan T1 step 1):
  - Hook delivery keeps subscription order through a list of live IDs.
    A batch goes to the subscribers live when it starts (a copy of that
    list in a reused buffer, so delivery allocates nothing after
    warm-up): one unsubscribed mid-batch gets nothing more, one
    subscribed mid-batch waits for the next batch. Delivery scans live
    subscribers only.
  - Language detection ("the first match") keeps registration order
    through a list of live language IDs, so its precedence is unchanged.
  - The command palette's unfiltered order and `Commands::iter`,
    `Modes::iter`, `Options::iter` follow slot order: built-ins first in
    registration order, then plugin entries by slot (a reload can move
    them). Nothing depends on more.
- **The keymap** keeps each mode's compiled trie with the mode's
  generation: a lookup with a stale `ModeId` finds nothing, and a layer
  set for a removed mode never replaces a newer occupant's trie
  (generations only grow).
- **Bound:** a registry's capacity is at most the most entries live at
  once (plus retired slots); a thousand load/remove cycles of a plugin
  with 3 commands, 2 hooks, a mode, 2 options, a namespace and a language
  add exactly one cycle's slots. Unsubscribing and removing an owner's
  hooks are O(live).
- **Evidence:** `editor::slots::tests`, `editor::owner_tests`
  (`reloading_a_plugin_a_thousand_times_keeps_capacity_bounded`,
  `a_stale_id_never_reaches_a_reused_slot`,
  `hooks_deliver_in_subscription_order_across_slot_reuse`,
  `a_hook_changing_subscriptions_mid_batch_is_delivered_once`,
  `delivery_cost_does_not_grow_with_removed_hooks`).

## 124 — Option kinds own their data (Stage 12a, P3; built in T2)

- **Date:** 2026-11-28 (approved plan P3).
- **Decision:** `OptionKind::Choice(Arc<[Box<str>]>)`, a new
  `OptionKind::Str { max_len }` and `OptionValue::Str(Arc<str>)`; both
  enums `Clone`, not `Copy`. Hot-path reads stay field reads of the
  resolved `ViewOptions`. `Scope::Language` (§2.11) stays out of Stage 12.

## 125 — Proposals are checked against one revision (Stage 12a, P4; T3)

- **Date:** 2026-11-28 (approved plan P4).
- **Decision:** `Editor::propose(view, expected, txn)` commits only if the
  document is still at `expected`; else `ProposeError::Stale { expected,
  current }` and nothing changes. No mapping of a stale proposal through
  the revision log: a plugin re-reads and retries.

## 126 — Per-view plugin state is owned by the core (Stage 12a, P5; T4)

- **Date:** 2026-11-28 (approved plan P5).
- **Decision:** `(view, owner, key) → Arc<dyn Any>`, at most 256 keys per
  view and owner, dropped when the view closes or the owner is removed.
  `Arc`, not `Box`, because `Editor` is `Clone`; values are replaced, not
  mutated in place.

## 127 — Pending work is owned by whoever was acting (Stage 12a, P6; T4)

- **Date:** 2026-11-28 (approved plan P6).
- **Decision:** `Editor::acting_as(owner, f)` sets the acting owner for
  `f` (nested calls restore it). Runs, language-server calls, the picker
  and deadlines started while a plugin acts are recorded under it;
  `remove_owner` stops its runs (`StopRun`), forgets its calls (late
  replies dropped), closes its picker and clears its deadlines. Queued
  saves and opens finish (dropping a save loses data). `Request` and the
  frontends do not change.

## 128 — Custom motions and objects are bulk selection commands (P7)

- **Date:** 2026-11-28 (approved plan P7).
- **Decision:** a Luau motion or text object in Stage 12 is a command
  that reads every range at once and sets the selection at once
  (`Editor::selection`, `Editor::set_selection`); no per-range or
  per-character host call. A registry of operator targets is Stage 13's
  question, decided by the gate (DECISIONS 131).

## 129 — The Rust↔Luau boundary (Stage 12b, P8; T5)

- **Date:** 2026-11-28 (approved plan P8).
- **Decision:** `flash-core` never links `mlua`. The VM lives in
  `flash-plugin::Host` on the main thread. An entry into a script lends
  the `&mut Editor` it was called with through `Lua::scope` and
  `create_any_userdata_ref_mut`; leaf primitives are methods, a
  primitive that can re-enter the VM is an `add_function` working inside
  `borrow_mut_scoped`. Nesting bounded at 64. `#![forbid(unsafe_code)]`
  in `flash-plugin`; no `Rc<RefCell>` in our code. Rejected: plugin
  commands as deferred `Request`s, the VM inside `Editor`, mlua's `send`.

## 130 — The VM's build (Stage 12b, P9; T5)

- **Date:** 2026-11-28 (approved plan P9).
- **Decision:** `mlua =0.12.1`, feature `luau` only (no `luau-jit`,
  `send`, `async`, `serialize`, `macros`). Building needs a C++17
  compiler; README says so. The Rust floor stays 1.89.

## 131 — The Stage 13 gate (Stage 12b, P10; T7)

- **Date:** 2026-11-28 (approved plan P10).
- **Decision:** operator-pending composition and `.` repeat may live in
  Luau only if every check G1–G5 of plan Task 7 passes, and then only
  with the owner's written amendment of §2.10's hot-path rule, recorded
  as its own DECISIONS entry. If any check fails, they are native
  `flash-core` primitives in Stage 13 and §2.10 stands.

## 132 — Stage 12a gate review

- **Date:** 2026-11-28 (the gate's review, in this session: the owner
  asked on 2026-11-27 for branch reviews without a paid agent).
- **Fixed, each with a test that failed first:**
  - Reopening the last picker (`picker-last`) did not record who acted,
    so a picker a plugin opened, closed and the user reopened closed with
    the plugin (`a_picker_the_user_reopens_is_the_users`).
  - `close_document` removed its views without their plugin state, so
    the values stayed alive (`closing_a_document_drops_its_views_state`).
  - `apply_config` (public) took a removed owner and set its key layers;
    it now refuses with one error and changes nothing
    (`a_removed_owner_cannot_apply_a_config`).
- **Rulings:** the deadlines a plugin owns are the automatic completion
  and the yank flash (and its picker's requery); a key prefix being typed
  is the user's. Hooks delivered while a plugin acts run with it acting;
  12b's `Host` sets the acting owner per entry into a script.
- **Left (minor):** a definition reply already used by a removed plugin's
  call still moves the cursor when its file finishes loading; owner
  records keep 16 bytes per owner ever allocated; `Hooks::scanned` is an
  always-on counter that only a test reads.

## 133 — Stage 12a approved

- **Date:** 2026-11-28. The owner answered the 12a gate report
  (`docs/stages/stage-12a.md`) with "continue": 12a is approved at
  `1862fe7`, with the report's rulings and deferred minors as listed
  there. The approval rests on that report; the owner did not re-run the
  tests or benchmarks. 12b (plan Tasks 5–7) starts.

## 134 — How 12b built the boundary and measured it

- **Date:** 2026-11-28/29 (plan Tasks 5–7; the ledger's rulings).
- **Measurement API:** the editor handle's methods, the chunk getting the
  handle as `...`. Registration goes through the handle (`ed:command`,
  `ed:on`, `ed:mode`, `ed:bind`), not a global `flash` table, because it
  needs the lent `&mut Editor`. Views cross as userdata (Luau numbers are
  doubles; a slotmap key is 64 bits). 12c designs the real API.
- **Core additions:** `Editor::registry_slots` (slot counts, so a host
  can check reloads); `Editor::bind_keys` (a plugin's key layer by
  command name, refused for a removed owner).
- **Entries report what they changed:** the focused view's text and
  selection (by revision and selection version), and the effects of
  editor calls made inside them (mode changes, messages, nested
  commands). Reporting "everything" made the frontend redo work on every
  key. Reporting too little left mode changes undrawn.
- **The sandbox:** the safe libraries only, with `print`, `load`,
  `loadstring`, `dofile`, `require`, `getfenv`, `setfenv`, `math.random`
  and `math.randomseed` removed (trace replay needs no randomness), the
  library read-only, and a global table per plugin.
- **Experimental app switches:** `--plugin <file>` (repeatable) and
  `FLASH_PLUGIN_GC=frame`. The latency log's stages report a p99.9, and
  `pty_burst.py` gains `--plugin`, `--env`, `--keys`, `--seq` and the
  `spaced-normal` mode. 12c replaces `--plugin` with the init script.
- **Evidence:** `docs/stages/stage-12b.md`; tests in `crates/flash-plugin`.

## 135 — The Stage 13 gate: measured, recommends native operators

- **Date:** 2026-11-29 (plan Task 7, P10 / DECISIONS 131). The owner
  decides; this entry records what was measured and what the plan's rule
  gives.
- **Result:** G1 fails: an operator key's `command` p99 is 37–45 µs over
  native `w d`, where the bound is 20 µs. G2 fails: max up to 548 µs, and
  p99.9 134–185 µs against a 25 µs bound that native `w d` itself
  (67–95 µs) does not meet. G3, G4 and G5 pass.
- **The rule's outcome:** Stage 13's operator-pending composition and `.`
  repeat are native `flash-core` primitives (a target registry and a
  repeat record), and §2.10's hot-path rule stands, unamended.
- **Note for the owner:** G2's p99.9 bound sits below the native
  baseline. If Luau operators are revisited, the bound needs restating
  relative to native, as G1's is.

## 136 — Stage 12b approved; Stage 13's operators are native (P10)

- **Date:** 2026-11-29. The owner answered the 12b gate report
  (`docs/stages/stage-12b.md`) with "continue": 12b is approved at
  `95b4071`, with the report's rulings and deferred minors as listed
  there, and the P10 recommendation (DECISIONS 135) is accepted.
- **Consequence:** Stage 13's operator-pending composition and `.` repeat
  are native `flash-core` primitives (a target registry and a repeat
  record), and §2.10's hot-path rule stands unamended. Luau stays off the
  per-key path for ordinary editing; 12c's API is designed for commands,
  bulk motions and text objects, and light hooks, as the measurements
  support.
- **Open:** G2's p99.9 bound (25 µs) sits below native's own p99.9; it is
  restated relative to native only if Luau operators are revisited.
- The approval rests on the report; the owner did not re-run the tests or
  benchmarks. 12c is planned next and needs its own approval.

## 137 — The script API is the editor handle, extended (Stage 12c, Q1)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** The chunk gets the handle as `...`; every call takes it as
  `ed`, valid for that call only. No global `flash` table. The methods are
  Task 3's table, documented in `docs/reference/plugins.md`; commands gain
  a `doc` (`ed:command(name, doc, fn)`).

## 138 — Plugins override commands by name (Stage 12c, Q2)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** `ed:override(name, doc, fn)` replaces a live command
  another owner registered, wherever the name runs (bindings, palette,
  `:name`, `ed:run`). `ed:run_beneath` runs what it hides. Overrides
  stack; removing one restores what was beneath, even from the middle. The
  palette lists each name once. Cost: one branch per command run. The one
  way a plugin puts the VM on a key the user already uses; §2.10 is not
  amended for it.

## 139 — Plugin lifecycle commands issue a request (Stage 12c, Q3)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** `plugin-load <path>`, `plugin-unload <name>`,
  `plugin-reload <name>`, `plugin-list` queue `Request::Plugin { by, op }`
  with `by` the acting owner; the app serves it through `Host::serve`.
  Plugins are named by file stem; a loaded name is refused. Lifecycle
  operations, not command bodies, so P8's objection does not apply.

## 140 — Reload compiles first (Stage 12c, Q4)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** A new source that does not compile keeps the old version
  loaded; one that compiles but fails while running is undone and leaves
  the plugin unloaded, with a message.

## 141 — The Luau init script (Stage 12c, Q5)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** `--init <file>`, else `$XDG_CONFIG_HOME/flash/init.luau`,
  else `~/.config/flash/init.luau`; runs after `config.toml` and the first
  document as plugin `init`; its key layers rank with plugins (below
  `config.toml`). Missing is not an error; failing is reported and the
  editor starts. `ed:load_plugin(path)` is the init script's alone,
  relative to its directory. `--plugin` and `FLASH_PLUGIN_GC` go;
  `pty_burst.py --plugin` writes a temporary init script.

## 142 — Who may load files (Stage 12c, Q6)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** `Host::serve` honours an op only when `by` is
  `Owner::BUILTIN` (the user), the init script's owner, or the op unloads
  `by`'s own plugin. Anything else is refused. 12c grants plugins no file,
  process or network access.

## 143 — Plugin limits are built-in options (Stage 12c, Q7)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** Global `plugin-memory-mib` (1..=1024, 16),
  `plugin-command-ms` (1..=10000, 50), `plugin-hook-ms` (1..=1000, 1),
  applied when the `Host` is created and after a config reload. A load
  runs under the command budget.

## 144 — The collector steps after every frame (Stage 12c, Q8)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** While a plugin is loaded, the app runs one incremental
  collection step after each frame (12b's `FLASH_PLUGIN_GC=frame`,
  shipped).

## 145 — Hooks get one table per event (Stage 12c, Q9)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** `{kind="document", revision}`, `{kind="selection", view}`,
  `{kind="mode", view, mode}`, `{kind="view-opened"|"view-closed", view}`;
  views compare with `__eq`.

## 146 — Plugin markers live in the plugin's namespace (Stage 12c, Q10)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** `ed:mark(v, ranges, scope)` and `ed:unmark(v)`; the
  namespace is the plugin's name, registered on first use, and goes with
  the plugin.

## 147 — The demonstration is the `lines` mode (Stage 12c, Q11)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** `plugins/lines.luau`: `space l` enters; `j`/`k` move a
  whole-line selection, `x` extends, `J`/`K` move lines (one undo step),
  `d`/`y` native, `esc`/`i` leave; moved lines highlighted unless
  `lines-highlight` is off. Built from bulk primitives only.

## 148 — The out-of-process note is a design only (Stage 12c, Q12)

- **Date:** 2026-11-29 (the owner approved the Stage 12c plan,
  `docs/superpowers/plans/2026-11-29-stage-12c-script-api.md`: "continue").
- **Decision:** `docs/reference/out-of-process-extensions.md`: JSON lines
  over a pipe, revision-stamped reads, `propose`-style writes rejected
  when stale, an owner per process, a reply deadline. No code.

## 149 — How 12c built the API, and what it measured

- **Date:** 2026-11-29 (plan Tasks 1–7; the ledger's rulings).
- **Core additions:** `Editor::override_command`, `Editor::run_beneath`
  and `CommandError::NothingToOverride` (138); `Request::Plugin { by, op
  }` and `PluginOp` (139); the options `plugin-memory-mib`,
  `plugin-command-ms` and `plugin-hook-ms` (143);
  `Editor::clear_namespace_in` (for `unmark`); `bind_keys` takes
  `"command argument"` as the config does (a plugin mode needs `"count
  N"` for its digits); and `TraceHeader.init`, optional and additive, so
  trace version 1 still reads.
- **Host:** plugins by name, with `load`, `load_init`, `unload`, `reload`
  and `serve`. The init script's authority comes from `load_init`, not
  from its name, so a file named `init.luau` loaded with `:plugin-load`
  gets none. A load returns its effects (the 12b minor of effects left in
  the shared cell is fixed), and unloaded plugins leave no slot behind.
- **App:** `apps/flash/src/plugins.rs` (`Plugins`, `init_path`,
  `limits_from`, `init_hash`). The VM is made on the first load. With no
  VM, `:plugin-list`, `:plugin-unload` and `:plugin-reload` answer without
  making one. Replay uses only the `--init` given.
- **Errors in scripts:** a refused editor method raises an error object
  whose `tostring` is `runtime error: <message>` and a traceback;
  documented, not wrapped.
- **Measured:** the per-event tables (145) cost about 740 ns hot per
  event with a view (a `View` object about 360 ns; the table and its
  names about 380 ns). In the pty they make the standing plugin's
  `command` p99 105–195 µs spaced and 67–84 µs burst, against 12b's
  69–75 µs and 51–59 µs. The plan's acceptance (within 10 µs) did not
  hold. An idle collector step costs 282 ns p50. Options in
  `docs/stages/stage-12c.md`; the owner decides.
- **Evidence:** `docs/stages/stage-12c.md`; the tests named there.

## 150 — Stage 12c final review: what plugins may reach, and stable bindings

- **Date:** 2026-11-29 (the branch review, in this session, without a
  paid agent at the owner's request).
- **Fixed (security):** a plugin could write any path and read any file
  through Flash's own commands: `ed:run("save", "~/.bashrc")` after
  proposing its content; `ed:run("open", path)` followed by `ed:text`.
  T6's key arguments widened this, because a plugin layer's `Q = "open x"`
  ran as the user. Now, while a plugin acts, `Editor::request` refuses a
  `Save` to any path but the document's own, every `Open` (the picker's
  included, now routed through `request`), and `Clipboard`. Writes to
  `+`/`*` fail with "plugin p may not use the system clipboard". A plugin
  layer's binding with an argument runs with that plugin acting
  (`Action.acting`).
  - **Amends 127:** a plugin may still save a document to its own path
    and start what the compile prompt and `recompile` start, but saves
    elsewhere and opens are no longer possible.
  - Tests: `sandbox_tests` (7), `a_plugin_cannot_open_a_file_through_the_picker`.
- **Fixed:** a key bound while a command was overridden (`:config-reload`,
  or another plugin's `bind_keys`) held the override's ID, and went dead
  when the override was removed. Bindings now hold the bottom of the
  name's stack (`Commands::base`), and running climbs to the top as
  before. Test: `keys_bound_during_an_override_outlive_it`.
- **Not reachable, left as is:** a new shell command from a plugin.
  `compile` and `shell-pipe` only open prompts, and nothing lets a plugin
  type into one.


## 151 — Owner review of 12c, continued: previews, the cursor word, plugin scopes

- **Date:** 2026-11-29 (the owner's memory and preview review, finished
  after a handover between sessions).
- **Picker previews keep a byte budget, and nothing while closed.** Sixteen
  kept previews of up to 10 MiB each were up to 160 MiB per picker, kept
  while it was closed, and a reopened picker showed what the files held
  when they were read. Now the kept previews hold at most
  `PREVIEWS_KEPT_BYTES` (20 MiB) together, the newest always kept, and a
  closed picker drops them, so reopening reads the files again.
  - Alternatives: revalidating by modification time on reopen (a stat per
    kept file, and a time that can repeat); keeping them and accepting the
    memory. A re-read costs one worker read per row shown.
  - Tests: `kept_previews_hold_a_bounded_number_of_bytes`,
    `a_reopened_picker_reads_its_previews_again`.
- **An open document's preview is found as accepting finds it.** The
  preview of a place in an open document used the offset recorded when
  the place was found, against the current text: after lines were
  inserted above it, the preview centered on one line and Enter opened
  another. `Editor::picker_preview_place` now resolves every open-document
  target (a buffer, a jump, a place mapped from its revision, a language
  server's place through `lsp_range_now`), and the renderer draws what it
  returns. Test: `the_preview_of_an_open_place_follows_edits_as_accepting_does`.
- **An open document's preview is highlighted.** It is drawn in the
  document's syntax spans, the target line keeping its selection
  background. The syntax job of a document with a preview showing asks
  for the lines within a screen height of the previewed line (at most
  32 KiB before and 64 KiB after it), so a buffer not on screen is
  highlighted too; the window is part of the job's key, so moving in the
  picker asks only when it changes. Tests:
  `a_preview_of_an_open_document_asks_for_its_lines_highlighted`,
  `the_preview_of_an_open_document_is_highlighted`.
  - **Not done:** a file that is not open is still previewed plain.
    Highlighting it means parsing it on the shared picker worker, which
    also ranks, and a 1 MiB file takes tens of milliseconds to parse.
    That trade-off is the owner's (a size cap, or a worker of its own).
- **The cursor word (`cursor-word`, owner request).** As in the owner's
  other editor: once the primary cursor has rested on a word in normal
  mode for 200 ms, the word's other whole-word occurrences in visible
  text take `ui.cursor-word` (default: background 238, which keeps syntax
  colors). The one under the cursor and longer words containing it are
  not marked. Any move, edit or mode change hides them in the same frame
  and starts the pause again. A new built-in option `cursor-word` (Bool,
  default true) turns it off.
  - **How:** the key path only notes the time. The word (Helix's word
    characters, at most 128 bytes) is read and `\b<escaped word>\b`
    compiled when the pause ends (`tick_at`); the renderer searches only
    the visible windows, kept between frames, as for search matches. The
    marks stay while the cursor rests (the owner's description), not for
    a fixed time.
  - Alternatives: a language server's `documentHighlight` (needs a server,
    and none is on by default); markers (persistent state for something
    that lives one frame).
  - Tests: `occurrence_tests` (5),
    `the_cursor_words_other_occurrences_are_drawn_after_the_pause`.
- **Plugin decoration scopes are capped.** Theme scopes are interned for
  the editor's life, so a plugin making a new scope name per reload grew
  the editor without bound (24 reloads left 24 names after every marker
  was gone). `Editor::plugin_scope`: names at most 256 bytes, at most 1024
  names interned for plugins in all; a name already interned is free.
  Test: `plugin_scopes_are_bounded_across_owners`.

## 152 — Hook option 2 built: view objects and field names made once

- **Date:** 2026-11-29 (the owner's 12c review chose option 2 of
  `docs/stages/stage-12c.md`; built and measured after a handover).
- **Decision:** a view's object is made once and kept for the view's life,
  in a registry table keyed by the view ID's 64 bits (a light userdata;
  a Luau number cannot hold them exactly). `ed:focus()`, `ed:views()` and
  every event return that object, so `rawequal(e.view, ed:focus())`
  holds. A lookup checks the object's ID, so where a pointer is narrower
  than an ID the newer generation replaces the older. Closed views are
  dropped when the cache reaches twice the open views plus 16. The event
  tables' field names and kinds are made once per VM. Event tables are
  still new per dispatch (a hook may keep or change them).
  - Alternatives: option 3, a `payload = false` flag (new API surface);
    reusing the event tables (a hook that keeps one would see it change).
  - Test: `a_view_is_one_object_and_the_cache_stays_bounded` (1,000 views
    opened and closed leave fewer than 64 entries).
- **Measured** (release, this machine; raw output in the 12c ledger,
  `followup-vm.txt`, `followup-pty.jsonl`):
  - In process, the no-op hook: 1565–1662 / 4610–4709 ns p50 / p99,
    against 12c's 1907 / 4904 and 12b's 1167 / 2821. A typed key with
    `standing.luau`: 3840–3865 / 6472–6532 ns, against 4499 / 7404 and
    3093 / 10420. About a third of 12c's regression in process.
  - Through the pty, three interleaved rounds of 12b (`0529ef4`), 12c
    before (`9a8ff4a`) and after, `command` p99 with `standing.luau`:
    spaced 74.2–81.9 / 86.6–152.7 / **75.5–94.1 µs**; burst 59.8–69.5 /
    71.3–78.4 / **53.5–69.1 µs**. Without a plugin all three were within
    noise (spaced 42.0–63.2, burst 36.4–42.6 µs).
  - **Against the plan's acceptance** (within 10 µs of 12b's p99): burst
    holds; spaced holds in two of three rounds, the third 12 µs over
    12b's worst. The remaining in-process cost is the event table itself.
- **Also:** `bench/pty_burst.py` now fails when the editor's exit log
  does not list exactly the plugins it was given (12b and 12c-before
  binaries cannot list them; their results say `plugins_verified: null`).

## 153 — The owner's audit of 2026-11-29: eleven reported bugs, six fixed

- **Date:** 2026-11-29 (the owner: "look into the .html audit i placed
  and fix the bugs"; `flash_codebase_audit_emacs_grade_plugin_platform_panel_ui_redesign.html`).
  Each was checked against the code first; four of the six fixed were
  12c deferred minors (`docs/stages/stage-12c.md`).
- **Fixed:**
  - `:set` of `plugin-memory-mib`, `plugin-command-ms` or
    `plugin-hook-ms` applied only at the next `:config-reload`. The app
    now compares the limits with those it last applied after every
    event's requests, live and in replay (`Plugins::sync_limits`). Test:
    pty `a_plugin_limit_set_with_set_applies_at_once`.
  - A key bound to a name holds its override stack's bottom. When the
    bottom (plugin A's command) went while plugin B's override of it
    stayed, the key ran a removed command ("no command #N"). Removing a
    bottom now repoints bindings to the command above it
    (`Keymap::rebind_command`). Test:
    `a_key_follows_its_name_when_the_bottom_of_the_stack_goes`.
  - A refusal inside `Editor::request` during a plugin's entry set the
    message without `Effects`, so it showed only at the next redraw.
    The editor counts message changes (`Editor::message_serial`) and an
    entry compares the count before and after. Test:
    `a_refusal_inside_a_plugin_command_is_reported`.
  - A plugin mode that leaves `esc` unbound now returns to normal mode
    on `esc` (before, only the recovery key, which unloads every plugin,
    got out). A mode that binds `esc` keeps its binding. Test:
    `esc_leaves_a_plugin_mode_that_does_not_bind_it`.
  - A plugin needs a name: `:plugin-load` of a path without a file stem
    named it "". Test: `a_plugin_needs_a_name`.
  - Any whitespace separates a binding's command from its argument, in
    the config and in `ed:bind` (`"count\t3"` was an unknown command).
    Test: `a_tab_separates_a_bindings_argument`.
- **Not bugs as reported:**
  - "The collector never steps without a redraw": Luau's own
    allocation-driven collection is not stopped; the step after a frame
    (DECISIONS 144) is extra idle-time work, not the only collection.
  - "`Keymap::remove_owner` never prunes ranks": it does
    (`ranks.remove`). The init script's owner kept in the host after it
    unloads is never reused, so it cannot act again; nothing to fix.
- **Left, with reasons:**
  - A started document search runs to its end when the pattern is
    refined (regex-cursor cannot be interrupted; the stale result is
    dropped). Cancellation means chunked searching with care at chunk
    edges: a performance change, listed with the audit's others.
  - Unloading a plugin drops its language-server call without
    `$/cancelRequest`; so does every other path, because the client
    sends no cancellations at all. A feature for `flash-lsp`, not an
    unload fix.
  - `ui.statusline.normal/insert/select` are accepted but no longer
    drawn: the owner chose the one-row status line without a badge
    (`4cb5e1a`). Wiring them back, or refusing them, is the owner's call.

## 154 — Stage 13a-1 as built: the plugin primitives

- **Date:** 2026-11-29 (plan `715916e`, Tasks 1–3; report
  `docs/stages/stage-13a-1.md`).
- **Decision:** 13a-1 ships the primitives the explorer will need, each
  owned and removed with its owner: a sampled interrupt (the clock every
  256 safepoints); hook filters matched in Rust, with one frozen event
  table per round; scratch buffers; key layers local to a buffer or a
  pane (pane over buffer over global, merged tries cached per pane,
  buffer and mode); and panels (floats in one frame, docks carved from
  the tiles), laid out by pure functions in `flash-core` and drawn by
  `flash-term`.
  - **Panels and the tile tree:** a pane's view is never a tile.
    `split`, `vsplit` and `only` do nothing in a pane. A document opened
    from a pane goes to the tile its panel took the focus from (a split
    beside it, a compile output below it). A panel records where the
    focus came from in `focus_to`, however the focus moved, and gives it
    back when it closes or its pane's view closes.
  - **Bounds:** at most 16 panes per panel (`MAX_PANES`), counted before
    a script's table is read; panel text is held to the 1 MiB rule.
  - **Luau handles** (`Buffer`, `Panel`) hold only an ID, so their
    operations are methods on `ed` (`ed:panel_pane(P, i)`,
    `ed:buffer_of(view)`), not on the handle as the spec sketched.
  - **The interrupt's 1.5× target is not met:** 2.22× a plain VM on a
    tight loop, against 2.07× for an mlua interrupt that does nothing.
    Lower needs `unsafe` (forbidden) or an mlua change. Kept at 256.
- **Measured:** with no panels and no local layers the key pattern is
  within noise of before (medium 80×24: 63.6 / 149.3 µs p50 / p99,
  against 64.6 / 155.6). An open three-pane float at 120×40 doubles it
  (206 / 298 µs, against 103 / 190), because the tile is composed under
  the frame. Deferred.

## 155 — Stage 13a-2 as built: packages, grants, tasks, files, the explorer

- **Date:** 2026-11-29 (plan `715916e`, Tasks 4–7; report
  `docs/stages/stage-13a-2.md`). The owner approved 13a-1 ("continue")
  and asked for the work to go on through 13b and later stages without
  stopping at each gate.
- **Decision:**
  - **Bundled plugins are lazy through two owners per package:**
    `<name>-stub` holds the manifest's commands and queues
    `PluginOp::Activate`; `<name>-keys` holds its keys. Keys are rebound
    by name after each load, unload or reload, because a binding holds a
    command ID and the package's commands replace the stubs'.
  - **Grants are scoped and checked where the I/O is done** (the app's
    file worker), against the plugin's `GrantSet`: the config's grant
    for its name and source, else the compiled-in default, else none.
    A bundled plugin's source is `bundled:<name>`.
  - **Tasks are coroutines whose handle is a Luau table forwarding to
    the live editor handle,** repointed for each resume. Waiting calls
    yield in Luau on a ticket from `__start_<call>`, because Rust cannot
    yield through mlua's safe API.
  - **Input and confirm are editor prompts tagged with the owner and the
    ticket.** Files and opens go through `Request::PluginIo` to the
    frontend.
  - **Exact paths:** a non-UTF-8 path travels as `"\0raw:<hex>"`.
  - **A local key layer's key hides the lower layers' longer sequences
    that start with it,** so a pane's `space` is not the leader. As a
    result the explorer has no `space e` inside its pane.
  - **A `plugins` capability** lets `:plugin-panel`'s keys load, unload
    and reload, as the user may. It is the panel's default grant only.
- **Measured:** the explorer's first frame on 1,000 entries, through a
  pty on the release build, 15.1 / 15.9 ms p50 / p99 (14.2 / 14.8 ms
  reopened). The spec's bound becomes 16 ms at p50. In-process it takes
  about 4 ms.
- **Not verified:** the standing pty benchmark with the bundled plugins
  lazy.

## 156 — Stage 13b-1 as built: programs, json and hash, git

- **Date:** 2026-11-29 (plan `c27e9b6`; report `docs/stages/stage-13b-1.md`).
- **Decision:**
  - **Programs run without a shell, granted by name or by path.**
    - A bare name is granted by `run:<name>` and resolved on `PATH`
      once.
    - An absolute path is granted by `run:<path>`, or by naming what a
      granted name resolves to.
    - The working directory must lie under an `fs.read` grant.
  - **Each run is a thread and a process group of its own,** killed whole
    at its timeout, or when its plugin unloads. A child left holding the
    pipes after the program exits is killed at the run's deadline.
  - **The per-plugin cap (8) counts a run from submit,** not from when
    its process starts: an earlier version raced past the cap.
  - **`ed:run` is overloaded:** a table runs a program and waits, a
    string runs a command at once.
  - **`json` and `hash` are VM globals without grants.** SHA-256 is
    written out rather than taken from a crate; `serde_json` (already in
    the workspace) does JSON.
  - **Git is a bundled plugin** on these, with defaults `run:git`,
    `fs.read:.` and `open:.`.

## 157 — Stage 13b-2 as built: jobs and CP

- **Date:** 2026-11-29 (report `docs/stages/stage-13b-2.md`).
- **Decision:**
  - **`ed:spawn` returns a `Job` without waiting.** Its events (chunks
    cut on UTF-8 boundaries, then the exit) run their callbacks in the
    frame's plugin budget. Its ops (`write`, `close_stdin`, `kill`) are
    queued in the host and applied by the app each frame. An op made
    before the spawn is served is kept until the job starts.
  - **Stdin is written on a thread per job,** so the editor never blocks
    on a full pipe.
  - **`run:<dir>/`** grants the programs under a directory (resolved as
    other grant directories).
  - **CP is bundled with no default grants,** following the owner's
    rule that defaults are for the explorer and git only.

## 158 — Stage 13c-1 as built: decorations, visible events, git signs

- **Date:** 2026-11-29 (plan `9038772`; report `docs/stages/stage-13c-1.md`).
- **Decision:**
  - **Decorations are markers** with a sign, a line scope and
    end-of-line text (`ed:decorate`), in the plugin's namespace. The
    sign column is two cells. `sign-column = "auto"` shows it while the
    document has a sign, from a count kept by the marker store.
  - **`visible` is an event kind,** not a provider callback. It is sent
    when a view's lines on screen or its document's revision changed. It
    is computed only while a hook wants it, and is not part of `all`.
  - **Git signs diff the buffer against the index in Luau,** not the
    file on disk with `git diff`. The plan's `git diff -U0 -- <file>`
    after a pause could not see unsaved edits, so the refresh it asked
    for would have changed nothing.
    - The index's copy is read with `git show :./<name>`, run in the
      file's directory, and kept per path. It is read again after a panel
      action and on focus gained, since git may have run elsewhere.
    - The diff (`model.diff`) cuts the common start and end, then runs
      Myers.
    - Past 400 lines added or removed, or a buffer over 20,000 lines or
      1 MiB, the signs fall back to `git diff -U0` of the file as saved.
      This keeps one resume within the 50 ms command budget: 200 changed
      lines in 20,000 take 22 ms on the release build. The walk-back
      trace is one flat array, so it fits the shared 16 MiB heap.
  - **The refresh comes 300 ms after the last edit.** The `document`
    hook only cancels and re-arms a timer. A view already drawn at its
    revision is skipped. At most one task waits per view.
  - **Signs start when git loads** (it stays lazy). An eager-load key
    for bundled plugins is left to the owner *(call)*.

## 159 — Stage 13c-2 as built: toasts, segments, picking, pending keys, services

- **Date:** 2026-11-29 (plan `9038772`; report `docs/stages/stage-13c-2.md`).
- **Decision:**
  - **Toasts** expire on the editor's clock, at most three at once.
    Progress is a toast replaced by its ID, by its owner only.
  - **Segments** are editor-held closures with a cached text. They are
    made again at the end of an operation only when the focused view,
    its revision or its mode changed. They are drawn between the
    position and the message, and dropped from the right when the
    message needs the room.
  - **`ed:pick`** opens the editor's own picker; the answer is the item's
    index, which the task handle turns back into the item's table. Any
    close but an accept answers nil, once.
  - **The `pending` event** comes after `which-key-ms`, again at once as
    a shown sequence grows, and `active = false` at its end. Nothing is
    timed while no hook wants it.
  - **which-key is lazy on that event.** The manifest's `events =
    ["pending"]` gives it a Rust stub hook, so no VM is built until a
    sequence is left pending. The plan's "loaded at startup, only its
    hook" would build the VM in every session.
  - **Service calls run as the provider and copy across:** arguments and
    results are plain values, deep-copied tables without metatables, and
    view, buffer and panel handles. A function is refused, since it
    would run with the provider's grants.
  - **Plugin events are named `<emitter>:<name>`,** with JSON data kept
    beside the hook queue until delivered. Neither `pending` nor `plugin`
    is part of `all`.
  - **todo** marks its words in the lines on screen from `visible`
    events and picks among the buffer's. Like git's signs, it starts
    when it loads *(call)*.

## 160 — Stage 13c-3 as built: editor data, read-only marks; `invisible` later

- **Date:** 2026-11-29 (plan `9038772`; report `docs/stages/stage-13c-3.md`).
- **Decision:**
  - **Diagnostics are read at once** from their markers, so they are
    mapped through later edits. There is no `source`: the language-server
    layer does not keep it.
  - **The syntax node is a worker query** (`ObjectKind::Node`) awaited in
    a task. The tree lives only on the syntax worker.
  - **A plugin's language-server call is outside the editor's one call
    at a time.** It is its own kind (`PluginSymbols`, `PluginRequest`),
    it neither cancels nor is cancelled, and it is answered on every
    outcome (busy included), so a waiting task always resumes. The client
    fills in `textDocument` and, with `at`, `position`.
  - **A read-only mark refuses any commit that changes text inside it,**
    whole, edits and history moves alike. Typing at either end goes in,
    and the owner's `set_text` still works. It costs one emptiness check
    per commit while there are none.
  - **`invisible` waits for the performance stage.** It needs the layout
    to skip bytes on its hot path. The design (a per-line query of the
    marker store, guarded by an O(1) count, used by motion too) is in
    the report, with the benchmark it has to pass.

## 161 — Stage 13d-1 as built: secrets, HTTP through curl, watching, plugin themes

- **Date:** 2026-11-29 (plan `f11bd35`; report `docs/stages/stage-13d-1.md`).
- **Decision:**
  - **HTTP is the system `curl`** (owner: "do whatever is faster"), with
    fixed arguments and the request in a config on stdin. No TLS stack
    is in the binary and no secret is ever an argument. Redirects are
    never followed; `net:<host>` is checked on the URL Flash parsed.
  - **`[secrets]` names where a value is** (an environment variable, or
    a file's first line), never the value. The value is read when asked
    and redacted in `Debug`.
  - **Watching is inotify through `rustix`** (no new dependency): one
    thread, one batch per read, a file watched through its directory.
  - **Plugin theme layers sit under the user's `[theme]`**, the later
    plugin over the earlier one.
  - **Noctalia is a package, not bundled:** it is the owner's own setup,
    loaded from `init.luau`.
- **Why:** what cptui's OCR request, a token, and Noctalia's live colors
  need, at the least cost. Each piece reuses what was there: the program
  threads, the fs grants, the config's style parser.

## 162 — Stage 13d-2 as built: terminal panes on alacritty_terminal

- **Date:** 2026-11-29 (plan `f11bd35`; report `docs/stages/stage-13d-2.md`).
- **Decision:**
  - **The emulator and the PTY are `alacritty_terminal` 0.26.0** (owner:
    "do whatever is faster"), in the app crate only: its `Term`, its
    `tty::Pty` and its `EventLoop` thread per terminal. The core holds a
    `TermScreen` snapshot per terminal buffer, copied once a frame for
    the terminals that drew, and stays free of I/O.
  - **A terminal is a plugin-owned, read-only scratch buffer**; its
    program is a `run:`-granted program as `ed:run`'s, and its exit runs
    `on_exit` through the job path (`JobEvent::Exit`).
  - **The `terminal` mode sends what it does not bind** (keys, pastes,
    the keys of an abandoned sequence); `esc esc` leaves it, as the
    owner's Neovim `<Esc><Esc>` does.
  - **A kill is SIGHUP to the process group, SIGKILL after 1 s**, from a
    thread of its own; the reader thread drops the PTY and reaps the
    program, never the main loop.
  - **The bundled `terminal` plugin** has default grants for the common
    shells, lazygit and the start directory *(call)*. `C-7` is bound
    beside `C-/` and `C-_`: crossterm reads 0x1f as `C-7` from a terminal
    without the kitty protocol (found in the manual run under tmux).
- **Why:** the terminal and lazygit of the owner's Snacks setup, at the
  least new code: alacritty's crate is the emulator Zed and Lapce use,
  and every one of its dependencies was already in the cache.
- **Changes from the plan:** `ed:terminal_send` and `ed:terminal_kill`
  reuse the core's `Request::TerminalInput` and `TerminalClose` instead
  of new `PluginIoOp`s. `path.shell()` and `ed:buffer_close` were added:
  the plugin API had no way to know `$SHELL`, and an exited terminal's
  buffer could not be closed (8 per plugin would have run out).

## 163 — Stage 13e-1 as built: the remaining Neovim plugins, and what they needed

- **Date:** 2026-11-30 (plan `8a99a00`; report `docs/stages/stage-13e-1.md`).
- **Decision:**
  - **conform, trouble, gitsigns' hunk actions with blame and gitbrowse,
    todo-comments' jumps, lualine's segments and rainbow-delimiters are
    Luau plugins** on the plugin API. Keys follow the Helix keymap where
    it leaves room: `space l f`, `space q *`, `] g` / `[ g` (Helix's
    own), `space h *`, `] n` / `[ n`, and `space u *` for toggles
    *(calls; the Neovim preset is Stage 14)*.
  - **`ed:run_beneath(name)` with no arguments passes the call on as its
    caller,** but only inside an override of that same command. The
    caller could have made exactly that call, so no authority is gained.
    With arguments, or for another command, the plugin acts as itself.
    This keeps a user's `:w path` (a save to another file, which no
    plugin may make) working through a `save` override.
  - **Manifest `overrides`** loads a lazy plugin on the first run of a
    command it overrides. A plugin that fails to load leaves the command
    as it was, so a broken plugin never blocks saving.
  - **format's defaults include `save`** *(call)*. Without that grant it
    installs no override.
  - **A plugin without a command or event stays out of the bundle:** the
    status line is a package loaded from `init.luau`. No VM is made in a
    session that asks for none.
  - **The main loop serves follow-up requests in the same pass,** and
    plugin resumes end with a flush of the editor's events.
- **Why:** the owner's Neovim setup, plugin by plugin. Every Rust
  addition is one a plugin could not do without. The two save fixes come
  from the PTY tests and keep the saves users already rely on as they
  were.

## 164 — The CP plugin is the owner's cptui Greed plugin, ported

- **Date:** 2026-11-30 (owner: "port" the full cptui plugin).
- **Decision:**
  - **`plugins/cp` is the Greed plugin's six modules on Flash's API.** It
    keeps cptui's `~/cp` workspace, metadata, test files, naming,
    collision rules, judge, receiver protocol and OCR, so cptui, its
    Neovim plugin and Flash share problems. Stage 13b's `./problems/`
    layout is gone; the names `cp-test`, `cp-close` and `cp-add-test` stay.
  - **The receiver is cptui's Python bridge, embedded** and run as
    `python3 -u -c`, as a bundled plugin has no folder on disk. It speaks
    JSON-RPC over the job's stdin and stdout. Each HTTP request is handled
    in a task, since file calls wait.
  - **Keys are under `space m`** *(call)*. The owner's `space c p` cannot be
    used while `space c` is toggle-comments in the Helix keymap; Stage 14's
    Neovim preset can bind it. `space t` still runs the tests.
  - **The platform gains two calls:** `fs_write` takes any bytes (fetched
    solution images), and `ed:stop_runs()` kills the plugin's runs (cptui's
    stop).
  - **Differences from Greed:** `cp-timeout-percent` (int, 150) replaces
    `cp-timeout-multiplier` (1.5), since options are bool, int, choice or
    string. `cp-import-language` is `auto`/`cpp`/`py`. Settings are made
    with `:set`, not `setup()`. `contest.toml` has no `started_at` (it is
    optional in cptui; plugins read no clock). The test editor saves with
    `C-s`, not `:w`, since its buffers have no file.
  - **Still no default grants** (the owner's rule: defaults only for the
    explorer and git). The README and `space m h` give the `allow` line.

## 165 — Insert mode indents, with one indent for the editor and the formatter

- **Date:** 2026-11-30 (owner: "take care of indentation while writing
  code", `x c` "should stay at indentation of line being changed", Enter
  after a brace indented properly, and no mismatch "between lsp
  indentation width and our editor's". On Neovim: "neovim mismatch is
  fine, just our lsp and editor should not have mismatch").
- **Decision:**
  - **One indent per document,** `Editor::indent_style`: the style is
    detected from the first 1000 lines, as Helix 25.07.1's
    `auto_detect_indent_style` does (a histogram of indent increases, with
    tabs counted twice, used only when it is clear). Otherwise it is
    `tab-width` spaces. It is computed again on each use, from a bounded
    scan, so after a format rewrites the indent the editor follows the
    new one at once. This replaces DECISIONS 075's "a tab if any line
    starts with one" for `>` and `<`.
  - **Enter** keeps the indent before the cursor and adds one level when
    the last non-blank before the cursor is `{`, `(` or `[` (or `:` in
    Python). Between a bracket and its matching closer, the closer goes on
    its own line at the old indent, with the cursor on the line between.
    Blanks after the cursor are dropped, and so is a line with only blanks
    before the cursor (they move to the new line). Blanks after text stay,
    so Enter then Backspace gives the line back.
  - **`o`** is Enter at the line's end without removing anything. **`O`**
    takes the line's indent, one level more on a line starting with a
    closer.
  - **`c` on whole lines** (`x c`) leaves one line with the first changed
    line's indent, and the cursor after it. Before, the line was empty;
    Helix opens a line indented by its syntax tree.
  - **A typed `)`, `]` or `}`** on a line with only blanks before the
    cursor takes the indent of its opener's line, found by scanning back
    up to 10 000 chars (Helix's plain-text limit). If no opener is found,
    the line loses one level. With auto-pairs, typing a closer just before
    the same closer still moves over it.
  - **Tab** inserts a tab, or spaces up to the next multiple of the level.
    **Backspace** in an indent made only of spaces goes back to the
    previous stop.
  - **The formatter is told the same indent:** `ed:indent(v)` gives the
    width and whether it is a tab. The format plugin sends it as the
    language server's `tabSize`/`insertSpaces` (before, `insertSpaces` was
    always true), and as clang-format's style when no `.clang-format`
    applies. Before, that style was a fixed two-space LLVM while the
    editor typed four. A project's `.clang-format` still wins, and the
    editor then follows it from the formatted text.
  - **clang-format's style goes in `--style`, not `--fallback-style`.**
    clang-format 23.1.5 takes only a style's name there. With the old
    `--fallback-style={BasedOnStyle: …}` it printed "Invalid fallback
    style" and exited 1 for every C/C++ file without a `.clang-format`, so
    those files were never formatted. Whether a file applies is asked of
    clang-format (`--dump-config --style=file`, with the `none` fallback
    and, if formatting comes out off, again with `LLVM`). No file-read
    grant is needed for that. A project file that turns formatting off is
    respected. That is up to two extra runs per C/C++ format, as the
    owner's Neovim setup does with a file search.
  - **`auto-indent`** (bool, default true) turns all of this off. Enter,
    `o`, `O`, Tab, Backspace, closers and `x c` then do what they did
    before.
- **Alternatives:** tree-sitter indent queries, as Helix uses (more exact,
  but Flash has no indent queries yet, and the text rules cover braces and
  Python blocks); caching the detected style per document (stale after a
  format, which is the mismatch this fixes); keeping the old fixed
  two-space clang-format style (the mismatch itself).
- **Limits:** the rules are on text, so a bracket in a string or comment
  counts. Python's `else:` is not dedented. clangd 23's own formatting
  ignores `tabSize`/`insertSpaces` (checked: 2 spaces with tabSize 4 and
  8) and uses its fallback style unless the project has a
  `.clang-format`. Flash formats through clangd only when clang-format is
  not on PATH. clangd's code actions also indent in that style.
- **Evidence:** `indent::tests` (detection, newline, closer, Tab,
  Backspace), `editor::indent_tests` (every key, the detected style,
  several cursors, `auto-indent = false`, undo), the updated
  `edit_tests`, plugin `api_tests::indent_is_the_editors_level`, app
  `plugins_tests::clang_format_is_told_the_editors_indent`,
  `plugins_tests::a_projects_clang_format_file_wins`, the formatter unit
  checks, and a run of the real clang-format and clangd 23.1.5.
- **Reopen if:** Flash gets tree-sitter indent queries, or the owner
  wants a per-language indent setting.

## 166 — The GUI reads the system clipboard: `"+p`, `space p`/`P`/`R`

- **Date:** 2026-12-01 (owner: "+ register ... does not work for me" in
  the GUI, then "fix it").
- **Decision:**
  - The GUI's `arboard` is built with `wayland-data-control`. Without it,
    `arboard` wrote only the X11 (XWayland) selection. Wayland apps never
    saw that, so `space y` seemed to do nothing on a Wayland session
    (checked with `wl-paste` before and after).
  - The editor reads `+` and `*` through a `ClipboardReader` that the
    frontend gives (`Editor::set_clipboard_reader`). The GUI gives one.
    The terminal gives none yet, so there a read says "this frontend
    cannot read the system clipboard". The core still does no I/O of its
    own (DECISIONS 020's rule): the frontend owns the read.
  - As Helix's `read_from_clipboard`: while the clipboard holds exactly
    the pieces last written to the register, joined with the native line
    ending, it reads back as those pieces, one per selection. Anything
    else is one piece. Unlike Helix, trailing text after the pieces makes
    it one piece, so nothing is dropped. An empty clipboard is "register
    [+] is empty". A failed read is "register [+]: <why>".
  - A plugin reads `+`/`*` only with the `clipboard` grant, as for
    writing (DECISIONS 073, Stage 13a-2).
  - The GUI reads on a thread of its own and waits at most 500 ms
    (`apps/flash-gui/src/clipboard.rs`), so a clipboard owner that never
    answers costs a message, not a frozen window. Reads that queued
    behind a stuck one share one read when it returns. `Ctrl+Shift+V` uses the
    same reader and now reports a failed read.
  - `space p` (`paste-clipboard-after`), `space P`
    (`paste-clipboard-before`) and `space R`
    (`replace-selections-with-clipboard`) are bound in normal and select
    mode, as Helix binds them. This reopens DECISIONS 073 as it said.
- **Alternatives:** an asynchronous read (a request, then the paste when
  the text arrives): no freeze at all, but a paste has to be held across
  frames with its count, register and mode. Helix reads synchronously.
  Reading with `wl-paste` in the GUI: an extra process, and `arboard`
  already reads natively.
- **Evidence:** `editor::registers_tests`
  (`clipboard_register_reads_through_the_frontends_reader`,
  `clipboard_keeps_the_yanked_pieces_while_it_holds_them`,
  `clipboard_read_failures_and_emptiness_are_reported`, select mode for
  the new keys), `editor::sandbox_tests::a_plugin_cannot_read_the_system_clipboard`,
  the parity table rows, and the GUI's `clipboard::tests` (answers, a
  stuck owner timing out, and reads queued behind it sharing one read). The Wayland write was checked on the owner's
  session with a probe program and `wl-paste`.
- **Reopen if:** the terminal gets a reader (`wl-paste`, `xclip`,
  `pbpaste`), or a 500 ms stall is too long.

## 167 — The second zip, reviewed: theme presets, inline diagnostics, rich toasts

- **Date:** 2026-12-01 (owner: "look into the new zip ... review them and
  merge them into our repo if you find them appropriate";
  `flash-main-improved.zip`, based on `797ed89`).
- **Decision:** merged through `review/zip-improved`: the zip as sent
  (`a5158cc`), then the review's fixes.
  - **Kept:** 12 built-in theme presets (`theme` option, `:theme`,
    `:theme-next`/`-prev`), a preset layer between the defaults and
    plugins/user; Helix-style inline diagnostics (`inline-diagnostics*`,
    `diagnostic-signs`, `:toggle-diagnostics`); leveled toasts with
    titles, icons, positions, borders, history (`toast-*`,
    `notifications`, `:notify`, `:toast-dismiss`, `:notifications`);
    `scrolloff`, `color-column`, `indent-guides`, `render-whitespace`,
    `popup-border`, `statusline-diagnostics`, `statusline-separator`,
    `gui-cursor-animation`.
  - **Fixed:** it did not build (an unimported `fmt`, a literal tab in a
    char literal). `scrolloff` applied only without soft wrap; the
    wrapped scroll now keeps the margin too.
  - **Removed:** `gui-line-height` (nothing read it) and the GUI toast's
    remaining-time bar (it read the editor's clock, which stands still
    between events, so it stayed full).
- **Known:** with the opt-in statusline plugin loaded, its `E2 W1` and
  `statusline-diagnostics`' counts both show; set
  `statusline-diagnostics = false` there. `color-column` is drawn only
  without soft wrap. Inline diagnostics default to `all` (warnings and
  up off the cursor line), a visible change from before.
- **Evidence:** `editor::tests::scrolloff_keeps_context_lines_wrapped_or_not`
  (fails on the zip as sent), `themes::tests`, `theme::tests::
  preset_sits_between_defaults_and_user_overrides`, `toasts_tests`,
  `diagnostics_tests::line_diagnostics_picks_highest_severity_and_counts_per_line`,
  `render::tests::inline_diagnostics_render_next_to_lines_like_helix`.

## 168 — The third zip: specific highlight captures win, fuller theme syntax

- **Date:** 2026-12-01 (owner: "another zip with some additional changes,
  read review and merge if fine"; `flash-main-verified.zip`).
- **Decision:** it was the second zip with the sender's own fixes, not
  built on DECISIONS 167's merge, so taken as a whole it would undo that
  review (the confirm prompt, wrapped `scrolloff`, the watch test, the
  removed `gui-line-height` and toast bar, DECISIONS 167). Only its new
  changes are taken:
  - Highlighting: for one node matched by several patterns, a dotted
    capture (`function.method`, `function.builtin`) wins over a plain one,
    which wins over `variable`/`punctuation`/`operator`; within a tier the
    first pattern still wins. Checked on Rust, C, Python and TOML samples:
    only `x.abs()` (`property` → `function.method`) and Python's `len`,
    `print` (`function` → `function.builtin`) changed.
  - More `syntax.*` scopes in the default config and every preset; in
    presets `diagnostic.*` underline without recolouring (the token's
    syntax colour stays; the severity shows inline and in the gutter).
  - The TUI's border glyphs are a struct, not a 6-tuple.
- **Evidence:** `flash-syntax` `tests::specific_captures_win_over_broad_ones`
  (fails before).

## 169 — An attached server keeps the sign column; Esc no longer moves the text

- **Date:** 2026-12-01 (owner: "diagnostics constantly displace screen
  left and right when normal and insert mode change").
- **Cause:** with `sign-column = auto`, DECISIONS 167's `diagnostic-signs`
  showed the two-cell column only while the document had diagnostics.
  Diagnostics arriving in insert mode are held until it is left
  (2026-11-30), so the column appeared or went at `Esc`, shifting the text
  two cells (and, with soft wrap, rewrapping it).
- **Decision:** in `auto`, the column is also kept while a language server
  is attached and has not given up, diagnostics or not (as Helix keeps its
  diagnostics column). Documents without a server, `diagnostic-signs =
  false`, and `sign-column = no` are as before.
- **Evidence:** `lsp_tests::the_sign_column_does_not_come_and_go_with_diagnostics`
  (fails before). The TUI popup tests pin `sign-column = "no"`: their
  columns are the text's.

## 170 — `:cd` and `:pwd`, with directory suggestions

- **Date:** 2026-12-02 (owner: "add a :cd <dir> command to change Flash's
  working directory, which space F, file opening and the terminal would
  then use … like emacs c-x c-f but just for directories … with
  suggestions").
- **Decision:** `:cd <dir>` (`change-current-directory`) and `:pwd`
  (`show-directory`), as Helix names them; `:cd` alone goes home, `:cd -`
  back. The core reads no file system: it asks the frontend to change
  directory (`Request::ChangeDir`, canonical, must be a directory; the
  process's directory changes too) and to list one (`Request::ListDir`,
  subdirectories and links to them, at most `DIR_LIST_MAX` = 4096). The
  change runs on the I/O worker, so it runs after the saves and opens asked
  before it. The listing runs on the main thread, before the next key: on
  the worker, its answer came after keys already queued, so `:cd sr` Tab
  Tab Enter typed in one burst (tmux, a fast typist) found no suggestions
  and changed to `sr` (manual run). A hung mount can stall a listing; one
  directory, bounded, is the cost taken.
  - **Open documents stay where they are:** their relative paths are made
    absolute against the old directory when `:cd` is asked and again when
    it is done (an open asked before it completes before it). `:cd` is
    refused while a save is still running.
  - **What follows it:** `Space F`, `Space f`'s workspace root, global
    search, relative `:o`/`:w`, a command run with no document directory,
    and the plugins' start directory: `path.start()`, `.` grants and a
    run's default `cwd` (`Plugins::sync_working_dir`, after each pass of
    requests). So a terminal or lazygit started after `:cd` starts there;
    one already running keeps its shell.
  - **Plugins may not `:cd`:** their `.` grants would move with it.
  - **Suggestions:** after `cd `, the names in the typed directory part
    (`~/`, `/`, relative), ranked as command names (prefix, substring,
    subsequence); hidden ones once a `.` is typed. Tab cycles as for
    commands; Tab onto the only match takes it as typed, so the next Tab
    goes on inside it (Emacs' `C-x C-f`). The listing is asked once per
    directory, after the event that typed it; a late answer for another
    directory is dropped.
- **Evidence:** `workdir_tests` (15), `requests_tests::list_dirs_*`,
  `change_dir_refuses_*`, `a_listing_answers_the_cd_line_it_was_asked_for`,
  `plugins_tests::plugins_start_from_the_working_directory_after_a_cd`, pty
  `cd_keeps_open_files_and_opens_new_ones_from_the_new_directory` (fails
  with the paths left relative: the save asked right after `:cd` goes to
  `sub/a.txt`) and `cd_completes_a_directory_typed_in_one_burst` (fails
  3/3 with the listing on the I/O worker).

## 171 — rustfmt formats for the crate's edition

- **Date:** 2026-12-02 (owner: "shows rustfmt error let chains").
- **Cause:** the format plugin gave rustfmt `--edition` from
  `format-rust-edition`, default 2021; Flash's own crates are 2024
  (`edition.workspace = true`), and rustfmt for 2021 refuses let chains:
  every format and format-on-save of them failed.
- **Decision:** the edition is what cargo fmt would give: the nearest
  `Cargo.toml` with a `[package]`, up from the file within the start
  directory (the plugin's `fs.read:.`); its `edition`, its workspace's
  `[workspace.package]` one when inherited (`edition.workspace = true` or
  `{ workspace = true }`), or 2015 when it names none. The option is now
  only the fallback when no `Cargo.toml` says. A path the view keeps
  relative (`flash src/a.rs`) is taken from the start directory. Read as
  lines, not TOML: only these keys.
- **Evidence:** `plugins_tests::rustfmt_takes_the_edition_a_workspace_member_inherits`,
  `rustfmt_takes_the_package_edition_else_the_option`,
  `rustfmt_finds_the_edition_of_a_file_opened_by_a_relative_path` (all
  fail before), `F.cargo_edition` cases in
  `format_edits_are_minimal_and_lsp_edits_count_utf16`; manual run:
  `:format` on `crates/flash-core/src/editor/commands.rs` with the real
  rustfmt, no error.

## 172 — `cp-open` lists every problem, from any file

- **Date:** 2026-12-02 (owner: "space m o is not working properly in
  here", "it was not showing all problems").
- **Decision:**
  - **A problem does not end the workspace scan.** cptui had made `~/cp`
    itself a problem (for `~/cp/main.cpp`), and `list_problems` stopped
    descending at the first problem it found, so the picker listed one
    problem of 30. A problem directory is recorded and its subdirectories
    scanned as before (still skipping `tests`, `solutions` and hidden
    ones, to depth 3).
  - **The open file only orders the list.** `cp-open` looked up the
    focused file's problem to list its contest first; from a file outside
    the workspace (no `fs.read` grant there) that lookup raised "may not
    read", and no picker opened. The lookup's failure now orders nothing.
- **Evidence:** `cp_open_lists_the_problems_inside_a_workspace_that_is_one_too`
  and `cp_open_picks_a_problem_from_a_file_outside_the_workspace`, each
  failing before its fix; 1899 tests pass.

## 173 — CP keys under `space c p`; toggle-comments on `space m`

- **Date:** 2026-12-02 (owner: "change space m to space cp and change
  space c to something else maybe space m").
- **Decision:** the CP plugin's keys move from `space m <key>` to
  `space c p <key>` (the owner's Neovim keys); `space t` stays.
  `toggle-comments` moves from `space c` to `space m` in normal and select
  mode, so `space c` is free to be a prefix; `space A-c` and `C-c` are
  unchanged. Parity: Helix's `space c` rows are class R (owner moved
  them), and `space m` has flash-only rows. `parity.tsv` is edited by
  hand: `classify.py`'s output had already drifted from the committed
  table (insert `C-a`/`C-b`/`C-e`, `g r` and others), so it was not
  regenerated.
- **Evidence:** the comment and CP tests press the new keys; 1899 tests
  pass.

## 174 — Terminal panes and tabs in zellij's keys on Alt; `C-\` leaves a terminal

- **Date:** 2026-12-02 (owner: "add terminal multiplexer like tmux …
  with zellij like shortcuts … a terminal in same tab and also a new tab
  with terminal … change through tabs (using space b) … change from
  insert to normal mode in terminal using c-\").
- **Decision:**
  - **A tab is a buffer.** Flash has no tab pages; `space b` lists
    buffers, so a "terminal tab" is a listed terminal buffer shown in the
    focused tile, and a "terminal in the same tab" is a terminal in a new
    tile (split). The terminal plugin does both on the plugin API.
  - **Keys, zellij's prefixes on Alt as one-shot sequences** (normal
    and terminal modes; owner, the same day: "make all this terminal
    shortcuts like alt p n alt t … instead of control … for normal mode
    keep it c-\"): `A-p n/d/r/x/h/j/k/l` (pane: new, down, right,
    close, focus), `A-t n/x/h/l` (tab: new, close, previous/next buffer),
    `A-h/j/k/l` focus, `A-n` a new pane in terminal mode only. `A-p x`
    closes the tile (a shell ends with its last pane); `A-t x` closes
    the shell but keeps its tile, showing the previous buffer (found in
    the manual run: closing a tab in a split collapsed the split) (in normal
    mode it is Helix's unimplemented `select_next_sibling`). zellij's
    modes are sticky; a sequence was chosen so nothing else changes, and
    a lone `A-p`/`A-t` in a shell still reaches it (abandoned-sequence
    rule, after the plugin's 200 ms timeout or with the next key) instead
    of being swallowed as zellij does without lock mode *(call)*. On
    Alt, shells keep their `C-p` (history) and `C-t` (fzf) at once, and
    Flash runs inside zellij without clashing with its Ctrl modes; normal
    mode's `A-p` is Helix's unimplemented `select_prev_sibling` (parity
    row stays "unbound"; a user binding wins).
  - **`C-\` leaves the terminal mode** (core `[keys.terminal]`, beside
    `esc esc`), and `C-4`: crossterm reads the legacy byte 0x1c as `C-4`
    (as 0x1f is `C-7`, DECISIONS 162).
  - **A plugin's pane that takes the focus in normal mode enters the
    terminal mode** (zellij's panes always take keys; Snacks' terminal
    has `auto_insert`). `C-\` keeps normal mode until the focus leaves.
  - **Core/API additions:** `ed:terminal{listed}`; `ed:show(buf,
    {target = here|split|vsplit|auto})` (own buffers only; `auto` splits
    beside when the tile is wider than twice its height, a cell being
    about twice as tall as wide); the `view-focused` event (kind
    `view-focus`, not in `all`, queued only when subscribed).
  - **Fixes found on the way:** `g n` / `g p` showed a plugin's
    unlisted buffers (a panel's, the dock terminal's) in a tile; they
    now skip them, as the buffer picker does. A listed scratch buffer
    with no view is in the buffer picker. Closing the only tile's buffer
    while a panel had the focus left no tile at all (and a refocus could
    pick a panel's pane to show as a tile): a hidden non-panel view
    fills the screen again.
  - **Per-plugin terminal cap 8 → 16** (32 in all unchanged): the dock,
    lazygit and panes/tabs share one plugin.
- **Why:** the owner's tmux/zellij workflow inside the editor, with the
  least new surface: the terminals, the tiling and the buffer list all
  existed; only showing a plugin buffer in a tile and hearing focus
  changes were missing.
- **Evidence:** core tests in `terminal_tests.rs` (`C-\`, show/split/
  auto, buffer picker, `g n`, refocus, focus events; the `g n` and
  refocus tests fail without their fixes), API tests for `ed:show` and
  `view-focus`, and bundled-plugin tests with real shells (tabs, panes,
  Alt focus, close, exit). A stress test opens and closes 150 shells
  (tabs, panes, exits): views, buffers, live PTYs and tiles return to
  the baseline, the plugin VM grows under 64 KiB, and no thread is left.
- **Later the same day (owner: "alt p x not working" in the GUI; "also
  alt t … check if everything works"; "switch … panes using c-{h,j,k,l}";
  "even in insert mode … those shortcuts work"):**
  - **Why `A-p x` failed from a shell:** the plugin set
    `sequence-timeout-ms` = 200 on its panes for the lone `esc`, so a
    person's pause between `A-p` and `x` sent `A-p` to the shell; and
    with Alt still held the second key is `A-x`, which was unbound.
    Now the core's new option **`terminal-esc-timeout-ms`** (200) times
    only a pending `esc` in the terminal mode; every other sequence
    there keeps `sequence-timeout-ms` (1000), and the plugin sets no
    timeout. Each `A-p X` / `A-t X` is also bound as `A-p A-X`.
  - **`C-h/j/k/l` move between panes** in normal and terminal modes
    (vim-tmux-navigator's keys; free in Helix's normal mode). In a shell
    they take `C-l`/`C-k` *(call; the owner asked for them there)*. Not in
    insert mode, where `C-h/j/k` already edit.
  - **The Alt keys in insert mode too** (all 41 of them).
  - **Focus after a close:** the core focused the first tile; now the
    tile before the closed one in tiling order, the last for the first
    (Helix's `Tree::prev`), so closing a pane focuses its neighbour (the
    manual run: after closing a lower-right pane the focus jumped to the
    left file, and the next `A-t n` replaced the file).
  - **Evidence:** core tests for the esc-only timeout, the option and
    the focus order; plugin tests for held Alt, a 600 ms pause from a
    shell, every `A-t` key, `C-h/j/k/l`, and insert mode.

## 175 — A review of 169–174 before committing them

The owner asked for a rigorous review, fixes, then a commit and push
(2026-12-02). The review read the uncommitted diff (DECISIONS 169–174)
and found five things. Each was checked against the code: four were
real and are fixed test-first (each test failed first), one is a
trade-off and is documented.

- **A relative document's server got the wrong path around `:cd`
  (170).** `apply_lsp` sent the document's path as typed (`src/a.rs`).
  The LSP client made it absolute against the *process's* directory,
  which a `:cd` finishing on the I/O worker may already have moved. Now
  it sends `self.absolute(path)`, against the editor's own directory.
  That also fixes the second finding: after `:cd` anchored the
  document's path, the stored attachment path (relative) no longer
  matched, so the next `:set` or an edit near the top reattached the
  document. Diagnostics were cleared, a completion popup closed and its
  call was dropped. Both paths are now the same absolute one. Test:
  `a_relative_document_attaches_by_the_editors_directory_and_cd_keeps_it_attached`.
- **rustfmt fell back to 2021 after `:cd` into a member crate (171).**
  The edition walk stops at the start directory, which follows `:cd`,
  so a member's `edition.workspace = true` never reached the root.
  2021 then rejects let chains. An inherited edition that is out of
  reach is now taken as the newest (2024), which parses older
  editions' code. The prefix check also handles a start directory of
  `/` (after `:cd /`), where `start .. "/"` was `//`. Test:
  `rustfmt_after_cd_into_a_member_crate_does_not_fall_back_to_2021`.
- **`A-t x` with nothing else for the tile to show (174).** The tab's
  shell was closed under the last view, which left an editor with no
  view and no quit. Now `A-t x` checks whether `goto-previous-buffer`
  changed the focused tile's buffer. If it did not, it closes as `A-p x`
  does (on the last view, Flash quits). The reviewer's exact case (no
  file, `A-p r`, `A-t x`) did not reproduce: the `[scratch]` buffer is
  shown and the split stays. Test:
  `alt_t_x_on_the_only_buffer_closes_like_a_pane_and_never_leaves_no_view`.
- **Kept, documented: Alt keys in insert mode vs a fast `esc`.**
  Without the kitty keyboard protocol (and in tmux within
  `escape-time`, 500 ms by default), `esc` followed quickly by `j` is
  read as `A-j`. In insert mode that now moves to another pane instead
  of going down a line in normal mode. The owner asked for these keys
  in insert mode. The remedy is the terminal's: `set -sg escape-time
  10` in tmux, or a terminal with the kitty protocol (the GUI has no
  such ambiguity).

## 176 — Stage 14 as built: Emacs-class plugins and the gaps they closed

- **Date:** 2026-12-03 (owner request; report `docs/stages/stage-14.md`;
  the audit `docs/reference/emacs-parity.md`).
- **Decision:**
  - **Four bundled plugins on the existing API,** each with no default
    grants (the owner's rule):
    - agent (`space a`);
    - agent-files (`space A`);
    - notes (`space n`);
    - mail (`space m`).
  - **External programs stand in for the network.**
    - The agent drives Claude Code's stream-json and pi's RPC mode, and
      accepts any plugin as a backend through a service and events.
    - Mail goes through notmuch and a sendmail-compatible program, as
      Emacs's notmuch.el does.
    - Stage 14 was built on 13c, before 13d's `ed:http`; the plugins do
      not use it yet.
  - **What the plugins needed went into the platform:**
    - `reload` (revert-buffer), and `ed:append`;
    - the `time` and `base64` libraries (time through `jiff` 0.2, as
      the local time zone cannot be read without unsafe);
    - `ed:data_dir` (no grant needed; made only when used; programs may
      run there);
    - `ed:off`, `ed:refresh_segments`, `ed:input(prompt, default)`;
    - `:lua` (the user's only).
  - **Events reach hooks at the end of each resume, not at the next key.**
    Stage 13e made the same change on main (`resume_due` flushes when a
    timer, job callback, watch or task ran); the merge keeps 13e's.
  - **A script's hook gets only the kinds it named.** The Luau adapter
    filters; the core's whole-batch delivery (DECISIONS 031) stays for
    native subscribers.
  - **Process output is handled in two steps.** Job callbacks stay under
    the hook budget, so a plugin queues output there and handles it in
    `ed:after(0, fn)` (the agent does).
  - **Not built, and listed with where each would come from:**
    conceal and inline text, completion sources, idle timers, a
    debugger. (Network, watching, a terminal and runtime themes came in
    13d.)
  - **Merged onto main by replaying its own commits** (2026-12-03), not
    by merging the branch: main already held 13c as rewritten commits.
    - **Mail moved to `space i`** (inbox; `space I` composes): main's CP
      plugin holds `space m` as a prefix.
    - **This entry is 176:** it was 168 on main, where the last was
      166; stage-13e's 167–175 were merged in first (2026-12-03), so
      it was renumbered after them.
    - **notes' `g f` off a link** now does the editor's own `goto-file`
      as the user. On the 13c base the pass-through ran as notes, with
      notes' grants, and was refused ("plugin notes may not open files");
      its test had expected nothing to open. 13e's review (`c362506`)
      made `run_beneath` run as the caller.

## 177 — The performance patch, reviewed: parallel but in walk order; rio-vt kept; no native builds

- **Date:** 2026-12-03 (owner: "resolve these issues", after the cloud
  session applied the patch as `fb3e43f`; report: `docs/stages/stage-14.md`,
  "Review round 5").
- **Decision:**
  - **Global search and the file picker run in parallel but list in the
    sequential walk's order** (each directory by name, depth first), as
    before the patch.
    - Search: `ignore`'s parallel walk, sorted (`walk::sort_as_walked`),
      then searched four files at a time on up to 12 threads; each
      chunk's results are handed over only after every earlier chunk's.
      The same results come in the same order every time, and the
      100,000 cut keeps the first. At most 65,536 results wait.
    - File picker: the walk is gathered for up to 200 ms, sorted, then
      listed. A longer walk (some 250,000 files here) lists its first
      part sorted and the rest as found.
  - **rio-vt replaces alacritty_terminal**, reversing DECISIONS 162's
    choice now that it is measured: the same 64 MB of coloured output
    drawn 13% faster with 2.6× fewer refreshes, and no feature lost
    (Flash never kept scrollback).
  - **No `target-cpu=native`:** builds are portable again; the native
    build measured no faster.
- **Alternatives considered:**
  - The patch as it was (unordered): fastest (search 194 ms against
    315 ms on 84,000 files), but a list that reorders itself and an
    arbitrary cut are not worth 120 ms.
  - A sequential sorted walk feeding the search threads: in order and
    streaming from the first file, but the walk slowed to 400+ ms with
    eleven threads reading beside it.
  - Re-sorting the picker's items in the core as they come: items are
    referred to by index (rows, selection, matches), so it would touch
    the picker's core.
- **Cost:** the first search result waits for the walk (84 ms for
  84,000 files, against 7 ms before the patch; the whole search is still
  5× faster than before it). The file list's first part comes after up
  to 200 ms on a very large tree.
- **Reopen if:** a search's first result is felt to come late in a large
  tree (then stream the sorted walk's files as they are sorted per
  directory), or the 200 ms gathering shows as a blank picker.

## 178 — Editable copies of the bundled plugins in the plugin folder

- **Date:** 2026-12-03 (owner: "add all plugins to a folder so i can
  later change them as i want"; the owner chose this option, with the
  default grants kept).
- **Decision:** `$XDG_CONFIG_HOME/flash/plugins/<name>/` (else
  `~/.config/flash/plugins/<name>/`) replaces bundled plugin `<name>`:
  - **lazy as before:** its manifest's commands, keys, events and
    overrides make the stub; no VM until it is used;
  - **its default grants kept:** it is loaded as the bundled plugin
    (source `bundled:<name>`). This changes design §1/§2's rule that only
    compiled-in code gets defaults: the owner edits these files and
    chose to keep them; `allow = []` in `config.toml` still revokes;
  - **files read at load:** an edit shows on the next start or
    `:plugin-reload <name>` (which reads the folder again);
  - **a broken copy** is reported and the compiled-in plugin is used;
  - **`flash --export-plugins`** writes the copies from the compiled-in
    packages, not from `plugins/` in the repository: `trouble` shares
    `todo`'s `scan.luau`, which its directory does not hold. A plugin
    with a directory there already is kept, so edits are never
    overwritten;
  - tests and the pty tests see no folder (none is set; the pty tests
    point `XDG_CONFIG_HOME` nowhere).
- **Alternatives:** loading copies from `init.luau` with
  `ed:load_plugin` (works today, but loads every one at start and drops
  the defaults); copies without defaults (the grants then written into
  `config.toml`). The owner chose the first option offered.
- **Reopen if:** the folder copies should be fingerprinted apart from
  the compiled-in ones in traces (today both record `bundled:<name>`
  with the files' hash, so a replay with other files warns).

## 179 — `f t F T` go on finding, their char lit (flash.nvim char mode, selection first)

- **Date:** 2026-12-03 (owner: "start changing f F t T to flash style
  with selection first instead").
- **Decision:** after a find takes its char (DECISIONS 072, unchanged),
  the editor keeps it going (`editor/char_flash.rs`):
  - **lit:** every occurrence of the char on the lines on screen is a
    marker in the built-in `find-char` namespace, drawn in
    `ui.find-char`, so the terminal and the GUI draw it as any
    decoration. The marks are remade when the view scrolls;
  - **its key finds again:** the find's own letter, lower case, goes to
    the next occurrence and upper case to the one before (so after
    `F x`, `F` goes on backward and `f` turns forward; the same for
    `t`/`T`). Each hop is the find itself with count 1, so it selects
    from the cursor to the char (Helix's selection first), or extends in
    select mode, and `A-.` repeats the last hop;
  - **anything else ends it:** any other key (it then acts as usual, so
    `;` still collapses), an edit, a new selection, a mode or focus
    change, or a prompt. Its marks go at the end of that event;
  - **owned as a pending key is:** the same pane, document, mode,
    revision and selection version as after the last hop; a key in the
    middle of a sequence (`g f`) is the keymap's.
  - A find bound to a key that is not a letter (`A-f` is one, by its
    modifier) has no key to go on with: it lights nothing.
- **Alternatives:** flash.nvim's jump labels on each occurrence (labels
  already exist as `g w`, Stage 11b-2, and Helix-style finds count the
  whole document, not the screen); taking `;` and `,` to repeat, as Vim
  does (they collapse and flip the selection in Helix).
- **Reopen if:** a find should light the whole document, or label its
  occurrences, or the hop should skip an occurrence the cursor already
  sits against in a way Helix's find does not.
