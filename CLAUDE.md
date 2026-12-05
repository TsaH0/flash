# CLAUDE.md

Read and follow [`AGENTS.md`](./AGENTS.md) as the authoritative guide for this repository.

## Quick Rules
- **Flash** is a plugin-first microkernel text editor: keep `crates/flash-core` minimal (basic editing, layout, event loop, off-thread workers) and implement modal keymaps, pickers, quickfix, statusline, and command-line UI as WebAssembly plugins under `wasm-plugins/`.
- Retain full compatibility with the embedded Luau plugin runtime (`crates/flash-plugin` + `plugins/`).
- After modifying `crates/flash-wasm-sdk` or any crate in `wasm-plugins/`, always rebuild the prebuilt binaries with `./wasm-plugins/build.sh`.
- Verify changes with `cargo test -p flash --test wasm_plugins --release -- --nocapture` and ensure latencies stay within the budgets documented in `AGENTS.md` and `bench/results/README.md`.
