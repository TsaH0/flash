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
| `mark(v, ranges, scope)` | count | One marker per `start, end` pair, drawn in theme scope `scope` (`"ui.yank"`, …), in the plugin's own namespace. |
| `unmark(v)` | count | Removes the plugin's markers from the view's document. |
| `on(kinds, fn)` | | `kinds` is a comma-separated list of `document`, `selection`, `mode` and `view` (or `all`). See [Events](#events). |
| `notify(text)` | | The status line message. |
| `load_plugin(path)` | | The init script only. |
| `unload()` | | Removes the calling plugin. |

Commands and hooks are "bulk": read every range at once, compute in Luau,
and set the result at once. There is no per-character call into the
editor; `plugins/lines.luau` is a complete example.

## Events

`ed:on(kinds, fn)` calls `fn(ed, events)` after each batch of editor
events. Each event is a table:

| `kind` | Other fields |
|---|---|
| `"document"` | `revision`: the document's new revision |
| `"selection"` | `view` |
| `"mode"` | `view`, `mode`: the new mode's name |
| `"view-opened"`, `"view-closed"` | `view` |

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
`math`, `buffer` and `coroutine`. They do not get:
- `os`, `io` or `debug`;
- `require`, `load`, `loadstring` or `dofile`;
- `print`, `getfenv` or `setfenv`;
- `math.random` or `math.randomseed` (a recorded session must replay the
  same).

The standard library is read-only, and each plugin has its own globals.

Plugins have no file or network access of their own. The same holds
through Flash's commands: while a plugin's code runs, Flash refuses to
- save a document anywhere but its own path ("plugin p may not write
  other files");
- open a file, from `open`, a picker or a language server's answer
  ("plugin p may not open files");
- write the system clipboard (`+`, `*`).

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
