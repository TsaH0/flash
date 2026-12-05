# Dragon WebAssembly Plugin Guide (ABI v2)

Every major feature in Dragon — modal and chord keymaps, workbench utilities,
pickers, quickfix, the status line, and the command line — is a standard
`wasm32-unknown-unknown` module built against **Dragon WASM ABI v2**. ABI v2
adds imports to v1 and removes none; one v1 import changed its return value
(`open_custom_picker`, below).

## Quick Start (Rust + `dragon-wasm-sdk`)

Create a `cdylib` crate depending on `dragon-wasm-sdk`:

```toml
[package]
name = "my-dragon-plugin"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
dragon-wasm-sdk = { path = "../crates/dragon-wasm-sdk" }
```

Implement `dragon_init` and any callbacks you need:

```rust
use dragon_wasm_sdk as d;

const CMD_HELLO: u32 = 1;

#[unsafe(no_mangle)]
pub extern "C" fn dragon_init() -> i32 {
    d::register_command("hello-dragon", "Open a scratch panel", CMD_HELLO);
    d::bind_key("normal", "space h", "hello-dragon");
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn dragon_on_command(cb_id: u32, _arg_ptr: i32, _arg_len: i32) -> i32 {
    if cb_id == CMD_HELLO {
        let doc = d::create_scratch("*hello*", "Hello from WebAssembly!\n");
        let _panel = d::open_panel(&d::PanelSpec {
            kind: "float".into(),
            size: 40,
            percent: true,
            collapse_below: 60,
            title: " Hello ".into(),
            header: " WASM Panel ".into(),
            footer: " Esc to close ".into(),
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
cargo build --target wasm32-unknown-unknown --release
cp target/wasm32-unknown-unknown/release/my_dragon_plugin.wasm ~/.config/dragon/wasm/
```

Or load immediately inside a running Dragon session:

```text
:wasm-load /path/to/my_dragon_plugin.wasm
```

## Required Guest Exports

| Export | Signature | Purpose |
| --- | --- | --- |
| `memory` | linear memory | Shared guest heap |
| `dragon_alloc` | `(len: i32) -> i32` | Allocates buffer for host-to-guest writes (provided by `dragon-wasm-sdk`) |
| `dragon_dealloc` | `(ptr: i32, len: i32)` | Frees buffer after host call (provided by `dragon-wasm-sdk`) |
| `dragon_init` | `() -> i32` | Entrypoint called once on load (`0` = success) |

## Optional Guest Exports (ABI v2)

| Export | Signature | Purpose |
| --- | --- | --- |
| `dragon_on_command` | `(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32` | Dispatches registered or overridden commands |
| `dragon_on_event` | `(cb_id: u32, payload_ptr: i32, payload_len: i32) -> i32` | Handles subscribed editor events |
| `dragon_render_statusline` | `(ctx_ptr: i32, ctx_len: i32) -> i64` | Returns packed `(ptr << 32) \| len` JSON `StatuslineLayout` |
| `dragon_render_cmdline` | `(kind_ptr: i32, kind_len: i32, input_ptr: i32, input_len: i32) -> i64` | Returns packed `(ptr << 32) \| len` JSON `CmdlineAppearance` |
| `dragon_on_pick` | `(ticket: i32, index: i32) -> i32` | Receives the chosen item index (`-1` if cancelled) for an `open_custom_picker` ticket |
| `dragon_on_input` | `(ticket: i32, accepted: i32, ptr: i32, len: i32) -> i32` | Receives minibuffer text for an `ask_input` ticket (`accepted = 0`: cancelled) |
| `dragon_on_confirm` | `(ticket: i32, confirmed: i32) -> i32` | Receives the yes/no answer for an `ask_confirm` ticket |
| `dragon_on_timer` | `(timer_id: i64) -> i32` | Fires when a timer from `add_timer` elapses |

Answers and timers reach a plugin through `WasmHost::pump()`, which both
frontends call once a frame (before the Luau host, which takes the rest).
Status-line and command-line renders are memoized on their inputs: a provider
must depend only on those inputs and on state its own commands change (every
plugin command, and `mark_statusline_dirty`, clears the cache).

## Host Imports (`dragon` module)

- **Modes & Keymaps:** `register_mode`, `set_mode`, `get_mode`, `bind_key`, `unbind_key`, `flush_keys`, `set_local_keymap`
- **Commands & Events:** `register_command`, `override_command`, `run_command`, `on_event`
- **Buffer Text & History:** `buffer_text`, `buffer_slice`, `buffer_line`, `buffer_replace`, `buffer_insert_at_cursor`, `buffer_undo`, `buffer_redo`, `get_buffer_info`
- **Selections, Buffers & Views:** `selection_get`, `selection_set`, `list_buffers`, `open_file`, `switch_buffer`, `list_views`, `focus_view`
- **Buffer-Local State, Overlays & Registers:** `set_buffer_var`, `get_buffer_var`, `overlay_add`, `overlay_clear`, `get_register`, `set_register`
- **Interactive UI & Timers:** `open_picker`, `open_custom_picker`, `ask_input`, `ask_confirm`, `add_timer`, `cancel_timer`
- **UI Chrome:** `register_statusline`, `mark_statusline_dirty`, `register_cmdline`
- **Panes, Panels & Quickfix:** `split_pane`, `close_pane`, `focus_pane`, `create_scratch`, `set_scratch_text`, `open_panel`, `close_panel`, `compile_run`, `quickfix_next`, `quickfix_prev`
- **Options & Feedback:** `set_option`, `get_option`, `set_buffer_option`, `set_message`, `notify`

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
- Readers returning text answer `-(needed)` when the guest buffer is too
  small; the SDK retries once at that size, so values of any length read.
- `open_custom_picker`, `ask_input`, and `ask_confirm` return a ticket
  (`>= 1`) that the matching callback receives, or `-1`. In ABI v1
  `open_custom_picker` returned `0` on success; check `>= 0` to accept both.
- A plugin has one key layer per mode: each `flush_keys` replaces it, and a
  layer naming an unknown command is refused whole.

## Swapping Keymaps & UI Plugins

- Switch keymap live: `:wasm-switch-keymap neovim-mode`, `:wasm-switch-keymap chord-mode`, or `:wasm-switch-keymap helix-mode` (an unknown target keeps the current keymap)
- Reload a plugin safely: `:wasm-reload <name>` reads the new bytes before unloading the running one
- Replace the status line or command line permanently: place your own `statusline.wasm` or `cmdline.wasm` in `~/.config/dragon/wasm/`.

The embedded `quickfix` plugin binds `] q` and `[ q` to native error navigation.
Dragon treats those two bindings as user actions so they can open a file named
by a compiler diagnostic. A WASM file installed on disk does not inherit that
exception, even if it replaces the embedded plugin under the same name.
