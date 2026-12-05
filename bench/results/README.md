# Dragon Benchmark Results

These are recorded release-mode baselines for Dragon WASM ABI v2 and the six
default modules (`helix-mode`, `workbench`, `quickfix`, `pickers`, `statusline`,
`cmdline`). The integration test also exercises live keymap switching. To
measure the current build's startup, command dispatch, and render costs:

```bash
cargo test --config 'profile.release.lto="thin"' -p dragon --test wasm_plugins --release -- --nocapture --test-threads=1
```

`--test-threads=1` avoids concurrent tests in the same test binary. The
integration test prints one startup sample per process; the warm-start and
single-plugin figures below came from separate measurements. The results
are machine-dependent and are not pass/fail thresholds.

| Metric | Measured Latency | Notes |
| --- | ---: | --- |
| 6-plugin WASM boot (first in process) | 7,497 µs (range 4,771–8,445) | Compiles & instantiates all 6 default plugins; cold caches make it noisy |
| 6-plugin WASM boot (best of 7, warm) | 3,315 µs | Same work with warm caches; `workbench` accounts for ~925 µs |
| Neovim `dd` WASM command chain | 12 µs | `collapse` + `select-line` + `delete-selection` via WASM ABI |
| WASM statusline render (first call) | 196 µs | 3-zone styled statusline layout via `dragon_render_statusline` |
| WASM statusline render (1,000-call avg, uncached) | 56.10 µs | The context changes every call (cursor moved): the plugin runs |
| WASM statusline render (1,000-call avg, cached) | 0.101 µs | Unchanged context: the memoized layout, no WASM call |
| WASM command-line render (first call) | 477 µs | Styled command-line overlay via `dragon_render_cmdline` |
| WASM command-line render (1,000-call avg, cached) | 0.036 µs | Unchanged prompt kind and input: no WASM call |

Raw structured numbers are stored in [`wasm-latency.json`](./wasm-latency.json).
