# Stage 11c-2: the pickers — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** approved by the owner on 2026-11-27, with three
clarifications now written in:
- a walk yields to matching and previews, and new items never cancel a
  match for the current query (decision 4, Tasks 2 and 4);
- streamed items carry the generation of the walk or search that made
  them, and pending batches are bounded (decision 4, Tasks 4 and 6);
- the pty gate checks that the picker drew the distinctive query's
  match, and reports unanswered writes apart from latency (Task 7).

Decisions 1-7 are approved and go into DECISIONS 103 with Task 1. The
275 ms smart-case search is global search's only: `/` is unchanged.
Execution: native (superpowers:executing-plans), one fresh branch-wide
review after Task 7.

**Goal:** Helix's pickers: one picker component (a query line, a ranked
list, a preview) and the pickers on it: files (`space f`, `space F`),
buffers (`space b`), the jumplist (`space j`), document and workspace
symbols (`space s`, `space S`), diagnostics (`space d`, `space D`),
global search (`space /`), the command palette (`space ?`), references
(`g r`) and the last picker (`space '`). A 100,000-file tree is listed
and matched without blocking input.

**Architecture:**
- `flash-core` owns the picker's state and every decision: the query,
  the items, the cursor, which result set is current, what an accept
  does. It does no I/O and starts no threads. Items live in an
  append-only list of `Arc` chunks, so a match job is a cheap snapshot.
- Ranking is `frizbee` 0.13.0 in a new crate, `crates/flash-pick`, a pure
  function over string slices with a cancel flag. It knows no Flash
  types, so `flash-core` uses it as a dev-dependency in tests and the
  binary calls it from a worker.
- The binary owns the threads: one picker worker (match, walk, global
  search, preview; latest-wins slots and one wake message, as the
  runner), fed by `Request`s and answered through `Editor` methods.
  The keys are a `[keys.picker]` layer resolved before the view's mode,
  as `[keys.completion]` is; unbound printable keys are typed into the
  query, as in `[keys.prompt]`.

**Tech Stack:** Rust; build minimum **1.89** from Task 1 (DECISIONS 091).
New dependencies: `frizbee` 0.13.0 (in `flash-pick`), `ignore` 0.4.34
(in the binary; its `globset`, `walkdir`, `crossbeam-deque`, `memchr`,
`regex-automata`, `log`, `same-file` are in the offline cache). The
LSP pickers use three new `flash-lsp` methods; no other crate.

**Spec:**
- `docs/PLAN.md` Stage 11, "11c — Shell commands and pickers": the
  picker component and list, "Bounds at every step", "Latency is
  measured from outside the app", "Accept when (11c, pickers)";
- DECISIONS 091 (1.89, `frizbee`, `ignore`, two gates) and 103 (this
  plan's decisions, once approved);
- the manifest `docs/reference/helix-25.07.1/parity.tsv`, rows noted
  `11c (pickers)` (normal and select);
- Helix 25.07.1 `helix-term/src/ui/picker.rs`, `ui/mod.rs`
  (`file_picker`) and `lib.rs` (`filter_picker_entry`), vendored with
  this plan as `ui-picker.rs.txt`, `ui-mod.rs.txt`, `term-lib.rs.txt`
  (sha256 in the reference `README.md`).

## Global Constraints

- Branch `stage-11c`, one local commit per task (D2). Never push.
- No key handling in Rust. Bindings change only in
  `crates/flash-core/src/editor/default-config.toml`.
- Every newly bound key gets its manifest row updated (gate `11c-2`,
  class and target, via `classify.py`) in the same task, and a
  behaviour test ending in `covers(&ed, &[...])`.
- DECISIONS continue at 103: 103 holds this plan's decisions; each task
  that binds keys or picks a value not fixed here adds its own entry.
- `flash-core` reads no files, spawns nothing and starts no threads;
  `#![forbid(unsafe_code)]` stays in `flash-core` and `apps/flash`.
  `frizbee`'s SIMD `unsafe` stays inside `frizbee`; `flash-pick` has
  `#![forbid(unsafe_code)]` too.
- `rust-version = "1.89"` in `Cargo.toml` from Task 1. Clippy's
  `incompatible_msrv` enforces it.
- Every edit to a normal document is one transaction through
  `Document::commit`. Pickers never edit text.
- A position from a language server is converted against the snapshot
  it was computed on, with that snapshot's lone-CR count (DECISIONS
  101).
- Every task ends with these passing:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets --all-features --offline -- -D warnings`
  - `cargo test --workspace --offline`
- Do not edit the owner's untracked files (`bench/pty_latency.py`,
  `bench/results/*-pty*.jsonl`, `docs/neovim-config-audit.md`).

## Proposed decisions (DECISIONS 103, for the owner)

1. **Keys.** Bound in normal and select mode, as Helix 25.07.1:
   `space f` files from the workspace root, `space F` files from Flash's
   working directory, `space b` buffers, `space j` jumplist, `space s`
   document symbols, `space S` workspace symbols, `space d` document
   diagnostics, `space D` workspace diagnostics, `space /` global
   search, `space ?` command palette, `space '` last picker, `g r`
   references. In the picker (`[keys.picker]`, from `ui-picker.rs.txt`
   1053-1124): `up` `C-p` `S-tab` previous, `down` `C-n` `tab` next
   (both wrap), `pageup` `C-u` / `pagedown` `C-d` a page, `home` / `end`
   first / last, `ret` open and close, `A-ret` open and stay, `C-s` open
   in a horizontal split, `C-v` in a vertical split, `C-t` toggle the
   preview, `esc` `C-c` close. `backspace`, `del`, `left`, `right` edit
   the query as in the prompt; other printable keys are typed into it.
   Named commands: `picker-files`, `picker-files-here`, `picker-buffers`,
   `picker-jumps`, `picker-symbols`, `picker-workspace-symbols`,
   `picker-diagnostics`, `picker-workspace-diagnostics`,
   `picker-global-search`, `picker-commands`, `picker-last`,
   `goto-references`, and `picker-next`, `picker-previous`,
   `picker-page-down`, `picker-page-up`, `picker-first`, `picker-last-row`,
   `picker-accept`, `picker-accept-stay`, `picker-accept-split`,
   `picker-accept-vsplit`, `picker-toggle-preview`, `picker-close`.
2. **Layout.** The picker overlays the whole editor area (all tiles),
   inset by one cell, with a border. The query line is at the top, with
   `matched/total` on its right; the list fills the left half, the
   preview the right half. Below 72 columns (Helix's
   `MIN_AREA_WIDTH_FOR_PREVIEW`) or with the preview toggled off, the
   list takes the whole width. Matched characters are drawn with
   `ui.picker.match` (new theme key, default `bold`), the current row
   with `ui.selection`.
3. **Matching.** `frizbee` with its defaults, which are Helix's
   behaviour: no typos (`max_typos: Some(0)`), smart case, ties in item
   order. The query is parsed with `Matcher::from_query`: space-separated
   atoms, `'` substring, `^` prefix, `$` suffix, `!` negation. Helix's
   `%column` filters are deferred (class P on the rows that have
   columns). An empty query lists the items in their own order.
4. **Bounds.**
   - A result set holds at most 2,000 rows (`PICKER_ROWS`), with
     highlights; the count shows every match (`2000+ of 123456` when
     cut). A match job checks its cancel flag every 8,192 items
     (`MATCH_CHUNK`).
   - Only a query change cancels a running match. New items do not: the
     running match finishes, its result over the items it saw is shown,
     and then the picker asks again over all of them. A result for the
     current query replaces the shown one only if it covers at least as
     many items.
   - The one worker interleaves: a walk or search hands over a batch of
     at most 1,024 items at a time, and a waiting match or preview runs
     before its next batch.
   - Pending items are bounded: the worker holds at most 65,536 untaken
     items (`PICKER_PENDING_ITEMS`); a walk or search waits while it is
     full. A batch carries the generation of the walk or search that
     made it, and the editor drops a batch whose generation is not the
     picker's current one.
   - Items: at most 1,000,000 per picker (`PICKER_ITEMS_MAX`); a walk
     that reaches it stops and the count says `listing stopped`.
   - Per frame the main loop takes at most one result set, 8,192 new
     items (`PICKER_TAKE_ITEMS`) and one preview.
   - Wake messages: at most one queued for the picker worker.
   - Previews: files up to 10 MiB (Helix's
     `MAX_FILE_SIZE_FOR_PREVIEW`); binary if the first 1 KiB has a NUL
     or the file is not UTF-8; at most 16 previews cached per picker.
5. **Sources.**
   - **Files:** the `ignore` walker with Helix's defaults
     (`FilePickerConfig::default`, `view-editor.rs.txt:208`): hidden
     files skipped, links followed and deduplicated inside the root,
     `.gitignore`, `.ignore`, global and exclude files honoured, sorted
     by name, compressed archives and `.git .pijul .jj .hg .svn`
     skipped (`term-lib.rs.txt` `filter_picker_entry`). The workspace
     root is the nearest ancestor of Flash's working directory holding
     one of those VCS directories, else the working directory. Paths
     are shown relative to the root; the label is lossy UTF-8, the open
     uses the real path.
   - **Buffers:** every document with a view or a path, most recently
     focused first, marked `+` when modified.
   - **Jumplist:** the focused view's jumps, newest first, as
     `path:line  text of the line`.
   - **Diagnostics:** `space d` the focused document's, `space D` every
     open document's, by severity then position. Diagnostics for files
     that are not open are not kept by Flash (Stage 10), so `space D`
     lists open documents only: class P.
   - **Symbols:** `textDocument/documentSymbol` (flattened, with the
     container's name) and `workspace/symbol`, re-asked 275 ms after the
     query last changed. **References:** `textDocument/references`,
     declaration included, as Helix.
   - **Global search:** the query is a regex with smart case (as Helix's
     `search.smart_case` default: a pattern without an uppercase letter
     matches any case; global search only, `/` is unchanged), re-run 275 ms after it last changed (Helix's
     debounce), over the files the file walker would list. Open
     documents are searched in memory, so unsaved edits are found.
     Binary files (a NUL) are skipped. At most 100,000 results.
   - **Command palette:** every named command with its keys in the
     current mode and its doc string.
   - **Last picker:** reopens the last closed picker with its query and
     items (not re-run).
6. **Accept.** Files and buffers open in the focused pane (or a split);
   a jump, diagnostic, symbol, reference or search result opens its
   place and selects its range (a search result: the whole line, as
   Helix), recorded in the jumplist. A command runs as if typed with no
   count. An item whose target is gone (a closed buffer, a deleted
   file) says so on the status line and the picker stays open.
7. **Macros.** Pickers do not open during a macro replay (`pickers do
   not run in macros`), as shell commands (DECISIONS 092).

## Facts pinned from Helix 25.07.1

| Topic | Helix | Where |
|---|---|---|
| Picker keys | as decision 1; list movement wraps (`% len`) | `ui-picker.rs.txt` 444-457, 1053-1124 |
| Preview | only when the area is at least 72 wide; files over 10 MiB, binary and missing files show `<File too large to preview>`, `<Binary file>`, `<File not found>` | `ui-picker.rs.txt` 59-61, 120-126, 612-630 |
| File walk | `ignore::WalkBuilder` with the config's flags, `sort_by_file_name`, compressed types excluded, files only; the first 30 ms on the caller, the rest on a thread | `ui-mod.rs.txt` `file_picker` |
| Skipped dirs | `.git .pijul .jj .hg .svn`; links into the root deduplicated | `term-lib.rs.txt` 48-70 |
| Global search | regex, `case_smart`, binary quit at NUL, open documents searched from memory, dynamic query debounce 275 ms, history register `/`, selects the matched line | `commands.rs.txt` 2441-2620 |

## Review Focus

1. **The query changes while items still stream in.** A result from an
   older query is dropped, the cursor is clamped to the new set, and a
   match never runs on a half-built chunk; new items never cancel the
   current query's match. Tests in Task 2
   (`a_stale_result_is_dropped_and_the_cursor_clamped`,
   `new_items_do_not_cancel_a_running_match`) and Task 4
   (`a_paused_walk_shows_matches_for_the_items_so_far`).
2. **An item whose target went away.** A buffer closed, a file deleted,
   a jump into a closed document, a diagnostic or symbol in a document
   edited since: nothing panics; the place is converted or clamped, or
   the status line says why nothing opened. Tests in Task 2
   (`accepting_a_closed_buffer_says_so`) and Task 5
   (`a_symbol_in_an_edited_document_is_converted_from_its_snapshot`).
3. **Paths and contents that are not UTF-8.** A file name that is not
   UTF-8 is listed (lossy label) and opens by its real path; a file
   that is not UTF-8 previews as `<Binary file>`. Test in Task 4
   (`a_file_name_that_is_not_utf8_opens_by_its_path`).
4. **Tiny or narrow terminals.** A 20×4 terminal draws the picker
   without panicking (no preview, at least the query line); a resize
   while it is open relays out. Test in Task 3
   (`the_picker_draws_in_a_tiny_terminal`).
5. **Closing a picker stops its work.** `esc` during a 100,000-file
   walk or a global search stops the walk and the search; no result of
   it is applied later and no thread is left running. Tests in Task 4
   (`closing_the_picker_stops_the_walk`) and Task 6
   (`closing_stops_the_global_search`).

---

### Task 1: `flash-pick`: ranking with `frizbee`, and the 1.89 minimum

**Files:**
- Create: `crates/flash-pick/Cargo.toml`, `crates/flash-pick/src/lib.rs`,
  `crates/flash-pick/src/tests.rs`
- Modify: `Cargo.toml` (workspace member, `rust-version = "1.89"`,
  `frizbee = "=0.13.0"` in `[workspace.dependencies]`), `Cargo.lock`,
  `docs/DECISIONS.md` (103, the approved decisions)

**Interfaces:**
- Produces:
  - `pub fn rank<S: AsRef<str>>(query: &str, chunks: &[&[S]], limit: usize, cancel: &AtomicBool) -> Option<Ranked>`;
    `None` when cancelled.
  - `pub struct Ranked { pub rows: Vec<Row>, pub matched: usize }`
  - `pub struct Row { pub item: u32, pub score: u16, pub highlights: Vec<u32> }`
    (`item` counts across chunks; `highlights` are byte offsets in the
    label, ascending).
  - `pub const MATCH_CHUNK: usize = 8192;`

- [ ] **Step 1: Write the failing tests** in `crates/flash-pick/src/tests.rs`:
  - `ranking_puts_better_matches_first`: `rank("fb", &[&["foo_bar", "fob", "xfxbx", "nothing"]], 10, ..)`
    has `matched == 3`, row 0 is `foo_bar` or `fob` by frizbee's score,
    `nothing` absent;
  - `an_empty_query_keeps_the_item_order`: rows `0, 1, 2, ...`, no highlights;
  - `ties_keep_the_item_order`: two equal labels rank by item index;
  - `items_are_counted_across_chunks`: chunks `[["a"], ["b", "ab"]]`, query `b`, rows name items `1` and `2`;
  - `the_limit_cuts_rows_not_the_count`: 5,000 matching items, `limit = 2000`, `rows.len() == 2000`, `matched == 5000`;
  - `a_cancelled_job_returns_none`: cancel set before the call;
  - `highlights_are_byte_offsets_in_the_label`: `rank("ab", &[&["xaéb"]], ..)` gives `[1, 4]`;
  - `query_atoms_work`: `!foo` excludes `foo.rs`; `^src` keeps `src/a` not `a/src`.
- [ ] **Step 2:** `cargo test -p flash-pick --offline`: FAIL (crate missing).
- [ ] **Step 3: Implement `rank`.** `Matcher::from_query(query, &Config::default())`;
  per chunk, `match_list` in slices of `MATCH_CHUNK`, checking `cancel`
  between slices; keep the best `limit` by `(score desc, item asc)`
  (`frizbee::Match` orders this way); then `match_one_indices` for the
  kept rows only, reversing frizbee's reverse-order indices and
  converting char indices to byte offsets.
- [ ] **Step 4:** the tests pass.
- [ ] **Step 5: Commit** `pickers: ranking with frizbee; the build minimum is 1.89`.

### Task 2: The picker in `flash-core`, and the core-only pickers

**Files:**
- Create: `crates/flash-core/src/picker/mod.rs` (state, items, jobs),
  `crates/flash-core/src/picker/sources.rs` (buffers, jumps, commands,
  diagnostics, last), `crates/flash-core/src/picker/tests.rs`
- Modify: `crates/flash-core/src/editor/mod.rs` (the layer before the
  view's mode, `Effects::picker`), `editor/commands.rs`
  (`Request::PickerMatch`), `editor/default-config.toml`
  (`[keys.picker]`, `space b j d D ? '`), `crates/flash-core/Cargo.toml`
  (dev-dependency `flash-pick`), the manifest rows, `docs/DECISIONS.md`

**Interfaces:**
- Consumes: `flash_pick::rank` (tests only).
- Produces:
  - `pub struct PickerId(u64)`; `pub enum PickerKind { Files { here: bool }, Buffers, Jumps, Symbols, WorkspaceSymbols, Diagnostics, WorkspaceDiagnostics, GlobalSearch, Commands, References }`
  - `pub struct PickerItem { pub label: String, pub target: PickTarget }` with `impl AsRef<str>` (the label);
    `pub enum PickTarget { Path(PathBuf), Place { path: PathBuf, open: Option<(DocumentId, Revision)>, range: Range<usize>, line_col: Option<LineCol> }, Document(DocumentId), Jump { view: ViewId, index: usize }, Command(String) }`
  - `pub struct Items` (append-only `Vec<Arc<[PickerItem]>>`, `len()`, `chunks()`)
  - `pub struct MatchJob { pub picker: PickerId, pub query_generation: u64, pub query: String, pub items: Vec<Arc<[PickerItem]>>, pub limit: usize, pub cancel: Arc<AtomicBool> }` (`items` is the snapshot it covers)
  - `pub struct MatchDone { pub picker: PickerId, pub query_generation: u64, pub covered: usize, pub rows: Vec<PickerRow>, pub matched: usize }`, `pub struct PickerRow { pub item: u32, pub highlights: Vec<u32> }`
  - `Request::PickerMatch(MatchJob)`; `Editor::picker_matched(&mut self, done: MatchDone) -> Effects`;
    `Editor::picker(&self) -> Option<&Picker>` (for the renderer: `query()`, `rows()`, `cursor()`, `item(row)`, `matched()`, `total()`, `preview_shown()`)
  - `pub const PICKER_ROWS: usize = 2000; pub const PICKER_ITEMS_MAX: usize = 1_000_000;`

- [ ] **Step 1: Write the failing tests** (a helper runs each `PickerMatch` request through `flash_pick::rank`, as the worker will):
  - `space_b_lists_buffers_most_recent_first` (+ `covers(&ed, &["normal space b", "select space b"])`);
  - `typing_filters_and_backspace_widens`;
  - `next_previous_and_paging_wrap_and_clamp` (`tab`, `S-tab`, `C-n`, `C-p`, `pagedown`, `home`, `end`; covers the `[keys.picker]` rows);
  - `ret_opens_and_closes_a_ret_stays_c_s_and_c_v_split`;
  - `a_stale_result_is_dropped_and_the_cursor_clamped` (query `ab`, then `abc` before the `ab` result arrives: the `ab` result is ignored; a smaller set clamps the cursor);
  - `a_new_query_cancels_the_running_match` (the previous job's `cancel` is set);
  - `new_items_do_not_cancel_a_running_match` (items appended while a job runs: its `cancel` stays clear, no second job is queued until its result arrives, then one over all items is);
  - `a_result_over_fewer_items_is_shown_until_a_fuller_one` (a result covering 10 items shows; a later one covering 5 for the same query is ignored);
  - `accepting_a_closed_buffer_says_so`;
  - `space_j_lists_jumps_and_opens_one`; `space_d_and_space_d_upper_list_diagnostics`;
  - `space_question_lists_commands_with_keys_and_runs_one`;
  - `space_quote_reopens_the_last_picker_with_its_query`;
  - `pickers_do_not_open_in_a_macro`;
  - `esc_and_c_c_close_and_other_keys_go_to_the_query`.
- [ ] **Step 2:** run them: FAIL.
- [ ] **Step 3: Implement.** The picker state holds a `query_generation`, bumped on every query change, and whether a job is running. In `take_requests` (as syntax jobs): a query change cancels the running job and queues one; new items queue one only when none is running (else when the running one's result arrives). `picker_matched` keeps a result only if its `query_generation` is current and it covers at least as many items as the shown one. The layer is `ModeId::PICKER`, fed before the view's mode while a picker is open, as `ModeId::COMPLETION` (`editor/mod.rs:1204`); opening a picker closes the completion popup.
- [ ] **Step 4:** tests pass; `parity_tests` pass with the updated rows.
- [ ] **Step 5: Commit** `pickers: the picker component; buffers, jumps, diagnostics, commands, last`.

### Task 3: Drawing the picker, and the picker worker

**Files:**
- Create: `crates/flash-term/src/render/picker.rs`, `apps/flash/src/picker.rs`
- Modify: `crates/flash-term/src/render.rs` (draw after the tiles,
  before the status line), `crates/flash-term/src/render/tests.rs`,
  `apps/flash/src/main.rs` (`Msg::Picker`, the worker in `Workers`,
  `handle_requests` arm, one take per frame), `apps/flash/Cargo.toml`
  (`flash-pick`), `default-config.toml` (`ui.picker.match`)

**Interfaces:**
- Consumes: Task 2's `Picker` accessors, `MatchJob`, `MatchDone`, `Editor::picker_matched`; Task 1's `rank`.
- Produces: `apps/flash/src/picker.rs`: `pub struct PickerWorker`, `PickerWorker::spawn(wake: impl Fn() -> bool + Send + Sync + 'static) -> io::Result<PickerWorker>`, `submit_match(&self, job: MatchJob)`, `take(&self) -> PickerTaken` (`{ matched: Option<MatchDone> }` here; Task 4 adds `items: Vec<(PickerId, Vec<PickerItem>)>` and `previews: Vec<PreviewDone>`, within decision 4's per-frame amounts, and Task 6 its search job).

- [ ] **Step 1: Write the failing tests:**
  - render: `the_picker_draws_query_count_rows_and_preview` (80×24, the current row in `ui.selection`, matched bytes in `ui.picker.match`), `the_preview_hides_below_72_columns_and_with_c_t`, `the_picker_draws_in_a_tiny_terminal` (20×4 and 1×1, no panic), `a_resize_relays_out_the_picker`;
  - worker: `a_newer_match_replaces_a_queued_one`, `one_wake_while_results_wait` (100 submits, at most one wake queued), `dropping_the_worker_stops_it`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implement.** The worker keeps one slot per job kind (latest wins), one thread, and a wake flag cleared by `take` once everything is taken, as `Runner::received`/`take` (`runner.rs`). The main loop handles `Msg::Picker` like `Msg::Run` and takes in the frame's request step. The preview of a document target is drawn from the document's text, plain (no highlighting), with the target line centered.
- [ ] **Step 4:** tests pass.
- [ ] **Step 5: Commit** `pickers: drawing, and the picker worker`.

### Task 4: The file pickers (`space f`, `space F`) and file previews

**Files:**
- Create: `apps/flash/src/walk.rs`
- Modify: `apps/flash/src/picker.rs` (walk and preview jobs),
  `crates/flash-core/src/picker/mod.rs` (`Request::PickerWalk`,
  `Request::PickerPreview`, `Editor::picker_items`,
  `Editor::picker_preview`), `default-config.toml` (`space f`,
  `space F`), `apps/flash/Cargo.toml` (`ignore = "=0.4.34"`), manifest
  rows, `docs/DECISIONS.md`

**Interfaces:**
- Produces: `pub struct WalkJob { pub picker: PickerId, pub source: u64, pub root: PathBuf, pub cancel: Arc<AtomicBool> }` (`source`: the picker's walk or search generation); `Editor::picker_items(&mut self, picker: PickerId, source: u64, batch: Vec<PickerItem>) -> Effects` drops a batch whose `source` is not current; `pub const PICKER_PENDING_ITEMS: usize = 65_536;`; `pub struct PreviewJob { pub picker: PickerId, pub path: PathBuf }`; `pub enum Preview { Text(Text), TooLarge, Binary, NotFound, Directory }`; `pub struct PreviewDone { pub picker: PickerId, pub path: PathBuf, pub preview: Preview }`; `walk::workspace_root(cwd: &Path) -> PathBuf`; `walk::walk(root: &Path, cancel: &AtomicBool, sink: impl FnMut(PathBuf) -> bool)`.

- [ ] **Step 1: Write the failing tests:**
  - `walk_honours_gitignore_hidden_and_vcs_dirs` (a temp tree with `.gitignore`, `.hidden`, `.git/x`, `a.zip`, a link into the root);
  - `walk_is_sorted_by_name` and `workspace_root_is_the_nearest_vcs_ancestor`;
  - `closing_the_picker_stops_the_walk` (100,000 files; `esc` after the first batch; the walk's cancel is set and no later items are taken);
  - `a_paused_walk_shows_matches_for_the_items_so_far` (the walk's sink blocks after its first batch; type a query that matches a file in it; a matching row shows; release the walk; it finishes and the row stays);
  - `a_walk_yields_to_a_waiting_match` (a match submitted during a walk returns before the walk's next batch);
  - `pending_items_are_bounded` (nothing taken: the walk waits at 65,536 untaken items);
  - `a_file_name_that_is_not_utf8_opens_by_its_path`;
  - previews: `previews_say_too_large_binary_missing_and_directory` (a 10 MiB + 1 file, a NUL file, a non-UTF-8 file, a deleted path);
  - `the_walk_stops_at_the_item_limit` (with the limit lowered through a test-only parameter on `walk`'s caller);
  - `space_f_and_space_f_upper_open_files` (+ `covers`).
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implement** `walk` with `ignore::WalkBuilder` and decision 5's settings (`ui-mod.rs.txt`); items go to the worker's slot in batches of at most 1,024, tagged with the job's `source`, at most `PICKER_TAKE_ITEMS` taken per frame and `PICKER_PENDING_ITEMS` held. Previews read at most 10 MiB plus one byte to tell `TooLarge`.
- [ ] **Step 4:** tests pass.
- [ ] **Step 5: Commit** `pickers: files and file previews`.

### Task 5: The language-server pickers (`space s`, `space S`, `g r`)

**Files:**
- Modify: `crates/flash-core/src/lsp/mod.rs` (`CallKind::{References, DocumentSymbols, WorkspaceSymbols}`, `ReplyBody::{Locations, Symbols}`), `crates/flash-lsp/src/client.rs` (methods, parsing, conversion), `crates/flash-lsp/src/bin/flash-fake-lsp.rs` (answers), `crates/flash-core/src/editor/lsp.rs`, `crates/flash-core/src/picker/sources.rs`, `default-config.toml`, manifest rows, `docs/DECISIONS.md`

**Interfaces:**
- Produces: `CallKind::WorkspaceSymbols { query: String }`; `pub struct Symbol { pub name: String, pub kind: u32, pub container: Option<String>, pub location: Location }`; `ReplyBody::Locations(Vec<Location>)`, `ReplyBody::Symbols(Vec<Symbol>)`.

- [ ] **Step 1: Write the failing tests:**
  - `flash-lsp` unit: `document_symbols_are_flattened_with_containers` (both `DocumentSymbol[]` and `SymbolInformation[]` forms), `references_include_the_declaration`;
  - fake server: `a_symbol_in_an_edited_document_is_converted_from_its_snapshot` (the reply for revision r converted with r's lone-CR count after an edit);
  - core: `space_s_lists_symbols`, `space_s_upper_reasks_after_the_debounce` (275 ms on `Editor::deadline`), `g_r_lists_references_and_opens_one` (+ `covers`);
  - `no_server_says_so` (each LSP picker without a server shows the status line message and opens nothing).
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implement** as `Definition` is (`client.rs` `location`), sending `includeDeclaration: true` for references.
- [ ] **Step 4:** tests pass.
- [ ] **Step 5: Commit** `pickers: symbols, workspace symbols and references`.

### Task 6: Global search (`space /`)

**Files:**
- Create: `apps/flash/src/grep.rs`
- Modify: `crates/flash-core/src/search.rs` (`pub fn matching_lines(&self, text: &Text, limit: usize) -> Vec<(usize, Range<usize>)>`, line number and the line's byte range), `crates/flash-core/src/picker/mod.rs` (`Request::PickerSearch`), `apps/flash/src/picker.rs`, `default-config.toml`, manifest rows, `docs/DECISIONS.md`

**Interfaces:**
- Produces: `pub struct SearchFilesJob { pub picker: PickerId, pub source: u64, pub pattern: String, pub root: PathBuf, pub open: Vec<(PathBuf, Text)>, pub cancel: Arc<AtomicBool> }`; results arrive as `PickerItem`s with `PickTarget::Place` through `Editor::picker_items` with the job's `source` (a new query is a new source: the old search is cancelled and its late batches dropped).

- [ ] **Step 1: Write the failing tests:**
  - `matching_lines_finds_each_line_once` (two matches on one line give one row; CRLF lines exclude the CR);
  - `smart_case_matches_any_case_without_uppercase`;
  - `open_documents_are_searched_in_memory` (an unsaved edit is found, the file on disk is not read for it);
  - `binary_files_are_skipped`;
  - `the_query_reruns_after_275_ms` and `a_stale_search_is_dropped`;
  - `a_late_batch_from_an_older_query_is_dropped` (query A's batch delivered after query B started never enters B's list);
  - `closing_stops_the_global_search`;
  - `space_slash_opens_and_selects_the_line` (+ `covers`).
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implement.** Each walked file is read as a document is loaded (UTF-8, else skipped) into a `Text`, and `matching_lines` runs on it; the cancel flag is checked between files and every 1,024 lines.
- [ ] **Step 4:** tests pass.
- [ ] **Step 5: Commit** `pickers: global search`.

### Task 7: Real-pty tests, latency, the 11c-2 gate

**Files:**
- Modify: `apps/flash/tests/` (a pty test as 11c-1's), `bench/pty_burst.py` (a `picker` mode), `bench/results/stage-11c-2-interactive.jsonl`, `docs/stages/stage-11c-2.md`, `docs/STATUS.md`, `docs/DECISIONS.md`

- [ ] **Step 1: Write the failing tests:** `a_100k_file_tree_is_listed_without_blocking_input` (pty: `space f` on a generated 100,000-file tree with `zq7pick_target.rs` in it, the query typed while it streams; the rendered picker shows the typed query and that file as its first row; the app log's key p99 under 2 ms); `queued_picker_messages_stay_within_bound`.
- [ ] **Step 2:** FAIL until the gate's work is in.
- [ ] **Step 3:** measure, with a picker open and a command streaming output at once (`space x 'yes | head -c 50M'`), both numbers: the app log's key p99 and the write-to-output p99. The pty output also carries the command's output, so a write counts as answered only when the rendered screen (the pty output parsed into a cell grid) shows the picker's change: the tree holds `zq7pick_target.rs`, the query is typed `zq7pick` a key at a time, and each key is answered when the query line shows the typed prefix, the last one when the list's first row shows `zq7pick_target.rs`. Unanswered writes are reported apart from the answered-write latency. Write the stage report.
- [ ] **Step 4:** the full checks pass; the table test holds every gate.
- [ ] **Step 5: Commit** `pickers: pty tests, latency, the 11c-2 gate`.

## Acceptance map (PLAN "Accept when (11c, pickers)")

| Requirement | Where |
|---|---|
| Matching and ranking | Task 1 tests; Task 2 `typing_filters_and_backspace_widens` |
| Cancellation when the query changes | Task 2 `a_new_query_cancels_the_running_match`; Task 1 `a_cancelled_job_returns_none` |
| A stale result dropped after the query changed | Task 2 `a_stale_result_is_dropped_and_the_cursor_clamped`; Task 6 `a_stale_search_is_dropped` |
| A 100,000-file tree listed without blocking input | Task 4 `typing_during_a_walk_matches_the_items_so_far`; Task 7 pty test |
| Queued messages within bound | Task 3 `one_wake_while_results_wait`; Task 7 `queued_picker_messages_stay_within_bound` |
| Real pty: both latency numbers with a picker open and a command streaming | Task 7 Step 3 |
