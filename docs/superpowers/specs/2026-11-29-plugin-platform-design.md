# Plugin platform design: panes, files, processes, and the plugins on them

Date: 2026-11-29. From the owner's requests of 2026-11-29 (quoted as
"owner"); the implementer's calls are marked *(call)*. Scope: a new stage
after Stage 12, the plugin platform, in four parts (13a–13d), with the
plugins built on each. **Awaiting the owner's approval.**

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
   files into buffers.
2. **13b, processes + the git plugin** on `space g`: status (staged,
   unstaged, untracked), diffs, branches, commits; and a CP plugin.
3. **13c, decorations and editor data**: what gitsigns, todo-comments,
   trouble, indent guides, treesitter-context, rainbow delimiters,
   lualine, which-key and fidget need.
4. **13d, terminal pane, network, secrets, file watching, a theme API**:
   what Snacks' lazygit/terminal, cptui's receiver, Noctalia live colors,
   lean.nvim and marimo.nvim need.

Each part is planned, built and approved on its own, as every stage is
(PLAN §3).

## Non-goals

- A widget toolkit (approach B below) or raw cell drawing for plugins.
- Plugins on the per-key path of ordinary typing: hooks stay light, and
  the platform's work happens on commands, pane keys, and completions of
  I/O.
- A plugin manager that downloads plugins (plugins are local files).
- Porting Neovim's Lua API; names follow Flash's existing API.

## Anti-goals

- **Ambient authority.** A plugin reaches files, programs, the network or
  secrets only through a grant naming what it may reach (owner: "narrow
  grants"). A missing grant fails with a message naming the config line
  to add, never silently.
- **Blocking the main thread on I/O.** Every file, process and network
  call runs off the main thread; a plugin waits for it in a task.
- **Leaks across unload.** Every pane, buffer, task, process, timer and
  pending request is owned by its plugin and ended on unload (Stage 12a's
  ownership rule, extended).
- **Typing latency regressions.** The standing benchmark with no plugin
  and with the bundled plugins loaded but idle stays within noise of
  Stage 12.

## Constraints (from the code as it is)

- One Luau VM per plugin, on the main thread, with time and memory limits
  per entry (Stage 12). Host functions must be bounded: the interrupt
  cannot pre-empt Rust code.
- The 12c sandbox: no `os`, `io`, `require`; plugins may not open files,
  write other paths or use the clipboard; grants cover only `save` and
  `shell`, bound to the plugin's source file (DECISIONS 127, 150).
- The screen is a binary tree of tiles (`editor/tiles.rs`); there are no
  floating views. The LSP popup and the picker are drawn as overlays by
  `flash-term`.
- Documents can be read-only (`Document::set_read_only`); the compile
  output is a pathless, read-only document the editor fills.
- Keys resolve through mode keymaps; a plugin binds keys per mode
  (`ed:bind`) and sets a view's mode (`ed:set_mode`), so a pane in a
  plugin mode already has keys of its own.
- I/O happens in `apps/flash` (requests, the picker worker, the shell
  runner with process groups in `runner.rs`); `flash-core` does no I/O.
- Replay serves requests live (`flash_app::replay::serve`); results of
  I/O are not in the trace.

## Approaches

- **A. Buffers and floating panes (chosen by the owner).** Plugins make
  scratch buffers, fill them, style them with markers (later virtual
  text), and show them in floating panes or splits with mode-local keys.
  Reuses documents, views, layout, markers, syntax and keymaps; editable
  panels come almost free; the owner's Neovim plugins are built this way,
  so they port closely. Cost: plugins lay out their own panes, so a
  bundled Luau helper (`flash/ui`) gives them a common look.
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
| `explorer.lua` (Yazi-style) | panes, buffers, files, open, input/confirm | 13a |
| `write.lua` (autosave) | focus and buffer events, timers, `save` grant | 13a |
| git (owner's lazygit request) | processes, diff buffers | 13b |
| cptui (Greed version: 6 modules) | multi-file plugins, processes (long-lived too), files, JSON, hashing | 13a–13b (its network and secrets: 13d) |
| conform | process with stdin/stdout, before-save event, `propose` | 13b |
| gitsigns, blame, gitbrowse | processes, gutter signs, hunk objects, open a URL | 13b–13c |
| trouble, todo-comments, grug-far | diagnostics/symbols reads, a plugin picker, panels, project edits | 13c |
| lualine, which-key, fidget, noice | status-line segments, pending-key state, LSP progress, a popup command line | 13c |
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
  first use, so idle bundled plugins cost no VM *(call: cptui and the
  owner's lazy.nvim setup both load on command)*.
- **Bundled plugins** (explorer, git, …) live in `plugins/` in the repo,
  are compiled into the binary, and load lazily by default.
  `[plugins] disabled = ["explorer"]` turns one off. A file of the same
  name in the user's plugin directory replaces the bundled one
  *(call)*.
- A package's identity for grants is its directory plus a hash of its
  files, as 12c binds a grant to the source file.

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
- What the bundled plugins are granted by default is an **open
  question** (below).

### 3. Tasks: waiting without blocking (13a)

- `ed:task(fn)` runs `fn` as a coroutine. Inside it, I/O calls
  (`fs.list`, `ed:input`, `run`, …) yield until their result arrives, so
  plugin code reads top to bottom:

  ```lua
  ed:task(function(ed)
      local entries = ed:fs_list(dir)
      if ed:confirm("Move " .. name .. " to the trash?") then
          ed:fs_trash(path)
      end
  end)
  ```

- Each resume is a new entry with a fresh time budget; the time spent
  waiting counts against nothing. Results arrive through the existing
  request/response path and resume the task on the main thread.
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

### 5. Floating panes and splits (13a)

- `ed:float{buffer, rect, border?, title?, focus?, z?}` shows a buffer in
  a new view drawn over the tiles; returns a `Pane`. `rect` is in cells,
  relative to the editor area; plugins recompute it on the `resize`
  event. `pane:set_rect`, `pane:set_title`, `pane:close()`; `pane:view()`
  is the ordinary `View`, so every view method works on it.
- Borders and titles draw in `ui.float.border` / `ui.float.title`
  (rounded by default). Floats stack by `z`, then by age.
- Focus moves into a float that asks for it; closing a focused float
  returns focus to the view focused before. A float is not in the tile
  tree: `:split`, `space w` and the jump commands ignore it.
- Splits of plugin buffers reuse the tiling (`ed:split(buffer,
  "vertical")`).
- A **`cursor-line`** view option (off by default) draws the cursor's
  line in `ui.cursor-line`: list panes need it, and so does the owner's
  Neovim habit.
- Keys: the plugin sets the pane's view to its own mode, whose keys it
  binds. 12c's deferred minor is fixed here: a plugin mode with no exit
  key gets `esc` → normal mode added *(call)*.
- The renderer composites floats after the tiles; the picker and the
  LSP popup stay above them.

### 6. Asking the user (13a)

`ed:input{prompt, default?}` → string or nil, and `ed:confirm(text)` →
boolean, in tasks; drawn with the existing prompt and question modes.

### 7. Files (13a)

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

### 8. Opening files (13a)

`ed:open(path, {target = "here" | "split" | "vsplit"})`, through
`open:<dir>`. It reverses 12c's "plugins never open files" for granted
plugins only.

### 9. Events and timers (13a)

New event kinds: `buffer-opened`, `buffer-closed`, `saved`,
`focus-gained`, `focus-lost`, `resize`. `ed:after(ms, fn)` and
`ed:every(ms, fn)` timers through the editor's deadline (`tick_at`), so
replay keeps their times; owned and cancelled on unload.

### 10. Processes and libraries (13b)

- `ed:run{cmd = {"git", "status", "--porcelain=v2"}, cwd?, stdin?,
  timeout_ms?, max_output?}` → `{code, stdout, stderr}`; no shell; the
  program must be granted (`run:git`).
- `ed:spawn{cmd, cwd?, on_stdout?, on_stderr?, on_exit?}` → a `Job` with
  `write`, `close_stdin`, `kill`: long-lived processes (cptui's receiver,
  formatters, watchers). Built on `runner.rs`'s process groups.
- Output caps (default 16 MiB per run), a timeout (default 30 s), at
  most 8 live jobs per plugin *(call)*.
- `json.encode/decode`, `hash.sha256`, as Luau libraries without grants.

### 11. Decorations and editor data (13c, outline)

Virtual text (end of line, inline, overlay), a sign column, line
highlights; **visible-range providers** (a callback asked for the lines
on screen after a scroll or an edit, bounded like the renderer's own
work); a sticky header row per view; reads of diagnostics, symbols and
the syntax tree (bounded queries); custom LSP requests; status-line
segments; a plugin picker (`ed:pick{items, preview}`); the pending-key
state; progress messages. Designed in detail when 13c is planned.

### 12. Terminal pane, network, secrets, watching, themes (13d, outline)

A terminal pane (a PTY and a terminal-emulator crate, a new dependency
named in its plan); `net:<host>` HTTP; `secret:<name>` from the config or
the environment; file watching; setting theme scopes at runtime. Designed
when 13d is planned.

## The bundled plugins

### Explorer (13a), `space e`

Three floats, as the owner's `explorer.lua`: parent (22%), current
(33%), preview (the rest); one float when the editor is under 85 columns.
Opens at the focused buffer's directory, the file selected; `space e`
again closes it.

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
| `Y` | copy the path to the clipboard (a `clipboard` grant) *(call)* |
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
disk, compile and run against the samples, verdicts and diffs in a
pane. Its Competitive Companion receiver needs `spawn` (13b) or `net`
(13d).

## Performance

- No Luau on the per-key path of ordinary typing; the standing benchmark
  with the bundled plugins lazy-loaded is within noise of Stage 12.
- Opening the explorer on a directory of 1,000 entries draws its first
  frame within 16 ms of the key on the release build, the listing done
  off the main thread *(call: the number is measured in 13a and becomes
  the bound)*.
- Floats cost the renderer only the cells they cover; measured with the
  render benchmarks.

## Testing

- Each API: unit tests in `flash-plugin` (grants allowed and refused,
  `..` and symlink escapes, a program not granted, caps, unload ending
  tasks, buffers, panes and jobs).
- Core: float layout, focus return, drawing over tiles, `cursor-line`.
- The explorer and git plugins: pty tests on temporary directories and a
  temporary git repository.
- Replay: requests are served live, as the picker's are; a session that
  touched files replays only if the files are the same (documented).

## What is left to the builder

Exact Luau names where this design gives none; worker thread layout;
the format of the grant-hint message; float border glyphs; how lazy
stubs show in the command palette; the split of 13a into 3–6 subtasks.

## Open questions for the owner

1. **Default grants for the bundled plugins.** (See the chat.)
