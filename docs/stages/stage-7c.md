# Stage 7c — Cell grid, split views, themes, input path; Stage 7 review fixes

Status: **complete; awaiting owner approval.** An independent
architecture review of this tree
([reviews/stage-7c-architecture-review.md](../reviews/stage-7c-architecture-review.md))
found nine issues; all nine are fixed (section C.4). Branch `main`,
commit `c399783` (section B). Scope is PLAN revision
3, Stage 7c, plus the twelve Stage 7 review findings that STATUS listed
as open, plus the nine architecture-review findings.

## A. Status

| Requirement | State |
|---|---|
| Cells-per-frame counter (moved from 7b) | Done: `Stats::cells`, in the editor bench, the interactive log and replay |
| Renderer comparison decided by bytes and cells per frame | Done: `Cells` (DECISIONS 044); full and rows kept behind `FLASH_RENDER` |
| Latency readout an option, off by default; idle frame empty | Done: `status-latency`; an unchanged frame writes 0 bytes (`small_changes_write_few_bytes`) |
| Grid composites views and overlays; a second view in the renderer's tests | Done: `split`, `vsplit`, `only`, `next-tile` (`editor/tiles.rs`); `split_views_are_composed`; the random render test |
| Input-thread experiment with pty numbers for both designs | Done: the main thread polls (DECISIONS 045), both designs measured three times |
| Slow output measured against a throttled pty | Done: 256 KB/s link; no writer thread (DECISIONS 044) |
| Byte targets: cursor move tens of bytes, one-character edit about a line | Met: under 64 and under 120 bytes (test); interactive frame p50 65 bytes |
| Themes | Done (`flash_core::theme`, `[theme]` in config) |
| Stage 7 review: twelve findings | All fixed, each with a regression test (section C.3; DECISIONS 046–048) |
| 7b's remaining gate: 4,096 cases with `small-chunks` | Passed on the final tree (section E) |
| Architecture review R1–R9 | All fixed, each with a test that failed first except where section C.4 says (DECISIONS 049–053) |

## B. Commits

`c399783` (on `main`): everything in this report, the two rounds of
review fixes included, in one commit (the two rounds touch the same
hunks). The 7c code was first committed as the snapshot `2a8c37a`
(then merged as `006ee99`) before it had been built or measured;
`c399783` sits on top of it. `cargo fmt` also
reformatted four files from that snapshot (`main.rs`, `source.rs`,
`grid.rs`, `lib.rs`; whitespace and import order only).

No new dependencies.

## C. Design

### C.1 Renderer (DECISIONS 044)

A frame is composed into a `Grid` (one `Cell` per screen cell: grapheme,
style, and a flag for clusters terminals disagree on), then `Emitter`
writes what differs from the grid the terminal shows: every cell
(`Full`), whole changed rows (`Rows`), or changed runs of cells, joining
runs less than 4 cells apart (`Cells`, default). Cursor shape and
position are written only when they change; `Renderer::invalidate`
forces a full frame after a suspend.

### C.2 Input path (DECISIONS 045)

The main loop blocks in `poll` over the terminal and a wake pipe; the
threads that send messages also write a byte to the pipe. crossterm still
parses: after `poll` says the terminal is readable, `crossterm::event::poll(0)`
and `read` run on the main thread. `SIGWINCH` is forwarded to wake the
loop. `FLASH_INPUT=thread` keeps the input thread.

### C.3 Stage 7 review fixes

| # | Finding | Fix | Regression tests |
|---|---|---|---|
| 1 | Highlighting searched up to 64 KiB per visible line every frame (80 ms unchanged frame) | Matches searched only in what each line shows (plus 1 KiB), kept per (document, revision, window) between frames (`render/highlight.rs`; DECISIONS 046) | `unchanged_frames_do_not_search_again`, `highlight_work_is_bounded_by_the_visible_text`, editor bench `long-a` |
| 2 | `:%s\|a\\\|b\|X\|` replaced every `a` and `b` | A literal delimiter stays escaped in the pattern when it is a regex meta character; `$` becomes `$$` in the replacement (DECISIONS 047) | `an_escaped_meta_delimiter_stays_literal`; `substitution_specs_parse` corrected (it asserted the bug) |
| 3 | `*` after a pending background search: the old result applied | Every pattern change (`*`, `:s`, `:%s`) drops the pending search | `star_drops_a_pending_search_for_the_old_pattern`, `replace_drops_a_pending_search` |
| 4 | A stale result selected text edited inside the match | Mapped spans revalidated: the matcher must match exactly there (`Matcher::matches_at`) | `a_match_edited_during_the_search_is_dropped`, `a_match_edited_around_is_still_selected` |
| 5 | Highlights searched isolated slices: `^foo` underlined after a newline | `Matcher::find_window`: the regex sees the whole text | `highlighting_keeps_the_whole_text_as_context`, `find_window_keeps_context_and_stops_at_the_window` |
| 6 | Backward search scanned the whole text (14 ms on 1 MiB for a match at byte 2) | Stops at the first match at or after the origin; scans on only to wrap | `previous_before_does_not_scan_the_suffix`, `previous_before_matches_the_reference` (property) |
| 7 | A prefix's action changed the mode but the next key resolved in the old one | Re-resolved in the new mode (DECISIONS 048) | `a_key_after_a_mode_changing_prefix_uses_the_new_mode`, `a_key_after_a_prompt_opening_prefix_goes_to_the_prompt` |
| 8 | Option changes re-laid out only the focused split | Every view on screen is re-scrolled | `option_changes_reconfigure_every_visible_split` |
| 9 | A split copied resolved options but not the view's scoped values | `Options::copy_view`; the new view resolves from its own copy | `a_split_copies_view_scoped_options` |
| 10 | Esc after `:noh` and a new search brought highlights back | Visibility saved and restored with the pattern | `esc_restores_highlight_visibility` |
| 11 | U+100000 typed as Enter (key IDs overlapped Unicode) | Tagged ranges above any `char`; exhaustive match | `every_key_has_its_own_sort_key`, `supplementary_characters_insert_themselves` |
| 12 | `vsplit` 18 times at width 65,535 overflowed | Saturating offsets clamped to the area | `repeated_splits_at_the_largest_area_stay_inside`, `many_splits_on_the_widest_screen_do_not_overflow` |

Every regression test was run before its fix and failed for the reason
in the finding. The tests of the two new `Matcher` functions
(`matches_at`, `find_window`) failed by not compiling first. Guards for
behaviour that was already right passed from the start:
`a_match_edited_around_is_still_selected`,
`highlighting_on_a_scrolled_long_line`,
`a_match_across_a_wrapped_row_break_is_underlined`,
`previous_before_matches_the_reference`, and the editor-level split
overflow test (written after the tiling fix).

### C.4 Architecture review fixes

| # | Finding | Fix | Regression tests |
|---|---|---|---|
| R1 | Overwrite confirmation saved to the document's own path, not the one that conflicted | The question carries `{ doc, path }` (DECISIONS 049) | `overwrite_confirmation_saves_to_the_path_that_conflicted`, `overwrite_confirmation_saves_a_scratch_document`, `a_snapshot_conflict_confirms_the_snapshot_path`; pty `confirming_an_overwrite_writes_the_file_asked_for` |
| R2 | Sibling splits kept stale layout, scroll and cursor after edits: blank panes, 8.4 ms frames on a long line | `Editor::sync_visible` after every event and public commit/undo/redo/goto (DECISIONS 049) | five `…_keep(s)_the_sibling_valid` / `…sibling_follows…` tests, `typing_on_a_long_line_shown_twice_walks_only_near_the_cursor`; bench `long-x` |
| R3 | A cell-diff frame left cells a disputed cluster overdrew | `Cell::spill`; runs extended over it; U+FFFD where it would wrap (DECISIONS 050) | `an_incremental_frame_repairs_what_a_disputed_cluster_overdraws`, `a_disputed_cluster_beside_a_separator_leaves_it_intact`, `a_disputed_cluster_never_wraps_at_the_right_edge` |
| R4 | New documents from the CLI and `:open` ignored `default-line-ending` | `Editor::new_document`, the one factory (DECISIONS 049) | `new_documents_take_the_default_line_ending`, `a_missing_file_opened_later_takes_the_default_line_ending`, `a_loaded_file_keeps_its_line_ending`; pty `a_new_file_takes_the_configured_line_ending` |
| R5 | Polled input could starve signals and worker results | At most 16 inputs in a row before the channel (DECISIONS 051) | `endless_input_does_not_starve_the_channel`; pty guard `a_signal_is_served_while_keys_keep_arriving` (both designs) |
| R6 | Every event's timing kept for the whole session, logging off | Last timing only unless logging; cap 262,144; frames counted once (DECISIONS 051) | `disabled_stages_keep_only_the_last_timing`, `recording_keeps_at_most_its_cap`, `a_batch_frame_is_counted_once` |
| R7 | Enter accepted the last valid prefix of an invalid pattern | The prompt stays open with the error (DECISIONS 049) | `enter_on_an_invalid_pattern_keeps_the_prompt`, `esc_on_an_invalid_pattern_restores_the_previous_search`, `an_invalid_pattern_drops_a_pending_search` |
| R8 | Declared MSRV did not describe the test toolchain | 1.85 to build, 1.88 to test, written in `Cargo.toml` (DECISIONS 053) | none (documentation); all targets built with 1.90.0 |
| R9 | In-place save truncated before the backup's name was flushed; `dir_synced` always true | `Phase::BackupDir` before truncation; truthful `dir_synced`; permissions before fsync (DECISIONS 052) | `an_unflushed_backup_stops_the_in_place_write`, `an_in_place_save_reports_the_directory_flush`, `permissions_are_set_before_the_flush` |

Each test was run before its fix and failed for the finding's reason,
except: the pty tests for R1 and R4 were written after the fix and then
shown to fail with the old behaviour put back; the R5 pty guard passes
with and without the fix (a pty drains between the writer's bursts; the
unit test is the one that failed); the R2 walk bound and
`a_loaded_file_keeps_its_line_ending` guard behaviour that was already
right (the walk bound's view check fails without the fix).

### C.5 Follow-up review fixes

A second independent review
([reviews/stage-7c-follow-up-review.md](../reviews/stage-7c-follow-up-review.md))
verified R1–R9 on a frozen copy of the tree and found three remaining
issue groups, all fixed (DECISIONS 054):

| # | Finding | Fix |
|---|---|---|
| F1 | Named commands and hook edits left visible views stale (R2 partial) | Views prepared at the end of `flush_events`, the outermost boundary |
| F2 | `:wq` quit after a failed save; a cancelled `:wq` save-as quit at a later save | Typed `QuitAfter` intent: success of that save only; cancelled by failure, decline, or cancel |
| F3 | Spill saturated to 255 before the fit check: a 402-cell cluster written raw on a 300-column screen (R3 partial) | Fit judged on the full width; spill over 255 falls back to U+FFFD |
| note | Frames caused only by worker results were not in frame statistics; stale 16 MiB comment | Separate `Frame` samples, one per frame written; sizes restated |

The review's note on Stage 8 (marker IDs documented as session-global
while each document has its own slot map) is fixed on `stage-8`.

## D. Tests

New since 7b: 18 in `flash-core` (find, search, keymap, editor, tiles;
one property test), 5 in the renderer, 2 pty tests (both input designs).
For the architecture review: 18 in `flash-core`, 3 in the renderer, 4
in the app's library, 3 pty tests. Workspace: 441 passed, 0 failed, 2
ignored (the pty measurements). After the follow-up fixes: 454 passed,
0 failed, 2 ignored.

## E. Commands run

On the final tree:

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --offline --workspace --all-targets -- -D warnings`, and
  with `--all-features`: clean.
- `cargo test --offline --workspace --no-fail-fast`: 441 passed, 0
  failed, 2 ignored (after the architecture-review fixes).
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --features small-chunks --lib`:
  346 of 346 before the architecture review (381 s; the 7b gate that
  was still open); 364 of 364 on the final tree (394 s).
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --lib`:
  346 of 346 before the review; 365 of 365 on the final tree (119 s;
  that build also had one Stage 8 property test,
  `map_through_groups_matches_map_pos`, added while the gates ran).
- `cargo +1.90.0 test --offline --workspace --no-run`: every target
  builds (DECISIONS 053).
- pty suite 25 times in a row with the new default: no failure; 15 times
  with each input design before the harness fix (one failure, explained
  in DECISIONS 045).
- `cargo bench -p flash --bench editor` on 7b (`3f87ccb`), the 7c
  snapshot (`HEAD`), and this tree, twice each, same day.
- `input_and_output_paths` three times, `interactive_latency` three
  times per input design and three times on 7b.

## F. Benchmarks

Results: `bench/results/stage-7c-paths.jsonl`,
`stage-7c-interactive.jsonl`, `stage-7c-editor.jsonl`. Same machine,
release. The machine was slower this session than in the 7b report (the
7b bench gave 45–50 µs here for what the 7b report has at 28.7 µs), so
every comparison below is same-day.

**Interactive, real pty** (1 MB, 80×24, 500 keys 5 ms apart), µs p50 /
p99, three runs each:

| | total | hand-off | render stage | frame bytes p50 |
|---|---|---|---|---|
| 7b | 244 / 448; 301 / 583; 296 / 505 | 86–123 | 95–106 | 558 |
| 7c, input thread | 416 / 674; 437 / 739; 411 / 768 | 104–125 | 229–250 | 65 |
| 7c, main thread (default) | 334 / 543; 334 / 525; 318 / 589 | ~1 | 253–264 | 65 |

**Editor end to end** (in process, insert-mode key pattern), µs p50,
two runs: small 80×24 7b 45–51 → 7c cells 82–87; small 200×60 91–104 →
331–334; medium 80×24 73–99 → 111–113; one-line 80×24 20 → 65–67. The
review fixes changed nothing measurable (`HEAD` against this tree).

**Highlighting** (24 lines of 70,000 `a`, `.`, 80×24): unchanged frame
p50 139 ms → 0.19 ms; event p99 134 ms → 0.48 ms. DECISIONS 046.

**pty-side paths and the slow link**: DECISIONS 044 and 045.

**After the architecture review** (`bench/results/stage-7c-review-editor.jsonl`,
same machine, one run): the editor bench is within the run-to-run
spread of the earlier runs (small 80×24 cells p50 79 µs; 200×60 315–346
µs). The new `long-x` case, one 100,000-byte line typed at its end,
80×24, a key plus its frame: one view p50 46 µs / p99 50 µs; two
side-by-side views of the document 48 / 53 µs, against 8,552 / 8,939 µs
with the R2 fix taken out (same day; DECISIONS 049).

## G. Review

Implementer's review, then an independent architecture review of the
whole tree ([reviews/stage-7c-architecture-review.md](../reviews/stage-7c-architecture-review.md);
findings R1–R9, all fixed, section C.4). The review's broader
recommendations not taken in this stage: a root README, CI (formatting,
clippy, tests, the toolchain minimums), bounded I/O queues before Stages
9–10 add workers, and one shared implementation of synchronous and
threaded save/open (`requests::execute` against `Io`).

Implementer's review:

| # | Severity | Finding | Resolution |
|---|---|---|---|
| 1 | Major | Composing the grid costs 2–3× the 7b renderer's CPU per frame (render stage 95–106 → 229–264 µs p50; 24 ns per cell written). | Recorded (DECISIONS 044) with the follow-ups; within every section 4 target. Owner decision requested (section I). |
| 2 | Major | The panic-restore pty test failed intermittently with the polled loop. | Harness race (output read after exit); fixed in `wait_exit`, 25 clean runs. |
| 3 | Minor | The pty measurement did not pass clippy (`type_complexity`). | A named `Run` type. |
| 4 | Minor | A highlight match longer than its window plus 1 KiB is cut; one starting before the layout's mark is not underlined in that line. | Accepted (display only; DECISIONS 046). |
| 5 | Note | In the polled design the interactive log's queue stage is ~1 µs by construction. | Designs compared on pty-side numbers (DECISIONS 045). |

## H. Known limitations

- Grid composition CPU (G.1).
- A jump along a long line walks from the last mark (DECISIONS 040):
  about 71 ms at the end of a 70,000-byte line in the highlight bench,
  with or without highlighting.
- `:%s` runs on the main thread; a backward search still reads from the
  start of the text up to its origin.
- File ownership preservation is tested only by simulation (needs root).
- A disputed cluster in the last columns of the screen is drawn as
  U+FFFD (DECISIONS 050).
- An in-place save (hard links, other owner) fails on a file system
  that refuses directory flushes (DECISIONS 052). No crash or
  power-loss test of either save path exists.
- Rust 1.85 (build) and 1.88 (tests) are declared, not tested: the
  oldest toolchain here is 1.90.0 (DECISIONS 053).
- I/O job and completion queues are unbounded (review section 3.C).

## I. Questions for the reviewer

- Keep the grid's CPU cost for 8.6× fewer bytes per frame, or make the
  grid cheaper before Stage 8 (`Copy` cells with a side table for long
  graphemes; composing only rows whose inputs changed)?
- The polled input loop is now the default; `FLASH_INPUT=thread` keeps
  the old design. Remove the thread design after a release, or keep both?

## J. Next stage

Stage 8: markers and decorations (PLAN).
