# Stage 11b-1: the engine and the plain keys — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** draft for the owner's approval. Nothing in it is built.

**Goal:** every 11b-1 row of `parity.tsv` resolves to its target with a
behaviour test, or is unbound. The keys need four new pieces of shared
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

## Visible changes to daily keys (consequences of "Helix wins")

These follow from the manifest. They are listed for the owner's
attention before building:
1. `y`, `d` and `c` write the `"` register only, and no longer the
   system clipboard. Clipboard writes are `space y` / `space Y` (and the
   `+` register). Today every copy also sends OSC 52.
2. `esc` in normal mode no longer collapses the selection (Helix: no-op;
   `;` collapses).
3. `j`/`k`/`up`/`down` move by visual rows; `g j`/`g k` move by file lines.
4. `C-w` is the window prefix, and `C-s`/`C-o`/`C-x` take Helix's
   meanings (jumplist, decrement).
5. `p`/`P` follow Helix's paste: line-wise for pieces ending in a newline,
   and the last piece repeated for extra cursors. Flash pastes all pieces
   joined today.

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
  - For each document the replay edits, all its commits during the replay
    form one history node.
  - Edits in two documents give one step in each.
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
   `esc` replays as **one** undo step. `u` restores the text exactly. Test
   in Task 5.
3. A jump entry whose text was deleted: `C-o` lands on the collapsed
   marker's position, not an offset past the end. Test in Task 5.
4. `p` with three cursors and a two-piece register gives pieces 1, 2, 2
   (the last repeated), and `3p` repeats each piece three times. Test in
   Task 2.
5. Sticky `Z`: `Z`, then an unbound key, then `j` scrolls. The unbound key
   neither leaves the layer nor types or moves. `esc` leaves. Test in
   Task 6.

---

### Task 1: The table test, pending input, and `f t F T r A-.`

**Files:**
- Create: `crates/flash-core/src/editor/parity_tests.rs`
- Create: `crates/flash-core/src/editor/pending_input.rs`, `pending_input_tests.rs`
- Create: `crates/flash-core/src/editor/builtin/find.rs`
- Modify: `editor/mod.rs` (`key()`: pending input before the keymap; `focus_to` and `set_mode` cancel it), `editor/builtin.rs` (chain `builtin::find::COMMANDS` in `register()`), `default-config.toml`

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
  - `rows_report_their_state`: for each S/E/F row, the state is `ready`
    (resolves to the target), `old` (resolves to something else) or
    `unbound`. Every row that is not ready is listed in the failure
    message. In this task it is asserted only for the rows this task
    binds; Task 6 asserts it for every 11b-1 row.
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
  - `no_match_keeps_the_selection`: `f z` changes nothing.
  - `alt_dot_repeats_the_last_find`: `f o`, then `A-.` goes on to the
    next `o`. With a count it repeats that many times.
  - `r_replaces_every_grapheme`: `x r -` on the first line gives
    `--------------\nfour`; line ends are kept; `r ret` replaces with a
    newline per grapheme.
  - `pending_input_is_owned` (Review Focus 1): `f`, then a focus change,
    then `x` acts as `x`. `f` then `i` (mode change) is cancelled too.
- [ ] **Step 4: Run them** (`cargo test -p flash-core pending_input`).
  Expected: FAIL (commands do not exist).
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
- [ ] **Step 2: Run** `cargo test -p flash-core registers`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - `"` is `select-register` (pending input `SelectRegister`); the next
    command takes the register.
  - `copy`, `delete`, `change`, `paste-*`, `replace-with-yanked` and
    `insert-register` call `take_register()`.
  - Paste ports `paste_impl` (lines 4631-4708). Its own undo step; in
    insert mode, a checkpoint before it.
- [ ] **Step 4: Bind** `" R A-d A-c space y space Y space p space P
  space R` and insert `C-r`, per the manifest. Run the tests and the
  table test: PASS.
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
    (also used by Task 6's sticky `Z`);
  - `pub(crate) fn align_view(&mut self, view: ViewId, at: Align) -> Effects`
    with `enum Align { Top, Center, Bottom }`.
  - Task 5 adds the jump pushes to `goto-line`, `goto-file-start` and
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
    switching documents means switching the tile's view; Task 5's
    jumplist moves with it.
  - `j`/`k` by visual rows with wrap on: a wrapped line takes two `j`.
    `g j`/`g k` go by file lines. With wrap off the two agree.
  - The `extend-to-…` forms keep the anchor.
  - `C-f`/`C-b` page, `C-d`/`C-u` half a page, moving the cursor with
    the view.
  - `z z`/`z c`, `z t`, `z b` align; `z j`/`z k` scroll one row and keep
    the cursor in view.
  - Insert `end` goes after the last char (`goto_line_end_newline`).
- [ ] **Step 2: Run** `cargo test -p flash-core goto_tests`. Expected: FAIL.
- [ ] **Step 3: Implement** the commands named in the manifest's
  `target` column for these keys. Paging uses the view's height. `G` and
  `g g` read the count as a line number.
- [ ] **Step 4: Bind** per the manifest: normal, extend and insert rows
  for `G g g e | s t c b . n p j k` and the arrows, `C-b C-f C-u C-d`,
  `pageup pagedown`, and the `z` layer. Run the tests and the table
  test: PASS.
- [ ] **Step 5: DECISIONS 074**, then commit:
  `11b-1 T3: goto, visual-row motions, paging, view mode z`.

### Task 4: Edits, selections and history

**Files:**
- Create: `crates/flash-core/src/editor/builtin/edit.rs`, `edit_tests.rs`
- Create: `crates/flash-core/src/editor/builtin/selections.rs`, `selections_tests.rs`
- Modify: `editor/builtin.rs`, `default-config.toml`

**Interfaces:**
- Consumes: `Editor::edit`, `Editor::map_ranges`, `History::earlier`,
  `History::later`, the word scanner (`motion/word.rs`).

- [ ] **Step 1: Failing tests.**
  - `edit_tests.rs`, one per command, each checking the text and the
    selection:
    - `~` `` ` `` ``A-` `` (case; multi-byte `ß` stays one grapheme);
    - `>` `<` (the view's indent, by count; blank lines untouched as
      Helix);
    - `J` and `A-J` (join, with and without a space);
    - `C-a`/`C-x` (partial P: decimal, `0x`, `0b`, `0o`, sign, by count;
      a date is left unchanged with a status message);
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
  - Kept high-use bindings (design §5; PLAN 11b): `x`, `d`, `c`, `y`/`p`,
    `u`/`U`, `/`, `n`/`N`, `s`, `;`, `,`. One behaviour test each
    (`kept_bindings_tests` in `edit_tests.rs`), checking the selection
    as text and what `d` deletes. The word keys keep their 11a tests.
- [ ] **Step 2: Run** `cargo test -p flash-core edit_tests selections_tests`.
  Expected: FAIL.
- [ ] **Step 3: Implement**, reading each Helix function in
  `commands.rs.txt` before writing its Flash command. A difference found
  there is either matched or listed as a deviation in the report, never
  left silent.
- [ ] **Step 4: Bind** per the manifest. Run the tests and the table
  test: PASS.
- [ ] **Step 5: DECISIONS 075** (with the partial-parity rows `C-a`/`C-x`),
  then commit: `11b-1 T4: edits, selections, history`.

### Task 5: Macros and the jumplist

**Files:**
- Create: `crates/flash-core/src/editor/macros.rs`, `macros_tests.rs`
- Create: `crates/flash-core/src/editor/jumps.rs`, `jumps_tests.rs`
- Modify: `document/mod.rs`, `document/history.rs` (a replay merge),
  `editor/mod.rs` (record in `key()`), `editor/find.rs` (inline search
  while replaying), `editor/lsp.rs` (`goto_location` pushes a jump),
  `editor/builtin/goto.rs` (pushes), `default-config.toml`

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
  // document: one history node per document for the replay
  impl Document {
      pub(crate) fn begin_merge(&mut self, view: ViewId);
      pub(crate) fn end_merge(&mut self);
  }
  // jumps.rs: per view; capacity 30, as Helix
  pub(crate) struct Jumps { /* VecDeque<Jump>, current: usize */ }
  pub(crate) struct Jump { doc: DocumentId, markers: SmallVec<[MarkerId; 1]>,
                           backward: SmallVec<[bool; 1]>, primary: usize }
  impl Editor {
      pub(crate) fn push_jump(&mut self, view: ViewId);
      pub(crate) fn jump(&mut self, view: ViewId, forward: bool, count: usize) -> Effects;
  }
  ```
- Jump markers live in the namespace `jumps` with `OnDelete::Collapse`.
  Evicting or truncating an entry removes its markers. Closing a document
  drops its entries (Helix `JumpList::remove`).
- While a merge is open, `plan_record` merges every commit by that view
  into the open node, ignoring the pause and the size cap. Selection
  changes do not close it; a history move (undo, redo, goto) does.

- [ ] **Step 1: Failing tests.**
  - `macros_tests.rs`:
    - `record_and_replay`: `Q`, `i x esc`, `Q`, then `q` inserts again.
      The register holds `ix<esc>`; `3 q` inserts three more.
    - `default_register_is_at`, and `" a Q … Q` / `" a q`.
    - `replay_is_one_undo_step` (Review Focus 2): the two-insert macro,
      then one `u`, restores the text before the replay exactly.
    - `replay_over_two_documents_is_one_step_each`.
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
      `C-i` and `tab` go forward again.
    - `ctrl_s_saves`; `push_truncates_forward`; `duplicate_not_pushed`.
    - `capacity_is_30`: the 31st push drops the first entry.
    - `entries_follow_edits`: an insertion before a jump shifts it.
    - `deleted_text_collapses` (Review Focus 3).
    - `cross_document_jump`: `g d` into another document, then `C-o`
      comes back. The tile shows the original document again, and the
      list moved with the tile.
    - `search_does_not_push` (Helix 25.07.1).
- [ ] **Step 2: Run** `cargo test -p flash-core macros_tests jumps_tests`.
  Expected: FAIL.
- [ ] **Step 3: Implement** per the macro semantics above and the pinned
  `JumpList`.
- [ ] **Step 4: Bind** `Q q C-o C-i tab C-s` (normal and extend) per the
  manifest. Run the tests and the table test: PASS.
- [ ] **Step 5: DECISIONS 076** (macros and the one-undo-step difference
  from Helix; the jumplist), then commit:
  `11b-1 T5: macros and the jumplist`.

### Task 6: Windows, sticky `Z`, files, removals and the full table

**Files:**
- Create: `crates/flash-core/src/editor/builtin/windows.rs`, `windows_tests.rs`
- Modify: `editor/keymap.rs` (sticky nodes), `editor/config.rs` (the sticky notation), `editor/tiles.rs` (`find_split_in_direction`), `editor/commands.rs` (`g f`), `default-config.toml`, `editor/parity_tests.rs`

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
- `g f` (local files, partial P) opens each selection's text as a path,
  relative to the document's directory. `C-w f` / `C-w F` do the same in
  a horizontal or vertical split.

- [ ] **Step 1: Failing tests** (`windows_tests.rs`):
  - `C-w s`, `C-w v`, `C-w q`, `C-w o`, `C-w w` split, close, only and
    rotate. Each `space w …` form resolves to the same command.
  - `C-w n s`/`C-w n v` open a new scratch document in a split.
  - Directional focus `C-w h j k l`, the arrow aliases and `C-w C-h` …,
    on the layout of Helix's `find_split_in_direction` test
    (`tree.rs.txt:732`), with the same expected views.
  - `sticky_z` (Review Focus 5); `Z` + `esc` leaves; `Z` does not time
    out (an input time past `sequence-timeout`).
  - `g f` opens `src/a.rs` relative to the document;
    `C-w f`/`C-w F` open it in a split (Request::Open with the path).
- [ ] **Step 2: Run** `cargo test -p flash-core windows_tests keymap`.
  Expected: FAIL.
- [ ] **Step 3: Implement**, then bind the window, `Z` and `g f` rows.
- [ ] **Step 4: Remove** every R row's binding and the D rows bound
  today (`A-up`, `A-down`, `space s` in normal and select).
- [ ] **Step 5: Strengthen the table test.** `rows_report_their_state`
  now asserts that every S/E/F row with gate `11b-1` is ready and every
  11b-2 row is not, plus no D or R row bound. Run the whole suite: PASS.
- [ ] **Step 6: DECISIONS 077** (windows, sticky layers and their
  notation, `g f`), then commit:
  `11b-1 T6: windows, sticky Z, g f, removed bindings, the full table`.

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
   each same, exception and Flash-only key to the test that verifies it
   (generated from the table test's row list plus each test's
   `// keys:` comment). It lists deviations and partial rows, and the
   macro undo difference.
6. `docs/DECISIONS.md` and `docs/STATUS.md`, then stop for the owner's
   approval.
