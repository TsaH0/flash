# Study Flash

Flash is a text editor with two frontends and one editing kernel. The kernel
owns text, selections, and layout; plugins decide how to expose those
capabilities; the terminal and GUI handle input, rendering, and I/O. This
folder explains how those pieces work together in the current checkout.

## Pick a starting point

| If you want to understand… | Start here |
| --- | --- |
| A keystroke, an edit, undo, or two views of the same file | [Architecture](architecture.md) |
| Where `Space f` comes from, why plugins have owners, or how reload works | [Plugin lifecycle](plugin-lifecycle.md) |
| Why a token has the wrong color, or how to add a language | [Syntax highlighting](syntax-highlighting.md) |

New to the codebase? Read the architecture guide first, then follow the
`Space f` trace in the plugin guide and the `print(x)` example in the syntax
guide. Each follows one visible behavior into the source.

## Where to look when changing Flash

| Change | Start in |
| --- | --- |
| Text mutation, selection mapping, undo, panes, or editor state | [`crates/flash-core/`](../../crates/flash-core/) |
| Plugin commands, bindings, or user-facing UI policy | [`wasm-plugins/`](../../wasm-plugins/) |
| A new capability for WASM plugins | Define a general primitive in [`flash-core`](../../crates/flash-core/) as needed, expose it through [`flash-wasm`](../../crates/flash-wasm/) and [`flash-wasm-sdk`](../../crates/flash-wasm-sdk/), and update the [ABI reference](../reference/wasm-plugins.md) |
| Personal configuration or scripted workflows | [`plugins/`](../../plugins/) and the [Luau reference](../reference/plugins.md) |
| Terminal rendering or input | [`flash-term`](../../crates/flash-term/) and [`apps/flash`](../../apps/flash/) |
| Desktop rendering or input | [`apps/flash-gui`](../../apps/flash-gui/) |
| Parsing and highlight queries, language-server I/O, or fuzzy matching | [`flash-syntax`](../../crates/flash-syntax/), [`flash-lsp`](../../crates/flash-lsp/), or [`flash-pick`](../../crates/flash-pick/) respectively |

For installation and first-use keys, see the [project README](../../README.md).
For a feature inventory, see [Status](../STATUS.md). For the reasons behind
design choices, see [Decisions](../DECISIONS.md). For latency numbers and how
they were collected, see [Benchmarks](../../bench/results/README.md).
