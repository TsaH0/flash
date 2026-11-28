# Stage 11b-2: objects and overlays — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** approved by the owner at `587d444` (2026-11-21), with all
four recommended decisions below and these additions: the `m m` rows are
class P, and the report says brackets inside strings and comments can
affect `m m` and the closest pair; `[ e ] e [ T ] T` are tested by real
jumps on supported languages, and a missing capture leaves the selection;
a cursor on either quote delimiter belongs to that pair; in a replay no
worker request is issued and no late answer changes the selection. The
gate is 61 rows.

**Goal:** every row of `parity.tsv` with gate `11b-2` (61 rows, decision 2) is bound
to its target and claimed by a behaviour test that pressed it, and the
table test holds both gates.

**Architecture:**
- Plain text objects, bracket matching, surround and paragraph motion are
  pure functions over `Text` in a new `flash-core/src/textobject/`
  module, ported from Helix 25.07.1 (MPL-2.0, notice in each file).
- Tree-sitter objects (`m i f`, `] f`, …) are an object query riding on a
  `SyntaxJob`: the worker runs the ported `textobjects.scm` on its tree
  and returns ranges in `SyntaxDone`; the editor applies them only if the
  request is still the latest and its view, document, revision and
  selection are unchanged (Stage 10's stale rule, design §8).
- Jump labels are core state (`Editor::jump_labels`) that the renderer
  draws; the two label keys go through 11b-1's pending input.
- Keys change only in `default-config.toml`.

**Tech Stack:** Rust (minimum 1.85, DECISIONS 053), the existing crates
(`tree-sitter` and the five grammars in `flash-syntax`). No new
dependencies.

**Spec:**
- `docs/superpowers/specs/2026-11-21-stage-11b-design.md` (§3 rows Text
  objects, `[ f` jumps, Jump labels, Comments; §4; §6's 11b-2 list; §8,
  which wins over §3 and §6);
- `docs/PLAN.md` Stage 11, owner exceptions (`mi`/`ma` seek, `X`, `V`,
  `ret`);
- the manifest `docs/reference/helix-25.07.1/parity.tsv` (gate `11b-2`).

Helix's behaviour is read from `docs/reference/helix-25.07.1/` (pinned
for this plan on 2026-11-21: `core-textobject.rs.txt`,
`core-surround.rs.txt`, `core-match-brackets.rs.txt`,
`core-comment.rs.txt`, `core-movement.rs.txt`, and
`queries-{rust,c,python}-textobjects.scm.txt`; sha256 in its README).
Line numbers below refer to those files.

## Global Constraints

- Branch `stage-11b`, one local commit per task (D2). Never push.
- No key handling in Rust. Bindings change only in
  `crates/flash-core/src/editor/default-config.toml`.
- Every key change has a behaviour test that ends with
  `covers(&ed, &[...])`, and a DECISIONS entry (one per task, naming its
  keys). DECISIONS continue at 079.
- `flash-core` does no I/O and calls no Tree-sitter. One cursor's motion
  allocates nothing.
- Every edit is one transaction through `Document::commit`.
- Ported code keeps Helix's MPL-2.0 header (as `motion/word.rs` and
  `increment.rs` do) and names the source file and the changes.
- Every task ends with these passing:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets --offline -- -D warnings`
    (no `#[allow]` added)
  - `cargo test --workspace --offline`
- Reference: Helix tag `25.07.1`, commit
  `a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b`.

## Owner decisions (approved 2026-11-21)

1. **`m m` and the closest-pair object are plain text.** Helix uses the
   syntax tree when the document has one (`match_brackets.rs.txt:68`,
   `surround.rs.txt:53`), which skips brackets inside strings and
   comments; Flash's core has no tree. *Recommended:* plain text always
   (Helix's own fallback, `find_matching_bracket_plaintext` and
   `find_nth_closest_pairs_plain`), and the manifest rows `m m` (normal
   and select) become class P, "plain-text matching; Helix uses the
   syntax tree where it has one". *Otherwise:* `m m` becomes a worker
   request like `m i f` (asynchronous, so `m m d` in quick succession
   could act before the answer).
2. **`[ e ] e [ T ] T` (normal and select, 8 rows) move from D to S in
   gate 11b-2.** The manifest defers them because "Flash's grammars lack"
   the queries, but the pinned Helix queries have `entry.*` (Rust, C,
   Python) and `test.*` (Rust, Python), and they compile unchanged on
   Flash's grammars (checked while writing this plan: Rust 25 patterns,
   C 10, Python 12). *Recommended:* yes: Task 3 binds and tests them at no
   extra machinery. *Otherwise:* they stay unbound, while `m i e`/`m i T`
   still work (one `m i` row covers every object char).
3. **Quotes under the seek rule.** Helix pairs `"` with the previous and
   next `"` anywhere in the file and refuses a cursor on a quote
   (`CursorOnAmbiguousPair`, `surround.rs.txt:178`). For `m i`/`m a` with
   a char whose open and close are the same (`" ' `` ` ``, and any
   non-bracket char), the owner's "like vim's `vi\"`" needs pairing.
   *Recommended:* pairs are counted on the cursor's line from its start,
   left to right, skipping a delimiter preceded by an odd number of
   backslashes; the cursor is inside a pair if an odd number of
   delimiters precede it; a cursor on a delimiter belongs to the pair it
   opens or closes by that count; otherwise the next pair after the
   cursor on the line; none, nothing changes and the status line says
   `no "…" pair on the line`. Brackets keep Helix's nesting search across
   lines when the cursor is inside; the seek for brackets looks for the
   first opener after the cursor on its line. *Otherwise:* name the rule.
4. **Tree-sitter objects inside a macro replay** cannot wait for the
   worker. *Recommended:* during a replay they are refused with
   `tree-sitter objects do not run in macros` and the replay goes on
   (recorded limit). *Otherwise:* the answer is applied after the replay
   if nothing changed (it rarely will: the replay moves on).

## Facts pinned from Helix 25.07.1

| Topic | Helix 25.07.1 | Where |
|---|---|---|
| Object chars | `w W` word, `p` paragraph, `t` class, `f` function, `a` parameter, `c` comment, `T` test, `e` entry (tree-sitter), `m` closest pair, `g` change (VCS), any other non-alphanumeric char a pair; others leave the range | `commands.rs.txt:5901-5980` |
| Word object | Helix's own boundary scan (`find_word_boundary`), the cursor's word; `a` adds the whitespace after, or before if none after | `core-textobject.rs.txt:13-112` |
| Paragraph object | lines between empty lines; `a` includes the trailing empty lines; count paragraphs | `core-textobject.rs.txt:114-198` |
| Pair object | `find_nth_pairs_pos` (count = nesting); `i` excludes the delimiters, `a` includes them; not found leaves the range | `core-textobject.rs.txt:200-255`, `core-surround.rs.txt:160-287` |
| Brackets | `() {} [] <> ‘’ “” «» 「」 （）`; pairs add `" ' `` ` ``; any other char pairs with itself | `core-match-brackets.rs.txt:12-37,218` |
| `m m` | on a bracket, to its match, plain scan at most 10 000 chars; select mode extends (`put_cursor`) | `commands.rs.txt:5509-5527`, `core-match-brackets.rs.txt:164-216` |
| Tree-sitter object | capture `<object>.inside` / `.around`; the smallest node containing the cursor byte; a node ending at the text's end is refused; a quantified or repeated capture in one match is one range (first to last node) | `core-textobject.rs.txt:257-292` |
| `[ f` … `] c` | captures `<object>.movement`, `.around`, `.inside`; forward: least start after the cursor (ties: longer first); backward: greatest end before it; `count` repeats; normal mode selects the node (head at its end going forward, start going back); select mode extends | `core-movement.rs.txt` `goto_treesitter_object`, `commands.rs.txt:5810-5843` |
| `[ p` `] p` | `move_prev_paragraph` / `move_next_paragraph`, count, extend in select mode | `core-movement.rs.txt:264-340`, `commands.rs.txt:1233-1260` |
| `m s` | next key's pair (`ret`: the line ending) around every range; ranges grow to include it; select mode ends | `commands.rs.txt:6011-6060` |
| `m r` | first key the pair (`m`: closest), `count` = nesting; the pair's positions become the selection while waiting; second key the new pair; a non-char second key restores the selection | `commands.rs.txt:6062-6131` |
| `m d` | the pair (`m`: closest) deleted, `count` = nesting | `commands.rs.txt:6133-6160` |
| Surround errors | `Surround pair not found around all cursors`, `Cursors overlap for a single surround pair range`, `Cursor range exceeds text length`, `Cursor on ambiguous surround pair` | `core-surround.rs.txt:22-31` |
| Comments | line tokens only: toggle off if every non-blank line has the token at its first non-blank, else add `<token> ` at the lines' smallest indent; blank lines untouched; uncommenting removes one following space unless any line lacks it | `core-comment.rs.txt:40-120` |
| No comment token | Helix uses `#` (`DEFAULT_COMMENT_TOKEN`); **Flash reports instead** (design §3, owner: no guessing) | `core-comment.rs.txt:82` |
| Diagnostic jumps | `] d` first diagnostic starting after the cursor, `[ d` last starting before it (selected end→start), `[ D`/`] D` first/last; no wrap | `commands.rs.txt:3925-3998` |
| Jump labels | alphabet `a`–`z`; candidates alternate forward (next word end) and backward (previous word start) from the cursor over the visible lines, words of ≥ 2 word-char graphemes, the cursor's own word skipped; label *i* is letters `i / 26`, `i % 26` over the first two graphemes; a key with modifiers or not in the alphabet cancels; select mode keeps the anchor side; no jumplist push | `commands.rs.txt:6632-6800`, design §8 |

## Visible changes to daily keys

- Normal `C-c` stops being `copy` (Flash) and toggles comments (Helix);
  `space c` too. Copy stays on `y`.
- `ret` in normal mode is go-to-word (owner); it was unbound.
- `X` selects lines upward, `V` selects lines like `w` (owner).

## Review Focus

1. `m i (` with the cursor between two pairs on a line, `(a) x (b)` on
   `x`: the next pair `(b)`, never `(a)` (the seek never looks back).
   Test in Task 1.
2. An object answer arriving after the user moved, typed, or switched
   panes is dropped, and so is one for a pane showing the same document
   with an identical selection (design §8). Tests in Task 3.
3. `m r ( [` with three cursors in nested pairs `((a) (b))` replaces each
   pair once, in one undo step, and the overlap case reports `Cursors
   overlap for a single surround pair range` without editing. Test in
   Task 2.
4. Jump labels on a view with soft wrap and a line number gutter are drawn
   over the candidates' first two graphemes, a wide grapheme included,
   and pressing a label in another pane does nothing. Tests in Task 4.
5. `C-c` on a selection spanning blank lines, mixed indents, a CRLF
   document and a language with no comment token. Test in Task 5.

---

### Task 1: Plain text objects, `m i`/`m a` with the seek rule, `m m`, `[ p`/`] p`

**Files:**
- Create: `crates/flash-core/src/textobject/mod.rs` (ported from
  `core-textobject.rs.txt`: word, paragraph, pair; MPL header),
  `textobject/pairs.rs` (from `core-surround.rs.txt` and
  `core-match-brackets.rs.txt`: `get_pair`, `find_nth_pairs_pos`,
  `find_nth_closest_pairs_plain`, `find_matching_bracket_plaintext`),
  `textobject/paragraph.rs` (from `core-movement.rs.txt` paragraph
  moves), `textobject/tests.rs`
- Create: `crates/flash-core/src/editor/objects.rs`,
  `editor/objects_tests.rs`
- Modify: `lib.rs` (`pub mod textobject`), `editor/pending_input.rs`
  (`InputKind::TextObject`), `editor/builtin.rs` (register the table),
  `default-config.toml`, `docs/reference/helix-25.07.1/parity.tsv` and
  `classify.py` if decision 1 is taken (class P for `m m`)

**Interfaces:**
- Produces:
  ```rust
  // textobject/mod.rs (positions are byte offsets on grapheme boundaries)
  #[derive(Clone, Copy, PartialEq, Eq, Debug)]
  pub enum Object { Inside, Around }
  pub fn word(text: &Text, r: Range, object: Object, long: bool) -> Result<Range, TextError>;
  pub fn paragraph(text: &Text, r: Range, object: Object, count: usize) -> Result<Range, TextError>;
  /// `ch`'s pair around `r` (Helix's nesting search), else, by the seek
  /// rule, the next pair after the cursor on its line; `None` if neither.
  pub fn pair_seek(text: &Text, r: Range, object: Object, ch: char, count: usize) -> Result<Option<Range>, TextError>;
  /// `m`: the closest enclosing bracket pair (plain text).
  pub fn closest_pair(text: &Text, r: Range, object: Object, count: usize) -> Result<Option<Range>, TextError>;
  // textobject/pairs.rs
  pub fn get_pair(ch: char) -> (char, char);
  pub fn matching_bracket(text: &Text, pos: usize) -> Option<usize>;   // `m m`
  pub(crate) fn find_nth_pairs_pos(text: &Text, ch: char, r: Range, n: usize) -> Result<(usize, usize), PairError>;
  pub(crate) fn find_nth_closest_pairs(text: &Text, r: Range, n: usize) -> Result<(usize, usize), PairError>;
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum PairError { NotFound, CursorOverlap, RangeExceedsText, AmbiguousPair }  // Display: Helix's four messages
  // textobject/paragraph.rs
  pub fn next_paragraph(text: &Text, r: Range, count: usize, extend: bool) -> Result<Range, TextError>;
  pub fn prev_paragraph(text: &Text, r: Range, count: usize, extend: bool) -> Result<Range, TextError>;
  // pending_input.rs
  InputKind::TextObject { around: bool }
  ```
- Commands: `select-textobject-inner`, `select-textobject-around`,
  `match-brackets`, `goto-next-paragraph`, `goto-prev-paragraph`.
- `objects.rs` dispatches the object char: `w W p` and pairs here; `m`
  closest pair; `t f a c T e` call Task 3's `Editor::request_objects`
  (until Task 3 lands they report `tree-sitter objects come with 11b-2
  Task 3`); `g` reports `no diff for this document (no version control)`;
  an alphanumeric char that is none of these leaves the selection.
- Helix counts chars; Flash ports to byte offsets and moves by
  graphemes (`Text::move_graphemes`), as `motion/word.rs` did. Pair
  delimiters are single chars, so the scans stay char-by-char over
  chunks without allocating.

- [ ] **Step 1: Failing tests.**
  - `textobject/tests.rs`: Helix's own unit tests from
    `core-textobject.rs.txt` (the `#[cfg(test)]` module: word, WORD,
    paragraph, surround cases), translated to byte offsets, plus:
    - `seek_skips_back`: `(a) x (b)`, cursor on `x`, `i (` →
      `b` (`7..8`), `a (` → `(b)`.
    - `seek_stays_on_the_line`: `x\n(b)`, cursor on `x` → `None`.
    - `inside_wins_over_seek`: `((a) x (b))`, cursor on `x`, `i (` →
      the outer pair's inside.
    - `nested_count`: `((a))` cursor on `a`, `2 i (` → `(a)`.
    - `quotes_by_parity`: `a "b" c "d"`, cursor on `c` → `d`; cursor on
      the second `"` → `b`; cursor on `b` → `b`.
    - `quotes_skip_escapes`: `"a\"b" c`, cursor on `a` → `a\"b`;
      `\\"` (an even run) does end the quote.
    - `no_pair`: cursor on a line without the char → `None`.
    - `closest_pair_ignores_quotes`: `("x")`, cursor on `x`, `m` → the
      parentheses (Helix's plain closest search, brackets only).
    - `matching_bracket_limit`: a `(` with its `)` 10 001 chars later →
      `None`; at 10 000 → found.
    - Paragraph moves: Helix's `core-movement.rs.txt` paragraph tests
      (`test_behaviour_when_moving_to_prev_paragraph_*`,
      `..._next_paragraph_*`).
  - `editor/objects_tests.rs`:
    - `mi_and_ma_keys`: `m i w`, `m a w`, `m i W`, `m i p`, `m a p`,
      `m i (`, `m a "`, `m i m` in normal and select mode; each checks
      the selection as text and what `d` then deletes; select mode stays
      select (Helix `apply_motion`).
    - `review_focus_1`: the `(a) x (b)` case through keys.
    - `several_cursors_each_their_own_pair`.
    - `an_unknown_object_char_leaves_the_selection` (`m i z`), `m i g`'s
      message, and `m i f` before Task 3's message.
    - `m_m_jumps_and_extends`: normal and select, not on a bracket
      unchanged.
    - `paragraph_jumps`: `] p`, `2 ] p`, `[ p`, select mode extends.
    - Each ends with `covers` for `normal m i`, `normal m a`,
      `select m i`, `select m a`, `normal m m`, `select m m`,
      `normal ] p`, `normal [ p`, `select ] p`, `select [ p`.
- [ ] **Step 2: Run** `cargo test -p flash-core --offline --lib textobject objects_tests`.
  Expected: FAIL (module missing).
- [ ] **Step 3: Implement** the port and the commands. Bind in normal and
  extend: `"m i" = "select-textobject-inner"`, `"m a" =
  "select-textobject-around"`, `"m m" = "match-brackets"`, `"] p" =
  "goto-next-paragraph"`, `"[ p" = "goto-prev-paragraph"`.
- [ ] **Step 4: Run** the step 2 command and `cargo test --workspace --offline`. Expected: PASS.
- [ ] **Step 5: DECISIONS 079** (the seek rule as decided under decision
  3, plain `m m` under decision 1, `m i g`), then commit:
  `11b-2 T1: plain text objects with the seek rule, m m, [ p ] p`.

### Task 2: Surround — `m s`, `m r`, `m d`

**Files:**
- Create: `crates/flash-core/src/editor/surround.rs`,
  `editor/surround_tests.rs`
- Modify: `textobject/pairs.rs` (`surround_positions`),
  `editor/pending_input.rs`, `editor/builtin.rs`, `default-config.toml`

**Interfaces:**
- Consumes: Task 1's `get_pair`, `find_nth_pairs_pos`,
  `find_nth_closest_pairs`, `PairError`.
- Produces:
  ```rust
  // textobject/pairs.rs — Helix's get_surround_pos: flat, two per range
  pub fn surround_positions(text: &Text, sel: &Selection, ch: Option<char>, n: usize) -> Result<Vec<usize>, PairError>;
  // pending_input.rs
  InputKind::SurroundAdd,
  InputKind::SurroundReplace { count: usize },        // first key: the pair
  InputKind::SurroundReplaceTo { positions: Vec<usize>, restore: Selection }, // second key
  InputKind::SurroundDelete { count: usize },
  ```
- `SurroundReplaceTo` makes `InputKind` no longer `Copy`; it becomes
  `Clone` (the pending input is taken by value, so nothing else
  changes).
- The between-keys selection (`m r` shows the pair's positions as points)
  is set with `set_selection`; a non-char second key restores
  `restore`, as Helix does.
- Pair chars are one `char` each, so `m r`/`m d` replace or delete one
  char at each position (byte length of that char); `m s ret` inserts the
  document's line ending on both sides.

- [ ] **Step 1: Failing tests** (`surround_tests.rs`):
  - `add_around_each_range`: `m s (` on `a b` with two one-char ranges
    → `(a) (b)`, ranges cover the parentheses; `m s ret` with CRLF;
    select mode ends; one undo step.
  - `replace`: `m r ( [` on `(a)`; `m r m {` picks the closest pair;
    `2 m r ( [` on `((a))` replaces the outer pair; the selection between
    the keys is the two points; `m r ( esc` restores the selection and
    edits nothing.
  - `delete`: `m d (`, `m d m`, `2 m d (`.
  - `review_focus_3`: three cursors in `((a) (b))`; overlap error message
    with the text unchanged.
  - `errors`: no pair → `Surround pair not found around all cursors`;
    cursor on `"` in `"a"` → `Cursor on ambiguous surround pair`
    (surround keeps Helix's rule; the seek rule is `m i`/`m a`'s only).
  - `covers` for `normal m s`, `normal m r`, `normal m d` and the select
    rows.
- [ ] **Step 2: Run** `cargo test -p flash-core --offline --lib surround_tests`. Expected: FAIL.
- [ ] **Step 3: Implement**; bind `"m s" = "surround-add"`, `"m r" =
  "surround-replace"`, `"m d" = "surround-delete"` in normal and extend.
- [ ] **Step 4: Run** the step 2 command and `cargo test --workspace --offline`. Expected: PASS.
- [ ] **Step 5: DECISIONS 080**, commit `11b-2 T2: surround m s m r m d`.

### Task 3: Tree-sitter objects through the worker — `m i f`… and `[ f`/`] f`…

**Files:**
- Create: `crates/flash-syntax/queries/{rust,c,python}/textobjects.scm`
  (verbatim from the pinned files, each with Helix's MPL notice and
  source path as a comment), `crates/flash-syntax/src/objects.rs`
- Modify: `crates/flash-syntax/src/{grammars.rs,parse.rs,worker.rs,tests.rs}`,
  `crates/flash-core/src/syntax/cache.rs` (`SyntaxJob`, `SyntaxDone`),
  `crates/flash-core/src/editor/{syntax.rs,objects.rs,objects_tests.rs}`,
  `default-config.toml`, `apps/flash/src/main.rs` only if the request
  path needs it (it should not: objects ride on `Request::Syntax`)

**Interfaces:**
- Produces:
  ```rust
  // flash-core syntax/cache.rs
  pub struct ObjectQuery {
      pub id: u64,
      /// "function", "class", "parameter", "comment", "test", "entry"
      pub object: &'static str,
      pub kind: ObjectKind,
      /// The selection's ranges (anchor, head), at the job's revision.
      pub ranges: Vec<(usize, usize)>,
      pub count: usize,
  }
  pub enum ObjectKind { Select { around: bool }, Goto { forward: bool } }
  pub struct ObjectAnswer {
      pub id: u64,
      /// One per range: the new (anchor, head), or `None` (unchanged).
      pub ranges: Vec<Option<(usize, usize)>>,
      /// The language has no such capture, or no query at all.
      pub missing: bool,
  }
  // SyntaxJob gains `pub objects: Option<ObjectQuery>`;
  // SyntaxDone gains `pub objects: Option<ObjectAnswer>`.
  // flash-core editor/objects.rs
  impl Editor {
      pub(crate) fn request_objects(&mut self, view: ViewId, object: &'static str, kind: ObjectKind, count: usize) -> Effects;
  }
  // flash-syntax objects.rs
  pub(crate) fn answer(query: &tree_sitter::Query, tree: &tree_sitter::Tree, text: &Text, q: &ObjectQuery) -> ObjectAnswer;
  ```
- The pending request (`Editor` field `object_request: Option<PendingObjects>`)
  records `id`, `view`, `doc`, `revision`, the view's
  `selection_version`, and the mode. `syntax_done` applies an answer only
  if all match now and `id` is the latest; otherwise it is dropped
  silently (the user moved on). A new request replaces the old.
- `worker::merge` keeps the newer job's `objects` (and its id). A request
  for a document whose highlights are current still queues a job, with
  no windows and the current revision's empty edits, so the worker answers
  from its tree.
- A document with no language, `syntax = false`, or over
  `syntax-max-bytes` reports `no syntax tree for <object> objects in this
  document`; a language without a query or capture, `no <object> object
  for <language>` (TOML and JSON have no query).
- Selection rules: `Select` takes the smallest capture node containing
  the cursor byte (`<object>.inside` or `.around`); `Goto` uses
  `.movement`, `.around` and `.inside` with the ordering in Facts. A
  quantified capture or a capture repeated in one match spans its first to
  last node. Both refuse a node ending at the text's end (Helix).
- Under decision 4, `request_objects` during a replay reports `tree-sitter
  objects do not run in macros`.

- [ ] **Step 1: Failing tests.**
  - `flash-syntax/src/tests.rs`:
    - `textobject_queries_compile` for rust, c, python;
    - `answers_select_and_goto` on fixed Rust, C and Python snippets
      (the function around the cursor, inside and around; a parameter
      with its comma; consecutive comments as one; `] f`, `2 ] f`, `[ f`);
    - `a_node_at_the_end_is_refused` (Helix's `end_byte >= len`);
    - `merge_keeps_the_newest_objects`.
  - `editor/objects_tests.rs` (the job answered by hand, as
    `syntax_tests.rs` does):
    - `mi_f_selects_after_the_answer` and `ma_a` in normal and select;
    - `review_focus_2`: answers dropped after a motion, an edit, a focus
      change, and for a split pane of the same document with an
      identical selection;
    - `toml_has_no_function_object`, `syntax_off_says_why`;
    - `goto_keys`: `] f [ f ] t [ t ] a [ a ] c [ c` (and `] e [ e ] T
      [ T` under decision 2) in normal and select (select extends);
    - `refused_in_a_replay` (decision 4);
    - `covers` for every row this task binds.
- [ ] **Step 2: Run** `cargo test -p flash-syntax --offline` and
  `cargo test -p flash-core --offline --lib objects_tests`. Expected: FAIL.
- [ ] **Step 3: Implement**; bind in normal and extend `"] f" =
  "goto-next-function"`, `"[ f" = "goto-prev-function"`, and the
  `class`, `parameter`, `comment` pairs (`t a c`), plus `e`/`T` under
  decision 2 (manifest rows to S, gate `11b-2`, in `classify.py` and
  `parity.tsv`).
- [ ] **Step 4: Run** both commands and `cargo test --workspace --offline`. Expected: PASS.
- [ ] **Step 5: DECISIONS 081** (the object query on the syntax job, the
  stale rule, the messages, the macro limit), commit
  `11b-2 T3: tree-sitter objects and [ ] jumps through the worker`.

### Task 4: Jump labels — `g w`, select `g w`, `ret`

**Files:**
- Create: `crates/flash-core/src/editor/labels.rs`, `editor/labels_tests.rs`
- Modify: `editor/mod.rs` (field `jump_labels`), `editor/pending_input.rs`
  (`InputKind::JumpLabel { first: Option<usize> }`), `editor/builtin.rs`,
  `default-config.toml` (`theme`: `"ui.virtual.jump-label"`),
  `crates/flash-term/src/render.rs`, `render/tests.rs`

**Interfaces:**
- Consumes: `motion::word` (11a: `word_move` with `WordTarget::NextWordEnd`
  and `PrevWordStart`, the scans Helix's `jump_to_word` uses), and the
  visible lines from the view's `top`/`top_row` and height stepped through
  its `Layout` rows, as `goto_window` does (`builtin/goto.rs`).
- Produces:
  ```rust
  pub struct JumpLabels { pub view: ViewId, pub doc: DocumentId, pub revision: Revision,
                          pub targets: Vec<Range>, pub extend: bool, pub primary: Range }
  impl Editor {
      /// The labels to draw: for each target, its two letters and the
      /// offsets of the first two graphemes they cover.
      pub fn jump_labels(&self) -> Option<&JumpLabels>;
      pub(crate) fn start_jump_labels(&mut self, view: ViewId, extend: bool) -> Effects;
  }
  pub const JUMP_LABEL_ALPHABET: &[char; 26];  // 'a'..='z'
  ```
- Candidates are computed once when the command runs (allocation is
  fine: not a motion). Visible lines are the view's rows as laid out
  (wrap and gutter included). At most 26 × 26 targets.
- The labels are dropped on the second key, a cancel, any edit to the
  document, a focus or mode change (pending input's ownership rule), and
  a resize.
- The renderer draws each label's two letters over the target's first
  two graphemes in `ui.virtual.jump-label`; a wide grapheme gets its
  letter in its first cell and a space in the second.

- [ ] **Step 1: Failing tests.**
  - `labels_tests.rs`: candidate order on `aa bb cc dd ee` with the
    cursor on `cc` (`dd`, `bb`, `ee`, `aa`: alternating, the cursor's word
    skipped); one-grapheme words and punctuation runs skipped; label
    letters for index 0, 25, 26, 675; the 676 limit; `g w d d` selects
    the first target forward; select mode keeps the anchor side (both
    directions); `g w` then `A-a` or `1` cancels and clears the labels;
    an edit, a focus change and a resize clear them; `ret` in normal mode
    does the same as `g w`; no jumplist push; `covers` for `normal g w`,
    `select g w`, `normal ret`.
  - `render/tests.rs`: labels drawn over the candidates with soft wrap,
    with the gutter, over a wide grapheme, and nothing drawn in another
    pane (Review Focus 4).
- [ ] **Step 2: Run** `cargo test -p flash-core --offline --lib labels_tests`
  and `cargo test -p flash-term --offline --lib labels`. Expected: FAIL.
- [ ] **Step 3: Implement**; bind `"g w" = "goto-word"` (normal),
  `"g w" = "extend-to-word"` (extend), `ret = "goto-word"` (normal).
- [ ] **Step 4: Run** both and `cargo test --workspace --offline`. Expected: PASS.
- [ ] **Step 5: DECISIONS 082**, commit `11b-2 T4: jump labels g w and ret`.

### Task 5: Comments and the diagnostic jumps

**Files:**
- Create: `crates/flash-core/src/editor/comments.rs` (the line toggle
  ported from `core-comment.rs.txt:40-120`, MPL header),
  `editor/comments_tests.rs`, `editor/diagnostics_tests.rs`
- Modify: `editor/config.rs` (`[languages.<name>] comment-token`),
  `editor/lsp.rs` (diagnostic jumps over the `lsp` namespace's markers),
  `editor/builtin.rs`, `default-config.toml`

**Interfaces:**
- Produces:
  ```rust
  impl Editor {
      /// The line comment token of `doc`'s language (config, then the
      /// built-in defaults: rust `//`, c `//`, python `#`, toml `#`).
      pub fn comment_token(&self, doc: DocumentId) -> Option<&str>;
      pub(crate) fn toggle_line_comments(&mut self, view: ViewId) -> Effects;
      pub(crate) fn goto_diagnostic(&mut self, view: ViewId, which: DiagnosticJump) -> Effects;
  }
  pub(crate) enum DiagnosticJump { First, Last, Next, Prev }
  ```
- `toggle-comments` (`C-c`, `space c`; class P: line comments only) and
  `toggle-line-comments` (`space A-c`) both run the line toggle; select
  mode ends; one undo step. No token: `no comment token for <language>`
  (or `for this document`), nothing changes.
- `comment-token` is a string; anything else is a config error naming the
  entry, like `language-servers`.
- Diagnostic jumps read the `lsp` namespace's markers of the document in
  start order (`Markers::iter`), selecting each as Helix does; none, no
  change and no message (Helix).

- [ ] **Step 1: Failing tests.**
  - `comments_tests.rs`: add at the smallest indent, remove, blank lines
    untouched, the margin rule (a line without the space after the token
    → margin 0), several ranges on the same line count once, CRLF, a
    user `comment-token = "--"` override, no token's message
    (Review Focus 5); `covers` for `normal C-c`, `normal space c`,
    `normal space A-c` and the select rows.
  - `diagnostics_tests.rs`: `] d`, `[ d` (selected end → start), `[ D`,
    `] D`, none before or after the cursor; select mode; `covers` for
    the eight rows.
- [ ] **Step 2: Run** `cargo test -p flash-core --offline --lib comments_tests diagnostics_tests`. Expected: FAIL.
- [ ] **Step 3: Implement**; bind in normal and extend `"C-c" =
  "toggle-comments"`, `"space c" = "toggle-comments"`, `"space A-c" =
  "toggle-line-comments"`, `"] d" = "goto-next-diag"`, `"[ d" =
  "goto-prev-diag"`, `"] D" = "goto-last-diag"`, `"[ D" =
  "goto-first-diag"`. Normal `C-c`'s old `copy` binding goes (the command
  stays).
- [ ] **Step 4: Run** the step 2 command and `cargo test --workspace --offline`. Expected: PASS.
- [ ] **Step 5: DECISIONS 083** (the token defaults, no guessing, P for
  block comments), commit `11b-2 T5: comment toggles and diagnostic jumps`.

### Task 6: `X`, `V`, and both gates in the table test

**Files:**
- Modify: `editor/builtin.rs` (`select-line-upward`,
  `select-line-by-word-rule`), `editor/parity_tests.rs`,
  `default-config.toml`
- Create: `editor/line_keys_tests.rs`

**Interfaces:**
- `select-line-upward` (`X`, owner: `x` mirrored): a range that is not
  whole lines becomes its whole lines, facing backward (head at the first
  line's start); a range already whole lines grows by `count` lines
  upward; at the first line, unchanged. Select mode keeps the anchor.
- `select-line-by-word-rule` (`V`, owner): if the range already ends just
  after a line break and starts at its line's start (a whole line), it
  becomes the whole next line; otherwise it becomes the cursor's grapheme
  through the end of its line, the line break included (to the text's end
  on an unterminated last line). `count` repeats. At the last line,
  unchanged. Select mode keeps the anchor and moves the head to the same
  end.
- `GATE` in `parity_tests.rs` becomes a list, `&["11b-1", "11b-2"]`, and
  `later_gates_are_not_claimed` checks nothing outside it is claimed.

- [ ] **Step 1: Failing tests** (`line_keys_tests.rs`): `X` on a
  mid-line cursor, `X X`, `3 X`, at the first line, a CRLF document,
  select mode; `V` from mid-line, `V V` (moves, does not extend), the
  last line with and without a line break, an empty line, `2 V`, select
  mode; `covers` for `normal X`, `select X`, `normal V`, `select V`.
- [ ] **Step 2: Run** `cargo test -p flash-core --offline --lib line_keys_tests parity_tests`.
  Expected: FAIL (`rows_report_their_state` lists the 11b-2 rows not
  ready only once `GATE` includes 11b-2).
- [ ] **Step 3: Implement**; bind `X = "select-line-upward"`, `V =
  "select-line-by-word-rule"` in normal and extend; extend `GATE`.
- [ ] **Step 4: Run** `cargo test --workspace --offline`. Expected: PASS,
  every S/E/P/F row of both gates ready.
- [ ] **Step 5: DECISIONS 084** (`X`, `V`, the table's gates), commit
  `11b-2 T6: X, V, and both gates in the table test`.

---

## Stage gate (after Task 6)

1. fmt, clippy and the workspace tests, plus
   `PROPTEST_CASES=4096 cargo test --workspace --offline --release
   --no-fail-fast` (the three pty tests that need debug-only hooks are
   skipped in release).
2. The interactive pty check from 11a on the 1 MB fixture as Rust, three
   runs, recorded in `bench/results/stage-11b-2-interactive.jsonl`; key
   p99 under 2 ms. One more run with jump labels shown (a `g w` every 25
   keys) to measure the label overlay's frame cost.
3. Implementer review of the full diff.
4. The independent adversarial review per PLAN §3, started only with the
   owner's go-ahead.
5. `docs/stages/stage-11b-2.md`: the report, the key → test table
   (`python3 -I docs/reference/helix-25.07.1/keytable.py .`, extended to
   both gates), the deviations (plain `m m`, line comments only, no
   comment-token guess, the seek rule, the macro limit for tree-sitter
   objects), and the P rows' missing parts.
6. `docs/DECISIONS.md` and `docs/STATUS.md`, then stop for the owner's
   approval. 11c follows.
