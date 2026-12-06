# Flash plugins: from startup to unload

[Study index](README.md) · [Architecture](architecture.md) · [Syntax highlighting](syntax-highlighting.md)

Flash runs two plugin hosts against one editor. A **WASM module** is a compiled
feature such as a keymap, picker launcher, or statusline. A **Luau script**
can configure the editor or extend it without a build step. Neither runtime
owns a separate copy of the document.

## What starts by default?

The [WASM manager](../../apps/flash/src/wasm_plugins.rs) embeds eight modules.
Six load by default; the other two are alternatives to the active keymap.

| Module | Role |
| --- | --- |
| `helix-mode` | Default selection-first keymap |
| `workbench` | Buffer menu, prompts, local bindings, and TODO overlays |
| `quickfix` | Build prompt, error navigation, and a results dock |
| `pickers` | Commands and bindings for finding files, text, buffers, symbols, and more |
| `statusline` | Three-zone statusline layout |
| `cmdline` | Appearance for the existing command-line prompt; the shipped defaults leave its look unchanged |
| `neovim-mode`, `chord-mode` | Optional operator-first and chorded keymaps |

WASM startup checks the `wasm/` directory under the Flash config directory
for a matching module before using the embedded copy. Extra `.wasm` files
there load at startup, except overrides for the optional bundled keymaps,
which are loaded on demand. Files in the current project are not automatically
loaded as WASM plugins. The config directory is `$XDG_CONFIG_HOME/flash/` when
`XDG_CONFIG_HOME` is nonempty, otherwise `~/.config/flash/`.

Luau runs `init.luau` after WASM boot. Bundled Luau packages generally load
lazily through commands, keys, or other declared triggers. A matching
editable package in `plugins/` under the config directory can replace a
bundled one. An extra Luau package in that directory does not load just
because it is there; load it from `init.luau` or with `:plugin-load`.
See [Luau packages](../reference/plugins.md#packages-bundled-plugins-and-lazy-loading-stage-13a).

## Trace `Space f` from key to picker

With the default bundle in normal mode, press `Space f`. Follow the call chain:

1. [`pickers/src/lib.rs`](../../wasm-plugins/pickers/src/lib.rs) registers
   `pick-files` and binds `space f` during `flash_init`. The picker plugin
   owns this binding; it isn't hardcoded into the editor kernel.
2. When input resolves to `pick-files`, the WASM host dispatches the module's
   `flash_on_command`. The callback asks the
   [SDK](../../crates/flash-wasm-sdk/src/lib.rs) to `open_picker("files")`.
3. The [`open_picker` host import](../../crates/flash-wasm/src/lib.rs) maps
   that request to the native `picker-files` command. The
   [core picker](../../crates/flash-core/src/editor/picker.rs) opens a picker
   and queues `Request::PickerWalk` for the application.
4. The application lists files and schedules matching outside the input
   loop. Results return to core picker state; the frontend draws it. The
   same WASM command works whether the picker is rendered in a terminal or
   as a floating GUI card.

If `Space f` doesn't work but `:pick-files` does, start with the active mode
and key bindings. If Flash doesn't recognize `:pick-files`, check `:wasm-list`
and any startup errors before looking at the file walker.

This is a **native picker requested by a plugin**. By contrast, a plugin using
`open_custom_picker`, `ask_input`, or `ask_confirm` receives an asynchronous
answer. The editor tags the answer with the request's owner. Both frontends
call `WasmHost::pump()` for WASM answers and timers before Luau's `resume_due`;
Luau consumes its own work, not a WASM plugin's answers.

## What a WASM load actually does

The [host](../../crates/flash-wasm/src/lib.rs) compiles and instantiates the
module once, checks the [ABI](../reference/wasm-plugins.md), and calls
`flash_init`. The instance and its `wasmi::Store` persist for later callbacks.
The editor is available to host imports through a scoped borrow during an
invocation, not through a long-lived reference kept by the plugin.

Default fuel is 50 million for initialization and command execution and 2
million for a UI provider call. Fuel limits guest instructions; it is not a
wall-clock limit on native work inside a host import. Guest commands run
with their owner's authority. Some bindings from embedded modules delegate
native commands as user actions, such as the embedded quickfix error-jump
keys. A disk override does not inherit this delegation. Luau has its own
[capability grants](../reference/plugins.md#grants) for external effects.

## Replace, reload, or recover a plugin

Registrations such as commands, modes, key layers, hooks, panels, and UI
providers carry an `Owner`. Unloading uses that identity for cleanup.
A WASM key layer is scoped to a plugin and mode: when flushing new bindings
for a mode, include the bindings you intend to keep. An unknown command name
rejects that layer as a whole rather than installing a partial keymap.

| Command | What to expect |
| --- | --- |
| `:wasm-list` | See which WASM modules are loaded. |
| `:wasm-load <name-or-path>` | Load another module by name or from an explicit file. |
| `:wasm-unload <name>` | Unload the module and remove its registrations. |
| `:wasm-reload <name>` | Resolve and read the replacement first. If that fails, the original stays loaded. If compilation or initialization fails after unload, the module can be left unloaded. |
| `:wasm-switch-keymap <name-or-path>` | Resolve and read the target first. If it fails to load after the old keymap is unloaded, the manager attempts to reload the previous keymap from its source. Restoration is best-effort, not recovery of the old instance's state. |

To customize a bundled module, run `flash --export-plugins`. It keeps existing
copies and exports two different things:

- **`wasm-src/`**: a standalone source workspace with the matching SDK. Editing
  it does not change the running module. From that directory, with Rust's
  `wasm32-unknown-unknown` target installed, `./build.sh statusline` builds
  `../wasm/statusline.wasm`. Use `:wasm-reload statusline` or restart. Move
  the override out of `wasm/` and reload to return to the embedded module.
- **`plugins/`**: editable bundled Luau packages and shared modules. For an
  already loaded package, reload it after changing its script; restart if
  you changed the package manifest or want to return to the embedded copy.

For changes **in the repository**, `./wasm-plugins/build.sh` rebuilds
[`wasm-plugins/prebuilt/`](../../wasm-plugins/prebuilt/) for embedding in the
applications, not your user overrides. The
[WASM integration tests](../../apps/flash/tests/wasm_plugins.rs) exercise the
embedded bundle, owner cleanup, keymap recovery, and coexistence with Luau:

```sh
cargo test --locked -p flash --test wasm_plugins --release
```
