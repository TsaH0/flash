# Plugin platform design: panes, files, processes, and the plugins on them

Date: 2026-11-29. From the owner's requests of 2026-11-29 (quoted as
"owner") and the owner's audit of the same day
(`flash_codebase_audit_emacs_grade_plugin_platform_panel_ui_redesign.html`,
"the audit"), whose plan changes the owner approved with notes. The
implementer's calls are marked *(call)*. Scope: Stage 13, the plugin
platform, in four parts (13a–13d), with the plugins built on each; the
Neovim keymap preset moves to Stage 14 *(call)*. **Approved by the owner
2026-11-29** ("Go ahead and fold these into the design doc and write the
13a plan").

## Intent

The owner wants the plugin system "super extensible", so that tools of the
size of Yazi, lazygit, a competitive-programming workspace or a Jujutsu
client are written as Luau plugins, open floating panes, and do everything
through the plugin API ("which can open a floating pane or something and
everything can be done using them"). First a file explorer on `space e`
("navigate around files, create files and all"), then a git interface on
`space g` ("see diff … branches and commits … modified and unstaged
files"). Every plugin in the owner's Neovim config must be replicable on
the platform (owner).

Success: the explorer and git plugins ship as `.luau` files that use only
the documented API, and a CP or `jj` plugin can be written the same way
without touching Rust.

## Goals (owner, in this order)

1. **13a, plugin core + the Yazi-style explorer** on `space e`: browse,
   create files and directories, rename, delete, yank/cut/paste, and open
   files into buffers. Also in 13a (audit, approved): panel layouts
   computed in Rust, hook filters and a shared event table, buffer- and
   pane-local key layers, a cap on resumed task time per frame, faster
   interrupt checks, and `:plugin-panel`.
2. **13b, processes + the git plugin** on `space g`: status (staged,
   unstaged, untracked), diffs, branches, commits; and a CP plugin.
3. **13c, decorations and editor data**: what gitsigns, todo-comments,
   trouble, indent guides, treesitter-context, rainbow delimiters,
   lualine, which-key and fidget need; plus inter-plugin services and
   events, hidden and read-only marker ranges, and toasts (audit).
4. **13d, terminal pane, network, secrets, file watching, a theme API**:
   what Snacks' lazygit/terminal, cptui's receiver, Noctalia live colors,
   lean.nvim and marimo.nvim need.

Each part is planned, built and approved on its own, as every stage is
(PLAN §3). A separate performance stage (below) takes the audit's other
speed items.

## Non-goals

- A widget toolkit (approach B below) or raw cell drawing for plugins.
- Plugins on the per-key path of ordinary typing: hooks stay light and
  filtered in Rust; the platform's work happens on commands, pane keys,
  and completions of I/O.
- A plugin manager that downloads plugins (plugins are local files).
- Porting Neovim's Lua API; names follow Flash's existing API.
- The audit's three-zone status bar: the owner keeps the flat one-row
  status line (`4cb5e1a`); `ui.statusline.<mode>` is refused (`b333b78`).
- One VM per plugin (owner: "keep a single shared VM for now … revisit
  separate VMs only if we hit real contention").

## Anti-goals

- **Ambient authority.** A plugin reaches files, programs, the network or
  secrets only through a grant naming what it may reach (owner: "narrow
  grants"). A missing grant fails with a message naming the config line
  to add, never silently.
- **Blocking the main thread on I/O.** Every file, process and network
  call runs off the main thread; a plugin waits for it in a task.
- **Leaks across unload.** Every pane, panel, buffer, local key layer,
  task, process, timer and pending request is owned by its plugin and
  ended on unload (Stage 12a's ownership rule, extended).
- **Typing latency regressions.** The standing benchmark with no plugin
  and with the bundled plugins loaded but idle stays within noise of
  Stage 12.

## Constraints (from the code as it is)

- One Luau VM for all plugins, on the main thread, with time limits per
  entry and one memory limit for the VM (Stage 12). Host functions must
  be bounded: the interrupt cannot pre-empt Rust code.
- The interrupt reads `Instant::now()` at every safepoint, making a tight
  pure-Luau loop 5.3× slower (12b M3).
- Each hook builds its own event tables for a dispatch
  (`boundary.rs::hook_body`), and every hook wakes on every event of its
  kinds, in every buffer.
- The 12c sandbox: no `os`, `io`, `require`; plugins may not open files,
  write other paths or use the clipboard; grants cover only `save` and
  `shell`, bound to the plugin's source file (DECISIONS 127, 150).
- The screen is a binary tree of tiles (`editor/tiles.rs`); there are no
  floating views. The LSP popup and the picker are drawn as overlays by
  `flash-term`.
- Documents can be read-only (`Document::set_read_only`); the compile
  output is a pathless, read-only document the editor fills.
- Key layers are per (owner, mode) and global (`keymap.rs`); there are no
  buffer- or view-local layers.
- I/O happens in `apps/flash` (requests, the picker worker, the shell
  runner with process groups in `runner.rs`); `flash-core` does no I/O.
- Replay serves requests live (`flash_app::replay::serve`); results of
  I/O are not in the trace.

## Approaches

- **A. Buffers and floating panes (chosen by the owner).** Plugins make
  scratch buffers, fill them, style them with markers (later virtual
  text), and show them in panels: floating groups of panes or docks, laid
  out by Rust, with local keys. Reuses documents, views, layout, markers,
  syntax and keymaps; editable panels come almost free; the owner's Neovim
  plugins are built this way, so they port closely. Its cost, plugins
  laying out their own panes, is removed by Rust-computed panel layouts
  (audit, approved).
- **B. A widget toolkit.** Native lists/columns described by plugins.
  Consistent and fast, but a UI framework to design and keep, editable
  areas are hard, and each new widget needs Rust: the opposite of the
  owner's "super extensible".
- **C. A terminal pane only.** Runs the real lazygit/yazi/cptui. Full
  features at once, but those are not plugins, cannot open files into
  Flash's buffers without a side channel, and a terminal emulator is
  large. Kept as one capability in 13d, not the foundation.

## The Neovim config, and where each part lands

Inspected 2026-11-29: `~/.config/nvim` (specs, `lazy-lock.json`, the Lua
modules) and `~/Projects/cptui` (its Neovim and Greed plugins).

| Already native in Flash | Gaps, native work (outside this design) |
|---|---|
| Telescope's file, grep, buffer, jump, symbol, diagnostic pickers; flash.nvim labels; mini surround, text objects, pairs; Tree-sitter highlight and objects; LSP go-to and hover; blink LSP completion; `compile.lua`; Snacks words (`cursor-word`); yank highlight; multicursor; comments | Marks and git pickers, LSP rename, code actions, signature help, snippet/path/buffer completion |

| Plugin or module | Needs | Part |
|---|---|---|
| `explorer.lua` (Yazi-style) | panels, buffers, local keys, files, open, input/confirm | 13a |
| `write.lua` (autosave) | focus and buffer events, timers, `save` grant | 13a |
| git (owner's lazygit request) | processes, diff buffers | 13b |
| cptui (Greed version: 6 modules) | multi-file plugins, processes (long-lived too), files, JSON, hashing | 13a–13b (its network and secrets: 13d) |
| conform | process with stdin/stdout, before-save event, `propose` | 13b |
| gitsigns, blame, gitbrowse | processes, gutter signs, hunk objects, open a URL | 13b–13c |
| trouble, todo-comments, grug-far | diagnostics/symbols reads, a plugin picker, docks, project edits | 13c |
| lualine, which-key, fidget, noice | status-line segments, the pending-key state, LSP progress, toasts, a popup command line | 13c |
| indent guides (Snacks), treesitter-context, rainbow-delimiters | visible-range decoration providers, virtual text, a sticky header, syntax-tree queries | 13c |
| Snacks lazygit and terminal | terminal pane | 13d |
| Noctalia live colors (`theme.lua`) | file watching, theme API | 13d |
| lean.nvim, marimo.nvim | custom LSP requests, info panes, long-lived processes | 13c–13d |
| bufferline | disabled in the owner's spec | — |

## Platform design

### 1. Plugin packages (13a)

- A plugin is a file (as today) or a **directory** with `plugin.toml` and
  `init.luau`. `require("./ui")` loads another module of the same
  directory, once, sandboxed like the rest; no path outside it, no `..`.
- `plugin.toml`: `name`, `api` (the API version it was written for),
  `capabilities` it asks for (see 2), and optional `commands` and `keys`
  for **lazy loading**: Flash registers stubs and loads the plugin on its
  first use, so idle bundled plugins cost no VM work *(call: cptui and
  the owner's lazy.nvim setup both load on command)*.
- **Bundled plugins** (explorer, then git, …) live in `plugins/` in the
  repo, are compiled into the binary, and load lazily by default.
  `[plugins] disabled = ["explorer"]` turns one off. A file of the same
  name in the user's plugin directory replaces the bundled one *(call)*,
  without the bundled one's default grants (2).
- A package's identity for grants is its directory plus a hash of its
  files, as 12c binds a grant to the source file; a bundled plugin's is
  `bundled:<name>`.

### 2. Narrow grants (13a; owner: "narrow grants")

The manifest asks; the user's config grants:

```toml
[plugins.explorer]
allow = ["fs.read:~", "fs.write:~", "fs.trash:~", "open:~"]

[plugins.git]
allow = ["run:git", "fs.read:.", "open:."]
```

- Scopes: `fs.read:<dir>`, `fs.write:<dir>` (create, write, rename, copy
  into, remove), `fs.trash:<dir>`, `open:<dir>` (open files into
  buffers), `run:<program>` (by name, resolved on `PATH` once, or an
  absolute path), `net:<host>`, `secret:<name>`, plus 12c's `save` and
  `shell`. `~` is the home directory, `.` the directory Flash started in.
- Checked in Rust on every call: the path is made absolute and its
  existing ancestors resolved through symlinks before the prefix check,
  so `..` and links cannot leave the scope. The check-then-use race
  (a link swapped in between) is a recorded limit; operations open with
  `O_NOFOLLOW` where the platform allows *(call)*.
- A call outside the grant fails with
  `plugin explorer may not write /etc/x: add "fs.write:/etc" to [plugins.explorer] allow`.
- **Default grants (owner).** Only the compiled-in bundled plugins have
  defaults: the explorer `fs.read:~`, `fs.write:~`, `fs.trash:~`,
  `open:~`; git (13b) `run:git`, `fs.read:.`, `open:.`. Never to a user
  file that replaces a bundled plugin, which needs explicit config. A
  `[plugins.<name>] allow = […]` in the config replaces the default, so
  `allow = []` revokes it. `:plugin-panel` marks a grant that comes from
  the defaults as such.

### 3. Tasks: waiting without blocking (13a)

- `ed:task(fn)` runs `fn` as a coroutine. Inside it, I/O calls
  (`ed:fs_list`, `ed:input`, `ed:run`, …) yield until their result
  arrives, so plugin code reads top to bottom:

  ```lua
  ed:task(function(ed)
      local entries = ed:fs_list(dir)
      if ed:confirm("Move " .. name .. " to the trash?") then
          ed:fs_trash(path)
      end
  end)
  ```

- Each resume is a new entry with a fresh time budget; time spent waiting
  counts against nothing. Results arrive through the existing
  request/response path and resume the task on the main thread.
- **Per-frame cap (audit, approved):** the resumes in one frame take at
  most 2 ms together *(call: the number)*; the rest wait for the next
  frame, oldest first, so a burst of completions never stalls typing.
- Bounds: at most 64 live tasks and 32 outstanding requests per plugin
  *(call)*; results are size-capped (a listing at most 100,000 entries, a
  read at most 10 MiB, as the picker's preview). Unload cancels a
  plugin's tasks and drops their pending results.
- Outside a task, I/O calls raise "only in a task".

### 4. Scratch buffers (13a)

- `ed:buffer{name, text?, language?, read_only?}` makes a pathless
  document owned by the plugin, named for the status line
  (`yazi:///home/x`). `read_only` refuses the user's edits; the owner
  plugin still replaces its text (`ed:set_text(buf, text)` as one
  change, not in undo history *(call)*). `language` makes the syntax
  worker highlight it (file previews, diffs).
- Buffers are closed on unload, and hidden from the buffer picker
  unless the plugin asks *(call)*.

### 5. Panels: pane groups and docks, laid out in Rust (13a; audit, approved)

Plugins describe a panel; Rust computes every rectangle, on open and on
every resize, with no Luau call.

- **Float groups.** `ed:panel{kind = "float", title?, panes = {{buffer,
  width = "22%"}, {buffer, width = "33%"}, {buffer}}, collapse_below = 85,
  footer?}`: one rounded frame centred over the tiles, its panes side by
  side, separated by internal hairlines (`│` with `┬`/`┴` junctions), a
  header row in the frame's top border (title, then the plugin's text
  such as a path and a counter) and an optional footer row in the bottom
  border (key hints). Under `collapse_below` columns, only the pane
  marked `primary` shows. A pane with no width takes the rest.
- **Docks.** `ed:panel{kind = "dock", side = "bottom" | "left" | "right",
  size = "28%" | 12, panes = {...}}`: a region taken from the tile area
  (the tiles resize; nothing is covered), for output, diagnostics, test
  results. One dock per side; a second replaces the first *(call)*.
- A panel returns a `Panel` with `pane(i)` (each pane is an ordinary
  `View`), `set_title`, `set_header`, `set_footer`, `focus(i)` and
  `close()`. Borders, titles and hairlines draw in `ui.panel.border`,
  `ui.panel.title`, `ui.panel.footer` *(call: names)*.
- Focus moves into a panel that asks for it; closing a focused panel
  returns focus to the view focused before. A float panel is not in the
  tile tree: `:split`, `space w` and the jump commands ignore it.
- A **`cursor-line`** view option (off by default) draws the cursor's
  line in `ui.cursor-line`; list panes turn it on.
- The renderer draws docks with the tiles, float panels after them; the
  picker and the LSP popup stay above both.

### 6. Buffer- and pane-local key layers (13a; audit, approved, with the owner's note)

- `ed:bind_local(target, mode, {keys = command, …})`, where `target` is
  a buffer or a pane: a layer keyed by **(owner, target, mode)**, so
  several plugins can each attach local keys to the same buffer (owner:
  "so multiple plugins can attach local keys to the same buffer cleanly
  later"). Passing an empty table removes the plugin's layer there.
- Resolution: a pane's layers, then its buffer's, then the global layers
  (12c's ranking among owners within each level), then the defaults. A
  focused pane in normal mode with local keys is how the explorer gets
  `j`, `l`, `a`, `d` without a mode of its own.
- Local layers are compiled into tries lazily and cached per (target,
  mode); a key in a view with no local layers costs what it does today.
- They go when their target closes or their owner unloads.

### 7. Hooks filtered in Rust, one event table per round (13a; audit, approved)

- `ed:on(kinds, {buffer?, pane?, mode?, language?}, fn)`: Rust matches
  the filter before entering the VM, so an event outside it costs no
  Luau call.
- The event tables for a dispatch are built once, frozen
  (`table.freeze`), and passed to every hook of that dispatch. A hook
  that wants to keep data copies it.

### 8. A cheaper interrupt (13a; audit, approved)

The interrupt counts safepoints and reads the clock every 256 *(call:
measured, the bound is a runaway stopping within 1 ms of its budget)*.
Target: a tight loop within 1.5× of no interrupt, against 5.3× now.

### 9. Asking the user (13a)

`ed:input{prompt, default?}` → string or nil, and `ed:confirm(text)` →
boolean, in tasks; drawn with the existing prompt and question modes.

### 10. Files (13a)

On a new file worker in `apps/flash`, all in tasks, all through grants:

| Call | Result |
|---|---|
| `fs_list(dir, {hidden?})` | `{name, kind, size, mtime, link_target?}` per entry, at most 100,000 |
| `fs_stat(path)` | the same fields, or nil |
| `fs_read(path, {max_bytes?})` | text, or nil and `"binary"` / `"too large"` |
| `fs_write(path, text)` | written atomically (temp file and rename) |
| `fs_mkdir(path)` | with parents |
| `fs_create(path)` | an empty file; fails if it exists |
| `fs_rename(from, to, {overwrite?})` | no overwrite by default |
| `fs_copy(from, to, {overwrite?})` | directories recursively; bounded (100,000 entries, 1 GiB) |
| `fs_trash(path)` | to the freedesktop trash (`~/.local/share/Trash`) |
| `fs_remove(path, {recursive?})` | permanent |

Plus `path` helpers in Luau (join, parent, name, extension), no grant.

### 11. Opening files (13a)

`ed:open(path, {target = "here" | "split" | "vsplit"})`, through
`open:<dir>`. It reverses 12c's "plugins never open files" for granted
plugins only.

### 12. Events and timers (13a)

New event kinds: `buffer-opened`, `buffer-closed`, `saved`,
`focus-gained`, `focus-lost`, `resize`. `ed:after(ms, fn)` and
`ed:every(ms, fn)` timers through the editor's deadline (`tick_at`), so
replay keeps their times; owned and cancelled on unload.

### 13. `:plugin-panel` (13a; audit, approved, with the owner's note)

A bundled plugin on the platform's own API, opened with `:plugin-panel`:
one row per plugin (loaded or lazy, its hook and command cost in µs per
key over the last 1,000 events, its grants, each default grant marked
`(default)`), the **total** VM heap in the header (owner: one shared VM,
no per-plugin memory), and keys to reload, unload, and show the plugin's
last errors. It replaces `:plugin-list`'s one-line message
(`:plugin-list` stays). Per-plugin cost is measured in Rust around each
entry; the counters cost two clock reads per entry, already taken for
the budget.

### 14. Processes and libraries (13b)

- `ed:run{cmd = {"git", "status", "--porcelain=v2"}, cwd?, stdin?,
  timeout_ms?, max_output?}` → `{code, stdout, stderr}`; no shell; the
  program must be granted (`run:git`).
- `ed:spawn{cmd, cwd?, on_stdout?, on_stderr?, on_exit?}` → a `Job` with
  `write`, `close_stdin`, `kill`: long-lived processes (cptui's receiver,
  formatters, watchers). Built on `runner.rs`'s process groups.
- Output caps (default 16 MiB per run), a timeout (default 30 s), at
  most 8 live jobs per plugin *(call)*.
- `json.encode/decode`, `hash.sha256`, as Luau libraries without grants.

### 15. Decorations, editor data, composition (13c, outline)

Virtual text (end of line, inline, overlay), a sign column, line
highlights; **visible-range providers** (a callback asked for the lines
on screen after a scroll or an edit, bounded like the renderer's own
work); a sticky header row per view; reads of diagnostics, symbols and
the syntax tree (bounded queries); custom LSP requests; status-line
segments in the one-row status line, cached by revision; a plugin picker
(`ed:pick{items, preview}`); the pending-key state; progress messages
and **toasts** (bottom-right, ephemeral). From the audit: **services and
events between plugins** (`ed:provide(name, table)` / `ed:service(name)`
with frozen method tables, `ed:emit("git:changed", data)`), and marker
flags **`invisible`** (layout skips the range: folding, concealment) and
**`read_only`** (a commit touching it is refused: a commit-message buffer
with read-only headers, REPL prompts). Designed when 13c is planned.

### 16. Terminal pane, network, secrets, watching, themes (13d, outline)

A terminal pane (a PTY and a terminal-emulator crate, a new dependency
named in its plan); `net:<host>` HTTP; `secret:<name>` from the config or
the environment; file watching; setting theme scopes at runtime. Designed
when 13d is planned.

### The performance stage (audit, approved; after 13a, before or with 13b)

Each measured, the simplest that meets its target kept (PLAN §3.5):
- grid cells without drop glue (`flash-term/src/grid.rs`: a `Copy` cell
  with clusters in a per-frame arena; the 7b→7c render p50 went from
  about 100 µs to 247 µs);
- an ASCII fast path for unwrapped long lines (End on a 1 MB line takes
  37.6 ms; Neovim 20 ms);
- cancellation of a started document search (chunked, with matches
  across chunk edges kept);
- fewer copies in plugin calls (`ed:text`, `ed:ranges`, cached marker
  namespaces);
- redrawing only views that changed: measured once float panels exist,
  then decided.

## The bundled plugins

### Explorer (13a), `space e`

One float panel with three panes, as the owner's `explorer.lua` but in a
single frame (audit, approved): parent (22%), current (33%, primary),
preview (the rest); only the current pane under 85 columns. The header
shows `Explorer`, the directory and `n/m`; the footer the main keys. It
opens at the focused buffer's directory with that file selected;
`space e` again closes it.

```
╭─ Explorer ─── ~/Projects/flash/crates/flash-plugin/src ──────── 3/9 ─╮
│ flash-core/  │  api.rs                │  1 //! The boundary         │
│ flash-lsp/   │ ▸ boundary.rs    19 KB │  2 use std::cell::Cell;     │
│ ▸ flash-plu… │  lib.rs          15 KB │  3 use std::time::Instant;  │
╰─ [a] New  [r] Rename  [d] Trash  [space] Mark  [C-v] VSplit  [?] Keys ╯
```

| Keys | Action |
|---|---|
| `j` `k`, `gg` `G`, `C-d` `C-u` | move, first/last, page |
| `l` `right` `ret`; `h` `left` `-` | enter a directory or open a file; parent |
| `C-s` / `C-v` | open in a split / vsplit |
| `.` / `/` / `R` | hidden files / filter names / refresh |
| `a` | create: a name ending in `/` makes a directory, parents included |
| `r` | rename or move |
| `space` | mark entries (several at once, as Yazi) |
| `y` / `x` / `p` | yank (copy) / cut / paste into this directory |
| `d` | move to trash, after a confirmation *(owner's Neovim behaviour)* |
| `D` | delete permanently, after a confirmation *(call)* |
| `Y` | copy the path to the clipboard (a `clipboard` grant, not a default) *(call)* |
| `~` | home directory |
| `q` `esc` `space e` | close |
| `?` | the keys |

The preview shows a file's start, highlighted by its language, a
directory's listing, or a placeholder (binary, too large, unreadable).
Opened files are ordinary buffers.

### Git (13b), `space g`

Designed with 13b's plan; the owner's minimum: status in sections
(staged, unstaged, untracked) with stage/unstage per file, diffs of a file
(worktree↔index, index↔HEAD) in a highlighted read-only buffer, branches
(list, check out, create), the commit log with each commit's files and
diff, and writing a commit message in a buffer. Destructive actions
(discard changes, force anything) ask first.

### CP (13b)

Built on the same API as cptui's Greed plugin: problems and tests on
disk, compile and run against the samples, verdicts and diffs in a dock.
Its Competitive Companion receiver needs `spawn` (13b) or `net` (13d).

## Performance

- No Luau on the per-key path of ordinary typing; the standing benchmark
  with the bundled plugins lazy-loaded is within noise of Stage 12.
- A filtered hook costs nothing for an event outside its filter; a hook
  round builds its event tables once.
- A tight Luau loop with the interrupt is within 1.5× of one without.
- Opening the explorer on a directory of 1,000 entries draws its first
  frame within 16 ms of the key on the release build, the listing done
  off the main thread *(call: the number is measured in 13a and becomes
  the bound)*.
- Panels cost the renderer only the cells they cover; measured with the
  render benchmarks.

## Testing

- Each API: unit tests in `flash-plugin` (grants allowed and refused,
  default grants and their revocation, `..` and symlink escapes, a
  program not granted, caps, unload ending tasks, buffers, panels, local
  layers and jobs).
- Core: panel layout at many sizes (property tests: panes tile the frame
  exactly, collapse below the width), docks resizing tiles, focus return,
  local key resolution order, hook filters, the frozen event table.
- The explorer: pty tests on temporary directories (create, rename,
  copy, cut, paste, trash, delete, open).
- Replay: requests are served live, as the picker's are; a session that
  touched files replays only if the files are the same (documented).

## What is left to the builder

Exact Luau names where this design gives none; worker thread layout;
the format of the grant-hint message; panel border glyphs and scope
names; how lazy stubs show in the command palette; the split of 13a into
3–6 subtasks.

## Decisions taken (2026-11-29)

- Approach A (owner).
- Narrow grants (owner).
- Default grants for the compiled-in explorer and git only; config
  replaces them; `allow = []` revokes; marked in `:plugin-panel` (owner).
- The audit's plan changes, as tabled to the owner (owner): panels in
  Rust, local key layers keyed by (owner, target), hook filters and a
  frozen shared event table, the per-frame task cap, a cheaper
  interrupt, `:plugin-panel` with total heap and per-plugin cost and
  grants; services, events, hidden/read-only ranges and toasts in 13c; a
  separate performance stage; damage compositing measured first; the
  three-zone status bar declined; one shared VM kept.
