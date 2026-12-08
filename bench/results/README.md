# Flash Benchmark Results

These are recorded release-mode baselines for Flash WASM ABI v2 and the six
default modules (`helix-mode`, `workbench`, `quickfix`, `pickers`, `statusline`,
`cmdline`). The integration test also exercises live keymap switching. To
measure the current build's startup, command dispatch, and render costs:

```bash
cargo test --config 'profile.release.lto="thin"' -p flash --test wasm_plugins --release -- --nocapture --test-threads=1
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
| WASM statusline render (first call) | 196 µs | 3-zone styled statusline layout via `flash_render_statusline` |
| WASM statusline render (1,000-call avg, uncached) | 56.10 µs | The context changes every call (cursor moved): the plugin runs |
| WASM statusline render (1,000-call avg, cached) | 0.101 µs | Unchanged context: the memoized layout, no WASM call |
| WASM command-line render (first call) | 477 µs | Styled command-line overlay via `flash_render_cmdline` |
| WASM command-line render (1,000-call avg, cached) | 0.036 µs | Unchanged prompt kind and input: no WASM call |

Raw structured numbers are stored in [`wasm-latency.json`](./wasm-latency.json).

## wasmi 0.40 → 2.0.5

Same machine, release builds of `main` (wasmi 0.40) and the upgrade
(wasmi 2.0.5, eager compilation), alternated 7 times. Medians:

| Metric | wasmi 0.40 | wasmi 2.0.5 | Change |
| --- | ---: | ---: | ---: |
| WASM statusline render (1,000-call avg, uncached) | 64.9 µs | 45.5 µs | −30% |
| Neovim `dd` WASM command chain | 21 µs | 21 µs | same |
| 6-plugin WASM boot | 6.8 ms | 8.1 ms | +18% |
| WASM statusline render (first call) | 244 µs | 626 µs | one-time |
| Notebook 500×40: open | 53.1 ms | 34.2 ms | −36% |
| Notebook 500×40: redraw | 33.6 ms | 24.6 ms | −27% |
| Notebook 500×40: cell change | 21.1 ms | 15.6 ms | −26% |
| Notebook 100×20 with 16 KB images: open | 23.2 ms | 15.1 ms | −35% |

wasmi 2 charges fuel per Wasm operator rather than per fused register
instruction, so the same work costs about 2.5× the fuel. The heaviest call
in the test suite used 28.4M of the 50M command budget on 0.40 and 71.2M on
2.0. The default budgets were raised 2.5× (125M command, 5M render) to keep
the same headroom.

A dev build now compiles wasmi and its parser optimized. A debug build
boots its plugins in 15–20 ms instead of 55 ms on 0.40 (84 ms on 2.0
without the optimization).
