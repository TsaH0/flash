# Stage 11a — Keymap correctness and line numbers

Status: **approved by the owner, 2026-11-21**, at `32913cd` (owner's run:
723 passed, 0 failed, 4 ignored). Branch `stage-11a` (from `stage-10b`,
with `stage-10b` merged in).

- Design: `docs/superpowers/specs/2026-11-21-stage-11a-design.md`
  (owner reviewed and approved, 2026-11-21).
- Plan: `docs/superpowers/plans/2026-11-21-stage-11a-keymap-line-numbers.md`
  (approved with corrections, 2026-11-21).
- Executed by the implementer in this session, without delegation, as
  the owner asked.

## Commits

| Task | Commit | What |
|---|---|---|
| T1 | `df60c57` | Focus changes in one place (`focus_to`) |
| T2 | `d367c3c` | The word scanner, ported from Helix 25.07.1 (MPL-2.0); new dependency `unicode-general-category` 1.1.0 |
| T3 | `ebbf634` | `w b e W B E` in normal and extend mode; insert word keys on insertion boundaries |
| T4 | `ee17a6d` | The line-number gutter: one text width in the core, painted from its labels |
| R1 | `2c63c6e` | Owner's review: word keys align the selection to graphemes before they scan |
| R2 | `1516f2b` | Owner's review: a view's gutter is resolved once per frame, not per row |

## What changed for the user

- **Word keys** are Helix 25.07.1's, in normal and extend mode, now
  including `e`, `W`, `B` and `E`.
  - Normal: `w` on `a` in `a b` selects `a `, where it used to select the
    space.
  - Extend: the anchor stays, so `w` on `a+b` gives `a+`.
  - Insert: `C-left`/`C-right` stop at insertion points.
  - Old keymaps that bind `select-next-word` or `select-previous-word`
    still load.
- **Focus:** switching panes, splitting, opening a view or closing one
  drops a half-typed key sequence and the count. Focusing the same pane
  keeps them. A key after a prefix that moved the focus is read in the
  new pane.
- **Line numbers:** `:set line-numbers absolute` or `relative`. The
  gutter is hidden in a pane with fewer than 8 text columns left, and the
  empty row after a final newline has no number.

## Design notes

**The word scanner** (`motion/word.rs`) follows Helix's `word_move` and
`range_to_target` structure line for line.
- **Units:** steps are graphemes, offsets are bytes, and each cluster gets
  its first char's category.
- **Correctness:** the design's endpoint tables come from a direct port of
  Helix's code, and the tests assert every row by API and by keys. A
  property test compares the scanner with a naive port over the whole
  string's graphemes at 4096 cases.
- **Cost:** O(graphemes crossed · log n). It allocates only when a
  cluster spans rope chunks (the `Cow` of `Text::graphemes`).
- **Deviations from Helix**, both deliberate:
  - Clusters are categorised whole, so a combining mark never splits a
    word.
  - Only `\n` and `\r` are line endings (Flash's line model).
- **Insertion points** use the same word-start test between adjacent
  graphemes.

**The gutter.** `View::geometry(doc)` is a pure function of the option,
the document's file-line count (O(log n)) and the view's width.
- **One width:** every width reader uses its text width (layout wrapping,
  scrolling, syntax windows, the syntax key, the renderer, the terminal
  cursor), so they cannot disagree, and nothing is stored that could go
  stale.
- **Sibling panes:** they follow an edit or undo through the existing
  `sync_visible`, which re-scrolls every visible view whose layout is
  behind its document.

## Tests (by the design's sections)

| Area | Tests |
|---|---|
| Focus (§4.3) | `editor::focus_tests` (7): prefix and count across panes; split, open view and close; the last pane closing; the same pane keeping prefix and count (a count-sensitive `z j`); a prefix that moves focus; a trailing key starting a sequence in the new pane |
| Word scanner (§4.2) | `motion::word_tests`: every normal and insert row, the categories (`.`, `+`, `$`, emoji, CRLF, combining), `9w` → `(6, 8)`, the emoji motion, and the property test against the reference |
| Word keys (§4.2) | `editor::word_keys_tests`: every normal row (selection and text after `d`), every extend row, every insert row, merging cursors, the key table, the old names |
| Gutter (§4.1, §5) | `editor::geometry_tests` (10): the cutoff both ways by resize and by split; the owner's 12-column 999 → 1,000 → undo test (text width 8 → 12 → 8); sibling panes by edit and undo; wrap at the text width; wide graphemes at 8; tabs at 8; the syntax key on a gutter toggle with wrap off; the label rules; `off`. Plus `flash-term` render tests (5): absolute and relative gutters, wrapped continuation rows, the empty document, the cursor offset, the hidden gutter |
| Review Focus | 1: `wide_graphemes_at_the_minimum_width`. 2: `merging_cursors_keep_the_primary`. 3: `a_count_past_the_last_word_stops_at_the_end`. 4: `an_empty_document_shows_1_in_a_2_column_gutter`. 5: `tabs_scroll_at_the_text_width` |

Existing tests that stated the replaced word rule were updated, not
weakened:
- the config test's `w` is now `move-next-word-start`;
- the mode test's `2 b` gives `(4, 0)`, as Helix does;
- `word_forward`'s `a\r\nb` stops at the line's end (1).

Stage 10b #15a's cluster test failed against the new insertion-boundary
motion and is fixed: from inside a cluster, the scan starts at the
cluster's edge.

## Commands and results (2026-11-21)

Machine: 13th Gen Intel Core i7-1355U.

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`
  and `git diff --check ef0f43a HEAD`: clean.
- `cargo test --offline --workspace --no-fail-fast`: 719 passed, 0
  failed, 4 ignored.
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --lib`:
  549 of 549 (86 s).
- Interactive pty, release, on the 1 MB fixture as Rust (80×24; 500 keys
  5 ms apart, insert mode), three runs each, alternating
  (`bench/results/stage-11a-interactive.jsonl`):

| line-numbers | key p50 / p99 / max (µs) | frame cells p50 |
|---|---|---|
| off | 107 / 204 / 301; 81 / 273 / 431; 89 / 243 / 350 | 5 |
| relative | 110 / 251 / 290; 116 / 270 / 367; 103 / 251 / 329 | 35 |

  Stage 10's baseline was 81–136 / 203–223 µs. Relative numbers repaint
  the gutter when the cursor's line changes. That costs about 30 more
  cells per frame and stays far inside the 2 ms target.

## The owner's review (2026-11-21)

The owner held approval for one regression and suggested one
optimisation. Both are done.

- **R1 (P2).** A regex search can leave a selection that ends inside a
  cluster: searching `a` in a decomposed `á`. `w` then kept that
  interior offset, so `d` removed the accent and the space, leaving
  `ab`. The pre-11a code went through the cursor grapheme and did not
  split it.
  - Fix: `word_move` aligns its range first. `motion::word::align` widens
    the ends outward to cluster boundaries, keeps the direction, and
    moves a point to its cluster's start. `word_key` aligns before
    `put_cursor` too.
  - Result: after the search, `w` selects the whole `á` and the space
    (Helix's `w` on `a b`), and `d` leaves `b`.
  - Tests: the key-driven search, `w`, `d` case (before: `(1, 4)`, then
    `ab`); extend mode and an end inside a CRLF (both already held, kept
    as guards); `align`'s unit test.
- **R2 (follow-up).** `row_label` worked out the geometry, the file-line
  count and the cursor's line again for every numbered row.
  - Fix: `Editor::gutter(view)` resolves them once into a `Gutter`, whose
    `label(line, row)` is arithmetic. `row_label` delegates to it, so the
    numbering rules stay in the core. The renderer resolves the gutter
    once per view per frame.
  - Tests: no change in behaviour; the label and render tests are
    unchanged and pass.
  - Measured with relative numbers, three runs: key p99 217 / 243 / 243
    µs, against 251 / 270 / 251 before. The frame's layout stage p50 is
    66–72 µs; an earlier probe run measured 102 µs, but the earlier timed
    runs did not record that stage.

## Review

- **Final review:** a self-review of the whole branch. The owner asked
  for no delegation, so there was no fresh reviewer, which is weaker than
  an independent one; the owner decides whether that is enough. No
  critical or important findings.
- **Deferred minors (the owner agreed not to block on them):**
  - The word keys align the range twice: `word_key` before `put_cursor`,
    and `word_move` again (owner, at approval; left for later).
  - `draw_label` formats a short `String` per numbered row per frame.
  - Gutter rows with a label are written twice per frame (blank, then the
    label); cell diffing keeps the output unchanged.
- **Rulings made during execution** (the plan ledger):
  - Two focus tests passed before the change: the keymap's pending state
    is global and both panes were in the same mode. They are kept as
    guards. The trailing-key test does fail without the focus
    re-resolve, which was checked by removing it.
  - Line endings for word categories are `\n` and `\r` only.
  - The property test tries three anchors per head (`word_move` reads
    the anchor only through `anchor < head`); every pair took about 16
    minutes in debug.
  - The cursor-merge test passed before the change and is kept as a
    guard.
  - The gutter-toggle syntax test needs a view over 256 columns, because
    with wrap off only there do syntax windows depend on the width. It
    was checked to fail without the geometry in the key.
  - The sibling-pane test asserts no syntax job, because the edit queues
    one anyway.
  - The default `ui.linenr.selected` is bold. The render tests use
    reverse, which the test screen can see.

## Known limitations

- `j`/`k` still move by file lines; 11b gives them Helix's meaning.
- Flash declares no licence of its own. `motion/word.rs` and its test
  reference are MPL 2.0, as the Helix code they port requires.
- The 1.85 build minimum is still not compiled here (DECISIONS 053). The
  new dependency declares no minimum and builds on the installed stable
  toolchain.

## Next stage

11b: Helix's default keymap, starting with the parity table pinned to
Helix 25.07.1.
