# Stage 10 — LSP client

Status: **complete; awaiting owner approval.** No independent review has
run yet (section G holds the implementer's). Branch `stage-10`, from
`stage-9` at `1e18f15`. Design:
`docs/superpowers/specs/2026-11-18-stage-10-design.md` (approved
2026-11-18); plan: `docs/superpowers/plans/2026-11-18-stage-10-lsp.md`.

## A. Status

| Requirement (design, owner goals in order) | State |
|---|---|
| Opt-in: nothing starts unless a config sets `lsp = true`; rust-analyzer defined in the defaults; executables only from the defaults and the user's config | Done (`OptionId::LSP`, `[language-server.<name>]`, `[languages.<name>]`; Flash reads no project configuration) |
| Transport off the main thread: processes, framing, JSON-RPC, encodings, sync in their own crate; `flash-core` stays transport-free | Done (`flash-lsp`; DECISIONS 061) |
| Sync: one change per commit (edits, undo, redo, history jumps), sent last first, each range in the text before it; bounded log and queues, never a skipped update | Done (256 pending commits, 1,024 queued messages, else a full resync; property test with a fake server applying what it receives) |
| 1. Diagnostics as markers, underlined; the message on the status line at the cursor | Done (`Editor::lsp_diagnostics`, `Editor::diagnostic_at`; DECISIONS 063) |
| 2. Go to definition | Done (`g d`; open documents now, other files once loaded) |
| 3. Hover, in a small popup | Done (`space k`; `ui.popup`) |
| 4. Explicit completion: manual, single cursor, one undoable transaction | Done (`C-space`; `[keys.completion]` layer) |
| Stale replies dropped, never remapped: session, revision; hover and completion also view focus and cursor | Done, one test per rule (DECISIONS 062) |
| Lifecycle: encodings negotiated, restart with backoff as a new session, timeouts, shutdown kills after 1 s, 64 MiB message cap | Done (transport tests against the fake server; pty test for a hung server at quit) |
| Accept: real-pty p99 under 2 ms on the 1 MB fixture with LSP active; server answer times logged apart | Done: p99 0.24–0.28 ms with the fake server flooding, 0.31–0.32 ms with rust-analyzer (section F) |
| rust-analyzer smoke test (skipped without it) | Done and run here: diagnostic, hover and definition through a pty |

## B. Commits

| Commit | Subtask |
|---|---|
| `1e18f15` (on `stage-9`) | Design |
| `5ec0af9` | Plan |
| `c5c1eb5` | 10.1 Configuration, attachment, and the change log in the core |
| `aad774f` | 10.2 `flash-lsp`: processes, framing, JSON-RPC, encodings, sync; the fake server |
| `b80de52` | 10.3 Diagnostics as markers, on the status line |
| `60828d3` | 10.4 Definition, hover, completion, and the popup |
| (this commit) | 10.5 App wiring, relative-path fix, pty tests, latency, report |

No new dependency: `flash-lsp` uses `serde_json` (already in the tree)
and std processes and threads.

## C. Design

### C.1 Shape (DECISIONS 061)

```text
commit (main) ── Change {revision, text before, change set} in the document's log
     │
take_requests ── LspAttach / LspSync {Incremental(changes) | Full} / LspDetach / LspCall
     │                                   │
main loop ── Lsp::handle (try_send) ──> manager thread: roots, processes, per-line
     ^                                   encoding, contentChanges last first,
     │                                   reply matching, timeouts, restarts
     │                                   reader/writer threads per process
     └── Msg::Lsp(Attached | DiagnosticsReady | Reply | Resync | Status)
editor: lsp_attached / lsp_diagnostics / lsp_reply / lsp_resync — drops anything stale
renderer: diagnostic markers, the status line, the popup
```

The main thread never blocks on a server: syncs and calls use
`try_send`, and a full queue makes the document's next sync whole
(`Handled::Full` → `Editor::lsp_resync`). Diagnostics go through a
latest-wins slot per document, so a flood wakes the main loop a few
times and fills no queue.

### C.2 Sync (algorithm)

*Problem.* A server applies `contentChanges` one after another. A change
set's edits are positions in the text before it, and several cursors
give several edits per commit.

*Method.* Each commit records its `Change` (the new revision, an O(1)
snapshot of the text before, the change set). The manager turns it into
one `contentChange` per edit in *descending* position order, each range
converted against the text before the change, on the LSP thread, one
line at a time (UTF-8 preferred, UTF-16 otherwise).

*Why it is correct.* Applying the edits last first, an edit's range is
never moved by the ones already applied (they all lie after it), so
every range in the before-text is still the right range when it is
applied. Checked by a property test (`sync.rs`, random texts with CRLF,
astral and wide characters, up to 12 edits, both encodings, 4,096 and
100,000 cases) and end to end: the fake server applies what it receives
and its text equals Flash's after random multi-cursor edits, undo and
redo (`fake.rs`).

*Bounds.* More than 256 commits before a sync, a gap in versions, or a
full queue: the whole text is sent instead. An update is never skipped.

### C.3 Staleness (DECISIONS 062)

Every call carries an editor-wide id, the document, its revision, the
view, and the primary cursor; one call is outstanding and a new one
replaces it. The document's pending sync is queued before the call, so
the server has the call's revision first. A reply is used only if it
answers the outstanding call, comes from the call's session, that session
is still the document's, and the document is still at the call's
revision. Hover and completion also need the call's view focused and its
primary cursor unmoved. Nothing is remapped. The popup is shown only
while the same holds (`Editor::popup` checks focus, revision and cursor
every time), so an edit, a motion or a focus change hides it at once.

### C.4 Diagnostics (DECISIONS 063)

A batch is installed only for the document's current session and
revision (unversioned ones are dropped in the transport). It replaces the
previous batch as markers in the built-in `lsp` namespace: start `After`,
end `Before`, `Invalidate`, decorated `diagnostic.<severity>`, at most
10,000. A batch with a range off a char boundary is refused whole. A new
session or a detach clears them. The status line shows the first line of
the diagnostic under the primary cursor when no other message is shown.

### C.5 Definition, the popup, completion

Definition into an open document moves the cursor there (the server's
offset if its revision is current, else the line converted); into
another file, the file is opened on the I/O worker and the cursor moves
once it loads (`lsp::offset_of_position`: one line, UTF-16 units or
bytes, clamped to the line's content, rounded down inside a char).

The popup is drawn over the text in `ui.popup` (reversed by default;
the selected item `ui.popup.selected`, bold and not reversed): below the
cursor's row if it fits, else on the side with more room, moved left to
stay on screen, at most 10 rows by 80 columns, the selected item kept in
view. Hover text is shown as written and dismissed by the next key,
which then acts as usual. While completion is open its key layer
(`ModeId::COMPLETION`) resolves first; any key it does not bind closes
the list and acts as usual. Accepting replaces the item's edit range (or
the word before the cursor), checked against the text, as its own undo
step.

## D. Tests

New: core 40 (`editor/lsp_tests.rs` 18, `editor/lsp_calls_tests.rs` 19,
`lsp/tests.rs` 3); `flash-lsp` 12 unit tests (framing, encodings, sync
with one property test, roots) and 10 against the fake server; renderer
4; app 1 (`LspTimes`); pty 3 (`a_server_flooding_diagnostics_does_not_hold_up_typing`,
`quitting_with_a_hung_server_exits_promptly`,
`rust_analyzer_diagnostics_hover_and_definition`).

Mutation checks on the reply rules (Task 4): removing the focus and
cursor check fails two tests; not queueing the sync before a call fails
`g_d_syncs_then_requests_definition_at_the_cursor`; removing the
revision check fails `a_reply_after_the_text_changed_is_dropped`. Two
mutants survived at first:
- Removing the document's current-session check passed, because the
  test's first reply had consumed the pending call. The test now uses
  two independent calls, and removing either session check fails it.
- Removing the checkpoint before accepting a completion passed. That is
  not a test gap: `Editor::commit` already makes its own undo step.

Two Stage 8 marker tests used `"lsp"` and `"diagnostic.error"` as
example plugin names, and both are built-in now. They were renamed to
`"spell"` and `"spell.typo"` with the same assertions.

The smoke test's hover check first looked for `str` in the output, which
the type error's message on the status line also contains. It now hovers
`helper`, whose hover names the crate (`smoke`), which nothing else on
the screen does.

Workspace: 613 passed, 0 failed, 2 ignored (the pty measurements).

## E. Commands run

On the final tree:

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace --no-fail-fast`: 613 passed, 0 failed, 2 ignored.
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --lib`: 480 of 480 (71 s).
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-lsp`: 22 of 22; the sync property test also at 100,000 cases (0.70 s).
- `cargo +1.90.0 build --offline --workspace`: builds. No 1.85 toolchain is installed; clippy's `incompatible_msrv` lint (reading `rust-version = "1.85"`) passes, and the newest std APIs used are `Option::take_if` (1.80), `Option::is_none_or` (1.82), and `std::path::absolute` (1.79).
- `FLASH_PTY_LSP={none,fake} FLASH_PTY_EXT=rs cargo test --offline --release -p flash --test pty interactive_latency -- --ignored`, three times each, alternating; then `FLASH_PTY_LSP=rust-analyzer FLASH_PTY_SETTLE_S=30` twice.

## F. Benchmarks

Machine: 13th Gen Intel Core i7-1355U, release, same day. Results:
`bench/results/stage-10-interactive.jsonl` (each run's key line, then
its `"source":"lsp"` line).

**Interactive, real pty** (the 1 MB fixture as valid Rust: the same
25,000 lines inside `fn main`; 80×24; 500 keys 5 ms apart in insert
mode; with a server, a completion asked every 25 keys), µs:

| server | key total p50 / p99 / max | diagnostics batches taken | completion answers (queue → reply) |
|---|---|---|---|
| none (3 runs) | 94 / 225 / 267; 128 / 214 / 278; 81 / 236 / 315 | — | — |
| fake, 100 batches per change (3 runs) | 165 / 266 / 352; 161 / 283 / 342; 166 / 242 / 295 | 2,351; 2,724; 2,354 | 20 of 20: p50 0.50–0.68 ms, max 0.62–0.80 ms |
| rust-analyzer, 30 s to index first (2 runs) | 180 / 317 / 381; 174 / 310 / 503 | 817; 1,089 | 0 of 20 within the run |

Every key stays far inside the 2 ms target with a server attached,
flooding or analysing. rust-analyzer published diagnostics throughout
but answered none of the completions within the ~3 s of typing: each key
(5 ms apart) changes the 25,000-line function it is analysing, so the
completions queue behind analysis until the run ends. On a small crate
it answers hover and definition within a few seconds of starting (the
smoke test runs in 6.8 s, server start included). The answers are logged
apart from key latency, as the design asks; their absence here is a
property of the fixture, not of the client. The p50 with a server is
higher than without (about 165 against 100 µs), consistent with the
Stage 9 observation that a busy worker changes the CPU's power states.
That comparison is confounded the same way and is not a measured cost
per key: the commit stage p99 is 25–30 µs in every mode.

An earlier set on the original fixture (top-level `let` lines, not valid
Rust) gave the same key latencies (p99 241–298 µs in all modes);
rust-analyzer published nothing in that time. That set is not kept.

## G. Review

### G.1 Implementer's review of the Stage 10 diff

| # | Severity | Finding | Resolution |
|---|---|---|---|
| 1 | Major | A file named relative to the working directory (`flash main.rs`, `flash src/main.rs`) got a workspace root of `""` or `src`: ancestors were walked from the relative path, never above the working directory, and a root of `""` cannot be a server's working directory. | Fixed in 10.5: `workspace_root` and `file_uri` make the path absolute first (`std::path::absolute`, no file system access); `a_relative_path_is_resolved_from_the_working_directory` failed first. |
| 2 | Minor | The completion layer's `Step::Pending` would drop a pending sequence of the view's mode (`Keymap::feed` in another mode forgets it). | The layer applies only when nothing is pending or the pending sequence is the layer's own (`Keymap::pending_mode`); otherwise the list closes and the sequence goes on. |
| 3 | Minor | A status message ("rust-analyzer: started", an error) hides the diagnostic at the cursor until a key replaces it. | Kept: the design's rule ("when no other message is shown"); motions clear messages. |
| 4 | Note | One `lsp` marker namespace instead of the design's `lsp.<server>`. | A document has at most one server (several per language is a non-goal), so the split carried nothing (DECISIONS 063). |
| 5 | Note | Hover text with tabs or other control characters shows them as U+FFFD (the status-line text rules). | Deferred: rust-analyzer's hovers have none in practice. |
| 6 | Note | A definition into a file Flash has open under another spelling of its path, and not attached to a server, opens a second copy (the core compares paths without the file system). | Deferred: attached documents are matched by URI in the transport, which resolves relative paths. |
| 7 | Note | `ModeId::COMPLETION` registers a `cursor-shape-completion` option that has no effect (the input mode stays the view's). | Kept: the layer must be a registered mode for `[keys.completion]`; documented on the constant. |
| 8 | Note | Through the app, the pty tests cover a flood and a hung server at quit; late answers, crashes and restarts are tested against the transport only (`fake.rs`), with the editor's stale-reply rules tested in the core. | Deferred: an app-level crash test needs a way to observe a restart from the screen. |
| 9 | Note | Quitting waits for servers up to 2 s (a hung one is killed after 1 s), after the terminal is restored. | Measured: under 4 s in `quitting_with_a_hung_server_exits_promptly`. |

### G.2 Independent review

Not run. The owner decides whether to ask for one, as for Stages 8 and 9.
