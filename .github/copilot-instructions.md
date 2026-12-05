# GitHub Copilot Instructions for Dragon

Follow [`AGENTS.md`](../AGENTS.md) for full repository context, architecture boundaries, and conventions.

## Core Guardrails
1. **Plugin-first microkernel**: Do not add hardcoded modal keymaps, pickers, quickfix UI, statusline layouts, or command-line themes to `crates/dragon-core`. Expose general host capabilities via `crates/dragon-wasm` + `crates/dragon-wasm-sdk`, and implement features as WASM plugins in `wasm-plugins/`.
2. **Keep Luau working**: Preserve the embedded Luau runtime (`crates/dragon-plugin`) alongside WASM on the same `Editor`.
3. **Sync ABI & prebuilts**: Any change to `crates/dragon-wasm-sdk` or `wasm-plugins/*` must be followed by `./wasm-plugins/build.sh` so `wasm-plugins/prebuilt/*.wasm` stays up to date.
4. **Verify speed & behavior**: Run `cargo test -p dragon --test wasm_plugins --release -- --nocapture` and preserve Dragon's microsecond WASM dispatch and sub-10 ms cold-boot budgets.
