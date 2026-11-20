# Stage 11a design: keymap correctness and line numbers

Status: **revised after the owner's review of 2026-11-21**, for
approval (PLAN §5 Stage 11a). Nothing here is built yet. The
implementation plan follows approval. The owner's decisions in this
revision: follow Helix 25.07.1 in both word cases (§6); keep the 8-column
cutoff, the blank synthetic last row, and the primary-only
`ui.linenr.selected`.

## 1. Intent

The owner uses Flash daily and wants Helix muscle memory (Stage 11,
owner decisions of 2026-11-19). 11a fixes the ground that 11b's keymap
stands on:

- word motions that act exactly as Helix's do, in both modes;
- key sequences that never leak across panes;
- line numbers that the layout, scrolling, syntax windows, cursor
  placement and rendering all agree on.

Success means three things. The review's keymap cases behave as Helix
25.07.1 does, checked by where the cursor lands and by what `d` deletes.
A half-typed sequence or count never survives a focus change. Line
numbers in all three settings, with wrap on and off, never disagree with
the cursor or the text.

**Goals:** the items in PLAN 11a, with the owner's answers of 2026-11-21:
the 8-column rule, effective text width in the core, endpoints given in
graphemes and bytes, and focus changes in one place.

**Non-goals (11b):** the rest of Helix's keymap, the parity table,
`j`/`k` moving by visual rows, text objects, registers. **Non-goals
(later):** sub-word motions (Helix has no default key for them).

**Anti-goals:**
- a gutter that only the renderer knows about, so the layout and the
  screen disagree;
- a second word engine for some mode;
- a word rule that matches a hand-written expectation rather than
  Helix's (§6).

## 2. Constraints

- `flash-core` does no I/O and holds no keys in Rust (PLAN 2.11). New
  bindings go in `default-config.toml`.
- Every key change has a test and a DECISIONS entry. One commit per
  subtask on `stage-11a`, branched from `stage-10b` (D2).
- The word engine is grapheme-aware, as PLAN 11a requires. Helix
  classifies single chars, so a combining mark is a boundary there. This
  is the only intended difference from Helix's word rule (§4.2).
- The hot paths stay allocation-free: one cursor's motion allocates
  nothing (DECISIONS 012/013), and the gutter is computed, not stored per
  frame.

## 3. Approaches (chosen with the owner, 2026-11-21)

| Part | Chosen | Rejected, and why |
|---|---|---|
| Text width | The core derives each view's geometry (gutter width, text width). Layout, scrolling, syntax windows, cursor placement and rendering read only that. | A gutter drawn by the renderer alone: the layout would wrap and scroll in columns that the screen does not have. |
| Words | One engine: a port of Helix 25.07.1's `word_move` / `range_to_target` to graphemes. Both modes take its target; they differ only in how they build the selection, as in Helix. | Patching `select_word` and `Motion::Word` separately: two engines that drift apart, which is how the review's bugs came about. |
| Focus | One private `focus_to(view)` that every focus change goes through. A prefix action that changes the focus or the mode makes the key resolve again. | Clearing the state at each call site: the next new call site forgets. |

## 4. Design

### 4.1 Line numbers and the effective text width

**Option.** `line-numbers` = `off` | `absolute` | `relative`, default
`off`. It is resolved per view (view → document → global → default), like
every option.

**What is numbered.** Every row that Flash shows as a line start, with
one exception. Under Flash's line model (DECISIONS 003), a text whose
last bytes are a line ending (a final LF, or CRLF, which also ends in
LF) has an empty last cursor row after it. A lone final CR is content in
that model, not a line ending, so it leaves no such row. That synthetic
last row gets a blank gutter and does not count. So *N*, the number of
file lines, is `line_count() - 1` when the text ends with `\n`, and
`line_count()` otherwise; the empty text has *N* = 1. A 999-line file
ending in a newline shows 3-digit numbers, as `wc -l` counts it (owner
confirmed, 2026-11-21).

**Geometry (the owner's rule).**
- `digits = number of decimal digits of N`.
- `gutter = digits + 1` (the trailing space).
- The column is shown only if `line-numbers != off` and
  `view.width >= gutter + MIN_TEXT_WIDTH`, where `MIN_TEXT_WIDTH = 8`, a
  named constant in the core. Otherwise `gutter = 0`.
- `text_width = view.width - gutter`.

So with a 4-column gutter the numbers show at 12 columns and are hidden
at 11. The geometry is a pure function of (option, the document's *N*,
view width), exposed as `View::geometry(&self, doc: &Document) -> Geometry
{ gutter: u16, text_width: u16 }`. It is never cached, so it cannot go
stale.

**One width everywhere.** Every place that reads `view.width` or
`rect.width` for the text reads `text_width` instead:
- `View::layout_config` (the wrap width);
- `scroll` (horizontal scroll, `editor/mod.rs`);
- `syntax_windows` (`cols`, `editor/syntax.rs`);
- the renderer (`render.rs`, `cols`), which draws the text from
  `rect.x + gutter`;
- the terminal cursor's column (`rect.x + gutter + column - left`).

The syntax key (Stage 10b R2) hashes the geometry as well as the
`LayoutConfig`. That config's `wrap` is `None` with wrap off, so on its
own it would miss a gutter toggle (owner, 2026-11-21).

**When the geometry changes** (an edit or undo crossing 999 ↔ 1,000, an
option change, a resize or a split): every view of that document is
re-scrolled after the change, focused or not, so a sibling pane keeps its
cursor visible. The builder checks which of today's paths (`scroll_focus`,
`sync_visible`, `relayout`) already reach unfocused views of the document
and adds the missing one.

**Labels.** The core gives labels per *visual row*, not per file line,
because a line number alone cannot tell a line's first row from its
wrapped continuations (owner, 2026-11-21):
`row_label(view, line, row) -> Option<Label>`, where `row` is the row
within the line (0 for its first row, as the layout's `Row` reports it):
- `row > 0` (a wrapped continuation) → `None`;
- the synthetic last row → `None`;
- `absolute` → the line's number (1-based);
- `relative` → the distance in file lines from the primary cursor's
  line. The cursor's own line shows its real number (vim's `number` plus
  `relativenumber`, owner choice A). If the cursor is on the synthetic
  last row, that row stays blank, and the others count from it: the last
  real line shows 1.

`Label` carries the number and whether it is the primary cursor's line.
The renderer right-aligns the number in `digits` columns, adds one space,
and paints with `ui.linenr`, or `ui.linenr.selected` for the primary
cursor's line only (Helix's names; owner confirmed).

**Relative numbers and motions** stay separate rules (PLAN 11a): labels
count file lines; `j`/`k` keep today's meaning until 11b.

### 4.2 The word engine

**Port.** `crate::motion::word` holds the port of Helix 25.07.1, commit
`a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b`
(`helix-core/src/movement.rs`: `word_move`, `range_to_target`,
`reached_target`, `is_word_boundary`, `is_long_word_boundary`;
`helix-core/src/chars.rs`: `categorize_char`).

**Licence.** Helix is MPL 2.0, and the ported code is derived from it.
The file `motion/word.rs` therefore stays MPL 2.0:
- it starts with the MPL Exhibit A notice ("This Source Code Form is
  subject to the terms of the Mozilla Public License, v. 2.0. If a copy
  of the MPL was not distributed with this file, You can obtain one at
  https://mozilla.org/MPL/2.0/.");
- below that, a line naming the source: the repository, tag, commit and
  the two files;
- the MPL 2.0 text is added to the repository (`LICENSES/MPL-2.0.txt`).

MPL is per file, so the rest of Flash is unaffected. Flash declares no
licence of its own yet (no `license` in any `Cargo.toml`, no `LICENSE`
file). That is the owner's choice and is not part of 11a.

The port's changes:

- **Units are graphemes, offsets are bytes.** Each step moves one
  grapheme (`Text::graphemes`). A grapheme's category is its first
  char's: `Eol` (`\n`, `\r\n`, `\r`), `Whitespace`, `Word` (alphanumeric
  or `_`), `Punctuation`, `Unknown`. Helix's own categories, applied to
  whole graphemes. `e` plus U+0301 is one `Word` grapheme, where Helix
  splits it.
- **Targets:** `NextWordStart` (`w`), `PrevWordStart` (`b`),
  `NextWordEnd` (`e`), and the long-word (WORD) forms (`W`, `B`, `E`).
  Count `n` repeats the step, stopping early when a step changes nothing
  (Helix).
- **Block cursor.** As in Helix's `word_move`, the start range is the
  cursor grapheme (`cursor_grapheme`): for a forward motion
  `anchor = cursor grapheme start`, `head = its end`; mirrored for
  backward.

**Building the selection.** Range endpoints are byte offsets on grapheme
boundaries. A range is `anchor → head`; its cursor grapheme is the one
before `head` when `head > anchor`, else the one at `head`.

- **Normal mode** (`w b e W B E`): the selection becomes the engine's
  range (Helix `move_word_impl`).
- **Extend mode:** keep the anchor and put the cursor on the engine
  range's cursor grapheme, with Helix's `put_cursor(extend = true)` rule
  (the anchor's own grapheme stays inside when the cursor crosses it).
  Helix `extend_word_impl`.
- **Insert mode's** `C-left` / `C-right` (and their extend forms
  `C-S-left` / `C-S-right`) move an *insertion point*, not a painted
  block, so they use insertion boundaries. They share the scanner's
  categories and its word-start test (`reached_target(NextWordStart)`
  between two adjacent graphemes), not its block-cursor range (owner,
  2026-11-21). A word start is a position `q` where that test holds
  between the graphemes before and after `q`. It is also a word start
  when `q` is the text's start or end. `C-right` goes to the next word
  start after the point, and `C-left` to the previous one before it. In
  `a b`, `C-right` from 0 goes to 2 (before `b`), while normal `w` paints
  on the space. The extend forms keep the anchor. These keys are Flash's
  own; 11b decides whether they stay.

`Motion::Word` and `Editor::select_word` are replaced by the engine and
the insertion-boundary helper on the same scanner; no other word code
remains.

**Endpoints (Helix 25.07.1, computed with a direct port of its code).**
Byte offsets equal grapheme indices in the ASCII rows. "Cursor" is the
cursor grapheme's byte offset. `⏎` is `\n`. Each case is tested on both
sides: the selection (anchor, head, cursor) and the text after `d`.

| Text | Cursor on | Keys | Selection (anchor → head) | Cursor at | `d` leaves |
|---|---|---|---|---|---|
| `a b` | `a` (0) | `w` | 0 → 2 `a ` | 1 | `b` |
| `a b` | `a` (0) | `w w` | 2 → 3 `b` | 2 | `a ` |
| `a+b` | `a` (0) | `w` | 1 → 2 `+` (§6) | 1 | `ab` |
| `ab cd` | `b` (1) | `w` | 1 → 3 `b ` | 2 | `acd` |
| `foo.bar baz` | `f` (0) | `w`, `w`, `w` | 0 → 3 `foo`; 3 → 4 `.`; 4 → 8 `bar ` | 2; 3; 7 | `.bar baz`; `foobar baz`; `foo.baz` |
| `ab⏎cd` | `a` (0) | `w`, `w` | 0 → 2 `ab`; 3 → 5 `cd` | 1; 4 | `⏎cd`; `ab⏎` |
| `a⏎⏎b` | `a` (0) | `w` | 3 → 4 `b` (blank lines skipped, not selected) | 3 | `a⏎⏎` |
| `ab` (EOF) | `a` (0) | `w`, `w` | 0 → 2 `ab`, then unchanged | 1 | empty |
| `ab ` (EOF) | `a` (0) | `w` | 0 → 3 `ab ` | 2 | empty |
| `ab cd` | `a` (0) | `e`, `e` | 0 → 2 `ab`; 2 → 5 ` cd` | 1; 4 | ` cd`; `ab` |
| `a b` | `a` (0) | `e` | 1 → 3 ` b` | 2 | `a` |
| `ab⏎⏎cd` | `a` (0) | `e`, `e` | 0 → 2 `ab`; 4 → 6 `cd` | 1; 5 | `⏎⏎cd`; `ab⏎⏎` |
| `ab cd` | `d` (4) | `b`, `b` | 5 → 3 `cd`; 3 → 0 `ab ` | 3; 0 | `ab `; `cd` |
| `a b` | `b` (2) | `b` | 2 → 0 `a ` | 0 | `b` |
| `x⏎····foo` | `f` (6) | `b`, `b` | 6 → 2 `····` (§6); 1 → 0 `x` | 2; 0 | `x⏎foo`; `⏎····foo` |
| `x⏎⏎⏎foo` | `f` (4) | `b` | 1 → 0 `x` (empty lines skipped, not selected) | 0 | `⏎⏎⏎foo` |
| `x⏎··⏎foo` | `f` (5) | `b`, `b` | 4 → 2 `··` (a whitespace-only line is not an empty line); 1 → 0 `x` | 2; 0 | `x⏎⏎foo`; `⏎··⏎foo` |
| `foo.bar baz` | `f` (0) | `W`; `E` | 0 → 8 `foo.bar `; 0 → 7 `foo.bar` | 7; 6 | `baz`; ` baz` |
| `a+b c` | `c` (4) | `B` | 4 → 0 `a+b ` | 0 | `c` |
| `é b` | `é` (0) | `w` | 0 → 3 `é ` | 2 | `b` |
| `日本 語` | `日` (0) | `w`; from `語` (7): `b` | 0 → 7 `日本 `; 7 → 0 `日本 ` | 6; 0 | `語` |
| `e◌́ b` (combining) | `é` (0) | `w` | 0 → 4 `é ` (one grapheme; Helix would stop inside) | 3 | `b` |
| CRLF `ab␍⏎cd` | `a` (0) | `w` | 0 → 2 `ab`, then 4 → 6 `cd` (the CRLF is one `Eol` grapheme) | 1; 4 | as for LF |

**Extend mode, its own endpoints.** Helix `put_cursor(extend = true)`
on the engine range's cursor grapheme. The start is the selection named
(a block cursor unless stated).

| Text | Start (anchor → head) | Keys | Selection | Cursor at | `d` leaves |
|---|---|---|---|---|---|
| `a b` | 0 → 1 (block on `a`) | `w` | 0 → 2 `a ` | 1 | `b` |
| `a+b` | 0 → 1 | `w` | 0 → 2 `a+` (the anchor keeps `a`; normal mode gives `+`) | 1 | `b` |
| `ab cd ef` | 0 → 1 | `w`, `w` | 0 → 3 `ab `; 0 → 6 `ab cd ` | 2; 5 | `cd ef`; `ef` |
| `ab cd ef` | 0 → 3 (after normal `w`) | `w` | 0 → 6 `ab cd ` | 5 | `ef` |
| `ab cd` | 0 → 2 | `e` | 0 → 5 `ab cd` | 4 | empty |
| `ab cd` | 1 → 2 (block on `b`) | `b` | 2 → 0 `ab` | 0 | ` cd` |
| `ab cd ef` | 3 → 4 (block on `c`) | `b`, `b` | 4 → 0 `ab c` (crossing the anchor keeps its grapheme); unchanged at the start | 0; 0 | `d ef` |

**Insert mode, insertion points.** Byte offsets of the point after each
key.

| Text | From | Keys | Points |
|---|---|---|---|
| `a b` | 0 | `C-right` ×2 | 2, 3 |
| `a b` | 3 | `C-left` ×2 | 2, 0 |
| `foo.bar baz` | 0 | `C-right` ×4 | 3, 4, 8, 11 |
| `foo.bar baz` | 11 | `C-left` ×4 | 8, 4, 3, 0 |
| `ab⏎cd` | 0 | `C-right` ×3 | 2 (the line's end), 3, 5 |
| `ab⏎cd` | 5 | `C-left` ×3 | 3, 2, 0 |
| `x⏎··⏎foo` | 0 | `C-right` ×3 | 1, 4, 5 |
| `a··b` | 0 | `C-right` ×2 | 3, 4 |

The plan's tests add: counts (`3w`), one-character words at the start
and end of the text, an empty text, the cursor on the last grapheme, and
CRLF and wide-character versions of the extend and insert rows.

### 4.3 Focus and pending keys

- `Editor::focus_to(view)` (private) is the only code that sets
  `self.focus`. `open_view`, `set_focus`, `split` and `refocus` call it.
  When the view changes, it cancels the pending sequence
  (`keymap.cancel()`) and clears the count.
- **A prefix action that changes focus.** In `key()`, after `first`
  runs, the trailing key is resolved again if the focused view *or* the
  input mode changed. Today only the mode is checked
  (`editor/mod.rs`, after `resolved.first`). The completion layer does the
  same when the prefix closes the list (S8). The sequence timeout is read
  from the view the key is resolved in.
- Tests: `g` in one pane, focus the other, `e` (not `g e`); `3`, focus,
  `j` (moves one line); a split, an open view and a close-driven refocus
  each clear a pending `g` and a count; a user binding `"x" = "next-tile"`
  with `"x y"` bound, then `x j`, runs `next-tile` and then `j` in the new
  pane; `tab x` in the completion list (the S8 test) stays.
  Also (owner, 2026-11-21):
  - a prefix action changes the focus and the trailing key starts a new
    sequence in the destination pane. With `"x" = "next-tile"`, `"x y"`
    and `"g e"` bound, `x g` runs `next-tile`, then leaves `g` pending in
    the new pane, and `e` then runs `g e` there;
  - focusing the pane that already has focus keeps a pending prefix and
    the count: `3`, `g`, `set_focus(same)`, `e` runs `g e` with count 3.

## 5. Tests and acceptance

PLAN 11a's acceptance, plus the owner's additions:
- every row of §4.2's table, both what is selected and what `d` deletes,
  in normal and extend mode;
- the focus cases in §4.3;
- line numbers in all three settings with wrap on and off, horizontal
  scroll, splits and a resize;
- the cutoff in both directions (a split resized from 12 to 11 columns
  and back, with a 4-column gutter: numbers hidden and shown again, text
  width never below 8 while shown, never zero);
- the cutoff and digit growth together, with no resize (owner,
  2026-11-21): a pane fixed at 12 columns. At 999 lines the gutter is 4
  and the text width 8. An edit to 1,000 lines makes the gutter 5, which
  would leave 7 < 8, so the column is hidden and the text width is 12.
  Undo restores gutter 4 and text width 8. Width: 8 → 12 → 8;
- 999 ↔ 1,000 lines by an edit and by its undo, with the document in two
  sibling panes: both gutters change width, both views stay scrolled to
  their cursors, and a syntax job is queued for the newly shown bytes;
- relative labels on a wrapped line (they count file lines, continuation
  rows blank, asked per visual row);
- the synthetic last row: blank, uncounted, for a final LF and a final
  CRLF but not a lone final CR; and relative labels with the cursor on it
  (it stays blank, the last real line shows 1).

Gate: PLAN §3, as for every stage; the pty latency check with numbers on.

## 6. Owner decision (2026-11-21): follow Helix 25.07.1

Two cases that the review behind PLAN 11a called bugs are Helix's own
behaviour. The owner chose Helix in both:

1. `w` on the `a` of `a+b` selects `+` (normal mode; extend mode keeps
   the anchor, so `a+`).
2. `b` from the first word of an indented line can select the
   indentation (`x⏎····foo` → `····`).

Helix skips runs of line-ending characters when a motion starts, so
empty lines are never selected by `b`. A whitespace-only line is not
empty: from `foo` in `x⏎··⏎foo`, `b` selects the two spaces. Both cases
are in §4.2's table. PLAN 11a is updated so that neither is listed as a
bug.

## 7. Left to the builder

- Which existing scroll paths reach unfocused views of a document (§4.1),
  and the smallest change that makes all of them re-scroll after a
  geometry change.
- Whether `Geometry` lives on `View` or is computed by the editor (it
  needs the document's *N*).
- The commit order, within this order: focus first (smallest), then the
  word engine, then the geometry, then the gutter.
