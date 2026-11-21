# Stage 11b design: Helix's default keymap

Status: **draft for the owner's approval** (PLAN §5 Stage 11b). Nothing is
built yet.

## 1. Intent

The owner wants Helix muscle memory, with their own exceptions, in an
editor that stays configurable (PLAN 2.11: the keymap is data). 11b binds
Helix 25.07.1's default keymap as the parity table and its per-key
manifest define it:
- `docs/superpowers/specs/2026-11-21-stage-11b-parity.md`;
- `docs/reference/helix-25.07.1/parity.tsv`, 500 same, 7 exception,
  165 deferred, 45 Flash-only and 33 removed keys (after the manifest
  fixes of §8).

11b builds the commands and the shared machinery those keys need.

**Success:** every key in the manifest resolves to its target or is
unbound if deferred; every same and exception key has a behaviour test;
the owner's exceptions behave as written.

**Non-goals:**
- the deferred keys: pickers, the shell runner, syntax-tree selection,
  the debugger, version control, the LSP methods the client does not
  send, and the 11b-follow-up;
- 11c's runner and pickers.

**Anti-goals:**
- key handling in Rust;
- a "same" mark without a behaviour test;
- a binding that resolves but behaves unlike Helix while the table says
  same.

## 2. Constraints

- The PLAN §3 contract and gate, D2 commits on `stage-11b`, no pushes.
- `flash-core` does no I/O. Tree-sitter stays on the syntax worker.
- An edit computed off the main thread follows Stage 10's stale-edit
  rule.
- One cursor's motion allocates nothing. Rendering stays inside the
  latency budget (the 11a pty check is repeated).
- Every new key gets a DECISIONS entry.
- Bindings change only in `default-config.toml`. Removed defaults keep
  their commands (owner).

## 3. Approaches for the shared machinery

| Part | Chosen | Rejected, and why |
|---|---|---|
| Keys that read the next key (`f t T F r m s m r m d m i m a " Q`, `` ` ``…) | **A pending argument in the core.** The command records what it is waiting for (a char, or two for `m r`); `key()` gives the next key to it before any keymap lookup; `esc` cancels. The count and the view are captured when the command starts. | Generating a binding per character (`f a`, `f b`, …): thousands of keymap entries, and no Unicode. A prompt: wrong for one key and visible where Helix shows nothing. |
| Registers | **A register set in the core:** `"` (the default), any other char named, `_` (discards), `/` (the last search), `.` (the selections' text), `%` (the document's path), `#` (the selection indices), and `+` / `*` (writes go to the system clipboard through the existing OSC 52 effect; reads are deferred to 11c). | One register (today): `"`, macros and `C-r` need several. |
| Macros | **Keys recorded as notation into a register** (`Q` starts and stops, `q` replays `"` or the chosen register). A replay runs the keys through `handle` and is **one undo step**. *My call; Helix's undo grouping for replays is to be checked against 25.07.1 in the plan's first task.* | Recording commands instead of keys: the keymap could change between record and replay. |
| Jumplist | **Per view, a bounded list (100 entries, as Helix) of selections kept as markers** (Stage 8), so they follow edits. A jump pushes before it moves: search, `g g`, `G`, `g d`, `g e`, `g w`, diagnostic jumps, `C-s`. | Positions stored with a revision and mapped on use: the revision log is bounded, so old jumps would be lost. |
| Text objects | **Plain objects in the core** (word, WORD, paragraph, the bracket and quote pairs, with the seek rule). **Tree-sitter objects** (function, class, parameter, comment) are a request to the syntax worker. It runs a `textobjects` query on its tree for the given ranges and answers with ranges for that revision; the editor applies them only if the document and selection are unchanged (Stage 10's rule). The queries are ported from Helix 25.07.1's `runtime/queries/*/textobjects.scm` (MPL 2.0, notice and source kept) for Rust, C and Python. TOML and JSON have none, so `m a f` there reports "no function object", and the `[ f` jumps report the same. | Parsing on the main thread: against Stage 9's design and the latency budget. |
| `[ f` … `] c` jumps | The same worker request, asking for the next or previous object start. Only where the language has the query (owner). | |
| Jump labels (`g w`, `ret`) | **A label layer in the core.** Two-character labels go on the word starts in the focused view's visible rows, nearest first, from Helix's alphabet. Two keys pick one, through the pending-argument mechanism. The core gives the labels; the renderer draws them over the text, styled `ui.virtual.jump-label`. | Labels in the renderer alone: the core could not know which label was picked. |
| Sticky `Z` | **A key layer flagged sticky:** after each command the layer stays; `esc` leaves it; any other unbound key leaves it and then acts as usual. *My call; the plan's first task checks Helix 25.07.1's behaviour for an unbound key in a sticky node and follows it.* | A mode per sticky menu: modes are for editing states. |
| `j`/`k` by visual rows | Bind `j`/`k`/`down`/`up` to the existing row motions (`Motion::Row`), and `g j`/`g k` to file lines (11a design §4.1). | |
| Comments | `[languages.<name>] comment-token` (optional), with defaults: Rust `//`, C `//`, Python `#`, TOML `#`; JSON none. Toggle: when every non-blank line in the selections starts with the token after its indent, remove it; otherwise add it at the selections' smallest indent (Helix's rule). A language without a token gets a status message. | Guessing a delimiter (owner: no). |
| Increment and decrement (`C-a`, `C-x`) | Integers under or after the cursor (decimal, `0x`, `0b`, `0o`, sign kept), by the count. **Dates and times are not incremented (a recorded gap: Helix does them).** *My call to keep 11b's size in check; the owner may add them.* | |

## 4. Commands to build

Named in the manifest's `target` column. In groups, each with the rule
its tests check (Helix 25.07.1's behaviour unless an exception says
otherwise):

- **Motion and selection:**
  - `t f T F` with `A-.` repeating the last motion;
  - `G`, `g g` (a count is a line number), `g e` (the last line's
    start; the synthetic row skipped), `g |`, `g s`;
  - `g t` `g c` `g b` (window top, center, bottom), `g .` (the last
    modification);
  - `g j`/`g k` by file lines, and their extend forms;
  - the `extend-to-…` goto forms;
  - paging: `C-b`, `C-f`, `C-u`, `C-d`, and the `z` forms.
- **Edits:**
  - `r`, `R`, `~`, `` ` ``, ``A-` ``, `>`, `<`, `J`, `A-J`, `C-a`, `C-x`,
    `&`, `_`, `A-d`, `A-c`;
  - `[ space`, `] space`, `C-c`, `space c`, `space A-c`.
- **Selections:**
  - `A-;`, `A-minus`, `A-_`, `A-x`, `A-,`, `A-(`, `A-)`, `A-:`;
  - `C`/`A-C` as Helix's copy to the next or previous line;
  - `*` with word boundaries, `A-*` without.
- **History:** `A-u`/`A-U` (earlier and later by time: Helix's default
  step is one undo state; with a count, n states).
- **Registers and macros:** `"`, `Q`, `q`, insert `C-r`.
- **Jumplist:** `C-i`, `tab`, `C-o`, `C-s`.
- **Text objects:**
  - `m i`/`m a` (owner's seek rule), `m m`, `m s`, `m r`, `m d`;
  - `[ p`/`] p`, the diagnostic jumps, and `[ f`… where queries exist.
- **Views:**
  - `C-w`/`space w`: `s`, `v`, `q`, `o`, `w`, and `n s`/`n v` (a new
    scratch buffer in a split);
  - directional focus `h j k l` and their aliases;
  - `f`/`F` (local file under the selection in a split);
  - `z`/`Z` alignment and scrolling.
- **Insert mode:**
  - `C-s` (an undo checkpoint), `C-x` (complete), `C-r`;
  - `C-w`/`A-backspace` and `A-d`/`A-del` (delete a word, by 11a's
    insertion points);
  - `C-u`/`C-k` (to the line's start or end);
  - `C-h`, `C-d`, `C-j`, `S-tab`;
  - `end` after the last char.
- **Goto:** `g f` (local files; Helix also opens URLs, a recorded gap),
  `g n`/`g p` (the buffer in the view), `g w`.
- **Owner exceptions:** `X`, `V`, `ret`, `space v` (choice A),
  `m i`/`m a` seek, insert `C-c` (exists).
  - `space v`'s prefill is a pure function of the selection. Its tests:
    one cursor gives `%s/`; one longer range gives `s/`; two cursors give
    `s/`; `x` on a blank line (one grapheme) gives `%s/`.
  - The scope is read from the prompt text at Enter (`s/` on the
    selections, `%s/` on the whole file).
  - A leading `\v` is accepted and dropped.

## 5. The keymap and the table test

- `default-config.toml` is rewritten to the manifest. Bindings are
  removed per the owner's list; the commands stay.
- The test `editor::parity_tests`:
  1. Parses the pinned `keymap-default.rs.txt` with the same expansion
     as `expand.py`, written in Rust in the test.
  2. Translates Helix key names to Flash notation (`minus`, `space`,
     `ret` and so on).
  3. Asserts: every manifest key resolves to its target in its mode
     (select = extend); every deferred key is unbound; every Flash-only
     row is bound to its command; no pinned key is missing from the
     manifest; no manifest key appears twice.
- The behaviour tests carry the weight. One or more per new command, and
  one per kept high-use binding: `w`/`b`/`e` and the WORD forms, `x`,
  `d`, `c`, `y`/`p`, `u`/`U`, `j`/`k` with wrap on and off, `/`, `n`/`N`,
  `s`, `;`, `,`. Each checks the selections as text and what `d`
  deletes.
- The stage report lists each same or exception key with the test that
  verifies it. A key without a test is not reported as same.
- Also covered:
  - macros: record and replay; undo of a replay; several cursors;
  - the seek rule: inside a pair; after it on the line; no pair on the
    line; nested pairs; quotes with escapes;
  - `space v`'s prefills;
  - `C-i` sent as Tab.

## 6. Size, and a proposal to split the gate

11b has about 120 new commands and six new pieces of machinery: pending
arguments, registers, macros, the jumplist, labels, sticky layers, plus
the worker's textobject queries. That is past the PLAN's "3–6 subtasks
per stage".

**Proposal: two gates, each with its own plan, report and approval.**
- **11b-1, the engine and the plain keys:**
  - pending arguments and registers;
  - motions, edits, selections, history and paging;
  - macros and the jumplist;
  - views, `z`/`Z` and directional focus;
  - `g f`;
  - the keymap rewrite with the table test. Keys whose commands land in
    11b-2 stay "to build" in the manifest until then.
- **11b-2, objects and overlays:**
  - plain and Tree-sitter text objects with the seek rule, the ported
    queries, and the worker request;
  - `m m`, surround, and the `[ ]` jumps;
  - jump labels;
  - comments with `comment-token`;
  - `X`, `V`, `space v`.

The alternative is one gate of about 12 tasks with one approval at the
end.

## 7. Left to the builder

- The pending-argument API's exact shape, and where it sits in `key()`
  relative to the completion layer.
- Helix's alphabet and label order for `g w`. They are read from 25.07.1
  in the plan's first task, together with the macro-undo and sticky-key
  checks in §3.
- How the 100-entry jumplist cap evicts: the oldest entry first, as
  Helix.

## 8. Owner decisions of 2026-11-21 (supersede §3 and §6 where they differ)

- **Gates:** 11b is split into 11b-1 and 11b-2, each with its own plan,
  report and approval.
  - 11b-1's table test checks three things for each key: ready (resolves
    to its target and has a behaviour test), still on an old binding, or
    unbound.
  - An 11b-2 key does not count as implemented just because a target
    command exists.
- **Sticky `Z`:** follow Helix (checked by the owner in the pinned
  source). An unbound key neither exits the sticky layer nor falls
  through to the normal keymap; `esc` exits it. Test: `Z`, an unbound
  key, then a valid view command.
- **Macros:**
  - Helix's default register is `@`, not `"` (pinned `record_macro` and
    `replay_macro`: `cx.register.unwrap_or('@')`).
  - Replaying a register that is already replaying is refused with an
    error (`macro_replaying`).
  - Replay feeds the keys through ordinary dispatch, `count` times.
  - Flash's goal is one undo step for edits in a single document. It is
    verified with a macro that crosses several insert sessions, and
    recorded as a deliberate difference if Helix differs.
  - Cross-document edits, async commands and errors are defined in the
    plan before any single-undo promise covers them.
- **Partial parity class (P):** for keys built in part, with the missing
  part named:
  - `C-a` and `C-x` handle integers only (dates and times deferred);
  - `g f`, `C-w f` and `C-w F` open local files only (URLs deferred);
  - `C-c` and `space c` toggle line comments only (block comments
    deferred).
- **Pending input is owned.** A pending `f`, `r`, surround or register
  argument is cancelled when the focus, the document or the mode
  changes, so a key meant for another pane cannot satisfy it. A worker
  text-object answer is applied only for the same view and request ID as
  well as the same revision and selection: two panes can show one
  document with identical selections.
- **Jump labels, pinned from Helix 25.07.1** (`jump_to_word`,
  `jump_to_label`):
  - **Alphabet:** `a`–`z`. The limit is 26 × 26 labels; label *i* is the
    alphabet's (i / 26)th then (i mod 26)th letter, drawn over the
    candidate's first two graphemes.
  - **Candidates:** visible words of at least two graphemes of word
    characters. One-character words and punctuation runs are skipped.
  - **Order:** alternates one forward candidate (by next word end from
    the cursor) and one backward candidate (by previous word start),
    not a global sort by distance. The cursor's own word is skipped.
  - **Selection:** in move mode, the word, forward. In extend mode the
    anchor is kept from the primary selection. A non-label key or one
    with modifiers cancels.
  - Tests are built from this behaviour.
- **Manifest fixes to make before the 11b-1 plan is final:**
  - **The approved keep list as Flash-only rows:** the insert navigation
    and selection keys (`C-left`/`C-right`, the `S-` and `C-S-` arrows,
    `S-home`/`S-end`, `C-home`/`C-end`, `C-S-home`/`C-S-end`,
    `S-pageup`/`S-pagedown`), the count digits, `H`, `L`, `C-space` and
    insert `C-c`.
  - **`space x`:** marked 11c.
  - **An inventory test both ways:** every default binding in normal,
    extend and insert mode has a manifest row, and every row expected
    after the gate is bound.
  - **Explicit placeholders** instead of empty trailing fields, so
    `git diff --check` passes.
- **Done (2026-11-21):** the manifest fixes above, in `classify.py` and
  `parity.tsv`. The manifest gains a `gate` column (11b-1, 11b-2, or `-`
  for deferred keys) and a class R for removed Flash bindings, so the
  inventory is complete in both directions. `classify.py` fails if a
  default binding has no row. Two more owner decisions: insert `C-z` is
  removed (Helix binds nothing there), and select mode's `space v` is
  `substitute`, as in normal mode.
- **`space v` moves to 11b-1** (owner, 2026-11-21, on reviewing the
  11b-1 plan): it is a prefilled command-line prompt over the existing
  `:s`/`:%s`, needs none of 11b-2's machinery, and today's `space v` →
  `vsplit` would otherwise stay through 11b-1. 11b-2 keeps `X`, `V` and
  the rest of §6's list.
