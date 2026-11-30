# Stage 13e-1 — The remaining Neovim plugins, on the plugin API

Status: **done** (2026-11-30). Built on the owner's request of
2026-11-29 ("create plugins for next stage") and the standing "continue
without gate stops"; this report is for review afterwards. Branch
`stage-13e`, from `stage-13d`. Plan:
`docs/superpowers/plans/2026-11-29-stage-13e-neovim-plugins.md`
(`8a99a00`). How it was built: DECISIONS 163.

## Commits

| Task | Commit | What |
|---|---|---|
| plan | `8a99a00` | Design and plan, in two halves |
| T1 | `a43a7e0` | format (conform): `space l f`, on save, LSP as the fallback |
| T2 | `11cef47` | trouble: diagnostics, symbols, TODOs in a dock on `space q` |
| fix | `4d90ebf` | A save through the format plugin keeps `:w` then `:q`, and `:w <path>`, as they were |
| T3 | `ba88f19` | git: `]g` `[g`, stage, reset, preview, blame, browse on `space h` |
| T4 | `618175d` | The status line package, and todo's `]n` `[n` |
| T5 | `6a644ec` | rainbow delimiters |
| fix | `b8ccfb0` | git: a file opened by a relative path has signs, hunks and blame |

No new Rust dependency.

## What was built

- **format** (bundled; lazy, loaded on the first format or save):
  - **Formatters** come from the owner's conform table, picked by the
    editor's language or else the file's extension. Each step is the
    first of its programs found on `PATH`. The language server's
    `textDocument/formatting` is the fallback, with UTF-16 columns.
  - **One minimal proposal:** the common whole lines at the start and
    the end are left alone, and the cursor is put back by line and
    column.
  - **On save:** the plugin overrides `save`. A formatter that fails,
    times out or is missing still saves the text as it is, with a toast;
    so does an edit made while it ran. `:wq` quits after the save.
- **trouble** (bundled, no grants): a dock with four lists (every pane's
  files, the buffer, symbols, TODOs) and its own keys.
  - The lists follow edits and panes after 200 ms. Diagnostics arrive
    without an event, so they are looked at every second.
  - An unchanged list is not set again. Its own `set_text` would
    otherwise be an event that refreshes it again, forever.
- **git:** hunk navigation, stage (a zero-context patch through
  `git apply --cached --unidiff-zero`), reset (one proposal), preview,
  blame against the buffer's text (`--contents -`), browse, and line
  blame.
  - Signs and the blame text share git's marker namespace, so both are
    kept and drawn together.
  - The service `git.counts(ed, v)` returns `{branch, added, changed,
    removed}`. Git emits `git:changed` when they move.
- **todo:** `] n` / `[ n`, wrapping.
- **statusline** (a package, not bundled): segments for the branch with
  its diff, the diagnostics and the language. It starts git.
- **rainbow** (bundled, no grants, `space u r`): brackets in the lines
  on screen, by depth.

### Platform additions (each needed by a plugin above)

- **Manifest `overrides`:** a stub override loads a lazy plugin on the
  first run of the command. If the load fails, the command runs as if
  not overridden.
- **New handle methods:** `ed:language(v)`, `ed:target()`,
  `ed:granted(scope)`, `ed:set_focus(v)`, `ed:segments_stale()`, and
  `ed:run(name, arg?, count?, view?)`.
- **`ed:run_beneath(name)` with no arguments,** inside an override of
  that same command, passes the call on as it came, **as its caller**.
  With arguments, or for another command, it still acts as the plugin.
  (DECISIONS 163.)
- **The main loop** serves the requests that serving a plugin request
  queued, in the same pass (at most 8 rounds, as a replay).
- **Plugin resumes end with a flush:** timers, tasks and job and watch
  callbacks are followed by the editor's events. What they emit reaches
  hooks, and the segments they made stale are drawn, in that frame.

## Changes from the plan

- **No todo service:** trouble ships todo's own `scan.luau`. A lazy
  plugin has no service until it loads, so a service would have needed
  todo loaded first.
- **trouble has no grants:** its items come only from buffers a pane
  shows, so `open:.` was not needed.
- **The status line is not bundled.** Bundled, a plugin without commands
  loads at startup, which builds the VM in every session and broke the
  no-VM-by-default tests. It is a package, as Noctalia is. *(call)*
- **rainbow loads on `space u r`** (or `ed:run("rainbow-toggle")` in
  `init.luau`) for the same reason. todo's highlights start the same way
  (13c).
- **The new API above was not in the plan.** Each was found missing
  while building a plugin. Two were found by the PTY tests:
  - `:w` then `:q` asked about unsaved changes, because the save came a
    round late;
  - `:w <existing path>` was refused, because the plugin's
    `run_beneath` ran as the plugin.
- **format's default grants include `save`.** A plugin may not save
  without it. When the grant is revoked, the plugin installs no override
  and saving works as built in.

## Review Focus results

1. **A formatter that fails must not lose the save:**
   `format_failure_still_saves`, `format_without_grant_says_so` (a
   revoked grant still saves), and
   `a_save_override_that_fails_to_load_still_saves`.
2. **An edit while the formatter runs:** `format_stale_saves_current_text`
   (a real program thread; the edit lands mid-run).
3. **`:wq`:** `format_then_wq_quits`, plus the PTY tests
   `type_save_and_quit` and `wq_onto_an_existing_file_asks_and_no_keeps_running`.
4. **Staging with unsaved edits:** `stage_hunk_with_unsaved_edits`.
5. **Unbalanced brackets:** `rainbow_survives_unbalanced`.

## Tests

- Gate: `cargo fmt --all -- --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace`: **1755
  passed, 0 failed, 5 ignored**.
- New tests:
  - `run_beneath_without_arguments_passes_the_call_on_as_its_caller` (the
    pass-through, and that it is refused for another command or with
    arguments);
  - format: 10 tests;
  - trouble: 4;
  - git: 8;
  - todo: 1;
  - status line: 2;
  - rainbow: 3.
- `a_watch_calls_its_function_with_the_batch` (13d) failed once under
  full load and passed 3 of 3 runs on its own. It is inotify timing and
  was not touched.

## Manual run

Release build in tmux (120 × 20), in a scratch repository whose `a.rs`
differs from its commit. The init script loaded the status line and
turned rainbow on.
- The signs showed (`~ ~`) and the status line read
  `main +1 ~1  rust`.
- `] g` went to line 2.
- `space h b` showed the toast "not committed yet".
- `space h p` showed the hunk in a dock.
- `space h s` staged it: `git diff --cached` held it, and the status
  line dropped the counts.
- `space l f` ran the real `rustfmt`.
- `space q t` listed the TODO.
- `:wq` saved the formatted file.

The first run found the relative-path bug fixed in `b8ccfb0`: the file
was opened as `a.rs`, so git showed no signs, said "no hunks", and its
blame ran git with no file name.

## Deferred minors

- A hunk touching a last line with no newline is staged without
  `\ No newline at end of file`.
- Past the signs' limits (400 lines changed, 20,000 lines, 1 MiB), the
  hunks are `git diff`'s of the saved file. Staging one with unsaved
  edits there stages the buffer's lines at the saved file's positions.
- trouble lists only files a pane shows, not the workspace's diagnostics
  (`space D`, the native picker, has those).
- The status line's counts are drawn when git's event or the
  once-a-second look comes, not at once.
- Typing `:w` then a quick `:q` while a formatter runs asks about
  unsaved changes.
