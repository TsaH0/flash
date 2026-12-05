# Dragon Architecture Study Guide

This study guide documents how Dragon is built from first principles as a
plugin-first microkernel text editor in Rust.

## Reading Order

1. **[Architecture Deep Dive](architecture.md)** — microkernel boundaries,
   rope and transaction algebra, multi-selection invariants, branching undo,
   the Dragon WASM ABI v2 host, dual-runtime Luau coexistence, the GPUI-styled
   GPU frontend, and measured sub-millisecond latency budgets.
2. **[WASM Plugin Reference (ABI v2)](../reference/wasm-plugins.md)** — guest
   exports, host imports, `dragon-wasm-sdk`, and hot-swapping keymaps and UI
   chrome.
3. **[Luau Scripting Reference](../reference/plugins.md)** — zero-compile
   configuration and workflow automation with `init.luau` and `plugins/*.luau`.
4. **[Syntax Highlighting](syntax-highlighting.md)** — how highlighting flows
   from keystroke to screen, the last-pattern-wins precedence rule, and its
   guards.
5. **[Implementation Status](../STATUS.md)** — current crate map, bundled
   plugins, and verified release metrics.

## Repository Map

| Path | Role |
| --- | --- |
| `crates/dragon-core` | Minimal microkernel: rope (`Text`), `Transaction`, `Selection`, branching `History`, tiles/panels, owner-scoped registries, memoized UI provider hooks |
| `crates/dragon-wasm` | Fuel-metered `wasmi` host implementing Dragon WASM ABI v2 (45+ host imports, `pump()` async callback delivery) |
| `crates/dragon-wasm-sdk` | Zero-boilerplate Rust guest SDK for compiling `wasm32-unknown-unknown` plugins |
| `crates/dragon-plugin` | Sandboxed Luau VM (`mlua`) for `init.luau` and quick scripts |
| `crates/dragon-syntax` | Off-thread Tree-sitter incremental syntax highlighting and text objects; Dragon-owned queries in `queries/<language>/highlights.scm` |
| `crates/dragon-lsp` | Off-thread Language Server Protocol client and diagnostics pipeline |
| `crates/dragon-pick` | Off-thread SIMD fuzzy matcher (`frizbee`) and workspace walker |
| `crates/dragon-term` | Terminal renderer consuming plugin-provided `StatuslineLayout` and `CmdlineAppearance` |
| `apps/dragon` | Terminal frontend (`crossterm`), worker pool, and `WasmPlugins` manager |
| `apps/dragon-gui` | Hardware-accelerated `wgpu` + `cosmic-text` GUI with GPUI-styled floating command palette and pickers |
| `wasm-plugins/` | 8 bundled WebAssembly plugins (`helix-mode`, `neovim-mode`, `chord-mode`, `workbench`, `quickfix`, `pickers`, `statusline`, `cmdline`) |
