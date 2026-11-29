# Stage 13c-3 — Editor data and marker flags

Status: **done** (2026-11-29), with `invisible` designed but not built.
Built on the owner's instruction to carry on without stopping at each
gate; this report is for review afterwards. Branch `stage-13c`. How it
was built: DECISIONS 160. This closes Stage 13c.

## Commits

| Part | Commit | What |
|---|---|---|
| D8 | `3344c46` | `ed:diagnostics`, `ed:syntax_node` |
| D8 | `bf09506` | `ed:symbols`, `ed:lsp_request` |
| D9 | `804de36` | Read-only marks |

## What was built

- **`ed:diagnostics(v)`** returns `{line, col, end_line, end_col, start,
  end, severity, message}`.
  - It is read at once from the diagnostic markers, so the values are
    mapped through the edits made since the server's batch.
  - Lines and byte columns count from 0. At most 10,000.
- **`ed:syntax_node(v, offset)`**, in a task, returns `{kind, start, end,
  parent}` up to the root, or nil without a tree.
  - The tree lives on the syntax worker, so this is a worker query: a new
    object-query kind, `ObjectKind::Node`. Its answer goes to the
    plugin's ticket, not to the text-object commands.
  - At most 64 nodes deep.
- **`ed:symbols(v)`** and **`ed:lsp_request(v, method, params?, {at?})`**,
  in a task.
  - **Answers:** symbols come as `{name, kind, container?, line,
    character, start?, end?}`. A request's result comes as JSON values.
    On any failure (no server, a timeout, the server's error, a full
    queue), both return nil and the reason.
  - **Outside the editor's own calls:** the editor keeps one call at a
    time (hover, completion, …), and each new one cancels the last. A
    plugin's call neither cancels those nor is cancelled by them, in the
    editor or in the client.
  - **Filled in:** the client adds `textDocument` to a request's
    `params`, and `position` from `at` in the server's encoding.
- **Read-only marks:** `ed:mark(v, ranges, scope, {read_only = true})`.
  - A commit that deletes text inside such a range, or inserts strictly
    inside it, is refused whole ("that text is read-only"). This applies
    to edits, undo and redo.
  - Typing at either end goes in.
  - The owner plugin's `set_text` is not a commit, and still replaces
    its buffer.
  - A document without read-only marks pays one emptiness check per
    commit.

## Where it differs from the plan or the spec

- **Diagnostics have no `source`.** The language-server layer keeps only
  the severity and message of a diagnostic. Adding the source means
  changing the client and the batch type; it is a deferred minor.
- **`ed:syntax_node` waits in a task.** The plan listed it among the
  reads as if it were immediate, but the core has no tree to read.
- **`ed:symbols` is its own call kind (`PluginSymbols`), not the
  editor's `DocumentSymbols`.** The client treats the editor's calls as
  one at a time: a plugin asking for symbols would otherwise have
  cancelled the user's hover, or been cancelled by it.
- **`invisible` is not built** (as the plan allowed). The design is
  below. It changes the layout's hot path, so it goes with the
  performance stage, where it can be measured.

## `invisible`: the design for later

- **Where:** the layout (`layout.rs`) gets one question per line it lays
  out: the invisible ranges on that line, from the marker store, found
  through the line's byte range (the renderer already finds decorations
  this way). It skips their bytes: they take no cells, and a cursor
  never stops inside them.
- **Cost:** a line with no invisible range pays one O(1) check. To keep
  that true, the store keeps a count of invisible markers, as it does
  for signs.
- **Long lines:** each long-line mark records how far it read, and
  still does. An invisible range changed on a line drops that line's
  marks, as an edit there does.
- **Cursor motion** (`Columns`) uses the same skipping, so `j`/`k` and
  column goals agree with what is drawn.
- **Selections** may still cover invisible text. An edit there goes in
  (it is not read-only), and the range collapses as any marker does.
- **The test to pass first:** the standing key-latency benchmark is
  within noise with no invisible marker. With one fold of 10,000 lines,
  scrolling across it costs one row.

## Verification

- `cargo test --workspace --locked --no-fail-fast` (with
  `rust_analyzer_diagnostics_hover_and_definition` skipped: no
  rust-analyzer here): 1,662 passed, 2 failed, 5 ignored. The two
  failures (`save_…_read_only_directory…`) fail at the parent commit
  too: the tests run as root.
- clippy (`-D warnings`) and fmt: clean.
- New tests:
  - **diagnostics:** read through Luau, and moved by an edit;
  - **syntax nodes:** the worker's chain for a Rust offset, and none for
    a plain document (flash-syntax); Luau end to end with the worker
    played (app);
  - **language-server calls:**
    - a plugin's call is answered to its ticket while the editor's hover
      is still awaited, and timeout, busy and no-server answers come too
      (core);
    - params are filled in, and neither call cancels the other (client
      against the fake server, which now echoes `flash/echo`);
    - symbols, a request and a failure through Luau;
  - **read-only:** inside, across an end, all, at each end, after, and
    after removal (store); typing refused with the message, at the end
    allowed, a delete across refused (Luau).

## Deferred minors

- A diagnostic's `source` and code.
- `ed:symbols` returns symbols flattened, without their nesting. Each
  has `container`, the name of the symbol it is in.
- A request's result keeps the server's positions (lines, and
  characters in its encoding); only `ed:symbols` gives byte offsets.
- A read-only range refuses a whole edit that touches it. A multi-cursor
  edit with one cursor inside is refused for every cursor.
