# Stage 9 — Tree-sitter highlighting Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Source files are highlighted by Tree-sitter, parsed and queried on a worker, with stale results never applied and typing latency unchanged.

**Architecture:** `flash-core` gains plain data only (`crate::syntax`: language registry, edit points recorded at commit, job/result types, a span cache per document mapped on every commit). A new crate `flash-syntax` owns Tree-sitter, the five grammars, and the worker thread. The app wires the worker to the main loop's one channel; the renderer reads cached spans.

**Tech Stack:** Rust 2024, tree-sitter 0.26.8, tree-sitter-language 0.1.7, grammar crates (rust 0.24.2, toml-ng 0.7.0, json 0.24.8, c 0.24.2, python 0.25.0), streaming-iterator 0.1.9.

**Spec:** `docs/superpowers/specs/2026-11-18-stage-9-design.md`

## Global Constraints

- Build MSRV 1.85 (workspace `rust-version`); every new normal dependency pinned with `=` to the versions above.
- `flash-core` keeps `#![forbid(unsafe_code)]` and gains no new dependency.
- No Tree-sitter call (parse or query) on the main thread.
- Edits pending per document above 4,096 → `Edits::Reset`.
- Request windows: visible lines plus one view height above and below, clamped to 32 KiB before and 64 KiB after the first visible byte.
- Theme scope for capture `c` is `syntax.<c>`; style lookup falls back by dropping the last `.segment`.
- Gate (PLAN 3): `cargo fmt --all -- --check`; `cargo clippy --offline --workspace --all-targets --all-features -- -D warnings`; `cargo test --offline --workspace`; property tests at `PROPTEST_CASES=4096`.
- One local commit per task on `stage-9`, ending with the harness's `Co-Authored-By` line.

## Review Focus

1. A 10,000-cursor edit (or its undo) on a highlighted file: more than 4,096 groups → reset, full reparse, highlighting comes back (Task 1 test `many_groups_reset_pending_edits`).
2. `:language none` or a language switch while a parse is in flight: the old language's result is dropped (Task 2 test `results_for_another_language_are_dropped`).
3. Closing a document while its parse runs: result dropped, worker forgets the tree (Task 2 `results_for_closed_documents_are_dropped`; Task 3 `close_cancels_and_forgets`).
4. The 1 MB single-line fixture: windows stay bounded, no 1 MB query (Task 2 `windows_are_clamped_on_long_lines`).
5. A user theme without syntax entries, or overriding `syntax.function` only: methods fall back to it, others plain (Task 2 `scope_styles_fall_back_by_prefix`).

---

### Task 1: Languages, detection, and edit points at commit (`flash-core`)

**Files:**
- Create: `crates/flash-core/src/syntax/mod.rs`, `crates/flash-core/src/syntax/tests.rs`, `crates/flash-core/src/syntax/proptests.rs`
- Modify: `crates/flash-core/src/lib.rs` (pub mod syntax), `crates/flash-core/src/document/mod.rs` (commit records edits), `crates/flash-core/src/editor/mod.rs` (registry, detection in `insert_document`), `crates/flash-core/src/editor/options.rs` (`syntax` option), `crates/flash-core/src/editor/builtin.rs` + `default-config.toml` (`language` command)

**Interfaces:**
- Produces:
  - `pub struct LanguageId(pub(crate) u32)` (Copy, Eq, Hash, Debug)
  - `pub struct LanguageInfo { pub name: String, pub extensions: Vec<String>, pub first_lines: Vec<String> }`
  - `pub struct Point { pub row: usize, pub column: usize }` (column in bytes; rows count `\n` only)
  - `pub struct SyntaxEdit { pub start_byte: usize, pub old_end_byte: usize, pub new_end_byte: usize, pub start: Point, pub old_end: Point, pub new_end: Point }`
  - `pub enum Edits { Incremental { base: Revision, edits: Vec<SyntaxEdit> }, Reset }` with `pub fn then(self, later: Edits, later_base_matches: bool) -> Edits` — concatenates when `later` is `Incremental` and starts where `self` ends (`later_base_matches`), else `Reset`.
  - `pub fn edits_for(old: &Text, changes: &ChangeSet, new: &Text, out: &mut Vec<SyntaxEdit>)`
  - `pub const MAX_PENDING_EDITS: usize = 4096;`
  - `OptionId::SYNTAX = OptionId(9)`, name `"syntax"`, Bool, default true.
  - `Editor::register_language(&mut self, info: LanguageInfo, owner: Owner) -> LanguageId`; `Editor::detect_language(&self, path: Option<&Path>, text: &Text) -> Option<LanguageId>`; `Editor::set_language(&mut self, doc: DocumentId, name: Option<&str>) -> Result<(), String>`; `Editor::language_name(&self, doc: DocumentId) -> Option<&str>`.
  - `Document::language(&self) -> Option<LanguageId>`; `pub(crate) Document::set_syntax(&mut self, language: Option<LanguageId>)`; `pub(crate) Document::take_pending_edits(&mut self) -> Edits`.

- [ ] **Step 1: Failing tests** in `syntax/tests.rs` and `syntax/proptests.rs`:
  - `edit_points_of_one_insertion`: text `"ab\ncd"`, insert `"X\nY"` at 4 → one edit `{start_byte 4, old_end_byte 4, new_end_byte 7, start (1,1), old_end (1,1), new_end (2,1)}`.
  - `edit_points_of_a_deletion_across_lines`: `"ab\ncd\nef"`, delete 1..7 → `{1, 7, 1, (0,1), (2,1), (0,1)}`.
  - `edit_points_of_several_groups_are_sequential`: `"aaa\nbbb"` with inserts `"\n"` at 1 and 5 → second edit's `start_byte` is 6 and `start` is `(2,0)`... computed against the text with the first edit applied (assert equal to the naive model below rather than hand values).
  - `edit_points_match_a_naive_model` (proptest, Unicode + CRLF strategies from `crate::strategies`): apply each group in order to a `String`; for each, points computed by counting `\n` in the `String` before the edit; equal to `edits_for`.
  - `detection_by_extension_then_first_line`: registered `rust` (`["rs"]`) and `python` (`["py"]`, `["#!/usr/bin/env python", "#!/usr/bin/python"]`); `a.rs` → rust; `script` with `#!/usr/bin/env python3\n` → python; `notes.txt` → none; uppercase `A.RS` → rust.
  - `documents_record_edits_only_with_a_language` and `many_groups_reset_pending_edits` (a 5,000-range insert yields `Edits::Reset`; undo of it too).
  - `then_concatenates_or_resets`.
- [ ] **Step 2:** `cargo test --offline -p flash-core syntax` → fails to compile (module missing).
- [ ] **Step 3: Implement.** `edits_for`: for each group from `ChangeSet::groups_into` in order, `start_byte = g.new`, `old_end_byte = g.new + g.deleted`, `new_end_byte = g.new + g.inserted`; `start` and `new_end` from `new` (`line_of_byte`, `byte - line_start`); `old_end` = `start` advanced over `old`'s bytes `g.old..g.old + g.deleted` (rows += `\n` count, column = bytes after the last `\n`, else `start.column + deleted`). In `Document::commit`, when `self.syntax` is `Some`, keep `let old = self.text.clone()` before apply and call `edits_for` after; push into pending, or switch to `Reset` above `MAX_PENDING_EDITS`. Detection in `insert_document` (extension case-insensitive, then the first line's prefix). `language` command: `:language` reports, `:language <name>` sets, `:language none` clears; unknown names are an error message. `syntax=false` clears every document's syntax state (re-detects when set back to true).
- [ ] **Step 4:** `cargo test --offline -p flash-core` → all pass.
- [ ] **Step 5:** Commit `Stage 9.1: languages, detection, edit points recorded at commit`.

### Task 2: Span cache, requests, results, scope styles (`flash-core`)

**Files:**
- Create: `crates/flash-core/src/syntax/cache.rs`, `crates/flash-core/src/editor/syntax.rs`, `crates/flash-core/src/editor/syntax_tests.rs`
- Modify: `crates/flash-core/src/document/mod.rs` (cache mapped in commit), `crates/flash-core/src/editor/commands.rs` (`Request::Syntax`, `Request::SyntaxClose`; `take_requests` queues jobs first), `crates/flash-core/src/editor/mod.rs` (`Effects::syntax`, `close_document` emits close, scope style table), `crates/flash-core/src/editor/markers.rs` (`scope_style` reads the table)

**Interfaces:**
- Consumes: Task 1's `Edits`, `LanguageId`, `Document::take_pending_edits`.
- Produces:
  - `pub struct Span { pub start: usize, pub end: usize, pub capture: u32 }` (worker output)
  - `pub struct SyntaxSpan { pub start: usize, pub end: usize, pub scope: ScopeId }` (cache entry)
  - `pub struct SyntaxJob { pub doc: DocumentId, pub revision: Revision, pub language: Arc<str>, pub edits: Edits, pub text: Text, pub windows: Vec<Range<usize>> }`
  - `pub struct SyntaxDone { pub doc: DocumentId, pub revision: Revision, pub language: Arc<str>, pub windows: Vec<Range<usize>>, pub spans: Vec<Span>, pub captures: Arc<[String]> }`
  - `Request::Syntax(SyntaxJob)`, `Request::SyntaxClose(DocumentId)`
  - `Editor::syntax_done(&mut self, done: SyntaxDone) -> Effects` (`Effects::syntax` true when installed; `needs_redraw` includes it)
  - `Document::syntax_spans(&self, range: Range<usize>) -> &[SyntaxSpan]` (spans overlapping `range`, sorted, non-overlapping)
  - `Editor::scope_style(&self, id: ScopeId) -> Style` becomes a `Vec<Style>` read, rebuilt on theme change and on interning.

- [ ] **Step 1: Failing tests** in `editor/syntax_tests.rs` (helper: an editor with `rust` registered, a `.rs` document of 200 lines, 80×24):
  - `opening_a_highlighted_document_requests_its_visible_windows`: `take_requests` yields one `Request::Syntax` with `edits == Edits::Reset`, `windows == [0..end of line 47]` (top 0, height 23 → lines 0..=46 at most).
  - `unchanged_state_requests_nothing`; `typing_requests_incremental_edits` (`base` = the previous job's revision, one edit).
  - `results_are_installed_and_drawn_spans_follow_edits`: install spans `[0..2 keyword]` at the job's revision; insert `"x"` at 0 → `syntax_spans(0..10)` is `[1..3]`.
  - `older_results_are_dropped`, `results_mapped_forward_through_the_log` (result for R after R+3 commits installed, mapped), `results_past_the_log_are_dropped` (log evicted).
  - `results_for_another_language_are_dropped`, `results_for_closed_documents_are_dropped`, `closing_a_document_requests_close`.
  - `windows_are_clamped_on_long_lines`: 1 MB single line → each window ≤ 96 KiB and contains the first visible byte.
  - `scope_styles_fall_back_by_prefix`: theme `"syntax.function" = "bold"` → `syntax.function.method` bold, `syntax.keyword` plain; reload changes it.
  - `syntax_off_requests_nothing`.
- [ ] **Step 2:** `cargo test --offline -p flash-core editor::syntax` → fails.
- [ ] **Step 3: Implement.** Per document keep `requested: Option<(Revision, Vec<Range<usize>>)>`. Windows per visible view of the document (from `tiles`): lines `top - h ..= top + 2h` (clamped to the text), clamped around the anchor (`layout.start_before(doc, top, left).0` without wrap; the first row's start with wrap), snapped to char boundaries, merged. A job is queued when the revision differs from the requested one or a needed window is not inside a requested one. Install: drop if the document is gone, its language name differs, `revision <=` the cache's computed revision, or `Document::map_from` fails; else map span starts (`After`) and ends (`Before`) and windows to the current revision, drop empty spans, convert captures via a per-language `Vec<ScopeId>` built from `captures` on first use. Cache mapping in commit uses `map_through` over `groups_into` (start `After`, end `Before`).
- [ ] **Step 4:** `cargo test --offline -p flash-core` → pass.
- [ ] **Step 5:** Commit `Stage 9.2: span cache, syntax requests and results, scope style table`.

### Task 3: `flash-syntax`: grammars, incremental parse, highlight spans, worker

**Files:**
- Create: `crates/flash-syntax/Cargo.toml`, `src/lib.rs`, `src/grammars.rs`, `src/parse.rs`, `src/highlight.rs`, `src/worker.rs`, `src/tests.rs`
- Modify: root `Cargo.toml` (member, workspace deps pinned with `=`)

**Interfaces:**
- Consumes: Task 2's `SyntaxJob`, `SyntaxDone`, `Span`, `Edits`, `SyntaxEdit`.
- Produces:
  - `pub fn languages() -> Vec<LanguageInfo>` — rust (`rs`), toml (`toml`), json (`json`), c (`c`, `h`), python (`py`, `pyi`; first lines `#!/usr/bin/env python`, `#!/usr/bin/python`).
  - `pub struct DocState` (tree, revision, language) and `pub fn run(state: &mut Option<DocState>, job: SyntaxJob, cancel: &AtomicBool) -> Option<SyntaxDone>` (`None` when cancelled or the language is unknown).
  - `pub fn flatten(captures: &mut Vec<(usize, usize, u32, u32)>) -> Vec<Span>` — `(start, end, pattern, capture)`.
  - `pub struct SyntaxWorker`: `spawn(deliver: impl FnMut(SyntaxDone) -> bool + Send + 'static) -> io::Result<SyntaxWorker>`, `submit(&self, job: SyntaxJob)`, `close(&self, doc: DocumentId)`; `Drop` cancels and stops.

- [ ] **Step 1: Failing tests** in `src/tests.rs`:
  - `every_grammar_parses_and_its_query_compiles`.
  - `incremental_parse_equals_a_fresh_parse` (proptest, 64 cases default): Rust source, random edits committed through a `Document` with a language; after each, `run` with the document's pending edits; `tree.root_node().to_sexp()` equals a fresh parse of the same text.
  - `flatten_innermost_wins_and_first_pattern_wins`: `[(0,10,0,A),(2,4,1,B),(2,4,0,C)]` → `[0..2 A, 2..4 C, 4..10 A]`.
  - `keywords_are_captured`: `fn main() {}` window `0..12` → a span `0..2` whose capture name is `keyword`.
  - `jobs_before_a_parse_finishes_are_coalesced`: worker blocked by a test hook (a `Mutex` the deliver closure holds) while four jobs are submitted → after release exactly one more result, for the last revision, its tree equal to a fresh parse.
  - `close_cancels_and_forgets`: close during a long parse (4 MB) → no result delivered for it; next job for that doc parses fresh.
  - `chunked_input_matches_contiguous`: a text built with `small-chunks`-sized pieces parses to the same tree as from one string.
- [ ] **Step 2:** `cargo test --offline -p flash-syntax` → fails.
- [ ] **Step 3: Implement.** Parse input: `parser.parse_with_options(&mut |byte, _| text chunk at byte from byte, Some(old_tree), Some(ParseOptions::new().progress_callback(&mut |_| if cancel { Break } else { Continue })))`. A job whose `edits` is `Incremental { base }` with `base == state.revision` and same language applies `tree.edit` for each edit (as `InputEdit`) and reparses; no edits and same revision skips parsing; anything else parses fresh. Queries compiled lazily per language in the worker and kept. Per window: `QueryCursor::set_byte_range(window)`, `set_match_limit(256)`, `captures` with a `TextProvider` closure yielding the node's rope chunks; collect, then `flatten`:

```rust
// Sort by (start asc, end desc, pattern asc); drop later duplicates of a
// (start, end); then sweep with a stack of open captures: before pushing a
// capture, pop those ending at or before its start, emitting the segment
// each covered; the stack top colours each segment; innermost wins.
```

  Worker: `Mutex<(HashMap<DocumentId, SyntaxJob>, VecDeque<DocumentId>, closed)>` + `Condvar`; `submit` merges into an unstarted job with `Edits::then` (base matches iff the new job's base equals the old job's revision); `close` removes the doc's job and state, and sets the cancel flag if it is the one running.
- [ ] **Step 4:** `cargo test --offline -p flash-syntax` → pass; `cargo clippy` clean.
- [ ] **Step 5:** Commit `Stage 9.3: flash-syntax: grammars, incremental parse from rope chunks, highlight spans, worker`.

### Task 4: Drawn highlights, app wiring, default theme

**Files:**
- Modify: `crates/flash-term/src/render.rs` (syntax spans in `draw_span`), `crates/flash-term/src/render/tests.rs`, `crates/flash-core/src/editor/default-config.toml` (`syntax.*` scopes), `apps/flash/Cargo.toml`, `apps/flash/src/main.rs` (`Msg::Syntax`, register languages, worker), `apps/flash/src/requests.rs` (ignore syntax requests headless), `apps/flash/tests/*` (pty test)

**Interfaces:**
- Consumes: Task 2 `Document::syntax_spans`, `Editor::syntax_done`; Task 3 `SyntaxWorker`, `languages()`.

- [ ] **Step 1: Failing tests:** renderer `syntax_spans_are_drawn_under_decorations` (install a result by hand: `fn` keyword styled `fg = red` via theme → cells 0..2 red; a decoration over 1..3 underlines on top; a selection reverses on top) and `edited_lines_keep_provisional_styles`; pty test `rust_files_open_highlighted` (open a `.rs` file, wait for an SGR foreground escape on the first row).
- [ ] **Step 2:** run → fail.
- [ ] **Step 3: Implement.** `draw_span` gets `syntax: &[SyntaxSpan]` (from `doc.syntax_spans(visible bytes)`) and walks it with a monotone index; style order syntax → decorations → search → selection/cursor. Default theme: `syntax.keyword` magenta, `syntax.string` green, `syntax.comment` gray, `syntax.function` blue, `syntax.type` yellow, `syntax.constant` cyan, `syntax.number` cyan, `syntax.constant.builtin` cyan, `syntax.property` default, `syntax.attribute` yellow, `syntax.escape` cyan. App: register `flash_syntax::languages()` before the first document; `SyntaxWorker::spawn(move |done| send(Msg::Syntax(done)))`; route `Request::Syntax`/`SyntaxClose` to it.
- [ ] **Step 4:** `cargo test --offline --workspace` → pass.
- [ ] **Step 5:** Commit `Stage 9.4: highlights drawn, worker wired into the main loop, default syntax theme`.

### Task 5: Stress, measurements, report

**Files:**
- Modify: `apps/flash/benches/editor.rs` (syntax pattern), `crates/flash-syntax/src/tests.rs` (stress), `docs/stages/stage-9.md` (new), `docs/DECISIONS.md` (057+), `docs/STATUS.md`, `bench/results/stage-9-*.jsonl`

- [ ] **Step 1:** Stress test `typing_while_large_parses`: `large` fixture as Rust, worker running; 2,000 commits through the editor with `take_requests` routed to the worker; assert every installed result's revision is increasing, none is applied for a revision older than the cache's, and the final spans equal a fresh run's for the final text.
- [ ] **Step 2:** Bench: editor bench pattern `syntax` (key + frame on `medium` and `large` as Rust with the worker live), idle mode, p50/p95/p99/max into `bench/results/stage-9-editor.jsonl`; record tree memory for `large` (RSS before/after the first parse). Decide a size cap only if memory asks for one (DECISIONS).
- [ ] **Step 3:** Gate commands (Global Constraints), increased proptest cases; implementer review of the full diff; `docs/stages/stage-9.md` in the stage-8 format; DECISIONS and STATUS.
- [ ] **Step 4:** Commit `Stage 9.5: stress, measurements, report, decisions, status`.
