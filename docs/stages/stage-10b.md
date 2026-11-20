# Stage 10b — Fixes from the code review of Stages 1–10

Status: **done on branch `stage-10b`** (from `stage-10`), awaiting the
owner's approval after the fixes for their four reviews (R1–R12). Commits
`41cc90c..HEAD` (the first is the PLAN change that defined this stage).

## What this stage was

A `/code-review high` of Stages 1–9 (43 findings) and of Stage 10
(10 findings), run on `stage-10` on 2026-11-19. PLAN §5 Stage 10b had
only a summary, with several entries cut off. The full list was recovered
from the review session's transcript and every entry below is mapped to
it. The cut-off summary entries are: `is_modified` (C1), Enter (C2),
quitting (C3), the highlight failure (C7), the search match (C8), the
CRLF trace (C9), the pty tests (C10), the kitty pop (C12), and D1, D5, D8
and D11.

Rules (PLAN Stage 10b): one fix per commit, each with a regression test
that failed before the fix. A finding that does not hold is recorded as
not a bug with evidence. Cleanups (group D) change no behaviour and are
covered by the existing tests. Hot-path items were timed before and after.

## Findings and resolutions

"Before" is what the regression test saw on the unfixed code.

### Group A: hangs, lost saves, a broken terminal, a broken common key

| # | Finding | Resolution | Commit | Test |
|---|---|---|---|---|
| 1 | Terminal hang-up: polled loop spins at 100% CPU, never exits | Fixed. Polled checks `poll(2)` for a hang-up before calling into crossterm and reports it as a read error. | `cdec1b3` | `pty::a_terminal_that_hangs_up_ends_the_editor` |
| 2 | `x` fails when the selection ends in a non-ASCII character | Fixed (shared `floor_char_boundary`) | `15b59ce` | `mode::tests::select_line_over_a_selection_ending_in_a_multibyte_character` (before `[(0,2)]`, want `[(0,3)]`) |
| 3 | No in-place fallback when the directory refuses a temp file or rename (bind mounts) | Fixed. Falls back to the in-place save (`SaveMethod::InPlaceDirectory`); the target is opened for writing first; the backup goes to the temp directory, mode 0600, when the file's directory takes no new file. DECISIONS 065. | `5eeafe5` | `file::tests::{save_into_a_read_only_directory_writes_in_place, save_of_a_read_only_file_in_a_read_only_directory_changes_nothing, a_refused_rename_falls_back_to_in_place}` (the old test asserted the defect and was replaced) |
| 4 | Names near `NAME_MAX` cannot be saved | Fixed | `ce87d83` | `file::tests::a_name_near_the_length_limit_saves` |
| 5 | A save conflict replaces an open prompt without closing it | Fixed. The open prompt is closed as declined, not queued. | `c4d6cd8` | `commands_tests::{a_conflict_closes_an_open_search_prompt_first, a_conflict_replacing_a_save_as_prompt_drops_its_quit, a_repeated_conflict_keeps_its_question}` |
| 6 | Overlapping saves overwrite each other's saving mark | Fixed in the core API. Not reachable in the app, whose I/O worker already serialises saves per document. The modified-flag half is not a bug: the last save to finish is the last one written. | `656c651` | `commands_tests::overlapping_saves_keep_each_others_saving_mark` |
| 7 | A worker thread's panic restores the terminal under the running editor | Fixed | `7a3f7e5` | `pty::a_worker_panic_keeps_the_terminal_and_the_editor` (before: timed out in cooked mode) |
| 9 | `load` reads metadata by path before opening | The conflict part is fixed: metadata now comes from the open file. **Deferred:** a FIFO swapped in between the check and the open still blocks the open. The fix needs `O_NONBLOCK`, which means a libc/rustix dependency in `flash-core` (owner approval). | `bbb60ce` | `file::tests::load_records_the_state_of_the_file_it_read` |
| 10 | A resize there and back in one batch leaves stale cells | Fixed (a resize invalidates the renderer). The finding is confirmed by the test. | `5b40357` | `pty::a_resize_back_to_the_same_size_redraws_everything` (before: no full clear within 20 s) |

### Group B: wrong behaviour without data loss

| # | Finding | Resolution | Commit | Test |
|---|---|---|---|---|
| 8 | A config reload drops `:set` globals | Fixed. A reload replaces the values the config set and keeps `:set` values unless the new config sets them. DECISIONS 066. | `cd3ca41` | `config::tests::reloading_keeps_set_values_the_config_does_not_set` |
| 11 | Secondary cursors drawn at the head, not on the cursor grapheme | Fixed. Both cases are confirmed (one cell past; none for backward selections). | `563a92f` | `render::tests::secondary_cursors_are_drawn_on_their_cursor_grapheme` (before `[5]`, want `[4, 8]`) |
| 12 | Super/Hyper/Meta dropped, so the chord arrives as the bare key | Fixed. Such chords are dropped. Binding them is deferred: the core has no name for these modifiers, and Helix's default keymap uses none. | `9b91209` | `input::tests::chords_with_modifiers_the_editor_cannot_name_are_dropped` |
| 13 | Cut shows no status message | Fixed | `92ae9ba` | `commands_tests::cut_reports_what_it_cut` |
| 14 | `\\` in a `:s` replacement gives two backslashes | Fixed | `6fd6502` | `find::tests::a_doubled_backslash_in_a_replacement_is_one_backslash` |
| 15a | `w` stops mid-word inside a combining cluster | Fixed | `1f3315b` | `motion::tests::word_forward_from_inside_a_combining_cluster` (before 3, want 6) |
| 15b | A stale layout hint makes vertical motion fail | Fixed. Also guards `Columns::row`. | `4ef273f` | `motion::tests::vertical_motion_ignores_a_stale_hint` (before: an `Err` unwrap panic) |

### Group C: smaller behaviour issues

| # | Finding | Resolution | Commit | Test |
|---|---|---|---|---|
| C1 | Typing `x` then Backspace leaves the document modified | Fixed | `1723f09` | `history_tests::a_group_that_cancels_out_is_not_a_modification` |
| C2 | Enter on an empty select/split/keep prompt reopens it | Fixed | `bfc911f` | `select::tests::enter_on_an_empty_pattern_prompt_closes_it` |
| C3 | Quitting during a slow save freezes the screen for up to 30 s | Fixed. The terminal is restored first and a line says the editor is waiting. **Deferred:** Ctrl+C during that wait is still ignored, because signal-hook keeps SIGINT caught. | `623c7d7` | `pty::exiting_during_a_slow_save_restores_the_terminal_first` |
| C4 | A second view far along a long line goes unhighlighted | **Not a bug.** The test passes on the unchanged code: `sync_visible` (Stage 7c R2) keeps every visible view's layout current. It was added as a test. | `005067e` | `syntax_tests::a_second_view_far_along_a_long_line_keeps_its_window` |
| C5 | The match limit of 256 silently drops highlights | Fixed. A window past the limit is highlighted in full. | `5a91bdd` | `flash-syntax tests::a_window_past_the_match_limit_is_fully_highlighted` (before 256 of 1000) |
| C6 | Language detection does not follow an edited first line | Fixed (with D2) | `ba214f3` | `syntax_tests::typing_a_shebang_detects_the_language` (before `None`) |
| C7 | A query or grammar that fails to load disables the language silently | Fixed. Reported once. | `8c98e19` | `flash-syntax tests::a_broken_query_is_reported_once` |
| C8 | A visible search match that starts before the window is not underlined | Fixed | `4c8bc5f`, `04f5a9d` | `render::tests::a_match_starting_before_the_window_is_found` (before `[]`) |
| C9 | A CRLF trace line of exactly the length limit is rejected | Fixed | `ba01b86` | `trace::tests::the_line_limit_excludes_a_crlf_terminator` |
| C10 | The pty tests sleep a fixed 200 ms and leave editors behind | Fixed. They wait for the save report, and `Drop` kills the child. | `beb98d9` | The harness itself; the pty suite passes. |
| C11 | Orphaned half of a wide grapheme in the grid (latent) | Fixed | `bbecde7` | `grid::tests::a_wide_grapheme_over_half_of_another_leaves_no_orphan` |
| C12 | Kitty keyboard pop after a failed push (latent) | Fixed. The state is recorded only after the write succeeds. | `388750a` | `terminal::tests::the_flag_state_follows_what_was_written` |

### Group D: performance and cleanup

Timings were taken in release mode on a 13th Gen Intel Core i7-1355U on
2026-11-19, when each commit was made. They were not re-run for this
report.

| # | Finding | Resolution | Commit | Evidence |
|---|---|---|---|---|
| D1 | A commit validates its change set three times | Validated once | `b334d46` | `bench document`: 10k-selection commit, medium −16.7% (2.70 ms), large −12.6% (18.5 ms); undo of 10k −14 to −18%. The `markers one/100000` +12% was noise: the same with the change stashed. |
| D2 | Every option change re-detects every document's language | Option changes only re-apply highlighting and the language server | `ba214f3` | With C6 |
| D3 | Every message reruns every document's syntax windows | Skipped when nothing changed | `0401390` | Idle `take_requests` with 20 documents: 1.73–1.83 µs → 0.63–0.91 µs |
| D4 | A changed frame scans the whole grid twice | Rows before the first change are compared once | `2160361` | 1000×1000 status-only frame: 10.7 ms → 5.3 ms |
| D5 | `goto` clones and recomposes every step | Composes by reference | `4c5c894` | 2001 nodes × 500 cursors: 34.5 ms → 17.4 ms (a scratch timing test, not committed) |
| D6 | The char-boundary step back is copied 4–5 times, the UTF-8 length table twice | One of each | `564493d` | Existing tests |
| D7 | FNV-1a written twice | `content_hash` uses `file::Fnv` | `81faf57` | Existing tests |
| D8 | The dominant line-ending count is written twice | One rule (`EndingCount`) | `a12d8fd` | `file::tests::load_and_detect_agree_on_the_line_ending` |
| D9 | Edit-group decoding written three times | One iterator. `apply.rs`'s reverse walk is kept because it needs the strings, back to front. | `70ba5e6` | ChangeSet property tests |
| D10 | Undo and redo repeat `goto` | They are `goto` | `4c5c894` | History tests |
| D11 | Re-implementations of the chunk walk | One allocation-free byte-range walker. The reviewer's `TextSlice` suggestion was not taken: it allocates and needs char boundaries. | `2e9f597` | `text::tests::byte_chunks_are_the_bytes_of_any_range` |
| D12 | Two wrappers of crop's `chunk_at_byte` | One call | `149250e` | Existing tests |
| D13 | `is_identity` is O(ops) | O(1) under the canonical-form invariant | `361dccb` | ChangeSet property tests and a `debug_assert` |
| D14 | Post-validation errors reported as a length mismatch | An internal error that says what failed | `4b7c4c8` | `changeset::tests::an_internal_error_says_what_failed` |
| D15 | A current syntax result is mapped through the log anyway | Installed unmapped. Not timed: it removes two log walks and four copies per current result. | `52230fd` | Syntax tests |
| D16 | Replay's doc comment written twice | Removed | `1d5ea4c` | — |

### The Stage 10 (LSP) findings

| # | Finding | Resolution | Commit | Test |
|---|---|---|---|---|
| S1 | Diagnostics and definitions matched by exact URI spelling, dropped for `c++` paths | Matched by decoded path | `02c41e3` | `fake::diagnostics_under_a_differently_encoded_uri_reach_the_document` (before: timed out) |
| S2a | An edit between a CRLF's CR and LF desynchronises a spec server | Widened over the whole CRLF | `998235e` | `sync::tests::edits_inside_a_crlf_keep_a_spec_server_in_step` (before `ab` vs `a\rb`) |
| S2b | A lone CR mid-line shifts every later LSP line | **Deferred.** It needs a row model with CR line breaks for LSP, which reopens DECISIONS 003 (owner). | — | — |
| S3 | A reload that changes a server's command, args or roots keeps the old process | The whole config is compared, and the manager key carries its fingerprint | `0cf65a4` | `lsp_tests::a_changed_server_config_reattaches`, `fake::a_reload_with_new_server_args_runs_the_new_command` |
| S4 | Save-as of a server's only document restarts the server | An attach moves the document. DECISIONS 067. | `3ba0830` | `fake::a_save_as_keeps_the_running_server` (before: session 2, want 1) |
| S5 | Dropping `Lsp`, or `deliver` returning false, never stops the manager | Both stop it | `6010759` | `fake::dropping_lsp_or_refusing_events_stops_the_manager` (before: still running) |
| S6 | A full writer queue rebuilds and serialises the whole text every 20 ms retry | Room is checked before a whole text is built. DECISIONS 067. | `cc12df3` | `fake::a_full_writer_queue_does_not_rebuild_the_text_on_every_retry` (before: 40 texts built; now ≤ 5) |
| S7 | A server that gave up is reported as "starting" forever | `LspEvent::Failed` for each document; requests say "not running (why)". DECISIONS 067. | `8e66e95` | `fake::a_server_that_gives_up_says_so_for_each_document`, `lsp_calls_tests::a_server_that_gave_up_is_not_reported_as_starting` |
| S8 | The completion layer drops an unfinished chord's prefix action | Runs it first, as every mode does. This also settles PLAN 11a's `tab x` case. | `3ed2ecb`, `08933e4` | `lsp_calls_tests::a_completion_chord_not_continued_runs_its_prefix_first` (before: `tab x` gave `vex`) |
| S9 | `from_position` duplicates `offset_of_position` | Delegates to it | `4bd5150` | Encoding and sync tests |
| S10 | Completion items filtered twice, the second time on the main thread | Matched once, in flash-lsp | `94ad091` | `lsp::tests::matching_ranks_prefix_then_any_case_then_letters_in_order`; `fake::replies_convert_positions` end to end |

The S7 and S10 tests use APIs added by those fixes (`Editor::lsp_failed`,
`LspEvent::Failed`; `matching` tested on its own), so "failed before"
for them means they did not compile. The behaviour they check (S7: the
message said "starting") was seen on the old code by reading
`editor/lsp.rs`, not by running it.

### The owner's review of this branch (2026-11-21)

The owner reviewed `stage-10...stage-10b` and held approval for P1. Each
finding is fixed with a test that failed first.

| # | Priority | Finding | Resolution | Commit | Test |
|---|---|---|---|---|---|
| R1 | P1 | An in-place save opened a write handle, then reopened the path for the backup. A replacement in between meant success was reported without saving the named file, and a failed write's backup held the replacement. | Backup and write go through one read-write handle. It must be the file the conflict check passed, and the path must still name it at the end, or the save is a `Conflict`. DECISIONS 065 (amended). | `c065e7f` | `file::tests::an_in_place_save_of_a_file_replaced_meanwhile_is_a_conflict` (before: `Ok`), `file::tests::an_in_place_failure_after_a_replacement_keeps_the_original_in_its_backup` (before: the backup held `replacement`) |
| R2 | P2 | The syntax-window key ignored the layout's tab width, so a tab-width change with the scroll unchanged queued no job | The key hashes the view's whole `LayoutConfig` (tab width and wrap width, so the text width once line numbers land) | `72660b8` | `syntax_tests::a_tab_width_change_asks_for_the_bytes_now_shown` (before: no window) |
| R3 | P2 | A save-as (or a detach) with a full writer dropped `didClose`, so the server kept the old URI | Owed closes are kept per server, retried, and sent before anything else for its documents. DECISIONS 068. | `8986267` | `fake::a_close_that_does_not_fit_the_writer_is_sent_later` (before: both URIs open) |
| R4 | P2 | A language change between two languages on the same server did not reattach | The attachment's identity is path plus language; the process's is configuration plus root. DECISIONS 068. | `2cd8623` | `lsp_tests::a_language_change_on_the_same_server_reattaches_with_the_new_language` (before: no request) |
| R5 | P3 | Two sibling branches that each cancel out were reported as modified | Each node is walked up past identity changes and the ends compared | `79e206e` | `history_tests::sibling_branches_that_cancel_out_are_not_a_modification` |

The trailing blank line `git diff --check` found in `docs/DECISIONS.md`
is removed.

The owner's second review (at `11ea92d`) confirmed R2, R3 and R5. It
found R1 only partly fixed and R4's reattach fixed but its old replies
still accepted, and it raised one more ordering gap. All three are
fixed:

| # | Priority | Finding | Resolution | Commit | Test |
|---|---|---|---|---|---|
| R6 | P1 | After R1, an in-place save still overwrote an external edit to the same inode made after the check. A path replaced during the backup got a conflict, but only after the old hard-linked file was rewritten and its backup dropped. A path replaced during the final directory flush returned success. | Before truncating, the open file must match the conflict check's size, mtime and content (hashed while the backup is copied) and the path must still name it. Otherwise it is a conflict with nothing changed. After the write and the flush, a path that no longer names the file is an `InPlace` error that keeps the backup. The disk state comes from the handle. Narrower races, not an atomic in-place write. DECISIONS 065 (amended). | `1df194c` | `file::tests::{an_in_place_save_does_not_overwrite_an_edit_made_after_the_check, a_replacement_during_the_backup_changes_nothing, a_replacement_after_the_write_keeps_the_backup}` (all three failed before). R1's write-failure test no longer replaces the path, since that is now a conflict before any write. |
| R7 | P2 | After a same-session reattach (a language change), the old attachment's hover reply was accepted and shown | The editor numbers each attachment and sends the number in `LspAttach`. The manager stamps diagnostics with it, a pending call keeps it, and a reattach drops the outstanding call and the document's popup. DECISIONS 068 (amended). | `3136d58` | `lsp_calls_tests::a_reattach_on_the_same_session_drops_the_old_attachments_reply_and_diagnostics` (with the checks removed: `Used`) |
| R8 | P3 | A call on another, already-synced document could be queued ahead of an owed `didClose` | Calls send owed closes first, or fail as "catching up". The guarantee is no document traffic before owed closes. | `daf1d2c` | `fake::nothing_overtakes_an_owed_close` (failed 3 of 3 runs before). It depends on timing to detect the bug; the ordering holds by construction. |

The owner's third review (at `daf1d2c`) confirmed R6 and R8, and R7 for
replies and for batches already stamped. It found two more:

| # | Priority | Finding | Resolution | Commit | Test |
|---|---|---|---|---|---|
| R9 | P1 | The atomic path (not R6's in-place one) overwrote a file another program put at the destination just before the rename, and reported success when the path was replaced during the directory flush | Unless forced, the destination is rechecked just before the rename: the same file, size and mtime, or still absent for a new file. Otherwise the temp is removed and the save is a `Conflict`. The temp's handle is kept through the rename, and the path must still name it after the flush, or `Conflict`. The disk state comes from the handle. The check and the rename are still two steps. DECISIONS 065 (amended). | `e332da9` | `file::tests::{an_atomic_save_does_not_replace_a_file_replaced_before_the_rename, an_atomic_save_of_a_new_file_does_not_replace_one_created_meanwhile, an_atomic_save_replaced_after_the_rename_is_not_a_success}` (all three returned `Ok` before) |
| R10 | P2 | A publish made before a same-URI reopen (a language change), converted after it, matched the unchanged revision and was stamped with the new attachment | Each attachment sends its own wire versions (revision plus an offset). Its first version is above every version sent before, and a publish maps back to a revision only if its version is this attachment's. DECISIONS 068 (amended). | `7d6c531` | `fake::a_late_publish_from_before_a_same_uri_reopen_is_dropped`, with the fake's `--stale-on-reopen` (before: the batch arrived with attachment 2) |

The owner's fourth review (at `67a0db8`) confirmed R9 and R10 and found
two edge cases, tracked apart from 11a:

| # | Priority | Finding | Resolution | Commit | Test |
|---|---|---|---|---|---|
| R11 | P2 | A save through a symlink retargeted before the rename, or during the directory flush, reported success; Flash had written the old target | The user's path must still resolve to the same destination before publishing (the rename, or the truncate in place) and before success is reported, in both saves. DECISIONS 065 (amended). | `556c9e9` | `file::tests::a_symlink_retargeted_during_a_save_is_not_a_success`: atomic at the rename and the flush, in place before the truncate and at the flush (before: `Ok`) |
| R12 | P3 | The reader kept the last publish per URI, so a stale publish right after a fresh one replaced it (and R10 then dropped it) | Waiting publishes are kept per URI by highest version, arrival order only breaking ties. A converted batch for an older revision of the same attachment does not replace a newer one. That second case showed up when the two fell in separate drains. DECISIONS 068 (amended). | `33c4288` | `publish_tests::the_highest_version_waiting_is_kept` (one drain, deterministic; with last-wins it keeps `stale`); `fake::a_stale_publish_after_a_fresh_one_does_not_swallow_it` with the fake's `--then-stale` (5 of 5 failed without the first fix, 1 of 3 without the second, 10 of 10 pass) |

Not added: a deterministic queue test for R8, which the owner suggested
as a supplement. The manager has no test constructor, and a test at the
`Server` level would check the queue's order but not the gate at the
three send paths. R8's integration test stays the detector.

### Also on this branch

- `cd0238a` (owner request during the stage): the popup is drawn in a
  rounded border and its selected item is reversed (DECISIONS 064).

## Design notes

**S6, the writer's room.** `std::sync::mpsc::SyncSender` cannot report
its free capacity, so each server process keeps an `AtomicUsize` of the
bodies queued for its writer. `Proc::try_send` increments it before
`try_send` and decrements it again if the send fails. The writer thread
decrements it when it receives a body. Every send goes through
`Proc::try_send`, so the count never falls below the queue's real length
and never wraps. The manager is the only sender and the writer only
removes, so once `has_room` is true it stays true until the manager's
next send. `catch_up` checks it before building a `didOpen` or a full
`didChange`. Cost: two atomic operations per message.

**S7, giving up.** "Given up" is a server state the editor never saw.
The manager now records why (`Server::gave_up`) and sends
`LspEvent::Failed { doc, why }` to every document attached to that server,
including one attached later. The editor keeps `why` in the document's
LSP state until a session attaches it again. A reload that changes the
server's configuration gets a new manager key (S3), so the server starts
fresh.

**S8, the completion chord.** The completion layer now handles
`Resolved::first` the way the view path does. If the prefix's action
closed the list, the pending sequence is cancelled and the key is
resolved again in the view's input mode, which is read again after the
layer.

## Gate

Commands run on 2026-11-21, after R1–R12:

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `git diff --check`: clean.
- `cargo test --offline --workspace --no-fail-fast`: 686 passed, 0
  failed, 4 ignored (the real-server and interactive-latency
  measurements, as in Stage 10).
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --lib`:
  521 of 521 (65 s).
- `cargo test --offline --release -p flash-lsp`: 41 passed, 2 ignored,
  three runs in a row.
- One flaky test found and fixed. S6's test counted every whole text
  built and allowed five. That failed in 2 of 6 release runs (6 built),
  because legitimate builds depend on timing. It now counts whole texts
  built and then not queued, and requires zero: 8 of 8 release runs pass,
  and with the fix removed it counts 54 (`10b S6: the test counts…`).
- Benchmarks: not re-run. Group D's numbers above are from the commits'
  own before-and-after runs (2026-11-19). S6–S10 change no hot path
  except S10, which removes main-thread work.
- Implementer review: this session read the S6–S10 and R1–R12 diffs in
  full. The owner reviewed `stage-10...stage-10b` four times (R1–R12
  above). The earlier commits were reviewed one by one when they were
  made, on 2026-11-19. Nothing here re-reviews them.

## Known limitations and deferred items

- S2b: a lone CR mid-line in LSP positions (DECISIONS 003 to be reopened
  by the owner).
- #9: a FIFO swapped in between the check and the open still blocks
  `load` (needs `O_NONBLOCK`, so a libc/rustix dependency in the core).
- C3: Ctrl+C during the exit wait for a save is ignored.
- #12: Super, Hyper and Meta chords are dropped, not bindable.
- The pty test `a_signal_is_served_while_keys_keep_arriving` is flaky in
  thread input mode (`FLASH_INPUT=thread`). This predates the stage: 3
  of 6 runs failed on the baseline `fd27f2c`.
- **The independent adversarial review (gate step 3) has not run.** The
  owner's global instructions require an explicit request before
  delegating to a reviewer agent, so it is left for the owner to start.
- The scratch build output `target/tmp/probe` from the review is still
  there (untracked). The owner may delete it.

## Next stage

Stage 11a (keymap correctness and line numbers). By PLAN §5 its design is
written and approved before it is built.
