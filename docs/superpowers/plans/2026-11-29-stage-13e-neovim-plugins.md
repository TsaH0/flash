# Stage 13e — The remaining Neovim plugins: Design and Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans
> (the owner works natively, no subagents). Steps use `- [ ]`.

> The owner asked on 2026-11-29 to "create plugins for next stage". The
> spec's table (`docs/superpowers/specs/2026-11-29-plugin-platform-design.md`,
> "The Neovim config, and where each part lands") lists what is left after
> 13a–13d. This stage builds those plugins. It was written without the
> owner's review, under the standing "continue without gate stops"
> (DECISIONS 157 onwards). Each *(call)* is one the owner may want to
> revisit. Each half ends in a stage report and a DECISIONS entry.

**Goal:** conform, trouble, gitsigns' hunk actions with blame and
gitbrowse, todo-comments' jumps, lualine's segments and
rainbow-delimiters, as Luau plugins on the existing API (13e-1). Then the
core pieces that indent guides, treesitter-context, fidget and grug-far
need, and those plugins (13e-2, planned after 13e-1).

**Architecture:** plugins only in 13e-1. One small API addition
(`ed:language`), plus services between plugins (`ed:provide`, 13c) for
what one plugin knows and another shows: git's hunks for the status
line, todo's items for trouble.

**Tech stack:** Luau (bundled packages under `plugins/`), the 13a–13d
API. No new Rust dependency.

**Spec:** the platform spec above, its Neovim table, and the owner's
`~/.config/nvim/lua/plugins/{editor,lsp,ui}.lua` (read 2026-11-29).

DECISIONS continue at **163**. Branch `stage-13e`, from `stage-13d`.

## Global constraints (as 13a–13d)

- No Luau on the per-key path of ordinary typing, beyond a hook that
  re-arms a timer.
- Every registration is owned and removed on unload.
- **Keys follow the Helix keymap** (the Neovim preset is Stage 14). A
  plugin's keys go only where the default keymap leaves them free
  (`space`: `a h i l m n o p q r u z`, and most capitals; brackets: `g h
  n o`).
- **Default grants:** only for programs that touch the user's own files
  in the start directory, each listed in the report *(call: the owner
  gave defaults to the explorer and git; 13d added the terminal)*.
- Rust minimum stays 1.89.

## Review Focus

1. **A formatter that fails, times out or is missing must not lose the
   save:** the file is saved unformatted and the message says why. Test:
   `format_failure_still_saves`.
2. **An edit while the formatter runs:** the format is dropped (the
   proposal is stale) and the text as it now is gets saved. Test:
   `format_stale_saves_current_text`.
3. **`:wq` with format on save** writes the formatted text, then quits.
   Test: `format_then_wq_quits`.
4. **Staging a hunk of a buffer with unsaved edits** stages exactly that
   hunk's buffer lines, and the signs follow. Test:
   `stage_hunk_with_unsaved_edits`.
5. **Unbalanced brackets** (more closers than openers, a file starting
   mid-block) give no error and no negative depth. Test:
   `rainbow_survives_unbalanced`.

## Design

### D1. `ed:language(v)` *(13e-1)*

Returns the name of the view's document language (as in an `on` filter
and `ed:buffer{language}`), or nil. Pure read.

### D2. format (conform) *(13e-1)*

- **Formatters by language**, from the owner's conform table: lua
  `stylua -`, python `ruff format -` (after `ruff check --select I --fix
  -`), rust `rustfmt --emit stdout`, go `gofmt`, c/cpp `clang-format`
  (`--style=file` when a `.clang-format` or `_clang-format` is found up
  from the file, else the owner's LLVM, two spaces), sh/bash `shfmt -`,
  fish `fish_indent`, javascript/typescript/json `biome format
  --stdin-file-path=<file>` then `prettier --stdin-filepath <file>` (the
  first found on `PATH`), css/html/markdown/yaml `prettier`, toml `taplo
  fmt -`. A formatter reads stdin and writes stdout; a non-zero exit is a
  failure with its stderr.
- **LSP fallback:** no formatter on `PATH` for the language, and a
  server attached: `textDocument/formatting` (tab width and spaces from
  the view's options), its `TextEdit`s turned into one proposal.
- **Applying:** the whole text is replaced in one `propose` at the
  revision read, so the format is one undo step. A text unchanged is not
  proposed. The selection is kept as line and column where it can be.
- **Commands and keys:** `format` (`space l f`), `format-toggle`
  (`space u f`, says "format on save on/off"). Option `format-on-save`
  (bool, default true); json and jsonc are not formatted on save unless
  `format-json-on-save` is set *(as the owner's config)*.
- **On save:** the plugin overrides `save`. With format on save off, or
  for a pathless or read-only buffer, it runs the save beneath at once.
  Otherwise, in a task: format (1 s timeout), then save. The task's save
  runs `save` again with a pass flag set for that view, so the override
  runs the save beneath without formatting. A failure or a stale
  proposal saves the current text and says why.
- **Grants (defaults):** `run:` for each formatter named above,
  `fs.read:.` *(call)*.

### D3. trouble *(13e-1)*

- A bottom dock (30%) listing, one per row: diagnostics of every open
  file buffer (`space q q`), of the focused buffer (`space q b`), the
  focused buffer's symbols (`space q s`, from `ed:symbols`, indented by
  depth), or TODOs (`space q t`, from todo's service).
- Rows: `E path:line:col message` (`W`, `I`, `H` by severity), sorted by
  severity then path then line; a header row per file.
- Keys in the dock: `j`/`k` move, `ret` opens the item (focuses its view
  or opens the file) and moves the cursor there, `p` previews without
  leaving the dock, `r` refreshes, `q`/`esc` closes. The same `space q x`
  key toggles the same list.
- It refreshes on `document` and `view` events (debounced 200 ms) while
  open. Default grant `open:.`, to show an item whose buffer no pane
  shows *(call)*.

### D4. git: hunks, blame, browse *(13e-1)*

In `plugins/git`, over the hunks its signs already compute (kept per
view with the revision they were made for):
- `] g` / `[ g` go to the next/previous hunk's first line (wrapping),
  as Helix's `]g`.
- `space h s` stages the hunk at the cursor: a unified-diff patch with
  zero context built from the index lines and the buffer lines, applied
  by `git apply --cached --unidiff-zero -`. Signs refresh.
- `space h r` resets the hunk at the cursor: its buffer lines replaced by
  the index's, one proposal.
- `space h p` previews the hunk in a toast-sized float: the removed and
  added lines with `-`/`+`.
- `space h b` blames the cursor's line (`git blame -L n,n --porcelain`):
  a toast `<author>, <date>: <summary>` (or "not committed yet").
- `space h B` builds the web URL of the file at `HEAD` and the cursor's
  line from `git remote get-url origin` (GitHub, GitLab, Codeberg forms;
  ssh remotes rewritten). With a `run:xdg-open` grant it opens it;
  otherwise the message shows the URL *(call: not a default grant)*.
- `space u b` toggles line blame: end-of-line virtual text on the cursor
  line, 500 ms after the cursor rests (a timer re-armed by a selection
  hook).
- **Service** `git` (`ed:provide`): `counts(v)` →
  `{branch, added, changed, removed}` or nil, from what is kept (no git
  run).

### D5. todo jumps and service *(13e-1)*

`] n` / `[ n` go to the next/previous TODO, FIXME or NOTE in the buffer
(the whole buffer, scanned in batches as the picker does). Service
`todo`: `items(v)` → `{line, col, tag, text}`.

### D6. statusline (lualine) *(13e-1)*

Segments, in order: `branch` (` main`), `diff` (`+3 ~1 -2`, from git's
service, omitted when all zero), `diagnostics` (`E2 W1`, from
`ed:diagnostics`), `language`. Segments rerun only on a new view,
revision or mode (13c), so the counts can lag a server's diagnostics
until the next edit *(call)*. Lualine's mode, file name and position are
already in the status line. No grants.

### D7. rainbow delimiters *(13e-1)*

On `visible` events: the brackets `()[]{}` in the lines on screen
coloured `ui.rainbow.1`…`ui.rainbow.6` by depth. The depth at the first
visible line comes from a scan of at most 2,000 lines above it (cached
per view and revision). Brackets inside strings and comments are not
told apart *(call: no API for highlight scopes)*. Default theme: the six
ANSI colours red, yellow, blue, magenta, green, cyan. No grants.

### 13e-2 (outline, planned after 13e-1)

Overlay virtual text (indent guides and Snacks' scope); a sticky header
per view (treesitter-context, 3 lines); LSP `$/progress` as events
(fidget); a project search-and-replace dock on `rg` (grug-far). noice's
popup command line, lean.nvim and marimo.nvim are left out *(call)*.

## File structure

| File | Change |
|---|---|
| `crates/flash-plugin/src/api.rs` | `ed:language` |
| `plugins/format/{plugin.toml,init.luau,formatters.luau}` (new) | D2 |
| `plugins/trouble/{plugin.toml,init.luau}` (new) | D3 |
| `plugins/git/{init.luau,model.luau,plugin.toml}` | D4 |
| `plugins/todo/{init.luau,plugin.toml}` | D5 |
| `plugins/statusline/{plugin.toml,init.luau}` (new) | D6 |
| `plugins/rainbow/{plugin.toml,init.luau}` (new) | D7 |
| `crates/flash-core/src/editor/default-config.toml` | `ui.rainbow.*` |
| `apps/flash/src/bundled.rs` | the new packages and defaults |
| `apps/flash/src/plugins_tests.rs` | the tests |
| `docs/reference/plugins.md`, `docs/DECISIONS.md`, `docs/stages/stage-13e-1.md` | docs |

---

## 13e-1

### Task 1: `ed:language` and the format plugin

**Interfaces — produces:** `ed:language(v) -> string|nil`; commands
`format`, `format-toggle`; options `format-on-save`,
`format-json-on-save`.

- [ ] Tests first (`plugins_tests.rs`, a stub formatter script in a temp
  dir put in `Plugins::which`): `language_of_a_view` (a `.rs` buffer →
  `"rust"`), `format_replaces_text_as_one_undo_step`,
  `format_on_save_formats_then_saves`, `format_failure_still_saves`
  (Review Focus 1: a stub exiting 1; the file on disk is the unformatted
  text; the message names the formatter), `format_stale_saves_current_text`
  (Review Focus 2), `format_then_wq_quits` (Review Focus 3),
  `format_toggle_and_json_skip`, `format_without_grant_says_so`.
- [ ] Implement; `cargo test -p flash --lib format`.
- [ ] Commit `Formatting as a plugin: space l f and on save, by language, LSP as the fallback`.

### Task 2: trouble

- [ ] Tests first: `trouble_lists_project_diagnostics_by_severity`
  (diagnostics set on two buffers through the core's test hook),
  `trouble_buffer_and_symbols` (symbols from a stub), `trouble_ret_jumps`,
  `trouble_toggles_and_refreshes_after_an_edit`, `trouble_todos_from_the_service`.
- [ ] Implement; commit `Trouble as a plugin: diagnostics, symbols and TODOs in a dock on space q`.

### Task 3: git hunks, blame, browse, and its service

- [ ] Tests first (a temp repository, as the git tests):
  `hunk_navigation_wraps`, `stage_hunk_with_unsaved_edits` (Review
  Focus 4: `git diff --cached` holds exactly that hunk),
  `reset_hunk_restores_the_index_lines`, `blame_line_toast`,
  `browse_url_forms` (model tests for https and ssh remotes),
  `browse_without_grant_shows_url`, `git_service_counts`.
- [ ] Implement; commit `Git hunks: ]g [g, stage, reset, preview, blame and browse on space h`.

### Task 4: todo jumps, statusline

- [ ] Tests first: `todo_next_prev_wrap`, `todo_service_items`,
  `statusline_segments_show_branch_diff_diagnostics_language`,
  `statusline_without_git_shows_the_rest`.
- [ ] Implement; commit `A status line plugin and todo jumps: branch, diff, diagnostics, language; ]n [n`.

### Task 5: rainbow delimiters

- [ ] Tests first: `rainbow_colours_by_depth`, `rainbow_depth_from_above_the_screen`,
  `rainbow_survives_unbalanced` (Review Focus 5),
  `rainbow_follows_an_edit`.
- [ ] Implement (theme defaults in `default-config.toml`); commit
  `Rainbow delimiters as a plugin: brackets on screen coloured by depth`.

### Task 6: docs, the 13e-1 report

- [ ] `docs/reference/plugins.md` (`ed:language`, each plugin's keys and
  grants), `docs/stages/stage-13e-1.md`, DECISIONS 163.
- [ ] Gate: `cargo fmt --all -- --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace`; a manual run
  in tmux (`space l f` on a Rust file, `space q q`, `] g`, `space h b`,
  the status line) recorded in the report.
- [ ] Commit `docs: Stage 13e-1 report and DECISIONS 163`.
