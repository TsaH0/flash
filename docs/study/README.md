# Flash Architecture Study Guide

This study guide documents how Flash is built from first principles as a
plugin-first microkernel text editor in Rust.

## Reading Order

1. **[Architecture Deep Dive](architecture.md)** — microkernel boundaries,
   rope and transaction algebra, multi-selection invariants, branching undo,
   the WASM ABI v2 host, the Luau runtime, GPU rendering, and layout caching.
2. **[WASM Plugin Reference (ABI v2)](../reference/wasm-plugins.md)** — guest
   exports, host imports, `flash-wasm-sdk`, and hot-swapping keymaps and UI
   chrome.
3. **[Luau Scripting Reference](../reference/plugins.md)** — zero-compile
   configuration and workflow automation with `init.luau` and `plugins/*.luau`.
4. **[Syntax Highlighting](syntax-highlighting.md)** — how highlighting flows
   from keystroke to screen, the last-pattern-wins precedence rule, and its
   guards.
5. **[Implementation Status](../STATUS.md)** — bundled plugins, runtime
   capabilities, and links to benchmarks.

## Repository Map

| Path | Role |
| --- | --- |
| `crates/flash-core` | Minimal microkernel: rope (`Text`), `Transaction`, `Selection`, branching `History`, tiles/panels, owner-scoped registries, memoized UI provider hooks |
| `crates/flash-wasm` | Fuel-metered `wasmi` host implementing Flash WASM ABI v2 (45+ host imports, `pump()` async callback delivery) |
| `crates/flash-wasm-sdk` | Zero-boilerplate Rust guest SDK for compiling `wasm32-unknown-unknown` plugins |
| `crates/flash-plugin` | Sandboxed Luau VM (`mlua`) for `init.luau` and quick scripts |
| `crates/flash-syntax` | Off-thread Tree-sitter incremental syntax highlighting and text objects; Flash-owned queries in `queries/<language>/highlights.scm` |
| `crates/flash-lsp` | Off-thread Language Server Protocol client and diagnostics pipeline |
| `crates/flash-pick` | Off-thread SIMD fuzzy matcher (`frizbee`) and workspace walker |
| `crates/flash-term` | Terminal renderer consuming plugin-provided `StatuslineLayout` and `CmdlineAppearance` |
| `apps/flash` | Terminal frontend (`crossterm`), worker pool, and `WasmPlugins` manager |
| `apps/flash-gui` | Hardware-accelerated `winit` + `wgpu` + `cosmic-text` GUI with floating pickers |
| `wasm-plugins/` | 8 bundled WebAssembly plugins (`helix-mode`, `neovim-mode`, `chord-mode`, `workbench`, `quickfix`, `pickers`, `statusline`, `cmdline`) |
