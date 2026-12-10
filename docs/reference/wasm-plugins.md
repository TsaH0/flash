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
| `flash_service_invoke` | `(req_ptr: i32, req_len: i32) -> i64` | ABI v2.1: answers a call to a service the module registered (`service_register`) with a packed `(ptr << 32) \| len` JSON reply (`flash_wasm_sdk::service::answer`) |
| `flash_on_ui` | `(ptr: i32, len: i32) -> i32` | ABI v2.1: receives each event of the module's `core.ui` surfaces as JSON (`flash_wasm_sdk::ui::event`), under the command fuel budget |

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
- **UI Chrome:** `register_statusline`, `mark_statusline_dirty`, `register_cmdline`
- **Panes, Panels & Quickfix:** `split_pane`, `close_pane`, `focus_pane`, `create_scratch`, `set_scratch_text`, `open_panel`, `close_panel`, `compile_run`, `quickfix_next`, `quickfix_prev`
- **Async I/O, Processes & Terminals:** `run_process`, `fs_read`, `fs_write`, `fs_list`, `open_terminal`, `terminal_send`, `get_working_dir`
- **Saves:** `claim_saves`, `release_saves`
- **Options & Feedback:** `set_option`, `get_option`, `set_buffer_option`, `set_message`, `notify`
- **Proposals (ABI v2.1):** `buffer_revision`, `propose`, `propose_batch`
- **Multibuffers (ABI v2.1):** `multibuffer_create`, `multibuffer_push`, `multibuffer_clear`, `multibuffer_show`
- **Display (ABI v2.1):** `inlay_set`, `inlay_clear_owner`, `fold_add`, `fold_remove`, `fold_toggle_at`, `fold_clear_owner`, `block_add`, `block_remove`, `block_clear_owner`
- **Services (ABI v2.1):** `service_register`, `service_discover`, `service_list`, `service_call`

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
- `run_command` returns `-1` for an unknown command name (the user also sees
  the error).
- `on_event(kind, cb_id)` kinds: `edit` (or `document`), `selection`, `mode`,
  `view` (opened or closed), `view-focus` (the focused view changed: a pane
  chosen, a buffer shown), `buffer` (or `open`, `close`), `save`, `focus`
  (the terminal's focus), `resize`, `diagnostics`, `pending`, `plugin`.
- Fuel: commands, timers, answers (`flash_on_pick`, `flash_on_run`, …) and
  `flash_on_save` run on the command budget (125M Wasm operators by
  default); `flash_on_event` and the render callbacks run on the per-frame
  budget (5M).
  An event fires on every key, and a trap there is silent: do heavy work
  (converting a whole buffer, redrawing every line) from a timer
  (`add_timer(0, false)`), as the jupyter plugin does.
- `flash_wasm_sdk::decorate_lines_json(ns, json)` is `decorate_lines` with
  the items already written as their JSON array, for a plugin that
  decorates many lines: building and serializing a `LineDecorSpec` per line
  costs more, interpreted, than the host's work.
- ABI v2.1 adds revision-checked proposals (ADR-016): `buffer_revision()
  -> i64` is the focused buffer's revision; `propose(json_ptr, json_len) ->
  i64` takes `{"revision", "edits": [[start, end, text], ...], "mode"?}`
  for the focused buffer and returns the new revision; `propose_batch`
  takes `{"docs": [{"doc"?, "revision", "edits"}], "mode"?}` (`doc` `0` or
  absent: the focused buffer) and returns the group's number: all commit
  or none, and undo or redo in one of them moves all. `-1` is bad input,
  `-2` stale, `-3` a conflict. `mode` `"strict"` (the default) needs the
  revision to be current; `"map"` moves edits no change since touched.
  The SDK wraps them as `buffer_revision`, `propose`, `propose_batch`.
- ABI v2.1 adds multibuffers (ADR-018): one buffer of editable excerpts
  of other buffers, its edits committed to them as one undo group.
  `multibuffer_create(title_ptr, title_len) -> i64` returns its ID;
  `multibuffer_push(mb, doc, first, last, context: i64) -> i64` adds lines
  `first..=last` (0-based; `doc` `0` is the focused buffer) with `context`
  lines around them and returns the excerpt's ID (a span touching one of
  the same buffer's widens it); `multibuffer_clear(mb) -> i32`;
  `multibuffer_show(mb) -> i32` shows it in the focused tile. `-1` is
  refused: not the plugin's, no such buffer or line. The multibuffer and
  its buffer go when the plugin unloads.
- ABI v2.1 adds the display imports (ADR-015) without changing any v2
  import: a module that does not import them loads as before. All act on
  the focused buffer, and everything a plugin adds goes when it unloads.
  `inlay_set(json_ptr, json_len) -> i32` replaces the plugin's inlays with
  a JSON array of `{offset, text, kind?, scope?}` (`kind`: `type`,
  `parameter`, `blame`, `custom`; all or none) and returns the count.
  `fold_add(start: i64, end: i64, collapsed: i32, ph_ptr, ph_len) -> i64`
  folds the lines of `start..end` (an empty placeholder: ` ⋯ `) and returns
  its ID; `fold_toggle_at(offset: i64) -> i32` collapses (`1`) or opens
  (`0`) the innermost fold over that line, anyone's. `block_add(offset:
  i64, above: i32, json_ptr, json_len) -> i64` adds rows above or below the
  offset's line: a JSON array of rows, each a string or an array of
  `{text, scope?}` (at most 64). `fold_remove`/`block_remove(id: i64)`
  remove only the plugin's own (`0`, else `-1`); the `*_clear_owner()`
  imports remove the plugin's items of that kind from every buffer and
  return the count. Virtual text is one line of at most 512 bytes. The
  SDK wraps them as `inlay_set`, `fold_add`, `block_add`, … .
- ABI v2.1 adds typed services (ADR-019): one registry in the core for
  services of every runtime (the core's `core.buffer`, `core.fs`,
  `core.proc`; Luau `ed:provide`; modules), each a name, a `(major,
  minor)` version and typed methods. `service_register(spec_ptr,
  spec_len) -> i32` publishes `{"name", "version": [major, minor],
  "methods": [{"name", "params": [type, ...], "required"?, "variadic"?,
  "returns", "capability"?}]}` (types: `any`, `null`, `bool`, `int`,
  `float`, `number`, `bytes`, `str`, `list`, `map`, `view`, `doc`,
  `panel`, `marker`, `revision`; `capability` a grant a caller needs, as
  spelled in the config) and returns `0`, `-1` (malformed), `-2` (no
  `flash_service_invoke` export) or `-3` (refused: a `core.` name,
  another plugin's name, too many). `service_discover(name_ptr, name_len,
  out_ptr, out_cap) -> i32` writes the descriptor (with its `provider`)
  as JSON, `0` when there is no such service; `service_list(out_ptr,
  out_cap) -> i32` writes `[{"name", "version", "provider"}]`.
  `service_call(req_ptr, req_len, out_ptr, out_cap) -> i32` takes
  `{"service", "major", "method", "args": [...]}` and writes `{"ok":
  value}`, `{"pending": ticket}` or `{"err": {"kind", "message"}}`; when
  the buffer is too small it returns `-needed` and keeps the reply, which
  a call with `req_len` `0` then writes. The core checks a call before
  the provider runs: the version's major, the arguments against the
  method's types (at most 32 deep), at most 16 calls nested (a module
  calling itself, or round a loop, is refused), and the method's
  capability against the *caller's* grants; the provider then runs as
  itself. Values are JSON: integers are `int`s, other numbers `float`s;
  `{"$bytes": [..]}`, `{"$view": id}`, `{"$doc": id}`, `{"$rev": n}`
  carry the rest, as does `{"$panel": n}`, a panel's number (ADR-020; a
  plain integer is accepted where a panel is expected); a map whose one
  key is a tag is spelled `{"$map": {..}}`. Markers do not cross into a
  module.
  `flash_service_invoke` gets `{"service", "method", "args", "caller"}`
  and answers `{"ok": value}` or `{"err": "why"}`; it runs on the
  module's instance with the command fuel budget. `core.fs` (`read`,
  `write`, `list`) and `core.proc` (`run`) answer `pending` with a ticket
  whose answer comes to `flash_on_fs` / `flash_on_run`. A module's
  services go when it unloads (`:wasm-unload`); a call then finds none.
  The SDK wraps all of it in `flash_wasm_sdk::service` (`register`,
  `discover`, `list`, `call`, `answer`, `Value`).
- `core.ui` (ADR-020) shows a tree of widgets on a panel the core lays
  out, draws (in both frontends, in theme styles) and answers keys on:
  `open_surface({"kind": "float" | "dock", "side"?, "width"?, "height"?,
  "title"?, "header"?, "footer"?, "focus"?, "tree"})` returns the panel
  (`{"$panel": n}`); `update_surface(panel, tree)`, `close_surface(panel)`
  and `focus_surface(panel)` return whether the module had that surface.
  A dock's size is cells or `"30%"` (the default); a float lies over the
  text area less a margin. A node is `{"type": ..}` with its fields:
  `row`/`column` (`gap`, `children`), `text` (`text` or `spans`, each a
  string or `{text, fg?, bg?, bold?, dim?, italic?, underline?,
  reverse?}` with colors `"#rrggbb"`, `"reset"` or 0–255; `wrap`), `list`
  (`id`, `items`: strings or `{key, text | spans, action?}`, `selected`,
  `scroll`), `table` (`id`, `headers`, `rows`: arrays of cells or `{key,
  cells, action?}`, `selected`), `badge` (`label`, `scope`, a theme
  scope), `divider` (`title`), `progress` (`fraction`, `label`), `input`
  (`id`, `value`, `placeholder`, `focused`) and `spacer` (`flex`). A tree
  nests at most 32 levels (15 through a call, whose values nest at most
  32) and holds at most 4,096 nodes, items and rows. While a surface has
  the keys (`[keys.surface]`: arrows, `pageup`/`pagedown`, `home`/`end`,
  `ret`, `tab`, `backspace`, `esc`), the core moves a list's or table's
  selection and edits a focused input itself, and the module's
  `flash_on_ui` export gets `{"panel", "type", "widget"?, "key"?,
  "index"?, "value"?, "action"?}` with `type` one of `select`,
  `activate`, `input_changed`, `input_submit`, `key` (a key the layer
  leaves unbound, by name) and `closed` (`esc` closed a float). No other
  plugin sees them. Its surfaces close when it unloads. The SDK wraps it
  in `flash_wasm_sdk::ui` (`open_surface`, `update_surface`, `event`, and
  builders: `column`, `list`, `item`, `badge`, …).
- `core.language` (ADR-021) gives a buffer semantic highlights, folding
  ranges and inlay hints, drawn and folded as a language server's are.
  - `set_semantic(doc, [[start, end, type, modifiers?], ..], rev?)`:
    offsets are bytes; `type` is a token type in the protocol's
    vocabulary (`function`, `method`, `parameter`, …; any other name `t`
    is drawn as `syntax.t`); `modifiers` is a list of names
    (`readonly`, `deprecated`, `defaultLibrary`, …).
  - `set_folds(doc, [[start, end, text?], ..], rev?)`: `text` is what a
    collapsed fold shows. These are ranges the fold commands collapse
    on request, not folds.
  - `set_inlays(doc, [[offset, text, kind?], ..], rev?)`: `kind` is
    `type` (the default), `parameter`, `blame` or `custom`.
  - Each `set_*` replaces the module's own data in that buffer and
    returns how many it kept.
  - `clear_semantic(doc)`, `clear_folds(doc)`, `clear_inlays(doc)` and
    `clear(doc)` remove it.
  - Offsets at an older revision (`{"$rev": n}`) are mapped forward, and
    refused once the revision log no longer reaches them.
  - A module's spans are drawn over the server's and the Tree-sitter
    highlights. All of it goes when the module unloads.
- `run_process`, `fs_read`, `fs_write` and `fs_list` pass the core's
  capability gate (ADR-019) before any frontend sees them: a program or
  path the plugin's grants do not cover is answered at once with the
  refusal, through `flash_on_run` / `flash_on_fs`, in both frontends.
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
optional bundled plugins, which are loaded on demand. Project-local `.wasm`
files are not loaded automatically.

| Command | Action |
| --- | --- |
| `:wasm-list` | List loaded modules. |
| `:wasm-load <name-or-path>` | Load a module by name or file path. For a name, check the user WASM directory before the embedded bundle. |
| `:wasm-unload <name>` | Remove the module and its registrations. |
| `:wasm-reload <name>` | Resolve the name again and reload; put local modules in the WASM directory to reload them by name. |
| `:wasm-switch-keymap <name-or-path>` | Replace the active keymap. Bundled choices are `helix-mode` (default), `neovim-mode`, and `chord-mode`. If the new keymap fails to compile or initialize, the previous one is loaded again. |

Reload and keymap switch resolve and read the replacement before unloading the
old module. A missing target keeps the old module; a readable replacement that
fails validation or initialization can leave it unloaded.

The embedded `quickfix` plugin binds `] q` and `[ q` to native error navigation.
Flash treats those two bindings as user actions so they can open a file named
by a compiler diagnostic. A WASM file installed on disk does not inherit that
exception, even if it replaces the embedded plugin under the same name.
