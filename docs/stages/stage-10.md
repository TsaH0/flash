# Stage 10 — LSP client

Status: **review findings fixed; awaiting owner approval.** The owner's
review (2026-11-19, section G.2) held approval on a reproduced sync
blocker and four more findings; all are fixed with tests, and the claims
it questioned are corrected below. Branch `stage-10`, from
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
| Lifecycle: encodings negotiated, `initialize` validated, a start deadline, restart with backoff as a new session (the editor told at once), timeouts with cancellation, shutdown kills after 1 s, 64 MiB message cap | Done (transport tests against the fake server; pty test for a hung server at quit) |
| Backpressure: the main thread never blocks; a full writer never leaves a document out of sync | Done after review G.2 #1 and #3 (DECISIONS 061 amended) |
| Accept: real-pty p99 under 2 ms on the 1 MB fixture with LSP active; server answer times logged apart, by outcome | Done: p99 0.26–0.30 ms with the fake server flooding, 0.29–0.36 ms with rust-analyzer (section F) |
| rust-analyzer smoke test (skipped without it) | Done and run here: diagnostic, hover, definition, and completion after a pause (accepted and saved) through a pty |
| Real-server acceptance on a normal project | Done (ignored measurement, run here): this workspace, hover 0–1 ms, definition 0–2 ms, completion 5–76 ms |

## B. Commits

| Commit | Subtask |
|---|---|
| `1e18f15` (on `stage-9`) | Design |
| `5ec0af9` | Plan |
| `c5c1eb5` | 10.1 Configuration, attachment, and the change log in the core |
| `aad774f` | 10.2 `flash-lsp`: processes, framing, JSON-RPC, encodings, sync; the fake server |
| `b80de52` | 10.3 Diagnostics as markers, on the status line |
| `60828d3` | 10.4 Definition, hover, completion, and the popup |
| `49052aa` | 10.5 App wiring, relative-path fix, pty tests, latency, report |
| `9ba6511` | Review: no let-chains (the 1.85 build minimum) |
| `948efde` | Review: the LSP worker owns backpressure and session state |
| `a766717` | Review: completion filtered by the typed word; completion-after-pause tests |
| `c7fa2ed` | Review: answer times by outcome; real rust-analyzer measurements |
| (this commit) | Review: report, decisions, status |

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

The main thread never blocks on a server (review G.2 #3): requests go
into an inbox under one short lock. A document's syncs merge into one
slot (consecutive incremental ones up to 256 commits, else whole text),
so a sync is never refused or lost; attach, detach and calls keep their
order, and a document's sync is applied before a call for it. Only a
call can be refused (`Handled::Busy`), past 1,024 waiting. The manager
owns recovery (review G.2 #1): each document is `Closed`, `At(revision)`
or `Behind` with its server's current session, and anything that did not
fit the server's writer is sent again from the newest snapshot by a
20 ms retry, with no further edit. Diagnostics go through a latest-wins
slot per document, so a flood wakes the main loop a few times and fills
no queue.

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
change that did not fit the writer: the whole text is sent instead, as
soon as it fits. An update is never skipped, and the server's state is
tracked apart from the editor's newest revision, so "not open" and "open
but behind" are different states.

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

Cancellation is a separate job from validation (review G.2): the
transport cancels the calls a new one replaces (`$/cancelRequest`; they
are never answered) and a call that times out (answered
`ReplyBody::TimedOut`). A call is sent only when its document's sync to
that revision is already in the same writer queue; otherwise it fails
("catching up"). When a session ends (a crash, a start that timed out),
the transport says so per open document (`LspEvent::Stopped`) and the
editor ends it at once (`Editor::lsp_stopped`: replies stale,
diagnostics cleared) rather than at the restart.
`Editor::lsp_reply_outcome` says what became of each reply (used,
empty, stale, failed, timed out), which the app logs apart.

### C.4 Diagnostics (DECISIONS 063)

A batch is installed only for the document's current session and
revision (unversioned ones are dropped in the transport). It replaces the
previous batch as markers in the built-in `lsp` namespace: start `After`,
end `Before`, `Invalidate`, decorated `diagnostic.<severity>`, at most
10,000. A batch with a range off a char boundary is refused whole. A new
session, the session's end, or a detach clears them. The status line shows the first line of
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
the list and acts as usual. The list holds the items matching the word
before the cursor (`lsp::matching`: exact-case prefix, any-case prefix,
then the word's letters in order; the server's `sortText` order within
each; review follow-up G.2 #6), matched in the transport before its
500-item cap and again in the editor. Accepting replaces the item's edit
range (or the word before the cursor), checked against the text, as its
own undo step.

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

After the owner's review (G.2): `flash-lsp` against the fake server
7 more (writer overflow recovers without another edit; refused
`initialize`; a start that never answers; sync None; a replaced call
cancelled and unanswered; a crash ends the session before the restart;
stopping a slow server does not hold up another); core 3 (session end,
reply outcomes, completion matching), one Stage 10 core test removed
with the API it covered (`Editor::lsp_resync`); app 1 rewritten
(`LspTimes` by outcome); pty 1 more and one extended (completion after a
pause through the fake server, and through rust-analyzer: accepted and
saved); 2 ignored rust-analyzer measurements (`flash-lsp/tests/real.rs`).

Mutation checks on the review fixes: removing the retry fails the
overflow test, and putting the stop back on the manager thread fails the
slow-server test. Both survived the first version of their tests, which
were rewritten. The overflow test's edits had ended after the stall, so
later syncs carried the text. The slow-server test closed a view, which
leaves the document open. Each now asserts what it needs: the edits end
during the stall, and the document is closed. The overflow test failed
on the code the owner reviewed (`49052aa`), as the owner's probe did.

Workspace: 623 passed, 0 failed, 4 ignored (the pty and rust-analyzer
measurements).

## E. Commands run

On the final tree (after the review fixes):

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace --no-fail-fast`: 623 passed, 0 failed, 4 ignored.
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --lib`: 482 of 482 (71 s).
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-lsp`: 29 of 29 (the 2 real-server measurements ignored).
- `cargo +1.90.0 build --offline --workspace --all-targets`: builds.
- **Not run: a 1.85 build.** No 1.85 toolchain is installed, and the sandbox cannot write `~/.rustup`. The first version of this report cited clippy's `incompatible_msrv` lint as evidence for 1.85. That was wrong: the lint checks library APIs, not syntax. Three `if let … && …` chains (stable in 1.88) were in the tree, two of them from Stage 9. They are nested `if`s now (`9ba6511`), but no compiler has checked the 1.85 claim.
- `FLASH_PTY_LSP={none,fake} FLASH_PTY_EXT=rs cargo test --offline --release -p flash --test pty interactive_latency -- --ignored`, three times each, alternating (`fake` with `FLASH_PTY_ANSWER_S=2`); then `FLASH_PTY_LSP=rust-analyzer FLASH_PTY_SETTLE_S=30 FLASH_PTY_ANSWER_S=60` twice.
- `cargo test --offline --release -p flash-lsp --test real -- --ignored --nocapture`.

## F. Benchmarks

Machine: 13th Gen Intel Core i7-1355U, release, same day. Results:
`bench/results/stage-10-interactive.jsonl` (each run's key line, then
its `"source":"lsp"` line) and `stage-10-lsp-real.jsonl`.

**Interactive, real pty** (the 1 MB fixture as valid Rust: the same
25,000 lines inside `fn main`; 80×24; 500 keys 5 ms apart in insert
mode; with a server, a completion asked every 25 keys, then a 1 s pause
and one more completion with time for its answer). Key latency in µs;
what became of the 21 completions, by the editor's outcome:

| server | key total p50 / p99 / max | diagnostics batches | completions |
|---|---|---|---|
| none (3 runs) | 81 / 203 / 233; 111 / 212 / 311; 136 / 223 / 337 | — | — |
| fake, 100 batches per change (3 runs) | 165 / 294 / 838; 168 / 299 / 569; 168 / 261 / 826 | 2,738; 2,465; 2,545 | 21 of 21 used: p50 0.6 ms, max 1.5–1.8 ms |
| rust-analyzer, 30 s to index, 60 s for the last answer (2 runs) | 176 / 290 / 307; 194 / 357 / 372 | 933; 855 | none used: 10 and 9 replaced (cancelled), 10 and 11 answered stale (the cursor had moved), the one after the pause timed out (10 s) |

Every key stays far inside the 2 ms target, with a server flooding
diagnostics or analysing the file.

**What rust-analyzer does with this fixture** (review G.2 #6; the client
against rust-analyzer directly, 120 s timeout, `real.rs`):

| case | warm-up (first hover) | hover, 3 calls | definition | completion |
|---|---|---|---|---|
| a normal project: this workspace, `flash-core/src/lsp/mod.rs` (13 KB) | 5.6 s | 1, 0, 1 ms | 2, 0, 0 ms | 76, 7, 5 ms (`Revision` offered) |
| the 1 MB fixture, untouched | 8.2 s | 31.7 s, 101 s, 48.6 s; then rust-analyzer exited | not answered (restarting) | not answered (restarting) |

The first report said the missing answers on the 1 MB file were "a
property of the fixture, not of the client". The evidence then didn't
support that: the run never paused, so it couldn't show whether a
completion could be answered at all. It now can. With no edits at all,
rust-analyzer takes 30–100 s per hover on a 25,000-statement function,
and then its process exits. The same client on a normal project gets
answers in milliseconds. The large-file behaviour is rust-analyzer's own
on this file; on such a file the editor's 10 s timeout fires first.

The p50 with a server is higher than without (about 165 against
100 µs), consistent with the Stage 9 observation that a busy worker
changes the CPU's power states. That comparison is confounded and is
not a measured cost per key.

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

### G.2 Owner's review (2026-11-19, of `49052aa`)

The owner held approval: one reproduced blocker, four more findings, and
a challenge to how the benchmark was read. Every finding was checked
against the code before changing it, and each holds.

| # | Severity | Finding | Resolution |
|---|---|---|---|
| 1 | Blocker | A `didChange` that did not fit the writer's queue set the document's server revision to "none", which also meant "not open", and every later sync returned early on it. The server kept stale text for good, and every call failed as stale. The owner reproduced it, and so did `a_full_writer_queue_recovers_without_another_edit` before the fix. | `948efde`: the manager tracks `Closed`, `At(revision)` and `Behind` per document, apart from the editor's newest revision. What did not fit is resent from the newest snapshot by a 20 ms retry, with no further edit. A call is sent only behind its revision's sync in the same writer queue. |
| 2 | High | A server that refused `initialize` was reported as started (missing capabilities read as defaults). A server that never answered left Flash "starting" for good. | `948efde`: an error, or an answer without capabilities, is "initialization failed", and the server is stopped and not restarted. `start_timeout` (30 s) stops and restarts a silent one as a crash. |
| 3 | High | Attach and detach used a blocking `send` on the UI thread, and the manager waited (up to 1 s) for a server to stop when its last document closed, holding up every other server. | `948efde`: an inbox under one short lock, never blocking. Syncs merge per document, and only calls can be refused. Stops run on their own threads (joined at shutdown). |
| 4 | High | The 1.85 build promise was broken by `if let … && …` (stable in 1.88), and the clippy lint I cited does not check syntax. | `9ba6511`: all three chains (two from Stage 9) are nested `if`s. A 1.85 compile is still not run here (section E). |
| 5 | Medium | `textDocumentSync` was reduced to a bool, so a server asking for None got whole texts. | `948efde`: None, Full and Incremental, plus `openClose` (object form: a missing `change` is None, a missing `openClose` false). None sends no `didChange`. |
| 6 | (benchmark) | The 1 MB run never paused. Superseded requests weren't cancelled on the server. Replies were timed before anyone knew whether they were usable. "The fixture, not the client" claimed more than the evidence showed. | `948efde`, `c7fa2ed`: replaced and timed-out calls are cancelled (`$/cancelRequest`). Replies are logged by outcome. The run pauses and asks once more, and `real.rs` measures rust-analyzer directly (section F). Adding the completion-after-pause test against rust-analyzer found a client bug the review had not named. Flash showed the server's unfiltered candidates (`self::` first after `matc`), so Tab would insert the wrong item. Fixed in `a766717` (C.5). |

Kept, as the owner advised: the transport-free core, the single
diagnostic namespace, and the descending-order incremental edits.
