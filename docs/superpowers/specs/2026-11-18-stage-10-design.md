# Stage 10 design — an opt-in, Rust-first LSP client

Date: 2026-11-18. From the owner's decisions of 2026-11-18 (quoted as
"owner"); the implementer's calls are marked *(call)*. Scope: PLAN
revision 3, Stage 10, narrowed by the owner to a client for one server,
not an IDE feature set. **Awaiting the owner's approval.**

## Intent

Diagnostics, go to definition, hover, and explicit completion from
rust-analyzer, with typing latency unchanged: the real-pty p99 stays
under 2 ms on the 1 MB fixture with LSP active, and key latency is
measured separately from how long the server takes to answer.

## Goals (owner, in this order)

1. Diagnostics as Stage 8 markers: underlined inline, the message on the
   status line when the cursor is on one.
2. Go to definition.
3. Hover, in a small popup.
4. Explicit completion in the same popup: manual, single cursor,
   accepting it one undoable transaction.

## Non-goals (owner)

Snippets, automatic completion, rename, formatting, code actions,
several servers per language, downloading servers, unversioned
diagnostics (a separate later choice).

## Anti-goals

- LSP transport (processes, framing, JSON) in `flash-core` (owner).
- Any blocking call or JSON work on the main thread's input path;
  per-line UTF-16 conversion happens on the LSP threads (owner).
- A stale reply applied as if current; a stale edit remapped (owner).
- An unbounded queue, or an incremental update silently skipped (owner).
- An executable taken from project-local configuration (owner). Flash
  reads no configuration from the project directory at all; executables
  come only from the built-in defaults and the user's config file.

## Constraints

- rust-analyzer is installed here (`/usr/bin/rust-analyzer`); the owner
  probed it: UTF-8 position encoding when offered, UTF-16 when none is
  advertised, incremental sync either way.
- The rope's UTF-16 metric stays off (DECISIONS 007: 15–37% edit
  penalty on the 1 MB fixture).
- Build MSRV 1.85; no new dependency except what is already in the tree
  *(call: JSON through `serde_json`, already a dependency; LSP messages
  as small hand-written serde structs, not `lsp-types`, to keep the
  surface we parse explicit and bounded)*.

## Approach

**New crate `flash-lsp`** (owner): server processes over stdio, a
reader and a writer thread per server, framing, JSON-RPC, encoding
conversion. It talks to the main loop through the app's existing
request/worker path: the core emits requests, the app hands them to
`flash-lsp`, results come back down the one channel (`Msg::Lsp`) and
into editor methods that check staleness. `flash-core` gains plain data
only, as Stage 9 did for syntax.

Alternatives set aside: transport in the core (owner: no); one server
per buffer (owner: one per server and workspace root); the rope's
UTF-16 metric (owner: no).

## Design

### 10.1 Language, configuration, attachment (core)

- A document's language is already apart from highlighting (Stage 9
  fixes, `Document::language` vs `is_highlighted`): `syntax` off and
  `syntax-max-bytes` never affect LSP (owner). *Save-as* re-detects the
  language unless it was set with `:language`; a change of language or
  of path detaches the document from its old server and attaches it to
  the new one, if any (owner).
- Configuration (Helix's useful parts, owner):
  ```toml
  [options]
  lsp = true                      # off by default (owner: opt-in)

  [language-server.rust-analyzer] # in the defaults; the user may override
  command = "rust-analyzer"
  args = []
  roots = ["Cargo.toml"]          # root markers

  [languages.rust]
  language-servers = ["rust-analyzer"]
  ```
  *(call)* The defaults define rust-analyzer and associate it with
  Rust; nothing starts until the user's config sets `lsp = true`. The
  user can change `command`, `args` and `roots`. Server definitions
  from any source other than the defaults and the user's config file
  are refused (there is no other source today; the rule is written down
  so one is never added).
- Workspace root *(call)*: the outermost ancestor directory of the file
  that contains a root marker, stopping below `$HOME`; else the file's
  directory. Outermost because a Cargo workspace has a `Cargo.toml` per
  member and rust-analyzer wants the workspace root. Resolved on the LSP
  side (it reads the file system), not on the main thread.
- One process per (server, root) (owner).

### 10.2 Synchronisation from committed change sets (core + flash-lsp)

- Each commit of an attached document (edits, undo, redo, history jumps)
  appends `(revision, text before: O(1) snapshot, change set)` to the
  document's pending LSP changes (one snapshot shared with syntax). At
  most 256 pending; past that the next sync is a full-text resync
  (owner: resync rather than skip).
- `take_requests` turns them into `Request::LspSync`. The writer thread
  converts each change to `contentChanges` **in descending order of
  position, every range in the text before the change** (owner: LSP
  applies changes in array order; ascending ranges in Flash's original
  coordinates would be wrong after the first). Positions: UTF-8 → line
  and byte column directly; UTF-16 → the line's prefix counted in UTF-16
  units, from the snapshot, on the writer thread.
- Version = the document's revision. The worker keeps the latest synced
  snapshot per document, to convert the server's positions back to
  bytes.
- A full outbound queue (bounded, *(call)* 1,024 messages) does not drop
  a sync: the document is marked for resync, and the next sync sends its
  current text whole (owner).

### 10.3 Diagnostics (core)

- Accepted only for the current server session and only when their
  `version` equals the document's current revision (owner); without a
  version they are dropped in v1 (owner: unversioned compatibility is a
  separate choice).
- The reader thread keeps only the latest batch per document
  (latest-wins) and caps a batch *(call: 10,000 diagnostics)*; the main
  loop takes batches when woken (owner: bounded batches).
- Installed as markers in namespace `lsp.<server>`, replacing that
  document's previous ones: start `After`, end `Before`, `Invalidate`,
  decorated `diagnostic.error|warning|info|hint` (theme defaults:
  underline, colored). The status line shows the message of the
  diagnostic under the primary cursor when no other message is shown.

### 10.4 Definition, hover, completion, the popup

- Keys *(call, in `default-config.toml`)*: normal `g d` definition,
  `space k` hover; insert `C-space` completion. All rebindable.
- Every request carries (server session, document, revision, view, the
  primary cursor). A reply is dropped unless the session and revision
  still match; hover and completion are also dropped, or dismissed if
  shown, when the view loses focus, the cursor moves, or the text
  changes (owner). Stale edits are never remapped (owner). Requests
  time out after *(call)* 10 s.
- Definition: a target in an open document moves the cursor there;
  otherwise the file opens through the I/O worker and the cursor moves
  once it is loaded (one line converted then).
- One popup component in the renderer's grid (an overlay, PLAN 2.9):
  hover's text (Markdown shown as plain text), or completion's list with
  a selected item. While completion is open, a `[keys.completion]`
  layer resolves first *(call: up/down and C-n/C-p select, tab/enter
  accept, esc dismisses; any other key closes it and acts as usual)*.
- Completion: refused with a message for several cursors (owner); the
  accepted item replaces its `textEdit` range (or the word before the
  cursor) as one transaction with checkpoints on both sides, so one undo
  removes it (owner). The client advertises no snippet support.

### 10.5 Server lifecycle (flash-lsp)

- Initialize with position encodings `["utf-8", "utf-16"]`; use what the
  server picks (none → UTF-16). Incremental sync if offered, else full.
- Crash: restart with backoff *(call: 1, 2, 4 … 30 s; give up after 5
  crashes in 3 minutes, with a message)*; a restart is a new session,
  documents are reopened with their full text, and replies from the old
  session are dropped.
- Hang: requests time out; quitting sends `shutdown` and `exit` and
  kills the process after 1 s.
- Messages over *(call)* 64 MiB are a protocol error (the server is
  restarted).

## Tests and release gate (owner)

- A real rust-analyzer smoke test: open a crate with a type error, see
  the diagnostic marker; definition and hover answer. Skipped with a
  message when `rust-analyzer` is not installed.
- A deterministic fake server (a binary in `flash-lsp`) that floods
  diagnostics, answers late, hangs, sends unversioned diagnostics, and
  crashes on command; tests that the main loop stays responsive and
  bounded through each.
- Multi-cursor sync: the server's view of the text (the fake server
  applies the changes it receives) equals Flash's after random
  multi-cursor edits, undo and redo, in both encodings.
- Stale replies: every rule above, one test each.
- Real-pty p99 under 2 ms on the 1 MB fixture with LSP active (real
  rust-analyzer, and the fake server flooding); server answer times
  logged and reported separately.

## Subtasks

1. Save-as re-detection; LSP configuration, attachment and the pending
   change log in the core.
2. `flash-lsp`: processes, framing, JSON-RPC, initialize/shutdown,
   encodings, descending-order sync, bounded queues, resync, restart,
   timeouts; the fake server.
3. Diagnostics: markers, scopes, the status line, version matching.
4. The popup; definition, hover, completion.
5. App wiring; the rust-analyzer smoke test; fake-server flood and hang
   tests through the app; pty latency; report.

## Open for the owner

- The calls marked above, chiefly: `lsp = true` as the switch with
  rust-analyzer defined in the defaults; the outermost-root rule; the
  key choices (`g d`, `space k`, `C-space`).
