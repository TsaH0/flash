# Flash WebAssembly Plugin Guide (ABI v2)

Every major feature in Flash — modal and chord keymaps, workbench utilities,
pickers, quickfix, the status line, and the command line — is a standard
`wasm32-unknown-unknown` module built against **Flash WASM ABI v2**. ABI v2
adds imports to v1 and removes none; `open_custom_picker` kept its signature
but changed what it returns on success.

## Quick Start (Rust + `flash-wasm-sdk`)

Create a `cdylib` crate beside a local clone of Flash. The SDK path below
assumes the two directories are siblings; adjust it for your layout.

```toml
[package]
name = "my-flash-plugin"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
flash-wasm-sdk = { path = "../flash/crates/flash-wasm-sdk" }
```

Implement `flash_init` and any callbacks you need:

```rust
use flash_wasm_sdk as d;

const CMD_HELLO: u32 = 1;

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command("hello-flash", "Open a scratch panel", CMD_HELLO);
    d::bind_key("normal", "space H", "hello-flash");
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, _arg_ptr: i32, _arg_len: i32) -> i32 {
    if cb_id == CMD_HELLO {
        let doc = d::create_scratch("*hello*", "Hello from WebAssembly!\n");
        let _panel = d::open_panel(&d::PanelSpec {
            kind: "float".into(),
            size: 40,
            percent: true,
            collapse_below: 60,
            title: " Hello ".into(),
            header: " WASM Panel ".into(),
            footer: String::new(),
            focus: Some(Some(0)),
            panes: vec![d::PaneSpec {
                doc_id: doc,
                width: None,
                width_percent: false,
                primary: true,
            }],
        });
    }
    0
}
```

Compile and install:

```sh
rustup target add wasm32-unknown-unknown
cargo build --target wasm32-unknown-unknown --release
wasm_dir="${XDG_CONFIG_HOME:-$HOME/.config}/flash/wasm"
mkdir -p "$wasm_dir"
cp target/wasm32-unknown-unknown/release/my_flash_plugin.wasm "$wasm_dir/"
```

Or load immediately inside a running Flash session:

```text
:wasm-load /path/to/my_flash_plugin.wasm
:hello-flash
```

You can also press `Space H` in normal mode. If the plugin is already loaded
from the user plugin directory, skip `:wasm-load`.

## Required Guest Exports

| Export | Signature | Purpose |
| --- | --- | --- |
| `memory` | linear memory | Shared guest heap |
| `flash_alloc` | `(len: i32) -> i32` | Allocates buffer for host-to-guest writes (provided by `flash-wasm-sdk`) |
| `flash_init` | `() -> i32` | Entrypoint called once on load (`0` = success) |

## Optional Guest Exports (ABI v2)

| Export | Signature | Purpose |
| --- | --- | --- |
| `flash_dealloc` | `(ptr: i32, len: i32) -> ()` | Frees buffers after use (provided by `flash-wasm-sdk`; implement it if guest allocations need reclaiming) |
| `flash_on_command` | `(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32` | Dispatches registered or overridden commands |
| `flash_on_event` | `(cb_id: u32, payload_ptr: i32, payload_len: i32) -> i32` | Handles subscribed editor events |
| `flash_render_statusline` | `(ctx_ptr: i32, ctx_len: i32) -> i64` | Returns packed `(ptr << 32) \| len` JSON `StatuslineLayout` |
| `flash_render_cmdline` | `(kind_ptr: i32, kind_len: i32, input_ptr: i32, input_len: i32) -> i64` | Returns packed `(ptr << 32) \| len` JSON `CmdlineAppearance`: `border`, `prefix`, `title`, `footer`, `placeholder`, `max_suggestions`, `accent` on the one look (ADR-011) |
| `flash_on_pick` | `(ticket: i32, index: i32) -> i32` | Receives the chosen item index (`-1` if cancelled) for an `open_custom_picker` ticket |
| `flash_on_input` | `(ticket: i32, accepted: i32, ptr: i32, len: i32) -> i32` | Receives minibuffer text for an `ask_input` ticket (`accepted = 0`: cancelled) |
| `flash_on_confirm` | `(ticket: i32, confirmed: i32) -> i32` | Receives the yes/no answer for an `ask_confirm` ticket |
| `flash_on_timer` | `(timer_id: i64) -> i32` | Fires when a timer from `add_timer` elapses |
| `flash_on_run` | `(ticket: i32, ok: i32, ptr: i32, len: i32) -> i32` | Receives JSON `RunProcessOutput` for an async `run_process` ticket |
| `flash_on_fs` | `(ticket: i32, ok: i32, ptr: i32, len: i32) -> i32` | Receives JSON `FsOutput` for an async `fs_read`, `fs_write`, or `fs_list` ticket |
| `flash_on_save` | `(doc_id: i64) -> i64` | For a document whose saves the plugin claimed (`claim_saves`): returns the text the save writes, as a packed `(ptr << 32) \| len` buffer (`return_text`); `0` fails the save |

| `flash_on_command_line` | `(ptr: i32, len: i32) -> i32` | Reads each `:` line first, after `register_command_line`; `0` leaves the line to the editor |
| `flash_search_pattern` | `(ptr: i32, len: i32) -> i64` | Turns a typed search pattern into the regular expression to search for (`return_text`), after `register_search_syntax`; `0` takes it as typed. It must not call host imports |

Answers and timers reach a plugin through `WasmHost::pump()`, which both
frontends call in their event loops before servicing Luau callbacks.
Statusline and command-line renders are cached by their inputs. The editor is
not reachable while one renders: host imports that read it (`get_global_var`,
`get_option`, …) find nothing there. A statusline provider reads the global
plugin variables from its context's `vars` instead (`StatuslineContext::vars`,
a key → value map), so a changed variable renders again. Keep providers
pure with respect to those inputs, or explicitly invalidate when provider state
changes outside a WASM command. WASM command dispatch and
`mark_statusline_dirty` clear both caches.

## Host Imports (`flash` module)

- **Modes & Keymaps:** `register_mode`, `set_mode`, `get_mode`, `bind_key`, `unbind_key`, `flush_keys`, `set_local_keymap`
- **Commands & Events:** `register_command`, `override_command`, `run_command`, `on_event`
- **Buffer Text & History:** `buffer_text`, `buffer_slice`, `buffer_line`, `buffer_line_count`, `doc_text`, `buffer_replace`, `buffer_insert_at_cursor`, `buffer_undo`, `buffer_redo`, `get_buffer_info`, `set_buffer_language`
- **Selections, Buffers & Views:** `selection_get`, `selection_set`, `list_buffers`, `open_file`, `switch_buffer`, `list_views`, `focus_view`
- **State, Decorations & Registers:** `set_buffer_var`, `get_buffer_var`, `set_global_var`, `get_global_var`, `overlay_add`, `overlay_clear`, `decorate_lines`, `get_register`, `set_register`
- **Interactive UI & Timers:** `open_picker`, `open_custom_picker`, `ask_input`, `ask_confirm`, `add_timer`, `cancel_timer`
- **UI Chrome:** `register_statusline`, `mark_statusline_dirty`, `register_cmdline`, `set_picker_appearance`, `set_theme`, `set_base_theme`
- **Panes, Panels & Quickfix:** `split_pane`, `close_pane`, `focus_pane`, `create_scratch`, `set_scratch_text`, `open_panel`, `close_panel`, `compile_run`, `quickfix_next`, `quickfix_prev`
- **Async I/O, Processes & Terminals:** `run_process`, `fs_read`, `fs_write`, `fs_list`, `open_terminal`, `terminal_send`, `get_working_dir`
- **Saves:** `claim_saves`, `release_saves`
- **Modal Keymaps:** `read_key`, `read_line`, `stop_replay`, `command_count`, `command_register`, `run_command_with`, `selections_get`, `selections_set`, `buffer_edit`, `change_origin_set`, `redo_origin`, `line_info`, `buffer_search`, `set_search`, `last_find`, `register_pieces`, `set_register_pieces`, `yank_flash`, `mark_set`, `mark_del`, `marks_get`, `track_ranges`, `tracked_range`, `indent_unit`, `buffer_id`, `whole_keys`, `register_command_line`, `register_search_syntax`
- **Options & Feedback:** `set_option`, `set_option_default`, `get_option`, `set_buffer_option`, `set_message`, `notify`

Notes on the v2 imports:

- Offsets are byte offsets into the focused buffer. An offset inside a
  multi-byte character makes an edit fail (`-1`) rather than split it.
- `selection_get` returns JSON with the primary range (`anchor`, `head`,
  `start`, `end`), `cursor` (where the cursor is drawn: the block cursor's
  grapheme start in normal mode, else the head), `line`/`col`, and the cursor
  line's byte bounds: `line_start`, `line_end` (before its terminator), and
  `line_next` (after it). Use these and `buffer_slice` instead of copying the
  whole buffer with `buffer_text` in per-keystroke commands.
- `buffer_insert_at_cursor` inserts at `cursor`.
- `set_buffer_var`/`get_buffer_var` store per-pane (view) state despite their
  names: two panes on one buffer each have their own value. Pair them with
  pane-local keymaps (`set_local_keymap` with target `1`).
- `get_option` returns the value as `set_option` reads it (`true`, `4`, a
  choice's name).
- `set_option_default(name, value)` makes the value the plugin's default
  for an option (the bundled `statusline` turns `echo-area` on this way):
  over the option's own default, under the user's config and `:set`. The
  latest plugin's wins, and unloading takes it away. `-1` for a user-only
  option.
- `set_theme(json)` sets the plugin's theme layer from a JSON object of
  scope -> `"bold italic"` or `{"fg", "bg", "modifiers"}` (colors as
  `[theme]` takes them); `"{}"` clears it, and unloading does too. It
  returns the number of scopes set, or `-1` if the whole layer is refused
  (bad JSON, an unknown `ui.*` scope, more than 4096 scopes).
  `set_base_theme(json)` is the same for the base layer: over Flash's
  defaults, under the `theme` preset, so `:theme <preset>` and the user's
  `[theme]` still win (the bundled `flash2-theme`).
- `set_picker_appearance(json)` sets the pickers' look as plain data
  (drawing and paging a picker never call the plugin): `layout` (`"box"`
  or `"minibuffer"`), `prompt`, `prompts` (by picker title: `"Files"`,
  `"Buffers"`, `"Commands"`, …), `marker` (`""`: the highlight alone),
  `count` (`"right"`, `"left"`, `"none"`), `rows` (a minibuffer's most),
  `preview` (`"auto"`, `"none"`). An empty string clears it. A
  `CmdlineAppearance` takes `layout` too: `"menu"` (the default) or
  `"minibuffer"`, the prompt above its suggestions at the bottom.
- `open_panel`'s `kind` may be `"full"`: the whole text area, no frame,
  the title and header on its first row and the footer on its last.
- `run_command` returns `-1` for an unknown command name (the user also sees
  the error).
- `on_event(kind, cb_id)` kinds: `edit` (or `document`), `selection`, `mode`,
  `view` (opened or closed), `view-focus` (the focused view changed: a pane
  chosen, a buffer shown), `buffer` (or `open`, `close`), `save`, `focus`
  (the terminal's focus), `resize`, `diagnostics`, `pending`, `plugin`.
- Fuel: commands, timers, answers (`flash_on_pick`, `flash_on_run`, …) and
  `flash_on_save` run on the command budget (125M Wasm operators by
  default; a command and `flash_on_save` get 500 more per byte of the
  focused document and 200k per selection, up to 4G, so work over a whole
  large file finishes); `flash_on_event` and the render callbacks run on the per-frame
  budget (5M).
  An event fires on every key, and a trap there is silent: do heavy work
  (converting a whole buffer, redrawing every line) from a timer
  (`add_timer(0, false)`), as the jupyter plugin does.
- `flash_wasm_sdk::decorate_lines_json(ns, json)` is `decorate_lines` with
  the items already written as their JSON array, for a plugin that
  decorates many lines: building and serializing a `LineDecorSpec` per line
  costs more, interpreted, than the host's work.
- `terminal_send` writes only to a terminal the plugin opened itself
  (`open_terminal`); any other terminal returns `-1` (ADR-013).
- `claim_saves(doc_id: i64) -> i64` makes every save of document `doc_id`
  (`0`: the focused buffer's) write what the plugin's `flash_on_save(doc_id)`
  export returns instead of the buffer's text: `:w`, `:wq`, save-all and a
  quit's save, in both frontends. It is for a buffer that shows its file in
  another form (the jupyter plugin's cells of a `.ipynb`, saved as notebook
  JSON). It returns the document id, or `-1`. A claim replaces another
  plugin's, and ends with `release_saves(doc_id) -> i32` (`0`; only the
  plugin's own claim is released), when the document closes, or when the
  plugin unloads. `flash_on_save` runs as the plugin, with the command fuel
  budget; returning `0`, trapping, or text that is not UTF-8 or is over
  64 MiB fails the save and writes nothing (a `:wq` does not quit). Luau
  plugins see a claim with `ed:saves_claimed(v)`; the bundled format plugin
  does not format such a buffer.
- `flash_wasm_sdk::return_text(text) -> i64` hands a `String` back as a
  callback's packed `(ptr << 32) | len` result; the host frees it. An empty
  text returns `0`, which `flash_on_save` reads as a failed save.
- Variable-length readers that use the host's output-buffer convention
  return the byte count or `-needed` if capacity is too small. The SDK's
  variable-length helpers retry once; a failed read is still possible.
- `open_custom_picker`, `ask_input`, and `ask_confirm` return a ticket
  (`>= 1`) that the matching callback receives, or `-1`. In ABI v1
  `open_custom_picker` returned `0` on success; check `>= 0` to accept both.
- A plugin has one key layer per mode. Bindings queued in `flash_init`
  are applied on successful initialization. At runtime, `flush_keys`
  replaces the layers for the modes supplied by that batch, so include all
  bindings you want to keep for each mode. A layer naming an unknown command
  is rejected in full (the previous layer stays, and the error is shown).
  `unbind_key` drops a key from the batch it is queued in: a later row for
  the same keys replaces an earlier one, and an unbind removes it.

## Writing a modal keymap

These imports give a keymap what the built-in commands have. The bundled
`neovim-mode` is built on them, and `flash-wasm-sdk` wraps each one.

| Import | What it does |
| --- | --- |
| `read_key(command)` | Gives the next key to `command` as its argument (`x`, `space`, `C-a`, `esc`), before any keymap. A change of focus, mode, text or selection ends the wait. |
| `read_line(label, initial, command)` | Asks for a line and gives it to `command`, within the key that ends the line, so a macro can hold both. Nothing runs if the prompt is left. `ask_input`'s answer comes later, through `pump`. |
| `stop_replay()` | Ends the macro replaying, if one is: for a motion with nowhere to go. |
| `command_count()`, `command_register()` | The count and register typed before the running command; `0` for none. |
| `run_command_with(name, arg, count, register, after)` | `run_command` with a count and a register (`0`: none). With `after` nonzero it runs once the callback has returned, when it may call back into the plugin; at most 256 wait. `-1` if there is no such command. |
| `selections_get`, `selections_set` | Every selection of the focused pane. |
| `buffer_edit(edits)` | Several edits as one transaction, with the selection afterwards. With `group` set they join the open undo step, as typing does. `-1`, with nothing changed, if a range is not valid. |
| `change_origin_set(selections)` | What undoing the next change selects, when a command moves the cursor before the typing it starts. It lasts until the text or a selection changes. |
| `redo_origin()` | The byte the cursor was at before the change redo would make again, or `-1`. |
| `line_info(by_offset, at, out)` | The line numbered `at`, or holding byte `at`: its number, start, end, and where the next starts, as four words. |
| `buffer_search(pattern, start, end, limit, …)` | The matches starting in a range, with their groups. |
| `set_search(typed, regex)` | Makes `regex` the search pattern, shown and read back as `typed`. |
| `last_find()` | The last find-a-character motion: the character, bit 32 if it stopped before it, bit 33 if it went backward; `-1` for none. |
| `register_pieces`, `set_register_pieces` | A register's pieces, one per selection. |
| `yank_flash(ranges)` | Briefly highlights ranges as text just copied. |
| `mark_set`, `mark_del`, `marks_get` | Named positions that follow edits, per buffer or global; at most 4096. `marks_get` returns JSON. |
| `track_ranges(ranges)`, `tracked_range(i, out)` | Follows many ranges through edits, replacing those tracked before: cheaper than a mark each for a command that visits many lines. |
| `indent_unit`, `buffer_id` | One level of the buffer's indentation; the focused buffer's id. |
| `whole_keys()` | The plugin's keys never wait on those of plugins under it: its `space q` hides their `space q b`, and its `space f f` hides their `space f`. The user's config still ranks above. |
| `register_command_line()` | `flash_on_command_line` reads every `:` line first. |
| `register_search_syntax()` | `flash_search_pattern` reads every typed search pattern. |

What passes with every key is little-endian `u32` words, then any text, not
JSON. `0xffffffff` stands for a missing number:

- Selections: the primary's index, how many, then each one's anchor, head
  and goal column.
- Edits: `group`, how many, then each one's start, end and text length; the
  selections (two zero words for none); then the texts, one after another.
- Ranges: how many, then each one's start and end.
- Register pieces: how many, then each one's length, then the texts.
- Matches: how many, how many groups each has, then each group's start and
  end. The first group is the whole match.

In a pattern, groups named `start` and `end` say where the part to show and
select starts and ends, when that is not the whole match.

Set the `normal-selection` option to `cursor` (with `set_option_default`) for
a normal mode that keeps only a cursor: motions and searches then leave no
range selected.

Registrations end when the plugin unloads. A command stopped at its budget
leaves the plugin loaded, but whatever it was changing in its own memory
stays half changed, and a `RefCell` borrowed then stays borrowed. Keep state
so that the next command can start afresh.

### Testing `neovim-mode`

`apps/flash/tests/neovim.rs` types each case of
`apps/flash/tests/data/neovim.json` and compares the text, cursor, mode and
registers with what Neovim 0.13 did. To add cases, edit `neovim.lua` there
and write the JSON again, with `MINI_NVIM` a checkout of mini.nvim:

```sh
MINI_NVIM=/path/to/mini.nvim nvim --headless --clean -S apps/flash/tests/data/neovim.lua
cargo test -p flash --release --test neovim
```

Where the keymap differs on purpose, the test lists the case and the reason.

## Customizing a bundled plugin

The terminal binary's `flash --export-plugins` writes a standalone Cargo
workspace to the `wasm-src/` subdirectory of your Flash config directory. It
includes the bundled plugin sources, the matching SDK, and a build script.
Existing exported entries are kept; exporting does not install WASM overrides.

```sh
flash --export-plugins
rustup target add wasm32-unknown-unknown
cd "${XDG_CONFIG_HOME:-$HOME/.config}/flash/wasm-src"
# Edit statusline/src/lib.rs, then build just that plugin:
./build.sh statusline
```

The script writes `../wasm/statusline.wasm`. Run `:wasm-reload statusline` in
Flash or restart it. Move the override out of the `wasm/` directory and reload
again to return to the embedded version. For an optional keymap, use
`:wasm-switch-keymap <name>` to activate it.

## Installing and managing plugins

Both frontends use `$XDG_CONFIG_HOME/flash/wasm/` when `XDG_CONFIG_HOME` is
nonempty, otherwise `~/.config/flash/wasm/`. A file named after a default
plugin, such as `statusline.wasm`, takes precedence over the embedded module.
Flash also loads extra `.wasm` files there at startup, except overrides for
optional bundled plugins, which are loaded on demand. In `config.toml`,
`[plugins] disabled = ["statusline", "my-plugin"]` skips those plugins at
startup, including disk overrides. Project-local `.wasm` files are not
loaded automatically.

| Command | Action |
| --- | --- |
| `:wasm-list` | List loaded modules. |
| `:wasm-load <name-or-path>` | Load a module by name or file path. For a name, check the user WASM directory before the embedded bundle. |
| `:wasm-unload <name>` | Remove the module and its registrations. |
| `:wasm-reload <name>` | Resolve the name again and reload; put local modules in the WASM directory to reload them by name. |
| `:wasm-switch-keymap <name-or-path>` | Replace the active keymap. Bundled choices are `helix-mode` (default), `neovim-mode`, and `chord-mode`. If the new keymap fails to compile or initialize, the previous one is loaded again. |

Reload reads and compiles the replacement before unloading the old module.
If the replacement compiles but fails to initialize, Flash tries to start
another instance of the previous module.

The embedded `quickfix` plugin binds `] q` and `[ q` to native error navigation.
Flash treats those two bindings as user actions so they can open a file named
by a compiler diagnostic. A WASM file installed on disk does not inherit that
exception, even if it replaces the embedded plugin under the same name.
