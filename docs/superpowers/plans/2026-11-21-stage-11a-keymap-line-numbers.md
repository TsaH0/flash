# Stage 11a: keymap correctness and line numbers — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Helix 25.07.1's word motions in normal, extend and insert mode
from one grapheme-aware scanner; focus changes that never leak a pending
key sequence; and a `line-numbers` gutter that layout, scrolling, syntax
windows, cursor placement and rendering all agree on.

**Architecture:** A new MPL-2.0 file `motion/word.rs` ports Helix's word
scanner to graphemes over the rope. Editor commands build normal, extend
and insert selections from its results. One private `Editor::focus_to`
owns every focus change. A pure `View::geometry` gives the gutter and text
width from the option, the document's line count and the view width;
every width reader uses it, and the renderer only paints the labels the
core gives.

**Tech Stack:** Rust (workspace minimum 1.85, DECISIONS 053), crop rope
(vendored), `unicode-segmentation`; new: `unicode-general-category`
1.1.0 (owner approved, option A, 2026-11-21).

**Owner approval (2026-11-21):** approved with the corrections now
applied:
- `focus_to(Option<ViewId>)`;
- a count-sensitive same-pane test;
- the `9w` and emoji expected ranges;
- the MPL notice on the reference;
- the gutter landing as one task;
- `select-next-word` and `select-previous-word` kept as aliases.

Executed in this session by the implementer (no delegation).

**Spec:** `docs/superpowers/specs/2026-11-21-stage-11a-design.md` (owner
reviewed, 2026-11-21). Read it with this plan; the endpoint tables in its
§4.2 are the word tests' expected values.

## Global Constraints

- Branch `stage-11a`; one local commit per task (D2). Never push.
- No key handling in Rust: bindings change only in
  `crates/flash-core/src/editor/default-config.toml` (PLAN 2.11).
- Every key change has a test and a DECISIONS entry.
- `flash-core` does no I/O. One cursor's motion allocates nothing.
- Every task ends with these passing:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings` (no
    `#[allow]` added to pass it)
  - `cargo test --workspace`
- The Helix reference is tag `25.07.1`, commit
  `a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b`.
- Gutter: `gutter = digits(N) + 1`. It is shown only if
  `line-numbers != off` and `view.width >= gutter + 8`.
  `MIN_TEXT_WIDTH = 8`.
- N = file lines: `line_count() - 1` if the text ends with `\n`, else
  `line_count()`. The synthetic last row is blank and uncounted.

## Review Focus

1. Wide characters at the cutoff: with the gutter shown at exactly 8
   text columns and wrap on, a line of double-width graphemes wraps 4
   per row, with no empty or zero-width rows. Test in Task 4.
2. Several cursors whose word motions meet merge into one range, and the
   primary survives (PLAN 2.5). Test in Task 3.
3. A count larger than the words left (`9w` two words before the end)
   stops at the end, unchanged after that. Test in Task 2.
4. An empty document with `line-numbers = absolute` shows `1` in a
   2-column gutter, and the synthetic row never appears for it. Test in
   Task 4.
5. A tab-indented line at text width 8 with wrap off: `l` along it keeps
   the cursor on screen (horizontal scroll uses the text width). Test in
   Task 4.

## Decision before Task 2 (owner): **A, approved 2026-11-21**

Helix's categories use `unicode-general-category`
(`Punctuation` = the punctuation categories plus Sm, Sc and Sk; other
non-word, non-space chars such as emoji are `Unknown`). Version 1.1.0 is
in the local cargo cache:
- Apache-2.0, Unicode 16.0;
- no dependencies, no `unsafe`;
- its `build.rs` only generates a lookup table into `OUT_DIR`.

- **(A, recommended)** Add it to `flash-core`: exact Helix categories.
- **(B)** No dependency: merge `Unknown` into `Punctuation`. Text mixing,
  say, `.` and an emoji then has no boundary between them, unlike Helix.
  That goes in 11b's parity table as a deviation.

Task 2 is written for (A). Under (B), `category()` returns `Punctuation`
for what (A) calls `Unknown`, and the test row marked *(A)* is dropped.

---

### Task 1: Focus changes in one place

**Files:**
- Modify: `crates/flash-core/src/editor/mod.rs` (`open_view` ~464,
  `set_focus` ~518, `split` ~580, `refocus` ~1344, `key` ~974-1030)
- Create: `crates/flash-core/src/editor/test_keys.rs` (`#[cfg(test)]`; move
  `press` from `lsp_calls_tests.rs` here as `pub(crate) fn press(ed: &mut
  Editor, keys: &str) -> Effects`, and use it from `lsp_calls_tests.rs`)
- Test: `crates/flash-core/src/editor/focus_tests.rs` (new, `#[cfg(test)]`)

**Interfaces:**
- Produces: `fn focus_to(&mut self, view: Option<ViewId>)` (private):
  sets `self.focus`. If the focus changes, including to `None` when the
  last pane closes, it calls `self.keymap.cancel()` and sets
  `self.count = None`. It is the only writer of `self.focus`.

- [ ] **Step 1: Write the failing tests** in `focus_tests.rs`. Two
  `vsplit` panes on `"a\nb\nc\nd\n"`:
  - `a_pending_prefix_does_not_cross_panes`: `press g`,
    `set_focus(other)`, `press e`. The new pane's selection is the same
    as before `e` alone would leave it, not `g e`'s (end of document).
  - `a_count_does_not_cross_panes`: `press 3`, focus the other pane,
    `press j`. The head moved 1 line.
  - `split_open_view_and_refocus_clear_the_prefix`: `press g` then each
    of `command_line("vsplit")`, `open_view(doc)`, and closing the
    focused view. Each time, then `press e`, `e` acts alone.
  - `closing_the_last_pane_clears_pending_input`: `press 3`, `press g`,
    close the only view (focus `None`). `keymap().pending()` is empty and
    the count is gone. Then `open_view(doc)` and `press j`: the head
    moves one line.
  - `focusing_the_same_pane_keeps_prefix_and_count`: user config
    `[keys.normal] "z j" = "move-down"` (count-sensitive). `press 3`,
    `press z`, `set_focus(same)`, `press j`. The head moved 3 lines.
  - `a_prefix_that_moves_focus_resolves_the_key_in_the_new_pane`: user
    config `[keys.normal] "x" = "next-tile"`, `"x y" = "collapse"`.
    `press x`, `press j`: `next-tile` ran, and `j` moved the new pane's
    head one line.
  - `a_trailing_key_starts_a_sequence_in_the_new_pane`: the same config.
    `press x`, `press g`: focus moved and `g` is pending there (the
    `Effects.pending` flag). Then `press e`: `g e` ran in the new pane.
- [ ] **Step 2: Run** `cargo test -p flash-core --lib focus_tests`.
  Expected: the cross-pane and moved-focus tests FAIL; the same-pane test
  passes.
- [ ] **Step 3: Implement** `focus_to`, and route the four call sites
  through it. In `key()`, after `resolved.first` runs, resolve the
  trailing key again (`keymap.cancel()` and `feed`) when the input mode
  *or* `self.focus` changed. The completion-layer branch does the same
  when the list closed (it already does for that case, S8). The sequence
  timeout is read from the view the key is resolved in (`key()` reads it
  once at the top today; read it again after the focus changes).
- [ ] **Step 4: Run** `cargo test -p flash-core --lib` (all pass,
  including `a_completion_chord_not_continued_runs_its_prefix_first`).
- [ ] **Step 5: Commit** `11a T1: a focus change clears the pending keys and the count`.

### Task 2: The word scanner (`motion/word.rs`)

**Files:**
- Create: `crates/flash-core/src/motion/word.rs`. It opens with the MPL
  Exhibit A notice, then a line naming the source: helix-editor/helix
  25.07.1, `a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b`,
  `helix-core/src/movement.rs` and `helix-core/src/chars.rs`.
- Create: `LICENSES/MPL-2.0.txt` (the MPL 2.0 text, from
  https://www.mozilla.org/media/MPL/2.0/index.txt)
- Create: `crates/flash-core/src/motion/word_reference.rs` (`#[cfg(test)]`)
- Create: `crates/flash-core/src/motion/word_tests.rs` (`#[cfg(test)]`)
- Modify: `crates/flash-core/src/motion/mod.rs` (`pub mod word;`),
  `crates/flash-core/Cargo.toml` and the workspace `Cargo.toml`
  (`unicode-general-category = "1.1.0"`)

**Interfaces:**
- Produces:
  - `pub enum WordTarget { NextWordStart, PrevWordStart, NextWordEnd, NextLongWordStart, PrevLongWordStart, NextLongWordEnd }`
  - `pub fn word_move(text: &Text, range: Range, target: WordTarget, count: usize) -> Result<Range, TextError>`:
    Helix `word_move` plus `range_to_target`. Units are graphemes,
    offsets are bytes. A grapheme's category is its first char's.
    `Eol` covers `\n`, `\r\n` and `\r`.
  - `pub fn word_start_after(text: &Text, pos: usize, long: bool) -> Result<usize, TextError>`
    and `pub fn word_start_before(...)`: insertion boundaries (design
    §4.2, insert mode). A word start is `q` where
    `reached_target(NextWordStart or NextLongWordStart)` holds between
    the graphemes before and after `q`, plus the text's start and end.
  - `pub(crate) enum Category { Eol, Whitespace, Word, Punctuation, Unknown }`
    and `pub(crate) fn category(grapheme: &str) -> Category`.

- [ ] **Step 1: Write the failing tests** in `word_tests.rs`:
  - `normal_mode_endpoints`: every row of design §4.2's normal-mode
    table, as `(text, start Range, [WordTarget…], [expected Range…])`,
    with the ASCII, `é`, `日本 語`, combining `e\u{301}` and CRLF rows.
    Example rows:
    ```rust
    case("a b", Range::new(0, 1), &[NextWordStart, NextWordStart], &[(0, 2), (2, 3)]);
    case("a+b", Range::new(0, 1), &[NextWordStart], &[(1, 2)]);
    case("x\n  \nfoo", Range::new(5, 6), &[PrevWordStart, PrevWordStart], &[(4, 2), (1, 0)]);
    case("ab\r\ncd", Range::new(0, 1), &[NextWordStart, NextWordStart], &[(0, 2), (4, 6)]);
    case("e\u{301} b", Range::new(0, 3), &[NextWordStart], &[(0, 4)]);
    ```
  - `insertion_boundaries`: every row of the insert-mode table, e.g.
    `foo.bar baz` from 0 gives `3, 4, 8, 11`, and back from 11 gives
    `8, 4, 3, 0`.
  - `a_count_past_the_last_word_stops_at_the_end` (Review Focus 3):
    `word_move("ab cd ef", (3,4), NextWordStart, 9)` ends `(6, 8)` (`ef`),
    and `word_move` of the result is unchanged.
  - `categories_follow_helix`: `category(".") == Punctuation`,
    `category("+") == Punctuation` (Sm), `category("😀") == Unknown`,
    `category("\r\n") == Eol`, `category("e\u{301}") == Word`. Also the
    motion: in `"a.😀b"`, `w` from `.` (1, 2) selects `😀` (2, 6), by the
    same boundary rule as `a+b`.
  - `word_reference.rs`: a naive port over `Vec<&str>` graphemes, with
    the Helix code's structure line for line. It copies Helix code, so it
    carries the same MPL notice and source line as `word.rs`. Proptest
    `scanner_matches_reference`: random texts from the existing
    `text_strategy(20)`, every grapheme-aligned start range, every
    target, counts 1..=3. Equal ranges, and every endpoint a grapheme
    boundary.
- [ ] **Step 2: Run** `cargo test -p flash-core --lib motion::word`.
  Expected: FAIL (module missing).
- [ ] **Step 3: Implement** `word.rs` following the Helix functions
  named above. The scanner walks graphemes forward and backward with
  `Text::graphemes` and allocates nothing. `word_start_after` and
  `word_start_before` reuse `category` and the reached test.
- [ ] **Step 4: Run** the step 2 command, then
  `PROPTEST_CASES=4096 cargo test --release -p flash-core --lib motion::word`.
  Both pass.
- [ ] **Step 5: Commit** `11a T2: the word scanner, ported from Helix 25.07.1 (MPL-2.0)`.
  Note the new dependency in the commit body.

### Task 3: Word commands and keys in normal, extend and insert mode

**Files:**
- Modify: `crates/flash-core/src/editor/builtin.rs`: new commands;
  `select-next-word` and `select-previous-word` become aliases; `word-left`
  and `word-right` become insertion-boundary motions.
- Modify: `crates/flash-core/src/editor/mode.rs`: remove `select_word`
  and `grapheme_class`.
- Modify: `crates/flash-core/src/motion/mod.rs`:
  `Motion::Word { count, direction }` now means insertion boundaries via
  `word_start_after/before`; remove the old `word`, `skip_class` and
  `Class`.
- Modify: `crates/flash-core/src/motion/reference.rs` (`word_naive` gets
  the insertion-boundary definition), `motion/proptests.rs`,
  `transaction/proptests.rs`, `benches/latency.rs` (keep compiling,
  same names).
- Modify: `crates/flash-core/src/editor/default-config.toml`
- Modify: `docs/DECISIONS.md` (069: the word engine, the command
  renames, and the Helix-parity cases of §6)
- Test: `crates/flash-core/src/editor/word_keys_tests.rs` (new)

**Interfaces:**
- Consumes: Task 2's `word_move`, `WordTarget`, `word_start_after`,
  `word_start_before`.
- Aliases (owner, 2026-11-21): `select-next-word` and
  `select-previous-word` stay as command names for `move-next-word-start`
  and `move-prev-word-start`, so existing user keymaps still load. The old
  scanner is deleted. Test: `the_old_command_names_still_load`, where a
  user config binding `w = "select-next-word"` loads without errors and
  `w` behaves as `move-next-word-start`.
- Produces: commands `move-next-word-start`, `move-prev-word-start`,
  `move-next-word-end`, `move-next-long-word-start`,
  `move-prev-long-word-start` and `move-next-long-word-end`, plus the
  `extend-…` form of each. Bindings:
  - `[keys.normal]` `w b e W B E` → `move-…`
  - `[keys.extend]` the same keys → `extend-…`
  - insert `C-left`/`C-right`/`C-S-left`/`C-S-right` unchanged
    (`move-word-left`, …)

- [ ] **Step 1: Write the failing tests** in `word_keys_tests.rs`. They
  drive keys with `press` (Task 1) and check the selection as
  `(anchor, head)` and the text after `d`:
  - `normal_keys_match_the_table`: the normal-mode rows of design §4.2,
    driven by keys.
  - `extend_keys_match_the_extend_table`: every extend-mode row, e.g.
    `a+b`, block on `a`, `v w`: `(0, 2)`, then `d` leaves `b`.
  - `insert_ctrl_arrows_stop_at_insertion_boundaries`: every insert
    row, e.g. `a b`, `i`, `C-right` → point 2.
  - `merging_cursors_keep_the_primary` (Review Focus 2): cursors at 0
    and 1 in `abc def`, primary 1. After `w` there is one range `(0, 4)`,
    and it is the primary.
  - `keymap_binds_the_helix_word_keys`: `ed.keymap().bindings(NORMAL)`
    and `bindings(EXTEND)` map `w b e W B E` to the names above.
- [ ] **Step 2: Run** `cargo test -p flash-core --lib word_keys`.
  Expected: FAIL (unknown commands).
- [ ] **Step 3: Implement.**
  - Normal: `map_ranges(v, |t, r| word_move(t, r, target, count))`.
  - Extend: `put_cursor(t, r, cursor_grapheme(t, word_move(...))?)`. A
    new `pub(crate) fn put_cursor(text: &Text, r: Range, at: usize) ->
    Result<Range, TextError>` in `editor/mode.rs`, as Helix's
    `Range::put_cursor(extend = true)`, on graphemes.
  - Insert: the existing motion commands, through `Motion::Word`.
  - Update the keymap, delete the old code, and write DECISIONS 069.
- [ ] **Step 4: Run** `cargo test --workspace` and
  `PROPTEST_CASES=4096 cargo test --release -p flash-core --lib motion`.
  All pass.
- [ ] **Step 5: Commit** `11a T3: w b e W B E as Helix's in normal and extend mode; insert word keys on insertion boundaries`.

### Task 4: The `line-numbers` gutter, core and renderer together

*(Owner, 2026-11-21: no half-working gutter. The core's text width, the
labels and the renderer land in one commit, so the option never narrows
the layout without the renderer honouring it. Steps 1–3 below are the
core; 4a–4c are the former Task 5, done before the commit.)*

**Files:**
- Modify: `crates/flash-core/src/editor/options.rs`:
  `OptionId::LINE_NUMBERS = OptionId(12)`, `Choice(&["off", "absolute",
  "relative"])`, default `Choice(0)`, resolved per view;
  `ViewOptions.line_numbers: LineNumbers`.
- Modify: `crates/flash-core/src/editor/mod.rs`: `View::geometry`,
  `layout_config`, `scroll` (~1380); after a commit, undo/redo, option
  change, resize or split, re-scroll every view of the document whose
  geometry changed.
- Modify: `crates/flash-core/src/editor/syntax.rs`: `syntax_windows`'s
  `cols` (~440) becomes the text width; `syntax_key` hashes the
  `Geometry`.
- Test: `crates/flash-core/src/editor/geometry_tests.rs` (new)

**Interfaces:**
- Produces:
  - `pub enum LineNumbers { Off, Absolute, Relative }`
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)] pub struct Geometry { pub gutter: u16, pub text_width: u16 }`
  - `pub const MIN_TEXT_WIDTH: u16 = 8;`
  - `pub fn file_lines(text: &Text) -> usize` (N, per Global Constraints)
  - `impl View { pub fn geometry(&self, doc: &Document) -> Geometry }`
  - `Editor::geometry(view) -> Option<Geometry>` for the renderer

- [ ] **Step 1: Write the failing tests** in `geometry_tests.rs`:
  - `the_gutter_shows_at_gutter_plus_8_and_hides_below`: a 999-line
    document, `absolute`. Width 12 → `Geometry { gutter: 4, text_width:
    8 }`. Width 11 → `{0, 11}`. Back to 12 → `{4, 8}`. Both by
    `Event::Resize` and by a `vsplit` that narrows the pane.
  - `fixed_width_digit_growth_hides_and_restores_the_gutter` (the
    owner's test): pane fixed at 12 columns, 999 lines → `{4, 8}`.
    Insert a line → 1,000 lines → `{0, 12}`. `undo` → `{4, 8}`.
  - `sibling_panes_follow_999_to_1000_by_edit_and_undo`: two `vsplit`
    panes on one document, each 40 wide. Both change `gutter 4 → 5 → 4`.
    Each view's cursor stays on screen (head column within
    `[left, left + text_width)`). After the edit, a `Request::Syntax`
    asks for the bytes the narrower text area newly shows.
  - `the_synthetic_last_row_is_not_counted`: `file_lines("a\nb\n") ==
    2`, `file_lines("a\r\nb\r\n") == 2`, `file_lines("a\nb\r") == 2`,
    `file_lines("") == 1`.
  - `layout_wraps_at_the_text_width`: `soft-wrap` on, 20 columns, 3
    digits. Rows break at 16.
  - `wide_graphemes_at_the_minimum_width` (Review Focus 1): `日` × 9 at
    text width 8 with wrap gives rows of 4, 4 and 1 graphemes.
  - `tabs_scroll_at_the_text_width` (Review Focus 5): `\t` × 10 + `x`,
    tab width 4, text width 8, wrap off. `l` × 10 keeps `left <=
    column < left + 8`.
  - `a_gutter_toggle_queues_syntax_windows_with_wrap_off`: a long
    unwrapped line scrolled right. Toggling `line-numbers` queues a job
    for the newly shown bytes (the R2 key, now hashing `Geometry`).
- [ ] **Step 2: Run** `cargo test -p flash-core --lib geometry_tests`.
  Expected: FAIL.
- [ ] **Step 3: Implement** the option, `file_lines`, `Geometry`, and
  `View::geometry` as a pure function. Replace each `v.width` /
  `rect.width` text read (`layout_config`, `scroll`, `syntax_windows`)
  with `text_width`. Re-scroll every view of a document whose
  `Geometry` changed after the events listed under Files.
- [ ] **Step 4: Run** `cargo test -p flash-core --lib geometry_tests`.
  These pass. The renderer is not yet changed, so do not commit here;
  continue with 4a.

**Files:**
- Also modify: `crates/flash-core/src/editor/mod.rs` (`row_label`).
- Modify: `crates/flash-term/src/render.rs`: paint the gutter at
  `rect.x`, the text from `rect.x + gutter`, `cols` = text width (~303),
  and the terminal cursor's x (~254-275).
- Modify: `crates/flash-core/src/editor/default-config.toml`:
  `"ui.linenr" = {}` and `"ui.linenr.selected" = "bold"` under the
  theme. The default styles are my call; a theme overrides them.
- Modify: `docs/DECISIONS.md` (070: the gutter, the 8-column rule, the
  synthetic row, primary-only selected, labels per visual row).
- Test: `crates/flash-term/src/render/tests.rs`, and
  `crates/flash-core/src/editor/geometry_tests.rs`.

**Interfaces:**
- Consumes: this task's `Geometry`, `file_lines`, `LineNumbers` (steps 1–3).
- Produces: `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct
  Label { pub number: usize, pub current: bool }` and
  `Editor::row_label(&self, view: ViewId, line: usize, row: usize) ->
  Option<Label>`.

- [ ] **Step 4a: Write the failing tests:**
  - core `row_label_rules`:
    - `absolute`: line 0 → 1.
    - `relative`, cursor on line 5: line 3 → 2, line 5 → 6 with
      `current: true`.
    - `row > 0` → `None`.
    - The synthetic last row → `None`.
    - Cursor on the synthetic row of `"a\nb\n"`: line 1 → 1, line 2 →
      `None`.
  - render `draws_absolute_and_relative_gutters`: screen rows begin
    `"  1 "`, `"  2 "` (3 digits padded: 120 lines) for `absolute`.
    For `relative` with the cursor on line 3, the cursor row shows `"  4
    "` in `ui.linenr.selected`.
  - render `wrapped_continuation_rows_have_a_blank_gutter`, in both
    `absolute` and `relative` mode. In `relative` mode, with the cursor
    two file lines below a line that wraps to three rows, that line's
    first row shows `2` and its other rows are blank.
  - render `an_empty_document_shows_1_in_a_2_column_gutter` (Review
    Focus 4).
  - render `the_terminal_cursor_is_offset_by_the_gutter`: cursor x ==
    `gutter + column - left`.
  - render `a_hidden_gutter_draws_text_from_the_left_edge` (width 11,
    999 lines).
- [ ] **Step 4b: Run** `cargo test -p flash-term` and
  `cargo test -p flash-core --lib row_label`. Expected: FAIL.
- [ ] **Step 4c: Implement** `row_label`, and paint right-aligned numbers
  in `digits` columns plus one space, styled `ui.linenr` /
  `ui.linenr.selected`. Use the text width and offset everywhere the
  renderer used `rect.width` and `rect.x` for text.
- [ ] **Step 5: Run** `cargo test --workspace`; also
  `FLASH_PTY_EXT=rs cargo test --offline --release -p flash --test pty interactive_latency -- --ignored`
  with `line-numbers = relative` in the test config, three runs. Record
  p99 against stage-10.md's numbers.
- [ ] **Step 6: Commit** `11a T4: the line-number gutter: one text width in the core, painted from its labels`.

### Task 5: Stage gate and report

**Files:**
- Create: `docs/stages/stage-11a.md`
- Modify: `docs/STATUS.md`, `docs/PLAN.md` (mark 11a done)

- [ ] **Step 1: Run** the PLAN §3 gate:
  - fmt, clippy and `cargo test --workspace --no-fail-fast`
  - `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --lib`
  - `git diff --check`
  - Expected: all pass.
- [ ] **Step 2: Write `stage-11a.md`:**
  - status and commits
  - the design decisions, and the scanner's correctness argument
    (follows Helix's structure; property-tested against the reference)
  - each test, mapped to the design's tables and the Review Focus
  - commands and results, and the pty latency
  - known limitations: `j`/`k` still move by file lines until 11b; Flash
    has no licence of its own
  - the independent review: pending the owner's go-ahead
  - next stage: 11b
- [ ] **Step 3: Commit** `11a: report, decisions and status`. Then stop
  for the owner's approval.
