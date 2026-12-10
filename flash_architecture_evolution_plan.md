# Flash Architecture Evolution & Feature Implementation Plan

This document is a complete, milestone-driven engineering blueprint and AI-agent execution playbook for evolving **Flash** (`flash-core`, `flash-term`, `flash-gui`, `flash-wasm`, `flash-wasm-sdk`, `flash-plugin`, `flash-lsp`, `flash-syntax`, `flash-pick`, and bundled plugins) while preserving its microkernel-plus-plugin-first architecture.

---

## 0. Progress Log & Handoff (branch `stage-15`)

Work happens on branch `stage-15`, one commit per verified phase, in the
order 0, 1A, 1B, 1C, 2A, 2B, 3A, 3B, 3C, 4A, 4B, 4C, 5A, 5B, 5C. Each
phase's ADR in `docs/DECISIONS.md` is the record of what was actually
built; where it differs from the specification below, the ADR wins.

### Status

| Phase | State | Commit | Notes |
| --- | --- | --- | --- |
| 0 | Done | `b2edee3` | Release-mode CPU-time and allocation/leak budgets (`apps/flash/tests/budgets.rs`, ADR-014). |
| 1A | Done | `445ff50` | `crates/flash-core/src/display/`: inlays, folds, blocks, mapped on commit; `Layout` display-aware with a plain fast path; renderer draws them; Luau + WASM v2.1 APIs (ADR-015). Tabs and wrap stayed in `Layout` rather than separate `TabMap`/`WrapMap` types. |
| 1B | Done | `ff7be9c` | `Anchor`/`AnchorRange`, `ProposalMode::{Strict, MapNonOverlapping}`, `Editor::propose_batch` with `UndoGroupId` (undo in one buffer moves the group; `undo-local`/`redo-local`); Luau + WASM v2.1 (ADR-016). |
| 1C | Done | `7db35ac` | Jumplists were already per tile; added per-tile buffer history (`g a`, `goto-last-accessed`) and split inheritance. Component keymaps already exist as keymap modes (`picker`, `prompt`, …) plus local layers, so no `KeyScope` type was added (ADR-017). |
| 2A | Done | `baa622b` | Multibuffer = projected scratch buffer with read-only separator markers; edits routed to sources through `propose_batch`; `A-e` in pickers; `ret` goes to source; background file loads via `Place::Background`; Luau + WASM v2.1 (ADR-018). Views did not gain a `BufferTarget` enum. |
| ADR-019 | Done | (the commit after `16b10ca`) | Inserted ahead of 2B at the owner's request: one typed service registry and capability gate in `crates/flash-core/src/service/` for the core's, Luau and WASM services (`core.buffer`, `core.fs`, `core.proc`; `LuauServiceBridge`; ABI v2.1 `service_*` imports, `flash_service_invoke`, `WasmServiceBridge`); grant checks moved to `flash_core::grant`, and modules' `fs_*`/`run_process` gated in the core for both frontends; `service_dispatch` budget. |
| ADR-020 | Done | (the commits after `d2e9934`) | Inserted ahead of 2B at the owner's request: declarative UI surfaces (`crates/flash-core/src/ui/`: `UiNode`, pure memoized layout into draw ops), surface panels with a `surface` key mode, owner-scoped `core.ui` plugin events, the `core.ui` service, WASM `flash_on_ui` and `$panel`, SDK `ui`, `flash-term` drawing for both frontends, `ui_surface_render` budget; Luau tasks await pending service answers. |
| 3A (ADR-021) | Done | `178a314`, `b6d7aa2` and the commit after | Taken ahead of 2B at the owner's request. The client asks for semantic tokens (with deltas), folding ranges and linked ranges (`LspEvent::Features`). `flash-core/src/semantic.rs` keeps spans and ranges per source, mapped on commit and forward from an answer's revision; spans are chunked with lazy shifts. The renderer patches them over Tree-sitter styles. Folding ranges are fold candidates (`fold-*` commands, new `fold-toggle-all`, `z` keys in `helix-mode`/`neovim-mode`). Linked editing goes through `MapNonOverlapping` proposals. `core.language` service; `semantic_layer` budget. Folds and highlights did not go through `syntax.rs`; they are separate layers. |
| 2B | Next | — | See notes below. |
| 3B–5C | Not started | — | — |

ADR numbers from here on shift by two: the plan's 3A is ADR-021, 3B
ADR-022, and so on (the specifications below keep their old numbers).

Verification of ADR-019: `cargo clippy --workspace --all-targets` clean;
`cargo test --workspace` passing (flash-core 1310 tests) except the
container-only failures: two read-only-directory saves (the container
runs as root), three shell-tab/dock tests and the rust-analyzer PTY test;
`cargo test -p flash --test wasm_plugins --release` passing (40 tests).
`cargo test -p flash --test budgets --release`: `service_dispatch` and
the others pass, except `large_file_1m_lines` (p99 about 210–360 µs
against 200) and `500_open_buffers` (about 210–230 µs against 200). Both
are equally over on this container with the `7db35ac` build, before 2A,
so the cause is the machine, not 2A or ADR-019. Rerun them on a quieter
machine before treating either as a regression.

Verification of ADR-020: `cargo clippy --workspace --all-targets` clean;
`cargo test --workspace` passing (flash-core 1330 tests) except the same
container-only failures (and, under load, an occasional hook-budget or
PTY timing test that passes rerun); `cargo test -p flash --test
wasm_plugins --release` passing (42 tests); `budgets --release`:
`ui_surface_render` well inside its limits (layout p99 about 44 µs,
update + layout + frame about 280 µs, memoized 0.2 µs), and only
`large_file_1m_lines` over (218 µs against 200), as before ADR-019.

Verification of 3A (ADR-021): `cargo clippy --workspace --all-targets`
clean.

`cargo test --workspace` passes (flash-core 1342 tests) except the
container-only failures:
- the two read-only-directory saves and the cp-run read-only save test
  (the container runs as root);
- two shell-tab/dock tests;
- the rust-analyzer PTY test.

`cargo test -p flash --test wasm_plugins --release` passes (46 tests,
including the four ADR-021 end-to-end tests against the fake server).

`cargo test -p flash --test budgets --release`:
- `semantic_layer` is well inside its limits: a frame with 52,000 spans
  is +4 µs at p50, and a keystroke moving them and 4,000 folding ranges
  is about 7 µs p95, against 3 µs without them.
- Only `large_file_1m_lines` is over (p99 205–300 µs against 200). It is
  equally over with the `eade0cc` build in alternating runs (mean about
  180 µs there, about 165 µs here), so the cause is the machine, as
  before.

### Notes for the next phases

- **2B (streaming pickers):** much of this already exists. The walk
  already arrives in batches (`PICKER_BATCH` = 1024) tagged with a source
  generation, so stale batches are dropped. Ranking runs off-thread
  (`MatchJob`), the rows held are capped (`PICKER_ROWS` = 2000), and
  intake is bounded (`PICKER_PENDING_ITEMS`, `PICKER_TAKE_ITEMS`). Start
  by measuring a 100k-file tree with a budget test and fix only the gaps
  it shows. The likely gaps are keeping the highlighted row by item
  identity when a batch arrives, and debouncing preview reads.
  `picker-multibuffer` (`A-e`) already covers "send all matches to a
  multibuffer". It uses the rows held (up to 2000), not every match, so
  `Alt-a` could mean "all matches" once the worker can hand them back.
- **2A follow-ups (optional):**
  - Edits in a multibuffer commit to the sources one step per change,
    so a long insert is several undo steps there; merging consecutive
    steps into one group would match typing in the file itself.
  - Excerpts that are empty (all their lines deleted) refuse edits
    typed into them.
- **3A follow-ups (optional):**
  - Folding ranges from Tree-sitter could be a small plugin over
    `core.language` (`set_folds`), so the core stays grammar-agnostic.
  - Folds made from ranges stay when their source goes (server stopped,
    plugin unloaded) until opened.
  - Semantic tokens are asked for the whole document (`full`), not a
    range.
  - Linked editing mirrors typing only; a paste or a multi-cursor edit is
    not mirrored.
- **4A/4C:** `propose_batch` and anchors are the agent-facing edit API.
  Expose them over the socket rather than inventing new edit commands.
  The service registry (ADR-019) is the natural surface for agents too:
  `call_service` already checks the caller's grants.
- **ADR-019 follow-ups (optional):** a WASM provider cannot answer later
  yet; markers do not cross into modules. (Luau tasks now await pending
  answers, and panels cross as numbers: ADR-020.)
- **ADR-020 follow-ups (optional):** floats take no size of their own;
  a tree sent through a call nests at most 15 levels (values nest 32);
  no mouse on surfaces; 3B's debugger panels (variables, call stack) are
  natural `core.ui` surfaces.

### Working conventions (keep these)

- One commit per verified phase on `stage-15`. Commit messages carry no
  AI co-author trailer.
- Never name other editors in repo docs or comments. Existing parity
  files under `docs/reference/` are the exception, as they already are.
- The repository is not rustfmt-clean. Format only the hunks you
  changed (or new files) and never reformat untouched code.
- After changing `crates/flash-wasm-sdk` or `wasm-plugins/`, run
  `./wasm-plugins/build.sh` and commit the changed `prebuilt/*.wasm`.
- Stage files by name. `wasm-plugins/markdown-preview/` is the owner's
  unrelated work in progress and is not part of this plan.
- Verify each phase with `cargo clippy --workspace --all-targets`,
  `cargo test --workspace`, and
  `cargo test -p flash --test wasm_plugins --test budgets --release`.

---

## 1. Global Agent Rules & Non-Negotiable Invariants

Every coding agent working on any milestone in this plan **must** obey `AGENTS.md` and the following invariants. Reject or refactor any design that violates them.

1. **Microkernel Purity (`ADR-001`)**:
   - `Editor::new_minimal(width, height)` in `crates/flash-core/src/editor/mod.rs` must continue booting with zero hardcoded modal keymaps and zero hardcoded UI chrome.
   - Core owns **mechanisms** (text, transactions, anchors, `DisplayMap`, `MultiBuffer`, session protocol, registries, off-thread workers). Plugins (`.wasm` or `.luau`) own **policy** (keymaps, pickers, debug UI, VCS menus, boards, agent workflows).
2. **WASM ABI & Export Parity (`ADR-008`, `ADR-009`)**:
   - Never break existing Flash WASM ABI v2 host imports in `crates/flash-wasm/src/lib.rs`. Add new capabilities as additive ABI v2.x imports.
   - Every new host import must be updated in **four** places in the same PR: `crates/flash-wasm/src/lib.rs`, `crates/flash-wasm-sdk/src/lib.rs`, `docs/reference/wasm-plugins.md`, and integration tests in `apps/flash/tests/wasm_plugins.rs`.
   - Any new bundled WASM plugin crate under `wasm-plugins/` must be added to `wasm-plugins/Cargo.toml`, `wasm-plugins/build.sh`, `apps/flash/src/wasm_plugins.rs`, and `apps/flash/src/wasm_sources.rs` (via `plugin!`, keeping exported SDK manifests free of workspace inheritance).
   - Rebuild prebuilts with `./wasm-plugins/build.sh` whenever `wasm-plugins/` or `flash-wasm-sdk` changes.
3. **Owner-Tagged Cleanup**:
   - Every registration (mode, key layer, command, override, hook, panel, inlay provider, fold provider, virtual block, statusline/cmdline provider, save claim, session subscriber) must carry an `OwnerId` in `crates/flash-core/src/editor/plugin_state.rs` so `Editor::remove_owner` tears it down completely with zero leaks.
4. **Safety, MSRV & Dual-Runtime Coexistence**:
   - Maintain `rust-version = "1.89"` (`edition = "2024"`), `#![forbid(unsafe_code)]` in `flash-core` and `flash-pick`, and `panic = "unwind"` in `[profile.release]`.
   - Preserve full coexistence of `flash-wasm` and `flash-plugin` (Luau). `WasmHost::pump()` must always execute before Luau's `resume_due` in every event loop.
5. **Performance Guardrails (`AGENTS.md` §5)**:
   - Default WASM boot (6 plugins): `< 10 ms` cold (baseline `7.5 ms`), `< 5 ms` warm (`3.3 ms`).
   - Modal WASM command chain: `< 100 µs` (baseline `12 µs`).
   - Uncached WASM statusline render: `< 250 µs` (`56.1 µs`); memoized unchanged frame: `< 1 µs` (`0.10 µs`).
   - Never copy full buffers across WASM/Luau boundaries on per-keystroke paths.
6. **Documentation Voice & Record Keeping**:
   - Write all code comments, docs, and ADRs natively from Flash's plugin-first philosophy (never reference external editor names in repo docs/comments).
   - Every completed milestone appends an ADR to `docs/DECISIONS.md` and updates `docs/STATUS.md`.

### Standard Per-Milestone Agent Workflow

For **every** milestone below, execute this exact loop:
1. **Read First**: Read `AGENTS.md`, `docs/DECISIONS.md`, and the exact source files listed in the milestone's *Files to Read* section.
2. **Write Tests First (or Alongside)**: Add unit tests and `proptest` property tests for every algebraic invariant (coordinate mapping, revision mapping, owner cleanup, frame diffing) before wiring UI.
3. **Implement Minimally & Cleanly**: Keep commits scoped to one sub-phase; avoid unrelated formatting churn.
4. **Verify**:
   - `cargo check --locked --workspace`
   - `cargo test --locked -p flash-core -p flash-wasm -p flash-plugin -p flash-syntax -p flash-lsp -p flash-term`
   - `./wasm-plugins/build.sh` (if WASM SDK/plugins changed)
   - `cargo test --locked -p flash --test wasm_plugins --release -- --nocapture`
   - `cargo test --locked -p flash --test budgets --release -- --nocapture` (after Phase 0)
5. **Document**: Append the milestone's ADR to `docs/DECISIONS.md` and update `docs/STATUS.md`.

---

## 2. Master Dependency & Parallelization Roadmap

| Phase | Milestone | Depends On | Can Run In Parallel With | Target ADR |
| --- | --- | --- | --- | --- |
| **0** | Automated CPU-Time & Leak Budgets | None | Nothing (establish baseline first) | ADR-014 |
| **1A** | Composable `DisplayMap` (`InlayMap`, `FoldMap`, `TabMap`, `WrapMap`, `BlockMap`) | Phase 0 | 1B, 1C | ADR-015 |
| **1B** | Durable Anchors, Non-Overlapping Proposal Mapping & Cross-File Atomic Undo | Phase 0 | 1A, 1C | ADR-016 |
| **1C** | Per-Split Local Jump/Buffer History & Unified Component Keymap Engine | Phase 0 | 1A, 1B | ADR-017 |
| **2A** | `MultiBuffer` (Editable Multi-File Excerpts) | Phase 1A, 1B | 2B | ADR-018 |
| **2B** | Incremental Streaming Pickers | Phase 0 | 1A, 1B, 1C, 2A | ADR-018 |
| **3A** | Unified Tree-sitter + LSP Semantic Tokens, Folding Ranges & Linked Editing | Phase 1A | 3B, 3C | ADR-019 |
| **3B** | Off-Thread DAP Crate (`flash-dap`) + `wasm-plugins/dap` | Phase 1A | 3A, 3C | ADR-020 |
| **3C** | Unified VCS Abstraction (Git + Jujutsu) + Inline Blame & Conflict UI | Phase 1A | 3A, 3B | ADR-021 |
| **4A** | Headless Session Daemon (`flash-session`) + Socket Protocol | Phase 1B, 1C | 3A–3C (if interfaces frozen) | ADR-022 |
| **4B** | Semantic Surface-Diff Frame Protocol (`flash-term` + `flash-gui` clients) | Phase 1A, 4A | 4C | ADR-022 |
| **4C** | `flash ctl`, `flash mcp`, Remote SSH Attach & Agent Security Layer | Phase 1B, 4A | 4B | ADR-023 |
| **5A** | Luau Coroutine Yield/Resume (`flash-plugin`) | Phase 0 | Any phase (independent) | ADR-024 |
| **5B** | Inline Terminal & GUI Image Previews | Phase 4B (or 1A) | 5A, 5C | ADR-025 |
| **5C** | Live Markdown Boards & Runnable Shell Blocks (`plugins/boards`) | Phase 1A, 5A | 5B | ADR-025 |

---

## 3. Detailed Phase-by-Phase Engineering Specifications

### Phase 0: Automated CPU-Time & Memory-Leak Budget Harness (`ADR-014`)

**Objective**: Turn performance guardrails from passive benchmarks (`bench/results/`) into deterministic, CI-enforced tests using process CPU time (not noisy wall-clock time) and RSS/allocator tracking.

**Files to Read**:
- `bench/results/README.md`, `bench/results/wasm-latency.json`
- `apps/flash/tests/wasm_plugins.rs`
- `Cargo.toml` (`mimalloc`, `criterion`)

**Files to Create / Modify**:
- Create `apps/flash/tests/budgets.rs`
- Modify `apps/flash/Cargo.toml` (add `[[test]] name = "budgets"` if needed)

**Implementation Details**:
1. Measure CPU time via `rustix::time::clock_gettime(ClockId::ProcessCputimeId)` (already in workspace dependencies) on Unix, falling back to `Instant` on non-Unix.
2. Add an env flag `FLASH_BUDGETS=report` to print a formatted table of `measured vs. limit` for every budget without failing unless a limit is exceeded.
3. Implement six isolated budget tests (each spawns or runs cleanly in-process with deterministic inputs):
   - `budget_cold_boot_default_wasm`: Boot `Editor::new_minimal` + 6 default WASM plugins to first render on empty file and 10,000-line Rust file (`< 15 ms` CPU limit in release, `< 10 ms` target).
   - `budget_large_file_1m_lines`: Load a generated 1,000,000-line buffer (~50 MB), execute 500 cursor motions + 100 inserts, verify per-key CPU time `< 200 µs` and bounded memory delta.
   - `budget_large_file_100mb`: Open a 100 MB single-file fixture, jump to middle/end, insert/delete, verify `< 1 ms` per edit.
   - `budget_500_open_buffers`: Open 500 buffers, switch between them, run buffer picker query, verify `< 5 ms` picker rank time.
   - `budget_session_leak_cycle`: Run 200 iterations of open → edit → undo/redo → split → close → `remove_owner`; assert retained heap/RSS growth per round stays below threshold (e.g., `< 4 KB/round` after warmup).
   - `budget_highlight_20k_reparse`: Edit a 20,000-line Rust file and measure incremental `flash-syntax` re-highlight latency.

**Acceptance Criteria**:
- `FLASH_BUDGETS=report cargo test --locked -p flash --test budgets --release -- --nocapture` passes cleanly and prints all 6 metrics.

---

### Phase 1A: Composable `DisplayMap` Pipeline (`ADR-015`)

**Objective**: Replace ad-hoc `soft_wrap` logic inside `crates/flash-term/src/render.rs` with a composable, snapshot-friendly `DisplayMap` in `flash-core` that supports inlay hints, code folding, tab expansion, soft wrapping, and virtual inter-line blocks (diagnostics, inline diffs, board widgets).

**Files to Read**:
- `crates/flash-core/src/document/mod.rs`, `crates/flash-core/src/document/revision.rs`
- `crates/flash-core/src/marker/mod.rs`, `crates/flash-core/src/width.rs`
- `crates/flash-core/src/editor/options.rs` (`soft_wrap`)
- `crates/flash-term/src/render.rs` (lines around `soft_wrap`, `LineDecor`, `Paint`)
- `apps/flash-gui/src/ui.rs`

**Files to Create / Modify**:
- Create `crates/flash-core/src/display/mod.rs`
- Create `crates/flash-core/src/display/inlay.rs`
- Create `crates/flash-core/src/display/fold.rs`
- Create `crates/flash-core/src/display/wrap.rs`
- Create `crates/flash-core/src/display/block.rs`
- Create `crates/flash-core/src/display/proptests.rs`
- Modify `crates/flash-core/src/editor/mod.rs` (`View` holds a `DisplayMap` state or lazily syncs it per `Revision`)
- Modify `crates/flash-term/src/render.rs` (consume `DisplaySnapshot::rows(range)` instead of manual soft-wrap slicing)
- Modify `crates/flash-wasm/src/lib.rs`, `crates/flash-wasm-sdk/src/lib.rs`, `crates/flash-plugin/src/api.rs`

**Core Data Structures (`crates/flash-core/src/display/`)**:
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BufferPoint { pub row: u32, pub col: u32 } // UTF-8 byte col in line

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DisplayPoint { pub row: u32, pub col: u32 } // Visual screen row/cell col

pub struct Inlay {
    pub id: InlayId,
    pub owner: OwnerId,
    pub position: usize, // byte offset, mapped through RevisionLog
    pub text: CompactString,
    pub kind: InlayKind, // Type, Parameter, Blame, Custom
    pub style: Option<CompactString>,
}

pub struct FoldRange {
    pub id: FoldId,
    pub owner: OwnerId,
    pub range: Range<usize>, // byte range in Document
    pub placeholder: CompactString, // e.g. " … " or LSP collapsedText
}

pub struct VirtualBlock {
    pub id: BlockId,
    pub owner: OwnerId,
    pub anchor_line: u32,
    pub placement: BlockPlacement, // Above | Below
    pub height: u16,
    pub lines: Vec<StyledLine>, // reused from StatusSpan / LineDecor
}

pub struct DisplayMap {
    synced_revision: Revision,
    inlays: InlayMap,
    folds: FoldMap,
    wrap_width: Option<u16>,
    tab_width: u8,
    blocks: BlockMap,
}
```

**Transformation Pipeline**:
`Document (Rope)` → `InlayMap` (inserts zero-width virtual text) → `FoldMap` (collapses byte ranges into single-line placeholders) → `TabMap` (expands `\t` to `tab_width` columns) → `WrapMap` (breaks visual lines at `wrap_width` using `unicode-width`) → `BlockMap` (inserts multi-row virtual blocks above/below buffer lines).

**Required Operations**:
- `DisplayMap::sync(&mut self, doc: &Document)` — incrementally maps inlay/fold/block positions through `doc.revision_log()` since `self.synced_revision`, invalidating only affected line ranges.
- `DisplaySnapshot::buffer_to_display(offset: usize, bias: Bias) -> DisplayPoint`
- `DisplaySnapshot::display_to_buffer(point: DisplayPoint) -> usize` (clamps onto valid UTF-8 char boundary, skips folded interiors and virtual block rows).
- `DisplaySnapshot::visible_rows(start_row: u32, count: u32) -> impl Iterator<Item = DisplayRow>` where `DisplayRow` yields either `TextRow { buffer_line, chunks: Vec<DisplayChunk>, is_wrap_continuation }` or `BlockRow { block_id, line_idx, spans }`.
- Vertical motions (`move_down`, `move_up`) operate in `DisplayPoint` space when `soft_wrap` or folds are active, skipping folded regions and virtual blocks cleanly.

**WASM ABI v2.1 & Luau Exposure**:
- Add host imports: `inlay_set`, `inlay_clear_owner`, `fold_add`, `fold_remove`, `fold_toggle_at`, `fold_clear_owner`, `block_add`, `block_remove`, `block_clear_owner`.
- Register owner cleanup in `Editor::remove_owner` so unloading any plugin removes all its inlays, folds, and blocks.

**Property Tests (`display/proptests.rs`)**:
- Round-trip monotonicity: for any `a <= b` in buffer bytes, `buffer_to_display(a) <= buffer_to_display(b)`.
- Every `display_to_buffer(p)` lands on a valid char boundary inside `0..=doc.len()`.
- Random sequences of edits + folds + inlays + soft-wrap resizes never panic and preserve cursor visibility invariants.

---

### Phase 1B: Durable Anchors, Non-Overlapping Proposal Mapping & Cross-File Atomic Undo (`ADR-016`)

**Objective**: Upgrade `propose.rs` so background workers, formatters, and agents don't fail on unrelated edits elsewhere in the file, and allow multi-file proposals to undo/redo atomically as one operation across all affected documents.

**Files to Read**:
- `crates/flash-core/src/editor/propose.rs`
- `crates/flash-core/src/document/revision.rs`
- `crates/flash-core/src/document/history.rs`
- `crates/flash-core/src/changeset/mod.rs`

**Files to Create / Modify**:
- Modify `crates/flash-core/src/document/revision.rs` (add `Anchor` + `AnchorRange` + `RevisionLog::map_non_overlapping`)
- Modify `crates/flash-core/src/editor/propose.rs` (add `ProposalMode`, `ProposalBatch`, `Editor::propose_batch`)
- Modify `crates/flash-core/src/document/history.rs` and `crates/flash-core/src/editor/mod.rs` (add `UndoGroupId` and `Editor::undo_group` / `redo_group`)
- Modify `crates/flash-wasm/src/lib.rs`, `crates/flash-wasm-sdk/src/lib.rs`, `crates/flash-plugin/src/api.rs`

**Implementation Details**:
1. **Durable Anchors (`Anchor`)**:
   - Represent `Anchor { revision: Revision, offset: usize, assoc: Assoc }`.
   - `Document::resolve_anchor(&self, anchor: Anchor) -> Result<usize, MapError>` maps forward through `RevisionLog` (using existing `ChangeSet::map_pos`). If the revision was pruned from the bounded log, return `MapError::Evicted`.
2. **Non-Overlapping Proposal Mapping (`propose.rs`)**:
   - Add `pub enum ProposalMode { Strict, MapNonOverlapping }`.
   - `Strict` preserves current exact-revision behavior (`ProposeError::Stale`).
   - `MapNonOverlapping` inspects every `ChangeSet` in `RevisionLog` between `expected` and `current`. If **no** intervening edit touches or overlaps any target edit span (checked via `ChangeSet` deleted/inserted intervals), map each edit's `(start, end)` forward and commit cleanly. If any span overlaps an intervening edit, return `ProposeError::Conflict { conflicting_range }`.
3. **Cross-File Atomic Undo (`UndoGroupId`)**:
   - Tag `history::Record` with `pub group: Option<UndoGroupId>` (monotonic `u64` allocated by `Editor`).
   - Add `Editor::propose_batch(&mut self, batch: Vec<DocProposal>, mode: ProposalMode) -> Result<UndoGroupId, BatchProposeError>`: validates **all** target documents before committing **any** of them (all-or-nothing transaction). Commits every document with the same `UndoGroupId`.
   - Add `Editor::undo_group(&mut self)` and `Editor::redo_group(&mut self)`: if the active document's top history record has `Some(group_id)`, undo (or redo) that exact `group_id` across every open document that participated (failing cleanly if another document diverged past that group unless forced).
   - Reset a document's `dirty` flag if undo returns its text hash/revision state to the last saved snapshot.

**Property Tests**:
- Random concurrent edits in disjoint regions of a document + `MapNonOverlapping` proposal must produce the exact same final text as applying both in either order.
- Overlapping edits must always return `ProposeError::Conflict` with zero mutation.
- Multi-doc `propose_batch` followed by `undo_group` must restore every document byte-for-byte.

---

### Phase 1C: Per-Split Local Jump/Buffer History & Unified Component Keymap Engine (`ADR-017`)

**Objective**: Prevent split windows from clobbering each other's jump lists and buffer MRU history, and unify key resolution across the main editor and interactive UI components (pickers, prompts, panels).

**Files to Read**:
- `crates/flash-core/src/editor/jumps.rs`
- `crates/flash-core/src/editor/tiles.rs`
- `crates/flash-core/src/editor/keymap.rs`
- `crates/flash-core/src/editor/picker.rs`, `crates/flash-core/src/editor/prompt.rs`

**Files to Modify**:
- `crates/flash-core/src/editor/jumps.rs` & `crates/flash-core/src/editor/mod.rs`
- `crates/flash-core/src/editor/keymap.rs`
- `wasm-plugins/helix-mode`, `wasm-plugins/neovim-mode`, `wasm-plugins/pickers` (verify bindings)

**Implementation Details**:
1. **Per-Split Local History**:
   - Move `Jumps` from global `Editor` into each `View` (or tile slot in `tiles.rs`), plus add a per-view `buffer_mru: Vec<DocumentId>`.
   - Splitting a view (`split`, `vsplit`) clones the parent view's `Jumps` and `buffer_mru` so the new split starts with intuitive context, then diverges independently.
   - Preserve global jump picker (`Space j`) by aggregating jumps across views or showing active-view jumps first.
2. **Unified Component Keymap Engine**:
   - Refactor `Keymap` in `crates/flash-core/src/editor/keymap.rs` to support scoped `KeyScope`: `Editor(ModeId)`, `Picker`, `Prompt`, `Panel(PanelId)`, `Float(FloatId)`.
   - Route picker and prompt keys through the same `Trie` + `Pending` + `Layer` resolution pipeline (with minimal defaults in `Editor::new_minimal`), allowing WASM and Luau plugins to rebind picker/prompt/panel navigation keys using the exact same `bind_keys` API and owner-cleanup rules.

---

### Phase 2A: `MultiBuffer` — Editable Excerpts Across Files (`ADR-018`)

**Objective**: Enable a single buffer view to display and edit live excerpts from multiple `Document`s simultaneously (powering editable project search results, workspace diagnostics, and multi-file agent diff review).

**Files to Read**:
- `crates/flash-core/src/document/mod.rs`
- `crates/flash-core/src/display/mod.rs` (from Phase 1A)
- `crates/flash-core/src/editor/propose.rs` (from Phase 1B)

**Files to Create / Modify**:
- Create `crates/flash-core/src/multibuffer/mod.rs`
- Create `crates/flash-core/src/multibuffer/proptests.rs`
- Modify `crates/flash-core/src/editor/mod.rs` (allow a `View` to attach to `BufferTarget::Single(DocumentId)` or `BufferTarget::Multi(MultiBufferId)`)
- Modify `crates/flash-term/src/render.rs` (render excerpt file-path header rows via `BlockMap` / excerpt separators)
- Modify `crates/flash-wasm/src/lib.rs`, `crates/flash-wasm-sdk/src/lib.rs` (expose `multibuffer_create`, `multibuffer_push_excerpt`, `multibuffer_clear`)
- Modify `wasm-plugins/pickers` (add "open all matches in MultiBuffer" action, e.g., `Alt-e` / `Alt-a`)

**Core Data Structures**:
```rust
pub struct ExcerptId(u64);

pub struct Excerpt {
    pub id: ExcerptId,
    pub doc_id: DocumentId,
    pub range: Range<Anchor>, // durable anchors into doc_id
    pub context_lines: u32,
}

pub struct MultiBuffer {
    pub id: MultiBufferId,
    pub owner: OwnerId,
    pub title: CompactString,
    excerpts: Vec<Excerpt>,
}
```

**Edit Routing Semantics**:
1. When a `Transaction` is committed against a `MultiBuffer`:
   - Partition its `ChangeSet` edits by `ExcerptId`.
   - Reject any edit that crosses an excerpt header/boundary (return `CommitError::CrossesExcerptBoundary`).
   - Translate each partition's offsets into the underlying `DocumentId`'s byte space, then commit all partitions atomically via `Editor::propose_batch(..., ProposalMode::Strict)` so all edits share one `UndoGroupId`.
2. When an underlying `Document` is edited elsewhere, each `Excerpt`'s `Anchor` range maps forward automatically on sync.

---

### Phase 2B: Incremental Streaming Pickers (`ADR-018`)

**Objective**: Eliminate UI stutter on large monorepos (100k+ files) by streaming `ignore` walk + `frizbee` fuzzy-match results incrementally to `Picker` without dropping user input or flickering previews.

**Files to Read**:
- `crates/flash-pick/src/lib.rs`
- `crates/flash-core/src/editor/picker.rs`
- `apps/flash/src/main.rs` (picker worker thread)

**Files to Modify**:
- `crates/flash-pick/src/lib.rs`
- `crates/flash-core/src/editor/picker.rs`
- `apps/flash/src/main.rs` & `apps/flash-gui/src/backend.rs`

**Implementation Details**:
1. Introduce a `PickerSessionId(u64)` + `QuerySeq(u64)` pair so stale worker batches from earlier keystrokes are dropped immediately.
2. Stream candidate items from the filesystem walker in chunks (e.g., 2,048 items or every 16 ms) into a bounded top-K heap ranked by `frizbee`, sending incremental `PickerBatch { session, seq, items, total_scanned, done }` messages to the main loop.
3. Keep the currently highlighted item stable by ID/path when a new batch arrives if it remains in the top results, and debounce preview file reads (25–40 ms) so rapid scrolling never stalls I/O.
4. Add `Alt-a` in `wasm-plugins/pickers` to open all matching files (or send all grep matches to a `MultiBuffer`).

---

### Phase 3A: Unified Tree-sitter + LSP Semantic Tokens, Folding Ranges & Linked Editing (`ADR-019`)

**Objective**: Merge LSP semantic token styling seamlessly with Flash's Tree-sitter highlights (`ADR-006`) and wire LSP folding ranges and linked editing ranges into `DisplayMap` and `Selection`.

**Files to Read**:
- `crates/flash-lsp/src/client.rs`, `crates/flash-lsp/src/encoding.rs`
- `crates/flash-syntax/src/lib.rs`, `crates/flash-syntax/src/tests.rs`
- `crates/flash-core/src/editor/lsp.rs`, `crates/flash-core/src/theme.rs`
- `crates/flash-core/src/display/fold.rs` (from Phase 1A)

**Files to Modify**:
- `crates/flash-lsp/src/client.rs` (advertise and handle `textDocument/semanticTokens/full`, `full/delta`, `textDocument/foldingRange`, `textDocument/linkedEditingRange`)
- `crates/flash-core/src/editor/lsp.rs` & `crates/flash-core/src/theme.rs`
- `crates/flash-term/src/render.rs`

**Implementation Details**:
1. **Unified Highlight Scopes**:
   - Map standard LSP semantic token types (`namespace`, `type`, `struct`, `enum`, `function`, `method`, `variable`, `parameter`, `property`, `macro`) and modifiers (`readonly`, `mutable`, `deprecated`, `async`, `unsafe`, `defaultLibrary`) onto Flash's existing `syntax.<scope>` theme keys (e.g., `syntax.function.method`, `syntax.variable.parameter`, `syntax.deprecated`).
   - Layer LSP semantic spans *above* Tree-sitter captures in `render.rs`, stamped with the document `Revision` and mapped through `RevisionLog` while a newer delta is in flight.
2. **LSP Folding Ranges**:
   - Request `textDocument/foldingRange` on open and debounced post-edit; cache ranges per `Document` (falling back to Tree-sitter `folds.scm` queries when no LSP supports folding).
   - Feed collapsed ranges (including LSP `collapsedText`) into `DisplayMap`'s `FoldMap`.
   - Bind folding commands (`fold-close`, `fold-open`, `fold-toggle`, `fold-selection`, `fold-close-all`, `fold-open-all`) in `wasm-plugins/helix-mode` (`zc`, `zo`, `za`, `zf`, `zC`, `zO`, `zA`) and `wasm-plugins/neovim-mode`.
3. **Linked Editing**:
   - On insert-mode edits when server advertises `linkedEditingRangeProvider`, request `textDocument/linkedEditingRange` and temporarily mirror edits across linked ranges as a multi-selection `Transaction`.

---

### Phase 3B: Off-Thread Debug Adapter Protocol (`flash-dap`) + WASM UI (`ADR-020`)

**Objective**: Add language-agnostic debugging via DAP with zero main-thread blocking, keeping all UI/keybindings in a bundled WASM plugin.

**Files to Read**:
- `crates/flash-lsp/src/framing.rs`, `crates/flash-lsp/src/client.rs`
- `crates/flash-core/src/marker/mod.rs`
- `crates/flash-core/src/editor/panels.rs`

**Files to Create / Modify**:
- Create `crates/flash-dap/` (`Cargo.toml`, `src/lib.rs`, `src/framing.rs`, `src/types.rs`, `src/client.rs`, `src/tests.rs`)
- Add `"crates/flash-dap"` to root `Cargo.toml`
- Modify `crates/flash-core/src/editor/mod.rs` (store breakpoint markers in a dedicated `Namespace`, plus `DapState` snapshot: threads, stack frames, scopes, variables, active stopped location)
- Modify `crates/flash-wasm/src/lib.rs` & `crates/flash-wasm-sdk/src/lib.rs` (expose `dap_start`, `dap_stop`, `dap_command`, `dap_toggle_breakpoint`, `dap_state_json`)
- Create `wasm-plugins/dap/` (off by default or lazy-loaded on `Space d` / `:dap-start`, rendering stack/variables in a dock panel and inline evaluated values via `InlayMap`)
- Register `dap` in `wasm-plugins/Cargo.toml`, `wasm-plugins/build.sh`, `apps/flash/src/wasm_plugins.rs`, and `apps/flash/src/wasm_sources.rs`.

**Implementation Details**:
- Reuse `Content-Length` JSON framing pattern from `flash-lsp`.
- Store breakpoints as `Markers` (gutter signs + optional condition/logpoint metadata) so breakpoints track line edits automatically across revisions.
- Support standard DAP lifecycle: `initialize` → `launch`/`attach` → `setBreakpoints` → `configurationDone` → `stopped`/`continued`/`output`/`terminated` events → `stackTrace`/`scopes`/`variables`/`evaluate`.

---

### Phase 3C: Unified VCS Layer — Git + Jujutsu (`jj`) (`ADR-021`)

**Objective**: Provide first-class version control for both Git and Jujutsu repositories, including gutter diff signs, inline blame, per-file/workspace diffs, hunk staging, and multi-sided Jujutsu conflict resolution.

**Files to Read**:
- `plugins/git/init.luau`, `plugins/git/model.luau`
- `crates/flash-core/src/marker/mod.rs`
- `crates/flash-core/src/display/inlay.rs` & `block.rs` (from Phase 1A)

**Files to Create / Modify**:
- Create `crates/flash-vcs/` (`Cargo.toml`, `src/lib.rs`, `src/git.rs`, `src/jj.rs`, `src/diff.rs`)
- Add `"crates/flash-vcs"` to root `Cargo.toml`
- Modify `apps/flash/src/main.rs` & `apps/flash-gui/src/backend.rs` (off-thread VCS worker delivering `VcsDiff`, `VcsBlame`, `VcsStatus`, `VcsConflicts`)
- Update `plugins/git/` (or create `plugins/vcs/`) to bind `Space g s` (changed files picker), `Space g d` (diff review in `MultiBuffer` or side-by-side), `Space g i` (inspect hunk inline via `BlockMap`), `Space g t` (toggle inline blame via `InlayMap`), and Jujutsu conflict resolution commands (`vcs-conflict-keep-side`, `vcs-conflict-restore-base`, `vcs-conflict-choose-cursor`).

**Implementation Details**:
- Auto-detect repo kind by walking upward for `.jj` first (colocated repos prefer `jj` for working-copy parent diffs unless overridden in `config.toml`), then `.git`.
- Compute line diffs against `HEAD` (Git) or `@-` working-copy parent (Jujutsu) off the editor thread on a `Rope` snapshot, returning hunk ranges stamped with `Revision`.
- Parse Jujutsu multi-sided conflict markers (`<<<<<<<`, `%%%%%%%`, `+++++++`, `>>>>>>>`) so the cursor can jump between conflicts and resolve them cleanly as a single `Transaction`.

---

### Phase 4A: Headless Session Daemon (`flash-session`) & Socket Protocol (`ADR-022`)

**Objective**: Decouple editor state from any single terminal or GUI process so one session owns all documents, WASM/Luau plugins, LSP/DAP/VCS workers, and `rio-vt` terminals, while multiple clients attach concurrently.

**Files to Read**:
- `apps/flash/src/main.rs` (`Workers`, event loop, `Msg`)
- `apps/flash-gui/src/backend.rs`
- `docs/reference/out-of-process-extensions.md`

**Files to Create / Modify**:
- Create `crates/flash-session/` (`Cargo.toml`, `src/lib.rs`, `src/protocol.rs`, `src/server.rs`, `src/client.rs`, `src/auth.rs`)
- Add `"crates/flash-session"` to root `Cargo.toml`
- Modify `crates/flash-core/src/editor/mod.rs` (add `ClientId`, per-client focus/viewport/floats, and `ClientMode::{Following, Independent}`)
- Modify `apps/flash/src/main.rs` (support `--session <name>`, `--attach <name>`, `--standalone` fallback, and auto-spawning a local session)

**Architecture & Security**:
1. **Transport & Auth**:
   - Unix domain socket under `$XDG_RUNTIME_DIR/flash/sessions/<name>.sock` with mode `0600`.
   - Per-session random 256-bit token written to `<name>.token` (`0600`); client handshake must present `{ protocol_version, token, client_kind, capabilities }` before any frame or command is accepted.
   - Version mismatch returns an explicit `HandshakeError::IncompatibleProtocol` instead of corrupting state.
2. **Multi-Client State Model**:
   - Each attached client gets a `ClientId`, its own terminal/window `(cols, rows)`, cursor/focus, and client-local floats (e.g., opening a picker on Client A does not pop up on Client B).
   - `Following` clients share the session's tile layout; `Independent` clients clone the tile tree with their own views over the same `Document`s.
   - Editor processes one client event atomically at a time; every command and plugin hook receives `acting_client: ClientId`.

---

### Phase 4B: Semantic Surface-Diff Frame Protocol (`ADR-022`)

**Objective**: Replace ADR-011's raw cell-grid coupling between `flash-term` and `flash-gui` with semantic `SurfaceFrame` diffs emitted by the session server, allowing `flash-term` and `flash-gui` to render the same state natively at their own fidelity.

**Files to Read**:
- `crates/flash-term/src/render.rs`, `crates/flash-term/src/grid.rs`
- `apps/flash-gui/src/ui.rs`, `apps/flash-gui/src/gpu.rs`
- `docs/DECISIONS.md` (ADR-011 — amend cleanly)

**Files to Create / Modify**:
- Create `crates/flash-session/src/frame.rs` (`SurfaceFrame`, `Surface`, `SurfaceRole`, `SurfaceDiff`, `SemanticSpan`, `FloatRect`)
- Modify `crates/flash-term/src/render.rs` (consume `SurfaceDiff` and paint to `Grid` / ANSI escape stream)
- Modify `apps/flash-gui/src/ui.rs` (consume `SurfaceDiff` directly into `SceneBuilder`, restoring smooth pixel scrolling, crisp vector borders, and proportional typography in floats/hover docs without duplicating layout logic)

**Protocol Design**:
```rust
pub enum SurfaceRole {
    EditorPane { view_id: ViewId, focused: bool },
    Statusline,
    Cmdline,
    Dock { panel_id: PanelId, side: DockSide },
    Float { float_id: FloatId, title: Option<CompactString>, rect: ProportionalRect },
    TerminalPane { term_id: TermId },
}

pub struct SurfaceDiff {
    pub frame_seq: u64,
    pub theme_revision: u64,
    pub theme_patch: Option<ThemeTable>, // sent only when theme changes
    pub updated_surfaces: Vec<SurfacePatch>, // only dirty rows per surface
    pub removed_surfaces: Vec<SurfaceId>,
    pub z_order: Vec<SurfaceId>,
    pub cursor: Option<CursorState>,
}
```
- **Bandwidth & Latency**: Typing one character sends only 1–2 dirty rows of the active `EditorPane` surface plus the statusline row if invalidated. Theme tables are sent once on attach and only on theme change.
- **Responsive Floats**: `FloatRect` uses proportional screen coordinates (`x_ratio`, `y_ratio`, `w_ratio`, `h_ratio`, plus min/max cell clamps) so floats adapt cleanly across differently sized attached clients.

---

### Phase 4C: `flash ctl`, `flash mcp`, Remote SSH Attach & Agent Security (`ADR-023`)

**Objective**: Expose the live session uniformly to shell scripts, remote SSH terminals, and external AI coding agents (MCP / ACP) with strict prompt-injection defense and secret redaction.

**Files to Read**:
- `docs/reference/out-of-process-extensions.md`
- `crates/flash-core/src/editor/plugin_io.rs` (`SecretValue`)
- `plugins/agent/init.luau`, `plugins/agent/protocol.luau`

**Files to Create / Modify**:
- Create `crates/flash-session/src/ctl.rs` & `crates/flash-session/src/mcp.rs`
- Create `crates/flash-session/src/security.rs` (secret redactor + untrusted-source envelope wrapper + risky-command policy checker)
- Modify `apps/flash/src/main.rs` (add subcommands: `flash ctl <tool> [k=v...]`, `flash mcp [--session <name>]`, `flash ssh <host> [session]`)
- Update `plugins/agent/` to use the unified session tool surface and human-approved plan/memory proposals.

**Control & MCP Surface**:
1. **`flash ctl`**:
   - Subcommands: `tools`, `focus`, `read path=... from_line=... to_line=...`, `diagnostics`, `status`, `watch` (emits JSON Lines immediately, on every state change, and every 15 s as a heartbeat), `propose` (accepts JSON edits + `revision`, routed through Phase 1B `propose_batch`), `open`, `eval` (sandboxed Luau snippet).
2. **`flash mcp`**:
   - Stdio JSON-RPC 2.0 MCP server bridging MCP tool calls directly to the same `ctl` handlers on the running session.
   - Tool groups are gated by config (`[agent] tool_groups = [...]`) and permission policies (`allow`, `ask`, `deny`).
3. **Security & Trust Boundaries (`security.rs`)**:
   - **Untrusted Data Tagging**: Wrap file contents, shell output, and fetched external data returned to agents in `<untrusted-content source="...">...</untrusted-content>` tags.
   - **Secret Redaction**: Scan outbound agent tool payloads for high-entropy tokens, private keys (`-----BEGIN ... PRIVATE KEY-----`), `.env`-style secrets, and registered `SecretValue` instances, redacting them before serialization.
   - **Risky Command Gate**: Commands matching destructive patterns (`rm -rf`, `git push --force`, `kubectl delete`, `docker rm`, HTTP write requests) always require interactive user approval via `ask_confirm` even when a session-level `run` grant is active.
   - **Human-Approved Memory/Plan Writes**: Agent memory proposals stage as a reviewable diff in `.flash/memory.md` (or global config) and never persist until accepted; plan updates check revision/version so user edits to `.flash/plan.md` are never overwritten silently.
4. **Remote SSH (`flash ssh`)**:
   - Opens an SSH connection with Unix socket forwarding (`-L` / stdio proxy) to a remote `flash --session` process and attaches the local terminal (or `flash-gui`) client directly to the remote session's `SurfaceDiff` stream.

---

### Phase 5A: Luau Coroutine Yield/Resume (`ADR-024`)

**Objective**: Allow Luau plugins to write linear top-to-bottom async code (awaiting prompts, pickers, timers, LSP calls, and subprocesses) without callback pyramids, while keeping instruction/memory limits enforced.

**Files to Read**:
- `crates/flash-plugin/src/lib.rs`, `crates/flash-plugin/src/api.rs`, `crates/flash-plugin/src/boundary.rs`
- `crates/flash-core/src/editor/plugin_io.rs`

**Files to Modify**:
- `crates/flash-plugin/src/lib.rs` & `crates/flash-plugin/src/api.rs`
- `plugins/explorer/init.luau`, `plugins/git/init.luau`, `plugins/agent/init.luau` (optional ergonomic cleanup once verified)

**Implementation Details**:
1. Run plugin command/hook invocations inside a `mlua::Thread` (Luau coroutine) stored in `Host`'s suspended-thread table keyed by `IoTicket` / `TimerId` / `ProcJobId`.
2. When a Luau plugin calls `ed:ask_input(...)`, `ed:pick(...)`, `ed:sleep(ms)`, or `ed:run_await(...)`, register the request with `PluginIo` and return `mlua::Result` via `lua_yield` (yielding the ticket ID back to the Rust host).
3. In `Host::resume_due` (still called **after** `WasmHost::pump()`), pop completed answers owned by Luau, reset the per-resume instruction interrupt counter, and resume the matching `mlua::Thread` with the answer value.
4. On `Editor::remove_owner(owner)`, drop all suspended `mlua::Thread` entries belonging to `owner` so unloaded plugins never resume.

---

### Phase 5B: Inline Terminal & GUI Image Previews (`ADR-025`)

**Objective**: Render image files (PNG, JPEG, WebP, SVG) inline inside buffers, picker previews, and virtual blocks across both terminal and GPU frontends.

**Files to Read**:
- `crates/flash-term/src/emit.rs`, `crates/flash-term/src/render.rs`
- `apps/flash-gui/src/gpu.rs`, `apps/flash-gui/src/atlas.rs`
- `crates/flash-session/src/frame.rs` (from Phase 4B)

**Files to Modify**:
- `crates/flash-session/src/frame.rs` (add `ImagePlacement { id, hash, rect, dims }` to `Surface`)
- `crates/flash-term/src/emit.rs` (detect terminal graphics capability: Kitty Graphics Protocol, iTerm2 inline images, Sixel, with Unicode half-block fallback)
- `apps/flash-gui/src/gpu.rs` (decode image off-thread via `image` crate, upload to a bounded LRU `wgpu::Texture` cache, draw quad in `SceneBuilder`)
- `wasm-plugins/pickers` (request image preview when highlighted file has an image extension).

---

### Phase 5C: Live Markdown Boards & Runnable Shell Blocks (`ADR-025`)

**Objective**: Turn plain Markdown files into live operational dashboards ("boards") where fenced shell blocks render as auto-refreshing cards, built cleanly on top of Flash's `rio-vt` terminals, `BlockMap`, and ADR-013 `claim_saves`.

**Files to Read**:
- `crates/flash-core/src/editor/terminal.rs`
- `docs/DECISIONS.md` (ADR-013 `claim_saves` and `owns_terminal`)
- `plugins/cp/runner.luau`

**Files to Create**:
- `plugins/boards/plugin.toml`
- `plugins/boards/init.luau`
- `plugins/boards/parser.luau` (parses Markdown fenced `shell`/`bash`/`sh` blocks with attributes: `every=SECONDS`, `live`, `title=NAME`, `height=LINES`, `span=COLS`, `dir=PATH`)
- `plugins/boards/trust.luau` (content-hash trust ledger stored under `$XDG_STATE_HOME/flash/trusted-boards.json`)

**Security & UX Rules**:
- Never auto-execute commands in a Markdown board file unless the user created it via `:board-new` or explicitly approved its exact command hashes (`y` once, `a` trust file).
- If an external edit (`git pull`, agent edit) alters any command block's hash, mark that card untrusted and display its raw command until the user presses `Enter` to re-approve.
- Render cards in a multi-column grid via `DisplayMap` virtual blocks / pane layout; pressing `Enter` on a card opens its full live output in a float for filtering/copying.

---

## 4. Ready-to-Use Agent Task Prompts

Copy and paste these prompts **one milestone at a time** into your local coding agent (with `rustc 1.89+` and `cargo` available). Do not run dependent phases until the prerequisite phase's verification commands pass.

### Prompt 0 — Performance & Leak Budgets (`ADR-014`)
> Read `AGENTS.md`, `bench/results/README.md`, and `apps/flash/tests/wasm_plugins.rs`. Implement `apps/flash/tests/budgets.rs` as specified in Phase 0 of `flash-architecture-evolution-plan.md`: CPU-time measurements using `rustix::time::clock_gettime(ClockId::ProcessCputimeId)`, `FLASH_BUDGETS=report` table output, and 6 budget tests (cold WASM boot, 1M-line file, 100 MB file, 500 open buffers, 200-round open/edit/undo/split/close leak test, and 20k-line syntax re-highlight). Run `FLASH_BUDGETS=report cargo test --locked -p flash --test budgets --release -- --nocapture`, verify all pass, and record `ADR-014` in `docs/DECISIONS.md`.

### Prompt 1A — Composable `DisplayMap` (`ADR-015`)
> Read `AGENTS.md`, `crates/flash-core/src/document/mod.rs`, `crates/flash-core/src/editor/options.rs`, `crates/flash-term/src/render.rs`, and `crates/flash-wasm/src/lib.rs`. Implement Phase 1A (`crates/flash-core/src/display/{mod,inlay,fold,wrap,block,proptests}.rs`) with `InlayMap -> FoldMap -> TabMap -> WrapMap -> BlockMap`, migrate `soft_wrap` out of `flash-term/src/render.rs` to consume `DisplaySnapshot::visible_rows`, expose additive ABI v2.1 host imports (`inlay_*`, `fold_*`, `block_*`) in `flash-wasm`, `flash-wasm-sdk`, and `flash-plugin`, and ensure `Editor::remove_owner` cleans up all display contributions. Add `proptest` round-trip/monotonicity tests, run `cargo test --locked --workspace` and `./wasm-plugins/build.sh`, verify `budgets` passes, and record `ADR-015` in `docs/DECISIONS.md`.

### Prompt 1B — Durable Anchors, Non-Overlapping Proposals & Cross-File Atomic Undo (`ADR-016`)
> Read `AGENTS.md`, `crates/flash-core/src/editor/propose.rs`, `crates/flash-core/src/document/revision.rs`, and `crates/flash-core/src/document/history.rs`. Implement Phase 1B: add `Anchor` + `Document::resolve_anchor`, add `ProposalMode::{Strict, MapNonOverlapping}` with conflict detection in `propose.rs`, add `UndoGroupId` to `history::Record` plus `Editor::propose_batch` (all-or-nothing across documents) and `Editor::undo_group`/`redo_group`, and reset document dirty state when undo returns to the last saved text. Expose additive imports in `flash-wasm`, `flash-wasm-sdk`, and `flash-plugin`. Write `proptest` suites for disjoint vs. overlapping proposals and cross-file undo, run `cargo test --locked -p flash-core -p flash-wasm -p flash-plugin`, and record `ADR-016` in `docs/DECISIONS.md`.

### Prompt 1C — Per-Split History & Unified Component Keymap Engine (`ADR-017`)
> Read `AGENTS.md`, `crates/flash-core/src/editor/jumps.rs`, `crates/flash-core/src/editor/tiles.rs`, `crates/flash-core/src/editor/keymap.rs`, `crates/flash-core/src/editor/picker.rs`, and `crates/flash-core/src/editor/prompt.rs`. Implement Phase 1C: move `Jumps` and `buffer_mru` to per-`View` storage (cloned on `split`/`vsplit`, diverging independently thereafter), and generalize `Keymap` with `KeyScope::{Editor, Picker, Prompt, Panel, Float}` so pickers and prompts resolve keys through the same owner-scoped `Trie`/`Layer` engine. Keep `Editor::new_minimal` clean, run all workspace tests including `wasm_plugins`, and record `ADR-017` in `docs/DECISIONS.md`.

### Prompt 2 — `MultiBuffer` & Incremental Streaming Pickers (`ADR-018`)
> Read `AGENTS.md`, `crates/flash-core/src/display/mod.rs`, `crates/flash-core/src/editor/propose.rs`, `crates/flash-pick/src/lib.rs`, `crates/flash-core/src/editor/picker.rs`, and `wasm-plugins/pickers`. Implement Phase 2A (`crates/flash-core/src/multibuffer/` with `Anchor`-backed `Excerpt`s and atomic edit routing through `propose_batch`) and Phase 2B (chunked streaming walker + `frizbee` top-K ranking with `PickerSessionId`/`QuerySeq` cancellation and stable selection retention). Add `Alt-a` in `wasm-plugins/pickers` to open all grep matches in a `MultiBuffer`, rebuild WASM with `./wasm-plugins/build.sh`, run all tests and `budgets`, and record `ADR-018` in `docs/DECISIONS.md`.

### Prompt 3A — Unified Tree-sitter + LSP Semantic Tokens, Folding & Linked Editing (`ADR-019`)
> Read `AGENTS.md`, `crates/flash-lsp/src/client.rs`, `crates/flash-syntax/src/lib.rs`, `crates/flash-core/src/editor/lsp.rs`, `crates/flash-core/src/theme.rs`, and `crates/flash-core/src/display/fold.rs`. Implement Phase 3A: add LSP `semanticTokens/full` (+ `full/delta`), `foldingRange`, and `linkedEditingRange` support; map semantic token types/modifiers onto `syntax.<scope>` theme styles layered cleanly over Tree-sitter captures; wire folding commands into `wasm-plugins/helix-mode` and `neovim-mode`. Rebuild WASM plugins, run `cargo test --locked -p flash-lsp -p flash-syntax -p flash-core` and `wasm_plugins`, and record `ADR-019` in `docs/DECISIONS.md`.

### Prompt 3B — Off-Thread `flash-dap` Crate & WASM Debug Plugin (`ADR-020`)
> Read `AGENTS.md`, `crates/flash-lsp/src/framing.rs`, `crates/flash-core/src/marker/mod.rs`, and `apps/flash/src/wasm_sources.rs`. Implement Phase 3B: create `crates/flash-dap` mirroring `flash-lsp`'s off-thread worker model, store breakpoints as `Markers`, expose DAP host imports in `flash-wasm` + `flash-wasm-sdk`, and build `wasm-plugins/dap` (registered in `wasm-plugins/Cargo.toml`, `build.sh`, `wasm_plugins.rs`, and `wasm_sources.rs`). Verify with unit tests (mock DAP adapter over pipes) and `cargo test --locked -p flash --test wasm_plugins --release`, then record `ADR-020` in `docs/DECISIONS.md`.

### Prompt 3C — Unified VCS Layer for Git & Jujutsu (`ADR-021`)
> Read `AGENTS.md`, `plugins/git/init.luau`, `crates/flash-core/src/marker/mod.rs`, and `crates/flash-core/src/display/`. Implement Phase 3C: create `crates/flash-vcs` with auto-detection for `.jj` and `.git`, off-thread diff/blame/status/conflict workers, inline blame via `InlayMap`, inline hunk preview via `BlockMap`, and Jujutsu multi-sided conflict resolution transactions. Wire keybindings in `plugins/git/` (or `plugins/vcs/`), add fixture-based integration tests for both Git and Jujutsu repositories, and record `ADR-021` in `docs/DECISIONS.md`.

### Prompt 4A & 4B — Headless Session Daemon & Semantic Surface-Diff Frames (`ADR-022`)
> Read `AGENTS.md`, `docs/DECISIONS.md` (ADR-011), `apps/flash/src/main.rs`, `apps/flash-gui/src/backend.rs`, `apps/flash-gui/src/ui.rs`, and `crates/flash-term/src/render.rs`. Implement Phase 4A and 4B: create `crates/flash-session` with Unix-socket token authentication, protocol version negotiation, multi-client state (`ClientId`, `Following`/`Independent` layouts, client-local floats), and the `SurfaceDiff` semantic frame protocol (`SurfaceRole`, dirty-row patches, `ProportionalRect` floats, theme-revision patching). Update `apps/flash` and `apps/flash-gui` to attach as clients (preserving `--standalone` for tests), verify 3-client typing in `budgets.rs`, and record `ADR-022` (amending `ADR-011`) in `docs/DECISIONS.md`.

### Prompt 4C — `flash ctl`, `flash mcp`, `flash ssh` & Agent Security (`ADR-023`)
> Read `AGENTS.md`, `docs/reference/out-of-process-extensions.md`, `crates/flash-core/src/editor/plugin_io.rs`, and `crates/flash-session/src/`. Implement Phase 4C: add `ctl.rs`, `mcp.rs`, and `security.rs` (untrusted-content `<untrusted-content>` wrapping, secret/token redaction reusing `SecretValue`, risky-command confirmation gate, revision-checked plan/memory proposals) in `flash-session`, plus `flash ctl`, `flash mcp`, and `flash ssh` subcommands in `apps/flash/src/main.rs`. Add end-to-end socket tests covering auth rejection, secret redaction, `ctl watch` JSONL streaming, and MCP `propose` + `undo_group`. Record `ADR-023` in `docs/DECISIONS.md`.

### Prompt 5 — Luau Coroutines, Inline Image Previews & Live Markdown Boards (`ADR-024`, `ADR-025`)
> Read `AGENTS.md`, `crates/flash-plugin/src/lib.rs`, `crates/flash-term/src/emit.rs`, `apps/flash-gui/src/gpu.rs`, and `docs/DECISIONS.md` (ADR-013). Implement Phase 5A (coroutine yield/resume in `flash-plugin` with instruction-budget resets and owner-scoped teardown), Phase 5B (Kitty/iTerm2/Sixel + `wgpu` texture-cached image previews via `Surface::images`), and Phase 5C (`plugins/boards/` with content-hash trust gating, `every=`/`live`/`title=`/`height=` attributes, and float inspection). Run the full workspace test suite, `./wasm-plugins/build.sh`, and `budgets`, then record `ADR-024` and `ADR-025` in `docs/DECISIONS.md` and update `docs/STATUS.md`.
