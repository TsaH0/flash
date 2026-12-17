# Flash architecture: from input to screen

[Study index](README.md) · [Plugin lifecycle](plugin-lifecycle.md) · [Syntax highlighting](syntax-highlighting.md)

Flash's kernel owns the editor state. Plugins decide what a key does and what
features to expose. Frontends turn platform events into editor events, perform
I/O, and draw the resulting state. For example, the kernel knows how to delete
text; the active keymap decides which key sequence asks it to.

## 1. How a frontend starts

Both the [terminal](../../apps/flash/src/session.rs) and
[GUI backend](../../apps/flash-gui/src/backend.rs) follow the same sequence:

1. Create an `Editor` with `Editor::new_minimal(cols, rows)`. It has basic
   editing and prompt bindings, but no modal keymap plugin or plugin-owned
   statusline or command-line appearance.
2. Register syntax languages and bundled Luau package metadata, load the
   configuration, and open the first document.
3. Boot the default WASM plugins. The manager reapplies config so bindings
   that reference newly registered WASM commands can resolve.
4. Run `init.luau` and serve startup plugin work. The script sees the
   configuration, the first document, and the WASM commands.

## 2. Follow an edit

```text
frontend input → Editor::handle_at → key resolution / command
                                            │
                                      Transaction
                                            │
                              Document commit → new revision
                                            │
                               redraw and queued worker requests
```

1. **Resolve input.** The frontend passes an event and a timestamp to
   [`Editor::handle_at`](../../crates/flash-core/src/editor/mod.rs). The core
   tracks input state, including pending key sequences. Modes and key layers
   influence which command runs; basic insert typing is a core capability.
2. **Describe the edit.** A [`Transaction`](../../crates/flash-core/src/transaction/mod.rs)
   carries a `ChangeSet` (what text changes) and optionally a new selection
   (where the acting view's ranges should end up). For example, inserting
   `X` at two cursors produces one transaction describing both inserts,
   rather than committing the first insert and leaving the second cursor
   with a stale offset.
3. **Commit once.** The [`Document`](../../crates/flash-core/src/document/mod.rs)
   validates the change and the resulting selections before mutating the
   text. It advances the revision, logs the change, and updates other views
   and markers through the edit. An invalid transaction doesn't partially edit
   the document.
4. **Draw and schedule.** `Effects` reports consequences such as a redraw
   or pending requests. The app drains queued [`Request`s](../../crates/flash-core/src/editor/commands.rs)
   to perform I/O or dispatch work, and delivers results back on the editor
   thread. For a concrete example, follow a [`SyntaxJob`](syntax-highlighting.md#how-an-edit-reaches-the-screen).

## 3. The state model

| Term | What it means |
| --- | --- |
| **Document** | Owns the text, revision log, undo history, and per-view selections. A split can show the same document without duplicating it. |
| **View** | One place to look at a document. Views can scroll and select independently. |
| **Selection** | A nonempty list of ranges, one primary. Each range has an anchor and a head; equal endpoints represent a cursor. |
| **Revision** | A version of the document text. Positions in delayed results may need mapping from that revision to the current one. |
| **History** | The undo tree. Editing after undo creates a branch; undo and redo apply stored changes through the document's commit path and advance the revision. |
| **Owner** | A registration identity. Unloading a plugin uses its owner to remove contributions without removing other plugins' contributions. |

Selections use UTF-8 **byte offsets between characters**, not display columns.
The head is the end that moves when extending a selection. Overlapping ranges
merge, adjacent nonempty ranges stay separate, and a cursor touching a range
merges into it. See the [selection module](../../crates/flash-core/src/selection/mod.rs)
for normalization rules.

[`Text`](../../crates/flash-core/src/text/) uses a structurally shared rope.
A worker can keep a snapshot while the user continues typing; it doesn't
need to copy the entire file or hold a live borrow of the editor. The bounded
revision log helps map positions forward when old results are still usable.

## 4. Where the time goes

- **On the editor thread:** input resolution, commits, plugin callbacks,
  installing worker results, and drawing. A WASM command on every key should
  read only the data it needs, not the whole buffer.
- **Off the editor thread:** Tree-sitter parsing and queries, language-server
  communication, workspace walking, fuzzy matching, and build execution.
  [The picker trace](plugin-lifecycle.md#trace-space-f-from-key-to-picker)
  shows the handoff from a WASM command to native workers.
- **On redraw:** the [terminal renderer](../../crates/flash-term/src/render.rs)
  and [GPU UI](../../apps/flash-gui/src/ui.rs) consume editor state and
  plugin-provided appearance. Statusline layouts are cached by their context;
  command-line appearance is cached by prompt kind and input. With unchanged
  inputs a redraw can skip WASM. WASM command dispatch and explicit
  `mark_statusline_dirty()` invalidate both caches.

See [benchmark results](../../bench/results/README.md) for measurements, not
performance guarantees. For tests of kernel behavior, start with
`cargo test --locked -p flash-core`; the [editor tests](../../crates/flash-core/src/editor/tests.rs)
include commits that map selections in another view.
