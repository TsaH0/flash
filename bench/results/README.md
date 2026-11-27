## Reading the PTY comparison results

In `neovim-pty.jsonl`, `mitos-pty-text.jsonl`, and `mitos-pty-rust.jsonl`,
`first` and `last` measure time from an input write to the first and last
PTY reads observed in its 5 ms window. `printable_first` restricts the
same observation to windows following printable inputs. Windows with no
output are counted separately and excluded from these percentiles.

These are **not per-key response times**: a read may contain an earlier
key's redraw or unrelated output. Checking the saved file verifies the
typing workload, not which key caused each read.

The Stage 11c-2 picker benchmark uses a different method: it waits for
the expected change on the emulated screen. Its stream byte count covers
the entire measured window, not individual key intervals.
