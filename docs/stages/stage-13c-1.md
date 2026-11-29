# Stage 13c-1 — Decorations

Status: **done** (2026-11-29). Built on the owner's instruction to carry
on without stopping at each gate; this report is for review afterwards.
Branch `stage-13c`. How it was built: DECISIONS 158.

## Commits

| Task | Commit | What |
|---|---|---|
| T1 | `c093761` | Signs in a sign column, line backgrounds, end-of-line text; `ed:decorate` |
| T2 | `dd31e64` | `visible` events: what each view shows, for decorating it |
| T3 | `264eb6b` (WIP), then the commit carrying this report | Git signs |

## What was built

- **Decorations** (T1, D1): a marker can carry a one-character sign, a
  line scope and end-of-line virtual text, and they map through edits as
  markers do.
  - **The sign column** is two cells left of the line numbers. The
    `sign-column` option (`auto` | `yes` | `no`) controls it; `auto`
    shows it while the document has a sign (an O(1) count).
  - **New scopes:** `ui.sign.added`, `ui.sign.changed`,
    `ui.sign.removed`, `ui.sign.error`, `ui.sign.warning`,
    `ui.virtual-text`, `ui.line.highlight`.
  - **Luau:** `ed:decorate(v, {{line, sign?, sign_scope?, line_scope?,
    text?, text_scope?}, ...})`, in the plugin's namespace; `ed:unmark`
    removes them.
- **`visible` events** (T2, D2): `{kind = "visible", view, first, last}`
  when a view's lines on screen or its document's revision changed. It is
  asked for by name, and nothing is computed while no hook wants it.
- **Git signs** (T3, D10): `+` added, `~` changed, `_` above removed
  lines, in every file view once git is loaded.
  - **Against the index, from the buffer's text,** so they follow
    unsaved edits. The index's copy of a file is read once with
    `git show :./<name>` (in the file's directory) and kept. It is read
    again after a panel action (stage, unstage, commit, checkout,
    discard) and on focus gained.
  - **The diff is Luau** (`model.diff`): the common start and end are
    cut, then Myers on the rest.
  - **Fallback:** past 400 lines added or removed, or a buffer over
    20,000 lines or 1 MiB, it falls back to `git diff -U0` of the file as saved
    (`model.hunks` reads the headers).
  - **When:** on view open, on save, at load, and 300 ms after the last
    document change. The edit hook only cancels and re-arms a timer. A
    view whose revision is the one drawn is skipped.
  - **Signs are dropped** when the text changed or the view closed while
    git ran.

## Where it differs from the plan or the spec

- **The plan's signs ran `git diff -U0 -- <file>`** on open, save and
  after a pause. That diffs the file on disk, so a refresh after an
  unsaved edit could not change anything. The signs diff the buffer
  instead (DECISIONS 158), and `git diff` is the fallback.
- **The signs start when git loads.** Git is lazy (first `space g`), so
  a session that never opens the panel has no signs. Loading it eagerly
  would cost startup for everyone. *(call: the owner may want a manifest
  key to load a bundled plugin at startup, or signs split into a plugin
  of their own.)*
- **The edit hook is Luau on the typing path** once git is loaded: it
  cancels and re-arms one timer per batch (not measured; a hook that
  returns at once is about 2 µs, DECISIONS 152). The diff itself runs
  only after the pause.
- **`ed:unmark(v)` clears every git mark in a file;** git sets no others
  there, so all of them are signs. A second kind of git mark would need
  a namespace of its own (a deferred minor).

## Verification

- `cargo test --workspace --locked --no-fail-fast`: 1,633 passed, 3
  failed, 5 ignored, with `rust_analyzer_diagnostics_hover_and_definition`
  skipped. None of the failures is in this change:
  - `rust_analyzer_diagnostics_hover_and_definition` fails at the parent
    commit too: this container has no rust-analyzer;
  - the two `save_…_read_only_directory…` tests fail at the parent
    commit too: the tests run as root, which ignores permissions;
  - `a_terminal_that_hangs_up_ends_the_editor` failed once under the full
    run and passed 3 of 3 times on its own.
- clippy (`-D warnings`) and fmt: clean.
- New tests (`apps/flash/src/plugins_tests.rs`):
  - `git_signs_mark_added_changed_and_removed_lines_and_follow_edits`:
    a changed, a removed and an added line; an edit moves the signs at
    once and they are worked out again after the pause;
  - `git_signs_see_the_index_after_staging`: staging from the panel
    clears the file's signs;
  - `git_signs_outside_a_repository_are_none_and_say_nothing`;
  - `git_model_diffs_lines_and_reads_hunk_headers`: equal texts, a
    first line added and removed, the limit, and git's headers (counts
    left out, a removal at the top).
- Two mutations were each caught by a test: no refresh after a panel
  action, and a pause longer than the test waits.
- **Measured** (release build, ad hoc): 200 changed lines spread over
  20,000 take 22 ms of the 50 ms command budget for the diff, the line
  tables included; 10 changed lines take 8 ms. At 400 changed lines it
  ran past the budget, hence the limit.
- **A first version ran out of memory** at 800 edits: it kept a copy of
  Myers's `v` table per round, as hash tables with negative keys, in the
  16 MiB shared VM. The trace is now one flat array of numbers, about
  limit² / 2 of them (80,000 at the limit).
- A bug in the WIP commit, fixed: the refresh after a panel action ran
  before the git command (outside its task), so the signs used the old
  index.

## Deferred minors

- Signs for a mixed hunk (more lines added than removed) are all `~`;
  gitsigns marks the extra lines `+`.
- The `git diff` fallback is not tested end to end; its parser is.
- A file whose index copy has CRLF endings while the buffer has LF (or
  the reverse) shows every line changed; `git diff` applies the
  repository's conversion, the Luau diff does not.
