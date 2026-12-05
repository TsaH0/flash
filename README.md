<p align="center">
  <img src="docs/assets/dragon-logo.svg" width="112" height="112" alt="Dragon logo">
</p>
<h1 align="center">Dragon</h1>
<p align="center"><strong>A plugin-first modal text editor for the terminal and desktop.</strong></p>
<p align="center">
  <a href="#getting-started">Getting started</a> ·
  <a href="#first-steps">First steps</a> ·
  <a href="#extending-dragon">Plugins</a> ·
  <a href="#documentation">Documentation</a>
</p>

Dragon is a Rust text editor with a small editing kernel and a replaceable
feature layer. The terminal and GPU frontends share the same core, config, and
plugins. Keymaps, pickers, quickfix, the statusline, and the command line ship as
WebAssembly modules that you can replace without rebuilding the editor.

## Highlights

- **Modal, multi-selection editing.** Start with a selection-first keymap, or
  switch to an operator-first or chorded keymap while the editor is running.
- **Navigation and code intelligence.** Find files, search project text, and
  browse symbols and diagnostics. Tree-sitter highlighting and language-server
  communication run off the UI thread.
- **Built-in workbench tools.** Work across splits and panels, run a build, and
  jump to errors from the quickfix list.
- **Two ways to extend the editor.** Develop reusable features with the WASM
  SDK or script everyday workflows in Luau without compiling anything.

## Getting started

Build from source with Rust 1.89 or newer, a C compiler, and a C++17 compiler:

```sh
git clone https://github.com/TsaH0/dragon.git
cd dragon
cargo build --locked --release -p dragon -p dragon-gui

./target/release/dragon README.md       # Terminal
./target/release/dragon-gui README.md   # Desktop
```

Omit `-p dragon-gui` for a terminal-only build. Prebuilt WASM plugins are
included; the `wasm32-unknown-unknown` target is only needed to rebuild them.

To put both binaries on your user `PATH` (if it includes `~/.local/bin`):

```sh
install -Dm755 target/release/dragon ~/.local/bin/dragon
install -Dm755 target/release/dragon-gui ~/.local/bin/dragon-gui
```

## First steps

These keys use the default selection-first keymap. Press `Esc` to return to
normal mode before using the following bindings:

| Action | Key or command |
| --- | --- |
| Find a file | `Space f` |
| Search project text | `Space /` |
| Browse open buffers | `Space b` |
| Open the command palette | `Space ?` |
| Prompt for a build command | `Space x` |
| Save / quit | `:w` / `:q` |

Dragon uses `$XDG_CONFIG_HOME/dragon/` when `XDG_CONFIG_HOME` is set and
nonempty, otherwise `~/.config/dragon/`. Put editor settings in `config.toml`
and startup scripts in `init.luau` there. Both frontends also accept
`--config <file>` and `--init <file>` to select those files explicitly.

## Extending Dragon

**WebAssembly.** Run `:wasm-list` to see loaded plugins. Try
`:wasm-switch-keymap neovim-mode` or `:wasm-switch-keymap chord-mode` to change
how you edit. Put modules in the `wasm/` subdirectory of your Dragon config
directory to load extra plugins or override bundled ones. To edit a bundled
plugin without rebuilding Dragon, start with `dragon --export-plugins` and
follow the [WASM guide](docs/reference/wasm-plugins.md#customizing-a-bundled-plugin).

**Luau.** Script commands, hooks, scratch buffers, and panels in
`init.luau`, or load additional scripts with `ed:load_plugin(path)` from
that file. The [Luau plugin guide](docs/reference/plugins.md) explains lazy
loading and how to edit copies of the [bundled scripts](plugins/).

## Documentation

| Guide | What it covers |
| --- | --- |
| [Architecture](docs/study/architecture.md) | The editing kernel, plugin runtimes, and frontends |
| [Feature status](docs/STATUS.md) | Implemented capabilities and bundled modules |
| [Syntax highlighting](docs/study/syntax-highlighting.md) | Parsing, themes, and query development |
| [WASM plugin SDK](docs/reference/wasm-plugins.md) | Plugin development and the host ABI |
| [Luau plugin API](docs/reference/plugins.md) | Scripting and plugin capabilities |
| [Benchmarks](bench/results/README.md) | Measured plugin startup and dispatch latency |
| [Contributor guide](AGENTS.md) | Workspace layout and development checks |

## Development

```sh
cargo check --locked --workspace
cargo test --locked -p dragon --test wasm_plugins --release
```

After changing bundled WASM plugins or their SDK, rebuild the modules embedded
in the applications:

```sh
rustup target add wasm32-unknown-unknown
./wasm-plugins/build.sh
```

Third-party license notices are in [`LICENSES/`](LICENSES/) and alongside the
vendored code in [`vendor/`](vendor/).
