# Flash plugins: the Luau API

Flash runs [Luau](https://luau.org/) scripts in one sandboxed VM on the
editor's main thread. Use Luau for startup configuration and workflow
automation alongside the [WebAssembly plugins](wasm-plugins.md) that supply
the default keymap, pickers, quickfix, statusline, and command-line UI.

## Loading

- **The init script** runs at startup, after `config.toml` and the first
  document, as a plugin named `init`. `--init <file>` selects the script
  explicitly. Otherwise, Flash selects `$XDG_CONFIG_HOME/flash/init.luau`
  when `XDG_CONFIG_HOME` is nonempty, or `~/.config/flash/init.luau` when it
  is unset or empty. A missing file at the selected path is not an error;
  Flash does not look for another copy. One that fails (does not compile, raises
  an error, or runs past its budget) is reported on the status line, and
  the editor starts anyway.
- **`ed:load_plugin(path)`** loads another plugin. Only the init script
  may call it, and a relative `path` is resolved against the init script's
  directory. Loads happen in call order, right after the init script
  finishes. A plugin is named after its file's stem (`lines.luau` is
  `lines`), and a name that is already loaded is refused.
- **Commands:**
  - `:plugin-load <file>` loads a plugin by hand;
  - `:plugin-unload <name>` removes a plugin and everything it registered;
  - `:plugin-reload <name>` reads the plugin's file again;
  - `:plugin-list` names the loaded plugins.
- **Reloading** compiles the new version first: one that does not compile
  leaves the old version loaded. One that compiles but fails while running
  is undone, which leaves the plugin unloaded, and the message says so.
- **Key bindings** made by plugins (the init script included) rank below
  `config.toml` and above the defaults.

## The handle

A plugin is a chunk that receives the editor handle as `...`. Every
command and hook receives a handle as its first argument, conventionally
`ed`:

```lua
local ed = ...
ed:command("hello", "Say hello.", function(ed, arg, count)
    ed:notify("hello " .. (arg or "world"))
end)
```

A handle is valid only for the call it was given to. One kept past that
call is dead, and using it raises "userdata has been destructed". An inner
script that touches an outer handle raises a borrow error.

The conventions throughout:
- Offsets are **byte** offsets, 0-based.
- Lines are 0-based.
- A view argument is a `View` object (from `ed:focus()` or an event).
- Arrays in and out are flat sequences: ranges are `{anchor, head, anchor,
  head, ...}`, and edits are `{from, to, text, ...}`.

Numbers given as offsets, lines or counts must be whole; a fraction is
refused with `offsets are whole numbers`.

| Method | Returns | Notes |
|---|---|---|
| `focus()` | View or nil | The focused view. Views compare with `==`. |
| `revision(v)`, `len(v)`, `line_count(v)` | integer | `line_count` counts the empty line after a final newline. |
| `text(v, from, to)` | string | At most 1 MiB; both ends on character boundaries. |
| `lines(v, offsets)` | the line of each offset | |
| `line_spans(v, lines)` | `start, end` per line | `end` is past the line's terminator. |
| `move_graphemes(v, offset, count)` | offset | `count` grapheme clusters on, or back if negative; stops at either end. A block cursor's cluster starts at `move_graphemes(v, head, -1)`. |
| `ranges(v)` | `anchor, head` pairs | Every range of the selection. |
| `set_ranges(v, flat, primary?)` | | `primary` is 1-based, default 1. |
| `propose(v, revision, edits, mode?)` | new revision, or `nil, "stale"` / `nil, "conflict"` | Edits sorted and not overlapping. Commits only if the document is still at `revision`; otherwise nothing changes; re-read and retry. With `mode` `"map"` (ADR-016), edits that no change since touched move with the text and commit; one a change touched is `"conflict"`; a revision too old to map is `"stale"`. One proposal is one undo step. |
| `multibuffer(title)` | ID | A new, empty multibuffer (ADR-018): one buffer of editable excerpts of other buffers, the plugin's until it unloads. Its edits go to their sources as one undo group; `ret` in it shows a line's source. |
| `excerpt(mb, v, first, last, context?)` | excerpt ID | Lines `first..=last` (0-based) of `v`'s buffer, `context` more around them, at the end of `mb`; a span touching one of the same buffer's widens that one. |
| `clear_multibuffer(mb)` | — | Removes every excerpt. |
| `show_multibuffer(mb)` | view | Shows it in the focused tile. |
| `propose_batch(items, mode?)` | group number, or `nil, "stale"` / `nil, "conflict"` | `items` `{{v, revision, edits}, ...}`, one per buffer: all commit or none (every one is checked first). The steps form a group: `undo` or `redo` in any of those buffers moves all of them; refused while another of them has been edited past it (`undo-local` then undoes one buffer alone). |
| `state(v, key)` / `state(v, key, value)` | the value | Per view and plugin; at most 256 keys per view. |
| `clear_state(v, key)` | | |
| `command(name, doc, fn)` | | `fn(ed, arg, count)`. Names are unique and contain no whitespace. |
| `override(name, doc, fn)` | | Replaces another owner's command `name` everywhere it runs (its keys, the palette, `:name`) until this plugin unloads. |
| `run(name, arg?, count?, view?)` | | Runs any command; on `view` if given (Stage 13e), else the focused one. |
| `run_beneath(name, arg?, count?)` | | From inside an override: runs the command it hides. With no `arg` and no `count`, inside an override of that same `name`, the call is passed on as it came: its argument, count and view, **as its caller** (Stage 13e), so a `:w path` the user typed still asks about an existing file. With arguments of its own it acts as the plugin. |
| `caller()` | string or nil | Inside an override: the name of the plugin whose call it handles, or nil for the user (Stage 13e). An override must not do with its own grants what its caller may not: pass a plugin's call on with `run_beneath(name)`. |
| `modified(v)` | bool | Whether the view's document has changes not saved (Stage 13e). |
| `target()` | View or nil | The view the running command acts on: its caller's, else the focused one (Stage 13e; an override's view). |
| `set_focus(v)` | | Focuses view `v` (Stage 13e). |
| `saves_claimed(v)` | bool | Whether another plugin writes the view's document's saves in place of its text (a notebook shown as cells saves as its JSON; see `claim_saves` in the WASM reference). The text is then not in the file's form: the format plugin neither formats it on save nor with `format`. |
| `language(v)` | string or nil | The name of the language the view's document is in (Stage 13e). |
| `indent(v)` | int, bool | Indent width in columns and whether it uses tabs. Uses the style detected from the document, or `tab-width` spaces when none is detected. The format plugin uses it for the C/C++ fallback style and language-server formatting. |
| `granted(scope)` | bool | Whether the calling plugin holds grant `scope` (`"save"`, `"run:git"`) (Stage 13e). |
| `mode(name, {insert?, extend?, cursor?})` | | `insert = true` makes typed text insert. `cursor` is `"block"` (the default), `"bar"` or `"underline"`. If the mode leaves `esc` unbound, `esc` returns to normal mode. |
| `mode_of(v)` / `set_mode(v, name)` | mode name | |
| `bind(mode, {keys = command, ...})` | | Sets the plugin's key layer for `mode`, replacing the one it had. A command may carry an argument after a space (`"count 3"`). |
| `option{name, doc, kind, default, ...}` | | `kind` is `"bool"`, `"int"` (`min`, `max`), `"choice"` (`choices`) or `"string"` (`max_len`). Settable with `:set`. |
| `get(name, v?)` / `set(name, value, v?)` | the value | With a view: that view's value (`set` sets it for the view only); without: the global one. |
| `mark(v, ranges, scope, {read_only?})` | count | One marker per `start, end` pair, drawn in theme scope `scope` (`"ui.yank"`, …), in the plugin's own namespace. With `read_only = true` (Stage 13c), an edit that changes text inside a range is refused whole ("that text is read-only"): typing at either end goes in, a delete or replace across it does not. Undo is refused the same way. The plugin's own `set_text` still replaces its buffer. |
| `decorate(v, items)` | count | Line decorations (Stage 13c), each item `{line, sign?, sign_scope?, line_scope?, text?, text_scope?}`: a one-character sign in the sign column (default scope `ui.sign.changed`), the whole row in `line_scope`, and end-of-line text (one line, at most 256 bytes; default `ui.virtual-text`). Markers in the plugin's namespace: they follow their lines through edits, and `unmark` removes them. The `sign-column` option (`auto`, `yes`, `no`) shows the column; `auto` while the document has a sign. |
| `unmark(v)` | count | Removes the plugin's markers from the view's document. |
| `inlays(v, items)` | count | Replaces the plugin's inlays in the view's document (ADR-015): virtual text drawn before the grapheme at each item's byte `offset`, taking columns (wrapping counts it). Items `{offset, text, kind?, scope?}`; `kind` `type`, `parameter` (moves with text typed at its offset), `blame` or `custom` (default); text one line of at most 512 bytes; default scope `ui.virtual-text`. All or none. |
| `fold(v, start, end, opts?)` | id | Folds the lines of `start..end`: collapsed (unless `opts.collapsed == false`), the first line shows with `opts.placeholder` (default ` ⋯ `) after it and the rest are hidden. Folds follow edits; one whose text is deleted goes. A cursor on a hidden line opens the folds over it. |
| `unfold(v, id)` | boolean | Removes one of the plugin's folds. |
| `toggle_fold(v, offset)` | boolean or nil | Collapses or opens the innermost fold (anyone's) over the line holding `offset`: collapsed after, nil if none. |
| `block(v, offset, placement, rows)` | id | Rows of virtual text `"above"` or `"below"` the line holding `offset` (at most 64), each a string or a sequence of `{text, scope?}`. They follow their line, take screen rows, and hide with it under a fold. |
| `unblock(v, id)` | boolean | Removes one of the plugin's blocks. |
| `clear_display(kind?)` | count | Removes the plugin's `"inlays"`, `"folds"` or `"blocks"` (nil: all) from every buffer. Unloading a plugin removes all of them. |
| `on(kinds, fn)` | Hook | `kinds` is a comma-separated list of `document`, `selection`, `mode` and `view` (or `all`). See [Events](#events). |
| `off(hook)` | boolean | Removes the plugin's own hook (Stage 14; Emacs's `remove-hook`). |
| `notify(text)` | | The status line message. |
| `toast(text, {ms?, scope?, id?})` | id | A short message bottom-right above the status line (Stage 13c): one line of at most 256 bytes, for `ms` (default 3,000, at most 60,000) on the editor's clock, in `scope` (default `ui.toast`). At most three show; a fourth pushes out the oldest. With the `id` of a toast the plugin still shows, that toast is replaced and its clock starts again (progress). An unload removes them. |
| `refresh_segments()` | | The plugin's segments are made again at the end of this operation, though their view, revision and mode did not change (Stage 14a; its own state did, as Emacs's `force-mode-line-update`). |
| `segment(name, fn)` | true | A status-line segment (Stage 13c): `fn(ed, view)` returns its text (cut to 64 cells) or nil, drawn after the position and before the message, in the order added. It runs again only when the focused view, its document's revision or its mode changed, under the hook budget; it should only read. When the message needs the room, segments are dropped from the right. `segment(name, nil)` removes it; a name belongs to the plugin that added it. |
| `segments_stale()` | | The plugin's segments made again at the end of the operation, though their view, revision and mode did not move (Stage 13e: what they show came from elsewhere). |
| `pending()` | table or nil | The unfinished key sequence (Stage 13c): `{keys = {"space", ...}, next = {{key, command?, doc?, prefix}, ...}}`, each key that may follow it in key order with the command it runs (none for a prefix only) and whether more keys may follow. |
| `diagnostics(v)` | list | The document's diagnostics as they stand now (Stage 13c), by start: `{line, col, end_line, end_col, start, end, severity, message}`, lines and byte columns from 0, `severity` one of `"error"`, `"warning"`, `"info"`, `"hint"`. At most 10,000. |
| `screen()` | width, height | The screen in cells. |
| `load_plugin(path)` | | The init script only. |
| `unload()` | | Removes the calling plugin. |

Commands and hooks are "bulk": read every range at once, compute in Luau,
and set the result at once. There is no per-character call into the
editor; `plugins/lines.luau` is a complete example.

## Events

`ed:on(kinds, fn)` calls `fn(ed, events)` after each batch of editor
events, with only the events of the kinds it named (Stage 14). Each
event is a table:

| `kind` | Other fields |
|---|---|
| `"document"` | `revision`: the document's new revision |
| `"selection"` | `view` |
| `"mode"` | `view`, `mode`: the new mode's name |
| `"view-opened"`, `"view-closed"` | `view` |
| `"buffer-opened"`, `"buffer-closed"`, `"saved"` | `buffer` (kinds `buffer`, `save`); `saved` is delivered when the write finishes, with no key |
| `"focus-gained"`, `"focus-lost"` | none (kind `focus`; the terminal's focus) |
| `"resize"` | `width`, `height` (kind `resize`) |
| `"visible"` | `view`, `first`, `last`: the lines a view shows, when they or its document's revision changed (Stage 13c; asked for by name, not part of `all`) |
| `"pending"` | `active`: a key sequence has been pending for `which-key-ms` (default 500), or grew while shown (true), or ended (false); `ed:pending()` says what it is (Stage 13c; asked for by name, not part of `all`) |
| `"plugin"` | `name` (`"<plugin>:<name>"`), `from`, `data`: a plugin's `ed:emit` (Stage 13c; asked for by name, filter `{name = ...}`) |
| `"diagnostics"` | `buffer`: its diagnostics changed (a server's new batch, or cleared); delivered at once, with no key (Stage 13e; asked for by name, not part of `all`) |
| `"view-focused"` | `view`: the focus moved to it (a pane chosen, shown from the buffer picker, opened, or focused again after a close); kind `view-focus` (asked for by name, not part of `all`) |

`ed:on(kinds, filter, fn)` takes a filter table matched in Rust before
the hook is called: `buffer` (a Buffer), `pane` (a View), `mode` (a mode's
name), `language`, `name` (a plugin event's). A hook is not called for a batch with nothing it
matches, and gets only the events it matches. The event tables of one
delivery round are frozen and shared by every hook given the same events.

What a timer, a task or a job's or watch's callback emits or changes is
delivered when it returns, in the same frame, not at the next key (Stage
13e).

Hooks can run on the keystroke path, so keep them light. Use
[tasks](#tasks-waiting-without-blocking-stage-13a) for supported asynchronous
operations.

## Errors

An error raised inside a command, hook or load becomes the status line
message, prefixed with the plugin's name. A command that fails stops
there; what it already proposed stays.

An editor method that refuses raises an error object. `tostring(e)` gives
`runtime error: <message>` followed by a traceback. To match on the
message, take its first line:

```lua
local ok, e = pcall(ed.text, ed, v, 0, 10)
if not ok then
    local message = tostring(e):match("^runtime error: ([^\n]*)")
end
```

## Limits

Three global options set the limits. Change them in `config.toml` or
with `:set`; a change applies before the next plugin call.

| Option | Default | What |
|---|---|---|
| `plugin-memory-mib` | 16 | The VM's heap, all plugins together. Past it, the allocation fails with `out of memory`; the editor is unaffected. |
| `plugin-command-ms` | 50 | How long a command or a load may run. |
| `plugin-hook-ms` | 1 | How long one hook call may run. |

A script that runs past its budget is interrupted (`interrupted: ran past
its time budget`). Nested commands run under the tighter of their own
budget and their caller's, and nest at most 64 deep.

**The interrupt cannot pre-empt an editor method.** It is checked between
Luau instructions, not inside a call into the editor. That is why every
method is bounded: at most 1 MiB of text per `text` call, and at most
1,048,576 entries in any array passed to or returned by a method (a
larger one is refused with `<method>: at most 1048576 entries`).

## The sandbox

Plugins see Luau's safe libraries: `table`, `string`, `utf8`, `bit32`,
`math`, `buffer` and `coroutine`, and `path` (below). They do not get:
- `os`, `io` or `debug`;
- `load`, `loadstring` or `dofile`; `require` only inside a package, for
  its own modules;
- `print`, `getfenv` or `setfenv`;
- `math.random` or `math.randomseed` (a recorded session must replay the
  same).

The standard library is read-only, and each plugin has its own globals.

Plugins have no file or network access of their own: files and opens go
through [grants](#grants) only. The same holds through Flash's commands:
while a plugin's code runs, Flash refuses to
- save a document anywhere but its own path ("plugin p may not write
  other files");
- open a file through `open`, a picker or a language server's answer
  ("plugin p may not open files"; `ed:open` with an `open:` grant is the
  way);
- write the system clipboard (`+`, `*`) without a `clipboard` grant.

A plugin's key binding that carries an argument (`Q = "open x"`) runs with
the plugin's rights, not the user's, even when the user presses it. A
binding without one runs as the user, who chose to press it.

A plugin can still run Flash's other commands. That includes `recompile`,
which runs the user's last shell command again; a new shell command can
only be typed by the user, into the `compile` or `shell-pipe` prompt.

## Ownership

Everything a plugin registers is owned by it, and goes when it unloads:
- commands, overrides, modes, key layers, options and hooks;
- markers and per-view state;
- its picker, language-server calls, runs and timers.

A view left in the plugin's mode returns to normal mode.

## Recording

A terminal session recorded with `FLASH_TRACE` stores a fingerprint of the
startup Luau scripts. `flash --replay <trace> --init <file>` loads that init
script and warns if the Luau fingerprint differs. Replay does not boot the
interactive WASM bundle or reproduce all external effects.

## Packages, bundled plugins and lazy loading (Stage 13a)

A plugin is a file, or a **package**: a directory with `plugin.toml` and
`init.luau`. `:plugin-load <dir>` and `ed:load_plugin(dir)` load one.

```toml
name = "explorer"            # the directory's name
api = 1                      # the plugin API it was written for
capabilities = ["fs.read:~"] # what it asks for (grants nothing)
commands = [["explorer", "Toggle the file explorer"]]
keys = [["normal", "space e", "explorer"]]
```

- `require("./ui")` (or `require("ui")`, `require("./lib/ui")`) loads
  `ui.luau` of the same package once and returns what it returned. A
  name with `..` or starting with `/` is refused ("is outside the
  plugin").
- **Bundled plugins** are packages compiled into Flash. The
  [bundled manifest](../../apps/flash/src/bundled.rs) lists the packages and
  their default grants. Bundled modules load on first use: a command, key,
  declared event, or override can trigger a load, depending on the manifest.
  `:plugin-list` shows unloaded ones as `(lazy)`. `[plugins] disabled =
  ["explorer"]` in `config.toml` leaves one off. `agent` and `mail` are off
  by default: `[plugins] enabled = ["agent", "mail"]` turns them on (a name
  in both lists stays off). A plugin you load explicitly
  under a bundled name replaces it without inheriting its default grants.
- **Editable copies of the bundled plugins:** a package at
  `<plugin folder>/<name>/` runs instead of
  the compiled-in plugin `<name>`. The folder is
  `$XDG_CONFIG_HOME/flash/plugins`, else `~/.config/flash/plugins`. The
  copy's manifest gives its commands and keys; it stays lazy and keeps
  the bundled plugin's default grants. Its files are read when it loads,
  so an edit shows on the next start or `:plugin-reload <name>`; a
  manifest change needs a restart. A copy that does not read as a
  package (a bad manifest, a name that is not its directory's) is
  reported and the compiled-in plugin is used. A package there that is
  not a bundled name is not loaded by itself: load it from `init.luau`.
  `flash --export-plugins` writes every bundled Luau package there,
  including shared modules, and keeps any existing copy. Move a copy out of
  that directory and restart Flash to go back to the embedded package. The
  same command exports [bundled WASM sources](wasm-plugins.md#customizing-a-bundled-plugin)
  into a separate directory.
- **`events = ["pending"]`** (Stage 13c) loads a package on the first
  event of that kind, and **`overrides = [["save", "what it does"]]`**
  (Stage 13e) on the first run of a command it overrides. Its stub
  overrides the command, loads the plugin, then runs the command again,
  as whoever ran the stub, which now reaches the plugin's own override. If the plugin fails to
  load, the command runs as if it were not overridden, so a save is
  never lost to a broken plugin.

## Grants

The manifest asks; your config grants:

```toml
[plugins.explorer]              # a bundled plugin needs no path
allow = ["fs.read:~", "fs.write:~", "fs.trash:~", "open:~"]

[plugins.mine]
path = "/home/me/.config/flash/plugins/mine"
allow = ["fs.read:.", "open:.", "clipboard"]
```

| Scope | Allows |
|---|---|
| `save`, `shell` | saving a document to its own path; compiles and filters |
| `clipboard` | the system clipboard (`ed:clipboard(text)`, the `+` register) |
| `plugins` | loading, unloading and reloading plugins (`:plugin-panel`'s keys) |
| `fs.read:<dir>` | listing, stat and reading files under `<dir>` |
| `fs.write:<dir>` | creating, writing, renaming, copying into and removing under `<dir>` |
| `fs.trash:<dir>` | moving files under `<dir>` to the trash |
| `open:<dir>` | opening files under `<dir>` into buffers (`ed:open`) |
| `run:<program>` | running `<program>` with `ed:run{cmd}` or `ed:spawn{cmd}`: a name found on `PATH`, or an absolute path |
| `run:<dir>/` | running any program under `<dir>` (a trailing `/`; compiled solutions) |
| `net:<host>` | HTTP requests to `<host>` with `ed:http` (Stage 13d); `net:*.example.com` covers its subdomains, not `example.com` itself |
| `secret:<name>` | reading the secret `<name>` that `[secrets]` configures, with `ed:secret` (Stage 13d) |

`<dir>` is `~` or `~/x` (the home directory), `.` or `./x` (where Flash
started), or an absolute path, never with `..`. Every path is checked on
every call: made absolute, its existing parts resolved through links,
then compared with the grants of that kind, so `..` and links cannot
leave a scope. A refused call returns `nil` and a message such as
`plugin explorer may not write /etc/x: add "fs.write:/etc" to
[plugins.explorer] allow`.

**Defaults.** The bundled manifest defines default grants for `explorer`,
`git`, `plugin-panel`, `terminal`, and `format`. Bundled packages run from an
editable copy retain those defaults; explicitly loaded replacements do not.
`[plugins.<name>] allow = [...]` replaces the default list, so `allow = []`
revokes it. `:plugin-panel` marks default grants as `(default)`.

## Buffers, panels and local keys (Stage 13a)

| Method | Returns | Notes |
|---|---|---|
| `buffer{name, text?, language?, read_only?, listed?}` | Buffer | A pathless document the plugin owns, named where a path shows. `read_only` refuses the user's edits; `listed` shows it in the buffer picker. Closed when the plugin unloads. |
| `set_text(buf, text)` | | Replaces its text as one change, outside undo; the owner only. |
| `buffer_close(buf)` | | Closes the plugin's own buffer and its views (a terminal's program goes too; Stage 13d-2). |
| `buffer_of(v)` | Buffer | The buffer a view shows. |
| `show(buf, {target?})` | View | Shows the plugin's own buffer in a focused tile. `target`: `"here"` (default; the focused tile, or the tile a focused panel came from, reusing a hidden view of it), `"split"` (below), `"vsplit"` (beside) or `"auto"` (along the focused tile's longer side: beside when it is wider than twice its height). |
| `path(v)` | string or nil | The file a view shows (its exact form, below). |
| `bind_local(buf_or_view, mode, {keys = command})` | | A key layer only in that buffer's views, or that pane. A pane's layer wins over its buffer's, which wins over the global ones; a local key hides the global sequences that start with it (a local `space` runs at once). |
| `panel{kind = "float" \| "dock", side?, size?, collapse_below?, title?, header?, footer?, panes = {{buffer, width?, primary?}, …}, focus?}` | Panel | Laid out by Flash: a float is one frame over the tiles (its panes side by side, widths `n` cells or `"n%"`), only the primary pane under `collapse_below` columns (default 85); a dock takes rows (`bottom`) or columns (`left`, `right`) from the tiles. At most 16 panes. |
| `panel_pane(P, i)` | View | Pane `i` (1-based). |
| `panel_set(P, {title?, header?, footer?, size?})` | | `size` resizes a dock in place (Stage 13c). |
| `panel_focus(P, i)`, `panel_close(P)` | | Closing gives the focus back to where it was. |

A view option `cursor-line` draws the cursor's row in `ui.cursor-line`
(list panes turn it on with `ed:set("cursor-line", true, v)`). The theme
scopes `ui.panel.border`, `ui.panel.title` and `ui.panel.footer` style
panels.

## Tasks: waiting without blocking (Stage 13a)

`ed:task(fn)` runs `fn(ed)` as a coroutine, started before the next
frame. Inside it, these calls wait for their answer without blocking
the editor; outside a task they raise `only in a task`:

| Call | Returns |
|---|---|
| `input{prompt, default?}` or `input(prompt, default?)` | the line, or nil if cancelled (also if a prompt was already open) |
| `confirm(text)` | true for `y`, false for `n` or `esc` |
| `fs_list(dir, {hidden?})` | entries `{name, path, kind, size, mtime, link_target?}` (directories first, then by name), and whether it was cut at 100,000 |
| `fs_stat(path)` | an entry, or nil |
| `fs_read(path, {max_bytes?})` | the text, or nil and `"binary"` / `"too large"` (at most 10 MiB) |
| `fs_write(path, text)` | true (written atomically; any bytes, Stage 13e) |
| `fs_mkdir(path)` | true (parents too) |
| `fs_create(path)` | true; fails if it exists |
| `fs_rename(from, to, {overwrite?})` | true |
| `fs_copy(from, to, {overwrite?})` | true; directories recursively, at most 100,000 entries and 1 GiB, never into itself |
| `fs_trash(path)` | true (the freedesktop trash; refused across filesystems) |
| `fs_remove(path, {recursive?})` | true (permanent) |
| `open(path, {target = "here" \| "split" \| "vsplit"})` | true |

A failed call returns `nil` and why. A name that is not UTF-8 is shown
with U+FFFD in `name`, and its `path` is an exact form (`"\0raw:…"`) that
every call accepts: pass `path` back, never a name you rebuilt.

The `ed` a task gets stays valid across waits (a plain handle does not);
used outside its task it raises `task handle used outside its task`.
Each resume has a fresh command budget; the resumes of one frame take
at most 2 ms together, the rest wait for the next frame. A plugin has at
most 64 live tasks and 32 outstanding requests. Unloading or reloading a
plugin ends its tasks; a late answer resumes nothing. A bare
`coroutine.yield` ends the task.

`path.join(a, b, …)`, `path.parent(p)`, `path.name(p)`, `path.ext(p)`,
`path.home()` and `path.start()` work on strings (exact forms included)
and need no grant. `path.shell()` is the user's shell: `$SHELL`, else
`sh` (Stage 13d-2).

**Syntax nodes** (Stage 13c): `ed:syntax_node(v, offset)`, in a task,
asks the syntax worker for the named node around `offset` and returns
`{kind, start, end, parent}`, each `parent` the same shape up to the
root (at most 64 deep), or nil if the document has no syntax tree. The
node is for the text as it was when asked.

**Language-server calls** (Stage 13c), in a task, on the document's
running server:
- `ed:symbols(v)` returns `{{name, kind, container?, line, character,
  start?, end?}, ...}`: `kind` a word (`"function"`, `"struct"`, …),
  `line` and `character` as the server counts them (from 0), `start` and
  `end` byte offsets in the text as it was when asked.
- `ed:lsp_request(v, method, params?, {at?})` sends `method` with
  `params` (a table, through the JSON value model) and returns the result
  as JSON values. `textDocument` is added to `params` if it has none, and
  `position` from the byte offset `at` (in the server's encoding) when
  `at` is given.
- Either returns nil and why on any failure: no server, a timeout, the
  server's error, a full queue. A plugin's call neither replaces the
  editor's own (hover, completion) nor is replaced by it. At most 32
  are in flight at once, from every plugin together.

**Picking** (Stage 13c): `ed:pick{title?, items = {{text, detail?,
preview?, language?, ...}, ...}}`, in a task, opens the editor's picker over the
items (its matching and keys) and returns the chosen item's own table,
other fields included, or nil if the picker closed without a choice
(escape, another picker, an unload). `preview` is text shown in the
preview pane, highlighted in `language` when an item names one Flash
knows (`"rust"`, …; at most 512 KiB; Stage 13e). At most 100,000 items.
A plugin's picker is not kept for `space '`.

Every picker's preview is highlighted (Stage 13e). An open document's
comes from its own highlights. A file not open is highlighted in the
language its path names (up to 512 KiB, parsed on the picker worker).
With `syntax` off, nothing is.

## Programs (Stage 13b)

`ed:run{cmd = {"git", "status"}, cwd?, stdin?, timeout_ms?, max_output?}`
in a task runs a program and waits for it. It returns
`{code, signal?, stdout, stderr, timed_out, truncated, ms}`, or `nil` and
why.

- **No shell runs.** `cmd[1]` is the program: a name granted by
  `run:<name>` and found on `PATH`, or an absolute path granted by
  `run:<path>` (or naming a granted name's program).
- **`cwd`** must be a directory under an `fs.read` grant, or the plugin's
  own `ed:data_dir()` (Stage 14; made when needed); it defaults to where
  Flash started.
- **Caps:**
  - stdout and stderr are kept up to `max_output` bytes each (16 MiB by
    default, at most 64), the rest dropped (`truncated`);
  - `timeout_ms` defaults to 30 s, at most 10 min, and kills the whole
    process group (`timed_out`);
  - at most 8 programs per plugin and 32 in all.
- **Unloading** a plugin kills its programs; `ed:stop_runs()` (Stage
  13e) kills them at once, each run answering killed (its jobs and
  terminals stay).
- `ed:run(name, arg?, count?)` with a string still runs an editor
  command, at once.

`ed:spawn{cmd, cwd?, on_stdout?, on_stderr?, on_exit?}` starts a
long-lived program and returns a `Job` at once (it is not a task call).
- **Output:** `on_stdout(ed, text)` and `on_stderr(ed, text)` get its
  output in chunks, in order per stream.
- **Exit:** `on_exit(ed, code, signal, error)` comes after both streams
  end; `error` says why a job never started.
- **Budget:** each callback runs under the hook budget (1 ms), as an
  Emacs process filter should be quick: queue the chunk and do the work
  in `ed:after(0, fn)`, which runs under the command budget (the agent
  does this).
- **The `Job`:** `job:write(text)` (written on the job's own thread),
  `job:close_stdin()`, `job:kill()` and `job:running()`.
- **Limits:** at most 8 jobs per plugin; a job past 64 MiB of output is
  killed, and unloading kills them all. A replay starts none.

`json.encode(v)` / `json.decode(text)`:
- a table keyed exactly `1..n` (or empty) is an array, any other an
  object with string keys;
- `json.null` stands for null;
- at most 128 deep and 16 MiB.

`hash.sha256(text)` is lowercase hex. Neither library needs a grant.

## Network, secrets, watching, themes (Stage 13d)

**HTTP.** `ed:http{url, method?, headers?, body?, timeout_ms?,
max_bytes?}`, in a task, sends one request and returns `{status, headers,
body, truncated}`, or `nil` and why.
- **Grant:** `net:<host>` for the URL's host. The scheme is `https`;
  `http` only for `localhost`, `127.0.0.1` and `[::1]`. A URL with a user
  name or password is refused.
- **Redirects are not followed:** a 3xx comes back as it is, its
  `headers.location` there for a request of your own (which its host's
  grant must allow).
- **Defaults and caps:** `method` is `GET`, or `POST` with a `body`;
  `timeout_ms` 30 s, at most 10 min; `body` text of at most 8 MiB;
  `max_bytes` of the response 8 MiB (at most 64), the rest dropped
  (`truncated`); at most 64 headers, each one line.
- **Headers** come back with lowercased names; a repeated one is joined
  with `", "`.
- Flash runs the system `curl` (it must be on `PATH`), with the request
  on its standard input, so no header (a token, a key) is ever in a
  process's arguments. It counts towards the 8 programs per plugin.

**Secrets.** `ed:secret(name)`, in a task, returns the value or `nil` and
why. The config says where each one is, never the value:

```toml
[secrets]
mistral = { env = "MISTRAL_API_KEY" }      # an environment variable
github = { file = "~/.config/flash/gh" }   # the first line of a file

[plugins.cp]
allow = ["net:api.mistral.ai", "secret:mistral"]
```

Names are `[a-z0-9-]+`. The value is read when asked, goes only to the
task, and is never in a message, an error or a trace.

**Watching.** `ed:watch(path, fn(ed, events))` returns a Watch at once
(not a task call); `w:cancel()` stops it, `w:active()` says whether it
runs.
- `path` is a file or a directory under an `fs.read` grant. A directory's
  entries are watched, not deeper. A file is watched through its
  directory, so a save that renames a new file over it is seen.
- `fn` gets each batch: what one read of the kernel's events held, as
  `{path, kind}` with `kind` one of `"change"`, `"create"`, `"remove"`
  (a rename is a remove and a create), `"overflow"` (events were lost:
  look again), or `"error"` with `error` (it could not start, or its
  directory went; the watch is over).
- An editor's atomic save is one batch; debounce with `ed:after`.
- At most 64 per plugin; unloading stops them. A replay watches nothing.

**Themes.** `ed:theme(styles)` sets the plugin's own theme layer and
returns how many scopes it set. `styles` maps scope names to what
`[theme]` takes: `"bold italic"`, or `{fg?, bg?, modifiers?}`. The
user's `[theme]` still wins over every plugin, a later plugin over an
earlier one, and both over the defaults. `ed:theme(nil)` (or `{}`)
clears the layer, and unloading does too. An unknown `ui.*` scope is
refused, with nothing set.

**Noctalia** (`plugins/noctalia`, not bundled): the generated palette
applied as a theme layer, again 150 ms after the file changes and when
the terminal regains the focus. A palette caught mid-write keeps the last
good colors. Load it from `init.luau` and grant it the palette's
directory:

```lua
ed:load_plugin("/path/to/flash/plugins/noctalia")
```

```toml
[plugins.noctalia]
path = "/path/to/flash/plugins/noctalia"
allow = ["fs.read:~/.config/nvim/lua/noctalia"]
```

The option `noctalia-palette` names the file
(`~/.config/nvim/lua/noctalia/palette.lua` by default);
`:noctalia-reload` reads it again.

## Terminals (Stage 13d-2)

`ed:terminal{cmd, cwd?, env?, title?, listed?, on_exit?}` returns a Buffer at once
(not a task call) and starts `cmd` in a pseudo-terminal. The buffer shows
the program's screen in any pane, as its emulator draws it.
- **Grants:** `cmd` is checked as `ed:run`'s (a `run:` grant, `cwd` under
  an `fs.read` grant). A refusal, or a program that cannot start, comes
  to `on_exit` as its `error`.
- **Environment:** Flash's own, then `TERM=xterm-256color` and
  `COLORTERM=truecolor`, then `env` (at most 64 entries).
- **Size:** the first pane showing it (tiles first, then panels); 80 × 24
  until one does.
- **Exit:** `on_exit(ed, code, signal, error)` after the program ended
  and its last output was drawn. The buffer stays, with the last screen.
- **Listed:** `listed = true` shows it in the buffer picker (`space b`)
  and to `g n` / `g p`, even before a pane shows it; `ed:show` puts it
  in a tile.
- **Limits:** at most 16 terminals per plugin and 32 in all.

| Method | Notes |
|---|---|
| `terminal_send(buf, text)` | Bytes for the program, as typed. |
| `terminal_kill(buf)` | Hangs the program up (SIGHUP to its process group), SIGKILL 1 s later if it is still there. `on_exit` runs. |
| `terminal_enter(v)` | Focuses pane `v` in the `terminal` mode. |
| `buffer_close(buf)` | Closes the buffer; its program goes as with `terminal_kill`. |

Closing the buffer, or unloading the plugin, ends its programs too.

**The `terminal` mode** (status `TERMINAL`): a key it does not bind is
sent to the focused terminal's program (xterm's encoding), and so is a
paste (bracketed if the program asked). `esc esc` or `C-\` leaves it
(`C-4` too: what a terminal without the kitty protocol sends for `C-\`),
to normal mode in the same pane: the screen stays, and normal keys act
on the editor. A lone `esc` reaches the program once the sequence times out
(`terminal-esc-timeout-ms`, default 200; other sequences in the terminal
mode keep `sequence-timeout-ms`, default 1000).
Bind more under `[keys.terminal]`. A local `esc` binding (as lazygit's
pane has) hides `esc esc` and sends at once.

The embedded terminal does not support scrollback, mouse input, selecting
terminal text, OSC 52 clipboard operations, or color queries. The bundled
Luau plugin supplies the `:terminal-toggle` command.


## Services and events between plugins (Stage 13c)

- **`ed:provide(name, {fn = function(ed, ...) ... end, ...})`** publishes
  a frozen table under `name`; **`ed:service(name)`** returns it, or nil.
  A name is its first provider's; providing it again replaces the table.
- **A call runs as the provider,** with its grants, and is synchronous
  (it cannot wait like a task). So that nothing of the caller's runs
  with those grants, arguments and results are **copied**: strings,
  numbers, booleans, tables (deep, without metatables), views, buffers
  and panels. A function anywhere in them is refused, and no table is
  shared.
- **An unload withdraws** the plugin's services. A table kept from
  before raises `service "x" was withdrawn`.
- **One registry for every runtime** (ADR-019): `ed:provide(name, fns,
  version)` also publishes the service in the editor's typed registry
  (`version` a major number or `{major, minor}`, `{1, 0}` if left out),
  so WebAssembly plugins and the core can call it; its functions take
  any arguments. `ed:service(name)` gives, for the core's services
  (`core.buffer`, `core.fs`, `core.proc`, `core.ui`, `core.language`) and WebAssembly
  plugins', a frozen table of the same shape: `svc.method(ed, ...)` calls
  it as the calling plugin, under the calling plugin's grants, and
  returns one value or raises. An asynchronous method's later answer is
  awaited in a task (`ed:task`), as a file or process call is; outside a
  task the call returns `{ticket = n}`. Values cross as for a Luau service, except that a table is a
  list (keys `1..n`) or a map (string keys), and revisions are numbers.
  A name another runtime's plugin holds cannot be provided; a name the
  registry refuses (one starting `core.`) stays among Luau plugins, as
  before.
- **`core.ui`** (ADR-020) shows a tree of widgets on a panel the core
  lays out, draws and answers keys on: `ui.open_surface(ed, {kind =
  "float" | "dock", side?, width?, height?, title?, header?, footer?,
  focus?, tree})` returns the panel; `ui.update_surface(ed, panel,
  tree)`, `ui.close_surface(ed, panel)` and `ui.focus_surface(ed, panel)`
  return whether the plugin had it. Nodes are tables with a `type`
  (`row`, `column`, `text`, `list`, `table`, `badge`, `divider`,
  `progress`, `input`, `spacer`) and the fields the WebAssembly reference
  lists. What the user does on a surface comes to the plugin's hooks as
  the plugin event `core.ui` (`ed:on("plugin", {name = "core.ui"}, fn)`),
  seen by no other plugin: `e.data` is `{panel, type, widget?, key?,
  index?, value?, action?}`, `panel` the handle `open_surface` returned
  (panels compare with `==`; `panel.id` is the number). A plugin's
  surfaces close when it unloads.
- **`core.language`** (ADR-021) gives a buffer semantic highlights,
  folding ranges and inlay hints as a language server's are shown.
  - `lang.set_semantic(ed, buf, spans, rev?)` takes spans, each a list
    `{start, end, type, modifiers?}`. Offsets are bytes. `type` is a token type
    (`function`, `method`, `parameter`, …, drawn in `syntax.<scope>`, as
    the server's are). `modifiers` is a list of names (`readonly`,
    `deprecated`, …).
  - `lang.set_folds(ed, buf, ranges, rev?)` takes ranges, each a list
    `{start, end, text?}`, where `text` is what a collapsed fold shows. The fold
    commands (`z c`, …) collapse them on request.
  - `lang.set_inlays(ed, buf, inlays, rev?)` takes inlays, each a list
    `{offset, text, kind?}`, with `kind` one of `type`, `parameter`, `blame` or
    `custom`.
  - Each `set_*` replaces the plugin's own data in that buffer and
    returns how many it kept (overlapping spans are dropped).
    `clear_semantic`, `clear_folds`, `clear_inlays` and `clear(ed, buf)`
    remove it.
  - Offsets at an older revision (`rev`, from `core.buffer`'s
    `revision`) are mapped forward through the edits since.
  - A plugin's spans are drawn over the server's and the Tree-sitter
    highlights. Everything goes when the plugin unloads.
- **`ed:emit(name, data)`** sends `{kind = "plugin", name =
  "<plugin>:<name>", from, data}` to hooks on `ed:on("plugin", {name =
  "git:changed"}, fn)`, at the end of the operation. The name is
  prefixed with the emitter's, so no plugin speaks for another. `data`
  goes through the JSON value model (as `json.encode`). At most 1,024
  events per operation.

## Output buffers, time, a plugin's own files, reloading (Stage 14a)

- **`ed:append(buffer, text)`** adds `text` at the end of the plugin's own
  buffer and returns its new length: O(text) for a read-only buffer (an
  output or chat log, as Emacs's comint), whose cursors stay where they
  are. A writable one is rewritten whole. Its history starts over, as
  with `set_text`.
- **`time`**, a global (the wall clock, not the editor's, so a replay
  sees today's date):
  - `time.now()`: seconds since the Unix epoch, with fractions;
  - `time.date(format?, t?, {utc?})`: `t` (default now) formatted with
    strftime directives (default `"%Y-%m-%d %H:%M:%S"`), in the system's
    time zone unless `utc`;
  - `time.parts(t?, {utc?})`: `{year, month, day, hour, min, sec, wday,
    yday, offset}`, `wday` 1 for Monday, `offset` in seconds east of UTC.
- **`ed:data_dir()`** is the plugin's own directory,
  `$XDG_DATA_HOME/flash/plugins/<name>` (else
  `~/.local/share/flash/plugins/<name>`). The plugin reads and writes
  under it with no grant (it is made on the first file operation), and
  no other plugin's is reachable that way.
- **`reload`**, **`reload-force`** and **`reload-all`** (commands, so
  `ed:run("reload", path)` from a plugin) read a document's file again,
  as Emacs's `revert-buffer`: the focused document, or the open one at
  the argument's path.
  - The new text goes in as one undoable edit of the part that differs,
    so cursors and marks outside it stay, and the document is then
    unmodified at the file's state.
  - With unsaved changes, `reload` refuses and `reload-force` discards
    them (undo brings them back).
  - `reload-all` reloads every unmodified file document.

## Timers and the rest (Stage 13a)

| Method | Returns | Notes |
|---|---|---|
| `after(ms, fn)`, `every(ms, fn)` | Timer | `fn(ed)` once after `ms`, or every `ms`; on the editor's clock, so a replay fires them at the same times. `timer:cancel()`. At most 256 per plugin. |
| `clipboard(text)` | | The system clipboard; needs a `clipboard` grant. |
| `plugins()` | rows | `{name, state = "loaded" \| "lazy", cost_us, entries, grants = {{scope, default}}, error?}`: `cost_us` is the mean time of the plugin's last 1,000 entries. |
| `vm_heap()` | bytes | The one shared VM's heap. |

## Bundled and optional plugins

Keybindings below refer to the default selection-first setup. Check your
current bindings in Flash if you switch keymap plugins or customize keys.

**The explorer** (`space e`): one float with the parent directory, the
current one and a preview; only the current one under 85 columns. It
opens at the focused file's directory with that file selected.

| Keys | Action |
|---|---|
| `j` `k`, `gg` `G`, `C-d` `C-u` | move, first/last, page |
| `l` `right` `ret`; `h` `left` `-` | enter a directory or open a file; parent |
| `C-s` / `C-v` | open in a split / vsplit |
| `.` / `/` / `R` | hidden files / filter names / refresh |
| `a` | create: a name ending in `/` makes a directory, parents included |
| `r` | rename or move |
| `space` | mark entries (several at once) |
| `y` / `x` / `p` | yank (copy) / cut / paste into this directory |
| `d` / `D` | to the trash / delete permanently (each asks first) |
| `Y` | copy the path to the clipboard (a `clipboard` grant, not a default) |
| `~` | home directory |
| `q` `esc` | close (`space e` toggles it from outside) |
| `?` | these keys, in the preview |

**Git** (`space g`): a float with the status (Staged, Unstaged,
Untracked) beside the selected file's diff. Its default grants are
`run:git`, `fs.read:.` and `open:.`.

| Keys | Action |
|---|---|
| `s` / `u` | stage / unstage the file (or its section, on a header) |
| `X` | discard a file's unstaged changes (asks first) |
| `c` | write a commit message in a dock; there `C-c C-c` commits, `C-c C-k` abandons |
| `b` | branches: `ret` checks out (asks if there are changes), `n` creates one |
| `l` | the log; the right pane shows the commit's files and diff |
| `ret` | open the file; `R` refresh; `esc` back to the status, or close; `q` close |

**Git signs** (Stage 13c): once git is loaded, each file's lines that
differ from the index carry a sign: `+` added, `~` changed, `_` above
removed lines. They follow unsaved edits, worked out again 300 ms after
the last one, and read the index again after a panel action and on focus.
A file outside a repository, or not in the index, has none. Git loads on
first use (`space g`), so the signs start then.

**which-key**: when a key sequence has been pending for `which-key-ms`
(default 500 ms), a dock at the bottom lists the keys that may follow it,
each with its command or `+prefix`, in columns. It follows the sequence
as it grows and closes when it ends, and never takes the focus. It has no
grants and loads on the first pending sequence (its manifest's
`events = ["pending"]`). Turn it off with `[plugins] disabled =
["which-key"]`.

**todo** (`space T`): TODO, FIXME and NOTE (as whole words, with a `:`
after them) are drawn in `ui.todo`, `ui.todo.fixme` and `ui.todo.note`
in the lines on screen, and `space T` picks one of the buffer's and goes
to it. No grants; it loads on first use, so the highlights start then.

**CP** (competitive programming; Stage 13e: the owner's cptui Greed
plugin, ported). It shares cptui's workspace (`~/cp`, option
`cp-workspace`): `[<contest>/]<full title>/` with the source,
`tests/{N.in,N.out,tests.json}` and `.cptui/problem.toml`, so cptui, its
Neovim plugin and Flash read each other's problems.
- **Receiver:** `space c p i` starts the Competitive Companion and
  browser-extension receiver on `127.0.0.1:27121` (`cp-port`); `space c p x`
  stops it, `space c p ?` says its state. It is cptui's Python bridge
  (`python3`, standard library), never started by itself. Only one
  receiver can hold a port: stop cptui's or Neovim's first.
- **Running:** `space c p r` (or `space t`) saves the source, compiles it
  (C++ `g++ -std=c++23 -O2 -Wall -Wextra -Wshadow -DLOCAL`, binaries in
  `~/.cache/cptui/bin`; also C, Rust, Python 3, Java) and runs every test;
  `space c p t` asks for one. The time limit is the problem's, times
  `cp-timeout-percent` (150). `space c p k` stops the run.
- **Results** (`space c p v`): a float listing each test's verdict (AC, WA,
  TLE, RE, CE, DONE with no expected output, CANCELLED), and the selected
  test's input, expected output, output and stderr.

  | Keys | Action |
  |---|---|
  | `j` / `k` | select a test |
  | `r` / `R` | run the selected test / all |
  | `a` / `e` / `d` / `y` | add / edit / delete (asks) / duplicate |
  | `o` | take the output as the expected output |
  | `q` or `esc` | close the results |

- **Testcase editor** (`a`, `e`, or `space c p a` / `space c p e`): a float
  with the input and expected output side by side. `C-s` saves, `C-q` (or
  `q` in normal mode) saves and closes, `C-tab` (`tab` in normal mode)
  switches fields, `:cp-cancel` closes without saving. A save is refused
  if the tests changed on disk meanwhile.
- **Problems:** `space c p o` picks one, `space c p n` / `space c p p` go to the
  next or previous problem of the contest, `space c p l` picks C++ or
  Python 3, `space c p u` the problem's page (with `run:xdg-open`), and
  `cp-new <name>` makes one without the receiver.
- **Solutions:** the browser extension's "Fetch top solutions" saves them
  into the problem's `solutions/`. `space c p s` picks one, its preview
  highlighted. An image-only source (VJudge) is read with Mistral OCR when
  the `mistral` secret is set.
- **It has no default grants.** Allow it in `config.toml`:

  ```toml
  [plugins.cp]
  allow = ["fs.read:~/cp", "fs.write:~/cp", "open:~/cp", "save",
           "fs.read:~/.cache/cptui", "fs.write:~/.cache/cptui",
           "run:~/.cache/cptui/bin/", "run:g++", "run:python3",
           "net:api.mistral.ai", "secret:mistral"]

  [secrets]
  mistral = { env = "MISTRAL_API_KEY" }
  ```

  Add `run:gcc`, `run:rustc`, `run:javac` and `run:java` for those
  languages. The runner is **not a sandbox**: run only code you trust.

**Terminal**: a shell and lazygit (Stage 13d-2).
- **`C-/`** (in normal and terminal modes) shows or hides a bottom dock
  (30%) with your shell (`$SHELL`) in Flash's start directory. Hiding it
  keeps the shell running, and the same one comes back; when it exits,
  the dock and its buffer go. A terminal without the kitty keyboard
  protocol (tmux among them) sends `C-/` as `C-7` or `C-_`; both are
  bound too.
- In its pane, `esc esc` or `C-\` leaves the terminal mode; `i`, `a`
  or `ret` go back in.
- **Pane and tab shortcuts** work in normal, insert and terminal modes
  unless noted. `C-\` leaves terminal mode. Each
  pane or tab is a shell of its own, named `terminal N` and listed in the
  buffer picker (`space b`). The second key may have Alt held too
  (`A-p A-x` is `A-p x`).

  | Keys | Does |
  |---|---|
  | `A-p n`, `A-n` (terminal and insert modes) | A shell in a new pane beside, or below when the tile is narrow |
  | `A-p d` / `A-p r` | A shell in a new pane below / to the right |
  | `A-p x` | Close the focused pane (its shell ends with its last pane; the dock and lazygit close too) |
  | `A-p h/j/k/l` (or arrows), `A-h/j/k/l`, `C-h/j/k/l` | Focus the pane left / below / above / right (`C-h/j/k/l` in normal and terminal modes only: insert mode keeps its own) |
  | `A-t n` | A shell in this tile as a new tab (the file stays in `space b`) |
  | `A-t x` | Close the focused shell and every pane of it; its tile stays, showing the previous buffer (on a file: close the pane) |
  | `A-t h` / `A-t l` (or arrows) | Previous / next buffer in this tile (`g p` / `g n`) |

  A shell pane that takes the focus in normal mode (from `space b`, a
  focus key, or a closed neighbour) re-enters terminal mode. Closing the
  focused pane focuses the previous pane. In a terminal a lone
  `A-p` or `A-t` still reaches the program, when the next key comes or
  after `sequence-timeout-ms` (1 s). `C-h/j/k/l` there move the focus,
  so a shell's `C-l` (clear) and `C-k` (kill line) need `C-\` first, or
  unbinding them under `[keys.terminal]`. `A-n` is not bound in normal
  mode. `A-t x` on a tile with no other
  buffer closes the pane as `A-p x` does. Without the kitty keyboard
  protocol (tmux within its `escape-time`), `esc` then `j` typed fast
  arrives as `A-j`, so in insert mode it moves the focus: lower tmux's
  `escape-time` (for example, `set -sg escape-time 10`).
- **`space G`** opens lazygit in a float. `esc` goes to lazygit at once
  (its back key); `q` in lazygit quits it and the float closes. A
  non-zero exit is reported.
- **Default grants:** `run:sh`, `run:bash`, `run:zsh`, `run:fish`,
  `run:lazygit` and `fs.read:.`. Another shell needs its name (or path)
  added under `[plugins.terminal] allow`.

**Format** (Stage 13e, the owner's conform): `space l f` formats the
buffer, and every save formats first. `space u f` turns that off and on
(the `format-on-save` option).
- **Formatters** by language (the editor's, else the file's extension):
  `stylua`, `ruff` (imports, then format), `rustfmt` (option
  `format-rust-edition`, default 2021), `goimports` then `gofmt`,
  `clang-format` (a project's `.clang-format`, else two-space LLVM),
  `zig fmt`, `shfmt`, `fish_indent`, `biome`/`prettierd`/`prettier`
  (the first on `PATH`), `taplo`.
- Each reads the text on stdin and writes it on stdout, in 1 s. When none
  is on `PATH`, the language server's formatting is used.
- **One undo step:** a format is a single edit, whose common lines at the
  start and the end are left alone. The cursor keeps its line and column.
- **On save:**
  - A formatter that fails, times out or is missing still saves the text
    as it is, and a toast says why. So does an edit made while it ran.
  - JSON is saved as it is unless `format-json-on-save` is set.
  - A save-as (`:w path`), or a language with no formatter, saves at
    once.
  - Typing `:w` and then a quick `:q` while a formatter runs asks about
    unsaved changes.
- **Default grants:** those formatters' `run:` grants, `fs.read:.` and
  `save`. Without `save` the plugin leaves saving alone.

**Trouble** (Stage 13e): a bottom dock of the diagnostics of every file a
pane shows (`space q q`), of the focused buffer (`space q b`), its symbols
from the language server (`space q s`, which leaves the focus in the
file) or its TODOs (`space q t`). In the dock, `ret` goes to an item, `p`
shows it and stays, `r` reads the list again, and `q`/`esc` close it; the
key that opened a list closes it. It follows edits and new diagnostics
200 ms after the last; idle, it does nothing. No grants.

**Git hunks** (Stage 13e), once git is loaded:

| Keys | Action |
|---|---|
| `] g` / `[ g` | next / previous hunk (wrapping), as Helix |
| `space h s` | stage the hunk under the cursor, as the buffer has it (unsaved edits too) |
| `space h r` | put the index's lines back in its place |
| `space h p` | show the hunk in a dock (`q` closes) |
| `space h b` | who last changed the line, when and why (a toast) |
| `space h B` | the file's web page at `HEAD` and the line; opened with a `run:xdg-open` grant, else shown |
| `space u b` | line blame at the end of the cursor's line, once it rests 500 ms |

Git provides the service `git` with `counts(ed, v)`, which returns
`{branch, added, changed, removed}`.

**todo** also has `] n` / `[ n`: the next / previous TODO, FIXME or NOTE
of the buffer (`] t` is Helix's class motion).

**Rainbow** (Stage 13e): `space u r` colours the brackets on screen by
depth, in `ui.rainbow.1` to `ui.rainbow.6`. The depth at the top of the
screen comes from at most 2,000 lines above it. Brackets in strings and
comments count too. To have it on from the start, add
`ed:run("rainbow-toggle")` to `init.luau`. No grants.

**Agent** (`space a`): a coding-agent harness, as Emacs's gptel and
agent-shell. A dock on the right holds the conversation.
- **Keys in the dock:** `i` (or `a`, `ret`) asks; `C-c` stops the turn;
  `n` starts a new session; `F` opens the agent's edited files
  (`agent-files`); `q` closes the dock (the session goes on).
- **Commands:** `agent-ask [text]`, `agent-ask-selection` (the selection,
  or the cursor's line, with its file and line numbers, then a
  question), `agent-stop`, `agent-new`.
- **The transcript:** your prompt, the reply streamed as it comes, one
  `▸` line per tool call (`✗` and the first line of a failed one), and
  each turn's count and cost. While it works, the status line shows
  `● agent`.
- **Edits:** a file-editing tool's file (Claude Code's `Edit`,
  `MultiEdit`, `Write`, `NotebookEdit`; pi's `edit`, `write`) is sent to
  other plugins as `agent:edited` `{path, tool}`. At the end of the turn,
  `agent:done` `{files, cost?, error?}` is sent, and open, unmodified
  buffers of those files are reloaded.
- **Backends** (option `agent-backend`):
  - `claude` (the default) runs `claude -p --input-format stream-json
    --output-format stream-json --verbose --include-partial-messages`
    with `--permission-mode` from `agent-permission-mode` (default
    `acceptEdits`) and `--model` from `agent-model`. A stop kills it,
    and the next prompt starts it again with `--resume <session>`.
  - `pi` runs `pi --mode rpc --no-session`; a stop sends `abort`.
  - Any other name `x` uses another plugin's service `agent.backend.x`
    (`start(ed, opts)`, `send(ed, text)`, `stop(ed)`; a `stop` that
    returns `true` ends the turn later with a `done`, which the next
    prompt waits for, at most 10 s), whose events come
    as plugin events named `<its name>:agent-event`, each a table
    `{kind = "init" | "text" | "thinking" | "tool" | "tool_result" |
    "done" | "error", ...}` (see `plugins/agent/protocol.luau`).
  - `agent-program` names the program, if not `claude` or `pi`.
- **Its service** `agent`: `ask(ed, text)`, `edited(ed)` (`{{path,
  edits}}` this session), `busy(ed)`.
- **Off by default:** turn it on with `[plugins] enabled = ["agent"]`.
- **Grants:** none by default. Add the program and a read grant for
  where it runs (Flash's start directory):
  `[plugins.agent] allow = ["run:claude", "fs.read:."]`.

**Notebooks** (`jupyter` and `colab`, bundled WASM plugins): a `.ipynb`
opens as `# %%` cells, each with a gutter sign, a header naming its type,
execution count and kernel, and its output at the end of its last line;
the `*notebook-output*` panel holds each run's full output. A `.py` file
already in `# %%` form gets the same cell view with `nb-open`. A header's
type is its `[markdown]` (or `[md]`) or `[raw]` tag, also after a title
(`# %% Notes [markdown]`); other words after `# %%` title a code cell
(`# %% raw data` is code).
- **Off by default:** `[plugins] enabled = ["jupyter", "colab"]` in
  `config.toml` boots them (after the keymap, so their keys are bound
  over it), or `:wasm-load jupyter` for this session. Off, the default
  WASM boot stays under its 10 ms budget (ADR-013).
- **Saving:** every save of a notebook (`:w`, `:wq`, save-all, a quit's
  save) writes notebook JSON, never the cells: jupyter claims the
  document's saves (`claim_saves`, see the WASM reference). Cell ids
  (nbformat 4.5), cell metadata, attachments and outputs are kept, and
  follow their cells as they are inserted, deleted, moved, retyped or
  split by a header typed by hand, and back through an undo. Text above
  the first header is a code cell of its own. The format plugin leaves
  such a buffer alone (`ed:saves_claimed`).
- **Speed:** a key or a cursor move in a notebook costs the plugin no
  copy of the buffer: the cells are found again and redrawn 150 ms after
  editing pauses, and 30 ms after the cursor enters another cell. A
  notebook is converted and drawn from timers, on the command fuel budget
  (a 400 KB notebook opens in about 50 ms).
- **Running:** a cell runs as its own `python3` process (or `colab exec`
  on a Colab runtime picked with `space n k`), with a 1-minute limit (2
  minutes on Colab); cells do not share state. It runs in the notebook's
  directory when that is inside Flash's start directory (else in the
  start directory). Several cells can run at once, and each output goes
  to its own cell, wherever the cell has moved meanwhile.
- **Keys** (normal and extend modes): `] x` / `[ x` next / previous
  cell; `space n n` / `space n N` new code cell below / above; `space n
  m` new markdown cell; `space n d` delete; `space n t` code ⇄ markdown;
  `space n r` run; `space n R` run and go to the next; `space n a` run
  all; `space n k` pick the Python, Jupyter kernel or Colab runtime;
  `space n o` toggle the output panel; `space n c` clear outputs; `space
  n s` save. `space C` opens the Colab menu. The cell commands act only
  in a notebook (elsewhere they say so).
- **Commands:** `nb-open`, `nb-new`, `nb-save`, `nb-run-cell`,
  `nb-run-cell-and-next`, `nb-run-all`, `nb-pick-env`,
  `nb-toggle-output`, `nb-clear-outputs`, `nb-refresh`, the cell moves
  and edits above (`nb-next-cell`, `nb-new-cell-below`,
  `nb-move-cell-up`, `nb-move-cell-down`, …); for Colab, `colab-menu`,
  `colab-signin` (`colab-signin-adc` through gcloud), `colab-new`,
  `colab-sessions`, `colab-status`, `colab-stop`,
  `colab-restart-kernel`, `colab-use-as-kernel`, `colab-run-file`,
  `colab-run-selection`, `colab-run-ephemeral`, `colab-repl`,
  `colab-console`, `colab-ssh`, `colab-install`, `colab-drivemount`,
  `colab-ls`, `colab-upload`, `colab-download`, `colab-url`,
  `colab-auth-gcp`, `colab-logout`, `colab-toggle-output`.
- **The status line** shows ` py:<kernel> ` in a notebook (and any Python
  buffer, once a notebook has opened), and
  ` Colab:<hardware> ` while a Colab runtime is connected.
- **Grants:** `fs.read:.` and the programs each runs: `python3`,
  `python`, `colab` (jupyter); `colab`, `gcloud` (colab). Google's
  `colab` CLI must be on `PATH` for the Colab parts. `[plugins."wasm:jupyter"]
  allow = [...]` replaces them.

**Agent files** (`space A`): which files agents edited, what changed,
and a way back.
- **The float:** each file with its edits and lines added and removed,
  newest first, beside the selected file's diff against its content
  before the agent. `ret` opens it; `r` reverts it to that content
  (asks first); `x` forgets it; `c` forgets them all (and empties the
  log); `R` refreshes; `q` closes.
- **In the files' buffers,** changed lines carry a `▎` (`▁` above removed
  lines) in `ui.sign.agent`, and the status line says `✎ agent`.
- **Where edits come from:** the agent plugin's `agent:edited` events
  (it loads agent-files when it loads), and `edits.jsonl` in
  agent-files' own directory (`~/.local/share/flash/plugins/agent-files/`),
  one `{"path": ..., "tool": ...}` per line, polled each second (option
  `agent-files-log`). Claude Code run outside Flash can feed it with a
  `PostToolUse` hook in its `settings.json`:

  ```json
  {"hooks": {"PostToolUse": [{"matcher": "Edit|MultiEdit|Write",
    "hooks": [{"type": "command", "command":
      "jq -c '{path: .tool_input.file_path, tool: .tool_name}' >> ~/.local/share/flash/plugins/agent-files/edits.jsonl"}]}]}}
  ```
- **The content before** is the open buffer's text when the first edit
  is reported (an open buffer keeps it until the agent's turn ends),
  else the file in git's index (with `run:git`), else unknown (no diff,
  no revert).
- **Grants:** none by default. It uses `fs.read:.` (diffs), `fs.write:.`
  (revert), `open:.` and `run:git`.
- **Its service** `agent-files`: `files(ed)` (`{{path, edits, known}}`).

**Notes** (`space n`): Obsidian-style markdown notes, as Emacs's
org-roam and markdown-mode.
- **In a note** (a `.md` file), the lines on screen are styled: headings,
  `**bold**`, `*italic*`, `~~struck~~`, `==highlighted==`, `` `code` ``,
  `[[wikilinks]]` (a missing note's in `ui.notes.link.missing`), `#tags`,
  quotes, done tasks and code blocks, with the markup dimmed
  (`ui.notes.*` scopes).
- **`g f`** on a link opens its note (made, with a heading, if missing):
  `[[note]]`, `[[note#heading|alias]]`, `[[folder/note]]`, or a relative
  `[text](other.md)`. Elsewhere `g f` does what it did (the plugin
  overrides `goto-file` and runs it beneath).
- **`space n`** then: `f` find a note; `n` new note; `d` today's daily
  note (in `notes-daily-dir`, default `daily`); `b` the notes linking to
  this one; `t` a tag, then a note with it; `l` insert a link; `x` toggle
  the task on each cursor's line (a bullet or a line becomes a task);
  `p` the reading view: the note rendered in a dock (headings
  underlined, `☐`/`☑` tasks, `•` bullets, aligned tables, quotes, code),
  following its edits; `ret` there follows a link, `q` closes it.
- **The vault** is `notes-dir` (`~` allowed; default where Flash
  started), indexed when the plugin loads (hidden directories skipped).
  Option `notes-style` turns the styling off.
- **Grants:** none by default: `[plugins.notes] allow = ["fs.read:.",
  "fs.write:.", "open:."]` (the vault's directory).
- **Its service** `notes`: `vault(ed)`, `render(ed, text)`.

**Mail** (`space i`, for inbox; `space I` writes one): email through notmuch, as
Emacs's notmuch.el. Fetching is notmuch's (`notmuch new` after
`mbsync`, `offlineimap`, ...), not the plugin's.
- **The float:** the threads a search finds (`mail-query`, default
  `tag:inbox`; unread ones bold) beside the selected thread: each
  message's headers and text (HTML-only mail as text), attachments
  named.
- **Keys:** `ret` reads (removes `unread`, focuses the thread); `s`
  searches (notmuch's query syntax); `c` composes; `r` replies; `R`
  replies to all; `a` archives (`-inbox -unread`); `u` toggles unread;
  `f` toggles `flagged`; `d` deletes (`+deleted -inbox -unread`); `g`
  refreshes; `q` closes.
- **Writing:** a draft in a bottom dock, headers above the `--text
  follows this line--` separator (a read-only mark), the body below;
  `C-c C-c` sends, `C-c C-k` abandons. A reply quotes the message and
  carries `In-Reply-To` and `References`; it is tagged `replied` once
  sent. The message is sent as UTF-8 text through `mail-send` (default
  `sendmail`, run with `-t -i`, so a line of only `.` is text; `msmtp`
  works the same), from `mail-from`. Non-ASCII names and subjects go
  out as RFC 2047 encoded words.
- **Options:** `mail-backend` (`notmuch`), `mail-program`, `mail-send`,
  `mail-from`, `mail-query`, `mail-limit`.
- **Off by default:** turn it on with `[plugins] enabled = ["mail"]`.
- **Grants:** none by default: `[plugins.mail] allow = ["run:notmuch",
  "run:sendmail"]`. Its programs run in its own data directory, so it
  needs no file grant.
- **Its service** `mail`: `compose(ed, to, subject, body)`.

**Statusline segments** (`plugins/statusline`, optional Luau package) adds
Git, diagnostics, and language segments to the statusline. It is separate
from the bundled WASM statusline provider and requests the bundled Git plugin
when loaded. Load it from `init.luau`; it needs no grants:

```lua
ed:load_plugin("/path/to/flash/plugins/statusline")
```

**`:plugin-panel`**: one row per plugin (loaded or lazy, its cost, its
grants with defaults marked), the VM's heap in the header; `r` reloads,
`u` unloads, `e` shows a plugin's last error, `R` refreshes, `q` closes.

