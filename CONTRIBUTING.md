# Contributing to Flash

Thanks for helping. This guide covers the layout, the checks a change must
pass, and how commits are written. [`AGENTS.md`](AGENTS.md) holds the
detailed architecture rules and is kept in sync with this file.

## Layout

| Path | What lives there |
| --- | --- |
| `crates/flash-core` | The editing kernel: text, transactions, selections, history, layout, registries |
| `crates/flash-wasm`, `crates/flash-wasm-sdk` | The WebAssembly plugin host and the guest SDK (ABI v2) |
| `crates/flash-plugin` | The embedded Luau runtime and its capability grants |
| `crates/flash-term`, `apps/flash` | The terminal frontend and binary |
| `apps/flash-gui` | The GPU frontend |
| `crates/flash-syntax`, `crates/flash-lsp`, `crates/flash-pick` | Tree-sitter, the language-server client, fuzzy matching |
| `wasm-plugins/` | Bundled WASM plugins (a separate workspace) and their prebuilt modules |
| `plugins/` | Bundled Luau plugins |

## Before you open a pull request

```sh
cargo fmt -- --check
(cd wasm-plugins && cargo fmt -- --check)
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --release
```

CI runs the same checks. If you change `crates/flash-wasm-sdk` or anything
under `wasm-plugins/`, rebuild the embedded modules and commit them:

```sh
rustup target add wasm32-unknown-unknown
./wasm-plugins/build.sh
```

Interactive latency matters: `cargo test -p flash --test wasm_plugins
--release -- --nocapture` prints the plugin boot, dispatch and render costs.
Compare them with [`bench/results/README.md`](bench/results/README.md)
before and after a change on a hot path.

## Design rules in short

- Keep `flash-core` free of modal keymaps and UI chrome. When a feature
  needs something new from the kernel, add a general host capability (core,
  WASM ABI and SDK together) and build the feature as a plugin.
- Every registration a plugin makes carries its owner, so unloading a
  plugin removes everything it added.
- WASM and Luau plugins run side by side on one editor; a change must keep
  both working.
- Slow work (parsing, language servers, file walks, search) stays off the
  UI thread.

Larger design choices are recorded as ADRs in
[`docs/DECISIONS.md`](docs/DECISIONS.md); add one when you make a choice a
future contributor would otherwise have to rediscover.

## Code comments

Comments explain why the code is the way it is. Keep project-management
details (task numbers, review rounds, dates, who asked for what) in commit
messages and pull requests, not in the source.

## Commit messages

- Subject: imperative mood, at most 72 characters, with an optional area
  prefix, e.g. `quickfix: list compile errors in the dock` or
  `docs: describe the panel API`.
- Body: what changed and why, wrapped at 72 columns.
- One logical change per commit; formatting-only changes go in their own
  commit.

## License

By contributing you agree that your contributions are dual-licensed under
the MIT and Apache-2.0 licenses, as the rest of Flash is.
