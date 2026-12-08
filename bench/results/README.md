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

## Terminal output: Flash's emitter vs ratatui

`FLASH_RENDER=ratatui` writes frames through ratatui 0.30 (its `Buffer`
diff and `CrosstermBackend`) instead of Flash's emitter
(`crates/flash-term/src/emit.rs`). The drawing is the same: both start
from the same composed grid, which is copied into a ratatui `Buffer`.
Reproduce with:

```sh
FLASH_BENCH_ONLY=frontend cargo bench -p flash --bench editor
```

Per event, release build, two runs agreeing within noise. The *compose*
column is the shared grid composition alone. The *write* columns are
each strategy's whole frame minus that.

| Fixture, viewport, workload | compose p50 | Flash write p50 | ratatui write p50 | Flash B p50 / p99 | ratatui B p50 / p99 |
| --- | ---: | ---: | ---: | ---: | ---: |
| medium 80×24, typing | 27.7 µs | 11 µs | 36 µs | 436 / 659 | 487 / 1,469 |
| medium 200×60, typing | 84 µs | 66 µs | 239 µs | 766 / 1,683 | 848 / 3,440 |
| medium 80×24, page up/down | 38 µs | 17 µs | 52 µs | 775 / 869 | 1,515 / 1,671 |
| unicode 80×24, page up/down | 36 µs | 15 µs | 59 µs | 1,669 / 2,210 | 4,697 / 6,718 |
| unicode 200×60, page up/down | 117 µs | 69 µs | 300 µs | 3,862 / 4,911 | 11,499 / 15,426 |
| Rust, highlighted, 80×24, typing | 33 µs | 12 µs | 39 µs | 520 / 1,348 | 575 / 2,370 |
| Rust, highlighted, 200×60, page up/down | 143 µs | 76 µs | 286 µs | 5,017 / 7,273 | 8,404 / 12,123 |

The ratatui path costs about 3–4× Flash's emitter to write a frame and
writes 1.1–3× the bytes. The time goes to three places:

- copying the grid into ratatui cells and diffing them. An unchanged
  80×24 frame takes about 30 µs, against about 9 µs for the emitter's row
  comparison;
- crossterm's per-command formatting;
- one SGR command per changed attribute and color, with named colors
  written as 256-color indexes.

Flash's emitter also joins nearby runs and erases trailing blanks with
`\e[K`. ratatui does neither, so frames that blank wide areas (scrolling,
wide characters) carry the largest byte overhead.
