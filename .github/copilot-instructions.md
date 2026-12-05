# GitHub Copilot Instructions for Flash

Follow [`AGENTS.md`](../AGENTS.md) for full repository context, architecture boundaries, and conventions.

## Core Guardrails
1. **Plugin-first microkernel**: Do not add hardcoded modal keymaps, pickers, quickfix UI, statusline layouts, or command-line themes to `crates/flash-core`. Expose general host capabilities via `crates/flash-wasm` + `crates/flash-wasm-sdk`, and implement features as WASM plugins in `wasm-plugins/`.
2. **Keep Luau working**: Preserve the embedded Luau runtime (`crates/flash-plugin`) alongside WASM on the same `Editor`.
3. **Sync ABI & prebuilts**: Any change to `crates/flash-wasm-sdk` or `wasm-plugins/*` must be followed by `./wasm-plugins/build.sh` so `wasm-plugins/prebuilt/*.wasm` stays up to date.
4. **Verify speed & behavior**: Run `cargo test -p flash --test wasm_plugins --release -- --nocapture` and preserve Flash's microsecond WASM dispatch and sub-10 ms cold-boot budgets.
