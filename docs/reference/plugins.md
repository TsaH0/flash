# Flash plugins: the Luau API

Flash runs plugins written in [Luau](https://luau.org/), in one sandboxed
VM on the editor's main thread (Stage 12; DECISIONS 122–148). This page
is the reference for plugin authors.

## Loading

- **The init script** runs at startup, after `config.toml` and the first
  document, as a plugin named `init`. Flash looks for it in this order:
  1. `--init <file>`;
  2. `$XDG_CONFIG_HOME/flash/init.luau`;
  3. `~/.config/flash/init.luau`.

  A missing file is not an error. One that fails (does not compile, raises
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
| `ranges(v)` | `anchor, head` pairs | Every range of the selection. |
| `set_ranges(v, flat, primary?)` | | `primary` is 1-based, default 1. |
| `propose(v, revision, edits)` | new revision, or `nil, "stale"` | Edits sorted and not overlapping. Commits only if the document is still at `revision`; otherwise nothing changes; re-read and retry. One proposal is one undo step. |
| `state(v, key)` / `state(v, key, value)` | the value | Per view and plugin; at most 256 keys per view. |
| `clear_state(v, key)` | | |
| `command(name, doc, fn)` | | `fn(ed, arg, count)`. Names are unique and contain no whitespace. |
| `override(name, doc, fn)` | | Replaces another owner's command `name` everywhere it runs (its keys, the palette, `:name`) until this plugin unloads. |
| `run(name, arg?, count?)` | | Runs any command. |
| `run_beneath(name, arg?, count?)` | | From inside an override: runs the command it hides. |
| `mode(name, {insert?, extend?, cursor?})` | | `insert = true` makes typed text insert. `cursor` is `"block"` (the default), `"bar"` or `"underline"`. If the mode leaves `esc` unbound, `esc` returns to normal mode. |
| `mode_of(v)` / `set_mode(v, name)` | mode name | |
| `bind(mode, {keys = command, ...})` | | Sets the plugin's key layer for `mode`, replacing the one it had. A command may carry an argument after a space (`"count 3"`). |
| `option{name, doc, kind, default, ...}` | | `kind` is `"bool"`, `"int"` (`min`, `max`), `"choice"` (`choices`) or `"string"` (`max_len`). Settable with `:set`. |
| `get(name, v?)` / `set(name, value, v?)` | the value | With a view: that view's value (`set` sets it for the view only); without: the global one. |
| `mark(v, ranges, scope, {read_only?})` | count | One marker per `start, end` pair, drawn in theme scope `scope` (`"ui.yank"`, …), in the plugin's own namespace. With `read_only = true` (Stage 13c), an edit that changes text inside a range is refused whole ("that text is read-only"): typing at either end goes in, a delete or replace across it does not. Undo is refused the same way. The plugin's own `set_text` still replaces its buffer. |
| `decorate(v, items)` | count | Line decorations (Stage 13c), each item `{line, sign?, sign_scope?, line_scope?, text?, text_scope?}`: a one-character sign in the sign column (default scope `ui.sign.changed`), the whole row in `line_scope`, and end-of-line text (one line, at most 256 bytes; default `ui.virtual-text`). Markers in the plugin's namespace: they follow their lines through edits, and `unmark` removes them. The `sign-column` option (`auto`, `yes`, `no`) shows the column; `auto` while the document has a sign. |
| `unmark(v)` | count | Removes the plugin's markers from the view's document. |
| `on(kinds, fn)` | Hook | `kinds` is a comma-separated list of `document`, `selection`, `mode` and `view` (or `all`). See [Events](#events). |
| `off(hook)` | boolean | Removes the plugin's own hook (Stage 14; Emacs's `remove-hook`). |
| `notify(text)` | | The status line message. |
| `toast(text, {ms?, scope?, id?})` | id | A short message bottom-right above the status line (Stage 13c): one line of at most 256 bytes, for `ms` (default 3,000, at most 60,000) on the editor's clock, in `scope` (default `ui.toast`). At most three show; a fourth pushes out the oldest. With the `id` of a toast the plugin still shows, that toast is replaced and its clock starts again (progress). An unload removes them. |
| `refresh_segments()` | | The plugin's segments are made again at the end of this operation, though their view, revision and mode did not change (Stage 14a; its own state did, as Emacs's `force-mode-line-update`). |
| `segment(name, fn)` | true | A status-line segment (Stage 13c): `fn(ed, view)` returns its text (cut to 64 cells) or nil, drawn after the position and before the message, in the order added. It runs again only when the focused view, its document's revision or its mode changed, under the hook budget; it should only read. When the message needs the room, segments are dropped from the right. `segment(name, nil)` removes it; a name belongs to the plugin that added it. |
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
| `"buffer-opened"`, `"buffer-closed"`, `"saved"` | `buffer` (kinds `buffer`, `save`) |
| `"focus-gained"`, `"focus-lost"` | none (kind `focus`; the terminal's focus) |
| `"resize"` | `width`, `height` (kind `resize`) |
| `"visible"` | `view`, `first`, `last`: the lines a view shows, when they or its document's revision changed (Stage 13c; asked for by name, not part of `all`) |
| `"pending"` | `active`: a key sequence has been pending for `which-key-ms` (default 500), or grew while shown (true), or ended (false); `ed:pending()` says what it is (Stage 13c; asked for by name, not part of `all`) |
| `"plugin"` | `name` (`"<plugin>:<name>"`), `from`, `data`: a plugin's `ed:emit` (Stage 13c; asked for by name, filter `{name = ...}`) |

`ed:on(kinds, filter, fn)` takes a filter table matched in Rust before
the hook is called: `buffer` (a Buffer), `pane` (a View), `mode` (a mode's
name), `language`, `name` (a plugin event's). A hook is not called for a batch with nothing it
matches, and gets only the events it matches. The event tables of one
delivery round are frozen and shared by every hook given the same events.

Hooks run on the keystroke path, so keep them light. A hook that returns
at once costs about 2 µs per key with the caches warm, and 10–25 µs in
real use (`docs/stages/stage-12c.md`).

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

A session recorded with `FLASH_TRACE` stores a hash of the init script.
`flash --replay <trace> --init <file>` replays it with that script's
plugins, and warns if the script differs from the recorded one.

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
- **Bundled plugins** are packages compiled into Flash (`plugins/` in the
  repository): `explorer` (`space e`) and `plugin-panel`. They load on
  their first command or key: until then Flash keeps only a stub command
  per manifest entry and the manifest's keys, and no VM is made.
  `:plugin-list` shows them as `(lazy)`. `[plugins] disabled = ["explorer"]`
  in `config.toml` leaves one off. A plugin you load under a bundled
  name replaces it, without its default grants.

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

`<dir>` is `~` or `~/x` (the home directory), `.` or `./x` (where Flash
started), or an absolute path, never with `..`. Every path is checked on
every call: made absolute, its existing parts resolved through links,
then compared with the grants of that kind, so `..` and links cannot
leave a scope. A refused call returns `nil` and a message such as
`plugin explorer may not write /etc/x: add "fs.write:/etc" to
[plugins.explorer] allow`.

**Defaults.** Only the compiled-in bundled plugins have defaults: the
explorer `fs.read:~`, `fs.write:~`, `fs.trash:~` and `open:~`;
`plugin-panel` `plugins`. A `[plugins.<name>] allow = [...]` replaces a
default, so `allow = []` revokes it. `:plugin-panel` marks a default
grant as `(default)`.

## Buffers, panels and local keys (Stage 13a)

| Method | Returns | Notes |
|---|---|---|
| `buffer{name, text?, language?, read_only?, listed?}` | Buffer | A pathless document the plugin owns, named where a path shows. `read_only` refuses the user's edits; `listed` shows it in the buffer picker. Closed when the plugin unloads. |
| `set_text(buf, text)` | | Replaces its text as one change, outside undo; the owner only. |
| `buffer_of(v)` | Buffer | The buffer a view shows. |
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
| `fs_write(path, text)` | true (written atomically) |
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
and need no grant.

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
preview?, ...}, ...}}`, in a task, opens the editor's picker over the
items (its matching and keys) and returns the chosen item's own table,
other fields included, or nil if the picker closed without a choice
(escape, another picker, an unload). `preview` is text shown in the
preview pane. At most 100,000 items. A plugin's picker is not kept for
`space '`.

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
- **Unloading** a plugin kills its programs.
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

## The bundled plugins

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
    (`start(ed, opts)`, `send(ed, text)`, `stop(ed)`), whose events come
    as plugin events named `<its name>:agent-event`, each a table
    `{kind = "init" | "text" | "thinking" | "tool" | "tool_result" |
    "done" | "error", ...}` (see `plugins/agent/protocol.luau`).
  - `agent-program` names the program, if not `claude` or `pi`.
- **Its service** `agent`: `ask(ed, text)`, `edited(ed)` (`{{path,
  edits}}` this session), `busy(ed)`.
- **Grants:** none by default. Add the program and a read grant for
  where it runs (Flash's start directory):
  `[plugins.agent] allow = ["run:claude", "fs.read:."]`.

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

**Mail** (`space m`; `space M` writes one): email through notmuch, as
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
  `sendmail`, run with `-t`; `msmtp` works the same), from `mail-from`.
- **Options:** `mail-backend` (`notmuch`), `mail-program`, `mail-send`,
  `mail-from`, `mail-query`, `mail-limit`.
- **Grants:** none by default: `[plugins.mail] allow = ["run:notmuch",
  "run:sendmail"]`. Its programs run in its own data directory, so it
  needs no file grant.
- **Its service** `mail`: `compose(ed, to, subject, body)`.

**CP** (`space t`): competitive programming.
- **Layout:** a problem is `./problems/<name>/` with `main.cpp` or
  `main.py` and `tests/<n>.in` / `<n>.out`.
- **`space t`** (`cp-test`) compiles the focused problem (`g++ -O2
  -std=c++17`) and runs each test under 2 s. The verdicts go in a bottom
  dock:
  - AC and WA (with the expected and actual output and the first
    difference);
  - TLE, RE and CE.
- **Commands:** `cp-new` makes a problem from a template; `cp-add-test`
  adds a test and opens its two files; `cp-close` closes the dock.
- **It has no default grants.** Allow it in `config.toml`:

  ```toml
  [plugins.cp]
  allow = ["run:g++", "run:python3", "run:./problems/", "fs.read:.", "fs.write:.", "open:."]
  ```

**`:plugin-panel`**: one row per plugin (loaded or lazy, its cost, its
grants with defaults marked), the VM's heap in the header; `r` reloads,
`u` unloads, `e` shows a plugin's last error, `R` refreshes, `q` closes.

