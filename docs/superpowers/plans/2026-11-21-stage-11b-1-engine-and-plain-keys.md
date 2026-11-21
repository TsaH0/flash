# Stage 11b-1: the engine and the plain keys — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** draft for the owner's approval, revised three times after
the owner's reviews of 2026-11-21:
- four plan findings, and the daily-key changes confirmed;
- the split directions and the replay's undo selections;
- a closed snapshot pane's selection mapped forward, and `space v` moved
  into this gate.

Nothing in it is built.

**Goal:** every 11b-1 row of `parity.tsv` is either unbound or resolves
to its target and is claimed by a behaviour test that pressed it. The keys need four new pieces of shared
machinery: pending input, registers, macros and the jumplist. Sticky `Z`
and directional window focus are built on top of them.

**Architecture:**
- Each new piece of machinery is a module in `flash-core/src/editor/`,
  owned by `Editor`.
- The new commands go in tables under `editor/builtin/`, registered
  beside the existing table.
- Keys change only in `default-config.toml`.
- A table test (`editor/parity_tests.rs`) parses the pinned Helix keymap
  and checks every manifest row.

**Tech Stack:** Rust (minimum 1.85, DECISIONS 053), the existing crates.
No new dependencies.

**Spec:**
- `docs/superpowers/specs/2026-11-21-stage-11b-design.md` (with its §8
  owner decisions, which win over §3 and §6);
- the manifest `docs/reference/helix-25.07.1/parity.tsv` (gate column
  `11b-1`);
- the parity summary `docs/superpowers/specs/2026-11-21-stage-11b-parity.md`.

Helix's behaviour is read from the pinned sources in
`docs/reference/helix-25.07.1/` (see its README). Line numbers below
refer to those files.

## Global Constraints

- Branch `stage-11b`, one local commit per task (D2). Never push.
- No key handling in Rust. Bindings change only in
  `crates/flash-core/src/editor/default-config.toml`. Removed bindings
  keep their commands.
- Every key change has a behaviour test and a DECISIONS entry (one entry
  per task, naming its keys).
- `flash-core` does no I/O. One cursor's motion allocates nothing. Every
  edit is one transaction through `Document::commit`.
- Every task ends with these passing:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings` (no
    `#[allow]` added)
  - `cargo test --workspace`
- The reference is Helix tag `25.07.1`, commit
  `a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b`.
- A key counts as same only with a behaviour test, which the stage
  report names.

## Facts pinned from Helix 25.07.1 (they correct the design draft)

| Topic | Helix 25.07.1 | Where | Design draft said |
|---|---|---|---|
| Jumplist capacity | 30 entries; the oldest is dropped | `view.rs.txt:25`, `:42-57` | 100 |
| What pushes a jump | `G` (only with a count), `g g`, `g e`, `C-s`, `:N` (the line command), LSP jumps (`g d`) | `commands.rs.txt:3769-3786`, `commands-typed.rs.txt` `goto_line_number`, `commands-lsp.rs.txt` `jump_to_location` | also search, `g w` and the diagnostic jumps |
| Jump push | truncates the entries after the current one; skips a duplicate of the last entry | `view.rs.txt:42-57` | |
| `C-o` | at the list's end, it first pushes the current selection; it skips an entry equal to the current selection | `view.rs.txt:73-93` | |
| `G` without a count | does nothing | `commands.rs.txt:3779-3786` | |
| Macro record | `Q` starts and stops; register `cx.register` or `@`; the stopping key is dropped; each key is written as itself if it is one character, else as `<name>` | `commands.rs.txt:6555-6582` | `"` |
| Macro replay | `q`: register or `@`; refuses a register already replaying; feeds the keys through ordinary dispatch `count` times; **no undo grouping**, so each command is its own undo step | `commands.rs.txt:6584-6629` | |
| Paste | piece *i* at range *i*, the last piece repeated for extra ranges; each piece repeated `count` times; line-wise (at line starts) if any piece ends in a line ending; the pasted text is selected in normal mode | `commands.rs.txt:4631-4708` | |
| `A-u` / `A-U` | one undo state per count; stops with "Already at oldest/newest change" | `commands.rs.txt:4482-4504` | |
| `f`/`t` argument | searches the whole document from the cursor; `ret` matches a line ending (CRLF as one); `tab` is `\t`; a character key is taken whatever its modifiers; any other key cancels | `commands.rs.txt:1536-1660` | |
| Window focus | the split tree: the sibling in that direction, then the child closest to the focused view's top-left; else the search continues at the parent | `tree.rs.txt:449-530`, test `:732` | |

Flash differs on purpose in one place: a macro replay is **one undo step
per document** (owner, design §8). This is recorded in DECISIONS.

## Visible changes to daily keys (confirmed by the owner, 2026-11-21)

These follow from "Helix wins". The owner confirmed them on review:
1. `y`, `d` and `c` write the `"` register only, and no longer the
   system clipboard. `space y` copies every selection to the clipboard
   and `space Y` the primary one (also the `+` register). Today every
   copy also sends OSC 52.
2. Reading the clipboard is deferred to 11c: `space p`, `space P` and
   `space R` stay unbound (class D in the manifest), and `" + p` reports
   that reading the clipboard comes with 11c.
3. `esc` in normal mode no longer collapses the selection (Helix: no-op;
   `;` collapses).
4. `j`/`k`/`up`/`down` move by visual rows; `g j`/`g k` move by file lines.
5. `C-w` is the window prefix, and `C-s`/`C-o`/`C-x` take Helix's
   meanings (jumplist, decrement).
   `space v` is substitute (the owner's exception), no longer vertical
   split, which is `C-w v`.
6. `p`/`P` follow Helix's paste: line-wise for pieces ending in a newline,
   and the last piece repeated for extra cursors. Flash pastes all pieces
   joined today.

## Key coverage: how a row counts as tested

A row counts as built only if it is bound to its target **and** a
behaviour test pressed it:
- In test builds, `Editor` records every binding it resolves, as
  `(mode, key sequence)`, in a per-editor set (`#[cfg(test)]`). This
  needs no global state, so tests stay parallel.
- `test_keys::covers(&ed, &["normal f", "select f"])` asserts that this
  editor resolved each named row. A behaviour test calls it after its
  assertions on the text and selection. A claim it did not exercise
  therefore fails the test.
- The table test reads every `.rs` file under `crates/flash-core/src`
  at run time (`CARGO_MANIFEST_DIR`; test code may read files) and
  collects the string literals in `covers(` calls. Every S, E, P and F
  row whose gate is due must be claimed at least once, and every claimed
  row must exist in the manifest.
- The stage report's key → test table is generated from the same scan.

## Macro semantics (the owner asked for these to be defined first)

- **Recording:**
  - `Q` starts recording into the selected register (default `@`). Every
    `Event::Key` is recorded before dispatch. `Q` stops recording, drops
    its own key, and writes the notation.
  - `Event::Paste` is not recorded (Helix records keys only); the status
    line says so once per recording.
  - Starting a recording while one runs stops the old one first.
- **Replay:**
  - `q` replays the selected register (default `@`), `count` times,
    through `Editor::handle_inner`.
  - A register already replaying is refused with
    `cannot replay [@]: already replaying it`.
  - An empty register gives `register [@] is empty`, and a bad notation
    gives `invalid macro: …`. Nothing runs in either case.
- **One undo step:**
  - The merge belongs to the replay and the document, not to a view. For
    each document the replay edits, every commit to it during the replay
    forms one history node, from whichever pane made it: a macro that
    edits one document through two splits is still one step there.
  - Edits in two documents give one step in each.
  - **Which selections the step stores.** For each document, the
    *snapshot pane* is the first pane that commits to that document
    during the replay. For the starting document that is usually the
    starting pane. For a second document it is whichever pane edits it
    there, since the starting pane has no selection in it.
    - `before` is the snapshot pane's selection just before its first
      commit in the replay. That is what the first commit records today.
    - `after` is the snapshot pane's selection when the replay ends. If
      that pane was closed during the replay, it is its selection after
      its last commit, **mapped through every later commit in the step**
      (`Selection::map`, as a live pane's selection is mapped). Raw
      offsets could point past the end once a later edit shortens the
      text, and redo would then fail validation.
    - Commits by other panes merge their text changes into the step but
      do not change `before` or `after`.
  - **What undo and redo give each pane.** Flash's existing rule holds,
    because `Document::goto` already does this for every undo. The pane
    that runs undo gets the step's `before` snapshot; for redo it gets
    the `after` snapshot. Every other pane's selection is mapped through
    the change. This holds whichever pane runs it, so undo from a
    sibling pane restores the snapshot pane's selection rather than
    mapping its own. One rule for every undo, chosen over a second rule
    for replays.
  - If the macro contains an undo, redo or `A-u`/`A-U`, the merge ends at
    that point, and the edits after it form a new step. The promise does
    not cover such macros. The status line says nothing; the stage report
    records it.
- **Async commands:**
  - During a replay, searches run inline whatever the document's size, so
    `n` inside a macro selects before the next key.
  - LSP calls and file opens are queued as usual. Their replies arrive
    after the replay and follow their own staleness rules. They are not
    part of the undo step.
- **Errors:** a command that reports an error does not stop the replay
  (Helix). The last message stays on the status line.

## Review Focus

1. A pending `f`, then a focus change (`set_focus`, as a frontend or a
   later `C-w w` does), then `x`: `x` acts in the new pane as `x`
   (select line), not as the char for `f`. Test in Task 1.
2. A macro that records `i`, typed text, `esc`, `j`, `i`, more text,
   `esc` replays as **one** undo step. `u` restores the text exactly. A
   macro that edits one document through two splits (`C-w w` between the
   edits) is also one step. Tests in Task 6.
3. A jump entry whose text was deleted: `C-o` lands on the collapsed
   marker's position, not an offset past the end. Test in Task 6.
4. `p` with three cursors and a two-piece register gives pieces 1, 2, 2
   (the last repeated), and `3p` repeats each piece three times. Test in
   Task 2.
5. Sticky `Z`: `Z`, then an unbound key, then `j` scrolls. The unbound key
   neither leaves the layer nor types or moves. `esc` leaves. Test in
   Task 5.

---

### Task 1: The table test, pending input, and `f t F T r A-.`

**Files:**
- Create: `crates/flash-core/src/editor/parity_tests.rs`
- Create: `crates/flash-core/src/editor/pending_input.rs`, `pending_input_tests.rs`
- Create: `crates/flash-core/src/editor/builtin/find.rs`
- Modify: `editor/mod.rs` (`key()`: pending input before the keymap; `focus_to` and `set_mode` cancel it; the test-build resolution record), `editor/test_keys.rs` (`covers`), `editor/builtin.rs` (chain `builtin::find::COMMANDS` in `register()`), `default-config.toml`

**Interfaces:**
- Produces:
  ```rust
  pub(crate) enum InputKind { FindChar { till: bool, backward: bool, extend: bool },
                              Replace, SelectRegister, InsertRegister }
  pub(crate) struct PendingInput { kind: InputKind, view: ViewId, doc: DocumentId,
                                   mode: ModeId, count: Option<NonZeroUsize> }
  impl Editor {
      pub(crate) fn await_input(&mut self, view: ViewId, kind: InputKind,
                                count: Option<NonZeroUsize>) -> Effects;
      /// `Some` if the key was taken by pending input (resolved or cancelled).
      fn feed_input(&mut self, key: KeyEvent) -> Option<Effects>;
      pub fn awaiting_input(&self) -> bool; // the status line shows it as pending
  }
  pub(crate) enum LastMotion { FindChar { till: bool, backward: bool, ch: char } }
  ```
- Coverage (all later tasks use it):
  ```rust
  #[cfg(test)] resolved: RefCell<HashSet<(ModeId, KeySeq)>>   // in Editor, filled in key()
  pub(crate) fn covers(ed: &Editor, rows: &[&str]);            // "normal f", "select g g"
  ```
  The mode names are the manifest's (`select` is the extend mode).
- The table test's row type (later tasks read it):
  `struct Row { mode: &'static str, keys: String, class: char, target: String, gate: String }`.
  Also `fn helix_keys() -> Vec<(String, String, String)>` (mode, keys,
  command), parsed from `keymap-default.rs.txt` as `expand.py` does.

- [ ] **Step 1: Write the table test (wiring only).**
  `parity_tests.rs` reads `parity.tsv` with `include_str!`, and the
  pinned keymap and expands it as `expand.py` does: aliases, select
  merged over normal, `space w` = `C-w`.
  - `manifest_covers_the_pinned_keymap`: the expanded set equals the
    manifest's Helix rows (no key missing, none extra, no duplicate).
  - `every_default_binding_has_a_row`: every binding in `[keys.normal]`,
    `[keys.extend]` and `[keys.insert]` of the default config has a
    manifest row (`select` ↔ `extend`).
  - `deferred_and_removed_keys_are_unbound`: rows of class D and R
    resolve to nothing in their mode.
  - `rows_report_their_state`: for each S/E/P/F row, the state is
    `ready` (resolves to the target and is claimed by a `covers` call),
    `bound` (resolves to the target, no claim), `old` (resolves to
    something else) or `unbound`. Every row that is not ready is listed
    in the failure message. Each task asserts `ready` for the rows it
    binds (the task's own list in the test); Task 6 asserts it for every
    11b-1 row.
  - `claims_name_real_rows`: every row named in a `covers(` call exists
    in the manifest.
- [ ] **Step 2: Run it.**
  `cargo test -p flash-core parity_tests`.
  Expected: PASS. `deferred_and_removed_keys_are_unbound` allows exactly
  the rows whose `today` column is `remove` (37: the 33 R rows and
  `A-up`, `A-down`, `space s` twice) and fails on any other bound D or R
  row. Task 6 removes those bindings and the allowance.
- [ ] **Step 3: Write the failing behaviour tests**
  (`pending_input_tests.rs`, on `"one two, three\nfour"`):
  - `f_selects_through_the_char`: `f o` from 0 selects `0..7` (through
    the `o` at 6). `2 f o` selects `0..17` (across the line end, to the
    `o` of `four`). `F` goes backward.
  - `t_stops_before_the_char`: `t ,` selects `0..7`; `T` backward.
  - `extend_mode_keeps_the_anchor`: `v f t` extends from the anchor.
  - `ret_matches_a_line_ending`: `f ret` selects `0..15` (through the
    `\n` at 14); on CRLF text it takes both bytes.
  - `esc_cancels`: `f esc`, then `l` moves (not a find).
    `f C-o` searches for `o`, as Helix does.
  - `f_i_searches_for_i`: on `"one bit"`, `f i` selects `0..6`. The
    pending argument takes the key before the keymap, so `i` is the
    character, not insert mode.
  - `no_match_keeps_the_selection`: `f z` changes nothing.
  - `alt_dot_repeats_the_last_find`: `f o`, then `A-.` goes on to the
    next `o`. With a count it repeats that many times.
  - `r_replaces_every_grapheme`: `x r -` on the first line gives
    `--------------\nfour`; line ends are kept; `r ret` replaces with a
    newline per grapheme.
  - `pending_input_is_owned` (Review Focus 1): `f`, then a focus change
    (`set_focus`), then `x` acts as `x`. `f`, then a mode change through
    the API (`set_mode(view, ModeId::INSERT)`), then `o` types `o` and
    finds nothing. `f`, then the view's document closed, then a key acts
    as usual.
  - Each test ends with `covers(&ed, &[...])` for the rows it pressed.
- [ ] **Step 4: Run them:** `cargo test -p flash-core pending_input`.
  Expected: FAIL (the commands do not exist).
- [ ] **Step 5: Implement.**
  - `feed_input` runs first in `key()`, before hover and completion. On a
    focus, document or mode mismatch it drops the input and returns
    `None`, so the key acts as usual.
  - The finds port `find_char`, `find_char_impl`, `find_next_char_impl`
    and `find_prev_char_impl` (lines 1536-1660). They search the whole
    document from the cursor, by char, and the move form selects from
    the cursor to the found char (`put_cursor`).
  - Extend mode uses `put_cursor`, as the word keys do.
- [ ] **Step 6: Bind** `t f T F r A-.` in normal, and the `extend-…`
  forms in `[keys.extend]`, as the manifest names them. Run the table
  test and the behaviour tests: PASS.
- [ ] **Step 7: DECISIONS 072** (pending input: owner, cancel rules,
  `ret`/`tab`), then commit:
  `11b-1 T1: the table test, pending input, f t F T r A-.`

### Task 2: Registers, yank and paste

**Files:**
- Create: `crates/flash-core/src/editor/registers.rs`, `registers_tests.rs`
- Modify: `editor/commands.rs` (`copy`, `paste_register` → register-aware; Helix's paste), `editor/mod.rs` (replace `register: Vec<String>` with `registers: Registers` and `selected_register: Option<char>`), `editor/builtin.rs`, `default-config.toml`

**Interfaces:**
- Produces:
  ```rust
  pub struct Registers { /* named: HashMap<char, Vec<String>> */ }
  pub enum RegisterError { ReadOnly(char), ClipboardRead(char), Empty(char) }
  impl Editor {
      pub(crate) fn take_register(&mut self) -> char;            // selected or '"'
      pub fn read_register(&self, name: char, view: ViewId) -> Result<Vec<String>, RegisterError>;
      pub(crate) fn write_register(&mut self, name: char, values: Vec<String>) -> Result<(), RegisterError>;
      pub fn register(&self) -> &[String];  // kept: the '"' register
  }
  ```
- Special registers: `_` reads empty, writes discard. `/` is the last
  search pattern (read and write). `.` is the selections' text, `%` the
  document's path, `#` the selection indices 1..=n; these three are
  read-only. `+` and `*` write through `Request::Clipboard`; their reads
  return `ClipboardRead` (11c). `@` is the default macro register.

- [ ] **Step 1: Failing tests** (`registers_tests.rs`):
  - `named_register_round_trip`: `" a y`, then `" a p` pastes it;
    `"` is untouched.
  - `black_hole_discards`: `" _ d` deletes, and `"` keeps its old value.
  - `read_only_registers_refuse_writes`: `" . y` gives
    `register [.] is read-only`.
  - `special_reads`: `.`, `%`, `#` and `/` give the expected values on a
    two-cursor selection.
  - `clipboard_register_writes_osc52`: `space y` queues
    `Request::Clipboard` with the joined text; `" + p` reports that
    reading the clipboard comes with 11c.
  - `y_no_longer_writes_the_clipboard`: `y` queues no
    `Request::Clipboard` (visible change 1).
  - `paste_follows_helix` (Review Focus 4): with three cursors and pieces
    `["a", "b"]`, `p` gives `a`, `b`, `b`; `3p` gives `aaa`, `bbb`,
    `bbb`. A piece `"x\n"` pastes at the next line's start (after) or
    the line's start (before). The pasted ranges are selected.
  - `noyank_variants`: `A-d` deletes without touching `"`; `A-c` too,
    and enters insert.
  - `replace_with_yanked`: `R` replaces each selection, as paste pairs
    pieces.
  - `insert_ctrl_r`: in insert mode `C-r a` inserts register `a` at each
    cursor; `C-r` then `esc` inserts nothing.
  - Each test ends with `covers(&ed, &[...])`.
- [ ] **Step 2: Run** `cargo test -p flash-core registers`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - `"` is `select-register` (pending input `SelectRegister`); the next
    command takes the register.
  - `copy`, `delete`, `change`, `paste-*`, `replace-with-yanked` and
    `insert-register` call `take_register()`.
  - Paste ports `paste_impl` (lines 4631-4708). Its own undo step; in
    insert mode, a checkpoint before it.
- [ ] **Step 4: Bind** `" R A-d A-c space y space Y` and insert `C-r`,
  per the manifest. `space p`, `space P` and `space R` stay unbound
  (class D: reading the clipboard is 11c's), and the table test checks
  it. Run `cargo test -p flash-core registers`, then
  `cargo test -p flash-core parity_tests`: PASS.
- [ ] **Step 5: DECISIONS 073** (registers; `y` and the clipboard; paste
  rules), then commit: `11b-1 T2: registers, yank and paste`.

### Task 3: Goto, vertical motions, paging and view mode `z`

**Files:**
- Create: `crates/flash-core/src/editor/builtin/goto.rs`, `goto_tests.rs`
- Modify: `editor/builtin.rs`, `editor/mod.rs` (a scroll that keeps the cursor: `scroll_view_by(view, rows)`), `default-config.toml`

**Interfaces:**
- Consumes: `Motion::Row` (existing), `View::geometry`, `Editor::scroll`.
- Produces:
  - `pub(crate) fn scroll_view_by(&mut self, view: ViewId, rows: isize, move_cursor: bool) -> Effects`
    (also used by Task 5's sticky `Z`);
  - `pub(crate) fn align_view(&mut self, view: ViewId, at: Align) -> Effects`
    with `enum Align { Top, Center, Bottom }`.
  - Task 6 adds the jump pushes to `goto-line`, `goto-file-start` and
    `goto-last-line`.

- [ ] **Step 1: Failing tests** (`goto_tests.rs`). Each checks the
  selection as text and what `d` deletes afterwards:
  - `G` without a count does nothing; `5 G` goes to line 5; `5 g g` goes
    to line 5; `g g` goes to the first line.
  - `g e` goes to the last line's start, skipping the synthetic row after
    a final newline.
  - `g |` with count 4 goes to column 4; `g s` to the first non-blank.
  - `g t`, `g c`, `g b` go to the window's top, center and bottom rows
    (with `scrolloff` 0).
  - `g .` goes to the last modification.
  - `g n`/`g p` show the next and previous document, in open order, in
    the focused tile. It reuses a view of that document that is not on
    screen, else opens one. Flash binds a view to one document, so
    switching documents means switching the tile's view; Task 6's
    jumplist moves with it.
  - `j`/`k` by visual rows with wrap on: a wrapped line takes two `j`.
    `g j`/`g k` go by file lines. With wrap off the two agree.
  - The `extend-to-…` forms keep the anchor.
  - `C-f`/`C-b` page, `C-d`/`C-u` half a page, moving the cursor with
    the view.
  - `z z`/`z c`, `z t`, `z b` align; `z j`/`z k` scroll one row and keep
    the cursor in view.
  - Insert `end` goes after the last char (`goto_line_end_newline`).
  - Each test ends with `covers(&ed, &[...])`.
- [ ] **Step 2: Run** `cargo test -p flash-core goto_tests`. Expected: FAIL.
- [ ] **Step 3: Implement** the commands named in the manifest's
  `target` column for these keys. Paging uses the view's height. `G` and
  `g g` read the count as a line number.
- [ ] **Step 4: Bind** per the manifest: normal, extend and insert rows
  for `G g g e | s t c b . n p j k` and the arrows, `C-b C-f C-u C-d`,
  `pageup pagedown`, and the `z` layer. Run
  `cargo test -p flash-core goto_tests`, then
  `cargo test -p flash-core parity_tests`: PASS.
- [ ] **Step 5: DECISIONS 074**, then commit:
  `11b-1 T3: goto, visual-row motions, paging, view mode z`.

### Task 4: Edits, selections, history, and `space v`

**Files:**
- Create: `crates/flash-core/src/editor/builtin/edit.rs`, `edit_tests.rs`
- Create: `crates/flash-core/src/editor/builtin/selections.rs`, `selections_tests.rs`
- Create: `crates/flash-core/src/editor/substitute_tests.rs`
- Modify: `editor/builtin.rs`, `editor/find.rs` (`parse_substitution`: a leading `\v` dropped), `default-config.toml`

**Interfaces:**
- Consumes: `Editor::edit`, `Editor::map_ranges`, `History::earlier`,
  `History::later`, the word scanner (`motion/word.rs`), and
  `Editor::command_line`, which already runs `s/…` on the selections and
  `%s/…` on the whole text.
- Produces, for `space v` (owner exception, choice A, PLAN Stage 11):
  ```rust
  /// The prompt text `space v` opens with: "s/" if there is more than one
  /// range or any range is longer than one grapheme, else "%s/".
  pub(crate) fn substitute_prefill(text: &Text, selection: &Selection) -> &'static str;
  ```
  The `substitute` command opens a `PromptKind::Command` prompt with
  that text, its cursor at the end (`Prompt::new`). The scope is whatever
  the text says at Enter, because the command line reads it.

- [ ] **Step 1: Failing tests.**
  - `edit_tests.rs`, one per command, each checking the text and the
    selection:
    - `~` `` ` `` ``A-` `` (case; multi-byte `ß` stays one grapheme);
    - `>` `<` (the view's indent, by count; blank lines untouched as
      Helix);
    - `J` and `A-J` (join, with and without a space);
    - `C-a`/`C-x` (class P, in normal and select: decimal, `0x`, `0b`,
      `0o`, sign, by count; a date is left unchanged with a status
      message, the part not built);
    - `&` (align), `_` (trim), `[ space`/`] space` (add newlines, by
      count);
    - insert-mode `C-w`/`A-backspace` and `A-d`/`A-del` (at 11a's
      insertion points), `C-u`/`C-k`, `C-h`, `C-d`, `C-j`, `S-tab`,
      `C-s` (a checkpoint: `u` stops there), `C-x` (complete).
  - `selections_tests.rs`:
    - `A-;` flip, `A-minus` merge, `A-_` merge consecutive, `A-x` shrink
      to line bounds, `A-,` remove primary, `A-(`/`A-)` rotate contents,
      `A-:` ensure forward;
    - `C`/`A-C` copy to the next or previous line (skipping lines too
      short, as Helix);
    - `*` with word boundaries (`\bword\b`) and `A-*` without.
  - History: `A-u`/`A-U` one state per count, with the oldest and newest
    messages.
  - `substitute_tests.rs` (`space v`, normal and select mode):
    - `prefill_by_choice_a`: one cursor gives `%s/`; one range of two
      graphemes gives `s/`; two one-grapheme cursors give `s/`; `x` on a
      blank line (its newline, one grapheme) gives `%s/`. In select mode
      after `v l` it gives `s/`.
    - `the_prompt_text_decides_the_scope`: on `"a a\na a"` with the first
      line selected, `space v`, then type `a/b/` and Enter, replaces only
      in the selection. The same with the prefill edited to `%s/` before
      typing replaces in both lines.
    - `a_leading_very_magic_is_dropped`: `s/\vfo+/x/` replaces like
      `s/fo+/x/`. `\v` elsewhere in the pattern keeps its regex meaning
      (a vertical tab).
    - `one_undo_step`: one `u` undoes the whole substitution.
    - `space_v_no_longer_splits`: `space v` opens the prompt and leaves
      the tiles unchanged.
  - Kept high-use bindings (design §5; PLAN 11b): `x`, `d`, `c`, `y`/`p`,
    `u`/`U`, `/`, `n`/`N`, `s`, `;`, `,`. One behaviour test each
    (`kept_bindings_tests` in `edit_tests.rs`), checking the selection
    as text and what `d` deletes. The word keys keep their 11a tests and
    gain `covers` calls.
  - Each test ends with `covers(&ed, &[...])`.
- [ ] **Step 2: Run** `cargo test -p flash-core edit_tests`, then
  `cargo test -p flash-core selections_tests`, then
  `cargo test -p flash-core substitute_tests`. Expected: FAIL.
- [ ] **Step 3: Implement**, reading each Helix function in
  `commands.rs.txt` before writing its Flash command. A difference found
  there is either matched or listed as a deviation in the report, never
  left silent.
- [ ] **Step 4: Bind** per the manifest, including `space v` →
  `substitute` in normal and select mode, which replaces today's
  `space v` → `vsplit`. Until Task 5 binds `C-w v`, `vsplit` stays
  reachable as `:vsplit`. Run the two commands of Step 2, then
  `cargo test -p flash-core substitute_tests`, then
  `cargo test -p flash-core parity_tests`: PASS.
- [ ] **Step 5: DECISIONS 075** (with the partial-parity rows `C-a`/`C-x`,
  and `space v`: choice A, the scope read at Enter, `\v` dropped),
  then commit: `11b-1 T4: edits, selections, history, space v`.

### Task 5: Windows, sticky `Z`, and opening files in place or in a split

**Files:**
- Create: `crates/flash-core/src/editor/builtin/windows.rs`, `windows_tests.rs`
- Modify: `editor/keymap.rs` (sticky nodes), `editor/config.rs` (the sticky notation), `editor/tiles.rs` (`find_split_in_direction`), `editor/commands.rs` (`Request::Open` target, `opened`), `apps/flash/src/` (the request handler passes the target back), `default-config.toml`

**Interfaces:**
- Config notation for a sticky prefix: `"Z" = { sticky = true }`. Any
  other table value is an error naming the entry.
- `Bind::Sticky` marks the trie node.
  - Inside a sticky node, a key that continues it runs the child, and the
    node stays pending with no timeout.
  - `esc` leaves the node.
  - Any other key is swallowed: `Step::Pending`, nothing runs (owner,
    design §8).
- `pub(crate) enum Side { Left, Right, Up, Down }` and
  `pub(crate) fn find_split_in_direction(&self, from: ViewId, side: Side, rects: &[(ViewId, Rect)]) -> Option<ViewId>`
  in `tiles.rs`, ported from `tree.rs.txt:449-530`. The rects give each
  view's top-left, as Helix's `area`.
- Opening carries where the file goes, through the asynchronous load:
  ```rust
  pub struct OpenTarget { pub origin: Option<ViewId>, pub place: Place }
  pub enum Place { Focused, Split { vertical: bool } }
  Request::Open { path: PathBuf, target: OpenTarget }
  pub fn opened(&mut self, path: PathBuf, target: OpenTarget,
                result: Result<Loaded, LoadError>) -> Effects
  ```
  - `Place::Focused` is today's behaviour (`:open`, LSP jumps).
  - `Place::Split` splits `origin` if that view still exists and is on
    screen, else the focused view. The new view is focused only if the
    focus is still on `origin` (or `origin` is gone); if the user moved
    the focus while the file loaded, the focus stays where they put it.
  - A path already open in the editor needs no request: the split (or
    the focused tile) shows a view of that document at once.
- `g f` (class P: local files only) opens each selection's text as a
  path, relative to the document's directory, with `Place::Focused`.
  `C-w f` / `C-w F` (and `space w f` / `space w F`) use
  `Place::Split { vertical: false }` / `{ vertical: true }`.

- [ ] **Step 1: Failing tests** (`windows_tests.rs`):
  - `C-w s`, `C-w v`, `C-w q`, `C-w o`, `C-w w` split, close, only and
    rotate. Each `space w …` form is pressed and claimed too.
  - `C-w n s`/`C-w n v` open a new scratch document in a split.
  - Directional focus `C-w h j k l`, the arrow aliases and `C-w C-h` …,
    on the layout of Helix's `find_split_in_direction` test
    (`tree.rs.txt:732`), with the same expected views.
  - `sticky_z` (Review Focus 5); `Z` + `esc` leaves; `Z` does not time
    out (an input time past `sequence-timeout`).
  - `g f` queues `Request::Open` for `src/a.rs` relative to the
    document, with `Place::Focused`. Completing it with `opened` shows
    the file in the focused tile.
  - `ctrl_w_f_opens_in_a_split`: `C-w f` queues
    `Place::Split { vertical: false }`. After `opened` completes,
    `tiles()` has two tiles **stacked**, with the origin above and the
    new one below. `C-w F` queues `Place::Split { vertical: true }`,
    and the two tiles are **side by side**, with the origin on the left.
    Flash's tiler draws `vertical: true` side by side (`tiles.rs`
    `place`). In each case the new tile shows the file and has focus,
    and the origin is unchanged.
  - `a_focus_change_while_loading_keeps_the_focus`: two panes A and B;
    `C-w f` in A, then focus B, then `opened`: A is split, the file
    shows beside A, and B keeps the focus.
  - `the_origin_closed_while_loading`: `C-w f` in A, A closed, then
    `opened`: the focused view is split instead.
  - `an_open_file_needs_no_request`: `C-w f` on the path of a document
    already open splits at once, and queues no `Request::Open`.
  - Each test ends with `covers(&ed, &[...])`.
- [ ] **Step 2: Run** `cargo test -p flash-core windows_tests`, then
  `cargo test -p flash-core keymap`. Expected: FAIL.
- [ ] **Step 3: Implement.** Update every `Request::Open` producer
  (`:open`, the open prompt, LSP's `goto_location`) and the app's
  handler, whose tests (`apps/flash/src/requests_tests.rs`) are adjusted
  to the new field. Then bind the window, `Z` and `g f` rows.
- [ ] **Step 4: Run** `cargo test --workspace`: PASS.
- [ ] **Step 5: DECISIONS 076** (windows, sticky layers and their
  notation, where an opened file goes), then commit:
  `11b-1 T5: windows, sticky Z, opening files in place or in a split`.

### Task 6: Macros, the jumplist, removed bindings and the full table

**Files:**
- Create: `crates/flash-core/src/editor/macros.rs`, `macros_tests.rs`
- Create: `crates/flash-core/src/editor/jumps.rs`, `jumps_tests.rs`
- Modify: `document/mod.rs`, `document/history.rs` (a replay merge),
  `editor/mod.rs` (record in `key()`), `editor/find.rs` (inline search
  while replaying), `editor/lsp.rs` (`goto_location` pushes a jump),
  `editor/builtin/goto.rs` (pushes), `editor/parity_tests.rs`,
  `default-config.toml`

**Interfaces:**
- Produces:
  ```rust
  // macros.rs
  impl Editor {
      pub(crate) fn record_macro(&mut self) -> Effects;
      pub(crate) fn replay_macro(&mut self, count: usize) -> Effects;
      pub fn recording(&self) -> Option<char>;   // status line
  }
  pub(crate) fn macro_notation(keys: &[KeyEvent]) -> String;   // "ab<C-x><ret>"
  pub(crate) fn parse_macro(text: &str) -> Result<Vec<KeyEvent>, KeyError>;
  // document/history: the replay's merge, owned by the replay
  pub(crate) struct ReplayId(u64);
  impl Document {
      /// Until `end_replay`, every commit to this document, from any
      /// view, merges into one node. The first commit's view becomes the
      /// node's snapshot pane, and the node's `before` is that view's
      /// selection before the commit.
      pub(crate) fn begin_replay(&mut self, replay: ReplayId);
      /// Closes the merge. The node's `after` becomes the snapshot
      /// pane's current selection. If that pane is gone, it is its
      /// selection after its last commit in the replay: kept when the
      /// pane is removed, and mapped through each later commit that
      /// merges into the node.
      pub(crate) fn end_replay(&mut self, replay: ReplayId);
  }
  // jumps.rs: one list per tile, kept on the view the tile shows;
  // capacity 30, as Helix
  pub(crate) struct Jumps { /* VecDeque<Jump>, current: usize */ }
  pub(crate) struct Jump { doc: DocumentId, markers: SmallVec<[MarkerId; 1]>,
                           backward: SmallVec<[bool; 1]>, primary: usize }
  impl Editor {
      pub(crate) fn push_jump(&mut self, view: ViewId);
      pub(crate) fn jump(&mut self, view: ViewId, forward: bool, count: usize) -> Effects;
  }
  ```
- The editor opens a replay's merge lazily, on the first commit to each
  document during the replay, and closes every open one when the replay
  ends. The history's open group is owned by
  `GroupOwner::View(ViewId)` (today's typing groups) or
  `GroupOwner::Replay(ReplayId)`. A replay group ignores the pause and
  the size cap, and selection changes do not close it. A history move
  (undo, redo, goto) closes it, and later commits open a new node, as the
  macro semantics above say.
- Jump markers live in the namespace `jumps` with `OnDelete::Collapse`.
  Evicting or truncating an entry removes its markers. Closing a document
  drops its entries (Helix `JumpList::remove`). When a jump or `g n`/`g p`
  makes a tile show another view, the list moves to that view.

- [ ] **Step 1: Failing tests.**
  - `macros_tests.rs`:
    - `record_and_replay`: `Q`, `i x esc`, `Q`, then `q` inserts again.
      The register holds `ix<esc>`; `3 q` inserts three more.
    - `default_register_is_at`, and `" a Q … Q` / `" a q`.
    - `replay_is_one_undo_step` (Review Focus 2): the two-insert macro,
      then one `u`, restores the text before the replay exactly.
    - `two_panes_of_one_document_are_one_step` (Review Focus 2): a split
      of one document, panes A and B. A macro inserts in A, then `C-w w`,
      then inserts in B. A is the snapshot pane. Each case checks the
      text and both panes' selections exactly:
      - one `u` in A restores the text before the replay, puts A's
        pre-replay selection on A, and maps B's selection;
      - `U` in A redoes both edits, and A gets its selection from the end
        of the replay;
      - the same replay, then one `u` in B: the same text, and B gets A's
        pre-replay snapshot (the rule above), while A's selection is
        mapped.
    - `replay_over_two_documents_is_one_step_each`: the replay starts in
      pane A on document 1, edits it, and `g n` switches the tile to
      document 2 (pane C), which it edits. One `u` in document 2 gives C
      its selection from before its first edit; one `u` in A gives A its
      own. Text and selections are checked in each.
    - `the_snapshot_pane_closed_during_the_replay`: on a 30-byte
      document, the macro edits in A, which leaves A's cursor at byte 20.
      It then moves to B, closes A, and in B deletes everything after
      byte 10, past A's saved cursor. After `u` in B, `U` in B succeeds.
      B gets A's saved selection mapped through the deletion (the cursor
      at byte 10), and the text is the replay's result.
    - `an_undo_inside_a_macro_splits_the_step`: a macro `i a esc u i b
      esc` leaves two steps (recorded limit of the promise).
    - `several_cursors`: a macro on three cursors edits all three.
    - `recursive_replay_is_refused`: a macro containing `q` of its own
      register gives `already replaying`, and the rest still runs.
    - `empty_and_invalid_registers`.
    - `search_inside_a_macro_is_inline`: on a document of `INLINE_MAX`
      bytes, `n` inside a replay selects before the next key, and no
      `Request::Search` is queued.
    - `paste_events_are_not_recorded`.
  - `jumps_tests.rs`:
    - `goto_pushes_and_ctrl_o_returns`: `5 G`, then `C-o` returns, and
      `C-i` and `tab` go forward again (`tab` is what a terminal sends
      for `C-i`).
    - `ctrl_s_saves`; `push_truncates_forward`; `duplicate_not_pushed`.
    - `capacity_is_30`: the 31st push drops the first entry.
    - `entries_follow_edits`: an insertion before a jump shifts it.
    - `deleted_text_collapses` (Review Focus 3).
    - `cross_document_jump`: `g d` into another document, then `C-o`
      comes back. The tile shows the original document again, and the
      list moved with the tile.
    - `search_does_not_push` (Helix 25.07.1).
  - Each test ends with `covers(&ed, &[...])`.
- [ ] **Step 2: Run** `cargo test -p flash-core macros_tests`, then
  `cargo test -p flash-core jumps_tests`. Expected: FAIL.
- [ ] **Step 3: Implement** per the macro semantics above and the pinned
  `JumpList`. Bind `Q q C-o C-i tab C-s` (normal and extend) per the
  manifest.
- [ ] **Step 4: Remove** every R row's binding and the D rows bound
  today (`A-up`, `A-down`, `space s` in normal and select), and drop the
  table test's allowance for them.
- [ ] **Step 5: Strengthen the table test.** `rows_report_their_state`
  now asserts that every S/E/P/F row with gate `11b-1` is `ready`
  (bound to its target and claimed), that no 11b-2 row is claimed, and
  that no D or R row is bound. Run `cargo test --workspace`: PASS.
- [ ] **Step 6: DECISIONS 077** (macros and the one-undo-step difference
  from Helix; the replay-owned merge; the jumplist), then commit:
  `11b-1 T6: macros, the jumplist, removed bindings, the full table`.

---

## Stage gate (after Task 6)

1. fmt, clippy and the workspace tests, plus the property tests at
   `PROPTEST_CASES=4096`.
2. The interactive pty check from 11a on the 1 MB fixture
   (`bench/results/stage-11b-1-interactive.jsonl`). Key p99 must stay
   under 2 ms.
3. Implementer review of the full diff.
4. The independent adversarial review per PLAN §3. It is a fresh-context
   reviewer, so it is started only with the owner's go-ahead (global
   CLAUDE.md: no delegation without an explicit request). Findings are
   fixed or accepted with a severity.
5. `docs/stages/stage-11b-1.md`: the report and review packet. It maps
   each S, E, P and F key to the tests that claim it (generated from the
   table test's scan of `covers` calls, each of which the suite proves
   was pressed). It lists the deviations, each P row with its missing
   part, and the macro undo difference.
6. `docs/DECISIONS.md` and `docs/STATUS.md`, then stop for the owner's
   approval.
